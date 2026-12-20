use super::*;
use rune::{Align, Side, TextStyle, text_input};
use std::hash::{BuildHasher, RandomState};

fn color_code(value: &str) -> Option<String> {
    let value = value.trim();
    let digits = value.strip_prefix('#').unwrap_or(value);
    (digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| format!("#{digits}"))
}

fn apply_color(s: &mut State) {
    if let Some(color) = color_code(&s.editor.color.text) {
        s.editor.draft.color = color;
        s.editor.menu = None;
    }
}

pub(super) fn view(s: &State, menu: Menu, width: f32) -> El {
    let (anchor, w) = match menu {
        Menu::Group => ("bookmark-group", fields::field_width(width)),
        Menu::Color => ("bookmark-color", 216.),
        Menu::Share => ("bookmark-share", 230.),
        Menu::Delete => ("bookmark-delete", 245.),
    };
    let mut panel = col()
        .key("bookmark-popup")
        .w(w)
        .padding(6.)
        .radius(6.)
        .fill(c(0x2d2d37))
        .shadow(5., 12., Color::BLACK.alpha(0.28))
        .modal(true, |s: &mut State| {
            s.editor.dismiss();
        })
        .anchored(anchor, Side::Bottom, Align::Start, 4.);
    let option = |key: String, name: &str| {
        row()
            .key(key)
            .role("button")
            .label(name.to_string())
            .w_full()
            .h(32.)
            .px(8.)
            .center_y()
            .radius(4.)
            .cursor(rune::Cursor::Pointer)
            .hover(c(PRIMARY))
            .child(label(name, 14., 480., FG).grow(1.).truncate())
    };
    match menu {
        Menu::Group => {
            let mut list = col().w_full().max_h(192.).scroll(ScrollSpec::default());
            for (index, name) in s.groups.iter().enumerate() {
                let group = name.clone();
                let mut item = option(format!("bookmark-choice-{index}"), name);
                if name == &s.editor.draft.group {
                    item = item.child(icon("check", 14., FG));
                }
                list = list.child(item.on_press(move |s: &mut State| {
                    let draft = &mut s.editor.draft;
                    if let Some(color) = s.group_colors.get(&group) {
                        draft.color = color.clone();
                        s.editor.color = TextEdit::new(color);
                    }
                    draft.group = group.clone();
                    s.editor.menu = None;
                }));
            }
            panel = panel.child(list);
        }
        Menu::Color => {
            let colors = [
                "#0366d6", "#28a745", "#d73a49", "#ffab4a", "#ffd33d", "#6f42c1", "#e99695",
                "#24292e", "#6a737d",
            ];
            for band in colors.chunks(2) {
                let mut choices = row().gap(6.).h(36.);
                for &color in band {
                    choices = choices.child(
                        control(format!("bookmark-color-{color}"), color)
                            .size(99., 30.)
                            .gap(6.)
                            .radius(4.)
                            .fill(Color::WHITE)
                            .hover(c(0xdddddd))
                            .child(
                                el().size(12., 12.)
                                    .radius(6.)
                                    .fill(rune::hex(color).unwrap()),
                            )
                            .child(label(color, 13., 500., 0x24292e))
                            .on_press(move |s: &mut State| {
                                s.editor.draft.color = color.to_string();
                                s.editor.menu = None;
                            }),
                    );
                }
                if band.len() == 1 {
                    choices = choices.child(
                        control("bookmark-color-random", "生成颜色")
                            .size(99., 30.)
                            .radius(4.)
                            .fill(Color::WHITE)
                            .hover(c(0xdddddd))
                            .gap(6.)
                            .child(icon("reload", 12., 0x24292e))
                            .child(label("生成", 13., 500., 0x24292e))
                            .on_press(|s: &mut State| {
                                let value = RandomState::new().hash_one(()) & 0xffffff;
                                s.editor.draft.color = format!("#{value:06X}");
                                s.editor.menu = None;
                            }),
                    );
                }
                panel = panel.child(choices);
            }
            let color = color_code(&s.editor.color.text);
            let mut custom = row().w_full().h(32.).gap(6.).center_y().child(
                text_input(&s.editor.color, TextStyle::new(14., 400.))
                    .key("bookmark-hex")
                    .label("自定义颜色")
                    .single_line()
                    .h(32.)
                    .py(7.)
                    .px(10.)
                    .grow(1.)
                    .min_w(0.)
                    .fill(c(FIELD))
                    .radius(3.)
                    .color(c(FG))
                    .border(1., c(LINE))
                    .on_edit(|s: &mut State| &mut s.editor.color)
                    .on_submit(|s: &mut State, _| apply_color(s)),
            );
            if let Some(rgb) = color.as_deref().and_then(rune::hex) {
                custom = custom
                    .child(el().size(20., 20.).radius(4.).fill(rgb))
                    .child(
                        control("bookmark-apply-color", "使用此颜色")
                            .size(32., 32.)
                            .radius(4.)
                            .hover(c(LINE))
                            .child(icon("check", 15., FG))
                            .on_press(apply_color),
                    );
            }
            panel = panel.child(custom);
        }
        Menu::Delete => {
            panel = panel
                .child(
                    row()
                        .h(40.)
                        .center()
                        .child(label("确定删除此书签？", 14., 560., FG)),
                )
                .child(
                    option("bookmark-cancel-delete".into(), "取消")
                        .on_press(|s: &mut State| s.editor.menu = None),
                )
                .child(option("bookmark-confirm-delete".into(), "删除").on_press(
                    |s: &mut State| {
                        let id = s.editor.draft.id.clone();
                        s.editor.menu = None;
                        s.delete_bookmark(&id);
                    },
                ));
        }
        Menu::Share => {
            let mut choices = vec![("JSON", "json")];
            if s.editor.draft.kind == "ssh" {
                choices.push(("SFTP URL", "sftp"));
            }
            for (name, key) in choices {
                panel = panel.child(
                    option(format!("bookmark-copy-{key}"), name)
                        .child(icon("copy", 14., FG))
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            s.editor.menu = None;
                            match s.editor.snapshot().and_then(|b| share(&b, key)) {
                                Ok(value) => {
                                    tx.copy(value);
                                    s.notice = "已复制，不含密码".into();
                                }
                                Err(e) => s.notice = e,
                            }
                        }),
                );
            }
        }
    }
    panel
}

fn escape(input: &str) -> String {
    let mut result = String::new();
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            result.push(byte as char);
        } else {
            result.push_str(&format!("%{byte:02X}"));
        }
    }
    result
}

fn share(b: &Bookmark, key: &str) -> Result<String, String> {
    if key == "json" {
        let mut safe = b.clone();
        safe.login_id = None;
        safe.options = Default::default();
        return serde_json::to_string_pretty(&safe).map_err(|e| e.to_string());
    }
    b.validate()?;
    if key != "sftp" || b.kind != "ssh" {
        return Err("仅 SSH 书签可复制 SFTP URL".into());
    }
    let host = if b.host.contains(':') {
        format!("[{}]", b.host)
    } else {
        b.host.clone()
    };
    let user = if b.username.is_empty() {
        String::new()
    } else {
        format!("{}@", escape(&b.username))
    };
    let mut link = format!("sftp://{user}{host}");
    if b.port != 22 {
        link.push_str(&format!(":{}", b.port));
    }
    if !b.remote_dir.is_empty() {
        link.push('/');
        link.push_str(
            &b.remote_dir
                .trim_start_matches('/')
                .split('/')
                .map(escape)
                .collect::<Vec<_>>()
                .join("/"),
        );
    }
    Ok(link)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_hex_colors() {
        assert_eq!(color_code("13bAd4").as_deref(), Some("#13bAd4"));
        assert_eq!(color_code(" #24292e ").as_deref(), Some("#24292e"));
        for invalid in ["", "fff", "88ff88ff", "zzzzzz", "##aa00ff"] {
            assert!(color_code(invalid).is_none());
        }
    }

    #[test]
    fn share_only_json_and_escaped_sftp_url() {
        let b = Bookmark {
            username: "开发@lab".into(),
            host: "::1".into(),
            port: 2222,
            remote_dir: "/project/demo & logs".into(),
            ..Default::default()
        };
        assert!(share(&b, "quick").is_err());
        assert!(share(&b, "json").is_ok());
        assert!(share(&Bookmark::local(), "sftp").is_err());
        assert_eq!(
            share(&b, "sftp").unwrap(),
            "sftp://%E5%BC%80%E5%8F%91%40lab@[::1]:2222/project/demo%20%26%20logs"
        );
    }
}
