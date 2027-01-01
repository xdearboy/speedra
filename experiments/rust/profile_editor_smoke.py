"""Unix native PTY: confirmed local profile saves, no iperf launch."""
from profile_picker_smoke import *
F3 = b"\x1bOR"
F4 = b"\x1bOS"
F5 = b"\x1b[15~"
UP = b"\x1b[A"
ENTER = b"\r"

def paste(text):
    return b"\x1b[200~" + text.encode("utf-8") + b"\x1b[201~"

def launch_editor(path, env, log, v1, invalid=False):
    pid, fd = pty.fork()
    if pid == 0:
        os.execve(binary, [binary, "--interactive", "--profile-file", str(path)], env)
    resize(fd, 24, 80)
    os.set_blocking(fd, False)
    data = b""
    status = None
    original = v1.read_bytes()
    def screen(text, label):
        nonlocal data
        data += wait_screen(fd, lambda b: text in b, label, prior=data)
    def keys(payload):
        os.write(fd, payload)
    def no_start():
        assert not log.exists()
        assert v1.read_bytes() == original
    try:
        screen(b"Choose a mode", "start")
        assert b"> Offline" in rendered(data)
        no_start()
        keys(F3)
        time.sleep(0.15)
        data += drain(fd)
        assert b"EDIT LOCAL PROFILE" not in rendered(data)
        keys(DOWN)
        screen(b"> Own loopback", "select local")
        if invalid:
            old = path.read_bytes()
            keys(F3)
            screen(b"cannot save", "blocked corrupt edit")
            assert path.read_bytes() == old
            assert b"SECRET_MARKER" not in data
        else:
            assert not path.exists()
            keys(F3)
            screen(b"EDIT LOCAL PROFILE", "edit")
            keys(paste("First profile") + ENTER)
            screen(b"First profile", "typed name")
            no_start()
            assert not path.exists()
            keys(F4)
            screen(b"CONFIRM PROFILE SAVE", "review")
            keys(ENTER)
            time.sleep(0.15)
            data += drain(fd)
            assert not path.exists()
            # Hidden confirmation cannot write.
            resize(fd, 10, 35)
            screen(b"Resize to 40x12", "tiny editor")
            keys(F5)
            time.sleep(0.15)
            data += drain(fd)
            assert not path.exists()
            resize(fd, 12, 40)
            screen(b"CONFIRM PROFILE SAVE", "visible confirmation")
            keys(F5)
            screen(b"Profile saved", "explicit save")
            no_start()
            assert json.loads(path.read_text(encoding="utf-8"))["profiles"] == [{"port": 5201, "name": "First profile"}]
            saved = path.read_bytes()
            keys(F3)
            screen(b"Rename from: First profile", "rename")
            keys(paste("Cancelled") + F4)
            screen(b"CONFIRM PROFILE SAVE", "cancel review")
            keys(ESC)
            screen(b"Save cancelled", "cancelled")
            assert path.read_bytes() == saved
            keys(F3)
            screen(b"EDIT LOCAL PROFILE", "edit again")
            keys(paste("Renamed") + F4)
            screen(b"CONFIRM PROFILE SAVE", "rename review")
            keys(F5)
            screen(b"Profile saved", "confirmed rename")
            assert json.loads(path.read_text(encoding="utf-8"))["profiles"] == [{"port": 5201, "name": "Renamed"}]
            keys(F2)
            screen(b"Renamed", "refreshed picker")
            keys(ESC)
            screen(b"Choose a mode", "back")
            keys(F3)
            screen(b"EDIT LOCAL PROFILE", "stale edit")
            keys(paste("Stale change") + F4)
            screen(b"CONFIRM PROFILE SAVE", "stale review")
            external = b'{"version":1,"profiles":[{"port":5201,"name":"Other writer"}]}'
            path.write_bytes(external)
            keys(F5)
            screen(b"Save failed", "stale refused")
            assert path.read_bytes() == external
        no_start()
        keys(b"q")
        data += wait_screen(fd, lambda b: b"\x1b[?1049l" in b and b"\x1b[?2004l" in b, "restore", raw=True)
        _, status = os.waitpid(pid, 0)
        assert status == 0
    finally:
        if status is None:
            try: os.kill(pid, signal.SIGKILL)
            except ProcessLookupError: pass
            os.waitpid(pid, 0)
        os.close(fd)

with tempfile.TemporaryDirectory() as temp:
    root = Path(temp)
    log = root / "iperf-calls"
    fake = root / "iperf3"
    fake.write_text(f"#!{sys.executable}\n" + "import os\nopen(os.environ['EDITOR_LOG'],'a').close()\n", encoding="utf-8")
    fake.chmod(0o700)
    env = dict(os.environ, TERM="xterm-256color", PATH=str(root), EDITOR_LOG=str(log))
    env.update({key:str(root / key) for key in ["HOME","XDG_CONFIG_HOME","LOCALAPPDATA","USERPROFILE"]})
    v1 = root / "servers.json"
    v1.write_text('{"servers":[]}', encoding="utf-8")
    launch_editor(root / "rust" / "profiles.json", env, log, v1)
    bad = root / "bad.json"
    bad.write_text('{"version":99,"SECRET_MARKER":true}', encoding="utf-8")
    launch_editor(bad, env, log, v1, invalid=True)
print("Local profile editor PTY create/rename/cancel/stale/tiny/restore/no launch PASS")
