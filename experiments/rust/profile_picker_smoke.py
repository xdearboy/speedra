"""Read-only profile picker via native PTY; no network, isolated roots."""
import errno
import fcntl
import json
import os
import pty
import re
import unicodedata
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
fixture = str(Path("fixtures/offline.json").resolve())
F2 = b"\x1bOQ"
DOWN = b"\x1b[B"
ESC = b"\x1b"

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

def rendered(data):
    # Ratatui emits cursor-positioned changed cells, not whole text lines.
    # Rebuild enough of the actual terminal buffer for semantic assertions.
    grid = [[" "] * 120 for _ in range(40)]
    row = col = 0
    tokens = re.findall(r"\x1b\[[0-?]*[ -/]*[@-~]|\x1b[^\[]|.", data.decode("utf-8",errors="ignore"), re.S)
    for token in tokens:
        if token.startswith("\x1b["):
            cmd, raw = token[-1], token[2:-1]
            if cmd in "Hf" and not raw.startswith("?"):
                values = [int(x or "1") for x in raw.split(";")]
                row = values[0]-1
                col = (values[1] if len(values)>1 else 1)-1
            elif cmd == "G" and raw.isdigit(): col = int(raw)-1
            elif cmd == "J" and raw in ("2","3"):
                grid = [[" "] * 120 for _ in range(40)]
            continue
        if token.startswith("\x1b"): continue
        if token == "\r": col = 0; continue
        if token == "\n": row += 1; continue
        if not token.isprintable(): continue
        width = 0 if unicodedata.combining(token) else 2 if unicodedata.east_asian_width(token) in ("W","F") else 1
        if width and 0 <= row < 40 and 0 <= col < 120:
            grid[row][col] = token
            if width == 2 and col+1 < 120: grid[row][col+1]=" "
        col += width
    return "\n".join("".join(line) for line in grid).encode()

def wait_screen(fd, predicate, label, timeout=5, prior=b"", raw=False):
    out = b""
    until = time.monotonic() + timeout
    while time.monotonic() < until:
        if select.select([fd], [], [], 0.1)[0]:
            out += drain(fd)
        if predicate(out if raw else rendered(prior+out)):
            return out
    raise AssertionError(f"{label} not rendered: {rendered(prior+out)[:2000]!r}")

def resize(fd, rows, cols):
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))

def launch(path, env, valid, log):
    pid, fd = pty.fork()
    if pid == 0:
        os.execve(binary, [binary,"--interactive","--profile-file",str(path)], env)
    resize(fd, 24, 80)
    os.set_blocking(fd, False)
    status = None
    data = b""
    try:
        data += wait_screen(fd, lambda b:b"Choose" in b and b"Offline" in b, "main")
        assert not log.exists()
        if valid:
            os.write(fd, F2)
            data += wait_screen(fd,lambda b:b"SAVED LOCAL PROFILES" in b and b"Alpha" in b,"picker",prior=data)
            os.write(fd, DOWN + b"\r")
            time.sleep(0.2)
            data += drain(fd)
            assert not log.exists(), "Enter in picker launched iperf"
            assert b"SAVED LOCAL PROFILES" in rendered(data) and b"Profile applied" not in rendered(data)
            os.write(fd, ESC)
            data += wait_screen(fd,lambda b:b"Choose" in b and b"> Offline" in b and b"5201" in b,"back unchanged",prior=data)
            assert not log.exists()
            os.write(fd,F2+DOWN+b" ")
            data += wait_screen(fd,lambda b:b"6202" in b and b"Beta" in b and b"Profile applied" in b and b"Choose" in b,"Space applies profile",prior=data)
            assert not log.exists(), "applying profile launched iperf"
            resize(fd,12,40)
            time.sleep(0.1)
            data += drain(fd)
            assert not log.exists()
            os.write(fd,b"\x15"+b"6203")  # manual edit clears selection, no Enter
            data += wait_screen(fd,lambda b:b"6203" in b and b"F2: saved profiles" in b,"manual port edit",prior=data)
            assert not log.exists()
            resize(fd,24,80)
            os.write(fd,F2+DOWN+b" ")
            data += wait_screen(fd,lambda b:b"Beta" in b and b"6202" in b and b"Profile applied" in b and b"Choose" in b,"reapply profile",prior=data)
            assert not log.exists()
            os.write(fd,b"\r")  # explicitly start, controlled fake process only
            data += wait_screen(fd,lambda b:b"Throughput" in b,"explicit selected port result",prior=data)
            calls = [json.loads(row) for row in log.read_text().splitlines()]
            assert calls == [["--help"], ["-c","127.0.0.1","-p","6202","-t","2","-P","1","-b","10M","-J"]], calls
        else:
            assert b"Profiles unavailable" in rendered(data)
            os.write(fd,F2)
            data += wait_screen(fd,lambda b:b"SAVED LOCAL PROFILES" in b and b"manual mode" in b,"invalid picker",prior=data)
            os.write(fd,b"\r "+ESC)
            data += wait_screen(fd,lambda b:b"Choose" in b,"invalid back",prior=data)
            assert not log.exists()
            os.write(fd,b"\r")
            data += wait_screen(fd,lambda b:b"OFFLINE" in b and b"118.00" in b,"offline still works",prior=data)
            assert not log.exists()
            assert b"SECRET_MARKER" not in data and str(path).encode() not in data
        os.write(fd,b"q")
        data += wait_screen(fd,lambda b:b"\x1b[?1049l" in b and b"\x1b[?2004l" in b,"restore terminal",raw=True)
        _, status = os.waitpid(pid,0)
        assert status == 0, data[-1500:]
    finally:
        if status is None:
            try: os.kill(pid,signal.SIGKILL)
            except ProcessLookupError: pass
            os.waitpid(pid,0)
        os.close(fd)

def tiny_gate(path, env, log):
    pid, fd = pty.fork()
    if pid == 0:
        os.execve(binary, [binary,"--interactive","--profile-file",str(path)], env)
    resize(fd,10,35)
    os.set_blocking(fd,False)
    data=b""
    status=None
    try:
        data += wait_screen(fd,lambda b:b"Resize to 40x12" in b,"tiny main")
        os.write(fd,F2+DOWN+b" \r")
        time.sleep(0.2)
        data += drain(fd)
        assert not log.exists()
        assert b"Resize to 40x12" in rendered(data)
        assert b"Throughput" not in rendered(data)
        # Another queued Enter before expanding cannot launch a hidden mode.
        os.write(fd,b"\r")
        resize(fd,12,40)
        data += wait_screen(fd,lambda b:b"Choose" in b and b"> Offline" in b and b"5201" in b,
                            "usable menu unchanged",prior=data)
        assert not log.exists()
        os.write(fd,F2)
        data += wait_screen(fd,lambda b:b"SAVED LOCAL PROFILES" in b and b">  6201" in b,
                            "picker first row",prior=data)
        resize(fd,10,35)
        os.write(fd,DOWN+b" ")
        data += wait_screen(fd,lambda b:b"Resize to 40x12" in b,"tiny picker",prior=data)
        os.write(fd,DOWN+b"\x1b[6~ \r")
        time.sleep(0.2)
        data += drain(fd)
        assert not log.exists()
        resize(fd,12,40)
        data += wait_screen(fd,lambda b:b"SAVED LOCAL PROFILES" in b and b">  6201" in b,
                            "picker selection unchanged after resize",prior=data)
        os.write(fd,b" ")
        data += wait_screen(fd,lambda b:b"6201" in b and b"Alpha" in b and b"Profile applied" in b,
                            "visible Space applies original profile",prior=data)
        assert not log.exists()
        os.write(fd,b"\r")
        data += wait_screen(fd,lambda b:b"Throughput" in b,"visible explicit Enter",prior=data)
        calls=[json.loads(row) for row in log.read_text().splitlines()]
        assert calls == [["--help"], ["-c","127.0.0.1","-p","6201","-t","2","-P","1","-b","10M","-J"]],calls
        os.write(fd,b"q")
        data += wait_screen(fd,lambda b:b"\x1b[?1049l" in b and b"\x1b[?2004l" in b,"restore after tiny",raw=True)
        _,status=os.waitpid(pid,0)
        assert status==0
    finally:
        if status is None:
            try: os.kill(pid,signal.SIGKILL)
            except ProcessLookupError: pass
            os.waitpid(pid,0)
        os.close(fd)

if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as temp:
        root = Path(temp)
        log = root / "iperf-calls"
        fake = root / "iperf3"
        fake.write_text(f"#!{sys.executable}\n" + """import os,json,sys
args=sys.argv[1:]
with open(os.environ['PICKER_LOG'],'a') as f: print(json.dumps(args), file=f)
if args == ['--help']:
    print('classic only'); sys.exit(0)
assert args == ['-c','127.0.0.1','-p',os.environ.get('PICKER_EXPECT_PORT','6202'),'-t','2','-P','1','-b','10M','-J'], args
data=json.load(open(os.environ['PICKER_FIXTURE']))
data['start']={'test_start':{'reverse':0}}
print(json.dumps(data))
""")
        fake.chmod(0o700)
        env = dict(os.environ, TERM="xterm-256color", PATH=str(root), PICKER_LOG=str(log), PICKER_FIXTURE=fixture)
        env.update({key:str(root / key) for key in ["HOME","XDG_CONFIG_HOME","LOCALAPPDATA","USERPROFILE"]})
        good = root/"good.json"
        good.write_text(json.dumps({"version":1,"profiles":[{"port":6201,"name":"Alpha"},{"port":6202,"name":"Beta"}]+[
            {"port":6300+i,"name":"界"*64} for i in range(10)]}))
        old = good.read_bytes()
        launch(good,env,True,log)
        assert good.read_bytes() == old
        log.unlink()
        tiny_gate(good,dict(env,PICKER_EXPECT_PORT="6201"),log)
        assert good.read_bytes() == old
        log.unlink()
        bad = root/"SECRET_MARKER.json"
        bad.write_text('{"version":1,"profiles":[{"port":0,"name":"SECRET_MARKER"}]}')
        bad_old = bad.read_bytes()
        launch(bad,env,False,log)
        assert bad.read_bytes() == bad_old and not log.exists()
        non_tty = subprocess.run([binary,"--interactive","--profile-file",str(bad)],env=env,capture_output=True,timeout=3)
        assert non_tty.returncode != 0 and b"TTY" in non_tty.stderr and b"SECRET_MARKER" not in non_tty.stderr
        # Malformed default must not interfere with help/fixture/version modes.
        default = root/"XDG_CONFIG_HOME"/"speedra-rust"/"profiles.json"
        default.parent.mkdir(parents=True)
        default.write_bytes(bad_old)
        for args in [["--help"],["--version"],["--fixture",fixture,"--plain"]]:
            result = subprocess.run([binary,*args],env=env,capture_output=True,timeout=3)
            assert result.returncode == 0 and b"SECRET_MARKER" not in result.stderr
        assert default.read_bytes() == bad_old and not log.exists()
    print("Profile picker PTY: F2/selection/Enter-noop/Space/apply/explicit start, tiny resize gate, warning, restore and read-only PASS")
