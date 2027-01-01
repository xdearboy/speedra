"""Unix PTY, explicit local JSON save; isolated paths, fake iperf only."""
from profile_picker_smoke import (
    binary, fixture, drain, rendered, resize, wait_screen, ESC,
)
import json
import os
from pathlib import Path
import pty
import signal
import subprocess
import sys
import tempfile
import time

F8 = b"\x1b[19~"
ENTER = b"\r"
BACKSPACE = b"\x7f"

def paste(value):
    return b"\x1b[200~" + str(value).encode() + b"\x1b[201~"

class Session:
    def __init__(self, args, env):
        self.pid, self.fd = pty.fork()
        if self.pid == 0:
            os.execve(binary, [binary, *args], env)
        resize(self.fd, 24, 80)
        os.set_blocking(self.fd, False)
        self.data = b""
        self.status = None

    def send(self, keys):
        os.write(self.fd, keys)

    def wait(self, marker):
        self.data += wait_screen(self.fd, lambda b: marker in b, str(marker), prior=self.data)

    def pause(self):
        time.sleep(0.3)
        self.data += drain(self.fd)

    def open(self):
        self.send(b"s")
        self.wait(b"SAVE RESULT AS JSON")

    def review(self, path):
        self.send(paste(path))
        self.wait(str(path).encode()[:40])
        self.send(ENTER)
        self.wait(b"CONFIRM EXACT NEW FILE DESTINATION")

    def finish(self, expected):
        self.send(b"q")
        self.data += wait_screen(self.fd, lambda b: b"\x1b[?1049l" in b,
                                 "terminal restored", raw=True)
        _, self.status = os.waitpid(self.pid, 0)
        assert os.waitstatus_to_exitcode(self.status) == expected

    def close(self):
        if self.status is None:
            try:
                os.kill(self.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            os.waitpid(self.pid, 0)
        os.close(self.fd)

with tempfile.TemporaryDirectory() as temp:
    root = Path(temp)
    log = root / "fake-calls"
    fake = root / "iperf3"
    fake.write_text(f"#!{sys.executable}\n" + """import os, json, sys
args = sys.argv[1:]
with open(os.environ["EXPORT_LOG"], "a") as out:
    print(json.dumps(args), file=out)
if args == ["--help"]:
    print("classic JSON"); sys.exit(0)
assert args == ["-c","127.0.0.1","-p","5201","-t","2","-P","1","-b","10M"] + (["-R"] if "-R" in args else []) + ["-J"], args
if "-R" not in args and os.environ["EXPORT_MODE"] == "partial":
    print(json.dumps({"error":"controlled failure"})); sys.exit(1)
doc = json.load(open(os.environ["EXPORT_FIXTURE"]))
doc["start"] = {"test_start":{"reverse":int("-R" in args)}}
print(json.dumps(doc))
""")
    fake.chmod(0o700)
    env = dict(os.environ, PATH=str(root), TERM="xterm-256color",
               EXPORT_LOG=str(log), EXPORT_FIXTURE=fixture, EXPORT_MODE="partial")
    env.update({key:str(root / key) for key in ["HOME","XDG_CONFIG_HOME","APPDATA","LOCALAPPDATA","USERPROFILE"]})
    def cli(args):
        return subprocess.run([binary, *args, "--json"], env=env, capture_output=True, timeout=5)

    args = ["--fixture", fixture]
    expected = cli(args)
    assert expected.returncode == 0
    destination = root / "new.json"
    existing = root / "existing.json"
    existing.write_bytes(b"unchanged")
    link = root / "link.json"
    missing = root / "absent.json"
    link.symlink_to(missing)
    session = Session(args, env)
    try:
        session.wait(b"118.00 Mbps")
        # Narrow result cannot open the form or save.
        resize(session.fd, 10, 35)
        session.wait(b"Resize for save")
        session.send(b"s" + F8)
        session.pause()
        assert b"SAVE RESULT AS JSON" not in rendered(session.data)
        resize(session.fd, 24, 80)
        session.wait(b"s: save")
        session.open()
        session.review(destination)
        session.send(ENTER + b"\x1b[A" + paste(root / "different.json"))
        session.pause()
        assert not destination.exists()
        session.send(ESC)
        session.wait(b"118.00 Mbps")
        assert not destination.exists()
        session.open()
        session.review(existing)
        session.send(F8)
        session.wait(b"File exists")
        assert existing.read_bytes() == b"unchanged"
        session.review(link)
        session.send(F8)
        session.wait(b"File exists")
        assert link.is_symlink() and not missing.exists()
        session.review(root / "missing-parent" / "new.json")
        session.send(F8)
        session.wait(b"Parent missing")
        assert not (root / "missing-parent").exists()
        # Invalid relative path cannot enter review or save.
        session.send(paste("relative.json") + ENTER)
        session.wait(b"Absolute ASCII path required")
        session.send(F8)
        session.pause()
        assert b"CONFIRM EXACT NEW FILE DESTINATION" not in rendered(session.data)
        session.review(destination)
        resize(session.fd, 10, 35)
        session.wait(b"Resize to 40x12")
        session.send(F8 + ENTER)
        session.pause()
        resize(session.fd, 12, 40)
        session.wait(b"review the destination again")
        assert not destination.exists()
        session.send(ENTER)
        session.wait(b"CONFIRM EXACT NEW FILE DESTINATION")
        assert not destination.exists()
        session.send(F8)
        session.wait(b"Saved successfully")
        assert destination.read_bytes() == expected.stdout
        assert not log.exists()
        assert sorted(p.name for p in root.iterdir()) == [
            "existing.json", "iperf3", "link.json", "new.json"]
        session.send(ESC)
        session.wait(b"118.00 Mbps")
        session.finish(0)
    finally:
        session.close()

    for flags, mode, exit_code, marker in [
        (["--both"], "partial", 2, b"Status: Partial"),
        (["--both"], "complete", 0, b"Status: Complete"),
        (["--download"], "complete", 0, b"118.00 Mbps"),
    ]:
        env["EXPORT_MODE"] = mode
        args = ["--loopback", "5201", *flags]
        expected = cli(args)
        expected_report = json.loads(expected.stdout)
        assert expected_report["status"] == mode
        log.unlink()
        dest = root / f"{flags[0][2:]}-{mode}.json"
        session = Session(args, env)
        try:
            session.wait(marker)
            before = log.read_bytes()
            session.open()
            session.review(dest)
            assert not dest.exists()
            session.send(F8)
            session.wait(b"Saved successfully")
            assert json.loads(dest.read_bytes()) == expected_report
            assert log.read_bytes() == before  # no new measurement or child process
            session.send(ESC)
            session.wait(marker)
            session.finish(exit_code)
        finally:
            session.close()
print("TUI JSON export: offline, partial/complete Both, Download, review, resize, no-clobber, retry and exact schema PASS")
