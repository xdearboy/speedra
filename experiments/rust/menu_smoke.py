"""Native menu smoke without network. A sentinel fake iperf3 detects launches."""
import errno
import fcntl
import os
import pty
import select
import signal
import struct
import subprocess
import sys
import tempfile
import termios
import time
from pathlib import Path

os.chdir(Path(__file__).resolve().parent)
binary = str(Path("target/release/speedra-rust").resolve())


def drain(fd):
    buffer = bytearray()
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
        buffer.extend(chunk)
    return bytes(buffer)


def await_screen(fd, condition, description, timeout=6):
    out = b""
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if select.select([fd], [], [], 0.1)[0]:
            out += drain(fd)
        if condition(out):
            return out
    raise AssertionError(f"{description} not rendered: {out[-1200:]!r}")


def menu_markers(data):
    return b"Choose" in data and b"mode" in data


def offline_markers(data):
    return all(token in data for token in (b"OFFLINE", b"118.00 Mbps", b"chart"))


def run_menu(args, path, sentinel, full):
    pid, fd = pty.fork()
    if pid == 0:
        os.environ["TERM"] = "xterm-256color"
        os.environ["PATH"] = str(path)
        os.environ["SPEEDRA_MENU_SENTINEL"] = str(sentinel)
        os.execv(binary, [binary, *args])
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 80, 0, 0))
    os.set_blocking(fd, False)
    status = None
    try:
        await_screen(fd, menu_markers, "initial menu")
        assert not sentinel.exists(), "opening menu started a network process"
        if full:
            os.write(fd, b"\x1b[B\x150\r")  # choose local, Ctrl-U, invalid 0, Enter
            await_screen(fd, lambda b: b"65535" in b, "invalid port validation")
            assert not sentinel.exists(), "invalid port launched iperf3"
            os.write(fd, b"\x151234")       # change port, do not Enter
            time.sleep(0.15)
            assert not sentinel.exists(), "editing port launched iperf3"
            os.write(fd, b"\x1b[A\r")       # select offline then Enter
            await_screen(fd, offline_markers, "offline results")
            os.write(fd, b"\x1b")
            await_screen(fd, menu_markers, "back to menu")
            os.write(fd, b"\r")
            await_screen(fd, offline_markers, "repeated offline results")
            os.write(fd, b"\x1b")
            await_screen(fd, menu_markers, "second back to menu")
        os.write(fd, b"q")
        out = await_screen(fd, lambda b: b"\x1b[?1049l" in b, "terminal restoration")
        _, status = os.waitpid(pid, 0)
        assert status == 0, (status, out)
        assert not sentinel.exists(), "offline/menu flow launched iperf3"
    finally:
        if status is None:
            try:
                os.kill(pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            os.waitpid(pid, 0)
        os.close(fd)


with tempfile.TemporaryDirectory() as tmp:
    path = Path(tmp)
    sentinel = path / "launched"
    fake = path / "iperf3"
    fake.write_text(f"#!{sys.executable}\nimport os\nfrom pathlib import Path\nPath(os.environ['SPEEDRA_MENU_SENTINEL']).touch()\nraise SystemExit(7)\n")
    fake.chmod(0o700)
    env = dict(os.environ, PATH=str(path), SPEEDRA_MENU_SENTINEL=str(sentinel))
    for args in ([], ["--interactive"]):
        result = subprocess.run([binary, *args], env=env, capture_output=True, timeout=3)
        assert result.returncode != 0 and b"TTY" in result.stderr, result.stderr
        assert not sentinel.exists()
    run_menu([], path, sentinel, True)
    run_menu(["--interactive"], path, sentinel, False)
print("Interactive menu, strict port edit, offline repeat and terminal restoration passed without launching iperf3.")
