use std::{
    path::Path,
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};

// Each invocation is a new application process. Never use the real workspace
// or allow a failed devtools invocation to leave a window running.
pub fn run(app: &Path, dir: &Path, args: &[&str], input: Option<&serde_json::Value>) -> Output {
    let mut child = Command::new(app)
        .args(args)
        .env("ELECTERM_S_DATA_DIR", dir)
        .env_remove("ELECTERM_S_ASKPASS_SOCKET")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let pipe = child.stdin.take().unwrap();
    if let Some(value) = input {
        serde_json::to_writer(&pipe, value).unwrap();
    }
    drop(pipe);
    let start = Instant::now();
    while child.try_wait().unwrap().is_none() {
        if start.elapsed() > Duration::from_secs(15) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("timeout running {args:?}");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    child.wait_with_output().unwrap()
}
