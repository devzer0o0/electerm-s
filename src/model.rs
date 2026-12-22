//! The native workspace persists connection metadata only. Passwords are deliberately
//! kept out of bookmarks, session restore records, history, and exported files.
use serde::{Deserialize, Serialize};
use std::{
    io::{self, Write},
    path::{Path, PathBuf},
};

#[derive(Default, Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct Options {
    pub encoding: String,
    pub background: String,
    pub certificate: String,
    pub profile: String,
    pub algorithms: String,
    pub variables: String,
    pub proxy: String,
    pub watcher: String,
    pub shell_args: String,
    pub ftp_proxy: String,
    pub mfa: bool,
    pub monitor: bool,
    pub images: bool,
    pub raw: bool,
    pub transfer: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct Bookmark {
    pub options: Options,
    pub id: String,
    pub title: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub group: String,
    pub color: String,
    pub host: String,
    pub username: String,
    pub port: u16,
    #[serde(rename = "privateKeyPath")]
    pub private_key: String,
    pub keychain_key: bool,
    pub local_dir: String,
    pub remote_dir: String,
    #[serde(rename = "useSshAgent")]
    pub use_agent: bool,
    pub agent_path: String,
    pub agent_identity: String,
    pub ssh_config: String,
    pub description: String,
    pub ssh_tunnels: Vec<String>,
    pub jump_host: String,
    pub shell: String,
    // None identifies workspaces that predate per-bookmark login programs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub login_id: Option<String>,
    pub term: String,
    pub font_family: String,
    pub font_size: Option<u16>,
    pub keepalive_interval: Option<u32>,
    pub agent_forward: bool,
    pub ignore_keyboard_interactive: bool,
    pub x11: bool,
    pub secure: bool,
    pub env_lang: String,
    pub enable_ssh: bool,
    pub enable_sftp: bool,
}
impl Default for Bookmark {
    fn default() -> Self {
        Self {
            options: Options::default(),
            id: String::new(),
            title: String::new(),
            kind: "ssh".into(),
            group: "默认".into(),
            color: "#24292e".into(),
            host: String::new(),
            username: String::new(),
            port: 22,
            private_key: String::new(),
            keychain_key: false,
            local_dir: String::new(),
            remote_dir: String::new(),
            use_agent: true,
            agent_path: String::new(),
            agent_identity: String::new(),
            ssh_config: String::new(),
            description: String::new(),
            ssh_tunnels: Vec::new(),
            jump_host: String::new(),
            shell: String::new(),
            login_id: None,
            term: String::new(),
            font_family: String::new(),
            font_size: None,
            keepalive_interval: None,
            agent_forward: false,
            ignore_keyboard_interactive: false,
            x11: false,
            secure: false,
            env_lang: String::new(),
            enable_ssh: true,
            enable_sftp: true,
        }
    }
}
impl Bookmark {
    pub fn local() -> Self {
        Self {
            kind: "local".into(),
            ..Self::default()
        }
    }
    pub fn validate(&self) -> Result<(), String> {
        crate::advanced::validate(self)?;
        if self.font_size.is_some_and(|x| !(8..=48).contains(&x))
            || self.keepalive_interval.is_some_and(|x| x > 20_000_000)
            || self
                .term
                .chars()
                .chain(self.env_lang.chars())
                .any(|c| !c.is_ascii_alphanumeric() && !"-_+.".contains(c))
        {
            return Err("请检查终端类型、字号 (8–48)、语言和保活间隔 (0–20000000 ms)".into());
        }
        if self.kind == "local" && self.host.is_empty() {
            return Ok(());
        }
        if !matches!(self.kind.as_str(), "ssh" | "ftp") {
            return Err("不支持的连接类型".into());
        }
        if self.host.is_empty()
            || self.host.starts_with('-')
            || self.host.contains([
                '@', '/', '\\', '?', '#', '[', ']', '\'', '"', '$', '%', ';', '|', '&', '<', '>',
                '\x60',
            ])
            || self
                .host
                .chars()
                .any(|c| c.is_control() || c.is_whitespace())
            || self.host.contains(':') && self.host.parse::<std::net::Ipv6Addr>().is_err()
            || self.username.starts_with('-')
            || self
                .username
                .chars()
                .any(|c| c.is_control() || c.is_whitespace())
        {
            return Err("请检查主机地址和用户名".into());
        }
        if self.port == 0 {
            return Err("端口必须在 1 到 65535 之间".into());
        }
        if self.kind == "ssh" {
            for rule in &self.ssh_tunnels {
                crate::transport::tunnel(rule)?;
            }
        }
        if self.kind == "ssh" && !self.enable_ssh && !self.enable_sftp {
            return Err("请启用 SSH 或 SFTP".into());
        }
        Ok(())
    }
    pub fn caption(&self) -> String {
        if self.kind == "local" {
            return if self.title.is_empty() {
                "新连接".to_string()
            } else {
                self.title.clone()
            };
        }
        let prefix = if self.title.is_empty() {
            String::new()
        } else {
            format!("{} - ", self.title)
        };
        let user = if self.username.is_empty() {
            String::new()
        } else {
            format!("{}@", self.username)
        };
        let host = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        format!("{prefix}{user}{host}:{}", self.port)
    }
    pub fn credential_id<'a>(&'a self, bookmarks: &'a [Bookmark]) -> Result<&'a str, String> {
        if self.options.profile.is_empty() {
            return Ok(&self.id);
        }
        bookmarks
            .iter()
            .find(|v| {
                v.id == self.options.profile && v.kind != "local" && v.options.profile.is_empty()
            })
            .map(|source| source.id.as_str())
            .ok_or_else(|| "关联凭据已失效，请重新选择来源书签".into())
    }
    pub fn same_target(&self, other: &Self) -> bool {
        (
            &self.options.profile,
            &self.options.proxy,
            &self.options.certificate,
            &self.kind,
            &self.host,
            &self.username,
            self.port,
            &self.jump_host,
            &self.ssh_config,
            &self.private_key,
            self.keychain_key,
            self.secure,
        ) == (
            &other.options.profile,
            &other.options.proxy,
            &other.options.certificate,
            &other.kind,
            &other.host,
            &other.username,
            other.port,
            &other.jump_host,
            &other.ssh_config,
            &other.private_key,
            other.keychain_key,
            other.secure,
        ) && self.options.ftp_proxy == other.options.ftp_proxy
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Visit {
    pub tab: Bookmark,
    pub count: usize,
}

pub fn store_path() -> Option<PathBuf> {
    let dir = std::env::var_os("ELECTERM_S_DATA_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .map(|home| PathBuf::from(home).join("Library/Application Support/Electerm S"))
        })?;
    dir.is_absolute().then(|| dir.join("workspace.json"))
}
pub fn write(path: &Path, value: &impl Serialize) -> io::Result<()> {
    let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    std::fs::create_dir_all(dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer_pretty(&mut tmp, value)?;
    tmp.flush()?;
    tmp.as_file().sync_all()?;
    tmp.persist(path)?;
    Ok(())
}
