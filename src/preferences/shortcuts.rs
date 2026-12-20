use super::*;
use rune::{Chord, Key, KeyPlatform};

const ACTIONS: [(&str, &str, &str); 12] = [
    ("closeCurrentTab", "关闭当前选项卡", "alt+w"),
    ("reloadCurrentTab", "重新加载当前标签页", "alt+r"),
    ("duplicateTab", "克隆标签", "alt+c"),
    ("newBookmark", "新书签", "mod+n"),
    ("newTab", "新建连接", "alt+q"),
    ("toggleAddBtn", "切换书签搜索", "alt+n"),
    ("togglefullscreen", "切换全屏", "alt+f"),
    ("zoomin", "放大", "mod+="),
    ("zoomout", "缩小", "mod+-"),
    ("prevTab", "上一个选项卡", "ctrl+shift+tab"),
    ("nextTab", "下一个选项卡", "ctrl+tab"),
    ("filePanel", "文件管理器", "alt+shift+f11"),
];

fn binding(config: &Config, index: usize) -> Option<Chord> {
    let (name, _, default) = ACTIONS[index];
    let spec = config
        .shortcuts
        .get(name)
        .map(String::as_str)
        .unwrap_or(default);
    Chord::parse(spec).ok()
}

fn record(e: &KeyEvent, base: Option<char>) -> Option<Chord> {
    let mut spec = String::new();
    if e.mods.cmd || matches!(e.key, Key::Command(_)) {
        spec.push_str("mod+");
    }
    if e.mods.ctrl {
        spec.push_str("ctrl+");
    }
    if e.mods.alt {
        spec.push_str("alt+");
    }
    if spec.is_empty() && !matches!(e.key, Key::Function(_)) {
        return None;
    }
    if e.mods.shift {
        spec.push_str("shift+");
    }
    match &e.key {
        Key::Command(c) => spec.push(*c),
        Key::Text(text) => spec.push(base.or_else(|| text.chars().next())?),
        Key::Function(i) => spec.push_str(&format!("f{i}")),
        Key::Tab => spec.push_str("tab"),
        Key::Up => spec.push_str("up"),
        Key::Down => spec.push_str("down"),
        Key::Left => spec.push_str("left"),
        Key::Right => spec.push_str("right"),
        _ => return None,
    }
    Chord::parse(&spec).ok()
}
fn used(config: &Config, index: usize, value: &Chord) -> bool {
    let same = |spec: Chord| spec.same_keys(value, KeyPlatform::current());
    ACTIONS
        .iter()
        .enumerate()
        .any(|(i, _)| i != index && binding(config, i).is_some_and(same))
        || [
            "mod+,",
            "mod+c",
            "mod+v",
            "mod+x",
            "mod+z",
            "mod+a",
            "mod+q",
            "mod+t",
            "mod+w",
            "mod+k",
            "mod+shift+f",
            "mod+f",
            "mod+d",
            "mod+shift+d",
            "mod+s",
        ]
        .iter()
        .filter_map(|spec| Chord::parse(spec).ok())
        .any(same)
        || (1..10).any(|n| Chord::parse(&format!("mod+{n}")).is_ok_and(same))
}

pub(super) fn key(s: &mut State, e: &KeyEvent, tx: &mut Tx) -> bool {
    if s.page == Page::Settings
        && s.prefs.panel == Panel::Keys
        && let Some(index) = s.prefs.recording
    {
        if e.key == Key::Escape {
            s.prefs.recording = None;
            return true;
        }
        let Some(chord) = record(e, tx.key_base()) else {
            s.notice = "请按组合键或功能键".into();
            return true;
        };
        if used(&s.config, index, &chord) {
            s.notice = "该快捷键已被使用".into();
            return true;
        }
        s.config
            .shortcuts
            .insert(ACTIONS[index].0.into(), chord.to_string());
        s.notice.clear();
        s.prefs.recording = None;
        s.save();
        return true;
    }
    if s.page != Page::Main
        || s.group_edit.is_some()
        || s.menu
        || !(e.mods.cmd
            || e.mods.ctrl
            || e.mods.alt
            || matches!(e.key, Key::Command(_) | Key::Function(_)))
    {
        return false;
    }
    let Some(i) = (0..ACTIONS.len())
        .find(|&i| binding(&s.config, i).is_some_and(|chord| chord.matches_tx(e, tx)))
    else {
        return false;
    };
    if tx.key_repeat() && !matches!(ACTIONS[i].0, "zoomin" | "zoomout") {
        return true;
    }
    let active = s.active;
    let count = s.sessions.len();
    match ACTIONS[i].0 {
        "closeCurrentTab" if count > 0 => s.close(active),
        "reloadCurrentTab" | "duplicateTab" if count > 0 && !s.preview => {
            let target = s.sessions[active].bookmark.clone();
            match s.open(target, String::new()) {
                Err(err) => s.notice = err,
                Ok(()) if ACTIONS[i].0 == "reloadCurrentTab" => s.close(active),
                Ok(()) => {}
            }
        }
        "newBookmark" => s.new_bookmark(),
        "newTab" if !s.preview => s.connect(crate::model::Bookmark::local(), String::new()),
        "toggleAddBtn" => {
            s.toggle_sidebar();
            if s.sidebar {
                tx.focus_when_shown("search-bookmarks", false);
            }
        }
        "togglefullscreen" => tx.toggle_full_screen(),
        "zoomin" | "zoomout" => {
            let n = if ACTIONS[i].0 == "zoomin" { 1. } else { -1. };
            s.config.font_size = (s.config.font_size + n).clamp(8., 48.);
            s.save();
        }
        "prevTab" if count > 0 => s.activate((active + count - 1) % count),
        "nextTab" if count > 0 => s.activate((active + 1) % count),
        "filePanel" => s.toggle_files(),
        _ => return false,
    }
    true
}

pub(super) fn page(s: &State, w: f32, h: f32) -> El {
    let mut list = col()
        .key("setting-list")
        .w_full()
        .grow(1.)
        .min_h(0.)
        .scroll(rune::ScrollSpec::default());
    let terms = s.prefs.search.text.trim().to_lowercase();
    let mut card = col().w_full().radius(9.).border(1., c(EDGE));
    let mut count = 0;
    for (i, (name, title, default)) in ACTIONS.iter().enumerate() {
        let chord = binding(&s.config, i);
        let spec = chord.as_ref().map(|v| v.to_string()).unwrap_or_default();
        let fields = format!("通用 {name} {title} {spec} {}", tr(title)).to_lowercase();
        if !terms.split_whitespace().all(|part| fields.contains(part)) {
            continue;
        }
        let recording = s.prefs.recording == Some(i);
        let current = if recording {
            "请按组合键…".into()
        } else {
            chord.as_ref().map(Chord::label).unwrap_or_default()
        };
        if count > 0 {
            card = card.child(el().h(1.).w_full().fill(c(EDGE)));
        }
        count += 1;
        let mut item = row()
            .w_full()
            .h(52.)
            .center_y()
            .px(14.)
            .gap(8.)
            .child(label(tr(title), 14., 450., FG).grow(1.));
        if s.config.shortcuts.contains_key(*name) {
            let original = Chord::parse(default).unwrap();
            item = item.child(
                control(format!("reset-{name}"), "重置")
                    .size(22., 24.)
                    .child(icon("reload", 14., MUTED))
                    .on_press(move |s: &mut State| {
                        if used(&s.config, i, &original) {
                            s.notice = "该快捷键已被使用".into();
                            return;
                        }
                        s.config.shortcuts.remove(ACTIONS[i].0);
                        s.prefs.recording = None;
                        s.save();
                    }),
            );
        }
        card = card.child(
            item.child(
                control(format!("record-{name}"), title.to_string())
                    .h(32.)
                    .px(12.)
                    .gap(8.)
                    .radius(3.)
                    .fill(if recording { c(PRIMARY) } else { c(FIELD) })
                    .hover(c(EDGE))
                    .child(label(current, 14., 490., FG))
                    .child(icon("edit", 13., FG))
                    .on_press(move |s: &mut State| s.prefs.recording = (!recording).then_some(i)),
            ),
        );
    }
    if count == 0 {
        list = list.child(none_found());
    } else {
        list = list
            .child(label(tr("通用"), 14., 640., FG))
            .child(el().h(7.))
            .child(card);
    }
    if terms.is_empty() {
        list = list.child(el().h(20.)).child(
            button("reset-shortcuts", "重置为默认设置", false).on_press(|s: &mut State| {
                s.config.shortcuts.clear();
                s.prefs.recording = None;
                s.save();
            }),
        );
    }
    col()
        .size(w, h)
        .pt(5.)
        .child(headline("捷径"))
        .child(el().h(12.))
        .child(row().w_full().h(32.).child(search(s, "搜索 · 捷径")))
        .child(el().h(24.))
        .child(list)
}

#[test]
fn chords_are_distinct_and_reserved_keys_remain_available() {
    let cfg = Config::default();
    for i in 0..ACTIONS.len() {
        let original = binding(&cfg, i).unwrap();
        assert!(!used(&cfg, i, &original));
        assert_eq!(Chord::parse(&original.to_string()).unwrap(), original);
        assert!(used(&cfg, i, &Chord::parse("mod+w").unwrap()));
    }
}
