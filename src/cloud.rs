//! Native sync has its own remote file, never overwriting the legacy tables.
//! Only bookmark metadata and portable preferences leave the machine.
use crate::{State, model::Bookmark, ui::*, workspace::unique_id};
use rune::{El, SecretInput, TextEdit, TextStyle, Tx, col, row, secret_input, text_input};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    io::Write,
    process::{Command, Stdio},
    sync::mpsc,
};

const FILE: &str = "electerm-s.json";
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot {
    bookmarks: Vec<Bookmark>,
    font_size: f32,
    theme: String,
    left_icons: Vec<String>,
    double_click: bool,
}
impl Snapshot {
    fn bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).unwrap_or_default()
    }
    fn metadata(mut b: Bookmark) -> Bookmark {
        b.options = Default::default();
        b.id.clear();
        b.login_id = None;
        b.agent_forward = false;
        b.x11 = false;
        b.remote_dir.clear();
        b.shell.clear();
        b.local_dir.clear();
        b.agent_path.clear();
        b.private_key.clear();
        b.keychain_key = false;
        b.agent_identity.clear();
        b.ssh_config.clear();
        b.ssh_tunnels.clear();
        b.jump_host.clear();
        b.description.clear();
        b
    }
    fn collect(s: &State) -> Self {
        Self {
            bookmarks: s
                .bookmarks
                .iter()
                .filter(|b| {
                    b.jump_host.is_empty()
                        && b.ssh_config.is_empty()
                        && b.options.proxy.is_empty()
                        && b.options.ftp_proxy.is_empty()
                })
                .cloned()
                .map(Self::metadata)
                .collect(),
            font_size: s.config.font_size,
            theme: s.config.theme.clone(),
            left_icons: s.config.left_icons.clone(),
            double_click: s.config.double_click,
        }
    }
    fn apply(self, s: &mut State) -> Result<usize, String> {
        if !self.font_size.is_finite() || !(8.0..=48.0).contains(&self.font_size) {
            return Err("字号无效".into());
        }
        let mut list = Vec::new();
        for bookmark in self.bookmarks {
            let mut b = Self::metadata(bookmark);
            b.validate()?;
            if s.bookmarks
                .iter()
                .chain(list.iter())
                .any(|item| item.same_target(&b) && item.title == b.title)
            {
                continue;
            }
            b.id = unique_id();
            list.push(b);
        }
        let count = list.len();
        for b in list {
            if !s.groups.contains(&b.group) {
                s.groups.push(b.group.clone());
            }
            s.bookmarks.push(b);
        }
        s.config.font_size = self.font_size;
        s.config.theme = self.theme;
        s.config.double_click = self.double_click;
        let mut icons = vec![];
        for id in self.left_icons {
            if matches!(
                id.as_str(),
                "newBookmark" | "bookmarks" | "setting" | "settingSync"
            ) && !icons.contains(&id)
            {
                icons.push(id);
            }
        }
        if !icons.is_empty() {
            s.config.left_icons = icons;
        }
        Ok(count)
    }
}

#[derive(Clone, Copy, PartialEq, Default, Debug)]
enum Provider {
    #[default]
    Github,
    Gitee,
    WebDav,
    Custom,
}
impl Provider {
    fn endpoint(self, address: &str) -> Result<String, String> {
        let addr = address.trim().trim_end_matches('/');
        if matches!(self, Self::WebDav | Self::Custom) {
            let host = addr
                .strip_prefix("https://")
                .and_then(|s| s.split('/').next())
                .unwrap_or("");
            if host.is_empty()
                || addr.contains(['@', '?', '#', '"', '\\'])
                || addr.chars().any(|c| c.is_control() || c.is_whitespace())
            {
                return Err("请输入有效的 HTTPS WebDAV 目录地址".into());
            }
            if self == Self::Custom {
                return Ok(addr.to_owned());
            }
            return Ok(format!("{addr}/{FILE}"));
        }
        if addr.is_empty()
            || !addr
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err("请填写私有 Gist ID".into());
        }
        let base = if self == Self::Github {
            "https://api.github.com/gists"
        } else {
            "https://gitee.com/api/v5/gists"
        };
        Ok(format!("{base}/{addr}"))
    }
}
#[derive(Default)]
pub struct Cloud {
    provider: Provider,
    address: TextEdit,
    user: TextEdit,
    secret: SecretInput,
    bound: String,
    pending: Option<mpsc::Receiver<Result<Option<Snapshot>, String>>>,
    received: Option<Snapshot>,
    confirm: bool,
    auto: bool,
    next: f64,
    base: Option<Vec<u8>>,
    uploading: Option<Vec<u8>>,
    auto_pending: bool,
}
fn quote(v: &str) -> Result<String, String> {
    if v.chars().any(char::is_control) {
        return Err("凭据中含无效字符".into());
    }
    Ok(v.replace('\\', "\\\\").replace('"', "\\\""))
}
fn request(
    url: &str,
    authorization: &str,
    method: &str,
    data: Option<&str>,
) -> Result<Vec<u8>, String> {
    let mut child = Command::new("/usr/bin/curl")
        .args([
            "-q",
            "--config",
            "-",
            "--silent",
            "--globoff",
            "--proto",
            "=https",
            "--max-time",
            "30",
            "--max-filesize",
            "8388608",
            "--fail",
            "-X",
            method,
            "-w",
            "\n%{response_code}",
            "-H",
            "Content-Type: application/json",
            "--url",
            url,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut input = child.stdin.take().unwrap();
    let send = (|| -> std::io::Result<()> {
        writeln!(input, "{authorization}")?;
        if let Some(data) = data {
            writeln!(
                input,
                "data-binary = \"{}\"",
                data.replace('\\', "\\\\").replace('"', "\\\"")
            )?;
        }
        Ok(())
    })();
    drop(input);
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    let index = out
        .stdout
        .iter()
        .rposition(|c| *c == b'\n')
        .ok_or("无法读取同步响应")?;
    let (body, code) = (&out.stdout[..index], &out.stdout[index + 1..]);
    if send.is_err() || !out.status.success() || !code.starts_with(b"2") {
        return Err(format!("同步失败 · HTTP {}", String::from_utf8_lossy(code)));
    }
    Ok(body.to_vec())
}
fn run(
    provider: Provider,
    url: String,
    user: String,
    secret: String,
    snapshot: Option<Snapshot>,
) -> Result<Option<Snapshot>, String> {
    exchange(provider, url, user, secret, snapshot, request)
}
fn exchange(
    provider: Provider,
    url: String,
    user: String,
    secret: String,
    snapshot: Option<Snapshot>,
    mut send: impl FnMut(&str, &str, &str, Option<&str>) -> Result<Vec<u8>, String>,
) -> Result<Option<Snapshot>, String> {
    let dav = matches!(provider, Provider::WebDav | Provider::Custom);
    let auth = if provider == Provider::WebDav {
        format!("user = \"{}:{}\"", quote(&user)?, quote(&secret)?)
    } else {
        format!("header = \"Authorization: Bearer {}\"", quote(&secret)?)
    };
    let mut gist = Value::Null;
    if !dav {
        gist =
            serde_json::from_slice(&send(&url, &auth, "GET", None)?).map_err(|e| e.to_string())?;
        if gist["public"] != false {
            return Err("同步仅支持私有 Gist".into());
        }
    }
    if let Some(snapshot) = snapshot {
        let body = serde_json::to_string(&snapshot).map_err(|e| e.to_string())?;
        if dav {
            send(&url, &auth, "PUT", Some(&body))?;
        } else {
            let patch = json!({"files":{(FILE):{"content":body}}}).to_string();
            send(&url, &auth, "PATCH", Some(&patch))?;
        }
        Ok(None)
    } else {
        let body = if dav {
            send(&url, &auth, "GET", None)?
        } else {
            if gist["files"][FILE]["content"].is_null()
                && gist["files"]["bookmarks.json"]["content"].is_string()
            {
                return legacy(&gist).map(Some);
            }
            gist["files"][FILE]["content"]
                .as_str()
                .ok_or("没有可用的原生版备份")?
                .as_bytes()
                .to_vec()
        };
        Ok(Some(
            serde_json::from_slice(&body).map_err(|_| "无法识别原生版备份")?,
        ))
    }
}
fn begin(s: &mut State, upload: bool) {
    if s.preview {
        return;
    }
    let v = &mut s.cloud;
    if v.pending.is_some() {
        return;
    }
    v.auto = false;
    if !upload && let Some(incoming) = v.received.take() {
        let baseline = incoming.bytes();
        match incoming.apply(s) {
            Ok(n) => {
                s.cloud.base = Some(baseline);
                s.notice = format!("已更新外观设置，合并 {n} 个书签");
                s.save();
            }
            Err(e) => s.notice = e,
        }
        return;
    }
    let url = match v.provider.endpoint(&v.address.text) {
        Ok(u) => u,
        Err(e) => {
            s.notice = e;
            return;
        }
    };
    if v.bound != url
        || v.secret.is_empty()
        || (v.provider == Provider::WebDav && v.user.text.is_empty())
    {
        s.notice = "请为当前同步地址填写凭据".into();
        return;
    }
    if upload && !v.confirm {
        v.confirm = true;
        return;
    }
    v.confirm = false;
    v.received = None;
    let secret = v.secret.expose_secret(str::to_owned);
    let user = v.user.text.to_string();
    let provider = v.provider;
    let (sender, recv) = mpsc::channel();
    v.pending = Some(recv);
    let wake = s.wake.clone();
    let data = upload.then(|| Snapshot::collect(s));
    s.cloud.uploading = data.as_ref().map(Snapshot::bytes);
    std::thread::spawn(move || {
        let _ = sender.send(run(provider, url, user, secret, data));
        wake();
    });
}
fn legacy(gist: &Value) -> Result<Snapshot, String> {
    for key in ["bookmarks.json", "bookmarkGroups.json", "userConfig.json"] {
        let file = &gist["files"][key];
        if file["truncated"] == true || (!file.is_null() && !file["content"].is_string()) {
            return Err(format!("旧版同步文件不完整 · {key}"));
        }
    }
    let table = |key: &str| {
        serde_json::from_str::<Value>(gist["files"][key]["content"].as_str().unwrap_or("[]"))
            .map_err(|_| "旧版加密备份需先在原版解密后导出".to_string())
    };
    let raw = json!({"bookmarks":table("bookmarks.json")?,"bookmarkGroups":table("bookmarkGroups.json")?});
    let bookmarks = crate::workspace::parse_bookmarks(&raw)?
        .into_iter()
        .map(|(_, b)| Snapshot::metadata(b))
        .collect();
    let config: Value = serde_json::from_str(
        gist["files"]["userConfig.json"]["content"]
            .as_str()
            .unwrap_or("{}"),
    )
    .map_err(|_| "旧版配置需要为未加密 JSON")?;
    Ok(Snapshot {
        bookmarks,
        font_size: config["fontSize"].as_f64().unwrap_or(16.) as f32,
        theme: config["theme"].as_str().unwrap_or("default").into(),
        double_click: config["doubleClick"].as_bool().unwrap_or(false),
        left_icons: vec![],
    })
}
fn sync_direction(base: &[u8], local: &[u8], remote: &[u8]) -> Result<bool, String> {
    if remote == local {
        return Ok(false);
    }
    if remote == base {
        return Ok(true);
    }
    Err("远端有变更，自动同步已暂停，请下载并确认合并".into())
}
pub fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let v = &mut s.cloud;
    if let Some(Ok(result)) = v.pending.as_ref().map(|rx| rx.try_recv()) {
        v.pending = None;
        let auto = std::mem::take(&mut v.auto_pending);
        match result {
            Ok(Some(snap)) if auto => {
                // New remote data can change login destinations. Require an
                // explicit review when the remote side has also changed.
                let bytes = snap.bytes();
                if v.uploading.as_ref() == Some(&bytes) {
                    v.base = Some(bytes)
                } else {
                    v.auto = false;
                    v.base = None;
                    v.received = Some(snap);
                    s.notice = "远端有更新，已暂停自动同步，请确认合并".into()
                }
                v.uploading = None;
            }
            Ok(Some(snap)) => {
                v.base = None;
                v.received = Some(snap)
            }
            Ok(None) => {
                v.base = v.uploading.take();
                if !auto {
                    s.notice = "上传完成".into()
                }
            }
            Err(err) => {
                v.auto = false;
                v.uploading = None;
                s.notice = err
            }
        }
        if v.auto {
            v.next = tx.clock() + 60.;
            tx.wake_at(v.next)
        }
        return true;
    }
    if s.preview || !v.auto || v.pending.is_some() || v.base.is_none() {
        return false;
    }
    if tx.clock() < v.next {
        tx.wake_at(v.next);
        return false;
    }
    let provider = v.provider;
    let Ok(url) = provider.endpoint(&v.address.text) else {
        v.auto = false;
        return true;
    };
    if url != v.bound || v.secret.is_empty() {
        v.auto = false;
        return true;
    }
    let secret = v.secret.expose_secret(str::to_owned);
    let user = v.user.text.clone();
    let base = v.base.clone().unwrap();
    let (send, rx) = mpsc::channel();
    v.pending = Some(rx);
    v.auto_pending = true;
    let local = Snapshot::collect(s);
    s.cloud.uploading = Some(local.bytes());
    let wake = s.wake.clone();
    std::thread::spawn(move || {
        let result =
            run(provider, url.clone(), user.clone(), secret.clone(), None).and_then(|snap| {
                let remote = snap.ok_or("远端备份不存在")?;
                match sync_direction(&base, &local.bytes(), &remote.bytes()) {
                    Ok(true) => run(provider, url, user, secret, Some(local)),
                    _ => Ok(Some(remote)),
                }
            });
        let _ = send.send(result);
        wake()
    });
    true
}
#[test]
fn sync_guard_and_legacy() {
    assert!(sync_direction(b"base", b"local", b"remote").is_err());
    assert!(sync_direction(b"base", b"local", b"base").unwrap());
    assert!(!sync_direction(b"base", b"same", b"same").unwrap());
    assert!(
        legacy(&json!({"files":{"bookmarks.json":{"content":"[]","truncated":true}}})).is_err()
    );
    let raw = json!({"files":{"bookmarks.json":{"content":r#"[{"id":"abc","host":"test.example","options":{"watcher":"untrusted"}}]"#}}});
    assert!(
        legacy(&raw).unwrap().bookmarks[0]
            .options
            .watcher
            .is_empty()
    );
}
pub fn view(s: &State, width: f32, height: f32) -> El {
    let v = &s.cloud;
    let mut main = col()
        .key("sync")
        .size(width, height)
        .gap(18.)
        .scroll(rune::ScrollSpec::default())
        .child(label("设置同步", 22., 650., FG));
    let button = |name: &str| {
        control(name, name)
            .h(32.)
            .px(12.)
            .radius(3.)
            .fill(c(FIELD))
            .border(1., c(LINE))
            .hover(c(0x32333b))
            .child(label(name, 14., 500., FG))
    };
    main = main.child(
        row()
            .gap(8.)
            .child(
                button("导出书签").on_press(|s: &mut State, tx: &mut Tx| s.bookmark_file(true, tx)),
            )
            .child(
                button("导入书签")
                    .on_press(|s: &mut State, tx: &mut Tx| s.bookmark_file(false, tx)),
            ),
    );
    if v.pending.is_some() {
        return main.child(label("同步中…", 14., 500., PRIMARY));
    }
    let mut tabs = row().gap(28.).h(46.);
    for (id, title) in [
        (Provider::Github, "GitHub"),
        (Provider::Gitee, "Gitee"),
        (Provider::WebDav, "WebDAV"),
        (Provider::Custom, "HTTPS"),
    ] {
        tabs = tabs.child(
            crate::navigation::tab(title, v.provider == id)
                .key(format!("provider-{id:?}"))
                .on_press(move |s: &mut State| {
                    if s.cloud.provider != id {
                        s.cloud = Cloud {
                            provider: id,
                            ..Default::default()
                        };
                    }
                }),
        );
    }
    let field = |title: &str, body: El| {
        row()
            .w_full()
            .h(50.)
            .center_y()
            .gap(20.)
            .child(label(title, 14., 500., FG).w(width * 0.33))
            .child(
                body.color(c(FG))
                    .fill(c(FIELD))
                    .grow(1.)
                    .h(32.)
                    .px(10.)
                    .radius(3.)
                    .border(1., c(LINE)),
            )
    };
    let dav = v.provider == Provider::WebDav;
    let style = TextStyle::new(14., 450.);
    main = main.child(tabs).child(field(
        if v.provider == Provider::Custom {
            "HTTPS 文件 URL"
        } else if dav {
            "WebDAV 地址"
        } else {
            "私有 Gist ID"
        },
        text_input(&v.address, style)
            .single_line()
            .key("sync-url")
            .on_edit(|s: &mut State| {
                s.cloud.auto = false;
                s.cloud.base = None;
                s.cloud.secret.clear();
                s.cloud.confirm = false;
                s.cloud.received = None;
                &mut s.cloud.address
            }),
    ));
    if dav {
        main = main.child(field(
            "用户名",
            text_input(&v.user, style)
                .single_line()
                .key("sync-user")
                .on_edit(|s: &mut State| {
                    s.cloud.auto = false;
                    s.cloud.base = None;
                    s.cloud.secret.clear();
                    s.cloud.confirm = false;
                    s.cloud.received = None;
                    &mut s.cloud.user
                }),
        ));
    }
    main=main.child(field(if dav{"密码"}else{"访问令牌"},secret_input(&v.secret,style).key("sync-secret")
        .on_secret_edit(|s:&mut State|{
            s.cloud.auto=false;s.cloud.base=None;s.cloud.bound=s.cloud.provider.endpoint(&s.cloud.address.text).unwrap_or_default();
            s.cloud.confirm=false;s.cloud.received=None;&mut s.cloud.secret
        }))).child(label("原生版使用独立的 electerm-s.json。同步书签和外观设置，不包含密码、密钥、跳板机和自定义 SSH 配置。",13.,450.,MUTED).wrap());
    if v.base.is_some() {
        main = main.child(
            button(if v.auto {
                "关闭自动同步"
            } else {
                "本次运行自动同步 · 每 60 秒检查并明文上传本地变更"
            })
            .on_press(|s: &mut State| {
                s.cloud.auto = !s.cloud.auto;
                s.cloud.next = 0.;
                s.cloud.confirm = false;
                s.cloud.received = None;
                (s.wake)()
            }),
        )
    }
    if v.confirm {
        main = main.child(
            label(
                "将以明文覆盖远端原生版备份，其中包含主机名与用户名。",
                14.,
                500.,
                0xffd166,
            )
            .wrap(),
        );
    }
    if let Some(data) = &v.received {
        main = main.child(
            label(
                format!(
                    "远端有 {} 个书签。合并会跳过重复书签并应用外观设置。",
                    data.bookmarks.len()
                ),
                14.,
                500.,
                FG,
            )
            .wrap(),
        );
    }
    main.child(
        row()
            .gap(8.)
            .child(
                button(if v.confirm { "确认上传" } else { "上传" })
                    .on_press(|s: &mut State| begin(s, true)),
            )
            .child(
                button(if v.received.is_some() {
                    "确认合并"
                } else {
                    "下载"
                })
                .on_press(|s: &mut State| begin(s, false)),
            )
            .children((v.received.is_some() || v.confirm).then(|| {
                button("取消").on_press(|s: &mut State| {
                    s.cloud.confirm = false;
                    s.cloud.received = None;
                })
            })),
    )
}
#[test]
fn sync_scope() {
    for address in [
        "http://plain",
        "https://u:p@host",
        "https://a/\"",
        "https://a#b",
        "https://a/?x=1",
        "https://",
    ] {
        assert!(Provider::WebDav.endpoint(address).is_err());
    }
    assert!(Provider::Github.endpoint("abc/def").is_err());
    assert!(quote("p\nurl = another").is_err());
    let b = Snapshot::metadata(Bookmark {
        shell: "/bin/zsh".into(),
        agent_path: "test".into(),
        private_key: "/secret".into(),
        ..Default::default()
    });
    assert!(b.shell.is_empty() && b.private_key.is_empty() && b.agent_path.is_empty());
}

#[test]
fn backup_round_trip_and_public_gist_rejection() {
    for provider in [Provider::Github, Provider::Gitee, Provider::WebDav] {
        let dav = provider == Provider::WebDav;
        let url = provider
            .endpoint(if dav {
                "https://dav.test/backups/"
            } else {
                "private"
            })
            .unwrap();
        let data = Snapshot {
            bookmarks: vec![Bookmark {
                host: "host.test".into(),
                ..Default::default()
            }],
            theme: "default".into(),
            font_size: 17.,
            left_icons: vec!["bookmarks".into()],
            double_click: true,
        };
        let mut body = String::new();
        let mut fake = |target: &str,
                        auth: &str,
                        method: &str,
                        payload: Option<&str>|
         -> Result<Vec<u8>, String> {
            assert_eq!(target, url);
            assert!(auth.contains("fixture"));
            match method {
                "GET" if dav => Ok(body.as_bytes().to_vec()),
                "GET" => Ok(json!({"public":false,"files":{(FILE):{"content":body}}})
                    .to_string()
                    .into_bytes()),
                "PATCH" if !dav => {
                    let patch: Value = serde_json::from_str(payload.unwrap()).unwrap();
                    body = patch["files"][FILE]["content"].as_str().unwrap().to_owned();
                    Ok(vec![])
                }
                "PUT" if dav => {
                    body = payload.unwrap().to_owned();
                    Ok(vec![])
                }
                _ => panic!("unexpected sync request"),
            }
        };
        exchange(
            provider,
            url.clone(),
            "test".into(),
            "fixture".into(),
            Some(data),
            &mut fake,
        )
        .unwrap();
        let got = exchange(
            provider,
            url.clone(),
            "test".into(),
            "fixture".into(),
            None,
            &mut fake,
        )
        .unwrap()
        .unwrap();
        assert_eq!(got.bookmarks[0].host, "host.test");
        assert_eq!(got.font_size, 17.);
        if !dav {
            assert!(
                exchange(
                    provider,
                    url,
                    String::new(),
                    "fixture".into(),
                    Some(got),
                    |_, _, method, _| {
                        assert_eq!(method, "GET");
                        Ok(br#"{"public":true}"#.to_vec())
                    }
                )
                .is_err()
            );
        }
    }
}
