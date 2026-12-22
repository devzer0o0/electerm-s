#![cfg(feature = "snapshots")]
//! Drive the real Rune event loop with deterministic scenes and inspect layout.
mod common;
use serde::Deserialize;
use serde_json::json;
use std::{fs, path::Path};

#[derive(Deserialize)]
struct Tree {
    elements: Vec<Element>,
}
#[derive(Deserialize)]
struct Element {
    key: Option<String>,
    rect: [f64; 4],
}

impl Tree {
    fn rect(&self, key: &str) -> Option<[f64; 4]> {
        self.elements
            .iter()
            .rev()
            .find(|e| e.key.as_deref() == Some(key))
            .map(|e| e.rect)
    }
    fn keys(&self, prefix: &str) -> Vec<&str> {
        self.elements
            .iter()
            .filter_map(|e| e.key.as_deref())
            .filter(|k| k.starts_with(prefix))
            .collect()
    }
    fn expect(&self, keys: &[&str]) {
        for key in keys {
            assert!(self.rect(key).is_some(), "missing {key}");
        }
    }
    fn absent(&self, keys: &[&str]) {
        for key in keys {
            assert!(self.rect(key).is_none(), "unexpected {key}");
        }
    }
}

fn run_scene(id: &str, mut steps: Vec<serde_json::Value>, size: &str) -> String {
    let dir = tempfile::tempdir().unwrap();
    let tree = dir.path().join("tree.json");
    let script = dir.path().join("steps.json");
    let mut args = vec![
        "--scene",
        id,
        "--scale",
        "1",
        "--size",
        size,
        "--tree",
        tree.to_str().unwrap(),
        "--settle",
    ];
    if !steps.is_empty() {
        for (i, step) in steps.iter_mut().enumerate() {
            step["t"] = json!(0.15 + i as f64 * 0.25);
        }
        fs::write(&script, serde_json::to_vec(&steps).unwrap()).unwrap();
        args.extend(["--script", script.to_str().unwrap()]);
    }
    let output = common::run(
        Path::new(env!("CARGO_BIN_EXE_electerm-s")),
        dir.path(),
        &args,
        None,
    );
    assert!(
        output.status.success(),
        "{id} {steps:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    fs::read_to_string(tree).unwrap()
}

fn scene_at(id: &str, taps: &[&str], size: &str) -> Tree {
    let steps = taps
        .iter()
        .map(|key| json!({"type":"tap","key":key}))
        .collect();
    let data = run_scene(id, steps, size);
    assert!(!data.contains("demo-only"));
    let tree: Tree = serde_json::from_str(&data).unwrap();
    assert_eq!(
        tree.keys("sidebar-"),
        [
            "sidebar-menu",
            "sidebar-newBookmark",
            "sidebar-bookmarks",
            "sidebar-setting",
            "sidebar-settingSync"
        ]
    );
    tree.absent(&[
        "layout",
        "quick-connect",
        "quick-input",
        "quick-go",
        "bookmark-copy-quick",
    ]);
    tree
}

fn scene(id: &str, taps: &[&str]) -> Tree {
    scene_at(id, taps, "1480x850")
}

#[test]
fn home_navigation_and_settings() {
    let home = scene("home", &[]);
    home.expect(&["bookmark-panel", "home-history"]);
    home.absent(&["tree-book"]);
    let settings = scene("home", &["sidebar-setting"]);
    assert_eq!(
        settings.keys("tab-"),
        ["tab-书签", "tab-设置", "tab-UI主题"]
    );
    assert_eq!(settings.rect("tab-书签"), Some([93., 55., 28., 46.]));
    settings.expect(&["settings-search"]);
    scene("settings", &["tab-UI主题"]).expect(&["themes-list"]);
    scene("themes", &["tab-书签"]).expect(&["bookmark-host"]);
    scene("home", &["sidebar-bookmarks"]).absent(&["bookmark-panel"]);
    scene("home", &["history"]).expect(&["drawer-history"]);
    scene("settings", &["prefs-code"]).expect(&["setting-list"]);
    scene("settings", &["prefs-thunderbolt"]).expect(&["prefs-key"]);
    scene("home", &["sidebar-settingSync"]).expect(&["prefs-swap"]);
    scene("settings", &["prefs-key"]).expect(&["prefs-key"]);
}

#[test]
fn saved_password_is_hidden_until_requested_and_cleared_on_navigation() {
    let open = ["bookmark-example-0", "bookmark-reveal"];
    let revealed = scene("bookmark", &open);
    revealed.expect(&["bookmark-saved-password"]);
    revealed.absent(&["bookmark-password"]);
    for next in ["bookmark-reveal", "bookmark-example-1", "bookmark-host"] {
        let hidden = scene("bookmark", &[open[0], open[1], next]);
        hidden.expect(&["bookmark-password"]);
        hidden.absent(&["bookmark-saved-password"]);
    }
}

#[test]
fn bookmark_copy_button_and_shortcut_round_trip_through_memory_clipboard() {
    let tap = |key: &str| json!({"type":"tap","key":key});
    let cmd = |name: &str| json!({"type":"key","name":name,"cmd":true});
    for actions in [
        vec![tap("bookmark-copy-password")],
        vec![tap("bookmark-reveal"), cmd("c")],
    ] {
        // Rune's clipboard event installs a separate in-memory clipboard.
        let mut steps = vec![
            json!({"clipboard":{"text":"before"}}),
            tap("bookmark-example-0"),
        ];
        steps.extend(actions);
        steps.extend([tap("bookmark-title"), cmd("a"), cmd("v")]);
        let data = run_scene("bookmark", steps, "1140x820");
        let tree: serde_json::Value = serde_json::from_str(&data).unwrap();
        let title = tree["elements"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["key"] == "bookmark-title")
            .unwrap();
        assert_eq!(title["text"], "demo-only");
        assert_eq!(data.matches("demo-only").count(), 1);
    }
}

#[test]
fn bookmark_protocols_login_steps_and_bounds() {
    let local = scene("bookmark", &["bookmark-local"]);
    local.expect(&["bookmark-script-0"]);
    local.absent(&["bookmark-script-mode-0-true"]);
    let ftp = scene("bookmark", &["bookmark-ftp"]);
    ftp.expect(&["bookmark-toggle-secure"]);
    ftp.absent(&["bookmark-add-script"]);
    let advanced = scene("bookmark", &["bookmark-tab-Advanced"]);
    for field in [
        "term",
        "font_family",
        "font_size",
        "keepalive",
        "toggle-forward",
        "toggle-ignore",
        "toggle-x11",
    ] {
        advanced.expect(&[&format!("bookmark-{field}")]);
    }
    let taps = [
        "bookmark-script-mode-0-true",
        "bookmark-add-script",
        "bookmark-up-script-1",
        "bookmark-remove-script-0",
    ];
    let login = scene_at("bookmark", &taps[..2], "1480x1450");
    login.expect(&[
        "bookmark-prompt-0",
        "bookmark-response-0",
        "bookmark-script-1",
    ]);
    let reordered = scene_at("bookmark", &taps, "1480x1450");
    reordered.expect(&["bookmark-response-0"]);
    reordered.absent(&["bookmark-script-1"]);
    for (width, height) in [(800, 520), (1480, 850)] {
        let [x, y, w, h] = scene_at("bookmark", &[], &format!("{width}x{height}"))
            .rect("bookmark-save")
            .unwrap();
        assert!(x >= 0. && y >= 0. && x + w <= f64::from(width) && y + h <= f64::from(height));
    }
}

#[test]
fn terminal_archive_and_file_panel() {
    scene("terminal", &["sidebar-bookmarks"]).expect(&["bookmark-panel"]);
    scene("terminal", &[]).expect(&["terminal-screen"]);
    scene("terminal", &["archived-commands", "command-order"])
        .expect(&["command-search", "command-list"]);
    scene("terminal", &["archived-commands", "command-scripts"]).expect(&["copy-command-0"]);
    scene("terminal", &["archived-commands", "close-commands"]).absent(&["command-archive"]);
    scene("files", &[]).expect(&["file-browser"]);
    scene("files", &["terminal-tab"]).expect(&["terminal-screen"]);
    scene("terminal", &["close-tab-0"]).expect(&["home"]);
}

#[test]
fn split_search_pin_and_multiselect() {
    let pair = scene("terminal", &["split-side"]);
    pair.expect(&["terminal-screen", "secondary-screen"]);
    let [a, _, w, _] = pair.rect("terminal-screen").unwrap();
    let [b, _, v, _] = pair.rect("secondary-screen").unwrap();
    assert!(w > 200. && v > 200. && (a - b).abs() > w.min(v));
    scene("terminal", &["split-side", "split-side"]).absent(&["secondary-screen"]);
    scene("terminal", &["split-stack", "term-search"]).expect(&[
        "term-query",
        "term-up",
        "term-down",
        "secondary-screen",
    ]);
    scene("terminal", &["term-search", "term-close"]).absent(&["term-query"]);
    scene("terminal", &["sidebar-bookmarks", "pin-panel"])
        .expect(&["bookmark-panel", "terminal-screen"]);
    scene("bookmark", &["multi-bookmarks", "bookmark-example-0"]).expect(&[
        "selected-export",
        "selected-delete",
        "selected-move",
    ]);
    scene("bookmark", &["new-child"]).expect(&["group-input", "group-color", "group-symbol"]);
    scene("files", &[]).expect(&["files-1-compare", "files-1-editor", "files-0-select"]);
}
