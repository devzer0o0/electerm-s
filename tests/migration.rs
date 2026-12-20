//! Check the signed application's stable import interface, independent of
//! the retired SQLite adapter. Only synthetic data enters the pipe.
mod common;
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

fn run(dir: &Path, mode: &str, data: &Value, success: bool) -> Value {
    let app = std::env::var_os("ELECTERM_S_TEST_APP")
        .map(PathBuf::from)
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_electerm-s").into());
    let output = common::run(&app, dir, &[mode], Some(data));
    for bytes in [&output.stdout, &output.stderr] {
        assert!(!String::from_utf8_lossy(bytes).contains("fixture-only"));
    }
    assert!(output.status.code().is_some());
    assert_eq!(
        output.status.success(),
        success,
        "{mode}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    if success {
        serde_json::from_slice(&output.stdout).unwrap()
    } else {
        Value::Null
    }
}

#[test]
fn preflight_import_repeat_and_stage() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let workspace = path.join("workspace.json");
    let pending = path.join("workspace.pending.json");
    let ssh = json!({"type":"ssh","host":"ssh.example","username":"demo","group":"First"});
    let ftp = json!({"type":"ftp","host":"ftp.example","username":"ftp-user","group":"Second","secure":true,"port":21});
    let mut data = json!({
        "groups":["Second","First"], "config":{"fontSize":17},
        "bookmarks":[{"tab":ftp},{"tab":ssh}], "history":[{"tab":ssh, "count":7}], "commands":[]
    });
    let preflight = run(path, "--check-electerm", &data, true);
    assert_eq!(preflight["applied"], false);
    assert!(!workspace.exists());
    run(path, "--stage-electerm", &data, false);
    assert_eq!(run(path, "--import-electerm", &data, true)["settings"], 1);
    let saved = fs::read(&workspace).unwrap();
    let state: Value = serde_json::from_slice(&saved).unwrap();
    assert_eq!(state["groups"], data["groups"]);
    assert_eq!(state["bookmarks"][0]["host"], "ftp.example");
    assert_eq!(state["bookmarks"][0]["secure"], true);
    assert_eq!(state["bookmarks"][1]["host"], "ssh.example");
    assert_eq!(state["history"][0]["count"], 7);
    assert_eq!(state["config"]["fontSize"].as_f64(), Some(17.0));
    assert_eq!(
        workspace.metadata().unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(run(path, "--stage-electerm", &data, true)["bookmarks"], 2);
    let staged = fs::read(&pending).unwrap();
    let staged_db: Value = serde_json::from_slice(&staged).unwrap();
    assert_ne!(staged_db["bookmarks"][0]["id"], state["bookmarks"][0]["id"]);
    run(path, "--stage-electerm", &data, false);
    assert_eq!(staged, fs::read(&pending).unwrap());
    assert_eq!(saved, fs::read(&workspace).unwrap());
    data["config"]["fontSize"] = json!(22);
    assert_eq!(run(path, "--import-electerm", &data, true)["settings"], 0);
    assert_eq!(saved, fs::read(&workspace).unwrap());

    data["bookmarks"] = json!([{
        "tab":{"host":"new.example","username":"demo","group":"First"},
        "password":"fixture-only",
        "steps":[{"type":"command","delay":500,"script":"fixture-only"},
                 {"type":"expect","prompt":"Demo:","response":"fixture-only"}]
    }]);
    let summary = run(path, "--check-electerm", &data, true);
    assert_eq!(summary["credentials"], 1);
    assert_eq!(summary["boundScripts"], 1);
    run(path, "--import-electerm", &data, false);
    assert_eq!(saved, fs::read(&workspace).unwrap());
}
