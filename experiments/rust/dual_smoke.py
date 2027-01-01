"""Sequential dual regression: fake executable and optional own loopback only."""
import json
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

    def run(mode, flags, output_flag="--plain"):
        log.unlink(missing_ok=True)
        env = dict(os.environ, PATH=f"{temp}:{os.environ['PATH']}",
                   DUAL_LOG=str(log), DUAL_FIXTURE=fixture, DUAL_MODE=mode)
        proc = subprocess.Popen([binary, "--loopback", "5201", *flags, output_flag],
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
    # Same actual CLI and fake process, but machine mode must produce one object only.
    for flags, directions in [([], ["upload"]), (["--download"], ["download"]),
                              (["--both"], ["download", "upload"])]:
        code, out, err, order = run("success", flags, "--json")
        report = json.loads(out)
        assert code == 0 and err == b"" and order == directions
        assert report["schema_version"] == 1 and report["source"] == "live_loopback"
        assert report["scope"] == "local_only" and report["status"] == "complete"
        assert [leg["direction"] for leg in report["legs"]] == directions
        for leg in report["legs"]:
            assert leg["status"] == "complete" and leg["error_kind"] is None
            measurement = leg["measurement"]
            assert abs(measurement["sender_throughput_mbps"] - 118.00000015) < 1e-10
            assert measurement["client_intervals"][0]["ordinal"] == 1
        assert b"127.0.0.1" not in out and fixture.encode() not in out

    for mode in ["fail_download", "cancel_download", "fail_upload", "cancel_upload"]:
        code, out, err, order = run(mode, ["--both"], "--json")
        report = json.loads(out)
        assert code == 2 and b"Result incomplete" in err
        assert b"controlled test failure" not in out and b"controlled test failure" not in err
        download, upload = report["legs"]
        kind = "cancelled" if mode.startswith("cancel") else "process_exit"
        if mode.endswith("download"):
            assert order == ["download"]
            assert report["status"] == ("cancelled" if kind == "cancelled" else "failed")
            assert download["status"] == "incomplete" and download["measurement"] is None
            assert download["error_kind"] == kind
            assert upload["status"] == "not_started" and upload["measurement"] is None
        else:
            assert order == ["download", "upload"] and report["status"] == "partial"
            assert download["status"] == "complete" and download["measurement"] is not None
            assert upload["status"] == "incomplete" and upload["measurement"] is None
            assert upload["error_kind"] == kind

    for mode in ["fail_upload", "cancel_upload"]:
        code, out, err, order = run(mode, [], "--json")
        report = json.loads(out)
        assert code == 2 and order == ["upload"]
        assert report["status"] == ("cancelled" if mode.startswith("cancel") else "failed")
        assert report["legs"][0]["measurement"] is None

print("dual fake process smoke: order, reap, partial/cancel, explicit single default, JSON PASS")
