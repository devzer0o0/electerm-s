use super::*;
use alacritty_terminal::{
    index::{Column, Line, Point},
    term::cell::Flags,
    vte::ansi::{Color, NamedColor},
};
use std::{
    thread,
    time::{Duration, Instant},
};

fn wait(mut predicate: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !predicate() {
        assert!(Instant::now() < deadline, "PTY operation timed out");
        thread::sleep(Duration::from_millis(10));
    }
}

fn shell(script: &str) -> Terminal {
    spawn(
        "/bin/sh".into(),
        vec!["-c".into(), script.to_owned()],
        Some(std::env::temp_dir()),
        HashMap::new(),
        Arc::new(|| {}),
    )
    .unwrap()
}

#[test]
fn pty_echo_ime_resize_and_exit() {
    let mut t = shell(
        r#"test -t 0 && test -t 1 || exit 1
        stty -echo
        printf 'ready\n'
        read -r line
        printf 'received:%s\n' "$line"
        stty size"#,
    );
    wait(|| t.screen_text().contains("ready"));
    assert!(t.poll());
    t.resize(640., 240., 16.);
    t.ime(&rune::Ime::Preedit("zhong".into(), None, vec![]));
    assert_eq!(t.preedit, "zhong");
    t.ime(&rune::Ime::Commit("中文".into()));
    assert!(t.preedit.is_empty());
    t.send(b"\r".to_vec());
    wait(|| t.exited());
    let screen = t.screen_text();
    assert!(screen.contains("received:中文"), "{screen}");
    assert!(screen.contains("12 64"), "{screen}");
}

#[test]
fn vt_color_width_and_alt_screen() {
    let t = shell("printf '\\033[31m中\\033[0mX\\033[?1049halternate\\033[?1049l'");
    wait(|| t.exited());
    let term = t.grid.lock();
    let grid = term.grid();
    let cell = &grid[Point::new(Line(0), Column(0))];
    assert_eq!(cell.fg, Color::Named(NamedColor::Red));
    assert!(cell.flags.contains(Flags::WIDE_CHAR));
    assert_eq!(grid[Point::new(Line(0), Column(2))].c, 'X');
    assert_eq!(term.renderable_content().cursor.point.column, Column(3));
}

#[test]
fn closing_tab_reaps_live_child() {
    let t = shell("printf 'pid=%d' $$; read line");
    wait(|| t.screen_text().contains("pid="));
    let pid = t
        .screen_text()
        .trim()
        .strip_prefix("pid=")
        .unwrap()
        .parse::<i32>()
        .unwrap();
    drop(t);
    // Signal 0 only probes the existence of our own child.
    wait(|| unsafe {libc::kill(pid, 0)} < 0 && std::io::Error::last_os_error().raw_os_error()==Some(libc::ESRCH));
}

#[test]
fn scrollback_selection_and_input_follow_the_viewport() {
    let lines = (0..36)
        .map(|n| format!("row {n:02}"))
        .collect::<Vec<_>>()
        .join("\r\n");
    let mut t = Terminal::fixture(&lines);
    assert!(t.screen_text().starts_with("row 12"));
    t.wheel(rune::WheelEvent::new(0., 80.));
    assert!(t.screen_text().starts_with("row 08"));
    let mut tx = Tx::default();
    t.key(&rune::Key::Command('a').into(), &mut tx);
    let selected = t.grid.lock().selection_to_string().unwrap();
    assert!(selected.starts_with("row 00") && selected.ends_with("row 35"));
    t.key(&rune::Key::Command('c').into(), &mut tx);
    assert!(tx.has_pending_copy());
    t.key(&rune::Key::Text("x".into()).into(), &mut tx);
    assert!(t.grid.lock().selection.is_none());
    assert!(t.screen_text().starts_with("row 12"));
}

#[test]
fn configured_shell_environment_and_cursor_style() {
    let config = Preferences {
        terminal_type: "xterm".into(),
        cursor_style: "bar".into(),
        ..Default::default()
    };
    let t = spawn_with_config(
        "/bin/sh".into(),
        vec!["-c".into(), r#"printf '%s-%s' "$TERM" "$COLORTERM""#.into()],
        Some(std::env::temp_dir()),
        HashMap::new(),
        Arc::new(|| {}),
        &config,
    )
    .unwrap();
    wait(|| t.exited());
    assert_eq!(t.screen_text().trim(), "xterm-truecolor");
    assert_eq!(t.grid.lock().cursor_style().shape, CursorShape::Beam);
}

#[test]
fn cursor_position_reply_reaches_the_pty_without_waiting_for_ui_poll() {
    let t = shell(
        r#"stty raw -echo
        printf '\033[4;7H\033[6n'
        reported=$(dd bs=1 count=6 2>/dev/null)
        if [ "$reported" = "$(printf '\033[4;7R')" ]; then printf 'reply-ok'; fi"#,
    );
    wait(|| t.exited());
    assert!(t.screen_text().contains("reply-ok"));
}

#[cfg(target_os = "macos")]
#[test]
fn isolated_login_shell_accepts_commands_and_exits() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().to_string_lossy().into_owned();
    let mut t = spawn(
        "/bin/zsh".into(),
        vec!["-ldfi".into()],
        Some(dir.path().to_owned()),
        HashMap::from([
            ("HOME".to_owned(), home.clone()),
            ("ZDOTDIR".to_owned(), home),
            ("PS1".to_owned(), "ready> ".to_owned()),
        ]),
        Arc::new(|| {}),
    )
    .unwrap();
    wait(|| t.screen_text().contains("ready>"));
    let mut tx = Tx::default();
    let input = r#"[[ -o login && -o interactive ]] && printf 'is-%s\n' login; exit"#;
    assert!(t.key(&rune::Key::Text(input.to_owned()).into(), &mut tx));
    assert!(t.key(&rune::Key::Enter.into(), &mut tx));
    wait(|| t.exited());
    assert!(t.screen_text().contains("is-login"));
}

#[test]
fn gb18030_pty_split_sequences_and_input() {
    let profile = crate::model::Options {
        encoding: "gb18030".into(),
        ..Default::default()
    };
    let t = start(
        "/bin/sh".into(),
        vec![
            "-c".into(),
            r#"stty -echo
printf '\326'
sleep .05
printf '\320\316\304\n'
read -r line
printf '%s' "$line" | od -A n -t x1"#
                .into(),
        ],
        None,
        HashMap::new(),
        Arc::new(|| {}),
        &profile,
    )
    .unwrap();
    wait(|| t.screen_text().contains("中文"));
    t.send("中文\r".as_bytes().to_vec());
    wait(|| t.exited());
    assert!(
        t.screen_text()
            .split_whitespace()
            .collect::<Vec<_>>()
            .ends_with(&["d6", "d0", "ce", "c4"]),
        "{}",
        t.screen_text()
    );
}

#[test]
fn opt_in_osc1337_preview() {
    use base64::Engine;
    let tmp = tempfile::tempdir().unwrap();
    let data = base64::engine::general_purpose::STANDARD
        .encode(include_bytes!("../../assets/electerm.png"));
    std::fs::write(tmp.path().join("png"), data).unwrap();
    let t = start(
        "/bin/sh".into(),
        vec![
            "-c".into(),
            r#"printf '\033]1337;File=inline=1:'; cat png; printf '\007'"#.into(),
        ],
        Some(tmp.path().to_owned()),
        HashMap::new(),
        Arc::new(|| {}),
        &crate::model::Options {
            images: true,
            ..Default::default()
        },
    )
    .unwrap();
    wait(|| t.exited());
    assert!(t.image().is_some());
    t.clear_image();
    assert!(t.image().is_none());
}
