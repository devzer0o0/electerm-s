//! An imported key is available only to its original SSH destination. The
//! system ssh-add reads it from a pipe into a private, short-lived agent.
use crate::model::Bookmark;
use std::{
    io::Write,
    path::Path,
    process::{Child, Command, Stdio},
    time::Duration,
};

pub const SERVICE: &str = "org.electerm.s.native.sshKeys";

pub fn encode(tab: &Bookmark, pem: &str) -> Result<Vec<u8>, String> {
    if !pem.trim().starts_with("-----BEGIN ")
        || !pem.contains("PRIVATE KEY-----")
        || pem.len() > 32_768
        || tab.kind != "ssh"
    {
        return Err("不支持的内嵌私钥格式".into());
    }
    serde_json::to_vec(&(&tab.host, &tab.username, tab.port, &tab.jump_host, pem))
        .map_err(|_| "私钥格式错误".into())
}
fn decode(b: &Bookmark, data: &[u8]) -> Result<String, String> {
    let (host, user, port, jump, key): (String, String, u16, String, String) =
        serde_json::from_slice(data).map_err(|_| "私钥记录不可读")?;
    if b.host != host
        || b.username != user
        || b.port != port
        || b.jump_host != jump
        || !b.ssh_config.is_empty()
        || !b.private_key.is_empty()
    {
        return Err("连接目标发生变化，请重新选择私钥".into());
    }
    Ok(key)
}
pub fn store_file(b: &Bookmark, path: &Path) -> Result<(), String> {
    if std::env::var_os("ELECTERM_S_DATA_DIR").is_some() {
        return Err("隔离工作区不能导入私钥".into());
    }
    let info = path.metadata().map_err(|e| e.to_string())?;
    if !info.is_file() || info.len() > 32_768 || !path.is_absolute() {
        return Err("请选择有效私钥文件".into());
    }
    let key = std::fs::read_to_string(path).map_err(|_| "无法读取私钥")?;
    let data = encode(b, &key)?;
    let tmp = tempfile::Builder::new()
        .prefix("et-")
        .tempdir_in("/tmp")
        .map_err(|e| e.to_string())?;
    drop(start(&key, tmp.path(), &mut Vec::new())?);
    crate::access::write(SERVICE, &b.id, &data)?;
    if crate::access::read(SERVICE, &b.id)?.as_ref() != Some(&data) {
        return Err("私钥回读校验失败".into());
    }
    Ok(())
}
pub fn remove_if_present(id: &str) -> Result<(), ()> {
    if std::env::var_os("ELECTERM_S_DATA_DIR").is_some() {
        return Ok(());
    }
    crate::access::remove(SERVICE, id).map_err(|_| ())
}
pub fn forget(b: &Bookmark) {
    if b.keychain_key && std::env::var_os("ELECTERM_S_DATA_DIR").is_none() {
        let _ = remove_if_present(&b.id);
    }
}

pub struct Agent(Child);
impl Drop for Agent {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
pub fn from_keychain(b: &Bookmark, dir: &Path, args: &mut Vec<String>) -> Result<Agent, String> {
    if std::env::var_os("ELECTERM_S_DATA_DIR").is_some() || b.id.is_empty() {
        return Err("当前工作区不可读取私钥".into());
    }
    let data = crate::access::read(SERVICE, &b.id)?.ok_or("找不到该连接的钥匙串私钥")?;
    start(&decode(b, &data)?, dir, args)
}
fn start(key: &str, dir: &Path, args: &mut Vec<String>) -> Result<Agent, String> {
    let path = dir.join("agent");
    let agent = Agent(
        Command::new("/usr/bin/ssh-agent")
            .args(["-D", "-a"])
            .arg(&path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "无法启动独立 SSH 代理")?,
    );
    for _ in 0..100 {
        if path.exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let run = || {
        let mut cmd = Command::new("/usr/bin/ssh-add");
        cmd.env("SSH_AUTH_SOCK", &path)
            .env("SSH_ASKPASS_REQUIRE", "never")
            .env_remove("SSH_ASKPASS")
            .stdin(Stdio::null())
            .stderr(Stdio::null());
        cmd
    };
    let mut child = run()
        .args(["-t", "120", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .map_err(|_| "启动 ssh-add 失败")?;
    let sent = writeln!(child.stdin.take().unwrap(), "{}", key.trim());
    let status = child.wait().map_err(|_| "无法导入私钥")?;
    if sent.is_err() || !status.success() {
        return Err("无法加载内嵌私钥，请检查格式或选择本地密钥文件".into());
    }
    let public = run().arg("-L").output().map_err(|_| "读取公钥失败")?;
    if !public.status.success() || public.stdout.is_empty() {
        return Err("读取公钥失败".into());
    }
    let identity = dir.join("identity.pub");
    std::fs::write(&identity, public.stdout).map_err(|_| "无法暂存公钥")?;
    args.extend([
        "-o".into(),
        format!("IdentityAgent={}", path.display()),
        "-o".into(),
        "IdentitiesOnly=yes".into(),
        "-o".into(),
        "ForwardAgent=no".into(),
        "-i".into(),
        identity.to_string_lossy().into_owned(),
    ]);
    Ok(agent)
}

#[test]
fn ephemeral_identity_is_bound_to_the_account_and_released() {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let path = dir.path().join("fixture");
    assert!(
        Command::new("/usr/bin/ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-f"])
            .arg(&path)
            .status()
            .unwrap()
            .success()
    );
    let key = std::fs::read_to_string(path).unwrap();
    let mut b = Bookmark {
        host: "example.test".into(),
        ..Default::default()
    };
    let raw = encode(&b, &key).unwrap();
    assert_eq!(decode(&b, &raw).unwrap(), key);
    b.port = 1234;
    assert!(decode(&b, &raw).is_err());
    let mut args = vec![];
    let agent = start(&key, dir.path(), &mut args).unwrap();
    assert!(!args.join(" ").contains("PRIVATE KEY"));
    let list = || {
        Command::new("/usr/bin/ssh-add")
            .arg("-l")
            .env("SSH_AUTH_SOCK", dir.path().join("agent"))
            .output()
            .unwrap()
            .status
            .success()
    };
    assert!(list());
    drop(agent);
    assert!(!list());
}
