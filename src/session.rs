use crate::{
    Page, State,
    files::{self, Files},
    model::{Bookmark, Visit},
    terminal::{self, Terminal},
    transport::{self, Launch},
    ui::*,
};
use rune::{Color, Cursor, El, Tx, col, el, row};
use std::sync::mpsc;

pub struct Session {
    id: u64,
    pub bookmark: Bookmark,
    term: Option<Terminal>,
    files: Option<Files>,
    show_files: bool,
    startup: Option<crate::login::Queue>,
    launch: Launch,
    monitor: crate::monitor::Monitor,
}
impl State {
    #[cfg(feature = "snapshots")]
    pub fn example_session(&mut self, show_files: bool) {
        self.serial += 1;
        let bookmark = Bookmark::local();
        self.sessions.push(Session {
            id: self.serial,
            monitor: Default::default(),
            startup: None,
            launch: transport::launch(&bookmark, "").unwrap(),
            bookmark,
            term: Some(Terminal::fixture("demo@workstation ~ % ")),
            files: show_files.then(files::preview),
            show_files,
        });
    }
    pub fn activate(&mut self, i: usize) {
        if i < self.sessions.len() {
            self.active = i;
            self.navigate(Page::Main);
        }
    }
    pub fn close(&mut self, i: usize) {
        if i >= self.sessions.len() {
            return;
        }
        if self.sessions[i]
            .files
            .as_ref()
            .is_some_and(Files::has_draft)
        {
            self.activate(i);
            self.sessions[i].show_files = true;
            self.notice = "有未保存的远程编辑，请先保存或放弃草稿".into();
            return;
        }
        let closed = self.sessions.remove(i).id;
        if self
            .split
            .is_some_and(|(a, b, _)| a == closed || b == closed)
        {
            self.split = None
        }
        if self.active > i || self.active >= self.sessions.len() {
            self.active = self.active.saturating_sub(1);
        }
        self.save();
    }
    fn resolve_password(&self, b: &Bookmark, given: String) -> Result<String, String> {
        if given.is_empty() && !b.options.profile.is_empty() && !self.preview {
            let source = self
                .bookmarks
                .iter()
                .find(|v| {
                    v.id == b.options.profile && v.kind != "local" && v.options.profile.is_empty()
                })
                .ok_or("关联凭据已失效，请重新选择来源书签")?;
            return transport::credentials(&source.id);
        }
        if given.is_empty()
            && !b.id.is_empty()
            && !self.preview
            && b.kind != "local"
            && (self
                .bookmarks
                .iter()
                .any(|x| x.id == b.id && x.same_target(b))
                || (b.id.starts_with("visit-")
                    && self
                        .history
                        .iter()
                        .any(|v| v.tab.id == b.id && v.tab.same_target(b))))
        {
            return transport::credentials(&b.id);
        }
        Ok(given)
    }
    pub fn test_connection(&mut self, b: Bookmark, pass: String) {
        if self.preview {
            return;
        }
        if let Err(e) = b.validate() {
            self.notice = e;
            return;
        }
        let password = match self.resolve_password(&b, pass) {
            Ok(password) => password,
            Err(e) => {
                self.notice = e;
                return;
            }
        };
        let (send, recv) = mpsc::channel();
        self.test_result = Some(recv);
        self.notice = "正在测试连接…".into();
        let wake = self.wake.clone();
        let config = self.config.clone();
        std::thread::spawn(move || {
            let _ = send.send(transport::test(&b, &password, &config));
            wake();
        });
    }
    pub fn connect(&mut self, b: Bookmark, pass: String) {
        if let Err(e) = self.open(b, pass) {
            self.notice = e;
        }
    }
    pub fn open(&mut self, b: Bookmark, pass: String) -> Result<(), String> {
        let mut b = b;
        let live = self
            .bookmarks
            .iter()
            .find(|x| x.id == b.id && x.same_target(&b))
            .or_else(|| {
                self.history
                    .iter()
                    .map(|v| &v.tab)
                    .find(|x| x.id == b.id && x.same_target(&b) && b.id.starts_with("visit-"))
            });
        if let Some(current) = live {
            b = current.clone();
        } else {
            b.login_id = None;
        }
        let steps = if b.kind == "ftp" || (b.kind == "ssh" && !b.enable_ssh) || self.preview {
            vec![]
        } else {
            crate::login::load(&b)?
        };
        self.open_with_steps(b, pass, steps)
    }
    pub fn open_with_steps(
        &mut self,
        b: Bookmark,
        pass: String,
        steps: Vec<crate::login::Step>,
    ) -> Result<(), String> {
        if self.preview {
            return Err("预览场景禁止建立连接".into());
        }
        b.validate()?;
        let password = self.resolve_password(&b, pass)?;
        let show_files = b.kind == "ftp" || (b.kind == "ssh" && !b.enable_ssh);
        // The stand-alone file worker owns its authentication helper. Only an
        // interactive SSH terminal keeps a master socket in the session.
        let mut launch = if show_files {
            Launch::default()
        } else {
            transport::launch_with_config(&b, &password, &self.config)?
        };
        if !show_files && b.options.transfer {
            crate::advanced::wrap(&mut launch)?
        }
        let startup = if show_files {
            None
        } else {
            crate::login::Queue::new(&b, steps)?
        };
        let mut config = self.config.clone();
        if !b.term.is_empty() {
            config.terminal_type.clone_from(&b.term);
        }
        if !b.font_family.is_empty() {
            config.font_family.clone_from(&b.font_family);
        }
        let term = if show_files {
            None
        } else {
            Some(terminal::spawn_profile(
                launch.program.clone(),
                launch.args.clone(),
                launch.cwd.clone(),
                launch.env.clone(),
                self.wake.clone(),
                &config,
                &b.options,
            )?)
        };
        let mut files = show_files.then(|| {
            files::open(
                b.clone(),
                password,
                None,
                launch.env.clone(),
                self.wake.clone(),
            )
        });
        if let Some(f) = &mut files {
            f.configure(&self.config);
        }
        self.serial += 1;
        if b.kind != "local" && !self.config.disable_history {
            let count = self
                .history
                .iter()
                .find(|v| v.tab.same_target(&b))
                .map_or(1, |v| v.count.saturating_add(1));
            self.history.retain(|v| !v.tab.same_target(&b));
            self.history.insert(
                0,
                Visit {
                    tab: b.clone(),
                    count,
                },
            );
            self.history.truncate(1000);
        }
        self.sessions.push(Session {
            id: self.serial,
            monitor: crate::monitor::Monitor {
                enabled: b.kind == "ssh" && b.options.monitor,
                ..Default::default()
            },
            bookmark: b,
            term,
            files,
            show_files,
            startup,
            launch,
        });
        self.activate(self.sessions.len() - 1);
        self.save();
        Ok(())
    }
    pub fn toggle_split(&mut self, stack: bool) {
        let Some(t) = self
            .sessions
            .get(self.active)
            .filter(|t| !t.show_files && t.term.is_some())
        else {
            return;
        };
        let id = t.id;
        if let Some((a, b, old)) = self.split
            && (a == id || b == id)
        {
            self.split = (stack != old).then_some((a, b, stack));
            return;
        }
        let other = if let Some(other) = self
            .sessions
            .iter()
            .rev()
            .find(|o| o.id != id && !o.show_files && o.term.is_some())
        {
            other.id
        } else {
            if self.preview {
                #[cfg(feature = "snapshots")]
                self.example_session(false);
            } else if let Err(e) = self.open(Bookmark::local(), String::new()) {
                self.notice = e;
                return;
            }
            self.serial
        };
        if id != other {
            self.split = Some((id, other, stack))
        }
    }
    pub fn drop_terminal_files(
        &mut self,
        id: u64,
        paths: &[std::path::PathBuf],
        tx: &mut Tx,
    ) -> Result<(), String> {
        if paths.is_empty() {
            return Ok(());
        }
        let session = self
            .sessions
            .iter()
            .find(|s| s.id == id)
            .ok_or("会话已关闭")?;
        if !session.bookmark.options.transfer {
            return Err("请在书签高级设置启用 trzsz，或将文件拖到远程文件面板".into());
        }
        if session.launch.socket.as_ref().is_some_and(|p| !p.exists()) {
            return Err("请先完成 SSH 登录".into());
        }
        let mut input = String::new();
        for path in paths {
            let name = path.to_str().ok_or("文件名不是 UTF-8")?;
            if !path.is_absolute() || name.chars().any(char::is_control) {
                return Err("无法传输该路径".into());
            }
            input.push_str(&format!("'{}' ", name.replace('\'', "'\"'\"'")));
        }
        if input.len() > 4096 {
            return Err("路径过长，请分批拖放".into());
        }
        let menu = rune::PopupMenu::new()
            .item(rune::PopupItem::new(
                "send",
                format!("中断当前命令，使用 trz 上传 {} 项", paths.len()),
            ))
            .item(rune::PopupItem::new("cancel", "取消"));
        tx.popup_menu(menu, "terminal-screen", move |s: &mut State, pick, _| {
            if pick == Some("send")
                && s.sessions.get(s.active).is_some_and(|v| v.id == id)
                && let Some(t) = s.terminal_mut()
            {
                t.send_transfer(input.as_bytes().to_vec())
            }
        });
        Ok(())
    }
    pub fn focus_pane(&mut self, id: u64) {
        if self.terminal_visible()
            && let Some(i) = self.sessions.iter().position(|t| t.id == id)
        {
            self.active = i;
        }
    }
    pub fn terminal_visible(&self) -> bool {
        self.page == Page::Main
            && !self.menu
            && self.archive.is_none()
            && !self.tree.focused
            && self.import.is_none()
            && !self.sidebar
            && self.group_edit.is_none()
    }
    pub fn terminal_mut(&mut self) -> Option<&mut Terminal> {
        if !self.terminal_visible() {
            return None;
        }
        self.current_term().filter(|t| t.find.is_none())
    }
    pub fn current_term(&mut self) -> Option<&mut Terminal> {
        self.sessions
            .get_mut(self.active)
            .filter(|t| !t.show_files)?
            .term
            .as_mut()
    }
    pub fn files_mut(&mut self) -> Option<&mut Files> {
        self.sessions
            .get_mut(self.active)
            .filter(|t| t.show_files)?
            .files
            .as_mut()
    }
    pub fn toggle_files(&mut self) {
        let Some(session) = self.sessions.get_mut(self.active) else {
            return;
        };
        if session.term.is_none() || session.bookmark.kind == "ssh" && !session.bookmark.enable_sftp
        {
            return;
        }
        if session.files.is_none() {
            let socket = session.launch.socket.clone();
            if socket.as_ref().is_some_and(|p| !p.exists()) {
                self.notice = "请先在终端中完成 SSH 登录".into();
                return;
            }
            session.files = Some(files::open(
                session.bookmark.clone(),
                String::new(),
                socket,
                session.launch.env.clone(),
                self.wake.clone(),
            ));
        }
        session.show_files = !session.show_files;
        if session.show_files
            && let Some(f) = &mut session.files
        {
            f.configure(&self.config);
        }
    }
    pub fn poll(&mut self, _: f64, tx: &mut Tx) -> bool {
        let mut changed = crate::cloud::poll(self, tx);
        changed |= self.editor.poll_dns();
        changed |= self.poll_import(tx);
        changed |= crate::preferences::poll(self, tx);
        if self.pending_focus {
            self.pending_focus = false;
            if self.page == Page::Bookmarks {
                tx.focus_when_shown(self.editor.initial_focus(), false);
            }
        }
        if (self.alpha - self.config.opacity).abs() > 0.0001 {
            self.alpha = self.config.opacity.clamp(0.2, 1.);
            tx.set_window_opacity(self.alpha);
        }
        if let Some(Ok(result)) = self.test_result.as_ref().map(|r| r.try_recv()) {
            self.test_result = None;
            self.notice = result
                .map(|()| "连接成功".to_string())
                .unwrap_or_else(|e| format!("测试连接失败 · {e}"));
            changed = true;
        }
        let mut closed = Vec::new();
        for (i, t) in self.sessions.iter_mut().enumerate() {
            if let Some(term) = t.term.as_mut() {
                term.configure_family(&self.config, &t.bookmark.font_family);
                if let Some(queue) = t.startup.as_mut() {
                    match queue.poll(term, t.launch.socket.as_deref(), tx.clock()) {
                        Ok(false) => tx.wake_at(tx.clock() + 0.03),
                        result => {
                            if let Err(e) = result {
                                self.notice = e;
                            }
                            t.startup = None;
                            changed = true;
                        }
                    }
                }
                changed |= term.poll();
                if i == self.active {
                    changed |= term.find_changed();
                }
                if i == self.active && !t.show_files && self.page == Page::Main {
                    changed |= term.blink(tx);
                    if !term.exited() {
                        changed |= t.monitor.poll(&t.bookmark, t.launch.socket.as_deref(), tx);
                    }
                }
                if term.exited() && t.bookmark.kind == "local" && !t.show_files {
                    closed.push(i);
                }
            }
            if let Some(files) = t.files.as_mut() {
                changed |= files.poll();
            }
        }
        for i in closed.into_iter().rev() {
            self.close(i);
            changed = true;
        }
        changed
    }
}
pub fn titlebar(s: &State, w: f32, inset: f32) -> El {
    let left = inset.max(76.) + 6.;
    let add_width = if s.sessions.is_empty() { 60. } else { 32. };
    let mut tabs = row()
        .key("tab-strip")
        .h(36.)
        .min_w(0.)
        .max_w((w - left - add_width).max(0.))
        .scroll_x();
    for (i, t) in s.sessions.iter().enumerate() {
        let b = &t.bookmark;
        let caption = if b.title.is_empty() {
            b.caption()
        } else {
            b.title.clone()
        };
        let width = (rune::text::measure(&caption, &[], rune::TextStyle::new(12., 550.), None).0
            + 64.)
            .clamp(100., 235.);
        let exited = t.term.as_ref().is_some_and(|t| t.exited());
        let stable = t.id;
        tabs = tabs.child(
            row()
                .key(format!("tab-{}", t.id))
                .w(width)
                .h(36.)
                .center_y()
                .pl(19.)
                .gap(5.)
                .pr(4.)
                .radius(5.)
                .cursor(Cursor::Pointer)
                .role("tab")
                .label(caption.clone())
                .hover_group()
                .fill(c(if i == s.active { BG } else { 0x070707 }))
                .hover(c(0x202025))
                .child(
                    el().absolute(2., 2.)
                        .size(5., 5.)
                        .radius(3.)
                        .fill(c(if exited { 0xef476f } else { 0x06d6a0 })),
                )
                .child(if s.config.disable_tab_index {
                    el()
                } else {
                    row()
                        .px(4.)
                        .h(20.)
                        .radius(7.)
                        .center()
                        .fill(c(PRIMARY))
                        .child(label((i + 1).to_string(), 12., 560., 0xffffff))
                })
                .child(label(caption, 12., 570., FG).grow(1.).truncate().min_w(0.))
                .child(
                    control(format!("close-tab-{i}"), "关闭标签")
                        .size(15., 22.)
                        .group_opacity(0., 1.)
                        .child(icon("close", 11., FG))
                        .on_press(move |s: &mut State| s.close(i)),
                )
                .on_middle_press(move |s: &mut State| s.close(i))
                .on_secondary_press(move |_: &mut State, _, tx| {
                    let mut menu = rune::PopupMenu::new();
                    for (k, v) in [
                        ("edit", "编辑来源书签"),
                        ("copy", "复制会话"),
                        ("side", "左右分屏"),
                        ("stack", "上下分屏"),
                        ("close", "关闭标签"),
                    ] {
                        menu = menu.item(rune::PopupItem::new(k, v))
                    }
                    tx.popup_menu(
                        menu,
                        format!("tab-{stable}"),
                        move |s: &mut State, choice, _| {
                            let Some(i) = s.sessions.iter().position(|o| o.id == stable) else {
                                return;
                            };
                            let b = s.sessions[i].bookmark.clone();
                            match choice {
                                Some("edit") => s.edit(b),
                                Some("copy") => s.connect(b, String::new()),
                                Some("close") => s.close(i),
                                Some(orientation @ ("side" | "stack")) => {
                                    s.activate(i);
                                    s.toggle_split(orientation == "stack")
                                }
                                _ => {}
                            }
                        },
                    );
                })
                .on_press(move |s: &mut State| s.activate(i)),
        );
    }
    row()
        .w_full()
        .h(36.)
        .fill(Color::BLACK)
        .window_drag()
        .center_y()
        .pl(left)
        .child(tabs)
        .child(
            control("new-tab", "新建连接")
                .size(add_width, 36.)
                .child(icon(
                    "plus",
                    if s.sessions.is_empty() { 19. } else { 16. },
                    FG,
                ))
                .on_secondary_press(|s: &mut State, _, tx| {
                    crate::navigation::connections(s, tx, "new-tab")
                })
                .on_press(|s: &mut State| s.connect(Bookmark::local(), String::new())),
        )
}
pub fn view(s: &State, t: &Session, w: f32) -> El {
    let mut toolbar = row().w_full().h(33.).pl(10.).pr(14.).gap(20.).center_y();
    for (files, name) in [(false, "终端"), (true, "文件管理器")] {
        if !files && t.term.is_none()
            || files && t.bookmark.kind == "ssh" && !t.bookmark.enable_sftp
        {
            continue;
        }
        let selected = t.show_files == files;
        toolbar = toolbar.child(
            col()
                .key(if files { "files" } else { "terminal-tab" })
                .h(33.)
                .cursor(Cursor::Pointer)
                .child(row().h(31.).center_y().child(label(
                    name,
                    14.,
                    540.,
                    if selected { 0xffffff } else { FG },
                )))
                .child(el().w_full().h(2.).fill(if selected {
                    c(0x454545)
                } else {
                    Color::TRANSPARENT
                }))
                .on_press(move |s: &mut State| {
                    if !selected {
                        s.toggle_files();
                    }
                }),
        );
    }
    let split = s.split.filter(|&(a, b, _)| {
        (t.id == a || t.id == b)
            && [a, b]
                .iter()
                .all(|id| s.sessions.iter().any(|o| o.id == *id && !o.show_files))
    });
    toolbar = toolbar.child(el().grow(1.));
    if !t.show_files {
        if t.bookmark.kind == "ssh" {
            toolbar = toolbar.child(
                control("monitor", "远程监控及 Watcher")
                    .help("远程监控及 Watcher")
                    .size(22., 28.)
                    .child(icon(
                        "dashboard",
                        15.,
                        if t.monitor.enabled { PRIMARY } else { FG },
                    ))
                    .on_press(|s: &mut State| {
                        let m = &mut s.sessions[s.active].monitor;
                        m.enabled = !m.enabled;
                    }),
            );
        }
        toolbar = toolbar.child(
            control("term-search", "搜索 ⌘F")
                .help("搜索 ⌘F")
                .size(22., 28.)
                .child(icon("search", 14., FG))
                .on_press(State::begin_find),
        );
        for (stack, key, glyph, name) in [
            (false, "side", "partition", "左右分屏 ⌘D"),
            (true, "stack", "branches", "上下分屏 ⇧⌘D"),
        ] {
            let on = split.is_some_and(|(_, _, v)| v == stack);
            toolbar = toolbar.child(
                control(format!("split-{key}"), name)
                    .help(name)
                    .size(22., 28.)
                    .child(icon(glyph, 15., if on { PRIMARY } else { FG }))
                    .on_press(move |s: &mut State| s.toggle_split(stack)),
            );
        }
    }
    toolbar = toolbar.child(
        control("full-screen", "全屏")
            .size(20., 28.)
            .child(icon("fullscreen", 12., FG))
            .on_press(|_: &mut State, tx: &mut Tx| tx.toggle_full_screen()),
    );
    let mut body = col()
        .key(format!("session-{}", t.id))
        .w_full()
        .h_full()
        .child(toolbar);
    if t.show_files
        && let Some(f) = &t.files
    {
        return body.child(files::view(f));
    }
    if let Some(term) = &t.term {
        let id = t.id;
        if t.monitor.enabled {
            body = body.child(
                row()
                    .key("server-metrics")
                    .h(26.)
                    .w_full()
                    .px(14.)
                    .center_y()
                    .fill(c(FIELD))
                    .child(
                        label(
                            if t.monitor.status.is_empty() {
                                "等待登录并采集 CPU、内存和磁盘…"
                            } else {
                                &t.monitor.status
                            },
                            12.,
                            500.,
                            FG,
                        )
                        .truncate()
                        .help(&t.monitor.status),
                    ),
            )
        }
        body = body.children(term.find_bar());
        if let Some((a, b, stack)) = split {
            let mut pair = (if stack { col() } else { row() }).key("split-panes");
            for id in [a, b] {
                let tab = s.sessions.iter().find(|o| o.id == id).unwrap();
                pair =
                    pair.child(pane(s, tab, if stack { w } else { w * 0.5 }, true).flex_basis(0.));
            }
            body = body.child(pair.grow(1.).min_h(0.).w_full().gap(2.).fill(c(LINE)));
        } else {
            body = body.child(pane(s, t, w, false).w_full())
        }
        let mut status = row().h(28.).w_full().center_y().px(15.).gap(18.);
        if term.exited() {
            status = status
                .child(label("连接已断开", 12., 500., 0xef476f))
                .child(
                    control("edit-source", "编辑来源书签")
                        .h(24.)
                        .child(label("编辑书签", 12., 500., PRIMARY))
                        .on_press(|s: &mut State| s.edit(s.sessions[s.active].bookmark.clone())),
                )
                .child(
                    control("reconnect", "重新连接")
                        .child(label("重新连接", 12., 550., PRIMARY))
                        .on_press(move |s: &mut State| {
                            let i = s.active;
                            let b = s.sessions[i].bookmark.clone();
                            if let Err(e) = s.open(b, String::new()) {
                                s.notice = e;
                            } else {
                                s.close(i);
                            }
                        }),
                );
        } else {
            if t.startup.is_some() {
                status = status.child(
                    control("cancel-login-script", "停止登录脚本")
                        .child(label("停止登录脚本", 12., 500., PRIMARY))
                        .on_press(move |s: &mut State| {
                            if let Some(t) = s.sessions.iter_mut().find(|t| t.id == id) {
                                t.startup = None;
                            }
                        }),
                );
            }
            status = status
                .child(
                    control("session-history", "访问历史")
                        .size(18., 24.)
                        .child(icon("history", 14., FG))
                        .on_press(|s: &mut State| {
                            s.sidebar = true;
                            s.show_history = true;
                        }),
                )
                .children((!s.archive_ids.is_empty() || s.preview).then(|| {
                    control("archived-commands", "终端命令历史")
                        .size(20., 24.)
                        .child(icon("code", 15., FG))
                        .on_press(crate::command_archive::open)
                }))
                .child(label(term.encoding.name(), 12., 450., MUTED));
        }
        if term.log_error() {
            status = status.child(label("日志写入失败", 12., 500., 0xef476f))
        }
        if let Some(img) = term.image() {
            body = body.child(
                row()
                    .h(156.)
                    .child(el().size(220., 150.).pixels(&img))
                    .child(
                        control("dismiss-inline-image", "关闭预览")
                            .size(28., 28.)
                            .child(icon("close", 14., FG))
                            .on_press(|s: &mut State| {
                                if let Some(t) = s.current_term() {
                                    t.clear_image()
                                }
                            }),
                    ),
            )
        }
        body = body.child(status);
    }
    body
}

fn pane(s: &State, t: &Session, w: f32, paired: bool) -> El {
    let term = t.term.as_ref().unwrap();
    let selected = s.sessions[s.active].id == t.id;
    let size = t
        .bookmark
        .font_size
        .map(f32::from)
        .unwrap_or(s.config.font_size)
        .clamp(8., 48.);
    let id = t.id;
    let mut pane = col()
        .key(format!("pty-{id}-{size}"))
        .grow(1.)
        .min_h(0.)
        .min_w(0.)
        .px(10.)
        .pt(10.)
        .clip_soft(0.)
        .child(
            row()
                .absolute(0., 0.)
                .w_full()
                .h_full()
                .center()
                .child(watermark(w)),
        )
        .child(terminal::view(term, size, id, selected))
        .on_layout(move |s: &mut State, [_, _, width, height]| {
            if let Some(t) = s.sessions.iter_mut().find(|t| t.id == id)
                && let Some(term) = &mut t.term
            {
                term.resize(width - 20., height - 10., size);
            }
        });
    pane = pane.fill(
        crate::advanced::background(&t.bookmark.options.background)
            .map(Color::srgb)
            .unwrap_or(c(BG)),
    );
    if paired {
        pane = pane.child(el().absolute(0., 0.).h(2.).w_full().fill(c(if selected {
            PRIMARY
        } else {
            LINE
        })))
    }
    pane
}
