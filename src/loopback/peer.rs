//! Test-only SSH endpoint. Each test gets its own key, port and host pin.
//! No system sshd, user SSH config, shell execution or arbitrary filesystem access.
use super::subsystem;
use crate::{model::Bookmark, transport};
use russh::{
    Channel, ChannelId, Error, Pty,
    keys::{Algorithm, PrivateKey},
    server::{self, Auth, ChannelOpenHandle, Msg, Session},
};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    net::TcpListener,
    runtime::{Builder, Runtime},
};

pub(crate) struct Peer {
    _runtime: Runtime,
    connections: Arc<AtomicUsize>,
    pub bookmark: Bookmark,
    pub password: String,
}

impl Peer {
    pub fn start(dir: &Path) -> Self {
        let runtime = Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let listener = runtime
            .block_on(TcpListener::bind(("127.0.0.1", 0)))
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
        let hosts = dir.join("known_hosts");
        fs::write(
            &hosts,
            format!(
                "[127.0.0.1]:{port} {}\n",
                key.public_key().to_openssh().unwrap()
            ),
        )
        .unwrap();
        let config = dir.join("config");
        fs::write(
            &config,
            format!(
                "Host *
UserKnownHostsFile {}
GlobalKnownHostsFile /dev/null
StrictHostKeyChecking yes
PreferredAuthentications password
PubkeyAuthentication no
IdentitiesOnly yes
IdentityAgent none
",
                hosts.display()
            ),
        )
        .unwrap();
        let remote = dir.join("remote");
        fs::create_dir(&remote).unwrap();
        fs::write(remote.join("proof.txt"), b"electerm-native-sftp\n").unwrap();
        let settings = Arc::new(server::Config {
            keys: vec![key],
            auth_rejection_time_initial: Some(Duration::ZERO),
            inactivity_timeout: Some(Duration::from_secs(15)),
            ..Default::default()
        });
        let connections = Arc::new(AtomicUsize::new(0));
        let count = connections.clone();
        let password = format!("{:032x}", rand::random::<u128>());
        let secret = password.clone();
        runtime.spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                count.fetch_add(1, Ordering::SeqCst);
                let handler = Client {
                    remote: remote.clone(),
                    password: secret.clone(),
                    channels: HashMap::new(),
                };
                let config = settings.clone();
                tokio::spawn(async move {
                    if let Ok(session) = server::run_stream(config, socket, handler).await {
                        let _ = session.await;
                    }
                });
            }
        });
        let bookmark = Bookmark {
            host: "127.0.0.1".into(),
            username: "demo".into(),
            port,
            ssh_config: config.to_string_lossy().into_owned(),
            use_agent: false,
            ..Default::default()
        };
        Self {
            _runtime: runtime,
            connections,
            bookmark,
            password,
        }
    }

    pub fn connections(&self) -> usize {
        self.connections.load(Ordering::SeqCst)
    }

    pub fn launch(&self) -> transport::Launch {
        let mut launch = transport::launch(&self.bookmark, &self.password).unwrap();
        let binary = std::env::var_os("ELECTERM_S_TEST_APP")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                std::env::current_exe()
                    .unwrap()
                    .ancestors()
                    .filter(|dir| {
                        matches!(
                            dir.file_name().and_then(|s| s.to_str()),
                            Some("debug" | "release")
                        )
                    })
                    .map(|dir| dir.join("electerm-s"))
                    .find(|path| path.is_file())
                    .expect("build electerm-s first")
            });
        assert!(binary.is_file(), "build electerm-s first");
        launch
            .env
            .insert("SSH_ASKPASS".into(), binary.to_string_lossy().into_owned());
        launch
    }
}

struct Client {
    remote: PathBuf,
    password: String,
    channels: HashMap<ChannelId, Channel<Msg>>,
}

impl server::Handler for Client {
    type Error = Error;
    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Error> {
        Ok(if user == "demo" && password == self.password {
            Auth::Accept
        } else {
            Auth::reject()
        })
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<(), Error> {
        self.channels.insert(channel.id(), channel);
        reply.accept().await;
        Ok(())
    }

    async fn pty_request(
        &mut self,
        id: ChannelId,
        _: &str,
        _: u32,
        _: u32,
        _: u32,
        _: u32,
        _: &[(Pty, u32)],
        session: &mut Session,
    ) -> Result<(), Error> {
        session.channel_success(id)
    }

    async fn shell_request(&mut self, id: ChannelId, session: &mut Session) -> Result<(), Error> {
        let Some(channel) = self.channels.remove(&id) else {
            return session.channel_failure(id);
        };
        session.channel_success(id)?;
        tokio::spawn(async move {
            use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
            let mut stream = BufReader::new(channel.into_stream());
            stream.write_all(b"native-shell-ready\r\n").await?;
            for (command, reply) in [
                ("cd -- '/tmp/path with spaces'", "directory-ready$ "),
                ("start-interaction", "First prompt: "),
                ("one", "Second prompt: "),
                ("two", "shell$ "),
                ("after-expect", "scripts-complete"),
                ("native-check", "echoed native-check"),
            ] {
                let mut line = vec![];
                stream.read_until(b'\r', &mut line).await?;
                if line != format!("{command}\r").as_bytes() {
                    return stream.write_all(b"unexpected startup order").await;
                }
                stream.write_all(format!("\r\n{reply}").as_bytes()).await?;
            }
            // Keep the interactive channel open while sftp uses its master.
            let mut line = vec![];
            stream.read_until(b'\r', &mut line).await?;
            Ok(())
        });
        Ok(())
    }

    async fn exec_request(
        &mut self,
        id: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Error> {
        // A fixed metrics fixture only. Never execute a requested command.
        if data != format!("{}\necho fixture", crate::monitor::METRICS).as_bytes() {
            return session.channel_failure(id);
        }
        session.channel_success(id)?;
        session.data(
            id,
            "CPU 25% 内存 50% 磁盘 / 20% fixture\n".as_bytes().to_vec(),
        )?;
        session.exit_status_request(id, 0)?;
        session.eof(id)?;
        session.close(id)
    }

    async fn subsystem_request(
        &mut self,
        id: ChannelId,
        name: &str,
        session: &mut Session,
    ) -> Result<(), Error> {
        let Some(channel) = self.channels.remove(&id).filter(|_| name == "sftp") else {
            return session.channel_failure(id);
        };
        session.channel_success(id)?;
        russh_sftp::server::run(
            channel.into_stream(),
            subsystem::Files::new(self.remote.clone()),
        )
        .await;
        Ok(())
    }

    async fn channel_eof(&mut self, id: ChannelId, session: &mut Session) -> Result<(), Error> {
        session.exit_status_request(id, 0)?;
        session.close(id)
    }
}
