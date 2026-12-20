//! Native preferences. Only Config is serialized into the workspace.
mod form;
mod passwords;
mod shortcuts;
mod themes;
pub use themes::themes;
mod palette;
use palette::{light_theme, theme_choices};
pub use palette::{set_palette, terminal_color, themed};
mod locales;
use crate::{Page, State, ui::*};
pub use locales::tr;
use rune::{Cursor, El, KeyEvent, TextEdit, TextStyle, Tx, col, el, row, text_input};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const ICONS: [(&str, &str); 4] = [
    ("newBookmark", "新书签"),
    ("bookmarks", "书签"),
    ("setting", "设置"),
    ("settingSync", "设置同步"),
];

// Previous workspaces can still contain the removed quick-connect button.
fn sidebar_icons<'de, D: serde::Deserializer<'de>>(source: D) -> Result<Vec<String>, D::Error> {
    let mut icons = Vec::<String>::deserialize(source)?;
    icons.retain(|id| id != "quickConnect");
    if icons.is_empty() {
        return Ok(Config::default().left_icons);
    }
    Ok(icons)
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(default, rename_all = "camelCase")]
pub struct Config {
    pub pinned: bool,
    pub panel_width: f32,
    pub symbols: BTreeMap<String, String>,
    pub theme: String,
    pub language: String,
    #[serde(rename = "leftSideBarIcons", deserialize_with = "sidebar_icons")]
    pub left_icons: Vec<String>,
    pub opacity: f32,
    pub use_system_title_bar: bool,
    pub screen_reader_mode: bool,
    #[serde(rename = "restoreSessionOnStart")]
    pub restore: bool,
    pub on_start_sessions: Vec<String>,
    pub init_default_tab_on_start: bool,
    pub ssh_ready_timeout: u32,
    pub keepalive_interval: u32,
    pub show_hidden_files_on_sftp_start: bool,
    pub auto_refresh_when_switch_to_sftp: bool,
    pub sftp_file_size_unit: String,
    #[serde(rename = "disableConnectionHistory")]
    pub disable_history: bool,
    #[serde(rename = "doubleClickToOpenBookmark")]
    pub double_click: bool,
    pub disable_tab_index: bool,
    pub exec_mac: String,
    pub font_size: f32,
    pub font_family: String,
    pub cursor_style: String,
    pub cursor_blink: bool,
    pub right_click_behavior: String,
    pub copy_when_select: bool,
    pub backspace_mode: String,
    pub shift_enter_mode: String,
    pub terminal_type: String,
    pub start_directory_local: String,
    pub scrollback: u32,
    pub palettes: palette::Collection,
    pub shortcuts: BTreeMap<String, String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            pinned: false,
            panel_width: 300.,
            symbols: BTreeMap::new(),
            theme: "default".into(),
            language: "zh_cn".into(),
            left_icons: ICONS.map(|(id, _)| id.to_string()).into(),
            opacity: 1.,
            use_system_title_bar: false,
            screen_reader_mode: false,
            restore: false,
            on_start_sessions: vec![],
            init_default_tab_on_start: true,
            ssh_ready_timeout: 50000,
            keepalive_interval: 10000,
            show_hidden_files_on_sftp_start: true,
            auto_refresh_when_switch_to_sftp: false,
            sftp_file_size_unit: "si".into(),
            disable_history: false,
            double_click: false,
            disable_tab_index: false,
            exec_mac: String::new(),
            font_size: 16.,
            font_family: "Maple Mono, mono, courier-new, courier, monospace".into(),
            cursor_style: "block".into(),
            cursor_blink: false,
            right_click_behavior: "context".into(),
            copy_when_select: false,
            backspace_mode: "^?".into(),
            shift_enter_mode: "\\n".into(),
            terminal_type: "xterm-256color".into(),
            start_directory_local: String::new(),
            scrollback: 3000,
            palettes: Default::default(),
            shortcuts: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Panel {
    #[default]
    Common,
    Terminal,
    Keys,
    Sync,
    Password,
}
const NAV: [(Panel, &str, &str); 5] = [
    (Panel::Common, "control", "通用"),
    (Panel::Terminal, "code", "终端"),
    (Panel::Keys, "thunderbolt", "捷径"),
    (Panel::Sync, "swap", "设置同步"),
    (Panel::Password, "key", "密码"),
];
const EDGE: u32 = 0x2e3338;

#[derive(Default)]
pub struct Preferences {
    panel: Panel,
    search: TextEdit,
    form: form::Editor,
    gallery: themes::Gallery,
    passwords: passwords::Passwords,
    recording: Option<usize>,
    query: String,
}

impl Preferences {
    pub fn reset(&mut self) {
        palette::preview(None);
        *self = Self::default();
    }
    pub fn show_sync(&mut self) {
        self.reset();
        self.panel = Panel::Sync;
    }
}

pub fn view(s: &State, width: f32, height: f32) -> El {
    locales::set(&s.config.language);
    let nav_width = 210_f32.min(width * 0.22);
    let mut nav = col().w(nav_width).gap(4.5);
    for (page, name, title) in NAV {
        let title = tr(title);
        let selected = s.prefs.panel == page;
        let mut unit = row()
            .w_full()
            .h(35.)
            .radius(7.)
            .center_y()
            .pl(14.)
            .gap(12.)
            .key(format!("prefs-{name}"))
            .label(title)
            .role("tab")
            .cursor(Cursor::Pointer)
            .hover(c(EDGE))
            .on_press(move |s: &mut State| {
                s.prefs.reset();
                s.prefs.panel = page;
                if page == Panel::Password {
                    passwords::refresh(s);
                }
            });
        if selected {
            unit = unit
                .fill(c(EDGE))
                .child(
                    el().absolute(0., 0.)
                        .size(12., 35.)
                        .radius(7.)
                        .fill(c(PRIMARY)),
                )
                .child(
                    el().absolute(3., 0.)
                        .size(14., 35.)
                        .radius(7.)
                        .fill(c(EDGE)),
                );
        }
        nav = nav.child(unit.child(icon(name, 12., FG)).child(label(
            title,
            12.,
            if selected { 650. } else { 450. },
            FG,
        )));
    }
    let right = width - nav_width - 20.;
    let w = (right - 8.).min(852.);
    let body = match s.prefs.panel {
        Panel::Keys => shortcuts::page(s, w, height),
        Panel::Password => passwords::page(s, w, height),
        Panel::Sync => crate::cloud::view(s, right, height),
        _ => form::page(s, w, height),
    };
    row()
        .size(width, height)
        .gap(20.)
        .child(nav)
        .child(col().size(right, height).items_center().child(body))
}

pub fn poll(s: &mut State, tx: &mut Tx) -> bool {
    if s.page == Page::Themes {
        return themes::poll(s, tx);
    }
    if s.page != Page::Settings {
        return false;
    }
    if s.prefs.query != s.prefs.search.text {
        s.prefs.query.clone_from(&s.prefs.search.text);
        tx.scroll_to_y("setting-list", 0.);
    }
    form::poll(s)
}
pub fn key(s: &mut State, e: &KeyEvent, tx: &mut Tx) -> bool {
    s.page == Page::Themes && themes::key(s, &e.key)
        || s.page == Page::Settings && passwords::key(s, &e.key)
        || shortcuts::key(s, e, tx)
}
fn headline(title: &str) -> El {
    row()
        .w_full()
        .h(32.)
        .center_y()
        .child(label(tr(title), 23., 660., FG))
        .child(el().grow(1.))
}
fn search(s: &State, hint: &'static str) -> El {
    let mut field = row()
        .h(32.)
        .grow(1.)
        .min_w(0.)
        .px(12.)
        .gap(4.)
        .center_y()
        .radius(3.)
        .fill(c(FIELD))
        .border(1., c(LINE))
        .child(icon("search", 14., 0xbbbbbb))
        .child(
            text_input(&s.prefs.search, TextStyle::new(14., 460.))
                .key("settings-search")
                .single_line()
                .color(c(FG))
                .min_w(0.)
                .grow(1.)
                .no_focus_ring()
                .label(tr(hint))
                .placeholder(tr(hint), c(MUTED))
                .on_edit(|s: &mut State| &mut s.prefs.search),
        );
    if !s.prefs.search.text.is_empty() {
        field = field.child(
            control("prefs-clear-query", "清除")
                .size(15., 23.)
                .child(icon("close-circle", 14., MUTED))
                .on_press(|s: &mut State| s.prefs.search = TextEdit::default()),
        );
    }
    field
}

fn button(id: &str, title: &str, primary: bool) -> El {
    let title = tr(title);
    let item = control(id.to_owned(), title.to_owned())
        .h(32.)
        .px(15.)
        .gap(8.)
        .radius(3.)
        .child(
            label(title, 14., 430., if primary { 0xffffff } else { 0xbbbbbb })
                .min_w(0.)
                .truncate(),
        );
    if primary {
        item.fill(c(0x0677ad)).hover(c(PRIMARY))
    } else {
        item.border(1., c(LINE)).fill(c(FIELD)).hover(c(EDGE))
    }
}

fn text_width(text: &str) -> f32 {
    rune::text::measure(text, &[], TextStyle::new(14., 450.), None)
        .0
        .ceil()
}
fn none_found() -> El {
    col()
        .w_full()
        .h(140.)
        .center()
        .gap(8.)
        .child(icon("file-search", 36., LINE))
        .child(label("暂无数据", 14., 450., MUTED))
}
fn retain_themes(target: &mut Config, old: &Config) {
    target.palettes = old.palettes.clone();
}

// Additional Ant Design symbols for preferences. See assets/ANT-LICENSE.
fn icon(name: &str, size: f32, color: u32) -> El {
    static EXTRA: std::sync::LazyLock<Vec<rune::Icon>> = std::sync::LazyLock::new(|| {
        include_str!("preferences/icons.tsv")
            .lines()
            .map(|line| {
                let (name, body) = line.split_once('\t').unwrap();
                rune::Icon {
                    name,
                    view: 896.,
                    body,
                }
            })
            .collect()
    });
    if let Some(symbol) = EXTRA.iter().find(|glyph| glyph.name == name) {
        rune::icon(symbol, size).color(c(color))
    } else {
        crate::ui::icon(name, size, color)
    }
}

// Use the settings form validators for legacy values. Never inherit an
// executable, session auto-connect list, token, or app unlock configuration.
pub(crate) fn import_appearance(config: &mut Config, values: serde_json::Value) -> usize {
    let mut migrated = 0;
    let serde_json::Value::Object(values) = values else {
        return 0;
    };
    for (key, mut value) in values {
        if matches!(
            key.as_str(),
            "execMac" | "onStartSessions" | "restoreSessionOnStart" | "startDirectoryLocal"
        ) {
            continue;
        }
        let Some(panel) = [Panel::Common, Panel::Terminal]
            .into_iter()
            .find(|p| form::known(*p, &key))
        else {
            continue;
        };
        if key == "leftSideBarIcons"
            && let Some(icons) = value.as_array_mut()
        {
            icons.retain(|id| ICONS.iter().any(|(k, _)| id == k));
        }
        if let Ok(next) = form::patch(config, panel, serde_json::json!({(key):value})) {
            *config = next;
            migrated += 1;
        }
    }
    migrated
}
