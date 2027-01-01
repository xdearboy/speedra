# Speedra Rust lab

Experimental candidate for Speedra 2.0, built using native Rust and Ratatui.
The existing TypeScript application and its CI/releases stay unchanged. This
experimental package displays local iperf3 JSON recordings, and supports an
explicit, short, bounded test against your own IPv4 loopback server only. It
never contacts external addresses. No server is automatically installed or started.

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
./target/release/speedra-rust                 # interactive start menu
./target/release/speedra-rust --interactive
./target/release/speedra-rust --fixture fixtures/offline.json
./target/release/speedra-rust --fixture fixtures/offline.json --plain
./target/release/speedra-rust --fixture fixtures/offline.json --json
python3 smoke.py
python3 menu_smoke.py
python3 streaming_smoke.py
python3 dual_smoke.py
```

The default or explicit `--interactive` entry opens a TTY-only selection
menu. Choose Offline demo (bundled recorded fixture, no process or network)
or Own loopback (literal IPv4 127.0.0.1 only); nothing starts until Enter.
Up/Down/Tab switches the selection, and on loopback the port field accepts
only ASCII digits 1–65535 (Backspace deletes, Ctrl-U clears). Left/Right
cycles Upload (default), Download, or Both without starting anything. Invalid input
stays rejected until Backspace or Ctrl-U; a later digit cannot silently turn
an invalid edit into a valid port. On terminals that support bracketed paste,
pasting a complete valid port replaces the field but never starts a test.
Malformed/multiline pastes are rejected as a whole; the setting is restored
on exit. Terminals without bracketed paste cannot distinguish raw pasted
newlines from Enter, so type the port manually there. Enter validates
and starts the selected test. Esc from results returns to the menu; Esc from
an active loopback test cancels and waits for cleanup before returning to the
menu. q or Ctrl-C quits the interactive session, cancelling and reaping any
active worker. Each repeat gets a fresh cancellation flag; cancelled and failed
runs have no stale result. Timeout or ordinary loopback failure returns to the
menu with an error; a cleanup failure aborts the session.

The TUI shows total bandwidth, optional RTT, bytes, duration, optional
retransmits and the original interval order. Use arrows to page. In the
standalone fixture/loopback views, q/Esc/Ctrl-C exits; in interactive mode,
Esc goes back to the menu. Results includes a Ratatui chart of the **current
page's actual recorded intervals** (up to four), with original interval numbers
on X and a fixed zero-to-recording-maximum Mbps scale on Y (0–1 Mbps for
all-zero data, without changing samples). A single interval is a point; zero
values stay zero; an empty recording says no intervals. Wider
terminals have a side-by-side layout, tall/narrow windows stack results and chart,
and small terminals use the compact textual list. Resizing preserves the page.
The result chart uses final recorded samples; it is not simulated data.
Interactive loopback can also show an actual interval chart during the test.
It requires a TTY, or use `--plain` / `--json` for redirected output. Fixtures must be regular files containing UTF-8 iperf3 JSON, bounded
at 4 MiB. The example is clearly marked as synthetic, not a live benchmark.
Malformed interval rows are rejected rather than skipped; rates of zero are
valid. RTT is converted from microseconds to milliseconds. For parity with v1,
a present sender RTT takes precedence over receiver RTT, while nonpositive
RTT is unavailable (so a present zero sender RTT still displays n/a).

## Save a result from the TUI

On a completed result (including a partial Both result with a confirmed
Download), press **s** to open the JSON export form. The terminal must be at
least 40 columns by 12 rows. Type or paste a full absolute local file path
(up to 200 printable ASCII characters; no shell expansion or relative paths).
Press Enter to review the exact destination, then **F8** to create the new
file. Backspace on the review screen returns to editing. Esc returns to the
unchanged result; Ctrl-C quits. On resize below the minimum, review must be
repeated. A paste, Enter, navigation, or cancellation never writes a file.

The saved document is the same versioned schema as **--json**, including
the original recording/local-only provenance and confirmed partial legs.
No new test, automatic file, history, parent directory creation, or overwrite
occurs. Existing files and symlinks are refused; on an error, the result stays
available and the path can be edited. A secure temporary file in the selected
parent is flushed and synced before no-clobber publication; filesystems without
support for that operation may report a save error. A native terminal capable
of sending F8 is required. The result is retained only for the current view.

## Machine-readable results

Use `--json` as an explicit alternative to `--plain` for an offline fixture or
an existing explicit local loopback test. It does not open a TUI, create files,
read profiles, or retain history. The flags are mutually exclusive.

```sh
./target/release/speedra-rust --fixture fixtures/offline.json --json
# With your own persistent, IPv4-loopback-bound iperf3 server (see below):
./target/release/speedra-rust --loopback 5201 --both --json
```

A recognized JSON-mode invocation writes one newline-terminated JSON object
with schema version 1 to stdout; diagnostic messages go to stderr. For
example, an illustrative **offline recording**, not a live benchmark:

```json
{
  "schema_version": 1,
  "source": "offline_fixture",
  "scope": "recording",
  "status": "complete",
  "legs": [
    {
      "direction": "unspecified",
      "status": "complete",
      "measurement": {
        "sender_throughput_mbps": 0.0,
        "bytes": 0,
        "duration_seconds": 0.0,
        "rtt_ms": null,
        "retransmits": 0,
        "client_intervals": [{"ordinal": 1, "average_mbps": 0.0}]
      },
      "error_kind": null
    }
  ]
}
```

- `source` is `offline_fixture` (scope `recording`) or `live_loopback`
  (scope `local_only`, never an Internet speed). A fixture without reverse
  metadata has `direction: "unspecified"`. The two explicit live directions
  are `download` and `upload`; Both always reports them in that order.
- A complete leg contains the actual sender throughput in decimal Mbps
  (bits/s divided by 1,000,000), bytes, duration in seconds, RTT in ms if
  available, retransmit count if supplied, and actual client interval
  averages with their original one-based ordinals. Missing optional metrics
  are JSON null; numeric zero is preserved (nonpositive RTT remains unavailable
  under the shared parser's v1-compatible semantics). No averaging across legs,
  extrapolated metrics, or fabricated intervals.
- Overall `status` is `complete`, `partial`, `failed` or `cancelled`. Each
  leg is `complete`, `incomplete` (requested but no confirmed result), or
  `not_started`. Incomplete or unstarted legs have `measurement: null`.
  Both preserves an already confirmed Download result if Upload is unsuccessful;
  overall status is then `partial` even if the second leg was cancelled.
  If Download fails, Upload is marked not started. No raw provisional samples
  are included.
- `error_kind` is null for complete/unstarted legs and a categorical error
  for incomplete ones (one of `invalid_fixture`, `fixture_read`,
  `signal_setup`, `process_io`, `process_spawn`, `output_limit`, `timeout`,
  `cancelled`, `process_exit`, `invalid_result`, `invalid_stream`, `cleanup`).
  Raw iperf3 error strings/JSON, endpoints, profile names and source paths
  are not exported.
- Exit 0 means complete; exit 2 means partial, failed or cancelled. Invalid
  CLI syntax has no JSON stdout and exits 2 with diagnostics. A missing,
  unreadable, unsupported or oversized fixture returns a structured
  `fixture_read` error, and malformed recording JSON returns
  `invalid_fixture`. These are still recording scope, not a live test.
  Signal setup or process errors use the categorical schema. A closed stdout
  pipe does not panic; other I/O failures remain errors.

## Explicit local loopback mode

With iperf3 3.18 (the tested version) installed on your PATH, start your own
one-off server in a separate terminal, bound to IPv4 loopback:

```sh
iperf3 -s -1 -B 127.0.0.1 -p 5201
```

Then, from `experiments/rust`, run a local test:

```sh
./target/release/speedra-rust --loopback 5201
# or, on a fresh one-off server:
./target/release/speedra-rust --loopback 5201 --plain
# on a fresh one-off server, select only reverse/download:
./target/release/speedra-rust --loopback 5201 --download
# optional --plain after --download (or --upload)
```

This mode accepts only a port (1–65535), optional explicit
`--upload` / `--download` / `--both`, and `--plain` or `--json`, always uses the literal target
`127.0.0.1`, and requests a single TCP stream for two seconds at 10 Mbit/s.
It invokes a trusted iperf3 executable from PATH directly without a shell or
arbitrary arguments. That rate is a requested pacing limit, not a measured
Internet speed or a strict per-packet bandwidth cap. Upload is client-to-server;
Download requests iperf3 reverse mode (-R), server-to-client. One selected leg per invocation by default; no automatic second or simultaneous
bidirectional test. Use a fresh owned one-off server for each single direction.

For an explicitly selected **Both** test, use your own persistent server (no
`-1`), bound to the same loopback address, and stop it after the test:

```sh
iperf3 -s -B 127.0.0.1 -p 5201
# in another terminal:
./target/release/speedra-rust --loopback 5201 --both
# or --both --plain for text output
```

Both runs Download then Upload sequentially, with one active child at most.
Each leg retains the existing two-second / one-stream / requested 10 Mbit/s
bounds and gets a fresh progress snapshot. No next leg follows failure,
cancellation or timeout of the first; if the second fails or is cancelled,
the completed first result is retained in a **Partial / incomplete** card
and plain output is nonzero. A one-off server intentionally cannot serve
both legs. No rates are averaged or estimated. In the combined results card
arrows select the individual client-interval chart in wide terminals.
Each leg has an independent bounded probe/test/cleanup budget (2/8/2 seconds
where applicable); the sequence contains at most two legs. Final throughput is sender-side
(end.sum_sent), while live/client interval averages are measured at the client.
When start.test_start.reverse is present, validate numeric 0/1 and reject a
mismatch to the requested direction. Offline recordings without that metadata
have unspecified direction. Never point it at a
forwarded/proxied local port intended to reach an external network.

Before an interactive connection the program runs the local executable's bounded
`--help` probe. If both `--json-stream` and `--forceflush` are advertised
(verified with iperf3 3.18), it starts exactly one streaming run. A classic
iperf3 lacking those flags uses `-J` final-only from the start; no failed stream
is retried and no speed is estimated. During streaming, only actual complete
interval events update the latest interval average and last-four chart, with
original ordinal and observed zero-to-max Mbps labels. Omitted warm-up samples
are excluded and retain ordinal gaps. At completion a successful, fully
drained and validated end event becomes the final result. Classic, `--plain` and `--json`
still use final iperf3 JSON; successful final results are labeled **LIVE LOOPBACK**.
The local capability probe has its own 2-second timeout before the 8-second run.
`q`, `Esc` or Ctrl-C cancel the live TUI; Ctrl-C cancels plain mode. The
adapter drains stdout and stderr concurrently (4 MiB / 64 KiB limits), kills
and waits for the child (bounded reap timeout of two seconds) on timeout (8 seconds), cancellation or capture error,
and rejects malformed output or an unsuccessful exit. On a failed exit, only
a bounded, escaped stream error or top-level JSON `error` diagnostic (or stderr
fallback) is displayed; partial results are never accepted as success. Cancellation or failure returns a nonzero exit status without a misleading
result in standalone mode; interactive menu cancellation may return to the menu.
A partially completed explicitly selected Both test reports only completed
per-leg results and never reports overall success. Fatal process kill
or OS failure is outside the graceful cleanup guarantee.

To exercise real local CLI and TUI streaming-before-result/completion/cancellation with own one-off
servers (Python 3 on Linux/macOS, iperf3 installed):

```sh
python3 loopback_smoke.py      # includes menu cancel/repeat, dual/partial and dual PTY
```

## Saved local profiles (CLI, TUI picker and editor)

Profiles are maintained independently of v1. Import remains explicit CLI-only;
the interactive menu reads a validated snapshot and writes only on an explicit
confirmed save. No profile operation launches iperf3,
opens a connection, does DNS, or automatically starts any test. CLI select
prints a local port for a separate, explicit `--loopback` command.

In the menu, press **F2** to view the read-only saved local profiles;
Up/Down and PageUp/PageDown navigate, Home/End reach the boundaries,
Space applies the highlighted profile to Own loopback, and Esc returns
without changing the menu. Enter inside the picker is deliberately a
no-op. A second, separate Enter in the main menu starts the test using its
existing Upload/Download/Both selection. Default Offline is unchanged.
Manual port editing clears the displayed profile name. The picker clips
long names and provides paging; resize to at least 40×12 for menu/picker.
Below that minimum, editing, applying, navigating, and starting are disabled
until a usable frame is rendered; Esc/back and quit still work.
A malformed/unreadable store shows a bounded generic warning and leaves
manual mode available, without exposing raw config or path contents.
With Own loopback selected and a valid port, **F3** opens the local profile
editor to add a name or rename the profile for that port. Type or paste a
valid name (Backspace/Ctrl-U to edit), **F4** reviews the exact new name and
port, then a separate **F5** confirms save. Esc cancels; Enter never starts
anything while editing or reviewing. This does not change direction or
delete profiles. Existing names require the same explicit confirmation before
replacement; after a successful save the picker refreshes. If configuration
changes since menu startup/last save or becomes unreadable, save fails without
overwriting; restart the menu to reload it.

The profile snapshot is loaded only when entering the TTY interactive path
(not help/version/fixture/plain/direct loopback). For an explicit alternate
file use `--interactive --profile-file FILE`; selection does not persist
anything. The v1 source is never loaded automatically.

```sh
./target/release/speedra-rust --profiles list
./target/release/speedra-rust --profiles save 5201 "My own local server"
./target/release/speedra-rust --profiles select 5201
./target/release/speedra-rust --profiles import-preview /path/to/old/servers.json
./target/release/speedra-rust --profiles import-apply /path/to/old/servers.json
# Explicit alternate file, useful for isolated testing:
./target/release/speedra-rust --profiles --profile-file /tmp/speedra-test/profiles.json list
python3 profiles_smoke.py
./target/release/speedra-rust --interactive --profile-file /tmp/speedra-test/profiles.json
python3 profile_picker_smoke.py
python3 profile_editor_smoke.py  # Unix PTY, temporary profile files only
```

Default paths are separate Rust-owned `speedra-rust/profiles.json` under:

- Linux: absolute, nonempty `XDG_CONFIG_HOME`, otherwise `$HOME/.config`.
- macOS: absolute `$HOME/Library/Application Support`.
- Windows: absolute `LOCALAPPDATA`, otherwise
  `USERPROFILE/AppData/Local`.

Missing/relative bases are not treated as the current directory; use an
explicit file if no valid base exists. The schema is
`{"version":1,"profiles":[{"port":5201,"name":"My local server"}]}`.
The host is *always* implicit literal 127.0.0.1. Ports must be numeric
1–65535; names are 1–64 non-whitespace-only plain characters (max 256 UTF-8
bytes, no surrounding whitespace, control or bidi characters). At most 64
records and 128 KiB per JSON file are accepted. Saving an existing port
updates the name in place; new ports append. A corrupt, oversized, future
schema, nonregular or symlinked file is an error, never an empty store to
overwrite. Missing file reads return empty and do not create files or folders.

Only explicit CLI save/import-apply or the TUI F4/F5 confirmation can write. The writer holds a separate
create-new lock file (sidecar suffix `.lock`) across the transaction,
validates existing bytes, then uses a secure same-parent named temporary
file (0600 on Unix) and flush/sync before atomic replacement. Ordinary
concurrent edits are checked again before replacement; cooperating writers
are excluded by the lock. A stale lock after a crash must be inspected and
removed manually when no writer is active. Atomic replacement assumes local
filesystem semantics; parent-directory durability after sudden power loss,
hostile local processes racing path changes, ancestor symlink attacks, and
native macOS/Windows locking/rename behavior have not been independently
tested. These are profiles, not secrets.

Import reads only the explicit v1 file with a `servers` array. The source
is never written, renamed, or probed. Only rows with exact literal
`ip: "127.0.0.1"`, integer port and valid name can be added. DNS names,
other hosts, and malformed records are counted as skipped without listing
them. The first valid new port wins; existing ports and names are preserved;
duplicates and capacity skips are counted. Preview is read-only and apply
runs only when explicitly selected. Old external-server configuration is
deliberately not imported into this local-only experiment.

## Native experimental CI

The independent workflow `.github/workflows/rust-lab-ci.yml` runs only on
relevant pushes to `experiment/rust-v2`. It checks GitHub-hosted Linux x64,
macOS ARM64, and Windows x64 runner hosts and builds/tests the corresponding
native targets with the pinned Rust toolchain. It runs format, locked Clippy,
locked unit tests, locked release build, and the portable offline CLI/profile
smoke. Actions are full-SHA pinned; checkout permissions are read-only and
the workflow does not publish artifacts/packages/releases, install iperf3,
or run a live network measurement. Existing TypeScript workflows remain
separate and unchanged.

To run the portable smoke on a matching native host, replace the target with
your host triple (Linux example):

```sh
cargo build --locked --release --target x86_64-unknown-linux-gnu
python3 portable_smoke.py --target x86_64-unknown-linux-gnu
```

The script verifies the Rust host/native architecture and exercises redirected
fixture output, temporary profile paths, Unicode, validation, and explicit
non-networking import on each platform. Existing PTY scripts are optional
Unix-only checks, not part of this matrix. A green native Windows CI does
not establish interactive ConPTY behavior; a green native macOS build does
not establish a live iperf3 test. Check actual run results per platform before
claiming support.

## Validation and limitations

Parser tests cover fractional/zero bandwidth, optional RTT/receiver fallback,
invalid and missing fields, malformed interval rows, trailing data and invalid
UTF-8 even in unknown fields. The
Ratatui TestBackend exercises original interval numbering, pagination, chart
bounds for zero/equal/empty/tiny/large values, resize and compact layout;
PTY smoke exercises actual routing, resize, exit and alternate-screen restoration.
Menu reducer and TTY smoke exercise explicit Enter, malformed port validation,
offline repeat and navigation without launching even a sentinel iperf3 process.
Runner tests use direct fake subprocesses to check both output pipes, overflow,
missing executable, timeout, cancellation, reaping and nonzero exit handling.
The streaming decoder validates complete UTF-8 NDJSON lines, start/interval/end
ordering, finite rates, omitted indices, stream/line/sample caps, nonzero exits
and error events. A staged fake executable smoke checks a zero interval chart
before final results, cancellation, errors and pre-probed classic fallback.

The experiment does not yet include an external server registry, geolocation,
install tooling, external
measurements, release or deployments. Only Linux x86-64 with iperf3 3.18 was
exercised for the live local path. Do not compare this small prototype's startup or binary size with the
feature-complete original as if they were equivalent applications.
