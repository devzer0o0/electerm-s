//! Credential groups are rebuilt from Keychain on explicit user navigation.
//! Keep only bookmark IDs in the list. The edit dialog owns one protected
//! draft and a baseline so a concurrent change cannot retarget the update.
use super::*;
use crate::transport;
use rune::{Key, SecretInput, SecretString, secret_input};
use std::time::Duration;

#[derive(Default)]
pub(super) struct Passwords {
    rows: Vec<Vec<String>>,
    edit: Option<Edit>,
}
struct Edit {
    ids: Vec<String>,
    previous: SecretString,
    input: SecretInput,
}

fn group(items: impl IntoIterator<Item = (String, SecretString)>) -> Vec<Vec<String>> {
    let mut groups: Vec<(SecretString, Vec<String>)> = Vec::new();
    for (id, password) in items {
        if password.is_empty() {
            continue;
        }
        if let Some((_, ids)) = groups.iter_mut().find(|(key, _)| *key == password) {
            ids.push(id);
        } else {
            groups.push((password, vec![id]));
        }
    }
    groups.sort_by_key(|(_, rows)| std::cmp::Reverse(rows.len()));
    groups.into_iter().map(|(_, ids)| ids).collect()
}

fn fetch(s: &State) -> Result<Vec<(String, SecretString)>, String> {
    if s.preview {
        return Ok(Vec::new());
    }
    s.bookmarks
        .iter()
        .filter(|b| matches!(b.kind.as_str(), "ssh" | "ftp") && !b.id.is_empty())
        .map(|b| {
            Ok((
                b.id.clone(),
                SecretString::new(transport::credentials(&b.id)?),
            ))
        })
        .collect()
}

pub(super) fn refresh(s: &mut State) {
    s.prefs.passwords = Passwords::default();
    match fetch(s) {
        Ok(items) => s.prefs.passwords.rows = group(items),
        Err(e) => s.notice = e,
    }
}

fn start(s: &mut State, tx: &mut Tx, index: usize, copy: bool) {
    let Some(ids) = s.prefs.passwords.rows.get(index) else {
        return;
    };
    if s.preview {
        return;
    }
    match transport::credentials(&ids[0]) {
        Err(err) => s.notice = err,
        Ok(p) if p.is_empty() => refresh(s),
        Ok(p) if copy => {
            let _ = tx.copy_secret(p, Duration::from_secs(30));
            s.notice = "已复制密码".into();
        }
        Ok(p) => {
            let previous = SecretString::new(p);
            let input = previous.expose_secret(|value| SecretInput::new(value));
            s.prefs.passwords.edit = Some(Edit {
                ids: ids.clone(),
                previous,
                input,
            });
            tx.focus_when_shown("update-secret", false);
            tx.select_all_text("update-secret");
        }
    }
}

fn replace(
    edit: &Edit,
    items: Vec<(String, SecretString)>,
    mut write: impl FnMut(&str, &str) -> Result<(), String>,
) -> Result<(), String> {
    let current = items
        .into_iter()
        .filter(|(_, value)| *value == edit.previous)
        .map(|(id, _)| id)
        .collect::<Vec<_>>();
    if current.len() != edit.ids.len() || current.iter().any(|id| !edit.ids.contains(id)) {
        return Err("书签或密码已更改，请刷新列表".into());
    }
    edit.input.expose_secret(|value| {
        if value.is_empty() || value.chars().any(char::is_control) {
            return Err("请输入有效密码".into());
        }
        for (i, id) in edit.ids.iter().enumerate() {
            if let Err(error) = write(id, value) {
                let mut failed = false;
                for changed in &edit.ids[..i] {
                    failed |= edit
                        .previous
                        .expose_secret(|old| write(changed, old))
                        .is_err();
                }
                return Err(if failed {
                    "部分密码未能还原，请逐项检查钥匙串".into()
                } else {
                    error
                });
            }
        }
        Ok(())
    })
}

fn apply(s: &mut State) {
    let Some(edit) = &s.prefs.passwords.edit else {
        return;
    };
    if s.preview {
        return;
    }
    match fetch(s).and_then(|items| replace(edit, items, transport::remember)) {
        Err(e) => s.notice = e,
        Ok(()) => {
            s.notice = "已保存".into();
            refresh(s);
        }
    }
}

pub(super) fn key(s: &mut State, key: &Key) -> bool {
    if s.prefs.passwords.edit.is_none() {
        return false;
    }
    match key {
        Key::Enter => apply(s),
        Key::Escape => s.prefs.passwords.edit = None,
        _ => return false,
    }
    true
}

pub(super) fn page(s: &State, w: f32, h: f32) -> El {
    let head = headline("密码").child(
        control("refresh-passwords", "刷新")
            .size(32., 32.)
            .child(icon("reload", 14., FG))
            .on_press(refresh),
    );
    let mut page = col()
        .size(w, h)
        .pt(5.)
        .child(head)
        .child(el().h(12.))
        .child(row().w_full().h(32.).child(search(s, "搜索 · 书签")))
        .child(el().h(24.));
    let mut list = col()
        .key("setting-list")
        .grow(1.)
        .min_h(0.)
        .w_full()
        .scroll(rune::ScrollSpec::default());
    let pattern = s.prefs.search.text.trim().to_lowercase();
    let mut shown = 0;
    for (i, ids) in s.prefs.passwords.rows.iter().enumerate() {
        let matches = s
            .bookmarks
            .iter()
            .filter(|b| ids.contains(&b.id))
            .map(|b| b.caption())
            .filter(|name| name.to_lowercase().contains(&pattern))
            .take(2)
            .collect::<Vec<_>>();
        if matches.is_empty() {
            continue;
        }
        if shown == 0 {
            list = list
                .child(label(tr("书签"), 14., 640., FG))
                .child(el().h(7.));
        }
        shown += 1;
        let titles = col()
            .grow(1.)
            .min_w(0.)
            .gap(3.)
            .children(
                matches
                    .into_iter()
                    .map(|name| label(name, 14., 460., FG).truncate()),
            )
            .child(
                row()
                    .gap(8.)
                    .center_y()
                    .child(icon("key", 12., MUTED))
                    .child(label(
                        format!("••••••••    书签 · {}", ids.len()),
                        12.,
                        460.,
                        MUTED,
                    )),
            );
        list = list.child(
            row()
                .w_full()
                .center_y()
                .border(1., c(EDGE))
                .radius(7.)
                .px(14.)
                .py(10.)
                .child(titles)
                .child(
                    control(format!("secret-copy-{i}"), "复制")
                        .size(32., 32.)
                        .child(icon("copy", 14., FG))
                        .on_press(move |s: &mut State, tx: &mut Tx| start(s, tx, i, true)),
                )
                .child(
                    control(format!("secret-edit-{i}"), "编辑 · 密码")
                        .size(32., 32.)
                        .child(icon("edit", 14., FG))
                        .on_press(move |s: &mut State, tx: &mut Tx| start(s, tx, i, false)),
                ),
        );
    }
    if shown == 0 {
        list = list.child(none_found());
    }
    page = page.child(list);
    if let Some(edit) = &s.prefs.passwords.edit {
        let dialog = col()
            .key("secret-dialog")
            .w(420_f32.min(w - 16.))
            .padding(18.)
            .gap(14.)
            .radius(8.)
            .fill(c(FIELD))
            .modal(true, |s: &mut State| s.prefs.passwords.edit = None)
            .child(label("编辑 · 密码", 16., 640., FG))
            .child(
                secret_input(&edit.input, TextStyle::new(14., 460.))
                    .key("update-secret")
                    .label("密码")
                    .w_full()
                    .h(32.)
                    .px(12.)
                    .border(1., c(LINE))
                    .color(c(FG))
                    .on_secret_edit_opt(|s: &mut State| {
                        s.prefs.passwords.edit.as_mut().map(|e| &mut e.input)
                    }),
            )
            .child(label(tr("书签"), 14., 630., FG))
            .child(
                col()
                    .w_full()
                    .max_h(h - 230.)
                    .scroll(rune::ScrollSpec::default())
                    .children(
                        s.bookmarks
                            .iter()
                            .filter(|b| edit.ids.contains(&b.id))
                            .map(|b| label(b.caption(), 13., 470., FG).wrap()),
                    ),
            )
            .child(
                row()
                    .gap(8.)
                    .child(el().grow(1.))
                    .child(
                        button("cancel-secret", "取消", false)
                            .on_press(|s: &mut State| s.prefs.passwords.edit = None),
                    )
                    .child(button("save-secret", "保存", true).on_press(apply)),
            );
        page = page.child(
            col()
                .absolute(0., 0.)
                .size(w, h)
                .center()
                .fill(rune::Color::BLACK.alpha(0.35))
                .child(dialog),
        );
    }
    page
}

#[cfg(test)]
mod tests {
    use super::*;
    fn records() -> Vec<(String, SecretString)> {
        [("a", "x"), ("b", "x"), ("c", "y"), ("d", "")]
            .map(|(id, value)| (id.into(), SecretString::new(value)))
            .into()
    }
    #[test]
    fn reject_stale_group_and_roll_back_write_failure() {
        let groups = group(records());
        assert_eq!(groups, vec![vec!["a", "b"], vec!["c"]]);
        let edit = Edit {
            ids: groups[0].clone(),
            previous: SecretString::new("x"),
            input: SecretInput::new("z"),
        };
        let mut now = records();
        now[2].1.replace("x");
        assert!(replace(&edit, now, |_, _| panic!("stale group")).is_err());
        let mut writes = vec![];
        assert!(
            replace(&edit, records(), |id, value| {
                writes.push(format!("{id}{value}"));
                if id == "b" {
                    Err("failed".into())
                } else {
                    Ok(())
                }
            })
            .is_err()
        );
        assert_eq!(writes, ["az", "bz", "ax"]);
    }
}
