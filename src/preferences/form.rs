//! The form and the JSON editor share one field catalog and one validator.
//! A JSON document is a patch against this page, never a new workspace.
use super::*;
use rune::{PopupItem, PopupMenu, TextStyle, text_input};
use serde_json::{Value, json};
use std::collections::BTreeSet;

#[derive(Default)]
pub(super) struct Editor {
    json: Option<TextEdit>,
    json_previous: String,
    error: String,
    edits: BTreeMap<&'static str, TextEdit>,
    previous: BTreeMap<&'static str, String>,
    workspace: bool,
    reset: bool,
}

type Options = &'static [(&'static str, &'static str)];
type Sections = &'static [(&'static str, Options)];
const COMMON: Sections = &[
    (
        "外观",
        &[
            ("theme", "UI主题"),
            ("language", "语言"),
            ("leftSideBarIcons", "左侧边栏图标"),
            ("opacity", "不透明度"),
            ("useSystemTitleBar", "使用系统标题栏"),
            ("screenReaderMode", "终端中支持屏幕阅读器"),
        ],
    ),
    (
        "启动",
        &[
            ("restoreSessionOnStart", "启动时恢复上次会话"),
            ("onStartSessions", "在启动时打开书签"),
            ("initDefaultTabOnStart", "应用启动时打开默认选项卡"),
        ],
    ),
    (
        "连接",
        &[
            ("sshReadyTimeout", "SSH/SFTP 连接超时（毫秒）"),
            ("keepaliveInterval", "Keepalive间隔 (ms)"),
        ],
    ),
    (
        "SFTP",
        &[
            ("showHiddenFilesOnSftpStart", "在SFTP开始显示隐藏的文件"),
            ("autoRefreshWhenSwitchToSftp", "切换到SFTP时自动刷新"),
            ("sftpFileSizeUnit", "大小"),
        ],
    ),
    (
        "布局 · 键盘快捷键",
        &[
            ("doubleClickToOpenBookmark", "双击打开书签"),
            ("disableTabIndex", "隐藏标签页编号"),
        ],
    ),
    ("命令", &[("execMac", "macOS")]),
    ("隐私", &[("disableConnectionHistory", "禁用连接历史")]),
];
const TERMINAL: Sections = &[
    (
        "外观",
        &[
            ("fontFamily", "字体"),
            ("fontSize", "字体大小"),
            ("cursorStyle", "光标风格"),
            ("cursorBlink", "光标闪烁"),
        ],
    ),
    (
        "键盘和鼠标",
        &[
            ("rightClickBehavior", "右键行为"),
            ("copyWhenSelect", "选中文字后自动拷贝到剪贴板"),
            ("backspaceMode", "终端backspace序列"),
            ("shiftEnterMode", "Shift+Enter"),
        ],
    ),
    (
        "连接",
        &[
            ("terminalType", "默认终端类型"),
            ("startDirectoryLocal", "开始目录 (本地)"),
            ("scrollback", "保留终端显示行数"),
        ],
    ),
];

fn sections(panel: Panel) -> Sections {
    if panel == Panel::Terminal {
        TERMINAL
    } else {
        COMMON
    }
}
pub(super) fn known(panel: Panel, key: &str) -> bool {
    sections(panel)
        .iter()
        .any(|(_, fields)| fields.iter().any(|x| x.0 == key))
}

fn options(key: &str) -> Options {
    match key {
        "sftpFileSizeUnit" => &[
            ("si", "MB (1000 × 1000 B)"),
            ("iec", "MiB (1024 × 1024 B)"),
            ("bytes", "B"),
        ],
        "cursorStyle" => &[("block", "▊"), ("underline", "_"), ("bar", "|")],
        "rightClickBehavior" => &[
            ("context", "上下文菜单"),
            ("paste", "粘贴"),
            ("passthrough", "转发到终端"),
        ],
        "backspaceMode" => &[("^?", "^?"), ("^H", "^H")],
        "language" => super::locales::LANGUAGES,
        _ => &[],
    }
}

fn encode(config: &Config, panel: Panel) -> String {
    let mut values = serde_json::to_value(config).unwrap();
    values
        .as_object_mut()
        .unwrap()
        .retain(|k, _| known(panel, k));
    serde_json::to_string_pretty(&values).unwrap()
}

pub(super) fn patch(config: &Config, panel: Panel, input: Value) -> Result<Config, String> {
    let patch = input.as_object().ok_or("请输入 JSON 对象")?;
    let mut data = serde_json::to_value(config).map_err(|e| e.to_string())?;
    for (key, value) in patch {
        if !known(panel, key) {
            return Err(format!("未识别的设置 · {key}"));
        }
        let choices = options(key);
        if !choices.is_empty() && !choices.iter().any(|(k, _)| value == k) {
            return Err(format!("无效的选项 · {key}"));
        }
        data[key] = value.clone();
    }
    let mut result: Config = serde_json::from_value(data).map_err(|e| e.to_string())?;
    if !(8.0..=48.0).contains(&result.font_size) {
        return Err("字体大小应为 8 – 48".into());
    }
    if !(0.2..=1.0).contains(&result.opacity) {
        return Err("不透明度应为 0.2 – 1".into());
    }
    if result.ssh_ready_timeout < 100 {
        return Err("连接超时不能小于 100 毫秒".into());
    }
    if result.keepalive_interval > 20_000_000 {
        return Err("Keepalive 间隔不能超过 20000000 毫秒".into());
    }
    if !(1000..=100_000).contains(&result.scrollback) {
        return Err("保留终端显示行数应为 1000 – 100000".into());
    }
    if !result.exec_mac.is_empty() && !std::path::Path::new(&result.exec_mac).is_absolute() {
        return Err("请指定绝对 Shell 路径".into());
    }
    if result.terminal_type.is_empty() || result.terminal_type.chars().any(|c| c.is_control()) {
        return Err("请检查终端类型".into());
    }
    if patch.contains_key("theme")
        && !super::theme_choices(config)
            .iter()
            .any(|(id, _)| id == &result.theme)
    {
        return Err("无效主题".into());
    }
    if result
        .left_icons
        .iter()
        .any(|id| !ICONS.iter().any(|(key, _)| key == id))
    {
        return Err("无效的侧边栏图标".into());
    }
    let mut ids = BTreeSet::new();
    result.left_icons.retain(|id| ids.insert(id.clone()));
    if result.left_icons.is_empty() {
        result.left_icons = Config::default().left_icons;
    }
    Ok(result)
}

fn commit(s: &mut State, config: Config) {
    if !s.config.disable_history && config.disable_history {
        s.history.clear();
    }
    s.config = config;
    s.save();
}

fn update(s: &mut State, key: &'static str, value: Value) -> Result<(), String> {
    let panel = if known(Panel::Terminal, key) {
        Panel::Terminal
    } else {
        Panel::Common
    };
    let config = patch(&s.config, panel, json!({(key):value}))?;
    commit(s, config);
    Ok(())
}

fn select(s: &mut State, key: &'static str, value: Value) {
    if let Err(e) = update(s, key, value) {
        s.notice = e;
    }
}

fn number(key: &str) -> Option<f64> {
    match key {
        "opacity" => Some(0.05),
        "fontSize" => Some(1.),
        "sshReadyTimeout" => Some(200.),
        "scrollback" => Some(200.),
        "keepaliveInterval" => Some(1000.),
        _ => None,
    }
}

fn as_text(key: &str, value: &Value) -> String {
    match key {
        "opacity" => format!("{:.2}", value.as_f64().unwrap_or_default()),
        "fontSize" => value.as_f64().unwrap_or_default().to_string(),
        _ => value
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| value.to_string()),
    }
}

fn parse(key: &str, raw: &str) -> Result<Value, String> {
    if number(key).is_none() {
        return Ok(Value::String(raw.to_owned()));
    }
    if matches!(key, "opacity" | "fontSize") {
        if let Ok(f) = raw.parse::<f32>()
            && f.is_finite()
        {
            return Ok(json!(f));
        }
    } else if let Ok(n) = raw.parse::<u32>() {
        return Ok(json!(n));
    }
    Err(format!("{key} · 请输入有效数字"))
}

pub(super) fn poll(s: &mut State) -> bool {
    let editor = &mut s.prefs.form;
    if let Some(doc) = &editor.json {
        if editor.json_previous == doc.text {
            return false;
        }
        editor.json_previous.clone_from(&doc.text);
        let result = serde_json::from_str(&doc.text)
            .map_err(|e| e.to_string())
            .and_then(|data| patch(&s.config, s.prefs.panel, data));
        match result {
            Ok(config) => {
                editor.error.clear();
                commit(s, config);
            }
            Err(e) => editor.error = e,
        }
        return true;
    }
    let changed = editor
        .edits
        .iter()
        .find(|(key, edit)| editor.previous.get(**key) != Some(&edit.text));
    let Some((&key, edit)) = changed else {
        return false;
    };
    let raw = edit.text.clone();
    editor.previous.insert(key, raw.clone());
    let result = parse(key, &raw).and_then(|v| update(s, key, v));
    s.prefs.form.error = result.err().unwrap_or_default();
    true
}

fn mode(s: &mut State, json: bool) {
    if json == s.prefs.form.json.is_some() {
        return;
    }
    poll(s);
    if !s.prefs.form.error.is_empty() {
        s.notice = s.prefs.form.error.clone();
        return;
    }
    s.prefs.form = Editor::default();
    if json {
        let contents = encode(&s.config, s.prefs.panel);
        s.prefs.form.json = Some(TextEdit::new(&contents));
        s.prefs.form.json_previous = contents;
    }
}

fn field(key: &'static str, title: &str) -> El {
    row()
        .key(key)
        .label(title.to_owned())
        .h(32.)
        .radius(3.)
        .px(12.)
        .gap(4.)
        .center_y()
        .cursor(Cursor::Pointer)
        .fill(c(FIELD))
        .border(1., c(LINE))
        .hover(c(0x30303b))
}

fn picker(s: &State, key: &'static str, title: &str, id: &str) -> El {
    let options = if key == "theme" {
        super::theme_choices(&s.config)
    } else {
        options(key)
            .iter()
            .map(|&(a, b)| (a.to_string(), tr(b).to_string()))
            .collect()
    };
    let caption = options
        .iter()
        .find(|o| o.0 == id)
        .map(|o| o.1.as_str())
        .unwrap_or(id);
    let mut unit = field(key, title);
    if key == "theme" {
        unit = unit.child(icon(
            if super::light_theme(&s.config) {
                "sun"
            } else {
                "moon"
            },
            13.,
            0xbbbbbb,
        ));
    }
    let menu = PopupMenu::picker(options.iter().cloned(), id);
    unit = unit
        .child(
            label(caption, 14., 480., 0xbbbbbb)
                .grow(1.)
                .truncate()
                .min_w(0.),
        )
        .child(icon("down", 11., 0x56565d))
        .on_press(move |_: &mut State, tx: &mut Tx| {
            tx.popup_menu(menu.clone(), key, move |s: &mut State, pick, _| {
                if let Some(id) = pick {
                    select(s, key, json!(id));
                }
            });
        });
    if key != "language" {
        return unit.w_full();
    }
    let url = format!("https://github.com/electerm/electerm-locales/edit/master/locales/{id}.js");
    row().gap(8.).center_y().child(unit.w(98.)).child(
        control("edit-language", "编辑")
            .gap(4.)
            .child(label(tr("编辑"), 12., 470., FG))
            .child(icon("link", 11., FG))
            .on_press(move |s: &mut State, tx: &mut Tx| {
                if !s.preview && tx.open_url(&url).is_err() {
                    s.notice = "无法打开语言文件".into();
                }
            }),
    )
}

fn toggle(key: &'static str, title: &str, on: bool) -> El {
    control(key, title.to_string())
        .size(44., 22.)
        .radius(11.)
        .fill(c(if on { PRIMARY } else { 0x434345 }))
        .child(
            el().absolute(if on { 24. } else { 2. }, 2.)
                .size(18., 18.)
                .radius(9.)
                .fill(rune::Color::WHITE),
        )
        .on_press(move |s: &mut State| select(s, key, json!(!on)))
}

fn change_list(s: &mut State, key: &'static str, id: &str) {
    let mut list = if key == "leftSideBarIcons" {
        s.config.left_icons.clone()
    } else {
        s.config.on_start_sessions.clone()
    };
    if list.iter().any(|x| x == id) {
        list.retain(|x| x != id);
    } else {
        list.push(id.into());
    }
    select(s, key, json!(list));
}

fn list(s: &State, key: &'static str, title: &str) -> El {
    let icons = key == "leftSideBarIcons";
    let choices = if icons {
        ICONS
            .iter()
            .map(|&(a, b)| (a.to_string(), tr(b).to_string()))
            .collect::<Vec<_>>()
    } else {
        s.bookmarks
            .iter()
            .map(|b| (b.id.clone(), b.caption()))
            .collect()
    };
    let current = if icons {
        &s.config.left_icons
    } else {
        &s.config.on_start_sessions
    };
    let menu = PopupMenu::new().items(
        choices
            .iter()
            .map(|(id, name)| PopupItem::new(id, name).checked(current.contains(id))),
    );
    let mut tags = row().grow(1.).min_w(0.).h(24.).gap(4.).scroll_x();
    for id in current {
        let Some((_, name)) = choices.iter().find(|(value, _)| id == value) else {
            continue;
        };
        let value = id.clone();
        tags = tags.child(
            row()
                .gap(4.)
                .pl(8.)
                .pr(3.)
                .h(24.)
                .center_y()
                .radius(2.)
                .fill(c(0x393940))
                .child(label(name, 14., 450., 0xbbbbbb))
                .child(
                    control(format!("remove-{key}-{id}"), format!("移除 {name}"))
                        .size(12., 20.)
                        .child(icon("close", 9., MUTED))
                        .on_press(move |s: &mut State| change_list(s, key, &value)),
                ),
        );
    }
    if current.is_empty() {
        tags = tags.child(label(tr("请选择"), 14., 450., 0x55555e));
    }
    field(key, title)
        .w_full()
        .pl(if current.is_empty() { 12. } else { 4. })
        .child(tags)
        .child(icon("down", 11., 0x56565d))
        .on_press(move |s: &mut State, tx: &mut Tx| {
            if menu.entries().is_empty() {
                s.notice = "暂无可用书签".into();
                return;
            }
            tx.popup_menu(menu.clone(), key, move |s: &mut State, pick, _| {
                if let Some(id) = pick {
                    change_list(s, key, id);
                }
            });
        })
}

fn starting(s: &State, key: &'static str, title: &str) -> El {
    let selected = s.prefs.form.workspace;
    let mut tabs = row()
        .w_full()
        .h(37.)
        .gap(32.)
        .child(el().absolute(0., 35.).w_full().h(2.).fill(c(0x27272f)));
    for (workspace, name, icon_id) in [(false, "书签", "book"), (true, "工作区", "appstore")] {
        let fg = if selected == workspace {
            PRIMARY
        } else {
            0xbbbbbb
        };
        let mut item = row()
            .center_y()
            .gap(if workspace { 16. } else { 4. })
            .h(35.)
            .child(icon(icon_id, 14., fg))
            .child(label(tr(name), 14., 440., fg));
        if workspace {
            item = item.child(icon("question-circle", 14., fg));
        }
        let mut tab = col()
            .key(format!("start-{name}"))
            .cursor(Cursor::Pointer)
            .child(item)
            .on_press(move |s: &mut State| s.prefs.form.workspace = workspace);
        if selected == workspace {
            tab = tab.child(el().w_full().h(2.).fill(c(PRIMARY)));
        }
        tabs = tabs.child(tab);
    }
    let widget = if selected {
        let menu = PopupMenu::new().items(
            s.groups
                .iter()
                .enumerate()
                .map(|(n, g)| PopupItem::new(n.to_string(), g)),
        );
        field("workspace-start", "选择书签分类")
            .w_full()
            .child(label("选择书签分类", 14., 450., MUTED).grow(1.))
            .child(icon("down", 11., 0x56565d))
            .on_press(move |_: &mut State, tx: &mut Tx| {
                tx.popup_menu(menu.clone(), "workspace-start", |s: &mut State, pick, _| {
                    if let Some(group) = pick
                        .and_then(|n| n.parse::<usize>().ok())
                        .and_then(|i| s.groups.get(i))
                    {
                        let ids = s
                            .bookmarks
                            .iter()
                            .filter(|b| &b.group == group)
                            .map(|b| b.id.clone())
                            .collect::<Vec<_>>();
                        select(s, "onStartSessions", json!(ids));
                        s.prefs.form.workspace = false;
                    }
                });
            })
    } else {
        list(s, key, title)
    };
    col().w_full().gap(16.).child(tabs).child(widget)
}

fn input(s: &State, key: &'static str, title: &str, value: &Value) -> El {
    let initial = as_text(key, value);
    let fallback = TextEdit::new(&initial);
    let editor = &s.prefs.form;
    let edit = editor.edits.get(key).unwrap_or(&fallback);
    let point = number(key);
    let box_el = row()
        .h(32.)
        .pl(12.)
        .pr(2.)
        .center_y()
        .hover_group()
        .radius(3.)
        .border(1., c(LINE))
        .fill(c(FIELD))
        .child(
            text_input(edit, TextStyle::new(14., 460.))
                .single_line()
                .key(key)
                .label(title.to_owned())
                .color(c(0xbbbbbb))
                .no_focus_ring()
                .min_w(0.)
                .grow(1.)
                .placeholder(if key == "execMac" { "$SHELL" } else { "" }, c(MUTED))
                .on_edit(move |s: &mut State| {
                    let editor = &mut s.prefs.form;
                    editor
                        .previous
                        .entry(key)
                        .or_insert_with(|| initial.clone());
                    editor
                        .edits
                        .entry(key)
                        .or_insert_with(|| TextEdit::new(&initial))
                })
                .on_submit(|s: &mut State, tx: &mut Tx| {
                    poll(s);
                    tx.blur();
                }),
        );
    let Some(step) = point else {
        return box_el.w_full();
    };
    let mut arrows = col().group_opacity(0., 1.);
    let current = value.as_f64().unwrap_or_default();
    for (name, sign) in [("up", 1.), ("down", -1.)] {
        arrows = arrows.child(
            control(format!("{key}-{name}"), name)
                .size(20., 15.)
                .child(icon(name, 10., MUTED))
                .on_press(move |s: &mut State| {
                    let n = current + sign * step;
                    let next = if matches!(key, "opacity" | "fontSize") {
                        json!(n as f32)
                    } else {
                        json!(n as i64)
                    };
                    if update(s, key, next).is_ok() {
                        s.prefs.form.edits.remove(key);
                        s.prefs.form.error.clear();
                    }
                }),
        );
    }
    box_el.w(110.).child(arrows)
}

fn row_widget(
    s: &State,
    key: &'static str,
    title: &'static str,
    value: &Value,
    w: f32,
) -> (El, f32) {
    let stacked = matches!(
        key,
        "leftSideBarIcons" | "onStartSessions" | "execMac" | "fontFamily"
    );
    let widget = match key {
        "leftSideBarIcons" => list(s, key, title),
        "onStartSessions" => starting(s, key, title),
        "theme" => picker(s, key, title, &s.config.theme),
        _ if !options(key).is_empty() => picker(s, key, title, value.as_str().unwrap_or_default()),
        _ if value.is_boolean() => toggle(key, title, value.as_bool().unwrap()),
        _ => input(s, key, title, value),
    };
    let mut text = label(title, 14., 460., FG).min_w(0.).truncate();
    if value.is_boolean() {
        let previous = value.as_bool().unwrap();
        text = text
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut State| select(s, key, json!(!previous)));
    }
    let h = if value.is_boolean() {
        42.
    } else if key == "onStartSessions" {
        133.5
    } else if stacked {
        80.5
    } else {
        52.
    };
    let line = if stacked {
        col()
            .gap(8.)
            .child(row().center_y().h(20.5).child(text))
            .child(widget)
    } else {
        let fixed = value.is_boolean() || number(key).is_some() || key == "language";
        let wrap = if fixed {
            row()
        } else {
            row().w((w - 30.) * 0.52)
        };
        row()
            .center_y()
            .gap(10.)
            .child(text.grow(1.))
            .child(wrap.child(widget))
    };
    (
        line.key(format!("row-{key}")).w_full().h(h).px(14.).py(10.),
        h,
    )
}

fn matches(query: &str, page: &str, group: &str, key: &str, label: &str) -> bool {
    let terms = format!(
        "{page} {group} {key} {label} {} {} {}",
        tr(page),
        tr(group),
        tr(label)
    )
    .to_lowercase();
    query.split_whitespace().all(|word| terms.contains(word))
}

fn body(s: &State, w: f32) -> (El, PopupMenu) {
    let query = s.prefs.search.text.trim().to_lowercase();
    let config = serde_json::to_value(&s.config).unwrap();
    let mut scroll = col()
        .key("setting-list")
        .grow(1.)
        .min_h(0.)
        .w_full()
        .pt(12.)
        .pb(20.)
        .scroll(rune::ScrollSpec::default());
    let mut menu = PopupMenu::new();
    let mut offset = 0.;
    let current = s.prefs.panel;
    let other = if current == Panel::Terminal {
        Panel::Common
    } else {
        Panel::Terminal
    };
    for page in [current, other] {
        if query.is_empty() && page != current {
            continue;
        }
        let heading = if page == Panel::Common {
            "通用"
        } else {
            "终端"
        };
        for &(title, fields) in sections(page) {
            let mut card = col()
                .key(format!("card-{heading}-{title}"))
                .w_full()
                .border(1., c(EDGE))
                .padding(1.)
                .radius(9.);
            let mut height = 2.;
            for &(key, name) in fields {
                if s.config.restore && matches!(key, "onStartSessions" | "initDefaultTabOnStart") {
                    continue;
                }
                if !matches(&query, heading, title, key, name) {
                    continue;
                }
                let (widget, h) = row_widget(s, key, tr(name), &config[key], w);
                if height > 2. {
                    card = card.child(el().key(format!("line-{key}")).h(1.).w_full().fill(c(EDGE)));
                    height += 1.;
                }
                card = card.child(widget);
                height += h;
            }
            if height == 2. {
                continue;
            }
            let name = if query.is_empty() {
                tr(title).to_owned()
            } else {
                format!("{} · {}", tr(heading), tr(title))
            };
            menu = menu.item(PopupItem::new(offset.to_string(), tr(title)));
            scroll = scroll.child(
                col()
                    .key(format!("section-{heading}-{title}"))
                    .w_full()
                    .pb(20.)
                    .child(
                        row()
                            .h(22.)
                            .pl(2.)
                            .center_y()
                            .child(label(name, 14., 650., FG)),
                    )
                    .child(el().h(7.))
                    .child(card.h(height)),
            );
            offset += height + 49.;
        }
    }
    if query.is_empty() || matches(&query, "", "", "", "重置为默认设置") {
        let reset = s.prefs.form.reset;
        scroll = scroll.child(
            button(
                "settings-reset",
                if reset {
                    "确认重置所有设置"
                } else {
                    "重置为默认设置"
                },
                false,
            )
            .on_press(move |s: &mut State| {
                if reset {
                    let mut config = Config::default();
                    super::retain_themes(&mut config, &s.config);
                    commit(s, config);
                    s.prefs.form = Editor::default();
                } else {
                    s.prefs.form.reset = true;
                }
            }),
        );
    } else if offset == 0. {
        scroll = scroll.child(none_found());
    }
    (scroll, menu)
}

pub(super) fn page(s: &State, w: f32, h: f32) -> El {
    let ed = &s.prefs.form;
    let mut modes = row().padding(2.).h(32.).fill(c(0x111116)).radius(3.);
    for (json, icon_id, name) in [(false, "sliders", "表单"), (true, "code", "JSON")] {
        let selected = json == ed.json.is_some();
        let fg = if selected { 0xbbbbbb } else { 0x999999 };
        modes = modes.child(
            control(format!("mode-{name}"), name)
                .size(
                    if json {
                        79.
                    } else {
                        70_f32.max(text_width(tr(name)) + 40.)
                    },
                    28.,
                )
                .gap(6.)
                .radius(3.)
                .fill(if selected {
                    c(0x2d2d37)
                } else {
                    rune::Color::TRANSPARENT
                })
                .child(icon(icon_id, 14., fg))
                .child(label(tr(name), 14., 440., fg))
                .on_press(move |s: &mut State| mode(s, json)),
        );
    }
    let title = if s.prefs.panel == Panel::Terminal {
        "终端"
    } else {
        "通用"
    };
    let mut page = col()
        .size(w, h)
        .pt(5.)
        .child(headline(title).child(modes))
        .child(el().h(12.));
    if !ed.error.is_empty() {
        page = page.child(label(&ed.error, 13., 500., 0xef476f).w_full().wrap());
    }
    if let Some(doc) = &ed.json {
        let area = text_input(
            doc,
            TextStyle::new(13., 410.)
                .family(rune::Family::Named("Maple Mono, Menlo"))
                .lh(20.8),
        )
        .key("settings-json")
        .label("JSON")
        .color(c(FG))
        .padding(12.)
        .radius(4.)
        .border(1., c(LINE))
        .fill(c(FIELD))
        .w_full()
        .h(((h + 167.) * 0.48).clamp(250., 700.).min(h - 60.))
        .on_edit_opt(|s: &mut State| s.prefs.form.json.as_mut());
        return page.child(area);
    }
    let (content, menu) = body(s, w);
    let mut tools = row()
        .w_full()
        .h(32.)
        .gap(8.)
        .child(search(s, "搜索 · 通用 / 终端"));
    if s.prefs.search.text.trim().is_empty() {
        tools = tools.child(
            field("jump-section", tr("跳转到分组"))
                .w((text_width(tr("跳转到分组")) + 42.).min(w * 0.45))
                .gap(6.)
                .child(
                    label(tr("跳转到分组"), 14., 450., MUTED)
                        .min_w(0.)
                        .truncate(),
                )
                .child(icon("down", 11., 0x55555c))
                .on_press(move |_: &mut State, tx: &mut Tx| {
                    tx.popup_menu(menu.clone(), "jump-section", |_: &mut State, pick, tx| {
                        if let Some(y) = pick.and_then(|id| id.parse().ok()) {
                            tx.scroll_to_y("setting-list", y);
                        }
                    });
                }),
        );
    }
    page.child(tools).child(el().h(12.)).child(content)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn previously_saved_quick_connect_is_removed_without_reordering() {
        for (old, expected) in [
            (
                vec!["setting", "quickConnect", "bookmarks"],
                vec!["setting", "bookmarks"],
            ),
            (
                vec!["quickConnect"],
                vec!["newBookmark", "bookmarks", "setting", "settingSync"],
            ),
        ] {
            let config: Config = serde_json::from_value(json!({"leftSideBarIcons":old})).unwrap();
            assert_eq!(config.left_icons, expected);
            assert!(!encode(&config, Panel::Common).contains("quickConnect"));
            assert!(patch(&config, Panel::Common, json!({"opacity":0.95})).is_ok());
        }
    }

    #[test]
    fn json_is_a_validated_page_patch() {
        let original = Config {
            opacity: 0.75,
            ..Config::default()
        };
        let apply = |v| patch(&original, Panel::Common, v);
        assert_eq!(
            apply(json!({"disableConnectionHistory":true}))
                .unwrap()
                .opacity,
            0.75
        );
        for doc in [
            json!({"opacity":0}),
            json!({"fontSize":16}),
            json!({"theme":"bad"}),
            json!({"leftSideBarIcons":["bookmarks","alien"]}),
            json!({"screenReaderMode":1}),
            json!([]),
        ] {
            assert!(apply(doc).is_err());
        }
        let defaults = serde_json::from_str(&encode(&original, Panel::Terminal)).unwrap();
        assert!(patch(&original, Panel::Terminal, defaults).is_ok());
    }

    #[test]
    fn search_by_name_and_cross_section() {
        assert!(matches("字体 size", "终端", "外观", "fontSize", "字体大小"));
        assert!(!matches(
            "通用 字体",
            "终端",
            "外观",
            "fontSize",
            "字体大小"
        ));
        for fields in [COMMON, TERMINAL] {
            let value = serde_json::to_value(Config::default()).unwrap();
            for (_, keys) in fields {
                for &(key, _) in *keys {
                    assert!(!value[key].is_null(), "{key}");
                }
            }
        }
    }
}
