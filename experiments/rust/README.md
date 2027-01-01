# Speedra Rust lab

Experimental candidate for Speedra 2.0, built using native Rust and Ratatui.
The existing TypeScript application and its CI/releases stay unchanged. This
initial increment only displays local iperf3 JSON recordings and performs no
network requests or network tests.

## Build and run

The reproducible toolchain pin is Rust 1.101.0, including rustfmt and Clippy.
Install from [official Rust distributions](https://www.rust-lang.org/tools/install).
The `Cargo.lock` pins the dependency graph; use `--locked` for all commands.
Ratatui 0.30.2 and Crossterm 0.29.0 are explicitly pinned. The declared 1.88
minimum follows Ratatui's minimum, but only Rust 1.101.0 on Linux x86-64 has
been exercised locally; macOS/Windows and actual minimum-version builds
are not established yet.

From the repository root:

```sh
cd experiments/rust
cargo fmt --check
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
cargo build --locked --release
./target/release/speedra-rust --fixture fixtures/offline.json
./target/release/speedra-rust --fixture fixtures/offline.json --plain
python3 smoke.py
```

The TUI shows total bandwidth, optional RTT, bytes, duration, optional
retransmits and the original interval order. Use arrows to page and `q`,
`Esc` or Ctrl-C to exit. It requires a TTY, or use `--plain` for redirected
output. Fixtures must be regular files containing UTF-8 iperf3 JSON, bounded
at 4 MiB. The example is clearly marked as synthetic, not a live benchmark.
Malformed interval rows are rejected rather than skipped; rates of zero are
valid. RTT is converted from microseconds to milliseconds. For parity with v1,
a present sender RTT takes precedence over receiver RTT, while nonpositive
RTT is unavailable (so a present zero sender RTT still displays n/a).

## Validation and limitations

Parser tests cover fractional/zero bandwidth, optional RTT/receiver fallback,
invalid and missing fields, malformed interval rows, trailing data and invalid
UTF-8 even in unknown fields. The
Ratatui TestBackend exercises original interval numbering and pagination;
PTY smoke exercises actual routing, exit and alternate-screen restoration.

The experiment does not yet include a live iperf3 subprocess adapter, server
selection or registry, geolocation, configuration, install tooling, external
measurements, release or deployments. A later loopback-only process adapter
must bound runtime/output, support cancellation, drain output and reap the
child. Do not compare this small prototype's startup or binary size with the
feature-complete original as if they were equivalent applications.
