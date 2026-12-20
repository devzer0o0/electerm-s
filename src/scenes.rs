//! Deterministic fixtures for comparison with the original client. Available
//! only in builds with devtools, with no saved workspace or real connections.
use crate::{Bookmark, Page, State, Visit};
type Scene = (&'static str, fn(&mut State));
pub const ALL: &[Scene] = &[
    ("terminal", |s| {
        seed(s);
        s.example_session(false);
    }),
    ("files", |s| {
        seed(s);
        s.example_session(true);
    }),
    ("home", |s| {
        seed(s);
        s.sidebar = true;
    }),
    ("settings", |s| {
        seed(s);
        s.navigate(Page::Settings);
    }),
    ("themes", |s| {
        seed(s);
        s.navigate(Page::Themes);
    }),
    ("bookmark", |s| {
        seed(s);
        s.new_bookmark();
    }),
];
fn seed(s: &mut State) {
    s.preview = true;
    s.group = "示例环境".into();
    s.groups = vec![s.group.clone()];
    for (i, (name, color)) in [
        ("开发环境", "#4096ff"),
        ("文件服务", "#34bf76"),
        ("测试环境", "#9766db"),
        ("日志服务", "#e84961"),
        ("备份服务器", "#f5c449"),
    ]
    .iter()
    .enumerate()
    {
        let tab = Bookmark {
            id: format!("example-{i}"),
            title: name.to_string(),
            host: format!("192.0.2.{}", 10 + i),
            username: "demo".into(),
            color: color.to_string(),
            group: s.group.clone(),
            ..Bookmark::default()
        };
        s.bookmarks.push(tab.clone());
        s.history.push(Visit { tab, count: 6 - i });
    }
}
