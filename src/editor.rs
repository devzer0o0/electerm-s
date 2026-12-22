//! Native bookmark form. Text edits live only in this draft. Each action
//! snapshots the current fields before handing off to the workspace/session.
mod connection;
mod fields;
mod menu;

use crate::{State, login::Step, model::Bookmark, ui::*};

struct ScriptRow {
    expect: bool,
    delay: TextEdit,
    script: TextEdit,
    prompt: TextEdit,
    response: TextEdit,
}
impl Default for ScriptRow {
    fn default() -> Self {
        Self {
            expect: false,
            delay: TextEdit::new("500"),
            script: TextEdit::new(""),
            prompt: TextEdit::new(""),
            response: TextEdit::new("").secure(),
        }
    }
}
impl ScriptRow {
    fn from_step(step: &Step) -> Self {
        match step {
            Step::Command { delay, script } => Self {
                delay: TextEdit::new(delay.to_string()),
                script: TextEdit::new(script),
                ..Default::default()
            },
            Step::Expect { prompt, response } => Self {
                expect: true,
                prompt: TextEdit::new(prompt),
                response: TextEdit::new(response).secure(),
                ..Default::default()
            },
        }
    }
}
use rune::{Color, El, ScrollSpec, SecretInput, TextEdit, Tx, col, el, row};

const SURFACE: u32 = 0x2e3338;
const ACCENT: u32 = 0x0077b3;
const PLACEHOLDER: u32 = 0x515157;
const WHITE: u32 = 0xffffff;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Tab {
    Auth,
    Advanced,
    Tunnel,
    Jump,
}

#[derive(Clone, Copy, PartialEq)]
enum Auth {
    Password,
    Key,
    Config,
}

#[derive(Clone, Copy, PartialEq)]
enum Menu {
    Group,
    Color,
    Share,
    Delete,
}

pub struct Editor {
    draft: Bookmark,
    tab: Tab,
    auth: Auth,
    menu: Option<Menu>,
    focus: Option<String>,
    title: TextEdit,
    color: TextEdit,
    host: TextEdit,
    username: TextEdit,
    password: TextEdit,
    // A non-empty password draft means "replace the credential" on save.
    // Never put a revealed Keychain value in that draft.
    saved_password: Option<SecretInput>,
    port: TextEdit,
    pub import_key: bool,
    private_key: TextEdit,
    ssh_config: TextEdit,
    local_dir: TextEdit,
    remote_dir: TextEdit,
    agent_path: TextEdit,
    agent_identity: TextEdit,
    description: TextEdit,
    jump_host: TextEdit,
    shell: TextEdit,
    tunnels: Vec<TextEdit>,
    scripts: Vec<ScriptRow>,
    original: Vec<Step>,
    term: TextEdit,
    font_family: TextEdit,
    font_size: TextEdit,
    keepalive: TextEdit,
    dns: Option<std::sync::mpsc::Receiver<(String, Vec<String>)>>,
    candidates: Vec<String>,
    encoding: TextEdit,
    background: TextEdit,
    certificate: TextEdit,
    pub profile_name: String,
    profile: TextEdit,
    algorithms: TextEdit,
    variables: TextEdit,
    proxy: TextEdit,
    watcher: TextEdit,
    shell_args: TextEdit,
    ftp_proxy: TextEdit,
    env_lang: TextEdit,
}
impl Default for Editor {
    fn default() -> Self {
        Self::new(&Bookmark::default())
    }
}
impl Editor {
    pub fn set_group(&mut self, g: &str) {
        self.draft.group = g.into()
    }
    pub fn dismiss(&mut self) -> bool {
        if self.menu.take().is_some() {
            return true;
        }
        let visible = self.password_visible();
        self.hide_password();
        visible
    }
    fn password_visible(&self) -> bool {
        self.saved_password.is_some() || self.password.is_revealed()
    }
    pub fn hide_password(&mut self) {
        self.saved_password = None;
        self.password.set_revealed(false);
    }
    fn read_saved_password(
        &self,
        bookmarks: &[Bookmark],
        read: impl FnOnce(&str) -> Result<String, String>,
    ) -> Result<String, String> {
        if self.draft.id.is_empty() {
            return Err("请先输入口令".into());
        }
        let b = self.snapshot()?;
        if b.kind == "local" || !bookmarks.iter().any(|v| v.id == b.id && v.same_target(&b)) {
            return Err("连接目标已更改，请重新打开原书签查看口令".into());
        }
        let value = read(b.credential_id(bookmarks)?)?;
        if value.is_empty() {
            return Err("此书签未保存口令".into());
        }
        Ok(value)
    }
    fn password_for_copy(
        &self,
        bookmarks: &[Bookmark],
        read: impl FnOnce(&str) -> Result<String, String>,
        use_selection: bool,
    ) -> Result<String, String> {
        let extract = |value: &str, (start, end): (usize, usize)| {
            if use_selection && start < end {
                value[start..end].to_owned()
            } else {
                value.to_owned()
            }
        };
        if let Some(saved) = &self.saved_password {
            return Ok(saved.expose_secret(|v| extract(v, saved.selection_range())));
        }
        if !self.password.text.is_empty() {
            return Ok(extract(&self.password.text, self.password.range()));
        }
        // Only the dedicated button may fetch a hidden password from Keychain.
        if use_selection || self.password.is_revealed() {
            return Err("请先输入口令".into());
        }
        self.read_saved_password(bookmarks, read)
    }
    fn toggle_password(
        &mut self,
        bookmarks: &[Bookmark],
        read: impl FnOnce(&str) -> Result<String, String>,
    ) -> Result<(), String> {
        if self.password_visible() {
            self.hide_password();
        } else if !self.password.text.is_empty() || self.draft.id.is_empty() {
            self.password.set_revealed(true);
        } else {
            let mut saved = SecretInput::new(self.read_saved_password(bookmarks, read)?);
            saved.set_revealed(true);
            self.saved_password = Some(saved);
        }
        Ok(())
    }
    pub fn initial_focus(&self) -> &'static str {
        if self.draft.kind == "local" {
            "bookmark-title"
        } else {
            "bookmark-host"
        }
    }
    pub fn new(b: &Bookmark) -> Self {
        Self {
            draft: b.clone(),
            tab: Tab::Auth,
            menu: None,
            auth: if b.keychain_key || !b.private_key.is_empty() {
                Auth::Key
            } else if !b.ssh_config.is_empty() {
                Auth::Config
            } else {
                Auth::Password
            },
            focus: Some(if b.kind == "local" { "title" } else { "host" }.into()),
            title: TextEdit::new(&b.title),
            color: TextEdit::new(&b.color),
            host: TextEdit::new(&b.host),
            username: TextEdit::new(&b.username),
            password: TextEdit::new("").secure(),
            saved_password: None,
            port: TextEdit::new(b.port.to_string()),
            import_key: false,
            private_key: TextEdit::new(&b.private_key),
            ssh_config: TextEdit::new(&b.ssh_config),
            local_dir: TextEdit::new(&b.local_dir),
            remote_dir: TextEdit::new(&b.remote_dir),
            agent_path: TextEdit::new(&b.agent_path),
            agent_identity: TextEdit::new(&b.agent_identity),
            description: TextEdit::new(&b.description),
            jump_host: TextEdit::new(&b.jump_host),
            shell: TextEdit::new(&b.shell),
            tunnels: b.ssh_tunnels.iter().map(TextEdit::new).collect(),
            term: TextEdit::new(&b.term),
            font_family: TextEdit::new(&b.font_family),
            font_size: TextEdit::new(b.font_size.map(|n| n.to_string()).unwrap_or_default()),
            keepalive: TextEdit::new(
                b.keepalive_interval
                    .map(|n| n.to_string())
                    .unwrap_or_default(),
            ),
            dns: None,
            candidates: vec![],
            encoding: TextEdit::new(&b.options.encoding),
            background: TextEdit::new(&b.options.background),
            certificate: TextEdit::new(&b.options.certificate),
            profile_name: String::new(),
            profile: TextEdit::new(&b.options.profile),
            algorithms: TextEdit::new(&b.options.algorithms),
            variables: TextEdit::new(&b.options.variables),
            proxy: TextEdit::new(&b.options.proxy),
            watcher: TextEdit::new(&b.options.watcher),
            shell_args: TextEdit::new(&b.options.shell_args),
            ftp_proxy: TextEdit::new(&b.options.ftp_proxy),
            env_lang: TextEdit::new(&b.env_lang),
            scripts: vec![ScriptRow::default()],
            original: vec![],
        }
    }
    pub fn populate(&mut self, steps: Vec<Step>) {
        if !steps.is_empty() {
            self.scripts = steps.iter().map(ScriptRow::from_step).collect();
        }
        self.original = steps;
    }
    fn steps(&self, b: &Bookmark) -> Result<Vec<Step>, String> {
        let mut steps = vec![];
        for row in &self.scripts {
            if row.expect {
                steps.push(Step::Expect {
                    prompt: row.prompt.text.clone(),
                    response: row.response.text.clone(),
                });
            } else if !row.script.text.trim().is_empty() {
                steps.push(Step::Command {
                    delay: row
                        .delay
                        .text
                        .trim()
                        .parse()
                        .map_err(|_| "延时必须在 1 至 65535 ms 之间")?,
                    script: row.script.text.clone(),
                });
            }
        }
        crate::login::validate(b, &steps)?;
        if !self.original.is_empty()
            && !steps.is_empty()
            && (!b.same_target(&self.draft) || b.shell != self.draft.shell)
        {
            return Err("登录脚本绑定原目标，请先清空脚本再更换连接目标".into());
        }
        Ok(steps)
    }
    fn switch_kind(&mut self, kind: &str) {
        if self.draft.kind == kind || !self.draft.id.is_empty() {
            return;
        }
        let mut b = Bookmark {
            kind: kind.into(),
            group: self.draft.group.clone(),
            title: self.title.text.clone(),
            color: self.draft.color.clone(),
            ..Bookmark::default()
        };
        if kind == "ftp" {
            b.port = 21;
        }
        *self = Self::new(&b);
    }
    fn set_auth(&mut self, auth: Auth) {
        if self.auth != auth {
            self.hide_password();
            self.auth = auth;
            self.import_key = false;
            self.profile = TextEdit::new("");
            self.profile_name.clear();
            self.password = TextEdit::new("").secure();
        }
    }
    fn snapshot(&self) -> Result<Bookmark, String> {
        let mut b = self.draft.clone();
        b.options.encoding = self.encoding.text.trim().into();
        b.options.background = self.background.text.trim().into();
        b.options.certificate = self.certificate.text.trim().into();
        b.options.profile = self.profile.text.trim().into();
        b.options.algorithms = self.algorithms.text.trim().into();
        b.options.variables = self.variables.text.trim().into();
        b.options.proxy = self.proxy.text.trim().into();
        b.options.watcher = self.watcher.text.trim().into();
        b.options.shell_args = self.shell_args.text.trim().into();
        b.options.ftp_proxy = self.ftp_proxy.text.trim().into();
        b.title = self.title.text.trim().into();
        b.description = self.description.text.clone();
        b.local_dir = self.local_dir.text.trim().into();
        b.term = self.term.text.trim().into();
        b.font_family = self.font_family.text.trim().into();
        b.env_lang = self.env_lang.text.trim().into();
        let size = self.font_size.text.trim();
        b.font_size = (!size.is_empty())
            .then(|| size.parse().map_err(|_| "字号必须为整数"))
            .transpose()?;
        let interval = self.keepalive.text.trim();
        b.keepalive_interval = (!interval.is_empty())
            .then(|| interval.parse().map_err(|_| "保活间隔必须为整数"))
            .transpose()?;
        if b.kind == "local" {
            b.shell = self.shell.text.trim().into();
            return Ok(b);
        }
        b.host = self.host.text.trim().into();
        b.username = self.username.text.trim().into();
        b.port = self
            .port
            .text
            .trim()
            .parse::<u16>()
            .ok()
            .filter(|p| *p > 0)
            .ok_or("端口必须在 1 到 65535 之间")?;
        if let Some((user, host, port)) = crate::advanced::address(&b.host)? {
            b.host = host;
            if let Some(user) = user {
                b.username = user
            }
            if let Some(port) = port {
                b.port = port
            }
        }
        b.remote_dir = self.remote_dir.text.trim().into();
        if b.kind == "ssh" {
            b.agent_path = if b.use_agent {
                self.agent_path.text.trim().into()
            } else {
                String::new()
            };
            b.agent_identity = if b.use_agent {
                self.agent_identity.text.trim().into()
            } else {
                String::new()
            };
            b.jump_host = self.jump_host.text.trim().into();
            b.private_key = if self.auth == Auth::Key {
                self.private_key.text.trim().into()
            } else {
                String::new()
            };
            b.keychain_key &= self.auth == Auth::Key && b.private_key.is_empty();
            b.ssh_config = if self.auth == Auth::Config {
                self.ssh_config.text.trim().into()
            } else {
                String::new()
            };
            b.ssh_tunnels = self
                .tunnels
                .iter()
                .map(|edit| edit.text.trim())
                .filter(|t| !t.is_empty())
                .map(str::to_owned)
                .collect();
            // Paths are persisted in the workspace and can be shared as JSON.
            // Never accept pasted PEM/OpenSSH private key material as a path.
            for text in [&b.private_key, &b.ssh_config, &b.agent_identity] {
                if text.contains("PRIVATE KEY-----") || text.contains(['\n', '\r', '\0']) {
                    return Err("请使用私钥文件路径，勿粘贴私钥内容".into());
                }
            }
        }
        Ok(b)
    }
    fn connection(&self) -> Result<(Bookmark, String), String> {
        let b = self.snapshot()?;
        b.validate()?;
        if self.auth == Auth::Key && b.private_key.is_empty() && !b.keychain_key {
            return Err("请选择私钥文件".into());
        }
        if self.auth == Auth::Config && b.ssh_config.is_empty() {
            return Err("请选择 OpenSSH 配置文件".into());
        }
        if !b.options.profile.is_empty() && !self.password.text.is_empty() {
            return Err("使用共享凭据时请留空密码".into());
        }
        if self.password.text.chars().any(char::is_control) {
            return Err("口令含控制字符".into());
        }
        Ok((b, self.password.text.clone()))
    }
}

fn password_reader(preview: bool) -> fn(&str) -> Result<String, String> {
    if preview {
        #[cfg(feature = "snapshots")]
        return |_| Ok("demo-only".into());
        #[cfg(not(feature = "snapshots"))]
        return |_| Err("预览模式不能读取口令".into());
    }
    crate::transport::credentials
}

fn copy_password(s: &mut State, tx: &mut Tx, use_selection: bool) {
    s.notice =
        match s
            .editor
            .password_for_copy(&s.bookmarks, password_reader(s.preview), use_selection)
        {
            Ok(value) => {
                let _ = tx.copy_secret(value, std::time::Duration::from_secs(30));
                "已复制口令，30 秒后自动清除".into()
            }
            Err(err) => err,
        };
}

pub fn copy_shortcut(s: &mut State, tx: &mut Tx) -> bool {
    if s.editor.menu.is_some() || !s.editor.password_visible() {
        return false;
    }
    let field = if s.editor.saved_password.is_some() {
        "bookmark-saved-password"
    } else {
        "bookmark-password"
    };
    if tx.focused() != Some(field) {
        return false;
    }
    copy_password(s, tx, true);
    true
}

#[derive(Clone, Copy, PartialEq)]
enum Action {
    Test,
    Connect,
    SaveNew,
    Save,
    SaveConnect,
}

fn perform(s: &mut State, action: Action) {
    s.editor.hide_password();
    let (b, password) = match s.editor.connection() {
        Ok(v) => v,
        Err(err) => {
            s.notice = err;
            return;
        }
    };
    match action {
        Action::Test => {
            if s.test_result.is_none() {
                s.test_connection(b, password)
            }
        }
        _ => {
            let steps = match s.editor.steps(&b) {
                Ok(v) => v,
                Err(e) => {
                    s.notice = e;
                    return;
                }
            };
            if action == Action::Connect {
                if let Err(e) = s.open_with_steps(b, password, steps) {
                    s.notice = e;
                }
                return;
            }
            let modified = steps != s.editor.original;
            if !s.store_bookmark(b, password, steps, modified) {
                return;
            }
            match action {
                Action::SaveNew => s.new_bookmark(),
                // Saving allocates or rotates the bookmark id. Use that id for
                // credential lookup and tab restoration, never the old draft.
                Action::SaveConnect => s.connect(s.editor.draft.clone(), String::new()),
                _ => s.notice = "已保存书签".into(),
            }
        }
    }
}

fn pill(id: &str, title: &str, width: f32, active: bool) -> El {
    control(format!("bookmark-{id}"), title)
        .size(width, 26.)
        .radius(6.)
        .fill(if active {
            c(PRIMARY)
        } else {
            Color::TRANSPARENT
        })
        .hover(c(if active { PRIMARY } else { 0x41464a }))
        .child(label(
            title,
            12.,
            if active { 500. } else { 450. },
            if active { WHITE } else { FG },
        ))
}
fn pills() -> El {
    row().h(32.).padding(3.).gap(2.).radius(8.).fill(c(SURFACE))
}

fn heading(e: &Editor, width: f32) -> El {
    let fresh = e.draft.id.is_empty();
    let mut title = row()
        .h(32.)
        .w_full()
        .center_y()
        .gap(8.)
        .child(icon("book", 20., PRIMARY))
        .child(
            label(
                if fresh {
                    "新建 书签"
                } else {
                    "编辑 书签"
                },
                20.,
                620.,
                FG,
            )
            .pt(3.),
        );
    if !fresh {
        title = title.child(
            row()
                .max_w(width * 0.45)
                .h(22.)
                .px(8.)
                .radius(5.)
                .center_y()
                .fill(c(SURFACE))
                .child(
                    label(e.draft.caption(), 12., 450., 0xbbbbbb)
                        .min_w(0.)
                        .shrink()
                        .truncate(),
                ),
        );
    }
    title = title.child(el().grow(1.));
    if !fresh {
        title = title.child(
            control("bookmark-delete", "删除书签")
                .size(32., 32.)
                .radius(3.)
                .hover(c(SURFACE))
                .child(icon("delete", 14., 0xbbbbbb))
                .on_press(|s: &mut State| s.editor.menu = Some(Menu::Delete)),
        );
    }
    title = title.child(
        control("bookmark-share", "复制")
            .size(32., 32.)
            .radius(3.)
            .hover(c(SURFACE))
            .child(icon("share-alt", 14., 0xbbbbbb))
            .on_press(|s: &mut State| s.editor.menu = Some(Menu::Share)),
    );
    let mut head = col().w_full().pt(8.).gap(10.).child(title);
    if fresh {
        let mut types = pills().key("bookmark-kinds").w(161.);
        for (kind, name, width) in [
            ("ssh", "Ssh/Sftp", 68.5),
            ("local", "本地", 44.),
            ("ftp", "Ftp", 38.5),
        ] {
            types = types.child(pill(kind, name, width, e.draft.kind == kind).on_press(
                move |s: &mut State, tx: &mut Tx| {
                    s.editor.switch_kind(kind);
                    tx.focus_when_shown(s.editor.initial_focus(), false);
                },
            ));
        }
        head = head.child(types);
    }
    let mut tabs = row().key("bookmark-tabs").w_full().h(32.).gap(4.);
    for (tab, name, width) in [
        (Tab::Auth, "身份验证", 80.),
        (Tab::Advanced, "高级", 52.),
        (Tab::Tunnel, "SSH隧道", 80.),
        (Tab::Jump, "跳板机", 66.),
    ] {
        if tab != Tab::Auth && e.draft.kind == "ftp"
            || matches!(tab, Tab::Jump | Tab::Tunnel) && e.draft.kind != "ssh"
        {
            continue;
        }
        let active = e.tab == tab;
        tabs = tabs.child(
            control(format!("bookmark-tab-{tab:?}"), name)
                .role("tab")
                .size(width, 32.)
                .radius(7.)
                .fill(if active {
                    c(SURFACE)
                } else {
                    Color::TRANSPARENT
                })
                .hover(c(SURFACE))
                .child(label(
                    name,
                    14.,
                    if active { 620. } else { 440. },
                    if active { WHITE } else { 0xbfbfbf },
                ))
                .on_press(move |s: &mut State| {
                    s.editor.hide_password();
                    s.editor.tab = tab;
                }),
        );
    }
    head.child(tabs).child(el().h(2.))
}

fn footer(s: &State, width: f32) -> El {
    let compact = width <= 540.;
    let mut line = row().w_full().gap(8.);
    let mut actions = col().px(2.).py(12.).gap(8.).w_full();
    for (action, id, icon_name, name, w) in [
        (Action::Test, "test", "experiment", "测试连接", 96.),
        (Action::Connect, "connect", "link", "连接", 68.),
        (Action::SaveNew, "save-new", "plus", "保存并新建", 110.),
        (Action::Save, "save", "save", "保存", 68.),
        (
            Action::SaveConnect,
            "save-connect",
            "thunderbolt",
            "保存并连接",
            110.,
        ),
    ] {
        let primary = action == Action::SaveConnect;
        let busy = action == Action::Test && s.test_result.is_some();
        let w = if compact {
            if primary {
                width - 4.
            } else {
                (width - 12.) / 2.
            }
        } else {
            w
        };
        let color = if primary { WHITE } else { 0xc3c3c3 };
        line = line.child(
            control(format!("bookmark-{id}"), name)
                .size(w, if compact { 36. } else { 32. })
                .gap(8.)
                .radius(3.)
                .fill(c(if primary { ACCENT } else { FIELD }))
                .border(1., c(if primary { ACCENT } else { LINE }))
                .hover(c(if primary { PRIMARY } else { 0x34343e }))
                .child(icon(if busy { "reload" } else { icon_name }, 14., color))
                .child(label(if busy { "测试中…" } else { name }, 14., 500., color))
                .on_press(move |s: &mut State| perform(s, action)),
        );
        if action == Action::Test && !compact {
            line = line.child(el().grow(1.));
        }
        if compact && matches!(action, Action::Connect | Action::Save) {
            actions = actions.child(line);
            line = row().w_full().gap(8.);
        }
    }
    actions.child(line)
}

pub fn view(s: &State, width: f32, height: f32) -> El {
    let e = &s.editor;
    let mut root =
        col()
            .key("bookmark-editor")
            .size(width, height)
            .on_unmount(|s: &mut State, _| {
                s.editor.hide_password();
                s.editor.menu = None;
            });
    let scroll = col()
        .key(format!(
            "bookmark-scroll-{}-{}-{:?}",
            e.draft.id, e.draft.kind, e.tab
        ))
        .grow(1.)
        .min_h(0.)
        .w_full()
        .scroll(ScrollSpec::default());
    // At the original 600pt window breakpoint even two stacked fields
    // wouldn't fit between the sticky heading and the three action rows.
    let head = heading(e, width);
    let card = fields::card(e, width);
    let actions = footer(s, width);
    root = if height <= 433. {
        root.child(scroll.child(head).child(card).child(el().h(14.)))
            .child(actions)
    } else {
        root.child(head)
            .child(scroll.child(card).child(el().h(14.)))
            .child(actions)
    };
    if let Some(menu) = e.menu {
        root = root.child(menu::view(s, menu, width));
    }
    root
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Editor {
        Editor::new(&Bookmark {
            host: "example.test".into(),
            username: "demo".into(),
            ..Default::default()
        })
    }

    #[test]
    fn viewing_saved_password_does_not_replace_or_forward_it() {
        for kind in ["ssh", "ftp"] {
            let b = Bookmark {
                id: "saved".into(),
                kind: kind.into(),
                ..sample().draft
            };
            let bookmarks = std::slice::from_ref(&b);
            let mut e = Editor::new(&b);
            assert!(!e.password_visible());
            e.toggle_password(bookmarks, |id| {
                assert_eq!(id, "saved");
                Ok("fixture-only".into())
            })
            .unwrap();
            let saved = e.saved_password.as_ref().unwrap();
            assert!(saved.is_revealed());
            saved.expose_secret(|v| assert_eq!(v, "fixture-only"));
            let (snapshot, password) = e.connection().unwrap();
            assert!(password.is_empty() && snapshot == b);
            e.toggle_password(bookmarks, |_| panic!()).unwrap();
            assert!(!e.password_visible());
            e.host = TextEdit::new("other.test");
            assert!(e.toggle_password(bookmarks, |_| panic!()).is_err());
            assert!(e.connection().unwrap().1.is_empty());
            e.password = TextEdit::new("replacement").secure();
            e.toggle_password(bookmarks, |_| panic!()).unwrap();
            assert!(e.password.is_revealed());
            e.hide_password();
            assert_eq!(e.connection().unwrap().1, "replacement");
        }
    }

    #[test]
    fn copying_a_password_respects_visibility_selection_and_target() {
        let b = Bookmark {
            id: "saved".into(),
            ..sample().draft
        };
        let bookmarks = std::slice::from_ref(&b);
        let mut e = Editor::new(&b);
        let read = |id: &str| {
            assert_eq!(id, "saved");
            Ok("a口令z".into())
        };
        let no_read = |_: &str| panic!("unexpected Keychain access");
        assert!(e.password_for_copy(bookmarks, no_read, true).is_err());
        assert_eq!(
            e.password_for_copy(bookmarks, read, false).unwrap(),
            "a口令z"
        );
        assert!(!e.password_visible() && e.password.text.is_empty());
        e.toggle_password(bookmarks, read).unwrap();
        e.saved_password.as_mut().unwrap().set_selection(1, 7);
        assert_eq!(
            e.password_for_copy(bookmarks, no_read, true).unwrap(),
            "口令"
        );
        assert_eq!(
            e.password_for_copy(bookmarks, no_read, false).unwrap(),
            "a口令z"
        );
        e.hide_password();
        e.host = TextEdit::new("other.test");
        assert!(e.password_for_copy(bookmarks, no_read, false).is_err());
        e.password = TextEdit::new("new").secure();
        assert_eq!(
            e.password_for_copy(bookmarks, no_read, false).unwrap(),
            "new"
        );
    }

    #[test]
    fn saved_password_uses_live_profile_and_handles_missing_or_denied_access() {
        let source = Bookmark {
            id: "source".into(),
            ..sample().draft
        };
        let mut b = Bookmark {
            id: "shared".into(),
            ..sample().draft
        };
        b.options.profile = source.id.clone();
        let mut e = Editor::new(&b);
        assert!(
            e.toggle_password(std::slice::from_ref(&b), |_| panic!())
                .is_err()
        );
        let bookmarks = [b, source];
        for result in [Ok(String::new()), Err("访问被拒绝".into())] {
            assert!(
                e.toggle_password(&bookmarks, |id| {
                    assert_eq!(id, "source");
                    result
                })
                .is_err()
            );
            assert!(!e.password_visible());
        }
        e.toggle_password(&bookmarks, |_| Ok("shared-fixture".into()))
            .unwrap();
        assert!(e.password_visible() && e.connection().unwrap().1.is_empty());
        e.set_auth(Auth::Key);
        assert!(!e.password_visible());
    }

    #[test]
    fn switching_protocol_resets_transport_and_secret() {
        let mut e = sample();
        e.title = TextEdit::new("服务器 1");
        e.password = TextEdit::new("do-not-copy").secure();
        e.tunnels.push(TextEdit::new("-D 1080"));
        e.switch_kind("ftp");
        let b = e.snapshot().unwrap();
        assert_eq!(b.port, 21);
        assert_eq!(b.title, "服务器 1");
        assert!(b.host.is_empty() && b.username.is_empty() && b.ssh_tunnels.is_empty());
        assert!(e.password.text.is_empty() && e.password.is_secure());
        e.switch_kind("local");
        assert!(e.connection().is_ok());
        assert_eq!(e.initial_focus(), "bookmark-title");
        e.switch_kind("ssh");
        assert_eq!(e.snapshot().unwrap().port, 22);
    }

    #[test]
    fn auth_mode_does_not_reuse_passphrases_or_disabled_paths() {
        let mut e = sample();
        e.set_auth(Auth::Key);
        assert!(e.connection().is_err());
        e.private_key = TextEdit::new("-----BEGIN OPENSSH PRIVATE KEY-----");
        assert!(e.snapshot().is_err());
        e.private_key = TextEdit::new("/sample/id_ed25519");
        e.password = TextEdit::new("test-passphrase").secure();
        let (b, p) = e.connection().unwrap();
        assert_eq!(p, "test-passphrase");
        assert!(
            !serde_json::to_string(&b)
                .unwrap()
                .contains("test-passphrase")
        );
        e.set_auth(Auth::Config);
        assert!(e.connection().is_err());
        e.ssh_config = TextEdit::new("/sample/config");
        let (b, p) = e.connection().unwrap();
        assert!(p.is_empty() && b.private_key.is_empty());
        assert_eq!(b.ssh_config, "/sample/config");
        e.set_auth(Auth::Password);
        assert!(e.connection().unwrap().0.ssh_config.is_empty());
    }

    #[test]
    fn login_form_keeps_order_masks_responses_and_refuses_retargeting() {
        let mut e = sample();
        let steps = vec![
            Step::Command {
                delay: 600,
                script: "first\nsecond".into(),
            },
            Step::Expect {
                prompt: "token".into(),
                response: "reply".into(),
            },
        ];
        e.populate(steps.clone());
        let b = e.snapshot().unwrap();
        assert!(e.steps(&b).unwrap() == steps);
        assert!(e.scripts[1].response.is_secure());
        let data = serde_json::to_string(&b).unwrap();
        assert!(!data.contains("reply") && !data.contains("first"));
        for delay in ["0", "65536", "-1", "abc"] {
            e.scripts[0].delay = TextEdit::new(delay);
            assert!(e.steps(&b).is_err());
        }
        e.scripts[0].delay = TextEdit::new("65535");
        assert!(e.steps(&b).is_ok());
        e.host = TextEdit::new("other.test");
        assert!(e.steps(&e.snapshot().unwrap()).is_err());
        e.scripts.clear();
        assert!(e.steps(&e.snapshot().unwrap()).unwrap().is_empty());
    }
    #[test]
    fn validation_happens_before_actions() {
        let mut e = sample();
        for invalid in ["0", "-1", "65536", "invalid", ""] {
            e.port = TextEdit::new(invalid);
            assert!(e.connection().is_err());
        }
        e.port = TextEdit::new("2222");
        e.draft.enable_ssh = false;
        e.draft.enable_sftp = false;
        assert!(e.connection().is_err());
        e.draft.enable_sftp = true;
        e.agent_identity = TextEdit::new("ssh-ed25519 sample");
        e.agent_path = TextEdit::new("/sample/socket");
        e.draft.use_agent = false;
        e.jump_host = TextEdit::new(" demo@gateway.test:22 ");
        e.tunnels = vec![TextEdit::new(""), TextEdit::new(" -L 8080:127.0.0.1:80 ")];
        let (b, _) = e.connection().unwrap();
        assert_eq!(b.port, 2222);
        assert!(b.agent_identity.is_empty() && b.agent_path.is_empty());
        assert_eq!(b.jump_host, "demo@gateway.test:22");
        assert_eq!(b.ssh_tunnels, ["-L 8080:127.0.0.1:80"]);
        assert_eq!(Editor::new(&b).snapshot().unwrap(), b);
    }
}
