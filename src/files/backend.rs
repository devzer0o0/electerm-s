use super::*;
use std::{
    fs::{self, File, OpenOptions},
    io,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Component, Path},
};

pub(super) fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

pub(super) fn validate_name(name: &str) -> Result<()> {
    if matches!(name, "" | "." | "..") || name.contains('/') || name.chars().any(char::is_control) {
        return Err("请输入单个文件名，不能包含 / 或控制字符".into());
    }
    Ok(())
}

pub(super) fn join(dir: &str, name: &str) -> String {
    format!("{}/{}", dir.trim_end_matches('/'), name)
}

pub(super) fn validate_dir(path: &str) -> Result<()> {
    if !path.starts_with('/') || path.chars().any(char::is_control) {
        return Err("目录路径无效".into());
    }
    Ok(())
}

fn resolve(request: &str, cwd: &str, home: &str) -> Result<String> {
    let path = match request {
        "" | "~" => home.to_owned(),
        p if p.starts_with("~/") => join(home, &p[2..]),
        p if p.starts_with('/') => p.to_owned(),
        p => join(if cwd.is_empty() { home } else { cwd }, p),
    };
    validate_dir(&path)?;
    let mut out = PathBuf::new();
    for part in Path::new(&path).components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            _ => out.push(part),
        }
    }
    Ok(out.to_string_lossy().into_owned())
}

pub(super) trait Remote {
    fn connected(&self) -> bool {
        true
    }
    fn set_mode(&mut self, _path: &str, _mode: Option<u32>) -> Result<()> {
        Ok(())
    }
    fn track(&mut self, progress: Arc<Progress>);
    fn home(&mut self) -> Result<String>;
    fn list(&mut self, dir: &str) -> Result<Listing>;
    fn mkdir(&mut self, path: &str) -> Result<()>;
    fn remove(&mut self, path: &str, directory: bool) -> Result<()>;
    // Only POSIX rename can replace the destination without a gap.
    fn replace(&mut self, _old: &str, _new: &str) -> Result<bool> {
        Ok(false)
    }
    fn rename(&mut self, old: &str, new: &str) -> Result<()>;
    fn put(&mut self, path: &str, file: File, size: u64) -> Result<()>;
    fn get(&mut self, path: &str, file: &File, size: u64) -> Result<()>;
}

pub(super) struct Worker {
    b: Bookmark,
    password: String,
    socket: Option<PathBuf>,
    env: HashMap<String, String>,
    closed: Arc<AtomicBool>,
    remote: Option<Box<dyn Remote>>,
    progress: Arc<Progress>,
    home: [String; 2],
    cwd: [String; 2],
}

impl Worker {
    pub(super) fn new(
        b: Bookmark,
        password: String,
        socket: Option<PathBuf>,
        env: HashMap<String, String>,
        closed: Arc<AtomicBool>,
        progress: Arc<Progress>,
    ) -> Self {
        let local = std::env::var("HOME").unwrap_or_else(|_| "/".into());
        Self {
            b,
            password,
            socket,
            env,
            closed,
            progress,
            remote: None,
            home: [local, String::new()],
            cwd: Default::default(),
        }
    }

    fn connect(&mut self) -> Result<()> {
        if self.remote.is_none() {
            self.b.validate()?;
            let mut remote: Box<dyn Remote> = match self.b.kind.as_str() {
                "ssh" => Box::new(sftp::Sftp::connect(
                    &self.b,
                    &self.password,
                    self.socket.as_deref(),
                    &self.env,
                    self.closed.clone(),
                )?),
                "ftp" => Box::new(ftp::Ftp::new(&self.b, &self.password, self.closed.clone())?),
                _ => return Err("不支持此协议".into()),
            };
            remote.track(self.progress.clone());
            let home = remote.home()?;
            validate_dir(&home)?;
            self.home[1] = home;
            self.remote = Some(remote);
        }
        Ok(())
    }

    fn execute(&mut self, job: &Job) -> Result<Listing> {
        let side = job.side;
        let copying = matches!(job.action, Action::Copy { .. });
        if side == 1 || copying {
            self.connect()?
        }
        let path = resolve(&job.path, &self.cwd[side], &self.home[side])?;
        if !matches!(job.action, Action::Read) && self.cwd[side] != path {
            return Err("目录已更改，请先刷新".into());
        }
        if let Action::Batch(actions) = &job.action {
            for (i, action) in actions.iter().enumerate() {
                self.progress.check()?;
                if self.closed.load(Ordering::Relaxed) {
                    return Err("已关闭".into());
                }
                self.execute(&Job {
                    side,
                    path: path.clone(),
                    action: action.clone(),
                })
                .map_err(|e| format!("已完成 {i}/{}，已停止 · {e}", actions.len()))?;
            }
        } else if let Action::Drop(source) = &job.action {
            let name = source
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or("文件名无效")?;
            validate_name(name)?;
            let parent = source
                .parent()
                .ok_or("来源目录无效")?
                .canonicalize()
                .map_err(err)?;
            let dir = parent.to_str().ok_or("目录不是 UTF-8")?;
            let item = local_list(dir, false)?
                .entries
                .into_iter()
                .find(|v| v.name == name)
                .ok_or("找不到来源文件")?;
            transfer(
                self.remote.as_deref_mut().ok_or("未连接")?,
                &self.closed,
                dir,
                &path,
                &item,
                true,
                0,
            )?;
        } else if let Action::Document(item, task, sender) = &job.action {
            let text = document::execute(
                self.remote.as_deref_mut().ok_or("未连接")?,
                &path,
                item,
                task,
            )?;
            let _ = sender.send(text);
        } else if let Action::Copy { from, item } = &job.action {
            if &self.cwd[1 - side] != from {
                return Err("来源目录已更改".into());
            }
            let remote = self.remote.as_deref_mut().ok_or("未连接")?;
            let (local_dir, remote_dir) = if side == 1 {
                (from, &path)
            } else {
                (&path, from)
            };
            verify_local_dir(local_dir)?;
            let result = transfer(
                remote,
                &self.closed,
                local_dir,
                remote_dir,
                item,
                side == 1,
                0,
            );
            if result.is_err() && side == 1 && self.progress.cancelled.load(Ordering::Relaxed) {
                return Err("已取消上传，远程可能保留未完成的文件".into());
            }
            result?;
        } else if !matches!(job.action, Action::Read) {
            if side == 0 {
                verify_local_dir(&path)?;
            }
            let target = if side == 1 {
                self.remote.as_deref_mut()
            } else {
                None
            };
            change(target, &path, &job.action)?;
        }
        let listing = if side == 0 {
            local_list(&path, false)
        } else {
            self.remote.as_deref_mut().ok_or("未连接")?.list(&path)
        };
        listing.map_err(|e| {
            if matches!(job.action, Action::Read) {
                e
            } else {
                format!("操作已完成，刷新失败 · {e}")
            }
        })
    }

    pub(super) fn run(&mut self, job: Job) -> Update {
        let side = job.side;
        let result = self.execute(&job);
        // An explicit refresh can reconnect a dead channel. Never replay a
        // mutation automatically, since the server may have processed it.
        if self.remote.as_ref().is_some_and(|r| !r.connected()) {
            self.remote = None;
        }
        if let Ok(list) = &result {
            self.cwd[side] = list.path.clone();
        }
        let message = match job.action {
            Action::Batch(v) => format!("已完成 {} 项", v.len()),
            Action::Read => String::new(),
            Action::Copy { item, .. } => format!(
                "{}完成 · {}",
                if side == 1 { "上传" } else { "下载" },
                item.name
            ),
            _ => "操作完成".into(),
        };
        Update {
            side,
            result,
            message,
        }
    }
}

fn verify_local_dir(dir: &str) -> Result<()> {
    if fs::canonicalize(dir).map_err(err)? != Path::new(dir) {
        return Err("目录已变更，请刷新".into());
    }
    Ok(())
}

fn local_list(dir: &str, strict: bool) -> Result<Listing> {
    let path = fs::canonicalize(dir)
        .map_err(err)?
        .into_os_string()
        .into_string()
        .map_err(|_| "路径不是 UTF-8")?;
    validate_dir(&path)?;
    let mut entries = vec![];
    for line in fs::read_dir(&path).map_err(err)? {
        let line = line.map_err(err)?;
        let Ok(name) = line.file_name().into_string() else {
            if strict {
                return Err("文件名不是 UTF-8，文件夹传输已停止".into());
            }
            continue;
        };
        if strict {
            validate_name(&name)?;
        } else if validate_name(&name).is_err() {
            continue;
        }
        let meta = match line.metadata() {
            Ok(m) => m,
            Err(e) if !strict && e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(err(e)),
        };
        let kind = if meta.is_symlink() {
            Kind::Link
        } else if meta.is_dir() {
            Kind::Directory
        } else if meta.is_file() {
            Kind::File
        } else {
            Kind::Other
        };
        entries.push(Entry {
            name,
            kind,
            size: meta.len(),
            modified: meta.mtime(),
            mode: Some(meta.mode() & 0o7777),
        });
    }
    Ok(Listing { path, entries })
}

fn change(
    mut remote: Option<&mut (dyn Remote + 'static)>,
    dir: &str,
    action: &Action,
) -> Result<()> {
    let name = match action {
        Action::Create(name) | Action::Mkdir(name) | Action::Rename(_, name) => name,
        Action::Remove(item) => &item.name,
        _ => return Err("不支持的操作".into()),
    };
    validate_name(name)?;
    let path = join(dir, name);
    // The selected row can be minutes old by the time a confirmation arrives.
    // Recheck the item and its containing directory before destructive work.
    if let Action::Rename(original, _) | Action::Remove(original) = action {
        validate_name(&original.name)?;
        let current = if let Some(remote) = &mut remote {
            remote.list(dir)?
        } else {
            local_list(dir, false)?
        };
        if current.path != dir || !current.entries.contains(original) {
            return Err("所选文件已变更，请刷新后重试".into());
        }
        if matches!(action, Action::Rename(..)) && current.entries.iter().any(|e| e.name == *name) {
            return Err("同名目标已存在，未覆盖".into());
        }
    }
    if let Some(remote) = remote {
        match action {
            Action::Mkdir(_) => remote.mkdir(&path),
            Action::Create(_) => remote.put(&path, tempfile::tempfile().map_err(err)?, 0),
            Action::Rename(entry, _) => remote.rename(&join(dir, &entry.name), &path),
            Action::Remove(entry) => remote.remove(&path, entry.directory()),
            _ => unreachable!(),
        }
    } else {
        match action {
            Action::Mkdir(_) => fs::create_dir(path),
            Action::Create(_) => File::create_new(path).map(drop),
            Action::Rename(entry, _) => rename_exclusive(&join(dir, &entry.name), &path),
            Action::Remove(entry) if entry.directory() => fs::remove_dir(path),
            Action::Remove(_) => fs::remove_file(path),
            _ => unreachable!(),
        }
        .map_err(err)
    }
}

// macOS renamex_np can reject an existing destination atomically, including a dangling link.
fn rename_exclusive(old: &str, new: &str) -> io::Result<()> {
    let old = std::ffi::CString::new(old)?;
    let new = std::ffi::CString::new(new)?;
    // SAFETY: both arguments point to live, NUL-terminated paths for the duration of this call.
    let status = unsafe { libc::renamex_np(old.as_ptr(), new.as_ptr(), libc::RENAME_EXCL) };
    if status == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

// Recursive transfers only descend into newly created destinations. A failed
// operation never replaces a previous download or removes a pre-existing file.
fn transfer(
    remote: &mut dyn Remote,
    closed: &AtomicBool,
    local_dir: &str,
    remote_dir: &str,
    item: &Entry,
    upload: bool,
    depth: usize,
) -> Result<()> {
    if closed.load(Ordering::Relaxed) {
        return Err("已取消".into());
    }
    if depth >= 64 {
        return Err("目录层级过深".into());
    }
    validate_name(&item.name)?;
    let local = join(local_dir, &item.name);
    let path = join(remote_dir, &item.name);
    // Stage a directory download next to the target. No partial trees become
    // visible after a broken connection or an unsupported nested entry.
    if item.directory() && !upload && depth == 0 {
        let temp = tempfile::tempdir_in(local_dir).map_err(err)?;
        let stage = temp.path().to_str().ok_or("目录不是 UTF-8")?;
        transfer(remote, closed, stage, remote_dir, item, false, depth + 1)?;
        return rename_exclusive(&join(stage, &item.name), &local).map_err(err);
    }
    if item.directory() {
        let children = if upload {
            verify_local_dir(&local)?;
            let list = local_list(&local, true)?;
            remote.mkdir(&path)?;
            list
        } else {
            let list = remote.list(&path)?;
            if list.path != path {
                return Err("远程目录已变更，请刷新".into());
            }
            fs::create_dir(&local).map_err(err)?;
            list
        };
        for child in children.entries {
            transfer(remote, closed, &local, &path, &child, upload, depth + 1)
                .map_err(|e| format!("{} · {e}", child.name))?;
        }
        return Ok(());
    }
    if item.kind != Kind::File {
        return Err("不传输符号链接或特殊文件".into());
    }
    if upload {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&local)
            .map_err(err)?;
        let meta = file.metadata().map_err(err)?;
        if !meta.is_file() || meta.len() != item.size || meta.mtime() != item.modified {
            return Err("源文件已变更，请刷新".into());
        }
        remote.put(&path, file, item.size)
    } else {
        if fs::symlink_metadata(&local).is_ok() {
            return Err("本地文件已存在".into());
        }
        let tmp = tempfile::NamedTempFile::new_in(local_dir).map_err(err)?;
        remote.get(&path, tmp.as_file(), item.size)?;
        if tmp.as_file().metadata().map_err(err)?.len() != item.size {
            return Err("传输长度不匹配".into());
        }
        tmp.persist_noclobber(&local).map(drop).map_err(err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_drop_stops_on_collision_and_keeps_previous_files() {
        let root = tempfile::tempdir().unwrap();
        let base = root.path().canonicalize().unwrap();
        let remote = base.join("remote");
        fs::create_dir(&remote).unwrap();
        for name in ["a", "b", "c"] {
            fs::write(base.join(name), name).unwrap();
        }
        fs::write(remote.join("b"), "existing").unwrap();
        let mut cmd = std::process::Command::new("/usr/libexec/sftp-server");
        cmd.current_dir(&remote).arg("-d").arg(&remote);
        let closed = Arc::new(AtomicBool::new(false));
        let server = sftp::Sftp::start(&mut cmd, closed.clone()).unwrap();
        let mut worker = Worker::new(
            Bookmark::default(),
            String::new(),
            None,
            HashMap::new(),
            closed,
            Arc::default(),
        );
        worker.remote = Some(Box::new(server));
        worker.cwd[1] = remote.to_str().unwrap().to_owned();
        let actions = ["a", "b", "c"]
            .map(|name| Action::Drop(base.join(name)))
            .to_vec();
        let result = worker.execute(&Job {
            side: 1,
            path: worker.cwd[1].clone(),
            action: Action::Batch(actions),
        });
        assert!(result.err().unwrap().contains("1/3"));
        assert_eq!(fs::read(remote.join("a")).unwrap(), b"a");
        assert_eq!(fs::read(remote.join("b")).unwrap(), b"existing");
        assert!(!remote.join("c").exists());
    }

    #[test]
    fn folders_download_atomically_and_skip_no_unsafe_entries() {
        let root = tempfile::tempdir().unwrap();
        let canonical = root.path().canonicalize().unwrap();
        let base = canonical.to_str().unwrap();
        let (src, dst, remote) = (
            join(base, "source"),
            join(base, "dest"),
            join(base, "remote"),
        );
        for path in [&src, &dst, &remote] {
            fs::create_dir(path).unwrap();
        }
        let tree = join(&src, "tree");
        fs::create_dir(&tree).unwrap();
        fs::create_dir(join(&tree, "empty")).unwrap();
        fs::write(join(&tree, ".hidden"), "hello").unwrap();
        let dir = local_list(&src, true).unwrap().entries.remove(0);
        let mut cmd = std::process::Command::new("/usr/libexec/sftp-server");
        cmd.current_dir(&remote).arg("-d").arg(&remote);
        let closed = Arc::new(AtomicBool::new(false));
        let mut server = sftp::Sftp::start(&mut cmd, closed.clone()).unwrap();
        transfer(&mut server, &closed, &src, &remote, &dir, true, 0).unwrap();
        let link = join(&remote, "tree/link");
        std::os::unix::fs::symlink(&tree, &link).unwrap();
        assert!(transfer(&mut server, &closed, &dst, &remote, &dir, false, 0).is_err());
        assert!(fs::read_dir(&dst).unwrap().next().is_none());
        fs::remove_file(&link).unwrap();
        transfer(&mut server, &closed, &dst, &remote, &dir, false, 0).unwrap();
        assert_eq!(fs::read(join(&dst, "tree/.hidden")).unwrap(), b"hello");
        assert!(Path::new(&join(&dst, "tree/empty")).is_dir());
        assert!(transfer(&mut server, &closed, &dst, &remote, &dir, false, 0).is_err());
        let mut item = local_list(&tree, true)
            .unwrap()
            .entries
            .into_iter()
            .find(|e| e.name == ".hidden")
            .unwrap();
        item.size += 1;
        assert!(
            transfer(
                &mut server,
                &closed,
                &dst,
                &join(&remote, "tree"),
                &item,
                false,
                0
            )
            .is_err()
        );
        assert!(!Path::new(&join(&dst, ".hidden")).exists());
        assert_eq!(fs::read_dir(&dst).unwrap().count(), 1);
    }

    #[test]
    fn paths_never_escape_root_or_allow_control_bytes() {
        assert_eq!(resolve("../../../tmp", "/a", "/home/demo").unwrap(), "/tmp");
        assert_eq!(resolve("~/x", "/a", "/home/demo").unwrap(), "/home/demo/x");
        assert_eq!(
            resolve("sub folder", "/a", "/home/demo").unwrap(),
            "/a/sub folder"
        );
        assert!(resolve("/x\nDELE demo", "/a", "/home/demo").is_err());
    }
}
