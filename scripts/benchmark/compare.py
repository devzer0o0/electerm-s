"""Compare two trusted macOS app bundles in isolated zsh workspaces.

Output consists only of measurements and app versions. One warmup per client
precedes the six alternating measured rounds. See docs/PERFORMANCE.md.
"""
import argparse
import csv
import os
from pathlib import Path
import plistlib
import signal
import subprocess as sp
import sys
import tempfile
import time

PROBE = Path(__file__).with_name("probe.zsh")
PAYLOAD = (b"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ\r\n" * 8192)[:-1] + b"!"
COLUMNS = ("round", "order", "client", "version", "zsh_ms", "ready_ms", "burst_1_ms",
           "burst_2_ms", "burst_3_ms", "rss_mib", "processes", "rows", "columns", "bundle_kib")


def bundle(path, expected):
    info = plistlib.loads((path / "Contents/Info.plist").read_bytes())
    if info.get("CFBundleIdentifier") != expected:
        raise ValueError(f"Expected {expected}")
    executable = path / "Contents/MacOS" / info["CFBundleExecutable"]
    size = int(sp.check_output(["du", "-sk", path]).split()[0])
    return executable, info["CFBundleShortVersionString"], size


def process_tree(pid):
    rows = sp.check_output(["ps", "-axo", "pid=,ppid=,rss="], text=True).splitlines()
    entries = {p: (parent, rss) for p, parent, rss in (map(int, row.split()) for row in rows)}
    tree = {pid}
    while True:
        children = {p for p, (parent, _) in entries.items() if parent in tree} - tree
        if not children:
            return round(sum(entries[p][1] for p in tree) / 1024, 2), len(tree)
        tree.update(children)


def wait_for(proc, folder, flag, timeout=18):
    deadline = time.monotonic() + timeout
    event = folder / "events"
    while time.monotonic() < deadline:
        lines = event.read_text().splitlines() if event.exists() else []
        if any(line.startswith(flag) for line in lines):
            return lines
        if proc.poll() is not None or any("error" in line for line in lines):
            break
        time.sleep(0.02)
    raise RuntimeError(f"Could not confirm {flag.strip()} in the test terminal")


def run(client, folder, executable):
    folder.mkdir(exist_ok=True)
    (folder / "tmp").mkdir(exist_ok=True)
    (folder / ".zshenv").write_bytes(PROBE.read_bytes())
    (folder / "payload").write_bytes(PAYLOAD)
    for filename in ("go", "events"):
        (folder / filename).unlink(missing_ok=True)
    env = dict(HOME=str(folder), ZDOTDIR=str(folder), BENCHMARK_DIR=str(folder),
               CFFIXED_USER_HOME=str(folder), SHELL="/bin/zsh", DATA_PATH=str(folder / "legacy"),
               ELECTERM_S_DATA_DIR=str(folder / "native"), TMPDIR=str(folder / "tmp") + "/",
               PATH="/usr/bin:/bin:/usr/sbin:/sbin", LANG="en_US.UTF-8",
               USER=os.environ["USER"], LOGNAME=os.environ["USER"])
    command = [executable]
    if client == "electron":
        command += ["--use-mock-keychain", "--user-data-dir=" + str(folder / "chrome")]

    with (folder / "log").open("wb") as log:
        start = time.time()
        proc = sp.Popen(command, env=env, stdout=log, stderr=log, stdin=sp.DEVNULL,
                        cwd=folder, start_new_session=True)
        try:
            wait_for(proc, folder, "ready ")
            time.sleep(2)
            rss, n = process_tree(proc.pid)
            (folder / "go").touch()
            lines = wait_for(proc, folder, "done", 30)

            def values(tag):
                return [float(line.split()[1]) for line in lines if line.startswith(tag + " ")]

            shell, ready = values("shell"), values("ready")
            pings, bursts = values("ping"), values("burst")
            rows, columns = map(int, lines[3].split())
            if (len(shell) != 1 or len(ready) != 1 or not start <= shell[0] <= ready[0]
                    or len(pings) != 11 or len(bursts) != 3 or min(pings + bursts) <= 0
                    or "error" in " ".join(lines) or rows <= 7 or columns < 64):
                raise RuntimeError("Invalid terminal response or dimensions")
            return [round((shell[0] - start) * 1000, 3), round((ready[0] - start) * 1000, 3),
                    *(f"{ms:.6f}" for ms in bursts), rss, n, rows, columns]
        finally:
            # Each test process starts a private session. Leave all other copies alone.
            if proc.poll() is None:
                try:
                    os.killpg(proc.pid, signal.SIGTERM)
                    proc.wait(timeout=5)
                except ProcessLookupError:
                    pass
                except sp.TimeoutExpired:
                    proc.kill()
                    proc.wait()
            time.sleep(0.65)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--electron", type=Path, required=True)
    parser.add_argument("--native", type=Path, required=True)
    parser.add_argument("--rounds", type=int, default=6)
    args = parser.parse_args()
    if args.rounds < 1:
        parser.error("Use at least one measured round")
    clients = {
        "electron": bundle(args.electron.resolve(), "org.electerm.electerm"),
        "native": bundle(args.native.resolve(), "org.electerm.s.native"),
    }
    output = csv.writer(sys.stdout, lineterminator="\n")
    output.writerow(COLUMNS)
    with tempfile.TemporaryDirectory(prefix="et-perf-", dir="/tmp") as tmp:
        for trial in range(args.rounds + 1):
            order = list(clients) if trial % 2 == 0 else list(reversed(clients))
            for index, name in enumerate(order, 1):
                exe, version, size = clients[name]
                result = run(name, Path(tmp) / name, exe)
                if trial:
                    output.writerow([trial, index, name, version, *result, size])
                    sys.stdout.flush()


if __name__ == "__main__":
    main()
