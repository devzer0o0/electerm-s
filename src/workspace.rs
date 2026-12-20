use crate::{
    Page, State,
    editor::Editor,
    model::{self, Bookmark, Visit},
    preferences::Config,
    transport,
};
use rune::{FileDialogOptions, TextEdit, Tx};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, fs, io, path::Path};

#[derive(Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Workspace {
    pub config: Config,
    pub bookmarks: Vec<Bookmark>,
    pub groups: Vec<String>,
    pub group_colors: std::collections::BTreeMap<String, String>,
    pub collapsed: BTreeSet<String>,
    pub history: Vec<Visit>,
    pub archive_ids: Vec<String>,
    pub by_frequency: bool,
    pub order: u8,
    pub sessions: Vec<Bookmark>,
}

pub fn lock(path: &Path) -> io::Result<fs::File> {
    let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(dir)?;
    let file = fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join("workspace.lock"))?;
    file.try_lock()?;
    Ok(file)
}

impl Workspace {
    pub fn read(path: &Path) -> io::Result<Self> {
        let file = match fs::File::open(path) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e),
        };
        let data: Self = serde_json::from_reader(file)?;
        let mut ids = BTreeSet::new();
        for b in &data.bookmarks {
            if b.validate().is_err() || b.id.is_empty() || !ids.insert(&b.id) {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "书签数据无效"));
            }
        }
        Ok(data)
    }
}

pub fn unique_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};
    static COUNT: AtomicU64 = AtomicU64::new(0);
    format!(
        "et-{:x}-{:x}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos(),
        COUNT.fetch_add(1, Ordering::Relaxed)
    )
}

impl State {
    pub fn save(&mut self) {
        if self.preview || self.restoring {
            return;
        }
        let Some(file) = self.path.as_ref() else {
            self.notice = "未写入。请先检查原生版数据目录或工作区文件".into();
            return;
        };
        let record = Workspace {
            config: self.config.clone(),
            bookmarks: self.bookmarks.clone(),
            groups: self.groups.clone(),
            group_colors: self.group_colors.clone(),
            collapsed: self.collapsed.clone(),
            history: self.history.clone(),
            archive_ids: self.archive_ids.clone(),
            by_frequency: self.by_frequency,
            order: self.order,
            sessions: if self.config.restore {
                self.sessions.iter().map(|t| t.bookmark.clone()).collect()
            } else {
                vec![]
            },
        };
        if let Err(e) = model::write(file, &record) {
            self.notice = format!("保存失败 · {e}");
            return;
        }
        // Only visit-specific credentials are owned by the history list.
        // Keep a live session's references until its tab is also closed.
        self.visit_credentials.retain(|id| {
            if self.history.iter().any(|v| v.tab.id == *id)
                || self.sessions.iter().any(|s| s.bookmark.id == *id)
            {
                return true;
            }
            transport::remember(id, "").is_err() || crate::identity::remove_if_present(id).is_err()
        });
    }
    pub fn navigate(&mut self, page: Page) {
        if self.page != page {
            self.prefs.reset();
        }
        self.archive = None;
        self.page = page;
        self.tree.focused = false;
        self.menu = false;
        self.sidebar = false;
        self.notice.clear();
        self.group_edit = None;
    }
    pub fn toggle_menu(&mut self) {
        self.menu = !self.menu;
        self.sidebar = false;
    }
    pub fn toggle_sidebar(&mut self) {
        if self.page != Page::Main {
            self.navigate(Page::Main);
        }
        if self.config.pinned {
            self.config.pinned = false;
            self.sidebar = false;
            self.save()
        } else {
            self.sidebar = !self.sidebar;
        }
        self.menu = false;
    }
    pub fn new_bookmark(&mut self) {
        self.edit(Bookmark {
            group: self.group.clone(),
            color: self
                .group_colors
                .get(&self.group)
                .cloned()
                .unwrap_or_else(|| "#24292e".into()),
            ..Bookmark::default()
        });
    }
    pub fn edit(&mut self, mut b: Bookmark) {
        if let Some(current) = self
            .bookmarks
            .iter()
            .find(|x| x.id == b.id && x.same_target(&b))
        {
            b = current.clone();
        } else {
            b.id.clear();
            b.login_id = None;
        }
        let steps = match crate::login::load(&b) {
            Ok(v) => v,
            Err(e) => {
                self.notice = e;
                return;
            }
        };
        self.edit_loaded(b, steps);
    }
    fn edit_loaded(&mut self, mut b: Bookmark, steps: Vec<crate::login::Step>) {
        if !self.groups.contains(&b.group) {
            b.group = self.group.clone();
        }
        self.group = b.group.clone();
        self.navigate(Page::Bookmarks);
        self.editing = b.id.clone();
        self.pending_focus = true;
        (self.wake)();
        self.editor = Editor::new(&b);
        if let Some(src) = self.bookmarks.iter().find(|v| v.id == b.options.profile) {
            self.editor.profile_name = src.caption()
        }
        self.editor.populate(steps);
    }
    pub fn expand_all(&mut self) {
        if self.collapsed.is_empty() {
            self.collapsed.extend(self.groups.iter().cloned());
        } else {
            self.collapsed.clear();
        }
        self.save();
    }
    pub fn group_dialog(&mut self, rename: bool, tx: &mut Tx) {
        self.tree.remove_confirm = false;
        self.tree.color = TextEdit::new(if rename {
            self.group_colors
                .get(&self.group)
                .cloned()
                .unwrap_or_default()
        } else {
            String::new()
        });
        self.tree.symbol = TextEdit::new(if rename {
            self.config
                .symbols
                .get(&self.group)
                .cloned()
                .unwrap_or_default()
        } else {
            String::new()
        });
        self.group_edit = Some(rename);
        self.group_input = TextEdit::new(if rename { self.group.as_str() } else { "" });
        tx.focus_when_shown("group-input", false);
    }
    pub fn apply_group(&mut self) {
        self.change_group()
    }
    pub fn store_bookmark(
        &mut self,
        mut b: Bookmark,
        password: String,
        steps: Vec<crate::login::Step>,
        modified: bool,
    ) -> bool {
        if let Err(e) = b.validate() {
            self.notice = e;
            return false;
        }
        if !self.groups.contains(&b.group) {
            b.group = self.group.clone();
        }
        let old = self.bookmarks.iter().position(|prev| prev.id == b.id);
        // A changed destination must not inherit the previous target's password.
        let import_key = self.editor.import_key && !b.private_key.is_empty();
        if import_key
            && (!password.is_empty() || !b.options.profile.is_empty() || !b.ssh_config.is_empty())
        {
            self.notice = "仅支持无口令私钥导入，带口令的密钥请使用文件路径".into();
            return false;
        }
        let changed = import_key
            || old.is_some_and(|i| !self.bookmarks[i].same_target(&b) || !password.is_empty());
        if b.keychain_key && (old.is_none() || changed) {
            self.notice = "凭据或目标发生变化，请重新选择私钥文件".into();
            return false;
        }
        if old.is_none() || changed {
            b.id = unique_id();
        }
        if import_key && !self.preview {
            let path = std::mem::take(&mut b.private_key);
            b.keychain_key = true;
            if let Err(e) = crate::identity::store_file(&b, Path::new(&path)) {
                crate::identity::forget(&b);
                self.notice = e;
                return false;
            }
        }
        if !password.is_empty()
            && !self.preview
            && let Err(e) = transport::remember(&b.id, &password)
        {
            self.notice = e;
            return false;
        }
        let replace_program = modified || changed || old.is_none();
        if replace_program && !self.preview {
            match crate::login::store(&b, &steps) {
                Ok(id) => b.login_id = Some(id),
                Err(e) => {
                    if import_key {
                        crate::identity::forget(&b);
                    }
                    if !password.is_empty() {
                        let _ = transport::remember(&b.id, "");
                    }
                    self.notice = e;
                    return false;
                }
            }
        }
        let previous = if let Some(i) = old {
            Some(std::mem::replace(&mut self.bookmarks[i], b.clone()))
        } else {
            self.bookmarks.push(b.clone());
            None
        };
        let startup = self.config.on_start_sessions.clone();
        let update_profiles = previous
            .as_ref()
            .is_some_and(|p| changed && p.same_target(&b));
        if update_profiles && let Some(prev) = &previous {
            for v in &mut self.bookmarks {
                if v.options.profile == prev.id {
                    v.options.profile = b.id.clone()
                }
            }
        }
        if changed && let Some(prev) = &previous {
            for id in &mut self.config.on_start_sessions {
                if id == &prev.id {
                    id.clone_from(&b.id);
                }
            }
        }
        self.notice.clear();
        self.collapsed.remove(&b.group);
        self.save();
        if !self.notice.is_empty() {
            if import_key && !self.preview {
                crate::identity::forget(&b);
            }
            if update_profiles && let Some(prev) = &previous {
                for v in &mut self.bookmarks {
                    if v.options.profile == b.id {
                        v.options.profile = prev.id.clone()
                    }
                }
            }
            if !password.is_empty() && !self.preview {
                let _ = transport::remember(&b.id, "");
            }
            if replace_program && !self.preview {
                crate::login::forget(b.login_id.as_deref());
            }
            self.config.on_start_sessions = startup;
            if let (Some(i), Some(prev)) = (old, previous) {
                self.bookmarks[i] = prev;
            } else {
                self.bookmarks.pop();
            }
            return false;
        }
        if replace_program
            && !self.preview
            && let Some(prev) = &previous
        {
            crate::login::forget(prev.login_id.as_deref());
        }
        if changed
            && !self.preview
            && let Some(prev) = previous
        {
            crate::identity::forget(&prev);
            let _ = transport::remember(&prev.id, "");
        }
        self.edit_loaded(b, steps);
        true
    }
    pub fn delete_bookmark(&mut self, id: &str) {
        if let Some(index) = self.bookmarks.iter().position(|b| b.id == id) {
            let b = self.bookmarks.remove(index);
            let startup = self.config.on_start_sessions.clone();
            self.config.on_start_sessions.retain(|entry| entry != id);
            self.notice.clear();
            self.save();
            if !self.notice.is_empty() {
                self.config.on_start_sessions = startup;
                self.bookmarks.insert(index, b);
                return;
            }
            self.new_bookmark();
            if !self.preview {
                crate::identity::forget(&b);
                crate::login::forget(b.login_id.as_deref());
            }
            if !self.preview
                && let Err(e) = transport::remember(id, "")
            {
                self.notice = e;
            }
        }
    }

    pub fn bookmark_file(&mut self, export: bool, tx: &mut Tx) {
        let options = FileDialogOptions {
            title: if export {
                "导出书签（不含密码）"
            } else {
                "导入书签"
            }
            .into(),
            file_name: export.then(|| "electerm-bookmarks.json".into()),
            add_to_recent: false,
            ..Default::default()
        }
        .filter("JSON", &["json"]);
        if export {
            tx.save_file(options,|s:&mut State,result,_|match result{
                Ok(Some(path))=>{
                    let chosen=|b:&Bookmark|!s.tree.multi||s.tree.selected.is_empty()||s.tree.selected.contains(&b.id);
                    let groups:Vec<_>=s.groups.iter().enumerate().filter(|(_,g)| !s.tree.multi || s.tree.selected.is_empty() || s.bookmarks.iter().any(|b|chosen(b) && crate::tree::within(&b.group,g))).map(|(i,g)|{
                        let ids:Vec<_>=s.bookmarks.iter().filter(|b|chosen(b) && &b.group==g).map(|b|&b.id).collect();
                        serde_json::json!({"id":format!("group-{i}"),"title":g,"color":s.group_colors.get(g),"symbol":s.config.symbols.get(g),"bookmarkIds":ids,"bookmarkGroupIds":[]})
                    }).collect();
                    let mut bookmarks=s.bookmarks.iter().filter(|b|chosen(b)).cloned().collect::<Vec<_>>();
                    for b in &mut bookmarks {b.login_id=None;b.options=Default::default();}
                    s.notice=match model::write(&path,&serde_json::json!({"bookmarks":bookmarks,"bookmarkGroups":groups})){
                        Ok(_)=>"已导出书签，不含密码".into(),Err(e)=>format!("导出失败 · {e}")};
                }
                Err(e)=>s.notice=format!("导出失败 · {e}"),_=>{}
            });
        } else {
            tx.open_file(options, |s: &mut State, result, _| match result {
                Ok(Some(path)) => match crate::imports::from_json(&path) {
                    Ok(import) => {
                        s.notice.clear();
                        s.import = Some(import)
                    }
                    Err(e) => s.notice = format!("导入失败 · {e}"),
                },
                Err(e) => s.notice = format!("导入失败 · {e}"),
                _ => {}
            });
        }
    }
}

#[cfg(test)]
fn load_bookmarks(path: &Path) -> Result<Vec<Bookmark>, String> {
    let data = serde_json::from_reader(fs::File::open(path).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    Ok(parse_bookmarks(&data)?
        .into_iter()
        .map(|(_, b)| b)
        .collect())
}
pub fn parse_bookmarks(data: &serde_json::Value) -> Result<Vec<(String, Bookmark)>, String> {
    let items = match data.get("bookmarks").unwrap_or(data) {
        serde_json::Value::Array(items) => items.as_slice(),
        item @ serde_json::Value::Object(_)
            if item.get("host").is_some() || item["type"] == "local" =>
        {
            std::slice::from_ref(item)
        }
        _ => return Err("缺少 bookmarks".into()),
    };
    let groups = data.get("bookmarkGroups").and_then(|g| g.as_array());
    let mut result = Vec::new();
    for item in items {
        let kind = item
            .get("type")
            .or(item.get("termType"))
            .and_then(|v| v.as_str())
            .unwrap_or("ssh");
        if !matches!(kind, "local" | "ssh" | "ftp" | "remote")
            || item.get("url").is_some()
            || item.get("path").is_some()
        {
            continue;
        }
        if item
            .get("termType")
            .and_then(|v| v.as_str())
            .is_some_and(|v| v != kind && !(kind == "remote" && v == "ssh"))
        {
            continue;
        }
        if item
            .get("connectionHoppings")
            .and_then(|v| v.as_array())
            .is_some_and(|a| !a.is_empty())
        {
            return Err("请先核对包含跳板机的书签，未执行导入".into());
        }
        let mut value = item.clone();
        if let Some(port) = item.get("port").and_then(|p| p.as_str()) {
            value["port"] = port.parse::<u16>().map_err(|_| "端口无效")?.into();
        }
        let mut b: Bookmark = serde_json::from_value(value).map_err(|e| e.to_string())?;
        b.kind = if kind == "remote" { "ssh" } else { kind }.into();
        if kind == "ftp" && item.get("port").is_none() {
            b.port = 21;
        }
        // A portable file cannot select a local executable, agent or identity.
        b.login_id = None;
        b.agent_forward = false;
        b.x11 = false;
        if b.kind == "ftp"
            && b.username.is_empty()
            && let Some(user) = item["user"].as_str()
        {
            b.username = user.into();
        }
        if b.local_dir.is_empty()
            && let Some(dir) = item["startDirectoryLocal"].as_str()
        {
            b.local_dir = dir.into();
        }
        if b.remote_dir.is_empty()
            && let Some(dir) = item["startDirectory"].as_str()
        {
            b.remote_dir = dir.into();
        }
        b.options = Default::default();
        b.ssh_config.clear();
        b.shell.clear();
        b.agent_path.clear();
        b.private_key.clear();
        b.keychain_key = false;
        b.jump_host.clear();
        b.ssh_tunnels.clear();
        b.agent_identity.clear();
        if let Some(name) = groups
            .and_then(|groups| {
                groups.iter().find(|g| {
                    g["bookmarkIds"]
                        .as_array()
                        .is_some_and(|arr| arr.iter().any(|id| id.as_str() == Some(&b.id)))
                })
            })
            .and_then(|g| g["title"].as_str())
        {
            b.group = name.to_owned();
        }
        if b.group.is_empty() {
            b.group = "默认".into()
        }
        if b.group.len() > 512
            || b.group.split('/').count() > 16
            || b.group.chars().any(char::is_control)
        {
            return Err("分类路径无效".into());
        }
        let old = std::mem::replace(&mut b.id, unique_id());
        b.validate()?;
        result.push((old, b));
    }
    Ok(result)
}
#[test]
fn importing_never_reuses_identity_or_launch_options() {
    let tmp = tempfile::NamedTempFile::new().unwrap();
    fs::write(tmp.path(),r#"{"bookmarks":[{"id":"old","host":"example.test","type":"ssh","password":"secret","privateKeyPath":"x","shell":"x"},{"type":"rdp","host":"server"}],"bookmarkGroups":[{"title":"group","bookmarkIds":["old"]}]}"#).unwrap();
    let data = load_bookmarks(tmp.path()).unwrap();
    assert_eq!(data.len(), 1);
    assert_eq!(data[0].group, "group");
    assert_ne!(data[0].id, "old");
    assert!(data[0].shell.is_empty() && data[0].private_key.is_empty());
    assert!(!serde_json::to_string(&data).unwrap().contains("secret"));
}

#[test]
fn single_legacy_json_preserves_ftp_user_and_drops_program_references() {
    let tmp = tempfile::NamedTempFile::new().unwrap();
    fs::write(tmp.path(),r#"{"type":"ftp","host":"ftp.test","user":"demo","secure":true,"startDirectory":"/work","loginId":"foreign","agentForward":true,"x11":true}"#).unwrap();
    let books = load_bookmarks(tmp.path()).unwrap();
    assert_eq!(books.len(), 1);
    let b = &books[0];
    assert_eq!(b.username, "demo");
    assert_eq!(b.port, 21);
    assert_eq!(b.remote_dir, "/work");
    assert!(b.secure && b.login_id.is_none() && !b.agent_forward && !b.x11);
}
#[test]
fn only_one_workspace_writer() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("workspace.json");
    let writer = lock(&path).unwrap();
    assert!(lock(&path).is_err());
    drop(writer);
    assert!(lock(&path).is_ok());
}
