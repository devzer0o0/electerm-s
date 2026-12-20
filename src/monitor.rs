//! Reuse an authenticated master only. No new login or user SSH config if it dies.
use crate::model::Bookmark;
use std::{
    io::Read,
    path::Path,
    process::{Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};
pub(crate) const METRICS: &str = r#"export LC_ALL=C
if test -r /proc/stat && test -r /proc/meminfo; then
  sample() { awk '/^cpu / {print $2+$3+$4+$5+$6+$7+$8+$9,$5+$6;exit}' /proc/stat; }
  set -- $(sample); t=$1; i=$2; sleep 1; set -- $(sample)
  awk -v t="$(($1-t))" -v i="$(($2-i))" 'BEGIN{if(t>0)printf "CPU %.1f%%  ",100*(t-i)/t}'
  awk '/^MemTotal:/{t=$2} /^MemAvailable:/{a=$2} END{if(t>0&&a>0)printf "内存 %.1f%%  ",100*(t-a)/t}' /proc/meminfo
elif test "$(uname)" = Darwin; then
  top -l 2 -n 0 | awk '/^CPU usage:/{c=$7} /^PhysMem:/{m=$2} END{printf "CPU %.1f%%  内存 %s  ",100-c,m}'
else uptime; fi
df -Pk / | awk 'NR==2{print "磁盘 / "$5}'
"#;
#[derive(Default)]
pub struct Monitor {
    pub enabled: bool,
    pub status: String,
    pub next: f64,
    pub rx: Option<mpsc::Receiver<String>>,
}
pub(crate) fn command(b: &Bookmark, path: &Path) -> Command {
    let mut cmd = Command::new("/usr/bin/ssh");
    cmd.args(["-T", "-F", "/dev/null", "-S"])
        .arg(path)
        .args([
            "-o",
            "ControlMaster=no",
            "-o",
            "BatchMode=yes",
            "-o",
            "ProxyCommand=/usr/bin/false",
            "--",
            &b.host,
        ])
        .arg(format!("{METRICS}\n{}", b.options.watcher));
    cmd
}
pub(crate) fn measure(mut cmd: Command) -> String {
    let Ok(mut child) = cmd
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
    else {
        return "监控启动失败".into();
    };
    let mut out = child.stdout.take().unwrap();
    let reader = std::thread::spawn(move || {
        let mut data = Vec::new();
        let _ = (&mut out).take(4096).read_to_end(&mut data);
        data
    });
    let now = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(None) if now.elapsed() < Duration::from_secs(9) => {
                std::thread::sleep(Duration::from_millis(80))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return "监控失败或超时".into();
            }
        }
    }
    String::from_utf8_lossy(&reader.join().unwrap_or_default())
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| !c.is_control())
        .take(384)
        .collect()
}
impl Monitor {
    pub fn poll(&mut self, b: &Bookmark, socket: Option<&Path>, tx: &mut rune::Tx) -> bool {
        if !self.enabled {
            return false;
        }
        let Some(path) = socket.filter(|p| p.exists()) else {
            tx.wake_at(tx.clock() + 1.);
            return false;
        };
        if let Some(rx) = &self.rx {
            match rx.try_recv() {
                Ok(v) => self.status = v,
                Err(mpsc::TryRecvError::Empty) => {
                    tx.wake_at(tx.clock() + 0.25);
                    return false;
                }
                _ => self.status = "监控中断".into(),
            }
            self.rx = None;
            self.next = tx.clock() + 5.;
            tx.wake_at(self.next);
            return true;
        }
        if tx.clock() < self.next {
            tx.wake_at(self.next);
            return false;
        }
        let cmd = command(b, path);
        let (send, rx) = mpsc::channel();
        self.rx = Some(rx);
        std::thread::spawn(move || {
            let _ = send.send(measure(cmd));
        });
        tx.wake_at(tx.clock() + 0.25);
        false
    }
}
#[test]
fn sample_darwin() {
    let mut cmd = Command::new("/bin/sh");
    cmd.args(["-c", METRICS]);
    let s = measure(cmd);
    assert!(
        s.contains("CPU") && s.contains("内存") && s.contains("磁盘 /"),
        "{s}"
    );
}
