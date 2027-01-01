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
def server(oneoff=True):
    # Allocate an ephemeral local port; do not probe the one-off iperf server.
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as reservation:
        reservation.bind(("127.0.0.1", 0))
        port = reservation.getsockname()[1]
    proc = subprocess.Popen(["iperf3", "-s"] + (["-1"] if oneoff else []) + ["-B", "127.0.0.1", "-p", str(port)],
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


def command(port, plain=False, download=False):
    return [binary, "--loopback", str(port)] + (["--download"] if download else []) + (["--plain"] if plain else [])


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


def terminal(port, cancel, download=False):
    pid, fd = pty.fork()
    if pid == 0:
        os.environ["TERM"] = "xterm-256color"
        os.execv(binary, command(port, download=download))
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 80, 0, 0))
    os.set_blocking(fd, False)
    out, sent, status = b"", False, None
    saw_live_sample = False
    try:
        deadline = time.monotonic() + 12
        while time.monotonic() < deadline:
            if select.select([fd], [], [], 0.1)[0]:
                out += drain(fd)
            if not saw_live_sample and b"Latest" in out and b"Throughput" not in out and any("\u2801" <= ch <= "\u28ff" for ch in out.decode("utf-8", errors="ignore")):
                saw_live_sample = True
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
            assert (b"Download" if download else b"Upload") in out
            # iperf3 3.18 has both capabilities; older versions are final-only.
            help_text = subprocess.run(["iperf3", "--help"], capture_output=True, timeout=3).stdout.split()
            if b"--json-stream" in help_text and b"--forceflush" in help_text:
                assert saw_live_sample, "real interval/chart was not rendered before final result"
    finally:
        if status is None:
            os.kill(pid, signal.SIGKILL)
            os.waitpid(pid, 0)
        os.close(fd)

def await_menu_screen(fd, condition, description, timeout=12):
    out = b""
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if select.select([fd], [], [], 0.1)[0]:
            out += drain(fd)
        if condition(out):
            return out
    raise AssertionError(f"{description} not rendered: {out[-1200:]!r}")


def menu_repeat(closed_port, first_port, second_port):
    pid, fd = pty.fork()
    if pid == 0:
        os.environ["TERM"] = "xterm-256color"
        os.execv(binary, [binary, "--interactive"])
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 80, 0, 0))
    os.set_blocking(fd, False)
    status = None
    try:
        await_menu_screen(fd, lambda b: b"Choose" in b and b"mode" in b, "menu")
        os.write(fd, b"\x1b[B\x15" + str(closed_port).encode() + b"\r")
        failed = await_menu_screen(fd, lambda b: b"JSON" in b and b"error:" in b, "failed run notice")
        assert b"Throughput" not in failed
        # A failed run must return to the menu, not terminate the session.
        os.write(fd, b"\x15" + str(first_port).encode() + b"\r")
        waiting = await_menu_screen(fd, lambda b: b"Running" in b and b"iperf3" in b, "first local run")
        assert b"Throughput" not in waiting
        time.sleep(0.3)
        os.write(fd, b"\x1b")
        cancelled = await_menu_screen(fd, lambda b: b"Cancelled" in b and b"result" in b, "cancelled menu")
        assert b"Throughput" not in cancelled
        # Returning to the menu implies the worker has been joined; repeat
        # against a fresh owned one-off server, never the cancelled result.
        os.write(fd, b"\x1b[C\x15" + str(second_port).encode() + b"\r")
        completed = await_menu_screen(fd, lambda b: b"Throughput" in b and b"chart" in b, "second live result")
        assert b"OFFLINE FIXTURE" not in completed and b"Download" in completed
        os.write(fd, b"\x1b")
        await_menu_screen(fd, lambda b: b"Choose" in b and b"mode" in b, "results back to menu")
        os.write(fd, b"q")
        await_menu_screen(fd, lambda b: b"\x1b[?1049l" in b, "terminal restoration")
        _, status = os.waitpid(pid, 0)
        assert status == 0
    finally:
        if status is None:
            try:
                os.kill(pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            os.waitpid(pid, 0)
        os.close(fd)


with server() as port:
    result = subprocess.run(command(port, True), capture_output=True, timeout=12)
    assert result.returncode == 0, result.stderr
    assert b"LIVE LOOPBACK" in result.stdout and b"Throughput:" in result.stdout
    assert b"OFFLINE FIXTURE" not in result.stdout
    print(result.stdout.decode().strip())
with server() as port:
    result = subprocess.run(command(port, True, True), capture_output=True, timeout=12)
    assert result.returncode == 0 and b"Download (server -> client)" in result.stdout, (result.stderr, result.stdout)
    print(result.stdout.decode().strip())
with server() as port:
    terminal(port, cancel=False, download=True)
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
with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as closed:
    closed.bind(("127.0.0.1", 0))
    with server() as first, server() as second:
        menu_repeat(closed.getsockname()[1], first, second)
print("Real local-only iperf3 CLI, TUI, cancellation, error and menu repeat smoke passed.")


# Only this explicitly selected dual case uses an owned, persistent server.
with server(oneoff=False) as port:
    result = subprocess.run([binary, "--loopback", str(port), "--both", "--plain"],
                            capture_output=True, timeout=22)
    assert result.returncode == 0 and b"Status: Complete" in result.stdout, (result.stderr, result.stdout)
    assert b"Download: Complete" in result.stdout and b"Upload: Complete" in result.stdout
    print("owned persistent IPv4 loopback dual plain PASS")
# A one-off server accepts the first leg only; the verified result is retained.
with server() as port:
    result = subprocess.run([binary, "--loopback", str(port), "--both", "--plain"],
                            capture_output=True, timeout=22)
    assert result.returncode != 0 and b"Status: Partial" in result.stdout, (result.stderr, result.stdout)
    assert b"Download: Complete" in result.stdout and b"Upload: Incomplete" in result.stdout
    print("owned one-off IPv4 loopback partial PASS")

def dual_terminal(port, menu=False):
    pid, fd = pty.fork()
    if pid == 0:
        os.environ["TERM"] = "xterm-256color"
        argv = [binary, "--interactive"] if menu else [binary, "--loopback", str(port), "--both"]
        os.execv(binary, argv)
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 80, 0, 0))
    os.set_blocking(fd, False)
    out, status = b"", None
    try:
        if menu:
            await_menu_screen(fd, lambda b: b"Choose" in b and b"mode" in b, "dual menu")
            os.write(fd, b"\x1b[B\x1b[C\x1b[C\x15" + str(port).encode() + b"\r")
        out = await_menu_screen(fd, lambda b: b"Status:" in b and b"Complete" in b and b"Mbps (sender)" in b,
                                "dual result", timeout=22)
        assert b"BOTH" in out and b"DOWNLOAD" in out, out[-1200:]
        assert b"UPLOAD" in out or b"Upload" in out, out[-1200:]
        assert b"Download:" in out and b"Upload:" in out, out[-1200:]
        os.write(fd, b"\x1b[Cq")
        deadline = time.monotonic() + 3
        while time.monotonic() < deadline:
            if select.select([fd], [], [], 0.1)[0]:
                out += drain(fd)
            waited, result = os.waitpid(pid, os.WNOHANG)
            if waited:
                status = result
                out += drain(fd)
                break
        assert status == 0 and b"\x1b[?1049l" in out, repr(out[-1500:])
    finally:
        if status is None:
            os.kill(pid, signal.SIGKILL)
            os.waitpid(pid, 0)
        os.close(fd)

for from_menu in [False, True]:
    with server(oneoff=False) as port:
        dual_terminal(port, menu=from_menu)
print("owned persistent IPv4 loopback dual direct/menu PTY PASS")
