use super::*;
use crate::{State, ui::*};
use rune::{Color, Cursor, El, GrowthSpec, ScrollSpec, TextStyle, col, el, row, text_input};

fn tool(
    side: usize,
    id: &str,
    glyph: &str,
    title: &str,
    enabled: bool,
    action: impl Fn(&mut Files, &mut Tx) + 'static,
) -> El {
    let button = control(format!("files-{side}-{id}"), title)
        .size(25., 26.)
        .radius(3.)
        .help(title)
        .child(icon(glyph, 14., if enabled { FG } else { LINE }));
    if enabled {
        button
            .hover(c(LINE))
            .on_press(move |s: &mut State, tx: &mut Tx| {
                if let Some(f) = s.files_mut() {
                    f.active = side;
                    action(f, tx)
                }
            })
    } else {
        button
    }
}

fn address(p: &Pane, side: usize, enabled: bool) -> El {
    let changed = p.address.text != p.path;
    let field = text_input(&p.address, TextStyle::new(14., 440.))
        .key(format!("files-{side}-path"))
        .label("路径")
        .single_line()
        .grow(1.)
        .min_w(0.)
        .h(30.)
        .color(c(FG))
        .px(5.)
        .on_edit_opt(move |s: &mut State| Some(&mut s.files_mut()?.panes[side].address))
        .on_submit(move |s: &mut State, tx: &mut Tx| {
            if let Some(f) = s.files_mut() {
                f.go(side);
            }
            tx.blur();
        });
    row()
        .w_full()
        .h(34.)
        .px(5.)
        .fill(c(FIELD))
        .border(1., c(LINE))
        .radius(4.)
        .center_y()
        .child(tool(
            side,
            "hidden",
            if p.hidden { "eye" } else { "eye-invisible" },
            "切换隐藏文件的可见性",
            true,
            move |f, _| {
                let p = &mut f.panes[side];
                p.hidden = !p.hidden;
                p.selected = None;
            },
        ))
        .child(tool(
            side,
            "parent",
            "arrow-up",
            "上级目录",
            enabled && p.path != "/" && !p.path.is_empty(),
            move |f, _| f.enter(side, ".."),
        ))
        .child(tool(
            side,
            "home",
            "hdd",
            "主目录",
            enabled,
            move |f, _| f.request(side, "~".into(), Action::Read),
        ))
        .child(field)
        .child(tool(
            side,
            "history",
            "history",
            "历史记录",
            enabled && !p.history.is_empty(),
            move |f, tx| f.prompt(side, Prompt::History, tx),
        ))
        .child(tool(
            side,
            "go",
            if changed { "arrow-right" } else { "reload" },
            if changed { "前往" } else { "刷新" },
            enabled,
            move |f, _| f.go(side),
        ))
}

fn actions(f: &Files, side: usize) -> El {
    let p = &f.panes[side];
    let ready = !f.transferring && !p.busy && !p.path.is_empty();
    let selected = ready && p.selected().is_some();
    let mut bar = row()
        .w_full()
        .h(36.)
        .center_y()
        .gap(2.)
        .px(3.)
        .child(icon("search", 13., MUTED))
        .child(
            text_input(&p.filter, TextStyle::new(13., 430.))
                .key(format!("files-{side}-filter"))
                .label("筛选文件")
                .single_line()
                .grow(1.)
                .min_w(0.)
                .h(26.)
                .px(6.)
                .placeholder("搜索", c(MUTED))
                .color(c(FG))
                .on_edit_opt(move |s: &mut State| Some(&mut s.files_mut()?.panes[side].filter)),
        );
    if !p.filter.text.is_empty() {
        bar = bar.child(tool(
            side,
            "clear",
            "close-circle",
            "清空筛选",
            true,
            move |f, _| f.panes[side].filter = TextEdit::new(""),
        ));
    }
    for (id, glyph, prompt, active) in [
        ("mkdir", "folder-add", Prompt::Mkdir, ready),
        ("create", "file-add", Prompt::Create, ready),
        ("rename", "edit", Prompt::Rename, selected),
        (
            "delete",
            "delete",
            Prompt::Remove,
            selected || ready && !p.marked.is_empty(),
        ),
    ] {
        bar = bar.child(tool(
            side,
            id,
            glyph,
            prompt.title(),
            active,
            move |f, tx| f.prompt(side, prompt, tx),
        ));
    }
    if side == 1 {
        let ok = selected && p.selected().is_some_and(|v| v.kind == Kind::File);
        bar = bar
            .child(tool(
                side,
                "editor",
                "file-text",
                "编辑远程文本",
                ok,
                |f, _| f.open_document(false),
            ))
            .child(tool(
                side,
                "compare",
                "swap",
                "与本地选中或同名文件对比",
                ok,
                |f, _| f.open_document(true),
            ));
    }
    bar = bar.child(tool(
        side,
        "select",
        "select",
        "全选可见项 / 取消勾选",
        ready,
        move |f, _| {
            let p = &mut f.panes[side];
            if p.marked.is_empty() {
                let q = p.filter.text.to_lowercase();
                p.marked = p
                    .entries
                    .iter()
                    .enumerate()
                    .filter_map(|(i, e)| p.visible(e, &q).then_some(i))
                    .collect()
            } else {
                p.marked.clear()
            }
        },
    ));
    if f.remote {
        let (glyph, title) = if side == 0 {
            ("upload", "上传")
        } else {
            ("download", "下载")
        };
        let can_copy = selected
            && !f.panes[1 - side].busy
            && !f.panes[1 - side].path.is_empty()
            && p.selected()
                .is_some_and(|e| matches!(e.kind, Kind::File | Kind::Directory));
        bar = bar.child(tool(
            side,
            "transfer",
            glyph,
            title,
            can_copy || ready && !p.marked.is_empty(),
            move |f, _| f.transfer(side),
        ));
    }
    bar
}

fn header(p: &Pane, side: usize) -> El {
    let mut bar = row().w_full().h(30.).center_y().px(5.);
    for (name, sort, width) in [
        ("名称", Sort::Name, 0.),
        ("大小", Sort::Size, 77.),
        ("修改时间", Sort::Modified, 124.),
        ("权限", Sort::Permissions, 52.),
    ] {
        let mut item = row()
            .h(30.)
            .center_y()
            .gap(3.)
            .cursor(Cursor::Pointer)
            .key(format!("files-{side}-sort-{name}"))
            .on_press(move |s: &mut State| {
                if let Some(f) = s.files_mut() {
                    f.panes[side].sort(sort);
                }
            });
        item = if width == 0. {
            item.grow(1.).min_w(0.)
        } else {
            item.w(width)
        };
        if p.order == sort {
            item = item.child(icon(if p.reverse { "down" } else { "up" }, 10., FG));
        }
        bar = bar.child(item.child(label(name, 13., 550., FG)));
    }
    bar
}

fn time(seconds: i64) -> String {
    if seconds <= 0 {
        return String::new();
    }
    let mut tm = std::mem::MaybeUninit::<libc::tm>::uninit();
    // SAFETY: localtime_r initializes the entire tm on success and uses no shared return buffer.
    let t = unsafe {
        if libc::localtime_r(&seconds, tm.as_mut_ptr()).is_null() {
            return String::new();
        }
        tm.assume_init()
    };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        t.tm_year + 1900,
        t.tm_mon + 1,
        t.tm_mday,
        t.tm_hour,
        t.tm_min
    )
}

fn size(entry: &Entry, unit: &str) -> String {
    if entry.kind != Kind::File {
        return String::new();
    }
    if unit == "bytes" {
        return format!("{} B", entry.size);
    }
    let (base, units) = if unit == "iec" {
        (1024., ["B", "KiB", "MiB", "GiB", "TiB"])
    } else {
        (1000., ["B", "KB", "MB", "GB", "TB"])
    };
    let mut value = entry.size as f64;
    for unit in units {
        if value < base || unit == units[4] {
            return if unit == "B" {
                format!("{} B", entry.size)
            } else {
                format!("{value:.1} {unit}")
            };
        }
        value /= base;
    }
    String::new()
}

fn file_row(
    e: &Entry,
    side: usize,
    index: usize,
    selected: bool,
    marked: bool,
    revision: u64,
    unit: &str,
) -> El {
    let glyph = match e.kind {
        Kind::Directory => "folder",
        Kind::Link => "link",
        Kind::File => "file-text",
        _ => "file",
    };
    let name = e.name.clone();
    let mut item = row()
        .w_full()
        .h(32.)
        .px(5.)
        .center_y()
        .hover(c(PRIMARY))
        .cursor(Cursor::Pointer)
        .label(&name)
        .child(
            control(format!("mark-{side}-{index}"), "选择多项")
                .size(20., 26.)
                .child(icon(
                    if marked {
                        "check-circle"
                    } else {
                        "plus-circle"
                    },
                    13.,
                    if marked { PRIMARY } else { MUTED },
                ))
                .on_press(move |s: &mut State| {
                    if let Some(f) = s.files_mut()
                        && f.panes[side].revision == revision
                    {
                        let p = &mut f.panes[side];
                        if !p.marked.insert(index) {
                            p.marked.remove(&index);
                        }
                        f.active = side;
                    }
                }),
        )
        .child(
            row()
                .grow(1.)
                .min_w(0.)
                .gap(7.)
                .center_y()
                .child(
                    icon(glyph, 15., if e.directory() { 0xf5c661 } else { FG }).on_drag(
                        move |s: &mut State, ev, _| {
                            if matches!(ev.phase, rune::Phase::Up)
                                && let Some(f) = s.files_mut()
                                && f.remote
                                && f.panes[side].width > 0.
                                && (if side == 0 {
                                    ev.x > f.panes[0].width - 35.
                                        && ev.x < f.panes[0].width + f.panes[1].width - 35.
                                } else {
                                    ev.x < -35. && ev.x > -f.panes[0].width - 35.
                                })
                                && f.panes[side].revision == revision
                            {
                                f.panes[side].selected = Some(index);
                                f.transfer(side)
                            }
                        },
                    ),
                )
                .child(label(&name, 13., 450., FG).min_w(0.).grow(1.).truncate()),
        )
        .child(label(size(e, unit), 12., 430., FG).w(77.).truncate())
        .child(label(time(e.modified), 12., 430., FG).w(124.).truncate())
        .child(
            label(
                e.mode.map(|m| format!("{m:04o}")).unwrap_or_default(),
                12.,
                430.,
                FG,
            )
            .w(52.),
        )
        .on_press(move |s: &mut State| {
            if let Some(f) = s.files_mut() {
                let p = &mut f.panes[side];
                if p.revision == revision {
                    p.selected = Some(index);
                    f.active = side;
                }
            }
        });
    if selected {
        item = item.fill(c(PRIMARY));
    }
    if matches!(e.kind, Kind::Directory | Kind::Link) {
        item = item.on_double_press(move |s: &mut State| {
            if let Some(f) = s.files_mut()
                && f.panes[side].revision == revision
            {
                f.enter(side, &name);
            }
        });
    }
    col().w_full().h(36.).child(item)
}

fn pane(f: &Files, side: usize) -> El {
    let p = &f.panes[side];
    let enabled = !p.busy && !f.transferring;
    let mut title = row().w_full().h(30.).center_y().px(4.);
    if side == 1 {
        title = title.child(el().grow(1.)).child(tool(
            side,
            "refresh",
            "reload",
            "刷新",
            enabled,
            move |f, _| {
                f.request(side, f.panes[side].path.clone(), Action::Read);
            },
        ));
    }
    title = title.child(label(&p.title, 14., 500., FG).truncate().min_w(0.));
    let mut body = col()
        .key(format!("files-{side}-scroll-{}", p.revision))
        .w_full()
        .grow(1.)
        .min_h(0.)
        // Give the virtual rows an explicit rectangular paint clip. With only
        // the implicit scroll clip Rune can omit the first wheel frame after idle.
        .clip_rounded(0.)
        .scroll(ScrollSpec::default());
    if p.path != "/" && !p.path.is_empty() {
        body = body.child(
            row()
                .key(format!("files-{side}-up"))
                .w_full()
                .h(32.)
                .center_y()
                .px(5.)
                .gap(7.)
                .cursor(Cursor::Pointer)
                .hover(c(PRIMARY))
                .child(icon("folder-open", 15., 0xf5c661))
                .child(label("..", 14., 450., FG))
                .on_press(move |s: &mut State| {
                    if let Some(f) = s.files_mut() {
                        f.enter(side, "..")
                    }
                }),
        );
    }
    let query = p.filter.text.to_lowercase();
    let visible: Vec<_> = p
        .entries
        .iter()
        .enumerate()
        .filter_map(|(i, e)| p.visible(e, &query).then_some(i))
        .collect();
    let count = visible.len();
    let entries = p.entries.clone();
    let marked = p.marked.clone();
    let selected = p.selected;
    let unit = f.unit.clone();
    let revision = p.revision;
    if count > 0 {
        let keys = visible.clone();
        body = body.child(
            col()
                .key(format!("files-{side}-rows"))
                .w_full()
                .growth(GrowthSpec::default())
                .virtual_rows(
                    count,
                    36.,
                    move |_: &State, i| format!("file-{}", keys[i]).into(),
                    move |_: &State, i| {
                        let index = visible[i];
                        file_row(
                            &entries[index],
                            side,
                            index,
                            selected == Some(index),
                            marked.contains(&index),
                            revision,
                            &unit,
                        )
                    },
                ),
        );
    } else if !p.busy && !p.error {
        body = body.child(row().w_full().h(74.).center().child(label(
            "暂无数据",
            13.,
            450.,
            MUTED,
        )));
    }
    let color = if p.error { 0xff7a87 } else { MUTED };
    let mut status = row()
        .w_full()
        .h(32.)
        .center_y()
        .gap(10.)
        .px(4.)
        .child(label(format!("{count} 项"), 12., 450., MUTED))
        .child(
            label(&p.status, 12., 450., color)
                .grow(1.)
                .min_w(0.)
                .truncate()
                .help(&p.status),
        );
    if f.transferring && p.busy {
        let total = f.progress.total.load(Ordering::Relaxed);
        if total > 0 {
            let current = f.progress.bytes.load(Ordering::Relaxed).min(total);
            status = status.child(label(
                format!("{:.0}%", current as f64 * 100. / total as f64),
                12.,
                530.,
                FG,
            ));
        }
        status = status.child(tool(
            side,
            "cancel-transfer",
            "stop",
            "取消传输",
            true,
            |f, _| {
                f.progress.cancelled.store(true, Ordering::Relaxed);
            },
        ));
    }
    col()
        .key(format!("file-panel-{side}"))
        .on_layout(move |s: &mut State, [_, _, w, _]| {
            if let Some(f) = s.files_mut() {
                f.panes[side].width = w
            }
        })
        .on_drop_files(move |s: &mut State, paths, _| {
            if side == 1
                && !paths.is_empty()
                && let Some(f) = s.files_mut()
                && !f.panes[1].path.is_empty()
                && f.panes[1].address.text == f.panes[1].path
            {
                f.request(
                    1,
                    f.panes[1].path.clone(),
                    Action::Batch(paths.iter().cloned().map(Action::Drop).collect()),
                )
            }
        })
        .w(0.)
        .grow(1.)
        .min_w(0.)
        .h_full()
        .px(10.)
        .pt(4.)
        .child(title)
        .child(address(p, side, enabled))
        .child(actions(f, side))
        .child(header(p, side))
        .child(body)
        .child(status)
}

fn dialog(f: &Files, d: &Dialog) -> El {
    let close = |s: &mut State| {
        if let Some(f) = s.files_mut() {
            f.dialog = None
        }
    };
    let mut card = col()
        .key("file-dialog")
        .w(400.)
        .padding(20.)
        .gap(16.)
        .radius(6.)
        .fill(c(FIELD))
        .modal(true, close)
        .child(label(d.prompt.title(), 16., 600., FG));
    let side = d.side;
    if d.prompt == Prompt::History {
        let mut list = col().w_full().max_h(230.).scroll(ScrollSpec::default());
        for (i, path) in f.panes[side].history.iter().enumerate() {
            let path = path.clone();
            list = list.child(
                row()
                    .key(format!("file-visit-{i}"))
                    .w_full()
                    .h(32.)
                    .px(6.)
                    .center_y()
                    .cursor(Cursor::Pointer)
                    .hover(c(PRIMARY))
                    .child(label(&path, 13., 450., FG).truncate().min_w(0.))
                    .on_press(move |s: &mut State| {
                        if let Some(f) = s.files_mut() {
                            f.dialog = None;
                            f.request(side, path.clone(), Action::Read);
                        }
                    }),
            );
        }
        card = card.child(list);
    } else if d.prompt == Prompt::Remove {
        if let Some(item) = &d.item {
            card = card.child(
                label(
                    format!(
                        "将永久删除「{}」等 {} 项。此操作无法撤销。",
                        item.name,
                        f.panes[d.side].marked_items().len().max(1)
                    ),
                    14.,
                    450.,
                    FG,
                )
                .wrap(),
            );
        }
    } else {
        card = card.child(
            text_input(&d.name, TextStyle::new(14., 450.))
                .key("file-name")
                .label("名称")
                .w_full()
                .h(32.)
                .single_line()
                .px(10.)
                .border(1., c(LINE))
                .color(c(FG))
                .on_edit_opt(|s: &mut State| Some(&mut s.files_mut()?.dialog.as_mut()?.name))
                .on_submit(|s: &mut State, _| {
                    if let Some(f) = s.files_mut() {
                        f.accept();
                    }
                }),
        );
        if !d.error.is_empty() {
            card = card.child(label(&d.error, 13., 460., 0xff7a87).wrap());
        }
    }
    let mut buttons = row().gap(8.).child(el().grow(1.)).child(
        control("file-cancel", "取消")
            .size(62., 32.)
            .child(label("取消", 14., 500., FG))
            .on_press(close),
    );
    if d.prompt != Prompt::History {
        let (title, color) = if d.prompt == Prompt::Remove {
            ("删除", 0xc53048)
        } else {
            ("确定", PRIMARY)
        };
        buttons = buttons.child(
            control("file-confirm", title)
                .size(62., 32.)
                .radius(3.)
                .fill(c(color))
                .child(label(title, 14., 500., 0xffffff))
                .on_press(|s: &mut State| {
                    if let Some(f) = s.files_mut() {
                        f.accept();
                    }
                }),
        );
    }
    col()
        .absolute(0., 0.)
        .w_full()
        .h_full()
        .center()
        .fill(Color::BLACK.alpha(0.4))
        .child(card.child(buttons))
}

pub fn view(f: &Files) -> El {
    if let Some(d) = &f.document {
        return document::view(f, d);
    }
    let mut root = row()
        .key("file-browser")
        .grow(1.)
        .min_h(0.)
        .w_full()
        .child(pane(f, 0));
    if f.remote {
        root = root.child(pane(f, 1));
    }
    if let Some(d) = &f.dialog {
        root = root.child(dialog(f, d));
    }
    root
}
