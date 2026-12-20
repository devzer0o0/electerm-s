//! Use macOS OpenSSH for interactive authentication, known_hosts, agent and
//! jump-host handling. The file panel reuses the authenticated control socket.
use crate::model::Bookmark;
use std::{
    collections::HashMap,
    io::{Read, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::PathBuf,
    process::Command,
};
use tempfile::TempDir;
pub(crate) const SERVICE: &str = "org.electerm.s.native.bookmarks";
const BROKER: &str = "ELECTERM_S_ASKPASS_SOCKET";

pub fn credentials(id: &str) -> Result<String, String> {
    if id.is_empty() || std::env::var_os("ELECTERM_S_DATA_DIR").is_some() {
        return Ok(String::new());
    }
    String::from_utf8(crate::access::read(SERVICE, id)?.unwrap_or_default())
        .map_err(|_| "口令格式错误".into())
}
pub fn remember(id: &str, password: &str) -> Result<(), String> {
    if std::env::var_os("ELECTERM_S_DATA_DIR").is_some() {
        return if password.is_empty() {
            Ok(())
        } else {
            Err("隔离模式下无法保存口令，请使用「连接」".into())
        };
    }
    if id.is_empty() {
        return Err("书签 ID 为空".into());
    }
    if password.is_empty() {
        crate::access::remove(SERVICE, id)
    } else {
        crate::access::write(SERVICE, id, password.as_bytes())
    }
}

#[derive(Default)]
pub struct Launch {
    pub program: String,
    pub args: Vec<String>,
    pub env: HashMap<String, String>,
    pub cwd: Option<PathBuf>,
    pub socket: Option<PathBuf>,
    _agent: Option<crate::identity::Agent>,
    _dir: Option<TempDir>,
    broker: Option<PathBuf>,
}
impl Drop for Launch {
    fn drop(&mut self) {
        if let Some(path) = &self.broker {
            let _ = UnixStream::connect(path);
        }
    }
}

fn askpass(path: PathBuf) -> Result<(), String> {
    let prompt = std::env::args().nth(1).unwrap_or_default();
    if std::env::var("SSH_ASKPASS_PROMPT").as_deref() == Ok("confirm") {
        let result=Command::new("/usr/bin/osascript").args(["-e","on run argv","-e",
            "display dialog (item 1 of argv) buttons {\"Cancel\", \"Trust\"} default button 1 cancel button 1 with title \"Electerm S · SSH\"",
            "-e","end run","--",&prompt]).output().map_err(|e|e.to_string())?;
        if !result.status.success() {
            return Err("取消连接".into());
        }
        println!("yes");
        return Ok(());
    }
    let password = ask_stored(path, &prompt).unwrap_or_default();
    if password.is_empty()
        && let Ok(target) = std::env::var("ELECTERM_MFA")
    {
        let result=Command::new("/usr/bin/osascript").args(["-e","on run argv","-e",
            r#"text returned of (display dialog (item 1 of argv) default answer "" with hidden answer with title ("Electerm S · " & item 2 of argv))"#,
            "-e","end run","--",&prompt,&target]).output().map_err(|e|e.to_string())?;
        if !result.status.success() {
            return Err("已取消多因素认证".into());
        }
        std::io::stdout()
            .write_all(&result.stdout)
            .map_err(|e| e.to_string())?;
    } else if password.is_empty() {
        return Err("没有匹配的凭据".into());
    } else {
        println!("{password}")
    }
    Ok(())
}
fn ask_stored(path: PathBuf, prompt: &str) -> Result<String, String> {
    let mut pipe = UnixStream::connect(path).map_err(|e| e.to_string())?;
    pipe.write_all(prompt.as_bytes())
        .map_err(|e| e.to_string())?;
    pipe.shutdown(std::net::Shutdown::Write)
        .map_err(|e| e.to_string())?;
    let mut password = String::new();
    pipe.read_to_string(&mut password)
        .map_err(|e| e.to_string())?;
    Ok(password)
}
pub fn handle_askpass() {
    if let Some(path) = std::env::var_os(BROKER) {
        std::process::exit(if askpass(path.into()).is_ok() { 0 } else { 1 });
    }
}

fn bind_password(
    dir: &TempDir,
    b: &Bookmark,
    password: &str,
    env: &mut HashMap<String, String>,
) -> Result<PathBuf, String> {
    // A one-use socket in a private directory, closed by the session on drop.
    // Never pass the secret through arguments, environment or a file.
    let path = dir.path().join("ask");
    let server = UnixListener::bind(&path).map_err(|e| e.to_string())?;
    let helper = std::env::current_exe().map_err(|e| e.to_string())?;
    env.insert("SSH_ASKPASS".into(), helper.to_string_lossy().into_owned());
    env.insert("SSH_ASKPASS_REQUIRE".into(), "force".into());
    env.insert(BROKER.into(), path.to_string_lossy().into_owned());
    let password = password.to_string();
    let user = if b.username.is_empty() {
        std::env::var("USER").unwrap_or_default()
    } else {
        b.username.clone()
    };
    let expected = format!("{user}@{}'s password:", b.host);
    let key = b.private_key.clone();
    std::thread::spawn(move || {
        if let Ok((mut stream, _)) = server.accept() {
            let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(3)));
            let mut prompt = String::new();
            if (&stream).take(4096).read_to_string(&mut prompt).is_ok()
                && ((key.is_empty() && prompt.trim() == expected)
                    || (!key.is_empty()
                        && prompt.trim() == format!("Enter passphrase for key '{key}':")))
            {
                let _ = stream.write_all(password.as_bytes());
            }
        }
    });
    Ok(path)
}

pub(crate) fn tunnel(rule: &str) -> Result<(&str, &str), String> {
    let parts = rule.split_ascii_whitespace().collect::<Vec<_>>();
    if let [flag @ ("-L" | "-R" | "-D"), value] = parts.as_slice() {
        let mut fields = value.split(':');
        let count = fields.clone().count();
        if count == if *flag == "-D" { 2 } else { 4 } {
            let bind = fields.next().unwrap();
            if bind != "localhost" && bind.parse::<std::net::Ipv4Addr>().is_err() {
                return Err("绑定地址应为 IPv4 或 localhost".into());
            }
        }
        let port = |s: Option<&str>| s.and_then(|v| v.parse::<u16>().ok()).is_some_and(|n| n > 0);
        if port(fields.next())
            && (if *flag == "-D" {
                fields.next().is_none()
            } else {
                fields.next().is_some_and(|host| {
                    !host.is_empty()
                        && host
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
                }) && port(fields.next())
                    && fields.next().is_none()
            })
        {
            return Ok((flag, value));
        }
    }
    Err("隧道格式应为 -L 8080:127.0.0.1:80、-R 8080:127.0.0.1:80 或 -D 1080".into())
}

pub fn launch(b: &Bookmark, password: &str) -> Result<Launch, String> {
    launch_with_config(b, password, &Default::default())
}
pub fn launch_with_config(
    b: &Bookmark,
    password: &str,
    config: &crate::preferences::Config,
) -> Result<Launch, String> {
    b.validate()?;
    let mut launch = Launch::default();
    match b.kind.as_str() {
        "local" => {
            launch.program = if b.shell.is_empty() && !config.exec_mac.is_empty() {
                config.exec_mac.clone()
            } else if b.shell.is_empty() {
                std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into())
            } else {
                b.shell.clone()
            };
            if !std::path::Path::new(&launch.program).is_absolute() {
                return Err("请指定绝对 Shell 路径".into());
            }
            if b.options.shell_args.is_empty() {
                launch.args.push("-l".into());
            } else {
                launch
                    .args
                    .extend(b.options.shell_args.split_whitespace().map(str::to_owned));
            }
            for pair in b.options.variables.split_whitespace() {
                if let Some((key, val)) = pair.split_once('=') {
                    launch.env.insert(key.into(), val.into());
                }
            }
            launch.cwd = if b.local_dir.is_empty() && !config.start_directory_local.is_empty() {
                Some(config.start_directory_local.clone().into())
            } else if b.local_dir.is_empty() {
                std::env::var_os("HOME").map(PathBuf::from)
            } else {
                Some(b.local_dir.clone().into())
            };
            return Ok(launch);
        }
        "ftp" => return Ok(launch),
        "ssh" => {}
        _ => return Err("不支持的连接类型".into()),
    }
    let dir = tempfile::Builder::new()
        .prefix("et-")
        .tempdir_in("/tmp")
        .map_err(|e| e.to_string())?;
    let socket = dir.path().join("master");
    launch.program = "/usr/bin/ssh".into();
    let args = &mut launch.args;
    args.extend([
        "-o".into(),
        format!("ConnectTimeout={}", config.ssh_ready_timeout.div_ceil(1000)),
        "-o".into(),
        format!(
            "ServerAliveInterval={}",
            b.keepalive_interval
                .unwrap_or(config.keepalive_interval)
                .div_ceil(1000)
        ),
        "-o".into(),
        "NumberOfPasswordPrompts=1".into(),
        "-M".into(),
        "-S".into(),
        socket.to_string_lossy().into_owned(),
        "-p".into(),
        b.port.to_string(),
    ]);
    args.extend(crate::advanced::ssh_options(b)?);
    if b.agent_forward {
        args.push("-A".into());
    }
    if b.x11 {
        args.push("-X".into());
    }
    if b.ignore_keyboard_interactive {
        args.extend(["-o".into(), "KbdInteractiveAuthentication=no".into()]);
    }
    if !b.env_lang.is_empty() {
        args.extend(["-o".into(), format!("SetEnv=LANG={}", b.env_lang)]);
    }
    if !b.ssh_config.is_empty() {
        args.extend(["-F".into(), b.ssh_config.clone()]);
    }
    if !b.username.is_empty() {
        args.extend(["-l".into(), b.username.clone()]);
    }
    if b.keychain_key {
        launch._agent = Some(crate::identity::from_keychain(b, dir.path(), args)?);
    } else if !b.use_agent {
        args.extend(["-o".into(), "IdentityAgent=none".into()]);
    } else if !b.agent_path.is_empty() {
        launch
            .env
            .insert("SSH_AUTH_SOCK".into(), b.agent_path.clone());
    }
    if !b.private_key.is_empty() {
        args.extend([
            "-i".into(),
            b.private_key.clone(),
            "-o".into(),
            "IdentitiesOnly=yes".into(),
        ]);
    }
    if !b.agent_identity.is_empty() {
        let identity = b.agent_identity.trim();
        if identity.contains(['\n', '\r'])
            || !identity.starts_with("ssh-") && !identity.starts_with("ecdsa-")
        {
            return Err("需要 OpenSSH 格式的公钥".into());
        }
        let path = dir.path().join("agent.pub");
        std::fs::write(&path, identity).map_err(|e| e.to_string())?;
        args.extend([
            "-i".into(),
            path.to_string_lossy().into_owned(),
            "-o".into(),
            "IdentitiesOnly=yes".into(),
        ]);
    }
    for rule in &b.ssh_tunnels {
        let (ty, spec) = tunnel(rule)?;
        args.extend([ty.into(), spec.into()]);
    }
    if !b.jump_host.is_empty() {
        if b.jump_host.starts_with('-')
            || !b
                .jump_host
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "@.-_:[],".contains(c))
        {
            return Err("请检查跳板机地址".into());
        }
        args.extend(["-J".into(), b.jump_host.clone()]);
    }
    if b.options.mfa {
        launch.env.insert("ELECTERM_MFA".into(), b.host.clone());
    }
    if !password.is_empty() || b.options.mfa {
        if password.chars().any(char::is_control) {
            return Err("口令含控制字符".into());
        }
        launch.broker = Some(bind_password(&dir, b, password, &mut launch.env)?);
    }
    args.extend(["--".into(), b.host.clone()]);
    launch.socket = Some(socket);
    launch._dir = Some(dir);
    Ok(launch)
}

pub fn test(
    b: &Bookmark,
    password: &str,
    config: &crate::preferences::Config,
) -> Result<(), String> {
    if b.kind == "ssh" && !b.enable_ssh && b.enable_sftp {
        return crate::files::test_sftp(b, password);
    }
    let launch = launch_with_config(b, password, config)?;
    if b.kind == "local" {
        return if std::path::Path::new(&launch.program).is_file()
            && launch.cwd.as_ref().is_none_or(|p| p.is_dir())
        {
            Ok(())
        } else {
            Err("请检查本地终端及工作目录".into())
        };
    }
    if b.kind == "ftp" {
        return crate::files::test_ftp(b, password);
    }
    let result = probe(&launch).output().map_err(|e| e.to_string())?;
    if result.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&result.stderr).trim().to_string())
    }
}

fn probe(launch: &Launch) -> Command {
    let mut child = Command::new(&launch.program);
    child
        .envs(&launch.env)
        .args(["-o", "StrictHostKeyChecking=yes", "-T"]);
    if launch.broker.is_none() {
        child.args(["-o", "BatchMode=yes"]);
    }
    child.args(&launch.args).arg("true");
    child
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mfa_only_probe_keeps_challenges_enabled() {
        let mut b = Bookmark {
            host: "example.test".into(),
            ..Default::default()
        };
        let batch = |launch: &Launch| probe(launch).get_args().any(|s| s == "BatchMode=yes");
        assert!(batch(&launch(&b, "").unwrap()));
        b.options.mfa = true;
        let launch = launch(&b, "").unwrap();
        assert!(!batch(&launch));
        assert_eq!(launch.env["ELECTERM_MFA"], b.host);
        assert!(
            launch
                .args
                .contains(&"KbdInteractiveAuthentication=yes".into())
        );
    }

    #[test]
    fn check_tunnel_rules() {
        assert!(tunnel("-L 8080:127.0.0.1:80").is_ok());
        assert!(tunnel("-D 1080").is_ok());
        assert!(tunnel("-L 127.0.0.1:8080:service:80").is_ok());
        assert!(tunnel("-D 127.0.0.1:1080").is_ok());
        assert!(tunnel("-R 2222:host.name:22").is_ok());
        for invalid in [
            "-o ProxyCommand=foo",
            "-X 12",
            "-L 22:/tmp/thing",
            "-D 9 -i secret",
            "-D 0",
            "-R 222:xx:0",
        ] {
            assert!(tunnel(invalid).is_err());
        }
    }
    #[test]
    fn bookmark_options_reach_openssh() {
        let b = Bookmark {
            host: "example.test".into(),
            agent_forward: true,
            x11: true,
            ignore_keyboard_interactive: true,
            env_lang: "zh_CN.UTF-8".into(),
            keepalive_interval: Some(2500),
            ..Default::default()
        };
        let l = launch(&b, "").unwrap();
        for flag in [
            "-A",
            "-X",
            "KbdInteractiveAuthentication=no",
            "SetEnv=LANG=zh_CN.UTF-8",
            "ServerAliveInterval=3",
        ] {
            assert!(l.args.iter().any(|s| s == flag));
        }
    }
    #[test]
    fn isolated_socket_and_no_credentials_in_args() {
        let b = Bookmark {
            host: "example.test".into(),
            username: "demo".into(),
            ..Default::default()
        };
        let l = launch(&b, "sample-password").unwrap();
        assert!(
            !l.args
                .iter()
                .chain(l.env.values())
                .any(|v| v.contains("sample-password"))
        );
        let socket = l.broker.clone().unwrap();
        let mut peer = UnixStream::connect(&socket).unwrap();
        peer.write_all(b"demo@elsewhere's password: ").unwrap();
        peer.shutdown(std::net::Shutdown::Write).unwrap();
        let mut out = Vec::new();
        peer.read_to_end(&mut out).unwrap();
        assert!(out.is_empty());
        drop(l);
        assert!(!socket.exists());
    }
}
