mod access;
mod advanced;
mod cloud;
mod command_archive;
mod editor;
mod files;
mod identity;
mod imports;
mod login;
mod migration;
mod model;
mod monitor;
mod navigation;
mod preferences;
#[cfg(feature = "snapshots")]
mod scenes;
mod session;
mod terminal;
mod transport;
mod tree;
mod ui;
mod workspace;

use editor::Editor;
use model::{Bookmark, Visit};
use preferences::{Config, Preferences};
use rune::{
    App, AppSpec, Color, Cx, El, Key, KeyEvent, TextEdit, TextStyle, Titlebar, Tx, col, el, row,
    text_input,
};
use session::Session;
use std::{
    collections::BTreeSet,
    path::PathBuf,
    sync::{Arc, mpsc},
};
use ui::*;

#[derive(PartialEq, Eq, Clone, Copy, Default)]
enum Page {
    #[default]
    Main,
    Bookmarks,
    Settings,
    Themes,
}

struct State {
    path: Option<PathBuf>,
    preview: bool,
    config: Config,
    prefs: Preferences,
    cloud: cloud::Cloud,
    pending_focus: bool,
    restoring: bool,
    page: Page,
    bookmarks: Vec<Bookmark>,
    tree: tree::Tree,
    import: Option<imports::Import>,
    groups: Vec<String>,
    group_colors: std::collections::BTreeMap<String, String>,
    collapsed: BTreeSet<String>,
    group: String,
    group_input: TextEdit,
    group_edit: Option<bool>,
    editor: Editor,
    editing: String,
    order: u8,
    filter: TextEdit,
    selected: String,
    history: Vec<Visit>,
    archive_ids: Vec<String>,
    visit_credentials: BTreeSet<String>,
    archive: Option<command_archive::Panel>,
    by_frequency: bool,
    sidebar: bool,
    show_history: bool,
    panel_width: f32,
    menu: bool,
    split: Option<(u64, u64, bool)>,
    sessions: Vec<Session>,
    initial: Vec<Bookmark>,
    active: usize,
    serial: u64,
    notice: String,
    test_result: Option<mpsc::Receiver<Result<(), String>>>,
    wake: Arc<dyn Fn() + Send + Sync>,
    alpha: f32,
}

fn preview_mode() -> bool {
    cfg!(feature = "snapshots")
        && std::env::args().any(|a| a.starts_with("--") && a != "--foreground")
}
impl State {
    fn init() -> Self {
        let preview = preview_mode();
        let mut path = if preview { None } else { model::store_path() };
        let mut notice = String::new();
        let mut data = path
            .as_ref()
            .map(|p| {
                workspace::Workspace::read(p).unwrap_or_else(|e| {
                    notice = format!("工作区读取失败，已暂停写入 · {e}");
                    Default::default()
                })
            })
            .unwrap_or_default();
        if !notice.is_empty() {
            path = None;
        }
        for b in &data.bookmarks {
            if !data.groups.contains(&b.group) {
                data.groups.push(b.group.clone());
            }
        }
        if data.groups.is_empty() {
            data.groups.push("默认".into());
        }
        data.groups.retain(|g| !g.is_empty());
        tree::normalize(&mut data.groups);
        if data.groups.is_empty() {
            data.groups.push("默认".into())
        }
        let group = data.groups[0].clone();
        let panel_width = data.config.panel_width.clamp(260., 560.);
        let initial = if preview {
            Vec::new()
        } else if data.config.restore && !data.sessions.is_empty() {
            data.sessions
        } else {
            let mut start: Vec<_> = data
                .config
                .on_start_sessions
                .iter()
                .filter_map(|id| data.bookmarks.iter().find(|b| &b.id == id).cloned())
                .collect();
            if data.config.init_default_tab_on_start && start.is_empty() {
                start.push(Bookmark::local());
            }
            start
        };
        let sidebar = !preview && initial.is_empty() && !data.bookmarks.is_empty();
        let visit_credentials = data
            .history
            .iter()
            .filter(|v| v.tab.id.starts_with("visit-"))
            .map(|v| v.tab.id.clone())
            .collect();
        Self {
            path,
            visit_credentials,
            preview,
            cloud: cloud::Cloud::default(),
            pending_focus: false,
            restoring: false,
            config: data.config,
            prefs: Preferences::default(),
            page: Page::Main,
            bookmarks: data.bookmarks,
            groups: data.groups,
            group_colors: data.group_colors,
            collapsed: data.collapsed,
            group: group.clone(),
            group_input: TextEdit::new(""),
            group_edit: None,
            editor: Editor::new(&Bookmark {
                group,
                ..Bookmark::default()
            }),
            editing: String::new(),
            order: data.order,
            filter: TextEdit::new(""),
            selected: String::new(),
            history: data.history,
            archive_ids: data.archive_ids,
            archive: None,
            by_frequency: data.by_frequency,
            sidebar,
            show_history: false,
            panel_width,
            tree: Default::default(),
            import: None,
            menu: false,
            split: None,
            sessions: vec![],
            initial,
            active: 0,
            serial: 0,
            notice,
            test_result: None,
            wake: Arc::new(|| {}),
            alpha: 0.,
        }
    }
    fn setup(&mut self, wake: Arc<dyn Fn() + Send + Sync>) {
        self.wake = wake;
        let message = std::mem::take(&mut self.notice);
        self.restoring = true;
        let mut failures = Vec::new();
        for b in std::mem::take(&mut self.initial) {
            if let Err(e) = self.open(b, String::new()) {
                failures.push(e);
            }
        }
        self.restoring = false;
        if !failures.is_empty() {
            self.notice = failures.join(" · ");
        } else if self.config.restore && message.is_empty() {
            self.save();
        }
        if !message.is_empty() {
            self.notice = message;
        }
    }
    fn key(&mut self, e: &KeyEvent, tx: &mut Tx) -> bool {
        if self.import.is_some() {
            if e.key == Key::Escape {
                self.import = None
            }
            return true;
        }
        if self.archive.is_some() {
            if e.key == Key::Escape {
                self.notice.clear();
                self.archive = None;
                tx.blur();
                return true;
            }
            return false;
        }
        if tx.focused() == Some("search-bookmarks") && e.key != Key::Escape {
            return self.tree_key(&e.key, tx);
        }
        if self.page == Page::Bookmarks
            && !self.menu
            && self.group_edit.is_none()
            && e.is_command('c')
            && !e.mods.shift
            && !e.mods.alt
            && !e.mods.ctrl
            && editor::copy_shortcut(self, tx)
        {
            return true;
        }
        if self.current_term().is_some_and(|t| t.find.is_some()) && self.terminal_visible() {
            match e.key {
                Key::Escape => self.end_find(tx),
                Key::Enter => self.current_term().unwrap().find_step(e.mods.shift),
                _ if e.is_command('f') => self.begin_find(tx),
                _ => return false,
            }
            return true;
        }
        if preferences::key(self, e, tx) {
            return true;
        }
        if self.page == Page::Main
            && !self.menu
            && !self.sidebar
            && self.group_edit.is_none()
            && self.files_mut().is_some_and(|f| f.key(e, tx))
        {
            return true;
        }
        if e.key == Key::Escape {
            if !self.notice.is_empty() {
                self.notice.clear();
            } else if self.group_edit.is_some() {
                self.group_edit = None;
            } else if self.page == Page::Bookmarks && self.editor.dismiss() {
                return true;
            } else if self.menu || self.sidebar || self.page != Page::Main {
                self.navigate(Page::Main);
            } else {
                return self.terminal_mut().is_some_and(|term| term.key(e, tx));
            }
            tx.blur();
            return true;
        }
        if self.group_edit.is_some() {
            if e.key == Key::Enter {
                self.apply_group();
                return true;
            }
            return false;
        }
        if e.is_command(',') {
            self.navigate(Page::Settings);
        } else if e.is_command('t') {
            self.connect(Bookmark::local(), String::new());
        } else if e.is_command('w') {
            if self.page != Page::Main {
                self.navigate(Page::Main);
            } else if self.sessions.is_empty() {
                return false;
            } else {
                self.close(self.active);
            }
        } else if e.is_command('k') {
            self.navigate(Page::Main);
            self.sidebar = true;
            self.show_history = false;
            tx.focus_when_shown("search-bookmarks", false);
        } else if e.is_command('f') && e.mods.shift && self.page == Page::Main {
            self.toggle_files();
        } else if e.is_command('f') && self.terminal_visible() {
            self.begin_find(tx);
        } else if e.is_command('d') && self.terminal_visible() {
            self.toggle_split(e.mods.shift);
        } else if let Key::Command(n @ '1'..='9') = e.key {
            let i = (n as u8 - b'1') as usize;
            if i >= self.sessions.len() {
                return false;
            }
            self.activate(i);
        } else {
            return self.terminal_mut().is_some_and(|term| term.key(e, tx));
        }
        true
    }
}

fn settings(s: &State, w: f32, h: f32) -> El {
    let width = w - 83.;
    let height = (h - 167.).max(0.);
    let mut top = row()
        .absolute(93., 55.)
        .h(46.)
        .w(w - 113.)
        .gap(32.)
        .child(el().absolute(0., 45.).h(1.).w_full().fill(c(0x40404c)));
    for (page, title) in [
        (Page::Bookmarks, "书签"),
        (Page::Settings, "设置"),
        (Page::Themes, "UI主题"),
    ] {
        top = top.child(
            navigation::tab(preferences::tr(title), page == s.page)
                .key(format!("tab-{title}"))
                .on_press(move |s: &mut State| s.navigate(page)),
        );
    }
    let content = match s.page {
        Page::Settings => preferences::view(s, width, height),
        Page::Themes => preferences::themes(s, width, height),
        _ => {
            let left = (width - 977.).clamp(215., 420.).min(width * 0.37);
            let remaining = width - left - 63.;
            let editor_width = remaining.min(850.);
            row()
                .size(width, height)
                .child(navigation::tree(s, true, left))
                .child(el().w(63.))
                .child(row().w(remaining).h_full().center().child(editor::view(
                    s,
                    editor_width,
                    height,
                )))
        }
    };
    let close = |x: f32, key: &str| {
        control(key, "关闭")
            .absolute(x, 70.)
            .size(16., 16.)
            .child(icon("close-circle", 16., FG))
            .on_press(|s: &mut State| s.navigate(Page::Main))
    };
    col()
        .size(w, h)
        .child(top)
        .child(close(63., "back"))
        .child(close(w - 36., "close-settings"))
        .child(col().absolute(63., 147.).size(width, height).child(content))
}

fn menu() -> El {
    let mut list = col()
        .key("system-menu")
        .absolute(43., 36.)
        .w(186.)
        .padding(6.)
        .radius(4.)
        .fill(c(0x2d2d37))
        .shadow(5., 12., Color::BLACK.alpha(0.24));
    for (id, title) in [
        ("new", "新建连接"),
        ("connections", "书签与最近连接"),
        ("bookmarks", "书签"),
        ("settings", "设置"),
        ("themes", "UI主题"),
        ("fullscreen", "全屏"),
    ] {
        list = list.child(
            row()
                .key(format!("menu-{id}"))
                .w_full()
                .h(32.)
                .px(10.)
                .center_y()
                .hover(c(PRIMARY))
                .child(label(preferences::tr(title), 13., 500., FG))
                .on_press(move |s: &mut State, tx: &mut Tx| match id {
                    "new" => s.connect(Bookmark::local(), String::new()),
                    "connections" => navigation::connections(s, tx, "menu-connections"),
                    "bookmarks" => s.navigate(Page::Bookmarks),
                    "settings" => s.navigate(Page::Settings),
                    "themes" => s.navigate(Page::Themes),
                    _ => {
                        tx.toggle_full_screen();
                        s.menu = false;
                    }
                }),
        );
    }
    list
}
fn group_dialog(s: &State, w: f32, h: f32) -> El {
    let title = if s.group_edit == Some(true) {
        "编辑分类"
    } else {
        "新建分类"
    };
    col()
        .absolute(0., 0.)
        .size(w, h)
        .center()
        .fill(Color::BLACK.alpha(0.4))
        .child(
            col()
                .key("category-sheet")
                .w(380.)
                .padding(20.)
                .gap(16.)
                .radius(6.)
                .fill(c(FIELD))
                .modal(true, |s: &mut State| s.group_edit = None)
                .child(label(title, 16., 620., FG))
                .child(label(
                    "用 / 分隔层级，修改路径可移动整个分类",
                    12.,
                    450.,
                    MUTED,
                ))
                .child(
                    row()
                        .h(32.)
                        .gap(8.)
                        .child(
                            text_input(&s.tree.color, TextStyle::new(13., 450.))
                                .key("group-color")
                                .single_line()
                                .placeholder("颜色 #RRGGBB", c(MUTED))
                                .grow(1.)
                                .color(c(FG))
                                .on_edit(|s: &mut State| &mut s.tree.color),
                        )
                        .child(
                            text_input(&s.tree.symbol, TextStyle::new(13., 450.))
                                .key("group-symbol")
                                .single_line()
                                .placeholder("图标", c(MUTED))
                                .w(90.)
                                .color(c(FG))
                                .on_edit(|s: &mut State| &mut s.tree.symbol),
                        ),
                )
                .children((s.group_edit == Some(true) && s.group != "默认").then(|| {
                    control("remove-category", "移除分类，保留书签")
                        .h(28.)
                        .child(label(
                            if s.tree.remove_confirm {
                                "确认移除整个分类树并上移书签"
                            } else {
                                "移除分类，保留书签"
                            },
                            12.,
                            500.,
                            0xff8888,
                        ))
                        .on_press(|s: &mut State| {
                            if s.tree.remove_confirm {
                                s.tree.remove_confirm = false;
                                s.remove_group()
                            } else {
                                s.tree.remove_confirm = true
                            }
                        })
                }))
                .child(
                    text_input(&s.group_input, TextStyle::new(14., 450.))
                        .key("group-input")
                        .single_line()
                        .label("分类名称")
                        .w_full()
                        .h(32.)
                        .px(10.)
                        .border(1., c(LINE))
                        .color(c(FG))
                        .on_edit(|s: &mut State| &mut s.group_input),
                )
                .child(
                    row()
                        .gap(8.)
                        .child(el().grow(1.))
                        .child(
                            control("cancel-group", "取消")
                                .size(62., 32.)
                                .child(label("取消", 14., 500., FG))
                                .on_press(|s: &mut State| s.group_edit = None),
                        )
                        .child(
                            control("save-group", "确定")
                                .size(62., 32.)
                                .radius(3.)
                                .fill(c(PRIMARY))
                                .child(label("确定", 14., 500., 0xffffff))
                                .on_press(State::apply_group),
                        ),
                ),
        )
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
    preferences::set_palette(&s.config);
    let w = cx.window_width();
    let h = cx.window_height();
    let mut root = col()
        .key("workspace")
        .on_window_focus(|s: &mut State, active, _| {
            if !active {
                s.editor.hide_password();
            }
        })
        .instant_changes()
        .size(w, h)
        .fill(c(BG));
    if s.page == Page::Main {
        let left = 43.
            + if s.config.pinned {
                s.panel_width.min(w - 450.)
            } else {
                0.
            };
        root = root
            .child(session::titlebar(s, w, cx.chrome_insets().leading))
            .child(col().absolute(left, 36.).size(w - left, h - 36.).child(
                if let Some(t) = s.sessions.get(s.active) {
                    session::view(s, t, w - left)
                } else {
                    navigation::home(s, w - left, h - 36.)
                },
            ));
    } else {
        root = root
            .child(
                row()
                    .w_full()
                    .h(36.)
                    .window_drag()
                    .child(el().size(43., 36.).fill(Color::BLACK)),
            )
            .child(settings(s, w, h).absolute(0., 0.));
    }
    if (s.sidebar || s.config.pinned) && s.page == Page::Main {
        root = root.child(navigation::panel(s, w, h));
    }
    root = root.child(navigation::sidebar(s, h - 36.).absolute(0., 36.));
    if s.menu {
        root = root
            .child(
                el().absolute(43., 0.)
                    .size(w - 43., h)
                    .on_background_press(|s: &mut State| s.menu = false),
            )
            .child(menu());
    }
    if s.group_edit.is_some() {
        root = root.child(group_dialog(s, w, h));
    }
    if let Some(panel) = &s.archive {
        root = root.child(command_archive::view(panel, w, h));
    }
    if let Some(v) = &s.import {
        root = root.child(imports::view(v, w, h));
    }
    if !s.notice.is_empty() {
        root = root.child(
            row().absolute(0., 38.).w(w).center().child(
                row()
                    .key("notice")
                    .gap(12.)
                    .px(16.)
                    .py(10.)
                    .radius(4.)
                    .fill(c(0x30333a))
                    .max_w(w - 50.)
                    .center_y()
                    .shadow(4., 8., Color::BLACK.alpha(0.2))
                    .child(label(&s.notice, 13., 500., FG).wrap())
                    .child(icon("close", 11., FG))
                    .on_press(|s: &mut State| s.notice.clear()),
            ),
        );
    }
    root
}
fn main() {
    transport::handle_askpass();
    // Hold the file for the entire GUI lifetime. An askpass helper has already
    // exited above and devtools scenes never read or write a real workspace.
    let mode = std::env::args().nth(1);
    let migrate = matches!(
        mode.as_deref(),
        Some(
            "--import-electerm"
                | "--check-electerm"
                | "--update-bookmarks"
                | "--check-bookmarks"
                | "--stage-electerm"
        )
    );
    let path = (migrate || !preview_mode())
        .then(model::store_path)
        .flatten();
    let _lock = match path.as_deref().map(workspace::lock).transpose() {
        Ok(file) => file,
        Err(e) => {
            eprintln!("无法独占打开 Electerm S 工作区，请检查其他实例及目录权限 · {e}");
            std::process::exit(1);
        }
    };
    if migrate {
        let result = path
            .as_deref()
            .ok_or_else(|| "没有可用的工作区".to_string())
            .and_then(|p| migration::run(p, mode.as_deref().unwrap()));
        if let Err(e) = result {
            eprintln!("{e}");
            std::process::exit(1);
        }
        return;
    }
    let system_bar = path
        .as_ref()
        .and_then(|p| workspace::Workspace::read(p).ok())
        .is_some_and(|w| w.config.use_system_title_bar);
    let spec = AppSpec {
        min_size: Some((800., 520.)),
        setup: Some(State::setup),
        poll: Some(State::poll),

        #[cfg(feature = "snapshots")]
        scenes: scenes::ALL,
        ..AppSpec::new("Electerm S", (1480., 850.), State::init, view)
    };
    let app = App::new(spec).color_scheme(rune::ColorScheme::Dark);
    let app = if system_bar {
        app
    } else {
        app.titlebar(Titlebar::new(36.))
    };
    app.on_key_capture(State::key)
        .on_ime(|s: &mut State, e, _| s.terminal_mut().is_some_and(|term| term.ime(e)))
        .run();
}

#[cfg(test)]
mod loopback;
