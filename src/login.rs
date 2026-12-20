//! Per-bookmark login programs. Neither commands nor Expect replies belong
//! in workspace JSON, exported bookmarks, argv, the shell environment or logs.
use crate::{model::Bookmark, terminal::Terminal};
use serde::{Deserialize, Serialize};
use std::{collections::VecDeque, path::Path};

pub const SERVICE: &str = "org.electerm.s.native.loginScripts";

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
pub enum Step {
    Command { delay: u16, script: String },
    Expect { prompt: String, response: String },
}

pub fn validate(b: &Bookmark, steps: &[Step]) -> Result<(), String> {
    for (i, step) in steps.iter().enumerate() {
        let valid = match step {
            Step::Command { delay, script } => {
                matches!(b.kind.as_str(), "local" | "ssh")
                    && *delay > 0
                    && !script.trim().is_empty()
                    && !script
                        .chars()
                        .any(|c| c.is_control() && !matches!(c, '\t' | '\r' | '\n'))
            }
            Step::Expect { prompt, response } => {
                b.kind == "ssh"
                    && !prompt.trim().is_empty()
                    && prompt.chars().count() <= 1024
                    && !response.is_empty()
                    && !prompt.chars().chain(response.chars()).any(char::is_control)
            }
        };
        if !valid {
            return Err(format!(
                "登录脚本第 {} 步无效，请检查延时、命令或提示与应答",
                i + 1
            ));
        }
    }
    Ok(())
}

fn target(b: &Bookmark) -> [&str; 8] {
    [
        &b.id,
        &b.kind,
        &b.host,
        &b.username,
        &b.jump_host,
        &b.ssh_config,
        &b.private_key,
        &b.shell,
    ]
}
pub fn encode(b: &Bookmark, steps: &[Step]) -> Result<Vec<u8>, String> {
    validate(b, steps)?;
    serde_json::to_vec(&(target(b), b.port, steps)).map_err(|_| "无法编码登录脚本".into())
}
fn decode(b: &Bookmark, data: &[u8]) -> Result<Vec<Step>, String> {
    let (identity, port, steps): ([String; 8], u16, Vec<Step>) =
        serde_json::from_slice(data).map_err(|_| "登录脚本损坏")?;
    if identity != target(b) || port != b.port {
        return Err("登录脚本与书签目标不符，已停止连接".into());
    }
    validate(b, &steps)?;
    Ok(steps)
}
pub fn load(b: &Bookmark) -> Result<Vec<Step>, String> {
    let Some(key) = b.login_id.as_deref().filter(|s| !s.is_empty()) else {
        return Ok(vec![]);
    };
    if std::env::var_os("ELECTERM_S_DATA_DIR").is_some() {
        return Err("隔离模式不能读取登录脚本".into());
    }
    let data = crate::access::read(SERVICE, key)?.ok_or("钥匙串中没有登录脚本")?;
    decode(b, &data)
}
pub fn store(b: &Bookmark, steps: &[Step]) -> Result<String, String> {
    if steps.is_empty() {
        return Ok(String::new());
    }
    if std::env::var_os("ELECTERM_S_DATA_DIR").is_some() {
        return Err("隔离模式不写入登录脚本".into());
    }
    let data = encode(b, steps)?;
    let key = crate::workspace::unique_id();
    crate::access::write(SERVICE, &key, &data)?;
    if !matches!(crate::access::read(SERVICE, &key), Ok(Some(v)) if v == data) {
        forget(Some(&key));
        return Err("登录脚本回读失败".into());
    }
    Ok(key)
}
pub fn forget(id: Option<&str>) {
    if let Some(key) = id.filter(|s| !s.is_empty())
        && std::env::var_os("ELECTERM_S_DATA_DIR").is_none()
    {
        let _ = crate::access::remove(SERVICE, key);
    }
}

fn cd(dir: &str) -> Result<String, String> {
    if dir.len() > 4096 || dir.chars().any(char::is_control) {
        return Err("远程起始目录无效".into());
    }
    let quote = |s: &str| format!("'{}'", s.replace('\'', "'\"'\"'"));
    let path = if dir == "~" {
        "\"$HOME\"".into()
    } else if let Some(tail) = dir.strip_prefix("~/") {
        format!("\"$HOME\"/{}", quote(tail))
    } else {
        quote(dir)
    };
    Ok(format!("cd -- {path}"))
}

// One queue lives and dies with its PTY. Rune schedules the next tick even
// when a shell is quiet. No timer can send input into a replacement tab.
pub struct Queue {
    steps: VecDeque<Step>,
    started: Option<f64>,
    ready: bool,
    after: f64,
    last_output: f64,
    seen: u64,
    previous: Option<(i32, String)>,
    sent: usize,
    await_shell: bool,
}
impl Queue {
    pub fn new(b: &Bookmark, steps: Vec<Step>) -> Result<Option<Self>, String> {
        validate(b, &steps)?;
        let mut steps = VecDeque::from(steps);
        if b.kind == "ssh" && !b.remote_dir.is_empty() {
            steps.push_front(Step::Command {
                delay: 0,
                script: cd(&b.remote_dir)?,
            });
        }
        Ok((!steps.is_empty()).then_some(Self {
            steps,
            started: None,
            ready: false,
            after: 0.,
            last_output: 0.,
            seen: 0,
            previous: None,
            sent: 0,
            await_shell: false,
        }))
    }
    // Return true when complete. An error cancels all remaining steps.
    pub fn poll(
        &mut self,
        term: &Terminal,
        socket: Option<&Path>,
        now: f64,
    ) -> Result<bool, String> {
        if term.exited() {
            return Ok(true);
        }
        if !self.ready {
            // OpenSSH creates this private master socket after authenticating.
            // Never type startup text into SSH's password or host-key prompt.
            if socket.is_some_and(|p| !p.exists()) {
                return Ok(false);
            }
            self.ready = true;
            self.after = now;
        }
        let started = *self.started.get_or_insert(now);
        let (sequence, typed, line) = term.login_state();
        if typed {
            return Err("已手动输入，停止剩余登录脚本".into());
        }
        if sequence != self.seen {
            self.seen = sequence;
            self.last_output = now;
        }
        let waiting = matches!(self.steps.front(), Some(Step::Expect { .. })) || self.await_shell;
        if (waiting && now - self.after >= 10.)
            || (self.sent == 0 && self.seen == 0 && now - started >= 10.)
        {
            return Err(format!("登录脚本第 {} 步等待超时，已停止", self.sent + 1));
        }
        let Some((row, text)) = line else {
            if now - self.after > 70. {
                return Err("登录脚本等待终端就绪超时".into());
            }
            return Ok(false);
        };
        let quiet = now - self.last_output;
        let fresh = match &self.previous {
            Some((old_row, old)) if row == *old_row => text.strip_prefix(old).unwrap_or(&text),
            _ => &text,
        };
        if self.seen == 0 {
            return Ok(false);
        }
        if self.await_shell {
            if fresh.trim().is_empty()
                || quiet < 0.15
                || !text
                    .trim_end()
                    .ends_with(['$', '#', '%', '>', '❯', '➜', 'λ'])
            {
                return Ok(false);
            }
            self.await_shell = false;
            self.after = now;
        }
        let Some(step) = self.steps.front() else {
            return Ok(true);
        };
        let value = match step {
            Step::Command { script, delay } => {
                let idle = if self.sent == 0 { 0.15 } else { 0.12 };
                if now - self.after < f64::from(*delay) / 1000.
                    || (quiet < idle && now - self.after < 3.)
                {
                    return Ok(false);
                }
                if self.sent == 0 && text.trim().is_empty() && now - started < 1. {
                    return Ok(false);
                }
                if self.sent == 0
                    && ["password:", "passphrase:", "密码：", "密码:"]
                        .iter()
                        .any(|p| text.trim_end().to_lowercase().ends_with(p))
                {
                    return Err("终端仍在等待口令，已停止登录脚本".into());
                }
                script.replace("\r\n", "\n").replace('\n', "\r")
            }
            Step::Expect { prompt, response } => {
                if quiet < 0.05 || !fresh.contains(prompt) {
                    return Ok(false);
                }
                self.await_shell = matches!(self.steps.get(1), Some(Step::Command { .. }));
                response.clone()
            }
        };
        self.previous = Some((row, text));
        self.sent += 1;
        self.steps.pop_front();
        self.after = now;
        self.last_output = now;
        term.login_write(format!("{value}\r").into_bytes());
        Ok(self.steps.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::Arc,
        thread::sleep,
        time::{Duration, Instant},
    };

    fn cmd(script: &str) -> Step {
        Step::Command {
            delay: 75,
            script: script.into(),
        }
    }
    fn expect(prompt: &str, response: &str) -> Step {
        Step::Expect {
            prompt: prompt.into(),
            response: response.into(),
        }
    }
    fn pty(script: &str) -> Terminal {
        let t = crate::terminal::spawn(
            "/bin/sh".into(),
            vec!["-c".into(), script.into()],
            Some(std::env::temp_dir()),
            Default::default(),
            Arc::new(|| {}),
        )
        .unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        while t.login_state().0 == 0 {
            assert!(Instant::now() < until);
            sleep(Duration::from_millis(10));
        }
        t
    }
    #[test]
    fn credentials_and_replies_bound_to_destination() {
        let mut b = Bookmark {
            host: "local.test".into(),
            id: "bookmark".into(),
            ..Default::default()
        };
        let steps = vec![cmd("printf ok"), expect("prompt", "fixture")];
        let bytes = encode(&b, &steps).unwrap();
        assert!(decode(&b, &bytes).unwrap() == steps);
        b.host = "other.test".into();
        assert!(decode(&b, &bytes).is_err());
        assert!(validate(&Bookmark::local(), &steps).is_err());
        assert!(validate(&b, &[expect("", "x")]).is_err());
        assert!(validate(&b, &[expect("prompt", "value\r")]).is_err());
        assert!(validate(&b, &[cmd("bad\0")]).is_err());
    }
    #[test]
    fn local_pty_runs_multiline_in_order_with_delay() {
        let t = pty(
            "stty -echo; printf 'ready$ '; read -r a; read -r b; read -r c; printf 'order:%s,%s,%s' \"$a\" \"$b\" \"$c\"",
        );
        let mut q = Queue::new(
            &Bookmark::local(),
            vec![
                cmd("first\nsecond"),
                Step::Command {
                    delay: 300,
                    script: "third".into(),
                },
            ],
        )
        .unwrap()
        .unwrap();
        assert!(!q.poll(&t, None, 0.).unwrap());
        assert!(!q.poll(&t, None, 0.2).unwrap());
        assert_eq!(q.sent, 1);
        assert!(!q.poll(&t, None, 0.4).unwrap());
        assert!(q.poll(&t, None, 0.6).unwrap());
        let start = Instant::now();
        while !t.screen_text().contains("order:first,second,third") {
            assert!(start.elapsed().as_secs() < 4);
            sleep(Duration::from_millis(20));
        }
    }
    #[test]
    fn manual_input_cancels_and_expect_times_out_without_echo() {
        let t = pty("stty -echo; printf 'ready$ '; read -r a");
        let mut q = Queue::new(
            &Bookmark::default(),
            vec![expect("absent", "never"), cmd("skip")],
        )
        .unwrap()
        .unwrap();
        assert!(!q.poll(&t, None, 1.).unwrap());
        assert!(q.poll(&t, None, 11.).is_err());
        assert_eq!(q.sent, 0);
        t.send(b"x".to_vec());
        assert!(q.poll(&t, None, 12.).unwrap_err().contains("手动"));
    }
    #[test]
    fn ssh_waits_for_auth_and_matches_initial_prompt_once() {
        let t = pty("stty -echo; printf 'Code: '; read -r a; read -r b");
        let mut q = Queue::new(
            &Bookmark::default(),
            vec![expect("Code:", "yes"), expect("Code:", "no")],
        )
        .unwrap()
        .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pending");
        for n in [0., 10., 60.] {
            assert!(!q.poll(&t, Some(&path), n).unwrap());
        }
        assert_eq!(q.sent, 0);
        for n in [61., 61.2, 62.] {
            assert!(!q.poll(&t, None, n).unwrap());
        }
        assert_eq!(q.sent, 1);
        assert!(q.poll(&t, None, 72.).is_err());
    }
    #[test]
    fn directory_is_quoted_before_commands() {
        assert_eq!(
            cd("~/hello world").unwrap(),
            r#"cd -- "$HOME"/'hello world'"#
        );
        assert_eq!(cd("a'b; $(id)").unwrap(), r#"cd -- 'a'"'"'b; $(id)'"#);
        assert!(cd("dir\rcommand").is_err());
        assert!(Queue::new(&Bookmark::local(), vec![]).unwrap().is_none());
    }
}
