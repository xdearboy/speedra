"""Offline native executable smoke tests (Python 3 on Linux/macOS)."""

import errno
import fcntl
import json
import os
import pty
import select
import signal
import struct
import subprocess
import tempfile
import termios
import time
from pathlib import Path


os.chdir(Path(__file__).resolve().parent)
command = ["./speedra-blood", "--fixture", "fixtures/offline.json"]


def run(*args):
    return subprocess.run(["./speedra-blood", *args], capture_output=True, timeout=5)


def drain_output(fd):
    """Drain all currently available PTY bytes, including terminal cleanup."""
    out = bytearray()
    while True:
        try:
            chunk = os.read(fd, 65536)
        except BlockingIOError:
            break
        except OSError as exc:
            if exc.errno == errno.EIO:  # Linux PTY master after child exit
                break
            raise
        if not chunk:  # EOF on macOS
            break
        out.extend(chunk)
    return bytes(out)


def check_terminal(key):
    pid, fd = pty.fork()
    if pid == 0:
        os.environ["TERM"] = "xterm-256color"
        os.execv(command[0], command)
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 80, 0, 0))
    os.set_blocking(fd, False)
    out = b""
    sent = False
    status = None
    try:
        deadline = time.monotonic() + 8
        while time.monotonic() < deadline:
            if select.select([fd], [], [], 0.1)[0]:
                out += drain_output(fd)
            if not sent and b"OFFLINE FIXTURE" in out:
                os.write(fd, key)
                sent = True
            waited, result = os.waitpid(pid, os.WNOHANG)
            if waited:
                status = result
                # The child can exit between select() and waitpid(); its final
                # restoration sequence is still queued in the PTY.
                out += drain_output(fd)
                break
        assert sent, "fixture screen not rendered"
        assert status == 0, f"TUI exit status: {status}"
        assert b"\x1b[?1049l" in out, "alternate screen not restored"
    finally:
        if status is None:
            os.kill(pid, signal.SIGKILL)
            os.waitpid(pid, 0)
        os.close(fd)


assert run("--version").returncode == 0
assert run("--help").returncode == 0
plain = run(*command[1:], "--plain")
assert plain.returncode == 0
assert b"118.00 Mbps" in plain.stdout and b"12.75 ms" in plain.stdout
assert run(*command[1:]).returncode != 0, "non-TTY should be rejected"
assert run("--unknown").returncode != 0
with tempfile.TemporaryDirectory() as tmp:
    invalid = Path(tmp) / "bad.json"
    invalid.write_bytes(b"{")
    assert run("--fixture", str(invalid), "--plain").returncode != 0
    malformed_interval = json.loads(Path("fixtures/offline.json").read_text())
    malformed_interval["intervals"].insert(1, {})
    invalid.write_text(json.dumps(malformed_interval))
    assert run("--fixture", str(invalid), "--plain").returncode != 0
    invalid.write_bytes(b"\xff")
    assert run("--fixture", str(invalid), "--plain").returncode != 0
    invalid.write_bytes(b"0" * (4 * 1024 * 1024 + 1))
    assert run("--fixture", str(invalid), "--plain").returncode != 0
check_terminal(b"q")
check_terminal(b"\x03")
print("Offline CLI and interactive PTY smoke passed.")
