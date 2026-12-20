mod peer;
mod subsystem;
use crate::terminal;
pub(crate) use peer::Peer;
use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
    sync::Arc,
    thread::sleep,
    time::{Duration, Instant},
};

#[test]
#[ignore = "requires the built native SSH_ASKPASS executable"]
fn shell_and_file_channel_share_a_single_ssh_login() {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let server = Peer::start(dir.path());
    let b = &server.bookmark;
    let launch = server.launch();
    let term = terminal::spawn(
        launch.program.clone(),
        launch.args.clone(),
        None,
        launch.env.clone(),
        Arc::new(|| {}),
    )
    .unwrap();
    let wait = |needle: &str| {
        let deadline = Instant::now() + Duration::from_secs(7);
        while !term.screen_text().contains(needle) {
            assert!(
                !term.exited() && Instant::now() < deadline,
                "expected {needle}, got {}",
                term.screen_text().trim()
            );
            sleep(Duration::from_millis(30));
        }
    };
    wait("native-shell-ready");
    // Use the same authenticated terminal and startup queue as the GUI.
    use crate::login::{Queue, Step};
    let mut after = b.clone();
    after.remote_dir = "/tmp/path with spaces".into();
    let steps = vec![
        Step::Command {
            delay: 100,
            script: "start-interaction".into(),
        },
        Step::Expect {
            prompt: "First prompt:".into(),
            response: "one".into(),
        },
        Step::Expect {
            prompt: "Second prompt:".into(),
            response: "two".into(),
        },
        Step::Command {
            delay: 50,
            script: "after-expect".into(),
        },
    ];
    let mut queue = Queue::new(&after, steps).unwrap().unwrap();
    let start = Instant::now();
    while !queue
        .poll(
            &term,
            launch.socket.as_deref(),
            start.elapsed().as_secs_f64(),
        )
        .unwrap()
    {
        assert!(
            start.elapsed().as_secs() < 7,
            "login steps did not finish: {}",
            term.screen_text()
        );
        sleep(Duration::from_millis(20));
    }
    wait("scripts-complete");
    term.send(b"native-check\r".to_vec());
    wait("echoed native-check");
    let mut watch = b.clone();
    watch.options.watcher = "echo fixture".into();
    let cmd = crate::monitor::command(&watch, launch.socket.as_deref().unwrap());
    assert_eq!(
        crate::monitor::measure(cmd),
        "CPU 25% 内存 50% 磁盘 / 20% fixture"
    );
    let mut client = Command::new("/usr/bin/sftp")
        .args([
            "-q",
            "-F",
            &b.ssh_config,
            "-o",
            "BatchMode=yes",
            "-o",
            &format!("ControlPath={}", launch.socket.as_ref().unwrap().display()),
            "-P",
            &b.port.to_string(),
            "-b",
            "-",
            "demo@127.0.0.1",
        ])
        .current_dir(dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    client
        .stdin
        .take()
        .unwrap()
        .write_all(b"get /proof.txt copied.txt\nbye\n")
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(8);
    while client.try_wait().unwrap().is_none() {
        if Instant::now() >= deadline {
            let _ = client.kill();
            let _ = client.wait();
            panic!("SFTP did not close the batch channel");
        }
        sleep(Duration::from_millis(20));
    }
    let output = client.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("copied.txt")).unwrap(),
        "electerm-native-sftp\n"
    );
    assert_eq!(server.connections(), 1);
}
