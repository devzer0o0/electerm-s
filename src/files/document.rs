//! Read and stage documents off the UI thread. A stale editor must not clobber
//! a newer version. Keep the old object until the replacement is in place.
use super::{
    backend::{Remote, err, join, validate_name},
    *,
};
use crate::{State, ui::*};
use rune::{El, TextStyle, col, row, text_input};
use std::{
    fs::OpenOptions,
    io::{Read, Seek, Write},
    os::unix::fs::OpenOptionsExt,
};
const LIMIT: u64 = 1024 * 1024;

#[derive(Debug, Clone)]
pub(super) enum Task {
    Edit,
    Compare(String, Entry),
    Save(String, String),
}
pub(super) struct Document {
    item: Entry,
    original: String,
    input: TextEdit,
    comparison: bool,
    discard: bool,
}
fn read(r: &mut dyn Remote, dir: &str, item: &Entry) -> Result<Vec<u8>> {
    validate_name(&item.name)?;
    if item.kind != Kind::File || item.size > LIMIT {
        return Err("仅支持 1 MiB 以内的普通文件".into());
    }
    let list = r.list(dir)?;
    if list.path != dir || !list.entries.contains(item) {
        return Err("远程文件已变更，请刷新后重试".into());
    }
    let mut f = tempfile::tempfile().map_err(err)?;
    r.get(&join(dir, &item.name), &f, item.size)?;
    f.rewind().map_err(err)?;
    let mut data = Vec::new();
    f.take(LIMIT + 1).read_to_end(&mut data).map_err(err)?;
    if data.len() as u64 != item.size {
        return Err("文件长度已变化".into());
    }
    Ok(data)
}
fn compare(a: &[u8], b: &[u8]) -> String {
    if a == b {
        return format!("内容完全一致 · {} 字节", a.len());
    }
    let pos = a
        .iter()
        .zip(b)
        .position(|(x, y)| x != y)
        .unwrap_or(a.len().min(b.len()));
    let mut report = format!(
        "内容不同 · 本地 {} 字节 · 远程 {} 字节 · 首个差异偏移 {pos}\n",
        a.len(),
        b.len()
    );
    if let (Ok(a), Ok(b)) = (std::str::from_utf8(a), std::str::from_utf8(b))
        && !a.contains('\0')
        && !b.contains('\0')
    {
        let mut a = a.split('\n');
        let mut b = b.split('\n');
        let mut count = 0;
        for i in 1.. {
            let (l, r) = (a.next(), b.next());
            if l.is_none() && r.is_none() {
                break;
            }
            if l != r {
                count += 1;
                if count <= 100 {
                    for (k, v) in [("本地", l), ("远程", r)] {
                        let text = v.unwrap_or("∅").chars().take(200).collect::<String>();
                        report.push_str(&format!("\n{i} {k}  {text:?}"));
                    }
                }
            }
        }
        report.push_str(&format!(
            "\n\n共 {count} 行有差异，最多展示前 100 行，每行 200 字符"
        ));
    }
    report
}
pub(super) fn execute(r: &mut dyn Remote, dir: &str, item: &Entry, task: &Task) -> Result<String> {
    let data = read(r, dir, item)?;
    match task {
        Task::Edit => {
            if data.contains(&0) {
                return Err("无法编辑二进制文件".into());
            }
            String::from_utf8(data).map_err(|_| "请使用 UTF-8 文本文件".into())
        }
        Task::Compare(parent, local) => {
            validate_name(&local.name)?;
            if local.kind != Kind::File || local.size > LIMIT {
                return Err("本地文件必须是 1 MiB 以内的普通文件".into());
            }
            let f = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(join(parent, &local.name))
                .map_err(err)?;
            if !f.metadata().map_err(err)?.is_file() {
                return Err("本地文件类型已变更".into());
            }
            let mut other = Vec::new();
            f.take(LIMIT + 1).read_to_end(&mut other).map_err(err)?;
            if other.len() as u64 != local.size {
                return Err("本地文件已变更，请刷新".into());
            }
            Ok(compare(&other, &data))
        }
        Task::Save(original, text) => {
            if data != original.as_bytes() {
                return Err("远端内容已变更，草稿已保留".into());
            }
            if text.len() as u64 > LIMIT || text.contains('\0') {
                return Err("请保存 1 MiB 以内的纯文本".into());
            }
            let path = join(dir, &item.name);
            let tmp = join(dir, &format!(".electerm-{}", crate::workspace::unique_id()));
            let backup = format!("{tmp}.bak");
            let mut f = tempfile::tempfile().map_err(err)?;
            f.write_all(text.as_bytes()).map_err(err)?;
            f.rewind().map_err(err)?;
            r.put(&tmp, f, text.len() as u64)?;
            match r.set_mode(&tmp, item.mode).and_then(|_| {
                if read(r, dir, item)? != data {
                    return Err("保存期间文件发生变化".into());
                }
                if r.replace(&tmp, &path)? {
                    return Ok(true);
                }
                r.rename(&path, &backup)?;
                Ok(false)
            }) {
                Ok(true) => return Ok("已保存".into()),
                Ok(false) => {}
                Err(e) => {
                    let _ = r.remove(&tmp, false);
                    return Err(e);
                }
            }
            promote(r, &tmp, &path, &backup)
        }
    }
}

fn promote(r: &mut dyn Remote, tmp: &str, path: &str, backup: &str) -> Result<String> {
    if let Err(e) = r.rename(tmp, path) {
        if r.rename(backup, path).is_err() {
            return Err(format!("保存失败 · 原件备份在 {backup} · {e}"));
        }
        let _ = r.remove(tmp, false);
        return Err(format!("已回滚 · {e}"));
    }
    Ok(if r.remove(backup, false).is_ok() {
        "已保存".into()
    } else {
        format!("已保存，旧文件仍在 {backup}")
    })
}

impl Files {
    pub fn has_draft(&self) -> bool {
        self.pending_doc.is_some()
            || self
                .document
                .as_ref()
                .is_some_and(|d| !d.comparison && d.input.text != d.original)
    }
    pub(super) fn open_document(&mut self, compare: bool) {
        let Some(item) = self.panes[1].selected().cloned() else {
            return;
        };
        let task = if compare {
            let local = &self.panes[0];
            let Some(other) = local
                .selected()
                .or_else(|| local.entries.iter().find(|e| e.name == item.name))
            else {
                self.panes[1].error = true;
                self.panes[1].status = "请选中本地文件，或进入含同名文件的目录".into();
                return;
            };
            Task::Compare(local.path.clone(), other.clone())
        } else {
            Task::Edit
        };
        self.run_document(item, task)
    }
    fn run_document(&mut self, item: Entry, task: Task) {
        if self
            .panes
            .iter()
            .any(|p| p.busy || p.address.text != p.path)
        {
            self.panes[1].status = "请确认路径并等待目录加载".into();
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.pending_doc = Some((item.clone(), task.clone(), rx));
        self.request(
            1,
            self.panes[1].path.clone(),
            Action::Document(item, task, tx),
        )
    }
    pub(super) fn poll_document(&mut self) {
        let Some((item, task, rx)) = self.pending_doc.take() else {
            return;
        };
        if let Ok(result) = rx.try_recv() {
            if matches!(task, Task::Save(..)) {
                self.document = None;
                self.panes[1].status = if self.panes[1].error {
                    format!("{result} · 刷新目录失败 · {}", self.panes[1].status)
                } else {
                    result
                };
            } else {
                self.document = Some(Document {
                    item,
                    original: result.clone(),
                    input: TextEdit::new(result),
                    comparison: matches!(task, Task::Compare(..)),
                    discard: false,
                });
            }
        }
    }
    fn save_document(&mut self) {
        if let Some(d) = &self.document
            && !d.comparison
            && d.original != d.input.text
        {
            self.run_document(
                d.item.clone(),
                Task::Save(d.original.clone(), d.input.text.clone()),
            )
        }
    }
    fn dismiss(&mut self) {
        if self.pending_doc.is_some() {
            return;
        }
        if let Some(d) = &mut self.document
            && !d.comparison
            && !d.discard
            && d.input.text != d.original
        {
            d.discard = true;
        } else {
            self.document = None
        }
    }
    pub(super) fn document_key(&mut self, e: &KeyEvent) -> bool {
        if e.is_command('s') {
            self.save_document();
            true
        } else if e.key == Key::Escape {
            self.dismiss();
            true
        } else {
            false
        }
    }
}
pub(super) fn view(f: &Files, d: &Document) -> El {
    let mut bar = row().h(36.).w_full().center_y().gap(12.).child(
        label(
            format!(
                "{} · {}",
                if d.comparison {
                    "对比"
                } else {
                    "远程文本 UTF-8"
                },
                d.item.name
            ),
            14.,
            550.,
            FG,
        )
        .min_w(0.)
        .grow(1.)
        .truncate(),
    );
    if !d.comparison {
        bar = bar.child(
            control("remote-save", "保存")
                .h(30.)
                .child(label("保存 ⌘S", 13., 550., PRIMARY))
                .on_press(|s: &mut State| {
                    if let Some(f) = s.files_mut() {
                        f.save_document()
                    }
                }),
        )
    }
    bar = bar.child(
        control("remote-close", "关闭")
            .h(30.)
            .child(label(
                if d.discard {
                    "确认放弃修改"
                } else {
                    "关闭"
                },
                13.,
                500.,
                FG,
            ))
            .on_press(|s: &mut State| {
                if let Some(f) = s.files_mut() {
                    f.dismiss()
                }
            }),
    );
    let content = if d.comparison || f.pending_doc.is_some() {
        col()
            .grow(1.)
            .min_h(0.)
            .scroll(rune::ScrollSpec::default())
            .child(label(&d.input.text, 13., 450., FG).wrap())
    } else {
        text_input(&d.input, TextStyle::new(14., 450.))
            .key("remote-text")
            .grow(1.)
            .min_h(0.)
            .w_full()
            .padding(10.)
            .fill(c(FIELD))
            .color(c(FG))
            .on_edit_opt(|s: &mut State| {
                let d = s.files_mut()?.document.as_mut()?;
                d.discard = false;
                Some(&mut d.input)
            })
    };
    col()
        .key("remote-editor")
        .grow(1.)
        .min_h(0.)
        .w_full()
        .padding(12.)
        .child(bar)
        .child(content)
        .child(
            label(
                &f.panes[1].status,
                12.,
                500.,
                if f.panes[1].error { 0xff7a87 } else { MUTED },
            )
            .wrap(),
        )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn edit_compare_and_conflict_on_openssh() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let dir = root.to_str().unwrap();
        let mut cmd = std::process::Command::new("/usr/libexec/sftp-server");
        cmd.current_dir(dir).arg("-d").arg(dir);
        let mut server = sftp::Sftp::start(&mut cmd, Arc::default()).unwrap();
        let path = root.join("example.conf");
        std::fs::write(&path, "一\n").unwrap();
        let item = server.list(dir).unwrap().entries.remove(0);
        let text = execute(&mut server, dir, &item, &Task::Edit).unwrap();
        assert_eq!(text, "一\n");
        assert!(
            execute(
                &mut server,
                dir,
                &item,
                &Task::Compare(dir.into(), item.clone())
            )
            .unwrap()
            .contains("完全一致")
        );
        execute(&mut server, dir, &item, &Task::Save(text, "二\n".into())).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "二\n");
        let item = server.list(dir).unwrap().entries.remove(0);
        assert!(
            execute(
                &mut server,
                dir,
                &item,
                &Task::Save("一\n".into(), "三\n".into())
            )
            .is_err()
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "二\n");
        // Simulate a server without POSIX rename losing the staged file.
        let backup = root.join(".old");
        std::fs::rename(&path, &backup).unwrap();
        assert!(
            promote(
                &mut server,
                root.join(".missing").to_str().unwrap(),
                path.to_str().unwrap(),
                backup.to_str().unwrap()
            )
            .unwrap_err()
            .contains("已回滚")
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "二\n");
        assert_eq!(std::fs::read_dir(dir).unwrap().count(), 1);
        assert!(compare(b"one\n", b"two\n").contains("本地  \"one\""));
    }
}
