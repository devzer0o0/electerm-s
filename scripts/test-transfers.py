"""Exercise the signed transfer helpers with a local PTY and isolated HOME."""
import fcntl
import os
from pathlib import Path
import pty
import select
import struct
import subprocess
import tempfile
import termios
import time
import signal

BASE = Path(__file__).resolve().parent.parent
HELPERS = BASE / 'dist/Electerm S.app/Contents/Helpers'
TSZ = BASE / 'temp/transfer-tools/trzsz-go/1.2.1/bin/tsz'


def transfer(program, drag=False):
    with tempfile.TemporaryDirectory(prefix='et-transfer-') as home:
        folder = Path(home)
        dest = folder / "inbox"
        dest.mkdir()
        (folder / ".trzsz.conf").write_text(f"DefaultDownloadPath = {dest}\n")
        source = folder / "test.bin"
        payload = bytes(range(256)) * 512
        source.write_bytes(payload)
        master, slave = pty.openpty()
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 25, 110, 0, 0))
        env = dict(HOME=home, PATH=f'{HELPERS}:/usr/bin:/bin', TERM='xterm-256color', LANG='en_US.UTF-8')
        cmd = [HELPERS / "trzsz", "--zmodem", "--dragfile", program, str(source)]
        if drag:
            env["PATH"] = str(TSZ.parent) + ":" + env["PATH"]
            cmd = cmd[:3] + ["/bin/sh", "-i"]
        p = subprocess.Popen(cmd, stdin=slave, stdout=slave, stderr=slave, cwd=dest if drag else home, env=env, start_new_session=True)
        os.close(slave)
        output = bytearray()
        try:
            if drag:
                time.sleep(.4)
                os.write(master, f"'{source}' ".encode())
            exiting = False
            deadline = time.monotonic() + 16
            while time.monotonic() < deadline:
                if select.select([master], [], [], .1)[0]:
                    try:
                        data = os.read(master, 16384)
                    except OSError:
                        break
                    if not data:
                        break
                    output.extend(data)
                if drag and not exiting and (dest / source.name).exists() and (dest / source.name).read_bytes() == payload:
                    time.sleep(.5)
                    os.write(master, b'exit\r')
                    exiting = True
                if p.poll() is not None:
                    break
            assert p.poll() == 0 or p.wait(2) == 0, repr(output[-400:])
            target = dest / source.name
            assert target.is_file() and target.read_bytes() == payload, repr(output[-400:])
            print(program.name, "verified", len(payload), "bytes")
        except Exception:
            print(repr(output[-480:]))
            raise
        finally:
            if p.poll() is None:
                os.killpg(p.pid, signal.SIGKILL)
                p.wait()
            os.close(master)


if __name__ == '__main__':
    transfer(TSZ.parent / "trz", drag=True)
    for tool in [TSZ, HELPERS / 'sz']:
        transfer(tool)
