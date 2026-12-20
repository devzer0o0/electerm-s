use super::{backend::Remote, *};
use std::{
    fs::{self, File},
    time::{Duration, Instant},
};

pub(super) fn wait(f: &mut Files) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while f.panes.iter().any(|p| p.busy) {
        assert!(Instant::now() < deadline, "worker timed out");
        std::thread::sleep(Duration::from_millis(10));
        f.poll();
    }
    for p in &f.panes {
        assert!(!p.error, "{} {}", p.title, p.status);
    }
}

#[test]
fn local_worker_handles_history_conflicts_and_invalid_names() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir
        .path()
        .canonicalize()
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    let mut f = open(
        Bookmark {
            local_dir: root.clone(),
            ..Bookmark::local()
        },
        String::new(),
        None,
        HashMap::new(),
        Arc::new(|| {}),
    );
    let config = crate::preferences::Config::default();
    f.configure(&config);
    assert_eq!(f.panes[0].hidden, config.show_hidden_files_on_sftp_start);
    assert_eq!(f.unit, config.sftp_file_size_unit);
    wait(&mut f);
    for action in [
        Action::Create("before".into()),
        Action::Mkdir("folder".into()),
    ] {
        f.request(0, root.clone(), action);
        wait(&mut f);
    }
    assert_eq!(f.panes[0].entries[0].name, "folder");
    let file = f.panes[0].entries[1].clone();
    for name in ["", "..", ".", "../cross", "a/b", "line\nbreak", "x\0"] {
        assert!(backend::validate_name(name).is_err());
    }
    f.request(0, root.clone(), Action::Rename(file, "after".into()));
    wait(&mut f);
    assert!(dir.path().join("after").is_file());
    f.enter(0, "folder");
    wait(&mut f);
    assert_eq!(f.panes[0].history, std::slice::from_ref(&root));
    f.enter(0, "..");
    wait(&mut f);
    assert_eq!(f.panes[0].path, root);
    let file = f.panes[0].entries[1].clone();
    fs::write(dir.path().join("target"), "keep").unwrap();
    f.request(
        0,
        root.clone(),
        Action::Rename(file.clone(), "target".into()),
    );
    f.panes[0].apply(f.results.recv_timeout(Duration::from_secs(2)).unwrap());
    assert!(f.panes[0].error);
    assert_eq!(fs::read(dir.path().join("target")).unwrap(), b"keep");
    fs::write(dir.path().join("after"), "concurrent change").unwrap();
    f.request(0, root.clone(), Action::Remove(file));
    f.panes[0].apply(f.results.recv_timeout(Duration::from_secs(2)).unwrap());
    assert!(f.panes[0].error);
    assert_eq!(
        fs::read(dir.path().join("after")).unwrap(),
        b"concurrent change"
    );
    f.request(0, root.clone(), Action::Read);
    wait(&mut f);
    let file = f.panes[0]
        .entries
        .iter()
        .find(|e| e.name == "after")
        .unwrap()
        .clone();
    f.request(0, root, Action::Remove(file));
    wait(&mut f);
    assert!(!dir.path().join("after").exists());
}

fn sample() -> Vec<u8> {
    (0..174_981).map(|i| (i % 251) as u8).collect()
}

pub(super) fn remote_round_trip(server: &mut dyn Remote) {
    let home = server.home().unwrap();
    let folder = backend::join(&home, "中文 [space] # test");
    server.mkdir(&folder).unwrap();
    let name = "q ? % # '双引号\".txt";
    let path = backend::join(&folder, name);
    let bytes = sample();
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("source");
    fs::write(&src, &bytes).unwrap();
    server
        .put(&path, File::open(&src).unwrap(), bytes.len() as u64)
        .unwrap();
    let listing = server.list(&folder).unwrap();
    assert_eq!(listing.entries.len(), 1);
    assert_eq!(listing.entries[0].name, name);
    assert_eq!(listing.entries[0].size, bytes.len() as u64);
    assert_eq!(listing.entries[0].kind, Kind::File);
    assert!(server.put(&path, tempfile::tempfile().unwrap(), 0).is_err());
    let target = dir.path().join("download");
    server
        .get(
            &path,
            &File::create_new(&target).unwrap(),
            bytes.len() as u64,
        )
        .unwrap();
    assert_eq!(fs::read(&target).unwrap(), bytes);
    let renamed = backend::join(&folder, "renamed");
    server.rename(&path, &renamed).unwrap();
    server.remove(&renamed, false).unwrap();
    assert!(server.list(&folder).unwrap().entries.is_empty());
    server.remove(&folder, true).unwrap();
}

#[test]
#[ignore = "requires the built native SSH_ASKPASS executable"]
fn native_ssh_subsystem_connections() {
    use std::process::{Child, Command, Stdio};
    struct Process(Child);
    impl Drop for Process {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let server = crate::loopback::Peer::start(dir.path());
    let b = &server.bookmark;
    let launch = server.launch();
    let mut master = Process(
        Command::new(&launch.program)
            .args(["-N", "-T"])
            .args(&launch.args)
            .envs(&launch.env)
            .stdin(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(8);
    while !launch.socket.as_ref().unwrap().exists() {
        assert!(Instant::now() < deadline && master.0.try_wait().unwrap().is_none());
        std::thread::sleep(Duration::from_millis(30));
    }
    check_loopback(
        b.clone(),
        launch.socket.clone(),
        launch.env.clone(),
        dir.path(),
    );
    assert_eq!(server.connections(), 1);
    drop(master);
    let mut independent =
        sftp::Sftp::connect(b, &server.password, None, &launch.env, Arc::default()).unwrap();
    assert_eq!(independent.list("/").unwrap().entries.len(), 2);
    assert_eq!(server.connections(), 2);
}

#[cfg(feature = "snapshots")]
#[test]
fn files_native_layout() {
    use rune::{Cx, El, Env, Runtime};
    // A subprocess keeps the app store isolated without mutating the test
    // harness environment while other tests are running on different threads.
    if std::env::var_os("ELECTERM_S_FILES_LAYOUT_TEST").is_none() {
        let root = tempfile::tempdir().unwrap();
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "files::tests::files_native_layout"])
            .env("ELECTERM_S_FILES_LAYOUT_TEST", "1")
            .env("ELECTERM_S_DATA_DIR", root.path())
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{} {}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        return;
    }
    assert!(std::env::var_os("ELECTERM_S_DATA_DIR").is_some());
    fn render(_: &crate::State, _: &mut Cx<crate::State>) -> El {
        rune::col().w_full().h_full().child(view(&preview()))
    }
    for width in [757., 1437.] {
        let mut rt = Runtime::new(crate::State::init(), render, (width, 451.), Env::default());
        rt.frame(0.);
        let elements = rt.elements();
        for side in 0..=1 {
            let key = format!("file-panel-{side}");
            let panel = elements
                .iter()
                .find(|el| el.key.as_deref() == Some(&key))
                .unwrap();
            let [x, y, w, h] = panel.rect;
            assert!(
                (w - width / 2.).abs() < 2. && h > 420.,
                "{width} panel {x} {y} {w} {h}"
            );
            let key = format!("files-{side}-path");
            let path = elements
                .iter()
                .find(|el| el.key.as_deref() == Some(&key))
                .unwrap();
            assert!(path.rect[2] > 130., "path too narrow {:?}", path.rect);
            let key = format!("files-{side}-rows/file-");
            let rows: Vec<_> = elements
                .iter()
                .filter(|el| el.path.contains(&key))
                .collect();
            assert!(rows.len() >= 4, "mounted {} rows", rows.len());
        }
    }
    check_directory_scroll();
}

#[cfg(feature = "snapshots")]
fn check_directory_scroll() {
    use rune::{Env, Runtime, WheelEvent};
    let mut state = crate::State::init();
    state.example_session(true);
    let mut rt = Runtime::new(state, crate::view, (1100., 450.), Env::default());
    rt.frame(0.);
    for side in [1, 0] {
        let key = format!("files-{side}-scroll-1");
        let [x, y, w, h] = rt
            .elements()
            .iter()
            .find(|el| el.key.as_deref() == Some(&key))
            .unwrap()
            .rect;
        let (px, py) = (x + w / 2., y + h / 2.);
        let names = (x + 24.)..px;
        rt.pointer_move(px, py);
        for dy in [-36., -36., 36.] {
            // Start each wheel step at rest, the case that triggered an empty first frame.
            for _ in 0..10 {
                rt.frame(1. / 60.);
            }
            let before = rt.scroll_offset_f64(&key).unwrap().1;
            rt.pointer_move(px, py);
            rt.wheel_event(WheelEvent::new(0., dy).at(px, py));
            rt.frame(1. / 60.);
            let after = rt.scroll_offset_f64(&key).unwrap().1;
            assert!(
                (before - after) * f64::from(dy) > 0.,
                "{key} did not scroll"
            );
            // Layout still contained the rows during the flash. Inspect the actual
            // paint output inside the filename column before advancing another frame.
            assert!(
                rt.instances().iter().any(|i| {
                    let [left, top, ..] = i.rect;
                    names.contains(&left) && (y..y + h).contains(&top)
                }),
                "{key} blank on wheel, offset {after}"
            );
        }
    }
}
