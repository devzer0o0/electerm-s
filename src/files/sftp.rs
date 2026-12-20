//! SFTP v3 over the system OpenSSH subsystem. No remote shell, glob expansion,
//! locale-dependent "ls" parsing or string interpolation of file names.
use super::{
    backend::{Remote, err, validate_dir, validate_name},
    *,
};
use std::{
    fs::File,
    io::{Read, Write},
    path::Path,
    process::{ChildStdin, ChildStdout, Command, Stdio},
    sync::Mutex,
    time::{Duration, Instant},
};

const INIT: u8 = 1;
const VERSION: u8 = 2;
const OPEN: u8 = 3;
const CLOSE: u8 = 4;
const READ: u8 = 5;
const WRITE: u8 = 6;
const OPENDIR: u8 = 11;
const READDIR: u8 = 12;
const REMOVE: u8 = 13;
const MKDIR: u8 = 14;
const RMDIR: u8 = 15;
const REALPATH: u8 = 16;
const RENAME: u8 = 18;
const STATUS: u8 = 101;
const HANDLE: u8 = 102;
const DATA: u8 = 103;
const NAME: u8 = 104;
const EOF: u32 = 1;
const MAX_PACKET: usize = 4 * 1024 * 1024;
const BLOCK: usize = 64 * 1024;

#[derive(Default)]
struct Packet(Vec<u8>);
impl Packet {
    fn u32(mut self, n: u32) -> Self {
        self.0.extend(n.to_be_bytes());
        self
    }
    fn u64(mut self, n: u64) -> Self {
        self.0.extend(n.to_be_bytes());
        self
    }
    fn string(self, data: impl AsRef<[u8]>) -> Self {
        let b = data.as_ref();
        let mut packet = self.u32(b.len() as u32);
        packet.0.extend_from_slice(b);
        packet
    }
}
struct Data<'a>(&'a [u8]);
impl<'a> Data<'a> {
    fn bytes(&mut self, len: usize) -> Result<&'a [u8]> {
        let (data, rest) = self.0.split_at_checked(len).ok_or("SFTP 响应不完整")?;
        self.0 = rest;
        Ok(data)
    }
    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_be_bytes(self.bytes(4)?.try_into().unwrap()))
    }
    fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_be_bytes(self.bytes(8)?.try_into().unwrap()))
    }
    fn string(&mut self) -> Result<&'a [u8]> {
        let n = self.u32()?;
        self.bytes(n as usize)
    }
    fn entry(&mut self) -> Result<Option<Entry>> {
        let filename = self.string()?;
        self.string()?; // v3 long name
        let flags = self.u32()?;
        if flags & !0x8000000f != 0 {
            return Err("不支持的 SFTP 属性".into());
        }
        let size = if flags & 1 != 0 { self.u64()? } else { 0 };
        if flags & 2 != 0 {
            self.bytes(8)?;
        }
        let mode = if flags & 4 != 0 {
            Some(self.u32()?)
        } else {
            None
        };
        let modified = if flags & 8 != 0 {
            self.u32()?;
            i64::from(self.u32()?)
        } else {
            0
        };
        if flags & 0x80000000 != 0 {
            for _ in 0..self.u32()? {
                self.string()?;
                self.string()?;
            }
        }
        let name = std::str::from_utf8(filename).map_err(|_| "远程文件名不是 UTF-8")?;
        if matches!(name, "." | "..") {
            return Ok(None);
        }
        validate_name(name)?;
        let kind = match mode.unwrap_or(0) & 0o170000 {
            0o040000 => Kind::Directory,
            0o100000 => Kind::File,
            0o120000 => Kind::Link,
            _ => Kind::Other,
        };
        Ok(Some(Entry {
            name: name.into(),
            kind,
            size,
            modified,
            mode: mode.map(|m| m & 0o7777),
        }))
    }
}

pub(super) struct Sftp {
    input: ChildStdin,
    output: ChildStdout,
    diagnostics: Arc<Mutex<String>>,
    deadline: Arc<Mutex<Option<Instant>>>,
    _stop: mpsc::Sender<()>,
    _launch: Option<crate::transport::Launch>,
    progress: Arc<Progress>,
    broken: bool,
    posix_rename: bool,
    id: u32,
}

impl Sftp {
    pub(super) fn connect(
        b: &Bookmark,
        password: &str,
        socket: Option<&Path>,
        env: &HashMap<String, String>,
        closed: Arc<AtomicBool>,
    ) -> Result<Self> {
        let mut command = Command::new("/usr/bin/ssh");
        command.args([
            "-T",
            "-s",
            "-o",
            "ClearAllForwardings=yes",
            "-o",
            "PermitLocalCommand=no",
        ]);
        let launch = if let Some(path) = socket {
            // Refuse any fallback to a new login if the terminal's master exited.
            command.args(["-F", "/dev/null", "-S"]).arg(path).args([
                "-o",
                "ControlMaster=no",
                "-o",
                "BatchMode=yes",
                "-o",
                "ProxyCommand=/usr/bin/false",
                "--",
                &b.host,
            ]);
            None
        } else {
            let launch = crate::transport::launch(b, password)?;
            command.envs(env).envs(&launch.env).args(&launch.args);
            if let Some(helper) = env.get("SSH_ASKPASS") {
                command.env("SSH_ASKPASS", helper);
            }
            Some(launch)
        };
        command.arg("sftp");
        let mut client = Self::start(&mut command, closed)?;
        client._launch = launch;
        Ok(client)
    }

    pub(super) fn start(command: &mut Command, closed: Arc<AtomicBool>) -> Result<Self> {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(err)?;
        let input = child.stdin.take().unwrap();
        let output = child.stdout.take().unwrap();
        let mut stderr = child.stderr.take().unwrap();
        let diagnostics = Arc::new(Mutex::new(String::new()));
        let log = diagnostics.clone();
        std::thread::spawn(move || {
            let mut chunk = [0; 2048];
            while let Ok(n) = stderr.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                *log.lock().unwrap() = String::from_utf8_lossy(&chunk[..n]).trim().to_string();
            }
        });
        let (stop, rx) = mpsc::channel();
        let deadline = Arc::new(Mutex::new(None::<Instant>));
        let timer = deadline.clone();
        // Kill only our subsystem process. Never terminate a shared SSH master.
        std::thread::spawn(move || {
            loop {
                if matches!(
                    rx.recv_timeout(Duration::from_millis(250)),
                    Err(mpsc::RecvTimeoutError::Disconnected)
                ) || closed.load(Ordering::Relaxed)
                    || timer.lock().unwrap().is_some_and(|t| Instant::now() > t)
                {
                    let _ = child.kill();
                    let _ = child.wait();
                    break;
                }
                if child.try_wait().ok().flatten().is_some() {
                    break;
                }
            }
        });
        let mut s = Self {
            input,
            output,
            diagnostics,
            deadline,
            _stop: stop,
            _launch: None,
            progress: Arc::default(),
            broken: false,
            posix_rename: false,
            id: 0,
        };
        let extensions = s
            .exchange(INIT, 3, Packet::default(), VERSION)?
            .unwrap_or_default();
        let mut data = Data(&extensions);
        while !data.0.is_empty() {
            let name = data.string()?;
            let version = data.string()?;
            if name == b"posix-rename@openssh.com" && version == b"1" {
                s.posix_rename = true;
            }
        }
        Ok(s)
    }

    fn exchange(
        &mut self,
        ty: u8,
        id: u32,
        payload: Packet,
        expected: u8,
    ) -> Result<Option<Vec<u8>>> {
        if ty != CLOSE {
            self.progress.check()?;
        }
        if payload.0.len() > MAX_PACKET - 5 {
            return Err("SFTP 请求过长".into());
        }
        let mut frame = || -> std::io::Result<Vec<u8>> {
            self.input
                .write_all(&(payload.0.len() as u32 + 5).to_be_bytes())?;
            self.input.write_all(&[ty])?;
            self.input.write_all(&id.to_be_bytes())?;
            self.input.write_all(&payload.0)?;
            self.input.flush()?;
            let mut length = [0; 4];
            self.output.read_exact(&mut length)?;
            let len = u32::from_be_bytes(length) as usize;
            if !(5..=MAX_PACKET).contains(&len) {
                return Err(std::io::ErrorKind::InvalidData.into());
            }
            let mut response = vec![0; len];
            self.output.read_exact(&mut response)?;
            Ok(response)
        };
        *self.deadline.lock().unwrap() = Some(Instant::now() + Duration::from_secs(60));
        let response = frame();
        self.broken |= response.is_err();
        *self.deadline.lock().unwrap() = None;
        let response = response
            .map_err(|e| format!("SFTP 连接中断 · {e} {}", self.diagnostics.lock().unwrap()))?;
        let mut data = Data(&response[1..]);
        if data.u32()? != id {
            return Err("SFTP 版本或请求编号不匹配".into());
        }
        if response[0] == STATUS {
            let code = data.u32()?;
            if code == EOF && matches!(ty, READ | READDIR) {
                return Ok(None);
            }
            if code != 0 {
                let detail = String::from_utf8_lossy(data.string()?);
                return Err(format!("SFTP {code} · {detail}"));
            }
        }
        if response[0] != expected {
            return Err("SFTP 响应类型不匹配".into());
        }
        Ok(Some(data.0.to_vec()))
    }

    fn request(&mut self, ty: u8, payload: Packet, expected: u8) -> Result<Option<Vec<u8>>> {
        self.id = self.id.wrapping_add(1);
        self.exchange(ty, self.id, payload, expected)
    }

    fn status(&mut self, ty: u8, payload: Packet) -> Result<()> {
        self.request(ty, payload, STATUS).map(drop)
    }

    fn realpath(&mut self, path: &str) -> Result<String> {
        let response = self
            .request(REALPATH, Packet::default().string(path), NAME)?
            .ok_or("缺少远程路径")?;
        let mut data = Data(&response);
        if data.u32()? != 1 {
            return Err("远程路径无效".into());
        }
        let path = std::str::from_utf8(data.string()?).map_err(err)?.to_owned();
        validate_dir(&path)?;
        Ok(path)
    }

    fn with_handle<T>(
        &mut self,
        ty: u8,
        args: Packet,
        body: impl FnOnce(&mut Self, &[u8]) -> Result<T>,
    ) -> Result<T> {
        let response = self.request(ty, args, HANDLE)?.ok_or("未能打开远程文件")?;
        let h = Data(&response).string()?;
        if h.len() > 256 {
            return Err("SFTP 文件句柄过长".into());
        }
        let result = body(self, h);
        let close = self.status(CLOSE, Packet::default().string(h));
        let value = result?;
        close?;
        Ok(value)
    }
}

impl Remote for Sftp {
    fn connected(&self) -> bool {
        !self.broken
    }
    fn track(&mut self, progress: Arc<Progress>) {
        self.progress = progress;
    }
    fn home(&mut self) -> Result<String> {
        self.realpath(".")
    }
    fn list(&mut self, dir: &str) -> Result<Listing> {
        let path = self.realpath(dir)?;
        self.with_handle(OPENDIR, Packet::default().string(&path), |s, h| {
            let mut entries = vec![];
            while let Some(response) = s.request(READDIR, Packet::default().string(h), NAME)? {
                let mut d = Data(&response);
                let count = d.u32()?;
                if count == 0 {
                    break;
                }
                for _ in 0..count {
                    if let Some(item) = d.entry()? {
                        entries.push(item);
                    }
                    if entries.len() > 1_000_000 {
                        return Err("远程目录条目过多".into());
                    }
                }
            }
            Ok(Listing { path, entries })
        })
    }
    fn mkdir(&mut self, path: &str) -> Result<()> {
        self.status(MKDIR, Packet::default().string(path).u32(0))
    }
    fn remove(&mut self, path: &str, directory: bool) -> Result<()> {
        self.status(
            if directory { RMDIR } else { REMOVE },
            Packet::default().string(path),
        )
    }
    fn replace(&mut self, old: &str, new: &str) -> Result<bool> {
        if !self.posix_rename {
            return Ok(false);
        }
        self.status(
            200,
            Packet::default()
                .string("posix-rename@openssh.com")
                .string(old)
                .string(new),
        )?;
        Ok(true)
    }
    fn rename(&mut self, old: &str, new: &str) -> Result<()> {
        self.status(RENAME, Packet::default().string(old).string(new))
    }
    fn set_mode(&mut self, path: &str, mode: Option<u32>) -> Result<()> {
        self.status(
            9,
            Packet::default()
                .string(path)
                .u32(4)
                .u32(mode.unwrap_or(0o600) & 0o777),
        )
    }
    fn put(&mut self, path: &str, mut file: File, size: u64) -> Result<()> {
        // SSH_FXF_WRITE | SSH_FXF_APPEND | SSH_FXF_CREAT | SSH_FXF_EXCL. Never truncate.
        let args = Packet::default()
            .string(path)
            .u32(2 | 4 | 8 | 32)
            .u32(4)
            .u32(0o600);
        self.with_handle(OPEN, args, |s, h| {
            let mut bytes = vec![0; BLOCK];
            let mut offset = 0;
            while offset < size {
                let n = (size - offset).min(BLOCK as u64) as usize;
                file.read_exact(&mut bytes[..n]).map_err(err)?;
                s.status(
                    WRITE,
                    Packet::default().string(h).u64(offset).string(&bytes[..n]),
                )?;
                offset += n as u64;
                s.progress.report(offset, size);
            }
            Ok(())
        })
    }
    fn get(&mut self, path: &str, mut file: &File, size: u64) -> Result<()> {
        let args = Packet::default().string(path).u32(1).u32(0);
        self.with_handle(OPEN, args, |s, h| {
            let mut offset = 0;
            loop {
                let args = Packet::default().string(h).u64(offset).u32(BLOCK as u32);
                let Some(response) = s.request(READ, args, DATA)? else {
                    break;
                };
                let bytes = Data(&response).string()?;
                if bytes.is_empty() || bytes.len() > BLOCK || bytes.len() as u64 > size - offset {
                    return Err("远程文件大小已更改".into());
                }
                file.write_all(bytes).map_err(err)?;
                offset += bytes.len() as u64;
                s.progress.report(offset, size);
            }
            if offset == size {
                Ok(())
            } else {
                Err("下载不完整".into())
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn openssh_subsystem_round_trip() {
        let root = tempfile::tempdir().unwrap();
        let mut cmd = Command::new("/usr/libexec/sftp-server");
        cmd.current_dir(root.path()).arg("-d").arg(root.path());
        let mut s = Sftp::start(&mut cmd, Arc::new(AtomicBool::new(false))).unwrap();
        assert_eq!(
            Path::new(&s.home().unwrap()),
            root.path().canonicalize().unwrap()
        );
        super::super::tests::remote_round_trip(&mut s);
    }

    #[test]
    fn interrupted_transfer_closes_handle_and_preserves_the_channel() {
        let root = tempfile::tempdir().unwrap();
        let filename = root.path().join("sample.bin");
        std::fs::write(&filename, vec![1u8; BLOCK * 3]).unwrap();
        let mut cmd = Command::new("/usr/libexec/sftp-server");
        cmd.current_dir(root.path()).arg("-d").arg(root.path());
        let mut s = Sftp::start(&mut cmd, Arc::default()).unwrap();
        let progress = Arc::<Progress>::new_cyclic(|weak| {
            let weak = weak.clone();
            Progress {
                wake: Some(Arc::new(move || {
                    if let Some(p) = weak.upgrade() {
                        p.cancelled.store(true, Ordering::Relaxed);
                    }
                })),
                ..Default::default()
            }
        });
        s.track(progress.clone());
        let out = tempfile::tempfile().unwrap();
        assert!(
            s.get(filename.to_str().unwrap(), &out, (BLOCK * 3) as u64)
                .is_err()
        );
        assert!(out.metadata().unwrap().len() < (BLOCK * 3) as u64);
        assert!(progress.bytes.load(Ordering::Relaxed) > 0);
        progress.cancelled.store(false, Ordering::Relaxed);
        assert_eq!(
            s.list(root.path().to_str().unwrap()).unwrap().entries.len(),
            1
        );
    }

    #[test]
    fn rejects_truncated_and_escaping_entries() {
        for name in ["../outside", "sub/file", "\u{0}a"] {
            let packet = Packet::default().string(name).string("").u32(0);
            assert!(Data(&packet.0).entry().is_err());
        }
        assert!(Data(&[255, 255, 255, 255]).string().is_err());
        assert!(Data(&[4, 3]).u32().is_err());
    }
}
