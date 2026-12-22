use super::*;
use std::{net::ToSocketAddrs, process::Command};

impl Editor {
    pub(super) fn split_address(&mut self) -> Result<(), String> {
        self.hide_password();
        if let Some((user, host, port)) = crate::advanced::address(self.host.text.trim())? {
            self.host = TextEdit::new(host);
            if let Some(v) = port {
                self.port = TextEdit::new(v.to_string())
            }
            if let Some(u) = user {
                self.username = TextEdit::new(u)
            }
        }
        self.candidates.clear();
        Ok(())
    }
    pub fn poll_dns(&mut self) -> bool {
        if let Some(Ok((name, list))) = self.dns.as_ref().map(|rx| rx.try_recv()) {
            self.dns = None;
            if name == self.host.text {
                self.candidates = list;
            }
            return true;
        }
        false
    }
}
pub(super) fn resolve(s: &mut State) {
    let e = &mut s.editor;
    if let Err(err) = e.split_address() {
        s.notice = err;
        return;
    }
    let name = e.host.text.clone();
    if name.is_empty() || s.preview {
        return;
    }
    let wake = s.wake.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    e.dns = Some(rx);
    std::thread::spawn(move || {
        let mut ips = Vec::new();
        if let Ok(addrs) = (name.as_str(), 22).to_socket_addrs() {
            for a in addrs.take(16) {
                let ip = a.ip().to_string();
                if !ips.contains(&ip) {
                    ips.push(ip)
                }
            }
        }
        let _ = tx.send((name, ips));
        wake()
    });
}
pub(super) fn profile(s: &mut State, tx: &mut Tx) {
    s.editor.hide_password();
    let mut menu = rune::PopupMenu::new().item(rune::PopupItem::new("none", "独立口令"));
    for b in s.bookmarks.iter().filter(|b| {
        b.id != s.editor.draft.id
            && b.kind != "local"
            && b.options.profile.is_empty()
            && b.private_key.is_empty()
            && !b.keychain_key
    }) {
        menu = menu.item(
            rune::PopupItem::new(b.id.clone(), b.caption()).checked(s.editor.profile.text == b.id),
        );
    }
    tx.popup_menu(menu, "choose-profile", |s: &mut State, pick, _| {
        let Some(id) = pick else { return };
        let e = &mut s.editor;
        if let Some(b) = s.bookmarks.iter().find(|b| b.id == id) {
            e.set_auth(Auth::Password);
            e.profile = TextEdit::new(&b.id);
            e.profile_name = b.caption();
            e.password = TextEdit::new("").secure();
        } else {
            e.profile = TextEdit::new("");
            e.profile_name.clear()
        }
    });
}
pub(super) fn agent(s: &mut State, tx: &mut Tx) {
    if s.preview {
        return;
    }
    let mut cmd = Command::new("/usr/bin/ssh-add");
    if !s.editor.agent_path.text.is_empty() {
        cmd.env("SSH_AUTH_SOCK", &s.editor.agent_path.text);
    }
    let Ok(out) = cmd.arg("-L").output() else {
        s.notice = "无法读取 SSH Agent".into();
        return;
    };
    if !out.status.success() || out.stdout.is_empty() {
        s.notice = "SSH Agent 中没有可选公钥".into();
        return;
    }
    let mut menu = rune::PopupMenu::new();
    let keys = String::from_utf8_lossy(&out.stdout)
        .lines()
        .take(100)
        .map(str::to_owned)
        .collect::<Vec<_>>();
    use std::{io::Write, process::Stdio};
    let Ok(mut child) = Command::new("/usr/bin/ssh-keygen")
        .args(["-l", "-E", "sha256", "-f", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
    else {
        return;
    };
    if writeln!(
        child.stdin.take().unwrap(),
        "{}",
        keys.join(
            "
"
        )
    )
    .is_err()
    {
        let _ = child.wait();
        return;
    }
    let Ok(names) = child.wait_with_output() else {
        return;
    };
    let names = String::from_utf8_lossy(&names.stdout);
    if names.lines().count() != keys.len() {
        s.notice = "无法匹配公钥指纹".into();
        return;
    }
    for (i, name) in names.lines().enumerate() {
        menu = menu.item(rune::PopupItem::new(i.to_string(), name));
    }
    tx.popup_menu(menu, "agent-list", move |s: &mut State, pick, _| {
        if let Some(i) = pick.and_then(|v| v.parse::<usize>().ok())
            && let Some(key) = keys.get(i)
        {
            s.editor.agent_identity = TextEdit::new(key)
        }
    });
}
fn generate(path: &std::path::Path) -> Result<(), String> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let key = tmp.path().join("key");
    let out = Command::new("/usr/bin/ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-f"])
        .arg(&key)
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err("密钥生成失败".into());
    }
    let mut public = path.as_os_str().to_os_string();
    public.push(".pub");
    let mut files = vec![];
    for p in [key.clone(), key.with_extension("pub")] {
        let mut f = tempfile::NamedTempFile::new_in(path.parent().ok_or("路径无效")?)
            .map_err(|e| e.to_string())?;
        std::io::copy(
            &mut std::fs::File::open(p).map_err(|e| e.to_string())?,
            &mut f,
        )
        .map_err(|e| e.to_string())?;
        files.push(f);
    }
    if path.symlink_metadata().is_ok() {
        return Err("目标已存在，未覆盖".into());
    }
    files
        .pop()
        .unwrap()
        .persist_noclobber(public)
        .map_err(|e| e.to_string())?;
    files
        .pop()
        .unwrap()
        .persist_noclobber(path)
        .map_err(|e| e.to_string())?;
    Ok(())
}
pub(super) fn keypair(s: &mut State, tx: &mut Tx) {
    if s.preview {
        return;
    }
    tx.save_file(
        rune::FileDialogOptions {
            title: "创建无口令 Ed25519 私钥及 .pub 公钥（不覆盖）".into(),
            file_name: Some("id_ed25519".into()),
            add_to_recent: false,
            ..Default::default()
        },
        |s: &mut State, res, _| {
            if let Ok(Some(path)) = res {
                match generate(&path) {
                    Ok(()) => {
                        s.editor.set_auth(Auth::Key);
                        s.editor.private_key = TextEdit::new(path.to_string_lossy());
                        s.notice = "已创建密钥对，请妥善保护私钥".into()
                    }
                    Err(e) => s.notice = e,
                }
            }
        },
    );
}
#[test]
fn keypair_never_overwrites() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path().join("new");
    generate(&p).unwrap();
    assert!(p.with_extension("pub").exists());
    assert_eq!(p.metadata().unwrap().permissions().mode() & 0o077, 0);
    assert!(generate(&p).is_err());
}
