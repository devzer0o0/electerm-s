//! Palette management, editor, and terminal preview.
use super::{
    palette::{SLOTS, Theme},
    *,
};
use rune::{Color, Family, FileDialogOptions, PopupItem, PopupMenu, text};
use std::{collections::BTreeSet, fs, process::Command, sync::mpsc};

const SOFT: u32 = 0xbbbbbb;
const GREEN: u32 = 0x06d6a0;
const SITE: &str = "https://theme.electerm.org";

pub(super) struct Gallery {
    group: usize,
    tags: BTreeSet<String>,
    page: usize,
    limit: usize,
    theme: Theme,
    name: TextEdit,
    source: Option<TextEdit>,
    picker: Option<(usize, TextEdit)>,
    preview: Option<Theme>,
    remove: Option<String>,
    online: Vec<Theme>,
    request: Option<mpsc::Receiver<Result<Vec<Theme>, String>>>,
    loading_error: bool,
    focus_pending: bool,
}
impl Default for Gallery {
    fn default() -> Self {
        let theme = Theme::blank();
        let mut name = TextEdit::new(&theme.name);
        name.set_selection(0, theme.name.len());
        Self {
            group: 0,
            tags: BTreeSet::new(),
            page: 0,
            limit: 10,
            theme,
            name,
            source: None,
            picker: None,
            preview: None,
            remove: None,
            online: vec![],
            request: None,
            loading_error: false,
            focus_pending: true,
        }
    }
}
impl Gallery {
    fn edit(&mut self, theme: Theme) {
        self.stop_preview();
        self.name = TextEdit::new(&theme.name);
        self.theme = theme;
        self.focus_pending = self.theme.id.is_empty();
        self.source = None;
        self.picker = None;
        self.remove = None;
    }
    fn stop_preview(&mut self) {
        self.preview = None;
        palette::preview(None);
    }
    fn source_theme(&self) -> Result<Theme, String> {
        if let Some(text) = &self.source {
            self.theme.parse(&text.text)
        } else {
            Ok(self.theme.clone())
        }
    }
    fn draft(&self) -> Result<Theme, String> {
        let mut t = self.source_theme()?;
        t.name = self.name.text.trim().into();
        if t.name.is_empty() || t.name.chars().count() > 50 || t.name.chars().any(char::is_control)
        {
            return Err("主题名必须包含 1 – 50 个字符".into());
        }
        Ok(t)
    }
    fn readonly(&self) -> bool {
        self.theme.builtin() || self.theme.online()
    }
}

fn update(s: &mut State, mut t: Theme, apply: bool) {
    if !t.builtin() {
        if t.colors.len() != SLOTS.len() {
            s.notice = "主题数据不完整".into();
            return;
        }
        t.colors[13] = t.colors[11].clone();
        let list = &mut s.config.palettes.custom;
        if t.online() {
            t.id = list
                .iter()
                .find(|v| v.name == t.name && v.colors == t.colors)
                .map(|v| v.id.clone())
                .unwrap_or_else(crate::workspace::unique_id);
        } else if t.id.is_empty() {
            t.id = crate::workspace::unique_id();
        }
        if let Some(prev) = list.iter_mut().find(|v| v.id == t.id) {
            *prev = t.clone();
        } else {
            list.push(t.clone());
        }
    }
    if apply {
        s.config.theme = t.id.clone();
    }
    s.prefs.gallery.edit(t);
    s.notice = if apply {
        "已应用".into()
    } else {
        "已保存".into()
    };
    s.save();
}

fn save(s: &mut State, apply: bool) {
    let g = &s.prefs.gallery;
    if g.readonly() {
        return update(s, g.theme.clone(), apply);
    }
    match g.draft() {
        Ok(t) => update(s, t, apply),
        Err(e) => s.notice = e,
    }
}

fn save_color(s: &mut State) {
    let g = &mut s.prefs.gallery;
    if let Some((index, value)) = &g.picker {
        match g.theme.set(*index, value.text.trim()) {
            Ok(()) => g.picker = None,
            Err(e) => s.notice = e,
        }
    }
}

pub(super) fn key(s: &mut State, key: &rune::Key) -> bool {
    let g = &mut s.prefs.gallery;
    if key == &rune::Key::Escape {
        if g.picker.is_some() {
            g.picker = None;
        } else if g.preview.is_some() {
            g.stop_preview();
        } else if g.remove.is_some() {
            g.remove = None;
        } else {
            return false;
        }
    } else if key == &rune::Key::Enter && g.picker.is_some() {
        save_color(s);
    } else {
        return false;
    }
    true
}

fn theme_file(s: &mut State, tx: &mut Tx, export: bool) {
    let opts = FileDialogOptions {
        title: if export {
            "导出主题"
        } else {
            "从文件导入"
        }
        .into(),
        file_name: export.then(|| "electerm-theme.txt".into()),
        add_to_recent: false,
        ..Default::default()
    }
    .filter("Electerm", &["txt", "theme"]);
    if export {
        let t = match s.prefs.gallery.draft() {
            Ok(t) => t,
            Err(e) => {
                s.notice = e;
                return;
            }
        };
        let contents = format!("themeName={}\n{}\n", t.name, t.text());
        tx.save_file(opts, move |s: &mut State, result, _| match result {
            Ok(Some(path)) => {
                if let Err(e) = fs::write(path, contents) {
                    s.notice = format!("导出失败 · {e}");
                }
            }
            Err(e) => s.notice = format!("导出失败 · {e}"),
            _ => {}
        });
    } else {
        tx.open_file(opts, |s: &mut State, result, _| match result {
            Ok(Some(path)) => {
                let parsed = (|| {
                    use std::io::Read;
                    let mut input = String::new();
                    fs::File::open(path)
                        .map_err(|e| e.to_string())?
                        .take(2049)
                        .read_to_string(&mut input)
                        .map_err(|e| e.to_string())?;
                    Theme::blank().parse(&input)
                })();
                match parsed {
                    Ok(t) => s.prefs.gallery.edit(t),
                    Err(e) => s.notice = e,
                }
            }
            Err(e) => s.notice = format!("导入失败 · {e}"),
            _ => {}
        });
    }
}

fn online(data: &[u8]) -> Result<Vec<Theme>, String> {
    let doc: serde_json::Value = serde_json::from_slice(data).map_err(|e| e.to_string())?;
    let items = doc["themes"].as_array().ok_or("主题列表无效")?;
    let themes = items
        .iter()
        .take(20)
        .filter_map(|obj| {
            let id = obj["id"].as_str()?;
            if id.is_empty()
                || id.len() > 64
                || !id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
            {
                return None;
            }
            let title = obj["name"].as_str()?.trim();
            if title.is_empty() || title.chars().count() > 50 || title.chars().any(char::is_control)
            {
                return None;
            }
            let ui = &obj["uiThemeConfig"];
            let terminal = &obj["themeConfig"];
            ui["main"].as_str()?;
            terminal["foreground"].as_str()?;
            let mut t = Theme::blank();
            t.id = format!("online#{id}");
            t.name = title.to_string();
            for (index, &key) in SLOTS.iter().enumerate() {
                let v = if let Some(k) = key.strip_prefix("terminal:") {
                    &terminal[k]
                } else {
                    &ui[key]
                };
                if !v.is_null() {
                    t.set(index, v.as_str()?).ok()?;
                }
            }
            t.tags = vec![if t.light() { "light" } else { "dark" }.to_owned()];
            Some(t)
        })
        .collect();
    Ok(themes)
}

fn load(s: &mut State) {
    if s.preview || s.prefs.gallery.request.is_some() {
        return;
    }
    let (sender, recv) = mpsc::channel();
    let wake = s.wake.clone();
    s.prefs.gallery.request = Some(recv);
    s.prefs.gallery.loading_error = false;
    std::thread::spawn(move || {
        let result = Command::new("/usr/bin/curl")
            .args([
                "-q",
                "--fail",
                "--silent",
                "--max-time",
                "12",
                "--max-filesize",
                "1048576",
                "https://theme.electerm.org/api/themes/hot",
            ])
            .output()
            .map_err(|e| e.to_string())
            .and_then(|output| {
                if !output.status.success() {
                    return Err("加载失败".into());
                }
                online(&output.stdout)
            });
        let _ = sender.send(result);
        wake();
    });
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let g = &mut s.prefs.gallery;
    if g.focus_pending {
        g.focus_pending = false;
        tx.focus_when_shown("theme-name", false);
        tx.select_all_text("theme-name");
    }
    if s.prefs.query != s.prefs.search.text {
        s.prefs.query.clone_from(&s.prefs.search.text);
        g.stop_preview();
        g.page = 0;
        tx.scroll_to_y("themes-list", 0.);
    }
    let Some(Ok(result)) = g.request.as_ref().map(|rx| rx.try_recv()) else {
        return false;
    };
    g.request = None;
    match result {
        Ok(themes) => g.online = themes,
        Err(_) => g.loading_error = true,
    }
    true
}

fn mono(value: &str, size: f32, fg: Color) -> El {
    text(value.to_owned())
        .font(TextStyle::new(size, 460.).family(Family::Named("Menlo")))
        .color(fg)
}

fn swatches(t: &Theme) -> El {
    let mut line = row()
        .h(22.)
        .w(140.5)
        .px(5.)
        .gap(4.)
        .center_y()
        .radius(4.)
        .fill(t.hue(11))
        .child(icon(if t.light() { "sun" } else { "moon" }, 12., t.rgb(2)))
        .child(mono("Aa", 12., t.hue(2)));
    for i in [6, 18, 19, 20, 21, 22, 23] {
        line = line.child(el().size(10., 10.).radius(2.).fill(t.hue(i)));
    }
    line
}

fn tab(name: &str, title: &str, selected: bool, w: f32, h: f32) -> El {
    let fg = if selected { PRIMARY } else { SOFT };
    let title = tr(title);
    let w = w.max(text_width(title) + 26.);
    col()
        .w(w)
        .h(h)
        .key(format!("theme-tab-{name}"))
        .label(title.to_owned())
        .role("tab")
        .cursor(Cursor::Pointer)
        .child(
            row()
                .h(h - 2.)
                .gap(12.)
                .center_y()
                .child(icon(name, 14., fg))
                .child(label(title, 14., 420., fg)),
        )
        .child(el().h(2.).w_full().fill(if selected {
            c(PRIMARY)
        } else {
            Color::TRANSPARENT
        }))
}

fn entry(s: &State, t: &Theme, index: usize) -> El {
    let current = t.id == s.config.theme;
    let active = t.id == s.prefs.gallery.theme.id;
    let mut title = row().h(22.).gap(5.).center_y();
    if current {
        title = title.child(icon("check-circle-filled", 14., GREEN));
    }
    title = title.child(
        label(t.caption(), 14., 400., if active { 0xffffff } else { SOFT })
            .grow(1.)
            .min_w(0.)
            .truncate(),
    );
    let target = t.clone();
    let item = row()
        .w_full()
        .key(format!("theme-item-{index}"))
        .h(64.5)
        .center_y()
        .pl(10.)
        .pr(6.)
        .radius(6.)
        .cursor(Cursor::Pointer)
        .fill(if active {
            c(PRIMARY)
        } else {
            Color::TRANSPARENT
        })
        .hover(c(EDGE))
        .hover_group()
        .child(
            col()
                .grow(1.)
                .min_w(0.)
                .gap(1.)
                .child(title)
                .child(swatches(t)),
        )
        .on_press(move |s: &mut State| s.prefs.gallery.edit(target.clone()));
    let mut tools = row().group_opacity(if active { 1. } else { 0. }, 1.);
    if !t.builtin() && !t.online() {
        let id = t.id.clone();
        tools = tools.child(
            control(format!("remove-theme-{index}"), "删除主题")
                .size(22., 28.)
                .child(icon("delete", 14., FG))
                .on_press(move |s: &mut State| s.prefs.gallery.remove = Some(id.clone())),
        );
    }
    if !t.online() {
        let id = t.id.clone();
        let favorite = s.config.palettes.favorites.contains(&id);
        tools = tools.child(
            control(
                format!("favorite-{index}"),
                format!("收藏 · {}", t.caption()),
            )
            .size(22., 28.)
            .child(icon(
                if favorite { "star-filled" } else { "star" },
                14.,
                if favorite { 0xffd166 } else { FG },
            ))
            .on_press(move |s: &mut State| {
                let favorites = &mut s.config.palettes.favorites;
                if !favorites.remove(&id) {
                    favorites.insert(id.clone());
                }
                s.save();
            }),
        );
    }
    let view = t.clone();
    tools = tools.child(
        control(format!("preview-{index}"), "预览")
            .size(22., 28.)
            .child(icon("check-circle", 14., FG))
            .on_press(move |s: &mut State| {
                palette::preview(Some(&view));
                s.prefs.gallery.preview = Some(view.clone());
            }),
    );
    item.child(tools)
}

fn filters(s: &mut State, tx: &mut Tx) {
    let mut menu = PopupMenu::new()
        .item(PopupItem::new("all", "清除筛选"))
        .separator();
    for tag in [
        "networking",
        "linux",
        "development",
        "dark",
        "light",
        "neutral",
        "cool",
        "warm",
        "neon",
        "pastel",
        "retro",
        "high-contrast",
    ] {
        menu = menu.item(PopupItem::new(tag, tag).checked(s.prefs.gallery.tags.contains(tag)));
    }
    tx.popup_menu(menu, "theme-filter", |s: &mut State, pick, _| {
        let Some(tag) = pick else {
            return;
        };
        let g = &mut s.prefs.gallery;
        if tag == "all" {
            g.tags.clear();
        } else if !g.tags.remove(tag) {
            if tag == "light" || tag == "dark" {
                g.tags.remove("light");
                g.tags.remove("dark");
            }
            g.tags.insert(tag.into());
        }
        g.page = 0;
        g.stop_preview();
    });
}

fn pager(page: usize, count: usize, limit: usize, w: f32) -> El {
    let mut bar = row()
        .w_full()
        .h(32.)
        .center()
        .gap(8.)
        .child(
            control("prev-page", "上一页")
                .size(32., 32.)
                .child(icon("left", 12., if page == 0 { LINE } else { SOFT }))
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    s.prefs.gallery.page = page.saturating_sub(1);
                    tx.scroll_to_y("themes-list", 0.);
                }),
        )
        .child(
            control("choose-page", "页码")
                .size(50., 32.)
                .radius(3.)
                .fill(c(FIELD))
                .border(1., c(LINE))
                .child(label((page + 1).to_string(), 14., 480., SOFT))
                .on_press(move |_: &mut State, tx: &mut Tx| {
                    let menu = PopupMenu::picker(
                        (0..count).map(|i| (i.to_string(), (i + 1).to_string())),
                        &page.to_string(),
                    );
                    tx.popup_menu(menu, "choose-page", |s: &mut State, id, tx| {
                        if let Some(i) = id.and_then(|n| n.parse().ok()) {
                            s.prefs.gallery.page = i;
                            tx.scroll_to_y("themes-list", 0.);
                        }
                    });
                }),
        )
        .child(label(format!(" /   {count}"), 14., 480., SOFT))
        .child(
            control("next-page", "下一页")
                .size(32., 32.)
                .child(icon(
                    "right",
                    12.,
                    if page + 1 >= count { LINE } else { SOFT },
                ))
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    s.prefs.gallery.page = (page + 1).min(count - 1);
                    tx.scroll_to_y("themes-list", 0.);
                }),
        );
    if w >= 295. {
        bar = bar.child(el().w(4.)).child(
            control("themes-page-size", "每页显示")
                .size(103., 32.)
                .gap(6.)
                .radius(3.)
                .fill(c(FIELD))
                .border(1., c(LINE))
                .child(label(format!("{limit} / page"), 14., 480., SOFT))
                .child(icon("down", 11., 0x56565d))
                .on_press(move |_: &mut State, tx: &mut Tx| {
                    let menu = PopupMenu::picker(
                        [10, 20, 50, 100].map(|i| (i.to_string(), format!("{i} / page"))),
                        &limit.to_string(),
                    );
                    tx.popup_menu(menu, "themes-page-size", |s: &mut State, id, tx| {
                        if let Some(i) = id.and_then(|n| n.parse().ok()) {
                            s.prefs.gallery.limit = i;
                            s.prefs.gallery.page = 0;
                            tx.scroll_to_y("themes-list", 0.);
                        }
                    });
                }),
        );
    }
    bar
}

fn sidebar(s: &State, w: f32, h: f32) -> El {
    let g = &s.prefs.gallery;
    let toolbar = row()
        .w_full()
        .h(42.)
        .center_y()
        .gap(12.)
        .child(
            row()
                .grow(1.)
                .min_w(0.)
                .center_y()
                .gap(8.)
                .cursor(Cursor::Pointer)
                .key("theme-active")
                .child(icon("check-circle-filled", 16., GREEN))
                .child(
                    label(s.config.active().caption(), 14., 670., FG)
                        .grow(1.)
                        .min_w(0.)
                        .truncate(),
                )
                .on_press(|s: &mut State| s.prefs.gallery.edit(s.config.active().clone())),
        )
        .child(
            control("new-theme", "新主题")
                .size(96., 32.)
                .radius(3.)
                .border(1., c(LINE))
                .fill(c(FIELD))
                .gap(8.)
                .child(icon("plus", 14., SOFT))
                .child(label(tr("新主题"), 14., 430., SOFT).min_w(0.).truncate())
                .on_press(|s: &mut State, tx: &mut Tx| {
                    s.prefs.gallery.edit(Theme::blank());
                    tx.focus_when_shown("theme-name", false);
                    tx.select_all_text("theme-name");
                }),
        );
    let mut tabs = row()
        .w_full()
        .h(38.)
        .gap(12.)
        .scroll_x()
        .child(el().absolute(0., 37.).w_full().h(1.).fill(c(0x40404c)));
    let favorite_label = format!("收藏 ({})", s.config.palettes.favorites.len());
    for (index, (name, title, width)) in [
        ("unordered-list", "列表", 54.),
        ("star-filled", favorite_label.as_str(), 77.),
        ("cloud", "在线", 54.),
    ]
    .into_iter()
    .enumerate()
    {
        tabs = tabs.child(tab(name, title, g.group == index, width, 38.).on_press(
            move |s: &mut State, tx: &mut Tx| {
                let g = &mut s.prefs.gallery;
                g.stop_preview();
                g.group = index;
                g.page = 0;
                tx.scroll_to_y("themes-list", 0.);
                if index == 2 {
                    load(s);
                }
            },
        ));
    }
    let mut filter = control("theme-filter", "筛选")
        .size(24., 24.)
        .child(icon(
            "filter",
            14.,
            if g.tags.is_empty() { SOFT } else { PRIMARY },
        ))
        .on_press(filters);
    if !g.tags.is_empty() {
        filter = filter.child(label(g.tags.len().to_string(), 11., 500., PRIMARY));
    }
    let query = row()
        .w_full()
        .h(32.)
        .center_y()
        .pl(12.)
        .gap(4.)
        .radius(3.)
        .border(1., c(LINE))
        .fill(c(FIELD))
        .child(filter)
        .child(
            text_input(&s.prefs.search, TextStyle::new(14., 460.))
                .key("theme-search")
                .single_line()
                .label(tr("搜索"))
                .grow(1.)
                .min_w(0.)
                .color(c(FG))
                .placeholder(tr("搜索"), c(0x58585d))
                .no_focus_ring()
                .on_edit(|s: &mut State| &mut s.prefs.search),
        )
        .child(
            control("theme-search-button", "搜索")
                .size(32., 32.)
                .border(1., c(LINE))
                .child(icon("search", 14., SOFT))
                .on_press(|_: &mut State, tx: &mut Tx| tx.focus("theme-search", false)),
        );
    let keyword = s.prefs.search.text.trim().to_lowercase();
    let mut items = if g.group == 2 {
        g.online.iter().collect::<Vec<_>>()
    } else {
        s.config.themes().collect()
    };
    items.retain(|t| {
        (g.group != 1 || s.config.palettes.favorites.contains(&t.id))
            && t.caption().to_lowercase().contains(&keyword)
            && g.tags.iter().all(|tag| t.tags.contains(tag))
    });
    let count = items.len().div_ceil(g.limit).max(1);
    let page = g.page.min(count - 1);
    let mut list = col()
        .key("themes-list")
        .w_full()
        .min_h(0.)
        .grow(1.)
        .gap(2.)
        .scroll(rune::ScrollSpec::default());
    if items.is_empty() {
        list = list.child(if g.group == 2 && g.request.is_some() {
            label("加载中…", 14., 470., MUTED)
        } else if g.group == 2 && g.loading_error {
            button("retry-themes", "重试", false).on_press(load)
        } else {
            none_found()
        });
    }
    for (i, t) in items.iter().skip(page * g.limit).take(g.limit).enumerate() {
        list = list.child(entry(s, t, i));
    }
    let mut left = col()
        .size(w, h)
        .child(toolbar)
        .child(el().h(12.))
        .child(tabs)
        .child(el().h(9.))
        .child(query)
        .child(el().h(8.))
        .child(list)
        .child(el().h(8.));
    if count > 1 {
        left = left.child(pager(page, count, g.limit, w));
    }
    left
}

fn sample(t: &Theme, w: f32) -> El {
    let mut lines = col().grow(1.).min_w(0.);
    for index in 0..3 {
        let mut line = row().h(22.75).center_y();
        if index == 1 {
            for (value, slot) in [
                ("src/ ", 29),
                ("docs/ ", 23),
                ("build.sh* ", 20),
                ("README.md", 12),
            ] {
                line = line.child(mono(value, 13., t.hue(slot)));
            }
        } else {
            for (value, slot) in [("electerm", 19), (" ~/projects ", 21), ("❯ ", 22)] {
                line = line.child(mono(value, 13., t.hue(slot)));
            }
            line = line.child(if index == 0 {
                mono("ls -F", 13., t.hue(12))
            } else {
                el().size(7., 14.).fill(t.hue(14))
            });
        }
        lines = lines.child(line);
    }
    row()
        .w(w)
        .h(102.5)
        .px(19.)
        .py(17.)
        .border(1., c(EDGE))
        .fill(t.hue(11))
        .radius(8.)
        .child(lines)
        .child(
            row()
                .center()
                .size(40., 22.)
                .radius(3.)
                .fill(c(EDGE))
                .child(label(tr("预览"), 12., 450., FG).min_w(0.).truncate()),
        )
}

fn grid(t: &Theme, w: f32, title: &str, slots: std::ops::Range<usize>, readonly: bool) -> El {
    let count = (((w + 16.) / 168.).floor() as usize).max(2);
    let width = (w + 16.) / count as f32 - 16.;
    let mut container = col()
        .w_full()
        .child(
            row()
                .h(22.)
                .center_y()
                .child(label(tr(title), 14., 620., FG)),
        )
        .child(el().h(10.));
    let mut line = row().w_full().gap(16.);
    for (i, idx) in slots.enumerate() {
        if i > 0 && i % count == 0 {
            container = container.child(line).child(el().h(12.));
            line = row().w_full().gap(16.);
        }
        let key = SLOTS[idx].strip_prefix("terminal:").unwrap_or(SLOTS[idx]);
        let mut slot = row()
            .key(format!("color-{key}"))
            .label(key)
            .size(width, 34.)
            .gap(10.)
            .center_y()
            .radius(4.)
            .child(
                el().size(30., 30.)
                    .radius(6.)
                    .border(1., Color::srgb(0x808080).alpha(0.4))
                    .fill(t.hue(idx)),
            )
            .child(
                col()
                    .min_w(0.)
                    .grow(1.)
                    .child(label(key, 13., 400., SOFT).truncate())
                    .child(mono(t.raw(idx), 12., c(0xaaaaaa)).truncate()),
            );
        if !readonly {
            slot = slot.cursor(Cursor::Pointer).hover(c(EDGE)).on_press(
                move |s: &mut State, tx: &mut Tx| {
                    let g = &mut s.prefs.gallery;
                    g.picker = Some((idx, TextEdit::new(g.theme.raw(idx))));
                    tx.focus_when_shown("theme-color", false);
                    tx.select_all_text("theme-color");
                },
            );
        }
        line = line.child(slot);
    }
    container.child(line)
}

fn contrast(a: u32, b: u32) -> f32 {
    fn luma(v: u32) -> f32 {
        let [_, r, g, b] = v.to_be_bytes();
        let linear = |c: u8| {
            let x = f32::from(c) / 255.;
            if x <= 0.04045 {
                x / 12.92
            } else {
                ((x + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
    }
    let (a, b) = (luma(a), luma(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}
#[test]
fn theme_contrast() {
    assert!((contrast(0, 0xffffff) - 21.).abs() < 0.00001);
    assert_eq!(contrast(0x222222, 0x222222), 1.);
}
fn editor(s: &State, w: f32, h: f32) -> El {
    let gallery = &s.prefs.gallery;
    let t = &gallery.theme;
    let readonly = gallery.readonly();
    let mut head = row().h(42.).w_full().center_y().gap(10.);
    if readonly {
        head = head
            .child(
                label(t.caption(), 21., 610., FG)
                    .grow(1.)
                    .min_w(0.)
                    .truncate(),
            )
            .child(
                button("copy-theme", "复制", false).on_press(|s: &mut State| {
                    let mut t = s.prefs.gallery.theme.clone();
                    t.id.clear();
                    t.name.push_str(" 副本");
                    s.prefs.gallery.edit(t);
                }),
            );
    } else {
        let field = text_input(&gallery.name, TextStyle::new(14., 460.))
            .key("theme-name")
            .label("主题名")
            .single_line()
            .grow(1.)
            .min_w(0.)
            .h(32.)
            .px(12.)
            .py(7.)
            .radius(3.)
            .border(1., c(PRIMARY))
            .fill(c(FIELD))
            .color(c(SOFT))
            .no_focus_ring()
            .on_edit(|s: &mut State| &mut s.prefs.gallery.name);
        head = head.child(field);
        if !t.id.is_empty() && w > 520. {
            head = head.child(
                button("apply-theme", "应用", false).on_press(|s: &mut State| {
                    s.config.theme = s.prefs.gallery.theme.id.clone();
                    s.prefs.gallery.stop_preview();
                    s.notice = "已应用".into();
                    s.save();
                }),
            );
        }
        head = head.child(
            button("save-theme", "保 存", false)
                .w(64.)
                .on_press(|s: &mut State| save(s, false)),
        );
    }
    head = head.child(
        button(
            "save-apply-theme",
            if readonly {
                "应用"
            } else {
                "保存并应用"
            },
            true,
        )
        .w(if readonly {
            64.
        } else {
            102_f32.max(text_width(tr("保存并应用")) + 30.)
        })
        .on_press(|s: &mut State| save(s, true)),
    );
    let mut resources = row()
        .w_full()
        .h(24.)
        .center_y()
        .gap(8.)
        .child(
            control("theme-site", "theme.electerm.org")
                .gap(5.)
                .child(icon("skin", 14., FG))
                .child(label("theme.electerm.org", 14., 400., FG))
                .child(icon("link", 12., FG))
                .on_press(|s: &mut State, tx: &mut Tx| {
                    if !s.preview && tx.open_url(SITE).is_err() {
                        s.notice = "无法打开主题站点".into();
                    }
                }),
        )
        .child(el().grow(1.));
    let ratio = contrast(t.rgb(12), t.rgb(13));
    if w > 460. {
        resources = resources.child(
            control("theme-contrast", "生成高对比度副本")
                .help("终端前景与背景对比度 · 点击生成增强副本")
                .h(24.)
                .child(label(
                    format!("Aa  {ratio:.1}∶1"),
                    12.,
                    550.,
                    if ratio < 4.5 { 0xf5b444 } else { GREEN },
                ))
                .on_press(|s: &mut State| {
                    let Ok(mut t) = s.prefs.gallery.draft() else {
                        s.notice = "请先校验主题内容".into();
                        return;
                    };
                    t.id.clear();
                    t.name.push_str(" · 高对比度");
                    for (fg, bg) in [(2, 11), (12, 13)] {
                        let color = if contrast(0, t.rgb(bg)) > contrast(0xffffff, t.rgb(bg)) {
                            "#000000"
                        } else {
                            "#ffffff"
                        };
                        let _ = t.set(fg, color);
                    }
                    s.prefs.gallery.edit(t);
                }),
        );
    }
    if !t.id.is_empty() {
        resources = resources.child(
            control("theme-export", "导出")
                .size(65., 24.)
                .border(1., c(LINE))
                .fill(c(FIELD))
                .radius(3.)
                .gap(5.)
                .child(icon("export", 14., SOFT))
                .child(label(tr("导出"), 14., 410., SOFT).min_w(0.).truncate())
                .on_press(|s: &mut State, tx: &mut Tx| theme_file(s, tx, true)),
        );
    }
    if !readonly {
        resources = resources.child(
            control("theme-import", "从文件导入")
                .size(108., 24.)
                .border(1., c(LINE))
                .fill(c(FIELD))
                .radius(3.)
                .gap(8.)
                .child(icon("import", 14., SOFT))
                .child(
                    label(tr("从文件导入"), 14., 410., SOFT)
                        .min_w(0.)
                        .truncate(),
                )
                .on_press(|s: &mut State, tx: &mut Tx| theme_file(s, tx, false)),
        );
    }
    let tabs = row()
        .w_full()
        .h(38.)
        .gap(32.)
        .child(el().absolute(0., 36.).h(2.).w_full().fill(c(0x27272f)))
        .child(
            tab("bg-colors", "取色器", gallery.source.is_none(), 68., 38.).on_press(
                |s: &mut State| {
                    let g = &mut s.prefs.gallery;
                    match g.source_theme() {
                        Ok(value) => {
                            g.theme = value;
                            g.source = None;
                        }
                        Err(e) => s.notice = e,
                    }
                },
            ),
        )
        .child(
            tab(
                "font-size",
                "文本编辑器",
                gallery.source.is_some(),
                96.,
                38.,
            )
            .on_press(|s: &mut State| {
                let g = &mut s.prefs.gallery;
                if g.source.is_none() {
                    g.source = Some(TextEdit::new(g.theme.text()));
                }
            }),
        );
    let page = col()
        .key("theme-editor")
        .w(w)
        .h(h)
        .pt(2.)
        .scroll(rune::ScrollSpec::default())
        .child(head)
        .child(el().h(12.))
        .child(sample(t, w))
        .child(el().h(12.))
        .child(resources)
        .child(el().h(12.))
        .child(tabs)
        .child(el().h(16.));
    if let Some(doc) = &gallery.source {
        let mut area = text_input(doc, TextStyle::new(14., 450.).family(Family::SystemMono))
            .key("theme-text")
            .label("主题文本")
            .w_full()
            .h((h - 268.).max(240.))
            .padding(10.)
            .color(c(FG))
            .fill(c(FIELD))
            .border(1., c(LINE));
        if !readonly {
            area = area.on_edit_opt(|s: &mut State| s.prefs.gallery.source.as_mut());
        }
        return page.child(area);
    }
    page.child(grid(t, w, "UI", 0..12, readonly))
        .child(el().h(22.))
        .child(grid(t, w, "终端", 12..33, readonly))
}

fn dialog(s: &State, w: f32, h: f32) -> Option<El> {
    let g = &s.prefs.gallery;
    let mut card = col()
        .key("palette-modal")
        .w(330.)
        .padding(18.)
        .gap(16.)
        .radius(8.)
        .fill(c(FIELD))
        .modal(true, |s: &mut State| {
            let g = &mut s.prefs.gallery;
            g.stop_preview();
            g.remove = None;
            g.picker = None;
        });
    let mut actions =
        row()
            .gap(10.)
            .child(el().grow(1.))
            .child(
                button("dismiss-color", "取消", false).on_press(|s: &mut State| {
                    let g = &mut s.prefs.gallery;
                    g.stop_preview();
                    g.picker = None;
                    g.remove = None;
                }),
            );
    if let Some((idx, field)) = &g.picker {
        let current = palette::color(field.text.trim())
            .map_or(Color::TRANSPARENT, |(rgb, a)| Color::srgb(rgb).alpha(a));
        card = card.child(label(SLOTS[*idx], 16., 640., FG)).child(
            row()
                .center_y()
                .gap(10.)
                .child(el().size(32., 32.).radius(4.).fill(current))
                .child(
                    text_input(field, TextStyle::new(14., 480.))
                        .key("theme-color")
                        .label("颜色")
                        .single_line()
                        .grow(1.)
                        .h(32.)
                        .px(12.)
                        .border(1., c(LINE))
                        .color(c(FG))
                        .on_edit_opt(|s: &mut State| {
                            s.prefs.gallery.picker.as_mut().map(|(_, edit)| edit)
                        }),
                ),
        );
        for line in [0u32, 76, 148, 210] {
            let mut swatches = row().gap(8.);
            for (i, base) in [
                0x000000u32,
                0xff0000,
                0xff7700,
                0xf8c200,
                0x008800,
                0x00cfcf,
                0x0088ff,
                0xa440ff,
            ]
            .into_iter()
            .enumerate()
            {
                let shade = |v: u32| line + v * (255 - line) / 255;
                let rgb =
                    shade(base >> 16) << 16 | shade((base >> 8) & 255) << 8 | shade(base & 255);
                swatches = swatches.child(
                    control(format!("pick-{line}-{i}"), format!("#{rgb:06x}"))
                        .size(29., 26.)
                        .radius(4.)
                        .fill(Color::srgb(rgb))
                        .on_press(move |s: &mut State| {
                            if let Some((_, value)) = &mut s.prefs.gallery.picker {
                                *value = TextEdit::new(format!("#{rgb:06x}"));
                            }
                        }),
                );
            }
            card = card.child(swatches);
        }
        actions = actions.child(button("confirm-color", "确定", true).on_press(save_color));
    } else if let Some(t) = &g.preview {
        card = card.child(label(t.caption(), 16., 640., FG));
        actions = actions.child(
            button("apply-preview", "应用", true).on_press(|s: &mut State| {
                if let Some(t) = s.prefs.gallery.preview.take() {
                    update(s, t, true);
                }
            }),
        );
    } else if g.remove.is_some() {
        card = card.child(label("删除主题？", 16., 640., FG));
        actions = actions.child(button("confirm-remove-theme", "删除", true).on_press(
            |s: &mut State| {
                if let Some(id) = s.prefs.gallery.remove.take() {
                    s.config.palettes.custom.retain(|t| t.id != id);
                    s.config.palettes.favorites.remove(&id);
                    if s.config.theme == id {
                        s.config.theme = "default".into();
                    }
                    if s.prefs.gallery.theme.id == id {
                        s.prefs.gallery.edit(Theme::blank());
                    }
                    s.save();
                }
            },
        ));
    } else {
        return None;
    }
    Some(
        col()
            .absolute(0., 0.)
            .size(w, h)
            .center()
            .fill(Color::BLACK.alpha(0.38))
            .child(card.child(actions)),
    )
}

pub fn themes(s: &State, w: f32, h: f32) -> El {
    locales::set(&s.config.language);
    let left = 320_f32.min((w * 0.32).max(220.));
    let right = (w - left - 20.).min(1060.);
    let mut page = row()
        .size(w, h)
        .gap(20.)
        .child(sidebar(s, left, h))
        .child(editor(s, right, h));
    if let Some(overlay) = dialog(s, w, h) {
        page = page.child(overlay);
    }
    page
}

#[test]
fn online_colors_are_not_arbitrary_properties() {
    let rows=online(br##"{"themes":[
        {"id":"sky","name":"Sky","uiThemeConfig":{"main":"#346","extra":"bad"},"themeConfig":{"foreground":"rgb(1,2,3)"}},
        {"id":"bad","name":"Bad","uiThemeConfig":{"main":"#fffe"},"themeConfig":{"foreground":"#123"}}
    ]}"##).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].rgb(12), 0x010203);
    assert!(!rows[0].text().contains("extra"));
}
