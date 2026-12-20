//! Local-only launch options. Importers must strip these before validation.
use crate::{model::Bookmark, transport::Launch};
use std::path::PathBuf;

type Address = (Option<String>, String, Option<u16>);
pub fn address(raw: &str) -> Result<Option<Address>, String> {
    let value = raw
        .strip_prefix("ssh://")
        .or_else(|| raw.strip_prefix("sftp://"))
        .or_else(|| raw.strip_prefix("ftp://"))
        .unwrap_or(raw)
        .trim_end_matches('/');
    if value == raw && !value.contains(['@', '[']) && value.matches(':').count() != 1 {
        return Ok(None);
    }
    let (user, addr) = match value.rsplit_once('@') {
        Some((u, h)) if !u.is_empty() && !u.contains([':', '@', '/']) => (Some(u.into()), h),
        Some(_) => return Err("请单独填写密码".into()),
        None => (None, value),
    };
    let (host, port) = if let Some(v) = addr.strip_prefix('[') {
        let (h, suffix) = v.split_once(']').ok_or("IPv6 地址缺少 ]")?;
        (
            h,
            if suffix.is_empty() {
                None
            } else {
                Some(suffix.strip_prefix(':').ok_or("地址无效")?)
            },
        )
    } else if addr.matches(':').count() == 1 {
        let (h, p) = addr.split_once(':').unwrap();
        (h, Some(p))
    } else {
        (addr, None)
    };
    let port = port
        .map(|p| p.parse::<u16>().ok().filter(|v| *v > 0).ok_or("端口无效"))
        .transpose()?;
    if host.is_empty() || host.contains('/') {
        return Err("请填写主机地址，不含目录".into());
    }
    Ok(Some((user, host.into(), port)))
}
pub fn codec(name: &str) -> Result<&'static encoding_rs::Encoding, String> {
    if name.is_empty() {
        return Ok(encoding_rs::UTF_8);
    }
    encoding_rs::Encoding::for_label_no_replacement(name.as_bytes())
        .filter(|c| c.is_ascii_compatible())
        .ok_or_else(|| "请选择兼容 ASCII 的编码，如 UTF-8、GB18030、Big5、Shift_JIS".into())
}
fn endpoint(v: &str) -> bool {
    let Ok(parsed) = address(v) else { return false };
    let (user, h, _) = parsed.unwrap_or((None, v.into(), None));
    !h.is_empty()
        && !h.starts_with('-')
        && h.chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-:".contains(c))
        && user.is_none_or(|u| {
            !u.starts_with('-')
                && u.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
        })
        && !v.contains('/')
}
pub fn validate(b: &Bookmark) -> Result<(), String> {
    let o = &b.options;
    codec(&o.encoding)?;
    if !o.background.is_empty() && background(&o.background).is_none() {
        return Err("背景色应为 #RRGGBB".into());
    }
    if !o.ftp_proxy.is_empty()
        && (!o.ftp_proxy.starts_with("socks5h://")
            || !endpoint(&o.ftp_proxy[10..])
            || o.ftp_proxy.contains('@'))
    {
        return Err("FTP 代理格式为 socks5h://host:port".into());
    }
    for var in o.variables.split_ascii_whitespace() {
        let (k, v) = var.split_once('=').ok_or("环境变量格式为 NAME=value")?;
        if k.is_empty()
            || !k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            || !v
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "./:@_+-".contains(c))
            || k.starts_with("ELECTERM_")
        {
            return Err("请检查环境变量".into());
        }
    }
    if b.kind == "ssh" {
        ssh_options(b)?;
    }
    Ok(())
}
pub fn background(s: &str) -> Option<u32> {
    let v = s.strip_prefix('#')?;
    (v.len() == 6 && v.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| u32::from_str_radix(v, 16).unwrap())
}
pub fn ssh_options(b: &Bookmark) -> Result<Vec<String>, String> {
    let o = &b.options;
    let mut args = Vec::new();
    let mut opt = |s: String| args.extend(["-o".into(), s]);
    if !b.jump_host.is_empty() && b.jump_host.split(',').any(|v| !endpoint(v)) {
        return Err("每一跳请填写 [user@]host[:port]，用逗号分隔".into());
    }
    if !o.proxy.is_empty() {
        let (mode, h) = o
            .proxy
            .split_once("://")
            .ok_or("代理格式为 socks5://host:port 或 http://host:port")?;
        let protocol = match mode {
            "socks5" => "5",
            "http" => "connect",
            _ => return Err("仅支持 SOCKS5 或 HTTP CONNECT".into()),
        };
        if !b.jump_host.is_empty()
            || h.contains('@')
            || !endpoint(h)
            || !h.contains(':')
            || !b
                .host
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "._-:".contains(c))
        {
            return Err("代理地址无效，或与跳板机冲突".into());
        }
        opt(format!(
            "ProxyCommand=/usr/bin/nc -X {protocol} -x {h} %h %p"
        ));
    }
    if o.mfa {
        if b.ignore_keyboard_interactive {
            return Err("多因素认证需要开启键盘交互".into());
        }
        opt("KbdInteractiveAuthentication=yes".into())
    }
    if !o.certificate.is_empty() {
        if !o.certificate.starts_with('/')
            || o.certificate.contains(['"', '\\', '%', '$', '\n', '\r'])
        {
            return Err("请填写证书绝对路径".into());
        }
        opt(format!("CertificateFile=\"{}\"", o.certificate))
    }
    for spec in o.algorithms.split_ascii_whitespace() {
        let (name, list) = spec
            .split_once('=')
            .ok_or("算法示例 Ciphers=aes256-ctr Compression=yes")?;
        if !matches!(
            name,
            "Ciphers"
                | "MACs"
                | "HostKeyAlgorithms"
                | "KexAlgorithms"
                | "Compression"
                | "PubkeyAcceptedAlgorithms"
        ) || list.is_empty()
            || !list
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "@._,+-".contains(c))
        {
            return Err("请检查 OpenSSH 算法列表".into());
        }
        opt(spec.to_owned());
    }
    for v in o.variables.split_ascii_whitespace() {
        opt(format!("SetEnv={v}"))
    }
    Ok(args)
}

pub fn wrap(l: &mut Launch) -> Result<(), String> {
    let helpers = std::env::current_exe()
        .map_err(|e| e.to_string())?
        .parent()
        .unwrap()
        .join("../Helpers");
    let dirs = [
        helpers,
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
    ];
    let Some(dir) = dirs.iter().find(|p| {
        ["trzsz", "rz", "sz"]
            .iter()
            .all(|exe| p.join(exe).is_file())
    }) else {
        return Err("需要安装 trzsz-go 和 lrzsz，或使用含传输工具的安装包".into());
    };
    let previous = std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".into());
    l.env
        .insert("PATH".into(), format!("{}:{previous}", dir.display()));
    l.args.splice(
        0..0,
        ["--zmodem".into(), "--dragfile".into(), l.program.clone()],
    );
    l.program = dir.join("trzsz").to_string_lossy().into_owned();
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn address_and_routes() {
        assert_eq!(
            address("ssh://dev@[::1]:2222").unwrap().unwrap(),
            (Some("dev".into()), "::1".into(), Some(2222))
        );
        assert!(address("ssh://dev:pass@test").is_err());
        let mut b = Bookmark {
            host: "example.invalid".into(),
            jump_host: "one@first:22,second,[::1]:1234".into(),
            ..Default::default()
        };
        b.options.algorithms = "Ciphers=aes256-ctr Compression=yes".into();
        b.options.mfa = true;
        let l = crate::transport::launch(&b, "").unwrap();
        assert!(
            l.args.contains(&b.jump_host)
                && l.args.contains(&"KbdInteractiveAuthentication=yes".into())
        );
        b.jump_host = "first,-oBad".into();
        assert!(b.validate().is_err());
        b.jump_host.clear();
        b.options.algorithms = "ProxyCommand=bad".into();
        assert!(b.validate().is_err());
    }
}
