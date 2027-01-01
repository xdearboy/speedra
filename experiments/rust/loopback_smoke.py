"""Optional real iperf3 smoke: own one-off IPv4 loopback server, bounded client.

Requires iperf3 on PATH. No public server, DNS or throughput threshold is used.
"""
import contextlib
import os
import pty
import shutil
import signal
import socket
import subprocess
import time
from pathlib import Path
import errno
import fcntl
import select
import struct
import termios

os.chdir(Path(__file__).resolve().parent)
binary = "./target/release/speedra-rust"
assert shutil.which("iperf3"), "Install iperf3 first (local smoke only)"


@contextlib.contextmanager
def server():
    # Allocate an ephemeral local port; do not probe the one-off iperf server.
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as reservation:
        reservation.bind(("127.0.0.1", 0))
        port = reservation.getsockname()[1]
    proc = subprocess.Popen(["iperf3", "-s", "-1", "-B", "127.0.0.1", "-p", str(port)],
                            stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    try:
        time.sleep(0.25)
        assert proc.poll() is None, proc.stderr.read().decode(errors="replace") if proc.poll() is not None else ""
        yield port
    finally:
        if proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(timeout=2)
            except subprocess.TimeoutExpired:
                proc.kill()
        proc.communicate(timeout=2)


def command(port, plain=False):
    return [binary, "--loopback", str(port)] + (["--plain"] if plain else [])


def drain(fd):
    out = bytearray()
    while True:
        try:
            chunk = os.read(fd, 65536)
        except BlockingIOError:
            break
        except OSError as err:
            if err.errno == errno.EIO:
                break
            raise
        if not chunk:
            break
        out.extend(chunk)
    return bytes(out)


def terminal(port, cancel):
    pid, fd = pty.fork()
    if pid == 0:
        os.environ["TERM"] = "xterm-256color"
        os.execv(binary, command(port))
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 80, 0, 0))
    os.set_blocking(fd, False)
    out, sent, status = b"", False, None
    try:
        deadline = time.monotonic() + 12
        while time.monotonic() < deadline:
            if select.select([fd], [], [], 0.1)[0]:
                out += drain(fd)
            if not sent and cancel and b"Running" in out and b"iperf3" in out:
                time.sleep(0.3)
                os.write(fd, b"q")
                sent = True
            elif not sent and not cancel and b"Throughput" in out:
                # Ratatui emits only changed cells (LIVE may render as IVE).
                os.write(fd, b"q")
                sent = True
            waited, result = os.waitpid(pid, os.WNOHANG)
            if waited:
                status = result
                out += drain(fd)
                break
        assert sent and status is not None, repr(out[-1500:])
        assert b"\x1b[?1049l" in out, "alternate screen not restored"
        if cancel:
            assert os.waitstatus_to_exitcode(status) != 0 and b"cancelled" in out
            assert b"Throughput" not in out, "cancelled test published a result"
        else:
            assert status == 0, repr(out[-1500:])
    finally:
        if status is None:
            os.kill(pid, signal.SIGKILL)
            os.waitpid(pid, 0)
        os.close(fd)


with server() as port:
    result = subprocess.run(command(port, True), capture_output=True, timeout=12)
    assert result.returncode == 0, result.stderr
    assert b"LIVE LOOPBACK" in result.stdout and b"Throughput:" in result.stdout
    assert b"OFFLINE FIXTURE" not in result.stdout
    print(result.stdout.decode().strip())
with server() as port:
    terminal(port, cancel=False)
with server() as port:
    terminal(port, cancel=True)
with server() as port:
    proc = subprocess.Popen(command(port, True), stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    try:
        time.sleep(0.3)
        proc.send_signal(signal.SIGINT)
        out, err = proc.communicate(timeout=5)
        assert proc.returncode != 0 and b"cancelled" in err and b"Throughput" not in out, (out, err)
    finally:
        if proc.poll() is None:
            proc.kill()
            proc.communicate(timeout=2)
# Reserve an owned local port without listening so iperf3 fails deterministically.
# This exercises the actual -J top-level error from the local iperf3 executable.
with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as closed:
    closed.bind(("127.0.0.1", 0))
    result = subprocess.run(command(closed.getsockname()[1], True), capture_output=True, timeout=12)
    assert result.returncode != 0 and b"JSON error:" in result.stderr, result.stderr
    assert b"Throughput:" not in result.stdout
print("Real local-only iperf3 CLI, TUI, cancellation and error smoke passed.")
