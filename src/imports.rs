use crate::{Bookmark, State, ui::*, workspace};
use rune::{El, FileDialogOptions, Tx, col, row};
use serde_json::Value;
use std::{fs, path::Path};

#[derive(Default)]
pub struct Import {
    items: Vec<(String, Bookmark)>,
    groups: Vec<(String, String, String)>,
    overwrite: bool,
    running: bool,
    progress: usize,
    added: usize,
    updated: usize,
    skipped: usize,
    staged: Vec<Bookmark>,
}
fn ssh_config(text: &str) -> Result<Vec<Bookmark>, String> {
    let mut result = Vec::new();
    let mut current = Vec::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let Some((k, v)) = line.split_once([' ', '\t', '=']) else {
            continue;
        };
        let v = v.trim_start_matches([' ', '\t', '=']).trim_matches('"');
        match k.to_ascii_lowercase().as_str() {
            "match" => current.clear(),
            "host" => {
                current.clear();
                for name in v
                    .split_whitespace()
                    .filter(|s| !s.contains(['!', '*', '?', '%', '$']))
                {
                    current.push(result.len());
                    result.push(Bookmark {
                        title: name.into(),
                        host: name.into(),
                        group: "OpenSSH".into(),
                        id: workspace::unique_id(),
                        ..Default::default()
                    })
                }
            }
            key => {
                for &index in &current {
                    let b = &mut result[index];
                    match key {
                        "hostname" => b.host = v.replace("%h", &b.title),
                        "user" => b.username = v.into(),
                        "port" => b.port = v.parse().map_err(|_| "OpenSSH 端口无效")?,
                        "proxyjump" if v != "none" => b.jump_host = v.into(),
                        _ => {}
                    }
                }
            }
        }
    }
    for b in &result {
        b.validate()?
    }
    Ok(result)
}
fn read(path: &Path) -> Result<String, String> {
    if fs::metadata(path).map_err(|e| e.to_string())?.len() > 16 * 1024 * 1024 {
        return Err("配置文件超过 16 MiB".into());
    }
    fs::read_to_string(path).map_err(|e| e.to_string())
}
pub fn from_json(path: &Path) -> Result<Import, String> {
    let mut raw: Value = serde_json::from_str(&read(path)?).map_err(|e| e.to_string())?;
    for k in ["bookmarks", "bookmarkGroups"] {
        if let Some(text) = raw[k].as_str() {
            raw[k] = serde_json::from_str(text).map_err(|_| "旧版表需要为未加密 JSON")?;
        }
    }
    let mut groups = vec![];
    if let Some(list) = raw["bookmarkGroups"].as_array_mut() {
        let original = list.clone();
        for g in list {
            let mut name = g["title"].as_str().unwrap_or("").to_owned();
            let mut id = &g["id"];
            for _ in 0..16 {
                if id.is_null() {
                    break;
                }
                let Some(parent) = original.iter().find(|p| {
                    p["bookmarkGroupIds"]
                        .as_array()
                        .is_some_and(|a| a.contains(id))
                }) else {
                    break;
                };
                name = format!("{}/{name}", parent["title"].as_str().unwrap_or("默认"));
                id = &parent["id"];
            }
            if name.len() > 512
                || name.chars().any(char::is_control)
                || name.split('/').count() > 16
            {
                return Err("分类层级过深或存在循环".into());
            }
            if name.is_empty() {
                continue;
            }
            g["title"] = name.clone().into();
            groups.push((
                name,
                g["color"].as_str().unwrap_or("").into(),
                g["symbol"].as_str().unwrap_or("").into(),
            ));
        }
    }
    Ok(Import {
        items: workspace::parse_bookmarks(&raw)?,
        groups,
        ..Default::default()
    })
}
impl State {
    pub fn import_ssh(&mut self, tx: &mut Tx) {
        if self.preview {
            return;
        }
        tx.open_file(
            FileDialogOptions {
                title: "选择 OpenSSH 配置".into(),
                add_to_recent: false,
                ..Default::default()
            },
            |s: &mut State, result, _| {
                if let Ok(Some(path)) = result {
                    match read(&path).and_then(|text| ssh_config(&text)) {
                        Ok(v) => {
                            s.import = Some(Import {
                                items: v.into_iter().map(|b| (String::new(), b)).collect(),
                                ..Default::default()
                            })
                        }
                        Err(e) => s.notice = e,
                    }
                }
            },
        )
    }
    pub fn poll_import(&mut self, tx: &mut Tx) -> bool {
        let Some(v) = &mut self.import else {
            return false;
        };
        if !v.running {
            return false;
        }
        v.step();
        if v.progress < v.items.len() {
            tx.wake_at(tx.clock() + 0.04);
            return true;
        }
        let v = self.import.take().unwrap();
        let old = (
            std::mem::replace(&mut self.bookmarks, v.staged),
            self.groups.clone(),
            self.group_colors.clone(),
            self.config.symbols.clone(),
        );
        for (g, color, symbol) in v.groups {
            if crate::advanced::background(&color).is_some() {
                self.group_colors.entry(g.clone()).or_insert(color);
            }
            if symbol.chars().count() <= 4 && !symbol.is_empty() {
                self.config.symbols.entry(g.clone()).or_insert(symbol);
            }
            self.groups.push(g);
        }
        self.groups
            .extend(self.bookmarks.iter().map(|b| b.group.clone()));
        crate::tree::normalize(&mut self.groups);
        self.notice.clear();
        self.save();
        if self.notice.is_empty() {
            self.notice = format!(
                "新增 {}，更新 {}，跳过 {}。未导入口令和登录脚本",
                v.added, v.updated, v.skipped
            );
        } else {
            (
                self.bookmarks,
                self.groups,
                self.group_colors,
                self.config.symbols,
            ) = old
        }
        true
    }
}
impl Import {
    fn step(&mut self) {
        let end = (self.progress + 50).min(self.items.len());
        for (old, b) in &self.items[self.progress..end] {
            if self.overwrite
                && !old.is_empty()
                && let Some(target) = self.staged.iter_mut().find(|v| v.id == *old)
            {
                // An ID in a portable file does not authorize changing where
                // a local credential or login script will be sent.
                if target.kind == b.kind
                    && target.host == b.host
                    && target.username == b.username
                    && target.port == b.port
                {
                    target.title.clone_from(&b.title);
                    target.group.clone_from(&b.group);
                    target.color.clone_from(&b.color);
                    target.description.clone_from(&b.description);
                    self.updated += 1;
                } else {
                    self.skipped += 1
                }
            } else if self
                .staged
                .iter()
                .any(|v| v.same_target(b) && v.group == b.group && v.title == b.title)
            {
                self.skipped += 1;
            } else {
                self.staged.push(b.clone());
                self.added += 1
            }
        }
        self.progress = end
    }
}
pub fn view(v: &Import, w: f32, h: f32) -> El {
    let mut list = col()
        .w_full()
        .grow(1.)
        .min_h(0.)
        .scroll(rune::ScrollSpec::default());
    for (_, b) in v.items.iter().take(200) {
        list = list.child(
            label(
                format!("{}  ·  {}  {}", b.group, b.caption(), b.jump_host),
                13.,
                450.,
                FG,
            )
            .truncate(),
        );
    }
    col().absolute(0.,0.).size(w,h).center().fill(rune::Color::BLACK.alpha(0.45)).child(
        col().key("import-preview").size(w.min(740.)-56.,h.min(670.)-70.).fill(c(BG)).padding(24.).gap(12.).radius(10.)
        .modal(true,|s:&mut State|s.import=None)
        .child(label(format!("导入预览 · {} / {} 条 · {} 个分类",v.progress,v.items.len(),v.groups.len()),17.,600.,FG))
        .child(label("预览前 200 条。OpenSSH 只读取明确的 Host、HostName、User、Port 和 ProxyJump，不执行 Include、Match 或命令。",13.,450.,MUTED).wrap())
        .child(list)
        .child(row().h(36.).gap(16.).center_y()
            .child(control("import-mode","导入模式").h(34.).child(label(if v.overwrite{"相同 ID 与目标时覆盖标题、分类、颜色和描述"}else{"追加去重 · 点击切换按 ID 覆盖"},13.,500.,FG)).on_press(|s:&mut State|if let Some(v)=&mut s.import && !v.running{v.overwrite = !v.overwrite}))
            .child(rune::el().grow(1.))
            .child(control("import-cancel","取消").h(32.).child(label("取消",14.,500.,FG)).on_press(|s:&mut State|s.import=None))
            .child(control("import-accept","开始导入").h(32.).child(label(if v.running{"导入中"}else{"确认导入"},14.,500.,PRIMARY)).on_press(|s:&mut State|if let Some(v)=&mut s.import && !v.running{v.staged=s.bookmarks.clone();v.running=true;(s.wake)()}))))
}
#[test]
fn openssh_is_static_and_id_merge_is_bound() {
    let mut v=ssh_config("Host *\n Port 12\nHost prod db\n HostName example.test\n User dev\n Port 2222\n ProxyJump front,back\n ProxyCommand ignored\nMatch exec ignored\n HostName ignored").unwrap();
    assert_eq!(v.len(), 2);
    let b = v.remove(0);
    assert_eq!(b.port, 2222);
    assert_eq!(b.host, "example.test");
    assert_eq!(b.jump_host, "front,back");
    let mut changed = b.clone();
    changed.host = "other.test".into();
    let mut import = Import {
        items: vec![(b.id.clone(), changed)],
        overwrite: true,
        staged: vec![b],
        ..Default::default()
    };
    import.step();
    assert_eq!(import.skipped, 1);
    assert_eq!(import.staged[0].host, "example.test");
}

#[test]
fn json_batch_is_staged_and_drops_untrusted_options() {
    let file = tempfile::NamedTempFile::new().unwrap();
    let rows=(0..51).map(|i|serde_json::json!({"id":i.to_string(),"host":format!("node-{i}.example"),"type":"ssh","options":{"watcher":"ignored","profile":"other"},"password":"ignored"})).collect::<Vec<_>>();
    fs::write(file.path(), serde_json::json!({"bookmarks":rows,"bookmarkGroups":[{"id":"a","title":"outer","bookmarkGroupIds":["b"]},{"id":"b","title":"inner","bookmarkIds":["0"]}]}).to_string()).unwrap();
    let mut batch = from_json(file.path()).unwrap();
    batch.step();
    assert_eq!(batch.progress, 50);
    assert_eq!(batch.staged[0].group, "outer/inner");
    assert!(batch.staged[0].options.watcher.is_empty());
    assert!(batch.staged[0].options.profile.is_empty());
    assert_ne!(batch.staged[0].id, "0");
    batch.step();
    assert_eq!(batch.added, 51);
    assert_eq!(batch.progress, 51);
}
