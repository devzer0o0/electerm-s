//! The bookmark tree is shared by the floating navigator and bookmark editor.
use crate::{Page, State, model::Bookmark, preferences::tr, ui::*};
use rune::{Color, Cursor, El, TextStyle, Tx, col, el, row, text_input};

pub fn tab(title: &str, selected: bool) -> El {
    let w = rune::text::measure(title, &[], TextStyle::new(14., 500.), None)
        .0
        .round();
    col()
        .w(w)
        .h(46.)
        .cursor(Cursor::Pointer)
        .role("tab")
        .label(title.to_string())
        .items_center()
        .child(row().h(44.).center_y().child(label(
            title,
            14.,
            500.,
            if selected { PRIMARY } else { 0xbbbbbb },
        )))
        .child(el().h(2.).w_full().fill(if selected {
            c(PRIMARY)
        } else {
            Color::TRANSPARENT
        }))
}
pub fn sidebar(s: &State, height: f32) -> El {
    let mut icons = col()
        .key("sidebar")
        .w(43.)
        .h(height)
        .fill(c(BG))
        .scroll(rune::ScrollSpec::default())
        .child(
            control("sidebar-menu", "菜单")
                .size(43., 56.)
                .child(icon("electerm", 28., 0x777777))
                .on_press(|s: &mut State| s.toggle_menu()),
        )
        .child(el().h(5.));
    for id in &s.config.left_icons {
        let (name, title, selected) = match id.as_str() {
            "newBookmark" => ("plus-circle", "新书签", false),
            "bookmarks" => ("book", "书签", s.page == Page::Bookmarks),
            "setting" => ("setting", "设置", s.page == Page::Settings),
            "settingSync" => ("cloud-sync", "设置同步", false),
            _ => continue,
        };
        icons = icons.child(
            control(format!("sidebar-{id}"), tr(title))
                .w_full()
                .h(if name == "plus-circle" { 51. } else { 48.5 })
                .hover_group()
                .child(
                    icon(
                        name,
                        if name == "plus-circle" { 22. } else { 20. },
                        if selected { 0xffffff } else { MUTED },
                    )
                    .group_color(Color::WHITE),
                )
                .on_press(move |s: &mut State| match name {
                    "plus-circle" => s.new_bookmark(),
                    "book" => s.toggle_sidebar(),
                    "setting" => s.navigate(Page::Settings),
                    "cloud-sync" => {
                        s.navigate(Page::Settings);
                        s.prefs.show_sync();
                    }
                    _ => unreachable!(),
                }),
        );
    }
    icons
}

fn badge(b: &Bookmark) -> El {
    let color = rune::hex(&b.color).unwrap_or(c(0x24292e));
    el().size(11.5, 11.5).radius(6.).fill(color)
}

fn entry(s: &State, b: &Bookmark, key: String, mode: ListMode) -> El {
    let item = b.clone();
    let editor = mode == ListMode::Editor;
    let selected = if s.tree.focused {
        s.tree.cursor == b.id
    } else if editor {
        s.editing == b.id
    } else {
        !s.selected.is_empty() && s.selected == key
    };
    let history = mode == ListMode::History;
    let mut unit = row()
        .key(key.clone())
        .label(b.caption())
        .role("button")
        .w_full()
        .h(if history { 36. } else { 26. })
        .center_y()
        .gap(6.)
        .pl(if history {
            16.
        } else {
            18. + (b.group.matches('/').count().min(5) as f32) * 10.
        })
        .hover_group()
        .cursor(Cursor::Pointer)
        .hover(c(PRIMARY))
        .fill(if selected {
            c(PRIMARY)
        } else {
            Color::TRANSPARENT
        })
        .child(badge(b))
        .child(
            label(
                b.caption(),
                if editor { 12. } else { 13. },
                450.,
                if !history && !s.filter.text.trim().is_empty() {
                    0xf5c661
                } else {
                    FG
                },
            )
            .min_w(0.)
            .grow(1.)
            .truncate()
            .group_color(Color::WHITE),
        );
    let secondary = b.clone();
    unit = unit.on_secondary_press(move |s: &mut State, _, _| s.edit(secondary.clone()));
    if editor {
        let id = b.id.clone();
        if s.tree.multi {
            return unit
                .child(icon(
                    if s.tree.selected.contains(&b.id) {
                        "check-circle"
                    } else {
                        "plus-circle"
                    },
                    14.,
                    PRIMARY,
                ))
                .on_press(move |s: &mut State| {
                    if !s.tree.selected.insert(id.clone()) {
                        s.tree.selected.remove(&id);
                    }
                    s.tree.confirm = false;
                });
        }
        let group = b.group.clone();
        unit = unit.child(
            icon("drag", 14., MUTED).on_drag(move |s: &mut State, ev, _| {
                if matches!(ev.phase, rune::Phase::Up) {
                    s.move_row(&group, &id, ev.dy)
                }
            }),
        );
        let source = b.clone();
        return unit
            .child(
                control(format!("duplicate-{}", b.id), "复制为新书签")
                    .size(22., 22.)
                    .group_opacity(0., 1.)
                    .child(icon("copy", 13., 0xffffff))
                    .on_press(move |s: &mut State| {
                        let mut copy = source.clone();
                        copy.title = format!(
                            "{} 副本",
                            if copy.title.is_empty() {
                                &copy.host
                            } else {
                                &copy.title
                            }
                        );
                        copy.id.clear();
                        copy.options.profile.clear();
                        copy.options.watcher.clear();
                        copy.options.monitor = false;
                        copy.login_id = None;
                        copy.keychain_key = false;
                        s.edit(copy);
                        s.notice = "请核对副本，密码、内嵌私钥和登录脚本未复制".into();
                    }),
            )
            .on_press(move |s: &mut State| s.edit(item.clone()));
    }
    if s.config.double_click {
        unit = unit
            .on_press(move |s: &mut State| s.selected = key.clone())
            .on_double_press(move |s: &mut State| s.connect(item.clone(), String::new()));
    } else {
        unit = unit.on_press(move |s: &mut State| s.connect(item.clone(), String::new()));
    }
    let mut detail = b.clone();
    if history {
        detail.id.clear();
        detail.login_id = None;
        detail.keychain_key = false;
        detail.options.profile.clear();
        detail.options.watcher.clear();
        detail.options.monitor = false
    }
    let mut actions = row().group_opacity(0., 1.).center_y().child(
        control(
            format!("edit-{}", b.caption()),
            if history {
                "添加书签"
            } else {
                "编辑书签"
            },
        )
        .size(24., 24.)
        .child(icon(if history { "book" } else { "edit" }, 13., 0xffffff))
        .on_press(move |s: &mut State| s.edit(detail.clone())),
    );
    if history {
        let target = b.clone();
        actions = actions.child(
            control(format!("remove-{}", b.caption()), "删除历史记录")
                .size(24., 24.)
                .child(icon("delete", 13., 0xffffff))
                .on_press(move |s: &mut State| {
                    s.history.retain(|v| !v.tab.same_target(&target));
                    s.save();
                }),
        );
    }
    unit.child(actions)
}

pub fn history(s: &State, id: &str) -> El {
    let mut panel = col().key(id.to_string()).w_full().min_h(0.).grow(1.);
    if s.history.is_empty() || s.config.disable_history {
        return panel;
    }
    let mut items: Vec<_> = s.history.iter().enumerate().collect();
    if s.by_frequency {
        items.sort_by_key(|(_, v)| std::cmp::Reverse(v.count));
    }
    panel = panel.child(
        row()
            .px(16.)
            .w_full()
            .h(20.)
            .center_y()
            .child(
                control(format!("{id}-frequency"), "按频率排序")
                    .gap(5.)
                    .child(switch(s.by_frequency))
                    .child(label(tr("按频率排序"), 12., 500., FG))
                    .on_press(|s: &mut State| {
                        s.by_frequency = !s.by_frequency;
                        s.save();
                    }),
            )
            .child(el().grow(1.))
            .child(
                control(format!("{id}-clear"), "清空访问历史")
                    .size(16., 16.)
                    .child(icon("unordered-list", 12., MUTED))
                    .on_press(|s: &mut State| {
                        s.history.clear();
                        s.save();
                    }),
            ),
    );
    panel.child(el().h(15.)).child(
        col()
            .key(format!("{id}-list"))
            .min_h(0.)
            .grow(1.)
            .w_full()
            .scroll(rune::ScrollSpec::default())
            .children(
                items
                    .into_iter()
                    .map(|(i, v)| entry(s, &v.tab, format!("{id}-{i}"), ListMode::History)),
            ),
    )
}

#[derive(Clone, Copy, PartialEq)]
enum ListMode {
    Navigator,
    Editor,
    History,
}
fn matches_query(b: &Bookmark, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    let subject = format!("{} {} {}", b.group, b.caption(), b.description).to_lowercase();
    query.split_whitespace().all(|word| {
        if let Some(no) = word.strip_prefix('!') {
            no.is_empty() || !subject.contains(no)
        } else {
            subject.contains(word)
        }
    })
}

#[test]
fn search_addresses_descriptions_and_exclusions() {
    let b = Bookmark {
        title: "数据库".into(),
        host: "DB.Example".into(),
        group: "区域/生产".into(),
        description: "财务".into(),
        ..Default::default()
    };
    assert!(matches_query(&b, "db.example 财务 区域 !测试"));
    assert!(!matches_query(&b, "db.example !生产"));
    assert!(!matches_query(&b, "数据库 测试"));
}
pub fn group_bookmarks<'a>(s: &'a State, group: &str) -> Vec<&'a Bookmark> {
    let query = s.filter.text.trim().to_lowercase();
    let mut bookmarks: Vec<_> = s
        .bookmarks
        .iter()
        .filter(|b| {
            if b.group != group {
                return false;
            }
            matches_query(b, &query)
        })
        .collect();
    if s.order != 0 {
        bookmarks.sort_by_cached_key(|b| {
            if s.order > 2 {
                b.host.to_lowercase()
            } else {
                b.caption().to_lowercase()
            }
        });
        if matches!(s.order, 2 | 4) {
            bookmarks.reverse();
        }
    }
    bookmarks
}
pub fn tree(s: &State, editor: bool, width: f32) -> El {
    let query = s.filter.text.trim().to_lowercase();
    let mut list = col().w(width).grow(1.).min_h(0.);
    if editor {
        let mut tools = row().w_full().h(32.).center_y();
        for (name, title) in [
            ("book", "新书签"),
            ("folder", "新建分类"),
            ("edit", "编辑分类"),
            ("export", "导出书签"),
            ("import", "导入书签"),
            ("code", "新建本地终端"),
        ] {
            let plus = matches!(name, "book" | "folder");
            tools = tools.child(
                control(format!("tree-{name}"), tr(title))
                    .size(if plus || name == "code" { 45. } else { 31. }, 32.)
                    .border(1., c(LINE))
                    .fill(c(FIELD))
                    .hover(c(0x30303a))
                    .child(icon(name, 13., 0xbbbbbb))
                    .children(plus.then(|| icon("plus", 10., FG).absolute(33., 0.)))
                    .on_press(move |s: &mut State, tx: &mut Tx| match name {
                        "book" => s.new_bookmark(),
                        "folder" | "edit" => s.group_dialog(name == "edit", tx),
                        "code" => s.edit(Bookmark::local()),
                        "export" => s.bookmark_file(true, tx),
                        _ => s.bookmark_file(false, tx),
                    }),
            );
        }
        list = list
            .child(
                tools.child(el().grow(1.)).child(
                    control("fold-tree", "展开或收起所有分类")
                        .size(24., 24.)
                        .child(icon("menu", 12., FG))
                        .on_press(State::expand_all),
                ),
            )
            .child(crate::tree::tools(s));
    }
    list = list.child(
        row()
            .w(width.min(258.))
            .h(32.)
            .border(1., c(LINE))
            .fill(c(FIELD))
            .radius(3.)
            .center_y()
            .child(
                text_input(&s.filter, TextStyle::new(13., 400.))
                    .key("search-bookmarks")
                    .label("搜索书签")
                    .single_line()
                    .grow(1.)
                    .min_w(0.)
                    .px(10.)
                    .color(c(FG))
                    .no_focus_ring()
                    .on_focus_change(|s: &mut State, on, _| s.tree.focused = on)
                    .on_edit(|s: &mut State| {
                        s.tree.cursor.clear();
                        &mut s.filter
                    }),
            )
            .child(
                control("search", "搜索")
                    .size(31., 32.)
                    .border(1., c(LINE))
                    .child(icon("search", 13., 0xbbbbbb))
                    .on_press(|_: &mut State, tx: &mut Tx| tx.focus("search-bookmarks", false)),
            )
            .child(
                control("sort-bookmarks", "排序")
                    .size(31., 32.)
                    .border(1., c(LINE))
                    .child(icon(
                        if matches!(s.order, 2 | 4) {
                            "sort-descending"
                        } else {
                            "sort-ascending"
                        },
                        13.,
                        0xbbbbbb,
                    ))
                    .on_press(|s: &mut State| {
                        s.order = (s.order + 1) % 5;
                        s.save();
                    }),
            ),
    );
    let mut tree = col()
        .key("bookmark-tree")
        .grow(1.)
        .min_h(0.)
        .w_full()
        .pt(5.)
        .scroll(rune::ScrollSpec::default());
    for (idx, group) in s.groups.iter().enumerate() {
        if crate::tree::hidden(s, group) {
            continue;
        }
        let matches = group.to_lowercase().contains(&query);
        let bookmarks = group_bookmarks(s, group);
        if !matches && bookmarks.is_empty() {
            continue;
        }
        let open = !s.collapsed.contains(group) || !query.is_empty();
        let name = group.clone();
        tree = tree.child(
            row()
                .key(format!("group-{idx}"))
                .pl((group.matches('/').count().min(5) as f32) * 10.)
                .w_full()
                .h(26.)
                .cursor(Cursor::Pointer)
                .center_y()
                .gap(6.)
                .child(icon(
                    if open { "caret-down" } else { "caret-right" },
                    11.,
                    FG,
                ))
                .children(
                    s.group_colors
                        .get(group)
                        .and_then(|color| rune::hex(color))
                        .map(|color| el().size(10., 10.).radius(1.).fill(color)),
                )
                .children(s.config.symbols.get(group).map(|v| label(v, 12., 450., FG)))
                .child(
                    label(group.rsplit('/').next().unwrap_or(group), 13., 700., FG)
                        .truncate()
                        .grow(1.),
                )
                .children(editor.then(|| {
                    let g = group.clone();
                    icon("drag", 14., MUTED).on_drag(move |s: &mut State, ev, _| {
                        if matches!(ev.phase, rune::Phase::Up) {
                            s.move_row(&g, "", ev.dy)
                        }
                    })
                }))
                .on_press(move |s: &mut State| {
                    s.group = name.clone();
                    if !s.collapsed.remove(&name) {
                        s.collapsed.insert(name.clone());
                    }
                    s.save();
                }),
        );
        if open {
            tree = tree.children(bookmarks.into_iter().map(|b| {
                entry(
                    s,
                    b,
                    format!("bookmark-{}", b.id),
                    if editor {
                        ListMode::Editor
                    } else {
                        ListMode::Navigator
                    },
                )
            }));
        }
    }
    list.child(tree)
}
pub fn connections(s: &mut State, tx: &mut Tx, anchor: &str) {
    let mut menu = rune::PopupMenu::new()
        .item(rune::PopupItem::new("local", "本地终端"))
        .separator();
    let mut items = Vec::new();
    for b in &s.bookmarks {
        menu = menu.item(rune::PopupItem::new(
            items.len().to_string(),
            format!("{} / {}", b.group, b.caption()),
        ));
        items.push(b.clone())
    }
    menu = menu.separator();
    for v in s.history.iter().take(12) {
        menu = menu.item(rune::PopupItem::new(
            items.len().to_string(),
            format!("最近 · {}", v.tab.caption()),
        ));
        items.push(v.tab.clone())
    }
    tx.popup_menu(menu, anchor.to_owned(), move |s: &mut State, id, _| {
        s.menu = false;
        if let Some(id) = id {
            if id == "local" {
                s.connect(Bookmark::local(), String::new())
            } else if let Ok(i) = id.parse::<usize>()
                && let Some(b) = items.get(i)
            {
                s.connect(b.clone(), String::new())
            }
        }
    })
}
pub fn panel(s: &State, w: f32, height: f32) -> El {
    let width = s.panel_width.min(w - 450.);
    let content = width - 38.;
    let body = if s.show_history {
        history(s, "drawer-history")
    } else {
        tree(s, false, content)
    };
    col()
        .key("bookmark-panel")
        .child(
            el().absolute(width - 6., 0.)
                .w(6.)
                .h_full()
                .hover(c(PRIMARY))
                .on_drag(move |s: &mut State, ev, _| {
                    if matches!(ev.phase, rune::Phase::Down) {
                        ev.data = width;
                    }
                    s.panel_width = (ev.data + ev.dx).clamp(260., (w - 450.).min(560.));
                    if matches!(ev.phase, rune::Phase::Up) {
                        s.config.panel_width = s.panel_width;
                        s.save()
                    }
                }),
        )
        .absolute(43., 36.)
        .size(width, height - 36.)
        .pl(16.)
        .pr(22.)
        .fill(c(BG))
        .child(
            row()
                .w_full()
                .h(51.)
                .gap(22.)
                .child(
                    control("pin-panel", "固定侧栏")
                        .size(22., 32.)
                        .child(icon(
                            "pushpin",
                            14.,
                            if s.config.pinned { PRIMARY } else { FG },
                        ))
                        .on_press(|s: &mut State| {
                            s.config.pinned = !s.config.pinned;
                            s.sidebar = !s.config.pinned;
                            s.save()
                        }),
                )
                .pt(5.)
                .child(el().absolute(0., 50.).w_full().h(1.).fill(c(0x40404c)))
                .child(
                    tab(tr("书签"), !s.show_history)
                        .key("bookmarks")
                        .on_press(|s: &mut State| s.show_history = false),
                )
                .child(
                    tab(tr("访问历史"), s.show_history)
                        .key("history")
                        .on_press(|s: &mut State| s.show_history = true),
                ),
        )
        .child(el().h(26.))
        .child(body)
}

pub fn home(s: &State, w: f32, h: f32) -> El {
    let hist_w = w.min(460.);
    let top = if h < 500. { 22. } else { 114. };
    col()
        .key("home")
        .clip_soft(0.)
        .w_full()
        .h_full()
        .pt(top)
        .pb(50.)
        .items_center()
        .child(logo())
        .child(el().h(if h < 500. { 18. } else { 63. }))
        .child(
            col()
                .w(hist_w)
                .grow(1.)
                .min_h(0.)
                .child(history(s, "home-history")),
        )
}
