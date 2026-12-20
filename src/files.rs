//! Native local / SFTP / FTP browser. Each session owns its worker and transport.
//! The selected directory is changed only after a successful listing.
mod backend;
mod document;
mod ftp;
mod sftp;
mod view;
pub use ftp::test_ftp;
pub use view::view;

use crate::model::Bookmark;
use rune::{Key, KeyEvent, TextEdit, Tx};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
};

type Result<T> = std::result::Result<T, String>;

pub fn test_sftp(b: &Bookmark, password: &str) -> Result<()> {
    use backend::Remote;
    let mut client = sftp::Sftp::connect(
        b,
        password,
        None,
        &HashMap::new(),
        Arc::new(AtomicBool::new(false)),
    )?;
    let home = client.home()?;
    client.list(&home).map(drop)
}
type Wake = Arc<dyn Fn() + Send + Sync>;

/// Only the current file's byte counts cross the thread boundary. At most
/// ten progress wake-ups per second, even for fast local network transfers.
#[derive(Default)]
struct Progress {
    total: AtomicU64,
    bytes: AtomicU64,
    cancelled: AtomicBool,
    dirty: AtomicBool,
    clock: std::sync::Mutex<Option<std::time::Instant>>,
    wake: Option<Wake>,
}

impl Progress {
    fn check(&self) -> Result<()> {
        if self.cancelled.load(Ordering::Relaxed) {
            return Err("已取消传输".into());
        }
        Ok(())
    }
    fn report(&self, bytes: u64, total: u64) {
        self.bytes.store(bytes, Ordering::Relaxed);
        self.total.store(total, Ordering::Relaxed);
        let mut clock = self.clock.lock().unwrap();
        if clock.is_none_or(|t| t.elapsed().as_millis() >= 100) {
            *clock = Some(std::time::Instant::now());
            self.dirty.store(true, Ordering::Release);
            if let Some(wake) = &self.wake {
                wake();
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Directory,
    File,
    Link,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    name: String,
    kind: Kind,
    size: u64,
    modified: i64,
    mode: Option<u32>,
}

impl Entry {
    fn directory(&self) -> bool {
        self.kind == Kind::Directory
    }
}

struct Listing {
    path: String,
    entries: Vec<Entry>,
}

#[derive(Clone, Debug)]
enum Action {
    Batch(Vec<Action>),
    Drop(PathBuf),
    Document(Entry, document::Task, mpsc::Sender<String>),
    Read,
    Mkdir(String),
    Create(String),
    Rename(Entry, String),
    Remove(Entry),
    Copy { from: String, item: Entry },
}

struct Job {
    side: usize,
    path: String,
    action: Action,
}

struct Update {
    side: usize,
    result: Result<Listing>,
    message: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sort {
    Name,
    Size,
    Modified,
    Permissions,
}

struct Pane {
    width: f32,
    title: String,
    path: String,
    address: TextEdit,
    filter: TextEdit,
    entries: Arc<Vec<Entry>>,
    marked: std::collections::BTreeSet<usize>,
    selected: Option<usize>,
    hidden: bool,
    order: Sort,
    reverse: bool,
    history: Vec<String>,
    status: String,
    error: bool,
    busy: bool,
    revision: u64,
}

impl Pane {
    fn new(title: String, path: &str) -> Self {
        Self {
            width: 0.,
            title,
            path: String::new(),
            address: TextEdit::new(path),
            filter: TextEdit::new(""),
            entries: Arc::default(),
            marked: Default::default(),
            selected: None,
            hidden: false,
            order: Sort::Name,
            reverse: false,
            history: vec![],
            status: String::new(),
            error: false,
            busy: false,
            revision: 0,
        }
    }

    fn sort(&mut self, order: Sort) {
        self.reverse = self.order == order && !self.reverse;
        self.order = order;
        self.marked.clear();
        self.selected = None;
        self.resort();
    }

    fn resort(&mut self) {
        let (order, reverse) = (self.order, self.reverse);
        Arc::make_mut(&mut self.entries).sort_by(|a, b| {
            let cmp = match order {
                Sort::Name => a.name.cmp(&b.name),
                Sort::Size => a.size.cmp(&b.size),
                Sort::Modified => a.modified.cmp(&b.modified),
                Sort::Permissions => a.mode.cmp(&b.mode),
            }
            .then_with(|| a.name.cmp(&b.name));
            b.directory()
                .cmp(&a.directory())
                .then(if reverse { cmp.reverse() } else { cmp })
        });
        self.revision += 1;
    }

    fn visible(&self, entry: &Entry, query: &str) -> bool {
        (self.hidden || !entry.name.starts_with('.'))
            && (query.is_empty() || entry.name.to_lowercase().contains(query))
    }

    fn marked_items(&self) -> Vec<Entry> {
        let query = self.filter.text.to_lowercase();
        self.marked
            .iter()
            .filter_map(|i| self.entries.get(*i))
            .filter(|e| self.visible(e, &query))
            .cloned()
            .collect()
    }
    fn selected(&self) -> Option<&Entry> {
        self.entries
            .get(self.selected?)
            .filter(|e| self.visible(e, &self.filter.text.to_lowercase()))
    }

    fn apply(&mut self, update: Update) {
        self.busy = false;
        self.error = update.result.is_err();
        match update.result {
            Err(err) => self.status = err,
            Ok(list) => {
                if self.path != list.path {
                    if !self.path.is_empty() {
                        self.history.retain(|s| s != &self.path);
                        self.history.insert(0, self.path.clone());
                        self.history.truncate(20);
                    }
                    self.filter = TextEdit::new("");
                }
                self.path = list.path;
                self.address = TextEdit::new(&self.path);
                self.entries = Arc::new(list.entries);
                self.marked.clear();
                self.selected = None;
                self.resort();
                self.status = update.message;
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Prompt {
    Mkdir,
    Create,
    Rename,
    Remove,
    History,
}

impl Prompt {
    fn title(self) -> &'static str {
        match self {
            Self::Mkdir => "新建文件夹",
            Self::Create => "新建文件",
            Self::Rename => "重命名",
            Self::Remove => "确认删除",
            Self::History => "历史记录",
        }
    }
}

struct Dialog {
    side: usize,
    prompt: Prompt,
    item: Option<Entry>,
    name: TextEdit,
    error: String,
}

type Pending = (Entry, document::Task, mpsc::Receiver<String>);
pub struct Files {
    document: Option<document::Document>,
    pending_doc: Option<Pending>,
    panes: [Pane; 2],
    remote: bool,
    dialog: Option<Dialog>,
    jobs: mpsc::Sender<Job>,
    results: mpsc::Receiver<Update>,
    closed: Arc<AtomicBool>,
    progress: Arc<Progress>,
    active: usize,
    transferring: bool,
    unit: String,
}

pub fn open(
    bookmark: Bookmark,
    password: String,
    socket: Option<PathBuf>,
    env: HashMap<String, String>,
    wake: Wake,
) -> Files {
    let (jobs, rx) = mpsc::channel();
    let (tx, results) = mpsc::channel();
    let remote = bookmark.kind != "local";
    let closed = Arc::new(AtomicBool::new(false));
    let progress = Arc::new(Progress {
        wake: Some(wake.clone()),
        ..Default::default()
    });
    let title = format!("远程 · {}", bookmark.caption());
    let mut files = Files {
        panes: [
            Pane::new("本地".into(), &bookmark.local_dir),
            Pane::new(title, &bookmark.remote_dir),
        ],
        remote,
        document: None,
        pending_doc: None,
        dialog: None,
        jobs,
        results,
        closed: closed.clone(),
        progress: progress.clone(),
        active: 0,
        transferring: false,
        unit: String::new(),
    };
    std::thread::spawn(move || {
        let mut worker =
            backend::Worker::new(bookmark, password, socket, env, closed.clone(), progress);
        for job in rx {
            if closed.load(Ordering::Relaxed) {
                break;
            }
            let update = worker.run(job);
            if tx.send(update).is_err() {
                break;
            }
            wake();
        }
    });
    files.go(0);
    if remote {
        files.go(1);
    }
    files
}

impl Drop for Files {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Relaxed);
    }
}

impl Files {
    pub fn configure(&mut self, config: &crate::preferences::Config) {
        let first = self.unit.is_empty();
        self.unit = config.sftp_file_size_unit.clone();
        for side in 0..=usize::from(self.remote) {
            let p = &mut self.panes[side];
            if first {
                p.hidden = config.show_hidden_files_on_sftp_start
            } else if config.auto_refresh_when_switch_to_sftp && self.dialog.is_none() {
                let path = p.path.clone();
                self.request(side, path, Action::Read);
            }
        }
    }
    pub fn poll(&mut self) -> bool {
        let mut changed = self.progress.dirty.swap(false, Ordering::Acquire);
        while let Ok(update) = self.results.try_recv() {
            self.transferring = false;
            let remote = update.side == 1;
            self.panes[update.side].apply(update);
            if remote {
                self.poll_document();
            }
            changed = true;
        }
        changed
    }

    fn request(&mut self, side: usize, path: String, action: Action) {
        if self.transferring || self.panes[side].busy {
            return;
        }
        let transfer = matches!(
            action,
            Action::Copy { .. } | Action::Batch(_) | Action::Document(..)
        );
        if transfer && self.panes[1 - side].busy {
            return;
        }
        self.progress.cancelled.store(false, Ordering::Relaxed);
        self.progress.total.store(0, Ordering::Relaxed);
        let pane = &mut self.panes[side];
        pane.status = match &action {
            Action::Read => "正在读取目录…".into(),
            Action::Copy { item, .. } => format!(
                "正在{} {}…",
                if side == 1 { "上传" } else { "下载" },
                item.name
            ),
            _ => "正在处理…".into(),
        };
        pane.error = false;
        if self.jobs.send(Job { side, path, action }).is_ok() {
            pane.busy = true;
            self.transferring = transfer;
        } else {
            pane.error = true;
            pane.status = "文件服务已关闭".into();
        }
    }

    fn go(&mut self, side: usize) {
        self.active = side;
        self.request(side, self.panes[side].address.text.clone(), Action::Read);
    }

    fn enter(&mut self, side: usize, name: &str) {
        self.active = side;
        let path = if name == ".." {
            std::path::Path::new(&self.panes[side].path)
                .parent()
                .and_then(|p| p.to_str())
                .unwrap_or("/")
                .to_owned()
        } else {
            backend::join(&self.panes[side].path, name)
        };
        self.request(side, path, Action::Read);
    }

    fn transfer(&mut self, src: usize) {
        let dst = 1 - src;
        let marked = self.panes[src].marked_items();
        if !marked.is_empty()
            && self.remote
            && self
                .panes
                .iter()
                .all(|p| !p.path.is_empty() && p.address.text == p.path)
        {
            let from = &self.panes[src].path;
            let actions = marked
                .into_iter()
                .map(|item| Action::Copy {
                    from: from.clone(),
                    item,
                })
                .collect();
            self.request(dst, self.panes[dst].path.clone(), Action::Batch(actions));
            return;
        }
        let Some(item) = self.panes[src].selected().cloned() else {
            return;
        };
        if !self.remote || self.panes[dst].path.is_empty() {
            return;
        }
        for p in &mut self.panes {
            if p.address.text != p.path {
                p.error = true;
                p.status = "请按回车确认路径，或按 Esc 恢复当前目录".into();
                return;
            }
        }
        if self.panes[dst].entries.iter().any(|e| e.name == item.name) {
            self.panes[dst].error = true;
            self.panes[dst].status = format!("「{}」已存在，未覆盖", item.name);
            return;
        }
        let from = self.panes[src].path.clone();
        self.request(
            dst,
            self.panes[dst].path.clone(),
            Action::Copy { from, item },
        );
    }

    fn prompt(&mut self, side: usize, prompt: Prompt, tx: &mut Tx) {
        let pane = &self.panes[side];
        if pane.busy || self.transferring || pane.path.is_empty() {
            return;
        }
        if pane.address.text != pane.path && prompt != Prompt::History {
            self.panes[side].error = true;
            self.panes[side].status = "请先按回车确认路径".into();
            return;
        }
        let item = if prompt == Prompt::Remove && !pane.marked.is_empty() {
            pane.marked_items().first().cloned()
        } else {
            pane.selected().cloned()
        };
        if matches!(prompt, Prompt::Rename | Prompt::Remove) && item.is_none() {
            return;
        }
        let name = if prompt == Prompt::Rename {
            item.as_ref().map_or("", |i| &i.name)
        } else {
            ""
        };
        self.dialog = Some(Dialog {
            side,
            prompt,
            name: TextEdit::new(name),
            item,
            error: String::new(),
        });
        if !matches!(prompt, Prompt::Remove | Prompt::History) {
            tx.focus_when_shown("file-name", true);
        }
    }

    fn accept(&mut self) {
        let Some(mut d) = self.dialog.take() else {
            return;
        };
        let name = d.name.text.clone();
        let pane = &self.panes[d.side];
        if !matches!(d.prompt, Prompt::Remove | Prompt::History) {
            if let Err(err) = backend::validate_name(&name) {
                d.error = err;
            } else if pane.entries.iter().any(|e| e.name == name) {
                d.error = "同名文件或文件夹已存在".into();
            }
            if !d.error.is_empty() {
                self.dialog = Some(d);
                return;
            }
        }
        let action = match (d.prompt, d.item) {
            (Prompt::Mkdir, _) => Action::Mkdir(name),
            (Prompt::Create, _) => Action::Create(name),
            (Prompt::Rename, Some(e)) => Action::Rename(e, name),
            (Prompt::Remove, Some(_)) if !pane.marked.is_empty() => Action::Batch(
                pane.marked_items()
                    .into_iter()
                    .map(Action::Remove)
                    .collect(),
            ),
            (Prompt::Remove, Some(e)) => Action::Remove(e),
            _ => return,
        };
        self.request(d.side, pane.path.clone(), action);
    }

    pub fn key(&mut self, e: &KeyEvent, tx: &mut Tx) -> bool {
        if self.document.is_some() {
            return self.document_key(e);
        }
        if let Some(d) = &self.dialog {
            if e.key == Key::Escape {
                self.dialog = None;
                tx.blur();
                return true;
            }
            if e.key == Key::Enter && !matches!(d.prompt, Prompt::History | Prompt::Remove) {
                self.accept();
                return true;
            }
            return false;
        }
        if let Some(key) = tx.focused() {
            for side in 0..=usize::from(self.remote) {
                if key == format!("files-{side}-path") || key == format!("files-{side}-filter") {
                    self.active = side;
                    if e.key == Key::Escape {
                        let p = &mut self.panes[side];
                        if key.ends_with("-path") {
                            p.address = TextEdit::new(&p.path);
                        } else {
                            p.filter = TextEdit::new("");
                        }
                        p.error = false;
                        p.status.clear();
                        tx.blur();
                        return true;
                    }
                    break;
                }
            }
        }
        let side = self.active;
        if e.is_command('l') || (e.is_command('f') && !e.mods.shift) {
            let field = if e.is_command('l') { "path" } else { "filter" };
            tx.focus_when_shown(format!("files-{side}-{field}"), true);
            return true;
        }
        if e.is_command('r') || e.key == Key::Function(5) {
            self.request(side, self.panes[side].path.clone(), Action::Read);
            return true;
        }
        if tx.focused().is_some() {
            return false;
        }
        let p = &mut self.panes[side];
        match e.key {
            Key::Left | Key::Right if self.remote => self.active = usize::from(e.key == Key::Right),
            Key::Up | Key::Down => {
                let query = p.filter.text.to_lowercase();
                let matches = |i: &usize| p.visible(&p.entries[*i], &query);
                let selection = if e.key == Key::Up {
                    (0..p.selected.unwrap_or(p.entries.len()))
                        .rev()
                        .find(matches)
                } else {
                    (p.selected.map_or(0, |i| i + 1)..p.entries.len()).find(matches)
                };
                if let Some(i) = selection {
                    p.selected = Some(i);
                    tx.scroll_into_view(format!("files-{side}-rows/file-{i}"));
                }
            }
            Key::Enter
                if p.selected()
                    .is_some_and(|i| i.directory() || i.kind == Kind::Link) =>
            {
                let name = p.selected().unwrap().name.clone();
                self.enter(side, &name);
            }
            Key::Backspace if !e.mods.cmd && !p.path.is_empty() => self.enter(side, ".."),
            Key::Delete | Key::Backspace if p.selected().is_some() => {
                self.prompt(side, Prompt::Remove, tx)
            }
            Key::Function(2) if p.selected().is_some() => self.prompt(side, Prompt::Rename, tx),
            Key::Command('n') if e.mods.shift => self.prompt(side, Prompt::Mkdir, tx),
            Key::Escape if p.selected.is_some() => p.selected = None,
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) fn check_loopback(
    mut b: Bookmark,
    socket: Option<PathBuf>,
    env: HashMap<String, String>,
    root: &std::path::Path,
) {
    let local = root.join("local");
    std::fs::create_dir(&local).unwrap();
    b.local_dir = local.to_str().unwrap().to_owned();
    std::fs::write(local.join("test-upload.txt"), b"native-file-upload").unwrap();
    let mut f = open(b, String::new(), socket, env, Arc::new(|| {}));
    tests::wait(&mut f);
    for (side, name) in [(1, "proof.txt"), (0, "test-upload.txt")] {
        let p = &mut f.panes[side];
        p.selected = Some(
            p.entries
                .iter()
                .position(|entry| entry.name == name)
                .unwrap(),
        );
        f.transfer(side);
        tests::wait(&mut f);
    }
    assert_eq!(
        std::fs::read(local.join("proof.txt")).unwrap(),
        b"electerm-native-sftp\n"
    );
    assert_eq!(
        std::fs::read(root.join("remote/test-upload.txt")).unwrap(),
        b"native-file-upload"
    );
}

#[cfg(feature = "snapshots")]
pub fn preview() -> Files {
    let (jobs, _rx) = mpsc::channel();
    let (_tx, results) = mpsc::channel();
    let mut f = Files {
        panes: [
            Pane::new("本地".into(), ""),
            Pane::new("远程 · demo@192.0.2.11:22".into(), ""),
        ],
        remote: true,
        document: None,
        pending_doc: None,
        dialog: None,
        jobs,
        results,
        closed: Arc::default(),
        progress: Arc::default(),
        active: 0,
        transferring: false,
        unit: "si".into(),
    };
    for (side, path, names) in [
        (
            0,
            "/Users/demo",
            vec![
                "Desktop",
                "Documents",
                "Downloads",
                "Library",
                "Movies",
                "Music",
                "Pictures",
                "Public",
                "notes.md",
            ],
        ),
        (
            1,
            "/home/demo",
            vec![
                ".config",
                "backups",
                "bin",
                "logs",
                "projects",
                "README.md",
                "config.json",
                "data.tar.gz",
                "start.sh",
            ],
        ),
    ] {
        let entries = names
            .into_iter()
            .enumerate()
            .map(|(i, name)| {
                let directory = !name[1..].contains('.');
                Entry {
                    name: name.into(),
                    kind: if directory {
                        Kind::Directory
                    } else {
                        Kind::File
                    },
                    size: if name == "data.tar.gz" {
                        17_536_123
                    } else {
                        (i + 1) as u64 * 617
                    },
                    modified: 1_798_880_000 - i as i64 * 524_182,
                    mode: Some(if directory || name.ends_with(".sh") {
                        0o755
                    } else {
                        0o644
                    }),
                }
            })
            .collect();
        let p = &mut f.panes[side];
        p.hidden = true;
        p.apply(Update {
            side,
            result: Ok(Listing {
                path: path.into(),
                entries,
            }),
            message: String::new(),
        });
    }
    f.panes[1].selected = Some(5);
    f
}
