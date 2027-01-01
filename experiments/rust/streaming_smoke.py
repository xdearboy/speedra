"""Fake staged iperf executable; validates actual process/UI event handling, no network."""
import os
import pty
import select
import signal
import struct
import termios
import fcntl
import errno
import time
import tempfile
import sys
import json
from pathlib import Path

os.chdir(Path(__file__).resolve().parent)
binary=str(Path("target/release/speedra-rust").resolve())
FAKE = r'''
import os,sys,json,time
from pathlib import Path
trace=Path(os.environ["SPEEDRA_STREAM_TRACE"])
mode=os.environ["SPEEDRA_STREAM_MODE"]
with trace.open("a") as out: out.write(json.dumps(sys.argv[1:])+"\n")
if sys.argv[1:]==["--help"]:
    print("--forceflush", "--json-stream" if mode!="classic" else "-J")
    raise SystemExit(0)
base=["-c","127.0.0.1","-p","5201","-t","2","-P","1","-b","10M"]
if mode=="classic":
    assert sys.argv[1:]==base+["-J"]
    time.sleep(.65)
    print(json.dumps({"end":{"sum_sent":{"bits_per_second":12500000,"bytes":1000,"seconds":2}},"intervals":[{"sum":{"bits_per_second":12500000}}]}))
    raise SystemExit(0)
assert sys.argv[1:]==base+["--json-stream","--forceflush"]
Path(os.environ["SPEEDRA_STREAM_PID"]).write_text(str(os.getpid()))
def send(event,data): print(json.dumps({"event":event,"data":data}),flush=True)
send("start",{})
time.sleep(.35)
send("interval",{"sum":{"bits_per_second":0,"omitted":False}})
time.sleep(.8)
if mode=="error":
    send("error","staged failure")
    send("end",{})
    raise SystemExit(4)
send("interval",{"sum":{"bits_per_second":12500000,"omitted":False}})
send("end",{"sum_sent":{"bits_per_second":6250000,"bytes":1000,"seconds":2}})
Path(os.environ["SPEEDRA_STREAM_END"]).touch()
raise SystemExit(0)
'''


def drain(fd):
    out=bytearray()
    while True:
        try: chunk=os.read(fd,65536)
        except BlockingIOError: break
        except OSError as err:
            if err.errno==errno.EIO: break
            raise
        if not chunk: break
        out.extend(chunk)
    return bytes(out)


def has_points(data):
    return any("\u2801" <= ch <= "\u28ff" for ch in data.decode("utf-8",errors="ignore"))


def exercise(path,mode,cancel=False):
    trace=path/f"trace-{mode}-{cancel}"
    pidfile=path/f"pid-{mode}-{cancel}"
    endfile=path/f"end-{mode}-{cancel}"
    pid,fd=pty.fork()
    if pid==0:
        os.environ.update(TERM="xterm-256color",PATH=str(path),SPEEDRA_STREAM_MODE=mode,SPEEDRA_STREAM_TRACE=str(trace),SPEEDRA_STREAM_PID=str(pidfile),SPEEDRA_STREAM_END=str(endfile))
        os.execv(binary,[binary,"--loopback","5201"])
    fcntl.ioctl(fd,termios.TIOCSWINSZ,struct.pack("HHHH",24,80,0,0))
    os.set_blocking(fd,False)
    out=b""
    saw_sample=False
    sent=False
    status=None
    try:
        deadline=time.monotonic()+10
        while time.monotonic()<deadline:
            if select.select([fd],[],[],.1)[0]:
                out+=drain(fd)
            if not saw_sample and b"Latest" in out and b"0.00 Mbps" in out and has_points(out) and b"Throughput" not in out:
                saw_sample=True
                if cancel:
                    os.write(fd,b"q")
                    sent=True
            if not sent and not cancel and mode!="error" and b"Throughput" in out:
                os.write(fd,b"q")
                sent=True
            waited,result=os.waitpid(pid,os.WNOHANG)
            if waited:
                status=result
                out+=drain(fd)
                break
        assert status is not None, repr(out[-1500:])
        assert b"\x1b[?1049l" in out, "terminal restoration"
        calls=[json.loads(line) for line in trace.read_text().splitlines()]
        assert len(calls)==2 and calls[0]==["--help"], calls
        assert calls[1][:10]==["-c","127.0.0.1","-p","5201","-t","2","-P","1","-b","10M"]
        if mode=="classic":
            assert status==0 and b"Throughput" in out and not saw_sample
            assert b"classic" in out and calls[1][10:]==["-J"]
        else:
            assert saw_sample, "actual staged zero interval and chart not rendered before final result"
            assert calls[1][10:]==["--json-stream","--forceflush"]
            if cancel:
                assert status!=0 and b"cancelled" in out and b"Throughput" not in out
                assert not endfile.exists(), "cancelled fake process emitted late end"
            elif mode=="error":
                assert status!=0 and b"JSON error" in out and b"Throughput" not in out
            else:
                assert status==0 and b"Throughput" in out and endfile.exists()
    finally:
        if status is None:
            try: os.kill(pid,signal.SIGKILL)
            except ProcessLookupError: pass
            os.waitpid(pid,0)
        os.close(fd)


with tempfile.TemporaryDirectory() as tmp:
    path=Path(tmp)
    fake=path/"iperf3"
    fake.write_text(f"#!{sys.executable}\n"+FAKE)
    fake.chmod(0o700)
    exercise(path,"stream")
    exercise(path,"stream",cancel=True)
    exercise(path,"error")
    exercise(path,"classic")
print("Staged subprocess smoke passed: real arrived zero sample/graph before result, cancellation/error no success, preflight fallback final-only, one invocation each.")
