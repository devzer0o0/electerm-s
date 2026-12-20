use super::Terminal;
use crate::{State, ui::*};
use alacritty_terminal::{
    grid::Dimensions,
    index::{Column, Direction, Point, Side},
    selection::{Selection, SelectionType},
    term::search::{RegexIter, RegexSearch},
};
use rune::{El, TextEdit, TextStyle, Tx, row, text_input};

pub struct Find {
    input: TextEdit,
    last: String,
    regex: bool,
    index: usize,
    status: String,
}
impl Terminal {
    pub fn find_step(&mut self, previous: bool) {
        let Some(f) = &mut self.find else { return };
        let reset = f.input.text != f.last;
        f.last.clone_from(&f.input.text);
        let mut grid = self.grid.lock();
        grid.selection = None;
        f.status.clear();
        if f.last.is_empty() {
            return;
        }
        if f.last.len() > 2048 {
            f.status = "查询太长".into();
            return;
        }
        let pattern = if f.regex {
            f.last.clone()
        } else {
            regex_syntax::escape(&f.last)
        };
        let Ok(mut re) = RegexSearch::new(&pattern) else {
            f.status = "表达式无效".into();
            return;
        };
        let matches = RegexIter::new(
            Point::new(grid.topmost_line(), Column(0)),
            Point::new(grid.bottommost_line(), grid.last_column()),
            Direction::Right,
            &*grid,
            &mut re,
        )
        .take(10001)
        .collect::<Vec<_>>();
        let n = matches.len();
        if n == 0 {
            f.status = "无匹配".into();
            return;
        }
        f.index = if reset {
            n - 1
        } else if previous {
            (f.index + n - 1) % n
        } else {
            (f.index + 1) % n
        };
        f.status = format!(
            "{} / {}{}",
            f.index + 1,
            n,
            if n == 10001 { "+" } else { "" }
        );
        let m = &matches[f.index];
        grid.scroll_to_point(*m.start());
        let mut selection = Selection::new(SelectionType::Simple, *m.start(), Side::Left);
        selection.update(*m.end(), Side::Right);
        grid.selection = Some(selection);
    }
    pub fn find_changed(&mut self) -> bool {
        if self.find.as_ref().is_some_and(|f| f.input.text != f.last) {
            self.find_step(false);
            true
        } else {
            false
        }
    }
    pub fn find_bar(&self) -> Option<El> {
        let f = self.find.as_ref()?;
        let mut r = row()
            .key("term-find")
            .h(35.)
            .center_y()
            .px(10.)
            .gap(10.)
            .fill(c(FIELD))
            .child(icon("search", 14., FG))
            .child(
                text_input(&f.input, TextStyle::new(13., 450.))
                    .key("term-query")
                    .single_line()
                    .grow(1.)
                    .min_w(0.)
                    .color(c(FG))
                    .on_edit_opt(|s: &mut State| Some(&mut s.current_term()?.find.as_mut()?.input)),
            )
            .child(label(&f.status, 12., 450., FG))
            .child(
                control("term-regex", "正则表达式")
                    .size(32., 28.)
                    .child(label(".*", 16., 600., if f.regex { PRIMARY } else { FG }))
                    .on_press(|s: &mut State| {
                        if let Some(t) = s.current_term()
                            && let Some(f) = &mut t.find
                        {
                            f.regex = !f.regex;
                            f.last.clear();
                            t.find_step(false)
                        }
                    }),
            );
        for (name, key, prev) in [("上一个", "up", true), ("下一个", "down", false)] {
            r = r.child(
                control(format!("term-{key}"), name)
                    .size(26., 28.)
                    .child(icon(key, 14., FG))
                    .on_press(move |s: &mut State| {
                        if let Some(t) = s.current_term() {
                            t.find_step(prev)
                        }
                    }),
            )
        }
        Some(
            r.child(
                control("term-close", "关闭搜索")
                    .size(26., 28.)
                    .child(icon("close", 13., FG))
                    .on_press(State::end_find),
            ),
        )
    }
}
impl State {
    pub fn begin_find(&mut self, tx: &mut Tx) {
        if let Some(t) = self.current_term() {
            t.find.get_or_insert_with(|| Find {
                input: TextEdit::new(""),
                last: String::new(),
                regex: false,
                index: 0,
                status: String::new(),
            });
            tx.focus_when_shown("term-query", false);
        }
    }
    pub fn end_find(&mut self, tx: &mut Tx) {
        if let Some(t) = self.current_term() {
            t.find = None;
            t.grid.lock().selection = None
        }
        tx.blur()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scrollback_search_wraps_with_unicode() {
        let mut t = Terminal::fixture(&format!("中文.\r\n{}中文.", "x\r\n".repeat(60)));
        t.find = Some(Find {
            input: TextEdit::new("中文."),
            last: String::new(),
            regex: false,
            index: 0,
            status: String::new(),
        });
        assert!(t.find_changed());
        assert_eq!(t.find.as_ref().unwrap().status, "2 / 2");
        t.find_step(false);
        assert!(t.grid.lock().grid().display_offset() > 0);
        assert_eq!(
            t.grid.lock().selection_to_string().as_deref(),
            Some("中文.")
        );
        t.find_step(true);
        assert_eq!(t.find.as_ref().unwrap().index, 1);
    }
}
