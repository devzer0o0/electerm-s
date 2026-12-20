//! Groups use their full path for stable membership. A rename affects only that
//! subtree. Empty groups survive a save, even with no bookmarks beneath them.
use crate::{Page, State, navigation::group_bookmarks, ui::*};
use rune::{El, Key, Tx, row};
use std::collections::BTreeSet;

#[derive(Default)]
pub struct Tree {
    pub selected: BTreeSet<String>,
    pub multi: bool,
    pub confirm: bool,
    pub remove_confirm: bool,
    pub cursor: String,
    pub focused: bool,
    pub color: rune::TextEdit,
    pub symbol: rune::TextEdit,
}
pub fn within(path: &str, parent: &str) -> bool {
    path == parent
        || path
            .strip_prefix(parent)
            .is_some_and(|tail| tail.starts_with('/'))
}
pub fn normalize(groups: &mut Vec<String>) {
    let mut out = vec![];
    let mut seen = BTreeSet::new();
    for g in groups.drain(..) {
        for len in g.match_indices('/').map(|(i, _)| i).chain([g.len()]) {
            let sub = &g[..len];
            if sub.is_empty() || !seen.insert(sub.to_owned()) {
                continue;
            }
            let i = sub
                .rsplit_once('/')
                .and_then(|(parent, _)| out.iter().rposition(|s: &String| within(s, parent)))
                .map_or(out.len(), |i| i + 1);
            out.insert(i, sub.to_owned());
        }
    }
    *groups = out;
}
pub fn hidden(s: &State, g: &str) -> bool {
    s.filter.text.trim().is_empty()
        && g.match_indices('/')
            .any(|(i, _)| s.collapsed.contains(&g[..i]))
}
fn rows(s: &State) -> Vec<(String, String)> {
    let mut rows = vec![];
    for g in &s.groups {
        if hidden(s, g) {
            continue;
        }
        let list = group_bookmarks(s, g);
        if list.is_empty()
            && !g
                .to_lowercase()
                .contains(&s.filter.text.trim().to_lowercase())
        {
            continue;
        }
        rows.push((g.clone(), String::new()));
        if !s.collapsed.contains(g) || !s.filter.text.trim().is_empty() {
            rows.extend(list.into_iter().map(|b| (g.clone(), b.id.clone())))
        }
    }
    rows
}
impl State {
    pub fn move_row(&mut self, group: &str, id: &str, dy: f32) {
        let order = rows(self);
        let Some(i) = order.iter().position(|(g, v)| g == group && v == id) else {
            return;
        };
        let j =
            (i as isize + (dy / 26.).round() as isize).clamp(0, order.len() as isize - 1) as usize;
        if i == j {
            return;
        }
        let (dest, other) = &order[j];
        if id.is_empty() {
            if within(dest, group) {
                return;
            }
            let mut moved = vec![];
            self.groups.retain(|v| {
                if within(v, group) {
                    moved.push(v.clone());
                    false
                } else {
                    true
                }
            });
            let pos = if j > i {
                self.groups.iter().rposition(|v| within(v, dest)).unwrap() + 1
            } else {
                self.groups.iter().position(|v| v == dest).unwrap()
            };
            self.groups.splice(pos..pos, moved);
            normalize(&mut self.groups);
        } else if let Some(index) = self.bookmarks.iter().position(|b| b.id == id) {
            let mut b = self.bookmarks.remove(index);
            b.group = dest.clone();
            let pos = self
                .bookmarks
                .iter()
                .position(|b| b.id == *other)
                .map(|p| p + usize::from(j > i))
                .or_else(|| self.bookmarks.iter().position(|b| b.group == *dest))
                .unwrap_or(self.bookmarks.len());
            self.bookmarks.insert(pos, b);
            self.order = 0;
            self.collapsed.remove(dest);
            if self.editing == id {
                self.editor.set_group(dest);
                self.group = dest.clone()
            }
        }
        self.save()
    }
    pub fn tree_key(&mut self, key: &Key, tx: &mut Tx) -> bool {
        let list = rows(self);
        let ids = list
            .iter()
            .filter(|(_, v)| !v.is_empty())
            .collect::<Vec<_>>();
        if ids.is_empty() {
            return false;
        }
        let current = ids.iter().position(|(_, id)| id == &self.tree.cursor);
        let n = ids.len();
        let idx = match key {
            Key::Up => current.map_or(n - 1, |i| (i + n - 1) % n),
            Key::Down => current.map_or(0, |i| (i + 1) % n),
            Key::Enter => current.unwrap_or(0),
            _ => return false,
        };
        self.tree.cursor = ids[idx].1.clone();
        tx.scroll_into_view(format!("bookmark-{}", self.tree.cursor));
        if *key == Key::Enter
            && let Some(b) = self
                .bookmarks
                .iter()
                .find(|b| b.id == self.tree.cursor)
                .cloned()
        {
            tx.blur();
            if self.page == Page::Bookmarks {
                self.edit(b)
            } else {
                self.connect(b, String::new())
            }
        }
        true
    }
    pub fn remove_group(&mut self) {
        let old = self.group.clone();
        let target = old.rsplit_once('/').map_or("默认", |(p, _)| p);
        if target == old {
            self.notice = "默认分类不能删除".into();
            return;
        }
        self.groups.retain(|v| !within(v, &old));
        self.group_colors.retain(|v, _| !within(v, &old));
        self.config.symbols.retain(|v, _| !within(v, &old));
        self.collapsed.retain(|v| !within(v, &old));
        if !self.groups.iter().any(|v| v == target) {
            self.groups.push(target.into())
        }
        for b in &mut self.bookmarks {
            if within(&b.group, &old) {
                b.group = target.into()
            }
        }
        self.group = target.into();
        self.group_edit = None;
        self.new_bookmark();
        self.save();
    }
    pub fn change_group(&mut self) {
        let new = self.group_input.text.trim().to_owned();
        let old = self.group.clone();
        let rename = self.group_edit == Some(true);
        let color = self.tree.color.text.trim().to_owned();
        if (!color.is_empty() && crate::advanced::background(&color).is_none())
            || self.tree.symbol.text.chars().count() > 4
        {
            self.notice = "颜色请填 #RRGGBB，图标最多 4 字符".into();
            return;
        }
        if new
            .split('/')
            .any(|v| v.trim().is_empty() || matches!(v, "." | ".."))
            || new.len() > 512
            || new.split('/').count() > 16
            || new.chars().any(char::is_control)
            || ((!rename || new != old) && self.groups.contains(&new))
            || (rename && new != old && within(&new, &old))
        {
            self.notice = "请输入有效且未使用的分类路径".into();
            return;
        }
        if rename {
            let change = |g: &str| format!("{}{}", new, &g[old.len()..]);
            for g in &mut self.groups {
                if !within(g, &old) {
                    continue;
                }
                let next = change(g);
                for map in [&mut self.group_colors, &mut self.config.symbols] {
                    if let Some(c) = map.remove(g) {
                        map.insert(next.clone(), c);
                    }
                }
                if self.collapsed.remove(g) {
                    self.collapsed.insert(next.clone());
                }
                *g = next;
            }
            for b in &mut self.bookmarks {
                if within(&b.group, &old) {
                    b.group = change(&b.group)
                }
            }
        } else {
            self.groups.push(new.clone())
        }
        for (map, value) in [
            (&mut self.group_colors, color),
            (
                &mut self.config.symbols,
                self.tree.symbol.text.trim().to_owned(),
            ),
        ] {
            if value.is_empty() {
                map.remove(&new);
            } else {
                map.insert(new.clone(), value);
            }
        }
        normalize(&mut self.groups);
        self.group = new;
        self.group_edit = None;
        self.new_bookmark();
        self.save();
    }
    fn delete_checked(&mut self) {
        if !self.tree.confirm {
            self.tree.confirm = true;
            return;
        }
        let ids = std::mem::take(&mut self.tree.selected);
        self.tree.confirm = false;
        for id in ids {
            self.delete_bookmark(&id);
            if !self.notice.is_empty() {
                break;
            }
        }
    }
}
pub fn tools(s: &State) -> El {
    let mut bar = row().h(32.).w_full().center_y().gap(4.);
    let multi = s.tree.multi;
    let button = |id: &str, glyph: &str, title: &str| {
        control(id, title)
            .size(26., 26.)
            .help(title)
            .hover(c(LINE))
            .child(icon(glyph, 14., FG))
    };
    bar = bar.child(
        button("multi-bookmarks", "select", "切换多选").on_press(|s: &mut State| {
            s.tree.multi = !s.tree.multi;
            s.tree.confirm = false;
            s.tree.selected.clear()
        }),
    );
    if multi {
        let n = s.tree.selected.len();
        bar = bar.child(label(format!("已选 {n}"), 12., 500., FG));
        if n > 0 {
            bar = bar
                .child(
                    button("selected-export", "export", "导出选中项")
                        .on_press(|s: &mut State, tx: &mut Tx| s.bookmark_file(true, tx)),
                )
                .child(
                    control("selected-delete", "删除选中项")
                        .h(26.)
                        .child(label(
                            if s.tree.confirm {
                                "确认删除"
                            } else {
                                "删除"
                            },
                            12.,
                            500.,
                            0xf77983,
                        ))
                        .on_press(State::delete_checked),
                )
                .child(
                    button("selected-move", "folder-open", "移到当前分类").on_press(
                        |s: &mut State| {
                            for b in &mut s.bookmarks {
                                if s.tree.selected.contains(&b.id) {
                                    b.group = s.group.clone()
                                }
                            }
                            s.tree.selected.clear();
                            s.tree.confirm = false;
                            s.new_bookmark();
                            s.save()
                        },
                    ),
                );
        }
    } else {
        bar = bar
            .child(button("new-child", "folder-add", "新建子分类").on_press(
                |s: &mut State, tx: &mut Tx| {
                    s.group_dialog(false, tx);
                    s.group_input = rune::TextEdit::new(format!("{}/", s.group))
                },
            ))
            .child(button("import-ssh", "code", "预览 OpenSSH 配置").on_press(State::import_ssh))
            .child(
                button("open-group", "rocket", "打开当前分类及子分类").on_press(|s: &mut State| {
                    let list = s
                        .bookmarks
                        .iter()
                        .filter(|b| within(&b.group, &s.group))
                        .cloned()
                        .collect::<Vec<_>>();
                    let mut failures = Vec::new();
                    for b in list {
                        if let Err(e) = s.open(b, String::new()) {
                            failures.push(e)
                        }
                    }
                    if !failures.is_empty() {
                        s.notice = failures.join(" · ")
                    }
                }),
            )
            .child(
                label(&s.group, 12., 500., MUTED)
                    .min_w(0.)
                    .grow(1.)
                    .truncate(),
            );
    }
    bar
}
#[test]
fn parents_stay_together() {
    let mut g = vec![
        "dev/web/one".into(),
        "test".into(),
        "dev/db".into(),
        "dev".into(),
    ];
    normalize(&mut g);
    assert_eq!(g, ["dev", "dev/web", "dev/web/one", "dev/db", "test"]);
    assert!(!within("develop", "dev"));
}
