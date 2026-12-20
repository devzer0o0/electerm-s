"""Launch the built macOS app twice in a throwaway workspace without Keychain."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time

APP = Path(__file__).resolve().parent.parent / "dist/Electerm S.app"
EXE = APP / "Contents/MacOS/electerm-s"
PROBE = r"""
[[ -o login && -o interactive ]] || return 1
stty raw -echo
printf '\033[4;7H\033[6n'
reported=$(dd bs=1 count=6 2>/dev/null)
stty sane
[[ "$reported" == "$(printf '\033[4;7R')" ]] && printf 'ok' > "$ZDOTDIR/reply"
"""


def launch(root, env):
    reply = root / "reply"
    reply.unlink(missing_ok=True)
    with subprocess.Popen([EXE], cwd=root, env=env, stdout=subprocess.DEVNULL) as app:
        try:
            for _ in range(200):
                if app.poll() is not None:
                    raise RuntimeError("app exited before answering the PTY")
                if reply.is_file() and reply.read_text() == "ok":
                    break
                time.sleep(0.05)
            else:
                raise TimeoutError("no terminal cursor reply")
            probe = subprocess.run(
                [EXE, "--check-electerm"], cwd=root, env=env,
                input=b"{}", capture_output=True, timeout=6,
            )
            assert probe.returncode != 0 and "独占" in probe.stderr.decode()
            assert app.poll() is None
        finally:
            if app.poll() is None:
                app.terminate()
                try:
                    app.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    app.kill()
                    raise


def check():
    subprocess.run(["/usr/bin/codesign", "--verify", "--deep", "--strict", APP], check=True)
    with tempfile.TemporaryDirectory(dir="/tmp", prefix="et-native-") as wd:
        root = Path(wd)
        env = {k: os.environ[k] for k in ("LANG", "USER", "LOGNAME", "TMPDIR",
                                         "__CF_USER_TEXT_ENCODING") if k in os.environ}
        env.update(HOME=wd, ZDOTDIR=wd, ELECTERM_S_DATA_DIR=wd, SHELL="/bin/zsh",
                   PATH="/usr/bin:/bin:/usr/sbin:/sbin")
        (root / ".zshrc").write_text(PROBE)
        workspace = root / "workspace.json"
        workspace.write_text(json.dumps({
            "config": {"initDefaultTabOnStart": True, "execMac": "/bin/zsh",
                       "startDirectoryLocal": wd},
            "bookmarks": [{"id": "test-native", "title": "Isolated",
                           "host": "192.0.2.1", "username": "demo", "group": "Smoke"}],
            "groups": ["Smoke"],
        }))
        for turn in (1, 2):
            launch(root, env)
            assert json.loads(workspace.read_text())["bookmarks"][0]["id"] == "test-native"
            print(f"Launch {turn}: interactive zsh, cursor response, workspace lock and bookmark OK")


if __name__ == "__main__":
    check()
