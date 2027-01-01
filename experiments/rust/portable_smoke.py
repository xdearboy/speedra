"""Platform-neutral native CLI smoke, using only fixture/temp files.

No live measurement, shell, iperf install, PTY, profile lookup in real HOME,
or external traffic. Run after a native release build for the requested host.
"""
import argparse
import json
import os
import platform
import subprocess
import sys
import tempfile
from pathlib import Path

here = Path(__file__).resolve().parent
os.chdir(here)
targets = {
    "x86_64-unknown-linux-gnu": ("linux", {"x86_64", "amd64"}),
    "aarch64-apple-darwin": ("darwin", {"arm64", "aarch64"}),
    "x86_64-pc-windows-msvc": ("win32", {"amd64", "x86_64"}),
}
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--target", required=True, choices=targets)
args = parser.parse_args()
target = args.target
expected_os, expected_arch = targets[target]
assert sys.platform == expected_os and platform.machine().lower() in expected_arch, (
    sys.platform, platform.machine(), target
)
version = subprocess.check_output(["rustc", "-vV"], encoding="utf-8", timeout=10)
host = next(line.split(": ",1)[1] for line in version.splitlines() if line.startswith("host: "))
assert host == target, (host,target)
binary = here / "target" / target / "release" / ("speedra-rust.exe" if os.name == "nt" else "speedra-rust")
assert binary.is_file(), f"native release binary missing: {binary}"
fixture = here / "fixtures" / "offline.json"

with tempfile.TemporaryDirectory() as temp:
    root = Path(temp)
    # No normal PATH for the tested CLI: it can run directly by absolute path
    # but must not depend on an external executable for offline operations.
    empty_bin = root / "empty-bin"
    empty_bin.mkdir()
    env = dict(os.environ, HOME=str(root/"home"), XDG_CONFIG_HOME=str(root/"xdg"),
               USERPROFILE=str(root/"user"), LOCALAPPDATA=str(root/"local"),
               APPDATA=str(root/"appdata"), PATH=str(empty_bin))
    if sys.platform == "darwin":
        default = root/"home"/"Library"/"Application Support"/"speedra-rust"/"profiles.json"
    elif os.name == "nt":
        default = root/"local"/"speedra-rust"/"profiles.json"
    else:
        default = root/"xdg"/"speedra-rust"/"profiles.json"

    def run(*command, expected=0):
        result = subprocess.run([str(binary),*map(str,command)], env=env,
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                encoding="utf-8", errors="strict", timeout=10)
        assert result.returncode == expected, (command,result.returncode,result.stdout,result.stderr)
        return result.stdout,result.stderr

    def profiles(*command, expected=0, alternate=None):
        opts = ["--profiles"]
        if alternate is not None:
            opts += ["--profile-file", str(alternate)]
        return run(*opts,*command,expected=expected)

    assert "Usage:" in run("--help")[0]
    assert "Speedra 2.0" in run("--version")[0]
    offline = run("--fixture",fixture,"--plain")[0]
    assert "OFFLINE FIXTURE" in offline and "118.00 Mbps" in offline and "12.75 ms" in offline
    encoded, diagnostics = run("--fixture", fixture, "--json")
    report = json.loads(encoded)
    assert diagnostics == "" and report["schema_version"] == 1
    assert report["source"] == "offline_fixture" and report["scope"] == "recording"
    assert report["status"] == "complete" and len(report["legs"]) == 1
    leg = report["legs"][0]
    assert leg["direction"] == "unspecified" and leg["status"] == "complete"
    assert leg["error_kind"] is None
    measurement = leg["measurement"]
    assert abs(measurement["sender_throughput_mbps"] - 118.00000015) < 1e-10
    assert measurement["rtt_ms"] == 12.75 and measurement["bytes"] == 73750000
    assert measurement["duration_seconds"] == 5.0 and measurement["retransmits"] == 2
    assert [row["ordinal"] for row in measurement["client_intervals"]] == [1, 2, 3, 4, 5]
    assert str(fixture) not in encoded and "127.0.0.1" not in encoded

    zero = root / "synthetic zero.json"
    zero.write_text(json.dumps({
        "start": {"test_start": {"reverse": 1}},
        "end": {"sum_sent": {"bits_per_second": 0, "bytes": 0, "seconds": 0, "retransmits": 0}},
        "intervals": [{"sum": {"bits_per_second": 0}}],
        "unrelated": "private marker",
    }), encoding="utf-8")
    encoded, _ = run("--fixture", zero, "--json")
    leg = json.loads(encoded)["legs"][0]
    assert leg["direction"] == "download" and leg["error_kind"] is None
    assert leg["measurement"] == {
        "sender_throughput_mbps": 0, "bytes": 0, "duration_seconds": 0,
        "rtt_ms": None, "retransmits": 0, "client_intervals": [{"ordinal": 1, "average_mbps": 0}],
    }
    assert "private marker" not in encoded
    malformed = root / "private malformed.json"
    malformed.write_text('{"private marker":', encoding="utf-8")
    for path, error_kind in [(malformed, "invalid_fixture"), (root / "missing", "fixture_read")]:
        encoded, diagnostics = run("--fixture", path, "--json", expected=2)
        report = json.loads(encoded)
        assert report["status"] == "failed" and report["scope"] == "recording"
        assert report["legs"][0]["status"] == "incomplete"
        assert report["legs"][0]["measurement"] is None
        assert report["legs"][0]["error_kind"] == error_kind
        assert "private marker" not in encoded and str(path) not in encoded
        assert "Result incomplete" in diagnostics
    for invalid in [("--json",), ("--fixture", fixture, "--plain", "--json"),
                    ("--interactive", "--json")]:
        out, diagnostics = run(*invalid, expected=2)
        assert out == "" and diagnostics
    assert profiles("list")[0].startswith("Local profiles: 0")
    assert not default.parent.exists(), "read-only default lookup created a directory"
    assert "No test started" in profiles("save","5201","Домашний узел")[0]
    assert json.loads(default.read_text(encoding="utf-8")) == {
        "version":1,"profiles":[{"port":5201,"name":"Домашний узел"}]}
    assert "No test started" in profiles("select","5201")[0]
    profiles("select","1234",expected=2)
    profiles("save","5201","renamed")
    profiles("save","5202","second")
    before = default.read_bytes()
    source = root/"old.json"
    source.write_text(json.dumps({"servers":[
        {"ip":"127.0.0.1","port":5201,"name":"duplicate existing"},
        {"ip":"127.0.0.1","port":5203,"name":"local import"},
        {"ip":"192.0.2.17","port":5204,"name":"external marker"},
        {"ip":"localhost","port":5205,"name":"dns marker"},
        {"ip":"127.0.0.1","port":"5206","name":"wrong type"},
    ]}),encoding="utf-8")
    old = source.read_bytes()
    preview = profiles("import-preview",source)[0]
    assert "1 local profiles" in preview and "skipped 3" in preview and "duplicates 1" in preview
    assert "external marker" not in preview and "192.0.2.17" not in preview
    assert default.read_bytes() == before and source.read_bytes() == old
    assert "1 local profiles" in profiles("import-apply",source)[0]
    assert source.read_bytes() == old
    assert [p["name"] for p in json.loads(default.read_text(encoding="utf-8"))["profiles"]] == [
        "renamed","second","local import"]
    alternate = root/"alternate"/"profiles.json"
    assert profiles("list",alternate=alternate)[0].startswith("Local profiles: 0")
    assert not alternate.parent.exists()
    profiles("save","5300","explicit profile",alternate=alternate)
    alternate.write_bytes(b'{"version":99,"profiles":[]}')
    bad=alternate.read_bytes()
    profiles("save","5300","no overwrite",alternate=alternate,expected=2)
    profiles("list",alternate=alternate,expected=2)
    assert alternate.read_bytes() == bad
    profiles("list",alternate="",expected=2)
    default.write_bytes(bad)
    assert "TTY" in run("--interactive","--profile-file",alternate,expected=2)[1]
    assert "OFFLINE FIXTURE" in run("--fixture",fixture,"--plain")[0]
    assert default.read_bytes() == bad and alternate.read_bytes() == bad and source.read_bytes() == old
print(f"Native {target} portable offline fixture/profile CLI smoke PASS")
