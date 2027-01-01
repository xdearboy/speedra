"""Sequential dual regression: fake executable and optional own loopback only."""
import os
import pathlib
import signal
import subprocess
import sys
import tempfile
import time

os.chdir(pathlib.Path(__file__).resolve().parent)
binary = str(pathlib.Path("target/release/speedra-rust").resolve())
fixture = str(pathlib.Path("fixtures/offline.json").resolve())
fake = """#!/usr/bin/env python3
import json, os, sys, time
args = sys.argv[1:]
if args == ["--help"]:
    print("classic JSON"); sys.exit(0)
assert args[:10] == ["-c","127.0.0.1","-p","5201","-t","2","-P","1","-b","10M"], args
direction = "download" if "-R" in args else "upload"
log = os.environ["DUAL_LOG"]
try:
    records = open(log).read().splitlines()
except FileNotFoundError:
    records = []
if records:
    previous = int(records[-1].split()[1])
    try: os.kill(previous, 0)
    except ProcessLookupError: pass
    else: raise RuntimeError("previous child was not reaped")
with open(log, "a") as out:
    print(direction, os.getpid(), file=out, flush=True)
mode = os.environ["DUAL_MODE"]
if mode == "cancel_" + direction:
    time.sleep(20)
if mode == "fail_" + direction:
    print(json.dumps({"error":"controlled test failure"})); sys.exit(1)
data = json.load(open(os.environ["DUAL_FIXTURE"]))
data["start"] = {"test_start":{"reverse":int(direction=="download")}}
print(json.dumps(data))
"""
with tempfile.TemporaryDirectory() as temp:
    root = pathlib.Path(temp)
    executable = root / "iperf3"
    executable.write_text(fake)
    executable.chmod(0o700)
    log = root / "log"

    def run(mode, flags):
        log.unlink(missing_ok=True)
        env = dict(os.environ, PATH=f"{temp}:{os.environ['PATH']}",
                   DUAL_LOG=str(log), DUAL_FIXTURE=fixture, DUAL_MODE=mode)
        proc = subprocess.Popen([binary, "--loopback", "5201", *flags, "--plain"],
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=env)
        try:
            if mode.startswith("cancel_"):
                wanted = mode[7:]
                deadline = time.monotonic() + 4
                while time.monotonic() < deadline:
                    if log.exists() and wanted in log.read_text():
                        break
                    time.sleep(0.01)
                else:
                    raise AssertionError("child did not start")
                proc.send_signal(signal.SIGINT)
            out, err = proc.communicate(timeout=5)
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.communicate(timeout=2)
        entries = [row.split() for row in log.read_text().splitlines()]
        for _, pid in entries:
            try: os.kill(int(pid), 0)
            except ProcessLookupError: pass
            else: raise AssertionError("child not reaped")
        return proc.returncode, out, err, [row[0] for row in entries]

    code, out, err, order = run("success", [])
    assert code == 0 and order == ["upload"], (out, err, order)
    code, out, err, order = run("success", ["--both"])
    assert code == 0 and order == ["download", "upload"]
    assert b"Status: Complete" in out and b"Download: Complete" in out and b"Upload: Complete" in out
    for mode in ["fail_download", "cancel_download", "fail_upload", "cancel_upload"]:
        code, out, err, order = run(mode, ["--both"])
        assert code != 0 and b"Status: Complete" not in out, (mode, out, err)
        if mode.endswith("download"):
            assert order == ["download"] and b"Upload: Not started" in out
        else:
            assert order == ["download", "upload"] and b"Status: Partial" in out
            assert b"Download: Complete" in out and b"Upload: Incomplete" in out
print("dual fake process smoke: order, reap, partial/cancel, explicit single default PASS")
