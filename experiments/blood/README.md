# Speedra Blood lab

A small, native proof of concept for a possible Speedra 2.0. The stable TypeScript
application, release workflow, and package format stay unchanged. This **is not a
replacement** for the released tool: it only displays local, prerecorded iperf3
JSON results and never performs a network test or calls an external service.

## Build and run

Use the official [Blood 0.0.30 release](https://github.com/anomalyco/blood/releases/tag/v0.0.30),
a supported Linux/macOS host, and Clang 16+ on x86-64 or Clang 18+
on non-Windows arm64 (Apple Clang 17+ on macOS arm64). Verify the official downloaded archive
against its `SHA256SUMS.txt` before installing. Blood is pre-alpha; pin the exact
compiler (0.0.30) and resolved package lock. Linux x86-64 requires x86-64-v3/AVX2 on
this Blood release; macOS targets Apple Silicon, macOS 15+. Windows remains
experimental and has not been tested for this lab. Do not rely on Blood's unaudited
crypto/TLS for production.

From the repository root:

```sh
cd experiments/blood
blood --version                 # expected 0.0.30
blood --frozen check
blood --frozen test
blood --frozen lint
blood --frozen build -o speedra-blood
./speedra-blood --version
./speedra-blood --fixture fixtures/offline.json
./speedra-blood --fixture fixtures/offline.json --plain
python3 smoke.py
```

The manifest only grants the official `tui` and `terminal` packages the terminal
and environment access needed by the supported native TUI; the lock file pins the
resolved dependencies to the 0.0.30 release commit. Keep the lock in version control;
no network APIs, subprocess execution or external host test functionality is used.

The interactive application displays total throughput, RTT if present, bytes,
duration, retransmits if present and paginated interval throughput. `Tab` moves
focus, `Enter` selects Previous/Next, and `q` or Ctrl-C exits. It refuses to open the
TUI when stdin or stdout is redirected; `--plain` is the noninteractive path.
Fixtures must be UTF-8 regular files, up to 4 MiB. The built-in example is synthetic
and clearly labelled offline; no address is displayed or contacted.

## Acceptance checks

- Fractional and zero throughput; Mbps conversion, optional RTT (including receiver fallback), bytes, seconds, and retransmits.
- Invalid JSON, missing required data and invalid interval rows fail rather than being silently omitted or reporting a false zero. Valid interval order and zero values are preserved.
- Headless TUI state and pagination; native CLI status, malformed fixtures, file size bound, real pseudo-terminal rendering and restoration on `q`/Ctrl-C (Python 3 smoke tests).

## Scope and next decisions

- No live `iperf3` process, server registry, server selection, geolocation, configuration,
  installer, network benchmarking, or release/deployment support yet.
- The first build is smaller than the existing full Speedra executable, but this lab
  deliberately implements only a fraction of v1, so that is not evidence that a
  full port will be smaller or faster. No speed-test throughput comparisons are valid
  until feature parity is established and tests are run locally under controlled conditions.
- Next: a local-only controlled loopback iperf3 process adapter with timeout/cancellation,
  then server selection, settings, and measurable parity, subject to owner approval.
