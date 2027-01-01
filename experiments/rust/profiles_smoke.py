"""Profile commands use only temporary roots, no child or network."""
import json
import os
import pathlib
import subprocess
import tempfile

os.chdir(pathlib.Path(__file__).resolve().parent)
binary = str(pathlib.Path("target/release/speedra-rust").resolve())

with tempfile.TemporaryDirectory() as temp:
    root = pathlib.Path(temp)
    # A PATH sentinel would reveal accidental iperf invocation. All roots are
    # injected; never read the real HOME or v1 files.
    marker = root / "spawned"
    probe = root / "iperf3"
    probe.write_text("#!/bin/sh\n: > " + str(marker) + "\nexit 99\n")
    probe.chmod(0o700)
    env = dict(os.environ, HOME=str(root / "home"), XDG_CONFIG_HOME=str(root / "xdg"),
               LOCALAPPDATA=str(root / "local"), USERPROFILE=str(root / "user"),
               PATH=f"{temp}:{os.environ['PATH']}")
    rust_dir = root / "xdg" / "speedra-rust"
    import sys
    if sys.platform == "darwin":
        rust_dir = root / "home" / "Library" / "Application Support" / "speedra-rust"
    default = rust_dir / "profiles.json"
    private_dest = root / "explicit" / "profiles.json"

    def run(*args, expected=0, override=False):
        cmd = [binary, "--profiles"]
        if override:
            cmd += ["--profile-file", str(private_dest)]
        result = subprocess.run([*cmd, *args], env=env, capture_output=True, timeout=3)
        assert result.returncode == expected, (cmd, args, result.stdout, result.stderr)
        assert not marker.exists(), "profile management launched iperf3"
        return result.stdout.decode()

    assert run("list").startswith("Local profiles: 0")
    assert not rust_dir.exists()
    assert "No test started" in run("save", "5201", "Домашний узел")
    assert json.loads(default.read_text()) == {"version":1,"profiles":[{"port":5201,"name":"Домашний узел"}]}
    assert "No test started" in run("select", "5201")
    run("select", "1234", expected=2)
    run("save", "5201", "renamed")
    run("save", "5202", "second")
    assert [p["port"] for p in json.loads(default.read_text())["profiles"]] == [5201,5202]
    first = default.read_bytes()
    source = root / "old.json"
    source.write_text(json.dumps({"servers":[
        {"ip":"127.0.0.1","port":5201,"name":"import override"},
        {"ip":"127.0.0.1","port":5203,"name":"local import"},
        {"ip":"192.0.2.17","port":5204,"name":"external marker"},
        {"ip":"127.0.0.1","port":5203,"name":"duplicate"},
        {"ip":"localhost","port":5205,"name":"dns name"},
        {"ip":"127.0.0.1","port":"5206","name":"wrong type"},
    ]}))
    old = source.read_bytes()
    preview = run("import-preview", str(source))
    assert "1 local profiles" in preview and "skipped 3" in preview and "duplicates 2" in preview
    assert "external marker" not in preview and "192.0.2.17" not in preview and "dns name" not in preview
    assert default.read_bytes() == first and source.read_bytes() == old
    assert "1 local profiles" in run("import-apply",str(source))
    assert source.read_bytes() == old
    assert [p["name"] for p in json.loads(default.read_text())["profiles"]] == ["renamed","second","local import"]
    assert run("list",override=True).startswith("Local profiles: 0")
    assert not private_dest.parent.exists()
    run("save","5300","explicit profile",override=True)
    assert private_dest.exists()
    private_dest.write_bytes(b'{"version":99,"profiles":[]}')
    bad=private_dest.read_bytes()
    run("save","5300","no overwrite",override=True, expected=2)
    run("list",override=True,expected=2)
    assert private_dest.read_bytes()==bad
    assert source.read_bytes()==old and not marker.exists()
print("Profile CLI smoke: injected roots, no side effects on read/preview, atomic save, strict import, valid/invalid config, no child PASS")
