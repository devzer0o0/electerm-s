//! Archived commands can contain passwords or tokens. Keep their contents in
//! the Keychain, out of the workspace, sync/export payloads and process args.
use crate::{State, ui::*};
use rune::{El, TextEdit, TextStyle, Tx, col, el, row, text_input};
use serde::{Deserialize, Serialize};

pub const SERVICE: &str = "org.electerm.s.native.commandArchive";

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    pub cmd: String,
    pub count: usize,
    #[serde(default)]
    pub last_use_time: String,
    #[serde(default)]
    pub source: String,
}
pub struct Panel {
    records: Vec<Record>,
    search: TextEdit,
    frequency: bool,
    scripts: bool,
}

fn load(ids: &[String]) -> Result<Vec<Record>, String> {
    if std::env::var_os("ELECTERM_S_DATA_DIR").is_some() {
        return Err("隔离模式不读取钥匙串".into());
    }
    let mut data = Vec::new();
    for id in ids {
        data.extend(crate::access::read(SERVICE, id)?.ok_or("钥匙串中缺少命令历史")?);
    }
    serde_json::from_slice(&data).map_err(|_| "命令历史数据无效".into())
}

pub fn open(s: &mut State, tx: &mut Tx) {
    let result = if s.preview {
        Ok(vec![
            Record {
                cmd: "echo sample".into(),
                count: 1,
                source: "example".into(),
                last_use_time: String::new(),
            },
            Record {
                cmd: "pwd".into(),
                count: 1,
                last_use_time: String::new(),
                source: String::new(),
            },
            Record {
                cmd: "ls -la".into(),
                count: 4,
                last_use_time: String::new(),
                source: String::new(),
            },
        ])
    } else {
        load(&s.archive_ids)
    };
    match result {
        Err(e) => s.notice = e,
        Ok(mut records) => {
            records.sort_by(|a, b| b.last_use_time.cmp(&a.last_use_time));
            s.archive = Some(Panel {
                records,
                search: TextEdit::new(""),
                frequency: false,
                scripts: false,
            });
            tx.focus_when_shown("command-search", false);
        }
    }
}

pub fn view(panel: &Panel, w: f32, h: f32) -> El {
    let width = (w - 90.).min(580.);
    let height = (h - 100.).min(470.);
    let mut list = col()
        .key("command-list")
        .w_full()
        .grow(1.)
        .min_h(0.)
        .scroll(rune::ScrollSpec::default());
    let query = panel.search.text.trim().to_lowercase();
    let mut rows: Vec<_> = panel
        .records
        .iter()
        .enumerate()
        .filter(|(_, r)| {
            r.source.is_empty() != panel.scripts
                && (r.cmd.to_lowercase().contains(&query)
                    || r.source.to_lowercase().contains(&query))
        })
        .collect();
    if panel.frequency {
        rows.sort_by_key(|(_, r)| std::cmp::Reverse(r.count));
    }
    let count = rows.len();
    for (i, rec) in rows {
        list = list.child(
            row()
                .key(format!("command-{i}"))
                .w_full()
                .h(32.)
                .gap(8.)
                .px(6.)
                .center_y()
                .hover(c(0x30333a))
                .children(
                    panel
                        .scripts
                        .then(|| label(&rec.source, 12., 500., MUTED).w(146.).truncate()),
                )
                .child(
                    label(rec.cmd.replace(['\n', '\r'], " "), 13., 450., FG)
                        .grow(1.)
                        .min_w(0.)
                        .truncate(),
                )
                .child(label(format!("×{}", rec.count), 12., 400., MUTED))
                .child(
                    control(format!("copy-command-{i}"), "复制命令")
                        .size(25., 28.)
                        .child(icon("copy", 14., FG))
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            if let Some(p) = &s.archive {
                                tx.copy(p.records[i].cmd.clone());
                                s.notice = "命令已复制".into();
                            }
                        }),
                ),
        );
    }
    let box_view = col()
        .key("command-archive")
        .absolute(52., h - height - 32.)
        .size(width, height)
        .padding(14.)
        .gap(10.)
        .fill(c(FIELD))
        .border(1., c(LINE))
        .radius(6.)
        .child(
            row()
                .w_full()
                .h(25.)
                .center_y()
                .gap(8.)
                .child(
                    label(
                        format!(
                            "{} · {count}",
                            if panel.scripts {
                                "旧登录脚本"
                            } else {
                                "终端命令历史"
                            }
                        ),
                        14.,
                        580.,
                        FG,
                    )
                    .grow(1.),
                )
                .children(panel.records.iter().any(|r| !r.source.is_empty()).then(|| {
                    control("command-scripts", "切换登录脚本")
                        .h(24.)
                        .child(label(
                            if panel.scripts {
                                "命令历史"
                            } else {
                                "登录脚本"
                            },
                            12.,
                            500.,
                            PRIMARY,
                        ))
                        .on_press(|s: &mut State, tx: &mut Tx| {
                            if let Some(p) = &mut s.archive {
                                p.scripts = !p.scripts;
                                p.search = TextEdit::new("");
                                tx.scroll_to_y("command-list", 0.);
                            }
                        })
                }))
                .child(
                    control("command-order", "按频率排序")
                        .h(24.)
                        .gap(6.)
                        .child(switch(panel.frequency))
                        .child(label("按频率排序", 12., 450., FG))
                        .on_press(|s: &mut State, tx: &mut Tx| {
                            if let Some(p) = &mut s.archive {
                                p.frequency = !p.frequency;
                                tx.scroll_to_y("command-list", 0.);
                            }
                        }),
                )
                .child(
                    control("close-commands", "关闭")
                        .size(24., 24.)
                        .child(icon("close", 14., FG))
                        .on_press(|s: &mut State| s.archive = None),
                ),
        )
        .child(
            text_input(&panel.search, TextStyle::new(13., 450.))
                .key("command-search")
                .label("搜索历史命令")
                .single_line()
                .w_full()
                .h(32.)
                .px(10.)
                .border(1., c(LINE))
                .color(c(FG))
                .on_edit(|s: &mut State| &mut s.archive.as_mut().unwrap().search),
        )
        .child(list);
    el().absolute(0., 0.)
        .size(w, h)
        .child(
            el().absolute(0., 0.)
                .size(w, h)
                .on_press(|s: &mut State| s.archive = None),
        )
        .child(box_view)
}
