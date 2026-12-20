//! FTP via the macOS curl executable. Credentials are read from a pipe and
//! never placed in the URL, command line, environment, or a temporary file.
use super::{
    backend::{Remote, err, validate_dir, validate_name},
    *,
};
use std::{
    fs::File,
    io::{Read, Seek, Write},
    os::{fd::AsRawFd, unix::process::CommandExt},
    process::{Command, Stdio},
    time::Duration,
};

pub(super) struct Ftp {
    codec: &'static encoding_rs::Encoding,
    proxy: String,
    require_tls: bool,
    origin: String,
    auth: String,
    closed: Arc<AtomicBool>,
    progress: Arc<Progress>,
}

pub fn test_ftp(b: &Bookmark, password: &str) -> Result<()> {
    let mut client = Ftp::new(b, password, Arc::new(AtomicBool::new(false)))?;
    let home = client.home()?;
    client.list(&home).map(drop)
}

fn encode(path: &[u8]) -> String {
    use std::fmt::Write;
    let mut encoded = String::new();
    for &b in path {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            encoded.push(b as char)
        } else {
            write!(encoded, "%{b:02X}").unwrap();
        }
    }
    encoded
}

impl Ftp {
    pub(super) fn new(b: &Bookmark, password: &str, closed: Arc<AtomicBool>) -> Result<Self> {
        b.validate()?;
        if b.kind != "ftp" || b.username.contains(':') || password.chars().any(char::is_control) {
            return Err("FTP 连接参数无效".into());
        }
        let user = if b.username.is_empty() {
            "anonymous"
        } else {
            &b.username
        };
        let escape = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
        let auth = format!("user = \"{}:{}\"\n", escape(user), escape(password));
        let host = if b.host.contains(':') {
            format!("[{}]", b.host)
        } else {
            b.host.clone()
        };
        Ok(Self {
            codec: crate::advanced::codec(&b.options.encoding)?,
            proxy: b.options.ftp_proxy.clone(),
            require_tls: b.secure,
            origin: format!("ftp://{}:{}/", host, b.port),
            auth,
            closed,
            progress: Arc::default(),
        })
    }

    fn run(
        &self,
        path: &str,
        options: &[&str],
        upload: Option<&File>,
        download: Option<&File>,
    ) -> Result<String> {
        self.progress.check()?;
        if path.contains('\\') || path.chars().any(char::is_control) {
            return Err("FTP 路径包含无效字符".into());
        }
        if self.closed.load(Ordering::Relaxed) {
            return Err("已取消".into());
        }
        let mut command = Command::new("/usr/bin/curl");
        command
            .args([
                "-q",
                "--config",
                "-",
                "--silent",
                "--show-error",
                "--globoff",
                "--proto",
                "=ftp",
                "--noproxy",
                "*",
                "--ftp-skip-pasv-ip",
                "--connect-timeout",
                "12",
                "--speed-limit",
                "1",
                "--speed-time",
                "45",
                "--ftp-method",
                "singlecwd",
            ])
            .stdin(Stdio::piped())
            .stderr(Stdio::piped());
        use std::os::unix::ffi::OsStringExt;
        for value in options {
            let (bytes, _, bad) = self.codec.encode(value);
            if bad {
                return Err("当前编码无法表示 FTP 指令".into());
            }
            command.arg(std::ffi::OsString::from_vec(bytes.into_owned()));
        }
        if !self.proxy.is_empty() {
            command.args(["--noproxy", "", "--proxy", &self.proxy]);
        }
        if self.require_tls {
            command.arg("--ssl-reqd");
        }
        if let Some(file) = upload {
            // Pass the already verified descriptor, not a re-openable path.
            let fd = file.as_raw_fd();
            command.arg("--upload-file").arg(format!("/dev/fd/{fd}"));
            // SAFETY: fcntl is async-signal-safe. Only this child inherits the
            // verified file. Its owning File stays alive through spawn().
            unsafe {
                command.pre_exec(move || {
                    if libc::fcntl(fd, libc::F_SETFD, 0) < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
        }
        if let Some(file) = download {
            command.stdout(Stdio::from(file.try_clone().map_err(err)?));
        } else {
            command.stdout(Stdio::piped());
            if upload.is_none() {
                command.args(["--max-filesize", "33554432", "--max-time", "60"]);
            }
        }
        let (path, _, bad) = self.codec.encode(path);
        if bad {
            return Err("当前 FTP 编码不能表示该路径".into());
        }
        let mut child = command
            .arg("--url")
            .arg(format!("{}{}", self.origin, encode(&path)))
            .spawn()
            .map_err(err)?;
        let write = child.stdin.take().unwrap().write_all(self.auth.as_bytes());
        if let Err(e) = write {
            let _ = child.kill();
            let _ = child.wait();
            return Err(err(e));
        }
        let codec = self.codec;
        let output = child.stdout.take().map(|out| {
            std::thread::spawn(move || {
                let mut data = Vec::new();
                out.take(33_554_433).read_to_end(&mut data).map_err(err)?;
                if data.len() > 33_554_432 {
                    return Err("目录过大".into());
                }
                let (text, bad) = codec.decode_without_bom_handling(&data);
                if bad {
                    return Err("请检查 FTP 编码".into());
                }
                Ok(text.into_owned())
            })
        });
        while child.try_wait().map_err(err)?.is_none() {
            if self.closed.load(Ordering::Relaxed) || self.progress.check().is_err() {
                let _ = child.kill();
                break;
            }
            if let Some(mut file) = upload.or(download)
                && let Ok(bytes) = file.stream_position()
            {
                self.progress
                    .report(bytes, self.progress.total.load(Ordering::Relaxed));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let result = child.wait_with_output().map_err(err)?;
        self.progress.check()?;
        if !result.status.success() {
            let message = String::from_utf8_lossy(&result.stderr);
            return Err(format!("FTP · {}", message.trim()));
        }
        match output {
            Some(task) => task.join().map_err(|_| "无法读取 FTP 响应")?,
            None => Ok(String::new()),
        }
    }

    fn quote(&self, commands: &[String]) -> Result<()> {
        let mut args = vec!["--head"];
        for command in commands {
            if command.contains('\\') || command.chars().any(char::is_control) {
                return Err("无效 FTP 指令".into());
            }
            args.extend(["--quote", command.as_str()]);
        }
        self.run("", &args, None, None).map(drop)
    }

    fn vacant(&mut self, path: &str) -> Result<()> {
        let (parent, name) = path.rsplit_once('/').ok_or("路径无效")?;
        validate_name(name)?;
        let dir = if parent.is_empty() { "/" } else { parent };
        if self
            .list(dir)?
            .entries
            .iter()
            .any(|e| e.name.eq_ignore_ascii_case(name))
        {
            return Err("FTP 目标已存在，未覆盖".into());
        }
        Ok(())
    }
}

impl Remote for Ftp {
    fn track(&mut self, progress: Arc<Progress>) {
        self.progress = progress;
    }
    fn home(&mut self) -> Result<String> {
        let home = self.run(
            "",
            &[
                "--head",
                "--output",
                "/dev/null",
                "--write-out",
                "%{ftp_entry_path}",
            ],
            None,
            None,
        )?;
        let home = home.trim_end_matches('/');
        let path = if home.is_empty() { "/" } else { home };
        validate_dir(path)?;
        Ok(path.to_string())
    }
    fn list(&mut self, dir: &str) -> Result<Listing> {
        validate_dir(dir)?;
        let path = format!("{}/", dir.trim_end_matches('/'));
        let listing = self
            .run(&path, &["--request", "MLSD"], None, None)
            .or_else(|_| self.run(&path, &["--request", "LIST -a"], None, None))
            .or_else(|_| self.run(&path, &[], None, None))?;
        let mut entries = vec![];
        for line in listing.lines() {
            if line.is_empty() || line.starts_with("total ") {
                continue;
            }
            if let Some(item) = parse_line(line)? {
                entries.push(item);
            }
        }
        Ok(Listing {
            path: dir.into(),
            entries,
        })
    }
    fn mkdir(&mut self, path: &str) -> Result<()> {
        self.quote(&[format!("MKD {path}")])
    }
    fn remove(&mut self, path: &str, directory: bool) -> Result<()> {
        let op = if directory { "RMD" } else { "DELE" };
        self.quote(&[format!("{op} {path}")])
    }
    fn rename(&mut self, old: &str, new: &str) -> Result<()> {
        self.vacant(new)?;
        self.quote(&[format!("RNFR {old}"), format!("RNTO {new}")])
    }
    fn put(&mut self, path: &str, file: File, size: u64) -> Result<()> {
        self.progress.report(0, size);
        self.vacant(path)?;
        self.run(path, &[], Some(&file), None).map(drop)
    }
    fn get(&mut self, path: &str, file: &File, size: u64) -> Result<()> {
        self.progress.report(0, size);
        self.run(path, &[], None, Some(file)).map(drop)
    }
}

fn utc_time(value: &str) -> i64 {
    let Some(s) = value
        .get(..14)
        .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
    else {
        return 0;
    };
    // SAFETY: tm consists of integer fields and a nullable zone pointer. timegm
    // reads a valid initialized tm and converts from UTC, as prescribed by MLSD.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    tm.tm_year = s[..4].parse::<i32>().unwrap() - 1900;
    tm.tm_mon = s[4..6].parse::<i32>().unwrap() - 1;
    tm.tm_mday = s[6..8].parse().unwrap();
    tm.tm_hour = s[8..10].parse().unwrap();
    tm.tm_min = s[10..12].parse().unwrap();
    tm.tm_sec = s[12..14].parse().unwrap();
    unsafe { libc::timegm(&mut tm) }
}

fn parse_line(line: &str) -> Result<Option<Entry>> {
    let (first, rest) = line.split_once(' ').ok_or("无法识别 FTP 目录格式")?;
    let mut modified = 0;
    let mut mode = None;
    let mut size = 0;
    let (kind, name) = if first.contains('=') {
        let mut kind = Kind::Other;
        for fact in first.split(';') {
            let Some((key, value)) = fact.split_once('=') else {
                continue;
            };
            match key.to_ascii_lowercase().as_str() {
                "type" => {
                    kind = match value.to_ascii_lowercase().as_str() {
                        "cdir" | "pdir" => return Ok(None),
                        "file" => Kind::File,
                        "dir" => Kind::Directory,
                        t if t.contains("slink") => Kind::Link,
                        _ => Kind::Other,
                    }
                }
                "size" => size = value.parse().map_err(err)?,
                "modify" => modified = utc_time(value),
                "unix.mode" => mode = u32::from_str_radix(value, 8).ok().map(|m| m & 0o7777),
                _ => {}
            }
        }
        (kind, rest)
    } else {
        let mut line = line;
        let mut next = || -> Result<&str> {
            let (field, remainder) = line
                .trim_start()
                .split_once(char::is_whitespace)
                .ok_or("无法识别 FTP 列表格式")?;
            line = remainder;
            Ok(field)
        };
        if first.starts_with(|c: char| c.is_ascii_digit()) {
            next()?;
            next()?;
            let bytes = next()?;
            if bytes == "<DIR>" {
                (Kind::Directory, line.trim_start())
            } else {
                size = bytes.parse().map_err(err)?;
                (Kind::File, line.trim_start())
            }
        } else {
            let flags = next()?;
            next()?;
            next()?;
            next()?;
            size = next()?.parse().map_err(err)?;
            next()?;
            next()?;
            next()?;
            mode = Some(
                flags
                    .bytes()
                    .skip(1)
                    .take(9)
                    .fold(0, |m, b| (m << 1) | u32::from(b != b'-')),
            );
            match flags.as_bytes().first() {
                Some(b'd') => (Kind::Directory, line),
                Some(b'-') => (Kind::File, line),
                Some(b'l') => (Kind::Link, line.split_once(" -> ").map_or(line, |p| p.0)),
                _ => (Kind::Other, line),
            }
        }
    };
    if matches!(name, "." | "..") {
        return Ok(None);
    }
    validate_name(name)?;
    Ok(Some(Entry {
        name: name.into(),
        kind,
        size,
        modified,
        mode,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader},
        net::{TcpListener, TcpStream},
    };

    #[test]
    fn parses_mlsd_and_legacy_listings() {
        assert!(parse_line("type=cdir; .").unwrap().is_none());
        let f = parse_line("type=file;size=1200;UNIX.mode=0644;modify=20240101000000; abc 文档")
            .unwrap()
            .unwrap();
        assert_eq!(
            (f.modified, f.mode, f.size),
            (1704067200, Some(0o644), 1200)
        );
        assert_eq!(f.name, "abc 文档");
        let d = parse_line("drwxr-xr-x  2 user staff  4096 May 10 12:50 Test files")
            .unwrap()
            .unwrap();
        assert!(d.directory());
        assert_eq!(d.name, "Test files");
        assert_eq!(d.mode, Some(0o755));
        assert!(parse_line("type=file;size=1; ../../bad").is_err());
        assert!(
            parse_line("05-12-24  04:23PM       <DIR>          Project A")
                .unwrap()
                .unwrap()
                .directory()
        );
    }

    #[derive(Default)]
    struct Server {
        folder: String,
        filename: String,
        data: Vec<u8>,
    }

    // Tiny passive FTP peer, private to the test. No file system access.
    impl Server {
        fn serve(&mut self, mut stream: TcpStream) {
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let reader = BufReader::new(stream.try_clone().unwrap());
            let mut data = None;
            let mut cwd = String::from("/");
            stream.write_all(b"220 Welcome\r\n").unwrap();
            for line in reader.lines() {
                let line = line.unwrap();
                let (cmd, arg) = line.split_once(' ').unwrap_or((&line, ""));
                let reply = match cmd {
                    "USER" => {
                        assert_eq!(arg, "test");
                        "331 Password"
                    }
                    "PASS" if arg == "a:\"\\#? 中" => "230 Logged in",
                    "PASS" => "530 Rejected",
                    "PWD" => "257 \"/\"",
                    "CWD" => {
                        cwd = arg.trim_end_matches('/').to_string();
                        "250 Changed"
                    }
                    "MKD" => {
                        self.folder = arg.into();
                        "257 Created"
                    }
                    "TYPE" | "OPTS" => "200 OK",
                    "EPSV" => {
                        let sock = TcpListener::bind(("127.0.0.1", 0)).unwrap();
                        write!(
                            stream,
                            "229 Passive (|||{}|)\r\n",
                            sock.local_addr().unwrap().port()
                        )
                        .unwrap();
                        data = Some(sock);
                        continue;
                    }
                    "SIZE" if arg == self.filename => {
                        write!(stream, "213 {}\r\n", self.data.len()).unwrap();
                        continue;
                    }
                    "SIZE" => "550 Missing",
                    "STOR" | "RETR" | "MLSD" | "LIST" => {
                        stream.write_all(b"150 Open data\r\n").unwrap();
                        let (mut conn, _) = data.take().unwrap().accept().unwrap();
                        conn.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                        match cmd {
                            "STOR" => {
                                assert_eq!(cwd, self.folder);
                                self.filename = arg.into();
                                self.data.clear();
                                conn.read_to_end(&mut self.data).unwrap();
                            }
                            "RETR" => {
                                assert_eq!(arg, self.filename);
                                conn.write_all(&self.data).unwrap();
                            }
                            _ if !self.filename.is_empty() => {
                                write!(
                                    conn,
                                    "type=file;size={}; {}\r\n",
                                    self.data.len(),
                                    self.filename
                                )
                                .unwrap();
                            }
                            _ => {}
                        }
                        drop(conn);
                        "226 Done"
                    }
                    "RNFR" => {
                        assert!(arg.ends_with(&self.filename));
                        "350 OK"
                    }
                    "RNTO" => {
                        self.filename = arg.rsplit('/').next().unwrap().into();
                        "250 OK"
                    }
                    "DELE" => {
                        assert!(arg.ends_with(&self.filename));
                        self.filename.clear();
                        "250 OK"
                    }
                    "RMD" => {
                        assert_eq!(arg, self.folder);
                        self.folder.clear();
                        "250 OK"
                    }
                    "QUIT" => {
                        let _ = stream.write_all(b"221 Bye\r\n");
                        break;
                    }
                    _ => "500 Unsupported",
                };
                write!(stream, "{reply}\r\n").unwrap();
            }
        }
    }

    #[test]
    fn curl_loopback_credentials_and_transfers() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let done = stop.clone();
        let task = std::thread::spawn(move || {
            let mut server = Server::default();
            for incoming in listener.incoming() {
                if done.load(Ordering::Relaxed) {
                    break;
                }
                server.serve(incoming.unwrap());
            }
            assert!(server.folder.is_empty());
        });
        let b = Bookmark {
            kind: "ftp".into(),
            host: "127.0.0.1".into(),
            port: address.port(),
            username: "test".into(),
            ..Default::default()
        };
        assert!(test_ftp(&b, "wrong").is_err());
        let password = "a:\"\\#? 中";
        test_ftp(&b, password).unwrap();
        let mut ftp = Ftp::new(&b, password, stop.clone()).unwrap();
        super::super::tests::remote_round_trip(&mut ftp);
        stop.store(true, Ordering::Relaxed);
        let _ = TcpStream::connect(address);
        task.join().unwrap();
    }
}
