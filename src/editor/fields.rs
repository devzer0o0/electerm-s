use super::*;
use rune::{FileDialogOptions, TextStyle, text_input};

fn edit(e: &Editor, key: &str, value: &TextEdit, name: &str, placeholder: &str) -> El {
    let focused = e.focus.as_deref() == Some(key);
    let key = key.to_owned();
    let field = text_input(value, TextStyle::new(14., 400.))
        .single_line()
        .key(format!("bookmark-{key}"))
        .label(name.to_string())
        .h(32.)
        .px(12.)
        .py(7.)
        .min_w(0.)
        .placeholder(placeholder, c(PLACEHOLDER))
        .color(c(0xc3c3c3))
        .fill(c(FIELD))
        .border(1., c(if focused { PRIMARY } else { LINE }))
        .radius(3.)
        .no_focus_ring()
        .on_focus_change(move |s: &mut State, active, tx| {
            if active {
                s.editor.saved_password = None;
                s.editor.focus = Some(key.clone());
                tx.scroll_into_view(format!("bookmark-row-{key}"));
            } else if s.editor.focus.as_ref() == Some(&key) {
                s.editor.focus = None;
            }
        })
        .on_submit(|s: &mut State, _| perform(s, Action::SaveConnect));
    if focused {
        field.outline(2., 0., c(0x103244))
    } else {
        field
    }
}
macro_rules! input {
    ($e:expr,$field:ident,$label:expr,$hint:expr) => {
        edit($e, stringify!($field), &$e.$field, $label, $hint)
            .on_edit(|s: &mut State| &mut s.editor.$field)
    };
}

pub(super) fn field_width(width: f32) -> f32 {
    if width <= 540. {
        width - 30.
    } else {
        ((width - 42.) * 1.1 / 2.1).round()
    }
}

struct Card<'a> {
    e: &'a Editor,
    compact: bool,
    width: f32,
    rows: Vec<El>,
}
impl Card<'_> {
    fn add(&mut self, key: &str, name: &str, body: El) {
        let mut title = row().center_y().h(20.).pt(1.);
        if name == "端口" || (name == "主机地址" && self.e.draft.kind == "ftp") {
            title = title.child(label("* ", 14., 450., 0xe05267));
        }
        title = title.child(label(name, 14., 440., FG));
        let mut item = if self.compact {
            col().gap(4.).child(title)
        } else {
            row().center_y().gap(12.).child(title.grow(1.))
        };
        if self.e.focus.as_deref() == Some(key) {
            item = item.fill(c(0x111a20));
        }
        self.rows.push(
            item.key(format!("bookmark-row-{key}"))
                .w_full()
                .py(10.)
                .px(14.)
                .child(col().w(self.width).child(body)),
        );
    }
    fn common(&mut self) {
        let e = self.e;
        let group = row()
            .key("bookmark-group")
            .role("button")
            .label("书签分类")
            .h(32.)
            .center_y()
            .w_full()
            .px(12.)
            .cursor(rune::Cursor::Pointer)
            .radius(3.)
            .border(1., c(LINE))
            .fill(c(FIELD))
            .child(
                label(&e.draft.group, 14., 480., 0xc3c3c3)
                    .grow(1.)
                    .truncate()
                    .min_w(0.),
            )
            .child(icon("down", 12., PLACEHOLDER))
            .on_press(|s: &mut State| s.editor.menu = Some(Menu::Group));
        self.add("group", "书签分类", group);
        let shade = rune::hex(&e.draft.color).unwrap_or(c(0x24292e));
        let title = row()
            .w_full()
            .h(32.)
            .child(input!(e, title, "标题", "").w_full().pl(40.))
            .child(
                control("bookmark-color", "书签颜色")
                    .absolute(8., 2.)
                    .size(28., 28.)
                    .radius(4.)
                    .hover(c(LINE))
                    .child(el().size(16., 16.).radius(2.).fill(shade))
                    .on_press(|s: &mut State| {
                        s.editor.color = TextEdit::new(&s.editor.draft.color);
                        s.editor.menu = Some(Menu::Color);
                    }),
            );
        self.add("title", "标题", title);
    }
    fn directories(&mut self) {
        let e = self.e;
        self.add(
            "local_dir",
            "起始目录:本地",
            path(
                input!(e, local_dir, "本地目录", ""),
                self.width,
                PathField::Local,
            ),
        );
        if e.draft.kind != "local" {
            self.add(
                "remote_dir",
                "起始目录:远程",
                input!(e, remote_dir, "远程目录", "").w_full(),
            );
        }
    }
    fn auth(&mut self) {
        let e = self.e;
        let ssh = e.draft.kind == "ssh";
        self.common();
        if e.draft.kind != "local" {
            let mut host = col().w_full();
            if ssh {
                host = host
                    .child(
                        row()
                            .h(19.)
                            .center_y()
                            .child(label("hostname or ip", 12., 450., MUTED)),
                    )
                    .child(el().h(4.));
            }
            self.add(
                "host",
                "主机地址",
                host.child(
                    row()
                        .w_full()
                        .center_y()
                        .gap(4.)
                        .child(input!(e, host, "主机地址", "user@host:port").grow(1.))
                        .child(
                            control("parse-host", "拆分地址")
                                .size(24., 30.)
                                .child(icon("swap", 14., FG))
                                .on_press(|s: &mut State| {
                                    if let Err(err) = s.editor.split_address() {
                                        s.notice = err
                                    }
                                }),
                        )
                        .child(
                            control("resolve-host", "DNS 查询")
                                .size(26., 30.)
                                .child(icon(
                                    "global",
                                    14.,
                                    if e.dns.is_some() { PRIMARY } else { FG },
                                ))
                                .on_press(connection::resolve),
                        ),
                )
                .children(e.candidates.iter().enumerate().map(|(i, ip)| {
                    let ip = ip.clone();
                    control(format!("dns-{i}"), &ip)
                        .h(23.)
                        .child(label(&ip, 12., 500., PRIMARY))
                        .on_press(move |s: &mut State| {
                            s.editor.hide_password();
                            s.editor.host = TextEdit::new(&ip);
                            s.editor.candidates.clear()
                        })
                })),
            );
            if !ssh {
                self.port();
            }
            self.add(
                "username",
                "用户名",
                input!(e, username, "用户名", "").w_full(),
            );
            if ssh {
                let mut types = pills();
                for (auth, key, name, w) in [
                    (Auth::Password, "pass", "密码", 44.),
                    (Auth::Key, "key", "私钥/证书", 72.5),
                    (Auth::Config, "config", "配置文件", 68.),
                ] {
                    types = types.child(
                        pill(key, name, w, e.auth == auth)
                            .on_press(move |s: &mut State| s.editor.set_auth(auth)),
                    );
                }
                self.rows.push(row().px(14.).py(10.).child(types));
                match e.auth {
                    Auth::Password => {}
                    Auth::Key => self.add(
                        "private_key",
                        "私钥路径",
                        path(
                            input!(
                                e,
                                private_key,
                                "私钥路径",
                                if e.draft.keychain_key {
                                    "已保存到钥匙串"
                                } else {
                                    "选择私钥文件"
                                }
                            ),
                            self.width,
                            PathField::Key,
                        ),
                    ),
                    Auth::Config => self.add(
                        "ssh_config",
                        "配置文件",
                        path(
                            input!(e, ssh_config, "配置文件", "OpenSSH 配置文件"),
                            self.width,
                            PathField::Config,
                        ),
                    ),
                }
            }
            if e.auth == Auth::Key && !e.private_key.text.is_empty() {
                self.add(
                    "store-key",
                    "保存时将无口令私钥导入钥匙串",
                    row().child(
                        toggle("store-key", "保存时导入私钥", e.import_key)
                            .on_press(|s: &mut State| s.editor.import_key = !s.editor.import_key),
                    ),
                );
            }
            let label = if e.auth == Auth::Key {
                "私钥口令"
            } else {
                "密码"
            };
            let field = if let Some(saved) = &e.saved_password {
                rune::secret_input(saved, TextStyle::new(14., 400.))
                    .key("bookmark-saved-password")
                    .label(format!("已保存的{label}（只读）"))
                    .h(32.)
                    .px(12.)
                    .py(7.)
                    .min_w(0.)
                    .color(c(0xc3c3c3))
                    .fill(c(FIELD))
                    .border(1., c(LINE))
                    .radius(3.)
                    .read_only(true)
                    .on_secret_edit_opt(|s: &mut State| s.editor.saved_password.as_mut())
            } else {
                let hint = if e.draft.id.is_empty() {
                    label
                } else {
                    "查看或复制已存口令"
                };
                input!(e, password, label, hint)
            };
            let secret = row()
                .w_full()
                .h(32.)
                .child(field.w_full().pr(72.))
                .child(
                    control("bookmark-copy-password", format!("复制{label}"))
                        .size(32., 32.)
                        .absolute(self.width - 67., 0.)
                        .radius(3.)
                        .hover(c(LINE))
                        .child(icon("copy", 14., 0xbbbbbb))
                        .on_press(|s: &mut State, tx: &mut Tx| copy_password(s, tx, false)),
                )
                .child(
                    control("bookmark-reveal", "显示或隐藏口令")
                        .size(32., 32.)
                        .absolute(self.width - 35., 0.)
                        .child(icon(
                            if e.password_visible() {
                                "eye"
                            } else {
                                "eye-invisible"
                            },
                            14.,
                            0x77777c,
                        ))
                        .on_press(|s: &mut State, tx: &mut Tx| {
                            let result = s
                                .editor
                                .toggle_password(&s.bookmarks, password_reader(s.preview));
                            if s.editor.saved_password.is_some() {
                                tx.focus_when_shown("bookmark-saved-password", false);
                            }
                            s.notice = result.err().unwrap_or_default();
                        }),
                );
            self.add("password", label, secret);
            if ssh {
                self.port();
                self.agent();
            }
        }
        if ssh || e.draft.kind == "local" {
            self.login_scripts();
        }
        if e.draft.kind == "ftp" {
            self.add(
                "secure",
                "安全连接 (TLS)",
                row().child(toggle("secure", "要求 FTP TLS", e.draft.secure).on_press(
                    |s: &mut State| {
                        s.editor.hide_password();
                        s.editor.draft.secure = !s.editor.draft.secure;
                    },
                )),
            );
        }
        self.add(
            "description",
            "描述",
            text_input(&e.description, TextStyle::new(14., 400.))
                .key("bookmark-description")
                .w_full()
                .h(62.)
                .padding(6.)
                .color(c(FG))
                .fill(c(FIELD))
                .on_edit(|s: &mut State| &mut s.editor.description),
        );
        self.directories();
        if e.draft.kind != "local" {
            let source = if e.profile.text.is_empty() {
                "独立口令 · 点击切换"
            } else if e.profile_name.is_empty() {
                "来源失效 · 点击重选"
            } else {
                &e.profile_name
            };
            self.add(
                "profile",
                "共享口令来源",
                control("choose-profile", "切换凭据来源")
                    .h(32.)
                    .child(label(source, 13., 500., PRIMARY).truncate())
                    .on_press(connection::profile),
            );
        }
        if e.draft.kind == "ftp" {
            self.add(
                "encoding",
                "文件名编码",
                input!(e, encoding, "文件名编码", "UTF-8 / GB18030 / Big5").w_full(),
            );
            self.add(
                "ftp_proxy",
                "FTP 代理",
                input!(e, ftp_proxy, "FTP 代理", "socks5h://127.0.0.1:1080").w_full(),
            );
        }
        if ssh {
            self.add(
                "generate",
                "生成密钥对",
                control("generate-key", "生成 Ed25519 密钥")
                    .h(32.)
                    .child(label("创建无口令 Ed25519…", 13., 500., PRIMARY))
                    .on_press(connection::keypair),
            );
        }
        if ssh {
            self.add(
                "env_lang",
                "ENV:LANG",
                input!(e, env_lang, "ENV:LANG", "默认（远程）").w_full(),
            );
        }
    }
    fn login_scripts(&mut self) {
        let e = self.e;
        let mut list = col().w_full().gap(10.);
        for (i, step) in e.scripts.iter().enumerate() {
            let mut head = row().w_full().center_y().gap(5.).h(30.);
            if e.draft.kind == "ssh" {
                for (expect, name) in [(false, "命令"), (true, "Expect")] {
                    head = head.child(
                        pill(
                            &format!("script-mode-{i}-{expect}"),
                            name,
                            if expect { 57. } else { 44. },
                            step.expect,
                        )
                        .on_press(move |s: &mut State| {
                            if let Some(r) = s.editor.scripts.get_mut(i) {
                                r.expect = expect;
                            }
                        }),
                    );
                }
            }
            if !step.expect {
                head = head
                    .child(
                        edit(e, &format!("delay-{i}"), &step.delay, "延时 (ms)", "500")
                            .w(68.)
                            .on_edit_opt(move |s: &mut State| {
                                s.editor.scripts.get_mut(i).map(|r| &mut r.delay)
                            }),
                    )
                    .child(label("ms", 12., 440., MUTED));
            }
            head = head.child(el().grow(1.));
            for (op, name, icon_name) in [
                ("up", "上移", "up"),
                ("down", "下移", "down"),
                ("remove", "删除", "delete"),
            ] {
                if op == "up" && i == 0 || op == "down" && i + 1 == e.scripts.len() {
                    continue;
                }
                head = head.child(
                    control(format!("bookmark-{op}-script-{i}"), name)
                        .size(22., 26.)
                        .child(icon(icon_name, 14., FG))
                        .on_press(move |s: &mut State| {
                            let rows = &mut s.editor.scripts;
                            if i >= rows.len() {
                                return;
                            }
                            match op {
                                "up" if i > 0 => rows.swap(i, i - 1),
                                "down" if i + 1 < rows.len() => rows.swap(i, i + 1),
                                "remove" => {
                                    rows.remove(i);
                                }
                                _ => (),
                            }
                        }),
                );
            }
            let mut section = col().w_full().gap(6.).child(head);
            if step.expect {
                section = section
                    .child(
                        edit(
                            e,
                            &format!("prompt-{i}"),
                            &step.prompt,
                            "提示文本",
                            "匹配提示文本",
                        )
                        .w_full()
                        .on_edit_opt(move |s: &mut State| {
                            s.editor.scripts.get_mut(i).map(|r| &mut r.prompt)
                        }),
                    )
                    .child(
                        edit(
                            e,
                            &format!("response-{i}"),
                            &step.response,
                            "应答内容",
                            "应答内容",
                        )
                        .w_full()
                        .on_edit_opt(move |s: &mut State| {
                            s.editor.scripts.get_mut(i).map(|r| &mut r.response)
                        }),
                    );
            } else {
                section = section.child(
                    text_input(&step.script, TextStyle::new(14., 400.).lh(20.))
                        .key(format!("bookmark-script-{i}"))
                        .label("登录脚本")
                        .w_full()
                        .h(16.
                            + 20.
                                * ((step.script.text.matches('\n').count() + 1).clamp(2, 8) as f32))
                        .padding(8.)
                        .radius(3.)
                        .color(c(FG))
                        .fill(c(FIELD))
                        .border(1., c(LINE))
                        .placeholder("登录后执行的命令", c(PLACEHOLDER))
                        .on_edit_opt(move |s: &mut State| {
                            s.editor.scripts.get_mut(i).map(|r| &mut r.script)
                        }),
                );
            }
            list = list.child(section);
        }
        self.add(
            "scripts",
            "登录脚本",
            list.child(
                control("bookmark-add-script", "添加登录脚本")
                    .w_full()
                    .h(32.)
                    .gap(6.)
                    .radius(3.)
                    .border(1., c(LINE))
                    .child(icon("plus", 14., FG))
                    .child(label("登录脚本", 14., 450., FG))
                    .on_press(|s: &mut State, tx: &mut Tx| {
                        let key = format!("bookmark-script-{}", s.editor.scripts.len());
                        s.editor.scripts.push(ScriptRow::default());
                        tx.focus_when_shown(key.clone(), false);
                        tx.scroll_into_view(key);
                    }),
            ),
        );
    }
    fn port(&mut self) {
        let e = self.e;
        self.add("port", "端口", input!(e, port, "端口", "").w(90.));
    }
    fn agent(&mut self) {
        let e = self.e;
        let enabled = e.draft.use_agent;
        let mut body = row().gap(8.).center_y().h(32.).child(
            toggle("agent", "使用 ssh 代理", enabled)
                .on_press(|s: &mut State| s.editor.draft.use_agent = !s.editor.draft.use_agent),
        );
        if enabled {
            body = body.child(input!(e, agent_path, "SSH Agent Path", "SSH Agent Path").w(180.));
        }
        body = body.child(
            control("bookmark-agent-help", "SSH 代理帮助")
                .size(24., 28.)
                .child(icon("question-circle", 14., 0xbbbbbb))
                .on_press(|s: &mut State| {
                    s.notice =
                        "代理路径留空时使用 SSH_AUTH_SOCK。可填写 OpenSSH 公钥来指定代理身份。"
                            .into()
                }),
        );
        self.add("agent_path", "使用 ssh 代理", body);
        if enabled {
            self.add(
                "agent_identity",
                "SSH agent identity",
                row()
                    .gap(5.)
                    .center_y()
                    .child(
                        input!(
                            e,
                            agent_identity,
                            "SSH agent identity",
                            "OpenSSH public key (optional)"
                        )
                        .grow(1.),
                    )
                    .child(
                        control("agent-list", "按 SHA256 指纹选择")
                            .size(26., 26.)
                            .child(icon("key", 15., FG))
                            .on_press(connection::agent),
                    ),
            );
        }
    }
    fn advanced(&mut self) {
        let e = self.e;
        self.add(
            "term",
            "终端类型",
            input!(e, term, "终端类型", "跟随全局设置").w_full(),
        );
        self.add(
            "font_family",
            "字体",
            input!(e, font_family, "字体", "跟随全局设置").w_full(),
        );
        self.add(
            "font_size",
            "字号",
            input!(e, font_size, "字号", "跟随全局设置").w_full(),
        );
        self.add(
            "keepalive",
            "Keepalive 间隔 (ms)",
            input!(e, keepalive, "Keepalive 间隔", "跟随全局设置").w_full(),
        );
        if e.draft.kind == "local" {
            self.add(
                "shell",
                "Shell",
                path(
                    input!(e, shell, "Shell", "系统默认"),
                    self.width,
                    PathField::Shell,
                ),
            );
        } else {
            self.add(
                "forward",
                "SSH Agent 转发",
                row().child(
                    toggle("forward", "SSH Agent 转发", e.draft.agent_forward).on_press(
                        |s: &mut State| {
                            s.editor.draft.agent_forward = !s.editor.draft.agent_forward
                        },
                    ),
                ),
            );
            self.add(
                "x11",
                "X11 转发",
                row().child(
                    toggle("x11", "X11 转发", e.draft.x11)
                        .on_press(|s: &mut State| s.editor.draft.x11 = !s.editor.draft.x11),
                ),
            );
            self.add(
                "ignore",
                "忽略键盘交互",
                row().child(
                    toggle(
                        "ignore",
                        "忽略键盘交互",
                        e.draft.ignore_keyboard_interactive,
                    )
                    .on_press(|s: &mut State| {
                        s.editor.draft.ignore_keyboard_interactive =
                            !s.editor.draft.ignore_keyboard_interactive
                    }),
                ),
            );
            self.add(
                "terminal",
                "SSH",
                row().child(toggle("terminal", "SSH", e.draft.enable_ssh).on_press(
                    |s: &mut State| s.editor.draft.enable_ssh = !s.editor.draft.enable_ssh,
                )),
            );
            self.add(
                "sftp",
                "SFTP",
                row().child(toggle("sftp", "SFTP", e.draft.enable_sftp).on_press(
                    |s: &mut State| s.editor.draft.enable_sftp = !s.editor.draft.enable_sftp,
                )),
            );
        }
        self.add(
            "encoding",
            "终端编码",
            input!(
                e,
                encoding,
                "终端编码",
                "UTF-8 / GB18030 / Big5 / Shift_JIS"
            )
            .w_full(),
        );
        self.add(
            "background",
            "终端背景色",
            input!(e, background, "终端背景色", "#121214").w_full(),
        );
        self.add(
            "variables",
            "环境变量",
            input!(e, variables, "环境变量", "NAME=value  用空格分隔").w_full(),
        );
        self.add(
            "images",
            "预览 OSC 1337 PNG",
            row().child(
                toggle("images", "预览 OSC 1337 PNG", e.draft.options.images).on_press(
                    |s: &mut State| s.editor.draft.options.images = !s.editor.draft.options.images,
                ),
            ),
        );
        self.add(
            "raw",
            "记录原始输出（含敏感信息）",
            row().child(
                toggle("raw", "记录原始输出（含敏感信息）", e.draft.options.raw).on_press(
                    |s: &mut State| s.editor.draft.options.raw = !s.editor.draft.options.raw,
                ),
            ),
        );
        self.add(
            "transfer",
            "trzsz / Zmodem",
            row().child(
                toggle("transfer", "trzsz / Zmodem", e.draft.options.transfer).on_press(
                    |s: &mut State| {
                        s.editor.draft.options.transfer = !s.editor.draft.options.transfer
                    },
                ),
            ),
        );
        if e.draft.kind == "local" {
            self.add(
                "shell_args",
                "Shell 参数",
                input!(e, shell_args, "Shell 参数", "空格分隔，默认 -l").w_full(),
            );
        } else {
            self.add(
                "certificate",
                "SSH 证书",
                input!(e, certificate, "SSH 证书", "/path/to/id-cert.pub").w_full(),
            );
            self.add(
                "proxy",
                "代理",
                input!(e, proxy, "代理", "socks5://host:port 或 http://host:port").w_full(),
            );
            self.add(
                "algorithms",
                "OpenSSH 算法",
                input!(
                    e,
                    algorithms,
                    "OpenSSH 算法",
                    "Ciphers=aes256-ctr Compression=yes"
                )
                .w_full(),
            );
            self.add(
                "mfa",
                "MFA / OTP 隐藏输入",
                row().child(
                    toggle("mfa", "MFA / OTP 隐藏输入", e.draft.options.mfa).on_press(
                        |s: &mut State| s.editor.draft.options.mfa = !s.editor.draft.options.mfa,
                    ),
                ),
            );
            self.add(
                "monitor",
                "连接后显示监控",
                row().child(
                    toggle("monitor", "连接后显示监控", e.draft.options.monitor).on_press(
                        |s: &mut State| {
                            s.editor.draft.options.monitor = !s.editor.draft.options.monitor
                        },
                    ),
                ),
            );
            self.add(
                "watcher",
                "监控时每 5 秒执行",
                input!(e, watcher, "监控时每 5 秒执行", "仅填可信命令，如 uptime").w_full(),
            );
        }
    }
    fn tunnels(&mut self) {
        let e = self.e;
        self.rows.push(col().padding(14.).gap(5.)
            .child(label("SSH 隧道",14.,600.,FG))
            .child(label("本地转发 -L 8080:127.0.0.1:80    远程转发 -R 9000:localhost:3000    动态转发 -D 1080",12.,450.,MUTED).wrap()));
        for (i, t) in e.tunnels.iter().enumerate() {
            let key = format!("tunnel-{i}");
            let field = edit(e, &key, t, "转发规则", "-L 8080:127.0.0.1:80")
                .grow(1.)
                .on_edit_opt(move |s: &mut State| s.editor.tunnels.get_mut(i));
            self.add(
                &key,
                &format!("规则 {}", i + 1),
                row().w_full().gap(8.).center_y().child(field).child(
                    control(format!("bookmark-remove-tunnel-{i}"), "删除规则")
                        .size(28., 28.)
                        .child(icon("delete", 14., FG))
                        .on_press(move |s: &mut State| {
                            if i < s.editor.tunnels.len() {
                                s.editor.tunnels.remove(i);
                            }
                        }),
                ),
            );
        }
        self.rows.push(
            row().py(10.).px(14.).child(
                control("bookmark-add-tunnel", "添加规则")
                    .h(32.)
                    .px(12.)
                    .gap(8.)
                    .radius(3.)
                    .fill(c(FIELD))
                    .border(1., c(LINE))
                    .child(icon("plus", 14., FG))
                    .child(label("添加规则", 14., 500., FG))
                    .on_press(|s: &mut State, tx: &mut Tx| {
                        tx.focus_when_shown(
                            format!("bookmark-tunnel-{}", s.editor.tunnels.len()),
                            false,
                        );
                        s.editor.tunnels.push(TextEdit::new(""));
                    }),
            ),
        );
    }
}

fn toggle(id: &str, name: &str, on: bool) -> El {
    control(format!("bookmark-toggle-{id}"), name)
        .size(44., 22.)
        .radius(11.)
        .fill(c(if on { ACCENT } else { LINE }))
        .child(
            el().absolute(if on { 24. } else { 2. }, 2.)
                .size(18., 18.)
                .radius(9.)
                .fill(Color::WHITE),
        )
}

#[derive(Clone, Copy)]
enum PathField {
    Local,
    Key,
    Config,
    Shell,
}
fn path(input: El, width: f32, field: PathField) -> El {
    let key = match field {
        PathField::Local => "directory",
        PathField::Key => "key",
        PathField::Config => "config",
        PathField::Shell => "shell",
    };
    row().h(32.).w_full().child(input.w_full().pr(40.)).child(
        control(format!("bookmark-browse-{key}"), "选择路径")
            .absolute(width - 35., 0.)
            .size(32., 32.)
            .child(icon("folder-open", 14., FG))
            .on_press(move |s: &mut State, tx: &mut Tx| {
                s.editor.hide_password();
                let options = FileDialogOptions {
                    add_to_recent: false,
                    ..Default::default()
                };
                let apply =
                    move |s: &mut State, result: rune::FileDialogResult, _: &mut Tx| match result {
                        Ok(Some(p)) => {
                            let value = match field {
                                PathField::Local => &mut s.editor.local_dir,
                                PathField::Key => &mut s.editor.private_key,
                                PathField::Config => &mut s.editor.ssh_config,
                                PathField::Shell => &mut s.editor.shell,
                            };
                            *value = TextEdit::new(p.to_string_lossy().into_owned());
                        }
                        Err(err) => s.notice = err.to_string(),
                        _ => {}
                    };
                if matches!(field, PathField::Local) {
                    tx.open_folder(options, apply);
                } else {
                    tx.open_file(options, apply);
                }
            }),
    )
}

pub(super) fn card(e: &Editor, width: f32) -> El {
    let mut card = Card {
        e,
        compact: width <= 540.,
        width: field_width(width),
        rows: Vec::new(),
    };
    match e.tab {
        Tab::Auth => card.auth(),
        Tab::Advanced => card.advanced(),
        Tab::Tunnel => card.tunnels(),
        Tab::Jump => card.add(
            "jump_host",
            "跳板机",
            col()
                .child(input!(e, jump_host, "跳板机", "user@first:22,second,third").w_full())
                .child(label(
                    "按顺序用逗号分隔，可使用 ~/.ssh/config 别名",
                    11.,
                    400.,
                    MUTED,
                ))
                .children(
                    e.jump_host
                        .text
                        .split(',')
                        .enumerate()
                        .skip(1)
                        .map(|(i, v)| {
                            control(format!("hop-up-{i}"), "上移跳板")
                                .h(26.)
                                .child(icon("up", 13., FG))
                                .child(label(v, 12., 500., FG))
                                .on_press(move |s: &mut State| {
                                    let mut hops =
                                        s.editor.jump_host.text.split(',').collect::<Vec<_>>();
                                    if i < hops.len() {
                                        hops.swap(i - 1, i);
                                        s.editor.jump_host = TextEdit::new(hops.join(","));
                                    }
                                })
                        }),
                ),
        ),
    }
    let mut body = col().w_full().radius(9.).border(1., c(SURFACE)).padding(1.);
    for (i, item) in card.rows.into_iter().enumerate() {
        if i != 0 {
            body = body.child(el().w_full().h(1.).fill(c(SURFACE)));
        }
        body = body.child(item);
    }
    body
}
