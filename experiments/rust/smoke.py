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
binary = "./target/release/speedra-rust"
command = [binary, "--fixture", "fixtures/offline.json"]


def run(*args):
    return subprocess.run([binary, *args], capture_output=True, timeout=5)


def drain(fd):
    out = bytearray()
    while True:
        try:
            chunk = os.read(fd, 65536)
        except BlockingIOError:
            break
        except OSError as exc:
            if exc.errno == errno.EIO:
                break
            raise
        if not chunk:
            break
        out.extend(chunk)
    return bytes(out)


def check_terminal(key, resize=False):
    pid, fd = pty.fork()
    if pid == 0:
        os.environ["TERM"] = "xterm-256color"
        os.execv(command[0], command)
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 80, 0, 0))
    os.set_blocking(fd, False)
    out = b""
    sent = False
    resized = False
    status = None
    try:
        deadline = time.monotonic() + 8
        while time.monotonic() < deadline:
            if select.select([fd], [], [], 0.1)[0]:
                out += drain(fd)
            # Ratatui uses cursor-position escape codes across spaces.
            visible = all(marker in out for marker in (b"OFFLINE", b"FIXTURE", b"118.00 Mbps", b"chart"))
            chart_points = any("\u2801" <= ch <= "\u28ff" for ch in out.decode("utf-8", errors="ignore"))
            if not sent and visible and chart_points:
                if resize and not resized:
                    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 12, 40, 0, 0))
                    resized = True
                elif not resize or b"resize" in out:
                    os.write(fd, key)
                    sent = True
            waited, result = os.waitpid(pid, os.WNOHANG)
            if waited:
                status = result
                out += drain(fd)
                break
        assert sent, "fixture chart or compact resize screen not rendered"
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
assert run(*command[1:]).returncode != 0
assert run("--unknown").returncode != 0
# An intentionally closed downstream stdout reader should exit normally.
read_fd, write_fd = os.pipe()
os.close(read_fd)
try:
    closed_pipe = subprocess.run([*command, "--plain"], stdout=write_fd, stderr=subprocess.PIPE, timeout=5)
    assert closed_pipe.returncode == 0, closed_pipe.stderr
finally:
    os.close(write_fd)
with tempfile.TemporaryDirectory() as tmp:
    invalid = Path(tmp) / "bad.json"
    invalid.write_bytes(b"{")
    assert run("--fixture", str(invalid), "--plain").returncode != 0
    invalid.write_bytes(b"\xff")
    assert run("--fixture", str(invalid), "--plain").returncode != 0
    invalid.write_bytes(b'{"unknown":"\xff",' + Path("fixtures/offline.json").read_bytes()[1:])
    invalid_utf8 = run("--fixture", str(invalid), "--plain")
    assert invalid_utf8.returncode != 0 and b"UTF-8" in invalid_utf8.stderr
    malformed = json.loads(Path("fixtures/offline.json").read_text())
    malformed["intervals"].insert(1, {})
    invalid.write_text(json.dumps(malformed))
    assert run("--fixture", str(invalid), "--plain").returncode != 0
    invalid.write_bytes(b"0" * (4 * 1024 * 1024 + 1))
    assert run("--fixture", str(invalid), "--plain").returncode != 0
check_terminal(b"q", resize=True)
check_terminal(b"\x03")
print("Offline CLI and interactive PTY smoke passed.")
