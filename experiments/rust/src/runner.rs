//! A bounded, explicit IPv4 loopback-only process adapter. No shell, DNS or public targets.
use crate::{
    parser::{self, Direction, Stats},
    stream::{DecodeError, Sample, StreamDecoder},
};
use std::{
    fmt,
    future::Future,
    io,
    process::{ExitStatus, Stdio},
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::{Child, ChildStdout, Command},
    time::{self, Instant},
};

pub const RUN_TIMEOUT: Duration = Duration::from_secs(8);
const CLEANUP_TIMEOUT: Duration = Duration::from_secs(2);
const STDOUT_LIMIT: usize = 4 * 1024 * 1024;
const STDERR_LIMIT: usize = 64 * 1024;

#[derive(Debug)]
pub enum RunError {
    Io(io::Error),
    Spawn(io::Error),
    Overflow(&'static str),
    Timeout,
    Cancelled,
    Exit(ExitStatus, String),
    Parse(parser::ParseError),
    Stream(String),
    Cleanup(io::Error),
}
impl fmt::Display for RunError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(out, "iperf3 process I/O failed: {err}"),
            Self::Spawn(err) => write!(
                out,
                "Could not launch iperf3 (install it and check PATH): {err}"
            ),
            Self::Overflow(pipe) => write!(out, "iperf3 {pipe} exceeded the capture limit"),
            Self::Timeout => write!(out, "Loopback test timed out; child stopped"),
            Self::Cancelled => write!(out, "Loopback test cancelled; no result"),
            Self::Exit(status, detail) if detail.is_empty() => {
                write!(out, "iperf3 failed: {status}")
            }
            Self::Exit(status, detail) => write!(out, "iperf3 failed: {status}; {detail}"),
            Self::Parse(err) => write!(out, "iperf3 returned unusable JSON: {err}"),
            Self::Stream(err) => write!(out, "iperf3 stream failed: {err}"),
            Self::Cleanup(err) => write!(out, "Could not confirm iperf3 cleanup: {err}"),
        }
    }
}
impl std::error::Error for RunError {}

struct Captured<T = Vec<u8>> {
    status: ExitStatus,
    stdout: T,
    stderr: Vec<u8>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StreamMode {
    #[default]
    Probing,
    Classic,
    Streaming,
}

#[derive(Default)]
pub struct LiveProgress {
    mode: AtomicU8,
    samples: Mutex<Vec<Sample>>,
}
impl LiveProgress {
    fn set_mode(&self, mode: StreamMode) {
        self.mode.store(
            match mode {
                StreamMode::Probing => 0,
                StreamMode::Classic => 1,
                StreamMode::Streaming => 2,
            },
            Ordering::Release,
        );
    }
    fn publish(&self, samples: &[Sample]) {
        // Coalesced bounded snapshot, never block the worker on an unresponsive UI.
        if let Ok(mut snapshot) = self.samples.try_lock() {
            snapshot.clear();
            snapshot.extend_from_slice(samples);
        }
    }
    pub fn snapshot(&self, previous: &mut Vec<Sample>) -> StreamMode {
        if let Ok(snapshot) = self.samples.try_lock() {
            previous.clone_from(&snapshot);
        }
        match self.mode.load(Ordering::Acquire) {
            1 => StreamMode::Classic,
            2 => StreamMode::Streaming,
            _ => StreamMode::Probing,
        }
    }
}

fn command(port: u16, direction: Direction) -> Command {
    command_mode(port, direction, false)
}
fn command_mode(port: u16, direction: Direction, streaming: bool) -> Command {
    let mut cmd = Command::new("iperf3");
    // Fixed literal target, one TCP stream, two seconds at a requested 10 Mbit/s.
    // No caller-supplied host, flags, executable path or shell interpretation.
    cmd.args([
        "-c",
        "127.0.0.1",
        "-p",
        &port.to_string(),
        "-t",
        "2",
        "-P",
        "1",
        "-b",
        "10M",
    ]);
    if direction == Direction::Download {
        cmd.arg("-R");
    }
    if streaming {
        cmd.args(["--json-stream", "--forceflush"]);
    } else {
        cmd.arg("-J");
    }
    cmd
}

async fn read_bounded(
    mut reader: impl AsyncRead + Unpin,
    limit: usize,
    pipe: &'static str,
) -> Result<Vec<u8>, RunError> {
    let mut result = Vec::new();
    let mut buf = [0; 8192];
    loop {
        let n = reader.read(&mut buf).await.map_err(RunError::Io)?;
        if n == 0 {
            return Ok(result);
        }
        if n > limit - result.len() {
            return Err(RunError::Overflow(pipe));
        }
        result.extend_from_slice(&buf[..n]);
    }
}

async fn wait_cancel(cancel: &AtomicBool) {
    while !cancel.load(Ordering::Acquire) {
        time::sleep(Duration::from_millis(25)).await;
    }
}

async fn terminate(child: &mut Child) -> io::Result<()> {
    if child.try_wait()?.is_none() {
        // If the process exited between try_wait and start_kill, reap it instead.
        if let Err(err) = child.start_kill()
            && child.try_wait()?.is_none()
        {
            return Err(err);
        }
        time::timeout(CLEANUP_TIMEOUT, child.wait())
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "child reap timed out"))??;
    }
    Ok(())
}

async fn capture(
    cmd: Command,
    cancel: &AtomicBool,
    timeout: Duration,
    out_limit: usize,
    err_limit: usize,
) -> Result<Captured, RunError> {
    capture_with(cmd, cancel, timeout, err_limit, |stdout| {
        read_bounded(stdout, out_limit, "stdout")
    })
    .await
}

async fn capture_with<T, F, Fut>(
    mut cmd: Command,
    cancel: &AtomicBool,
    timeout: Duration,
    err_limit: usize,
    read_stdout: F,
) -> Result<Captured<T>, RunError>
where
    F: FnOnce(ChildStdout) -> Fut,
    Fut: Future<Output = Result<T, RunError>>,
{
    if cancel.load(Ordering::Acquire) {
        return Err(RunError::Cancelled);
    }
    let deadline = Instant::now() + timeout;
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = cmd.spawn().map_err(RunError::Spawn)?;
    let Some(stdout) = child.stdout.take() else {
        terminate(&mut child).await.map_err(RunError::Cleanup)?;
        return Err(RunError::Io(io::Error::other("stdout pipe unavailable")));
    };
    let Some(stderr) = child.stderr.take() else {
        drop(stdout);
        terminate(&mut child).await.map_err(RunError::Cleanup)?;
        return Err(RunError::Io(io::Error::other("stderr pipe unavailable")));
    };
    let outcome = {
        // Drive both reads concurrently with wait; no writer can deadlock on a full pipe.
        let complete = async {
            let (status, stdout, stderr) = tokio::try_join!(
                async { child.wait().await.map_err(RunError::Io) },
                read_stdout(stdout),
                read_bounded(stderr, err_limit, "stderr"),
            )?;
            Ok(Captured {
                status,
                stdout,
                stderr,
            })
        };
        tokio::select! {
            biased;
            _ = wait_cancel(cancel) => Err(RunError::Cancelled),
            _ = time::sleep_until(deadline) => Err(RunError::Timeout),
            result = complete => result,
        }
    };
    // Dropping `complete` closes both readers. Always wait/reap on failure; no
    // detached reader tasks or unbounded output buffers survive cancellation.
    if outcome.is_err() {
        terminate(&mut child).await.map_err(RunError::Cleanup)?;
    }
    if cancel.load(Ordering::Acquire) && outcome.is_ok() {
        return Err(RunError::Cancelled);
    }
    outcome
}

fn safe_detail(text: &str) -> String {
    // Never display raw controls or a partial escape; limit escaped text to 300 bytes.
    let mut out = String::new();
    for ch in text.trim().chars() {
        let escaped = ch.escape_default().to_string();
        if out.len() + escaped.len() > 297 {
            out.push_str("...");
            break;
        }
        out.push_str(&escaped);
    }
    out
}

fn failure_detail(captured: &Captured) -> String {
    #[derive(serde::Deserialize)]
    struct Failure {
        error: Option<String>,
    }
    // Classic iperf3 -J may put its diagnostic in a top-level `error` on
    // stdout rather than stderr. Only extract that field from a complete
    // UTF-8 JSON object, never treat failure output as successful stats.
    let diagnostic = std::str::from_utf8(&captured.stdout)
        .ok()
        .filter(|text| text.trim_start().starts_with('{'))
        .and_then(|text| serde_json::from_str::<Failure>(text).ok())
        .and_then(|failure| failure.error)
        .map(|error| safe_detail(&error));
    if let Some(detail) = diagnostic.filter(|detail| !detail.is_empty()) {
        return format!("JSON error: {detail}");
    }
    let stderr = safe_detail(&String::from_utf8_lossy(&captured.stderr));
    if stderr.is_empty() {
        String::new()
    } else {
        format!("stderr: {stderr}")
    }
}

fn parse_output(captured: Captured) -> Result<Stats, RunError> {
    if !captured.status.success() {
        return Err(RunError::Exit(captured.status, failure_detail(&captured)));
    }
    parser::parse(&captured.stdout).map_err(RunError::Parse)
}

fn parse_directed_output(captured: Captured, direction: Direction) -> Result<Stats, RunError> {
    let stats = parse_output(captured)?;
    parser::check_direction(stats.direction, direction).map_err(RunError::Parse)?;
    Ok(stats)
}

fn supports_stream(help: &[u8]) -> bool {
    let Ok(help) = std::str::from_utf8(help) else {
        return false;
    };
    let has = |option| help.split_ascii_whitespace().any(|token| token == option);
    has("--json-stream") && has("--forceflush")
}

fn stream_error(err: DecodeError) -> RunError {
    match err {
        DecodeError::Iperf(detail) => {
            RunError::Stream(format!("JSON error: {}", safe_detail(&detail)))
        }
        other => RunError::Stream(safe_detail(&other.to_string())),
    }
}

async fn read_stream(
    mut reader: impl AsyncRead + Unpin,
    progress: &LiveProgress,
    cancel: &AtomicBool,
    direction: Direction,
) -> Result<StreamDecoder, RunError> {
    let mut decoder = StreamDecoder::expecting(direction);
    let mut buffer = [0; 8192];
    loop {
        if cancel.load(Ordering::Acquire) {
            return Err(RunError::Cancelled);
        }
        let count = reader.read(&mut buffer).await.map_err(RunError::Io)?;
        if count == 0 {
            return Ok(decoder);
        }
        decoder
            .push(&buffer[..count], |samples| {
                if !cancel.load(Ordering::Acquire) {
                    progress.publish(samples);
                }
            })
            .map_err(stream_error)?;
    }
}

fn finalize_stream(captured: Captured<StreamDecoder>) -> Result<Stats, RunError> {
    if !captured.status.success() {
        let detail = safe_detail(&String::from_utf8_lossy(&captured.stderr));
        return Err(RunError::Exit(
            captured.status,
            if detail.is_empty() {
                detail
            } else {
                format!("stderr: {detail}")
            },
        ));
    }
    captured.stdout.finish().map_err(stream_error)
}

// Interactive mode checks only local executable help before starting exactly
// one connection. If either option is absent, use classic JSON final-only.
// No automatic retry after a failed stream.
pub fn run_live_loopback(
    port: u16,
    direction: Direction,
    cancel: &AtomicBool,
    progress: &LiveProgress,
) -> Result<Stats, RunError> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(RunError::Io)?;
    let result = rt.block_on(async {
        let mut probe = Command::new("iperf3");
        probe.arg("--help");
        let probe = capture(
            probe,
            cancel,
            Duration::from_secs(2),
            128 * 1024,
            STDERR_LIMIT,
        )
        .await?;
        if !probe.status.success() {
            return Err(RunError::Exit(probe.status, failure_detail(&probe)));
        }
        if supports_stream(&probe.stdout) {
            progress.set_mode(StreamMode::Streaming);
            let captured = capture_with(
                command_mode(port, direction, true),
                cancel,
                RUN_TIMEOUT,
                STDERR_LIMIT,
                |reader| read_stream(reader, progress, cancel, direction),
            )
            .await?;
            finalize_stream(captured)
        } else {
            progress.set_mode(StreamMode::Classic);
            capture(
                command(port, direction),
                cancel,
                RUN_TIMEOUT,
                STDOUT_LIMIT,
                STDERR_LIMIT,
            )
            .await
            .and_then(|captured| parse_directed_output(captured, direction))
        }
    })?;
    if cancel.load(Ordering::Acquire) {
        return Err(RunError::Cancelled);
    }
    Ok(result)
}

pub fn run_loopback(
    port: u16,
    direction: Direction,
    cancel: &AtomicBool,
) -> Result<Stats, RunError> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(RunError::Io)?;
    let stats = rt.block_on(async {
        capture(
            command(port, direction),
            cancel,
            RUN_TIMEOUT,
            STDOUT_LIMIT,
            STDERR_LIMIT,
        )
        .await
        .and_then(|captured| parse_directed_output(captured, direction))
    })?;
    if cancel.load(Ordering::Acquire) {
        return Err(RunError::Cancelled);
    }
    Ok(stats)
}

/// Every callback owns one completed (and reaped) leg. No second callback
/// follows a failed first leg; no concurrent children or retry.
pub struct DualResult<E> {
    pub download: Option<Stats>,
    pub upload: Option<Stats>,
    pub failure: Option<(Direction, E)>,
}
impl<E: fmt::Display> DualResult<E> {
    pub fn complete(&self) -> bool {
        self.download.is_some() && self.upload.is_some() && self.failure.is_none()
    }
    pub fn summary(&self, port: u16) -> String {
        let mut out = format!(
            "DUAL LOOPBACK 127.0.0.1:{port} (not internet speed)\nStatus: {}\n",
            if self.complete() {
                "Complete"
            } else if self.download.is_some() {
                "Partial"
            } else {
                "Failed / incomplete"
            }
        );
        for (dir, stats) in [
            (Direction::Download, &self.download),
            (Direction::Upload, &self.upload),
        ] {
            if let Some(stats) = stats {
                out.push_str(&format!(
                    "{}: Complete\n{}",
                    dir.label(),
                    stats.summary(parser::Source::Loopback(port, dir))
                ));
            } else if let Some((failed, err)) = &self.failure
                && *failed == dir
            {
                out.push_str(&format!("{}: Incomplete ({err})\n", dir.label()));
            } else {
                out.push_str(&format!("{}: Not started\n", dir.label()));
            }
        }
        out
    }
}
pub fn run_both_with<E>(mut leg: impl FnMut(Direction) -> Result<Stats, E>) -> DualResult<E> {
    let mut result = DualResult {
        download: None,
        upload: None,
        failure: None,
    };
    for dir in [Direction::Download, Direction::Upload] {
        match leg(dir) {
            Ok(stats) => match dir {
                Direction::Download => result.download = Some(stats),
                Direction::Upload => result.upload = Some(stats),
            },
            Err(err) => {
                result.failure = Some((dir, err));
                break;
            }
        }
    }
    result
}
pub fn run_both(port: u16, cancel: &AtomicBool) -> DualResult<RunError> {
    run_both_with(|dir| {
        if cancel.load(Ordering::Acquire) {
            Err(RunError::Cancelled)
        } else {
            run_loopback(port, dir, cancel)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }
    fn fake(mode: &str) -> Command {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args(["--exact", "runner::tests::fake_child", "--nocapture"])
            .env("SPEEDRA_TEST_CHILD", mode);
        cmd
    }
    // A fake direct subprocess, using the test binary itself (no shell or network).
    #[test]
    fn fake_child() {
        use std::io::Write;
        let Ok(mode) = std::env::var("SPEEDRA_TEST_CHILD") else {
            return;
        };
        if let Some(path) = std::env::var_os("SPEEDRA_TEST_PIDFILE") {
            std::fs::write(path, std::process::id().to_string()).unwrap();
        }
        match mode.as_str() {
            "both" => {
                std::io::stdout().write_all(&vec![b'a'; 100_000]).unwrap();
                std::io::stderr().write_all(&vec![b'b'; 100_000]).unwrap();
            }
            "wait" => std::thread::sleep(Duration::from_secs(10)),
            "fail" => {
                std::io::stderr().write_all(b"failure\x1b[2J").unwrap();
                std::process::exit(7);
            }
            _ => panic!("unknown test child mode"),
        }
        std::process::exit(0);
    }
    #[test]
    fn both_legs_are_sequential_and_failures_preserve_only_completed_results() {
        let fixture = || parser::parse(include_bytes!("../fixtures/offline.json")).unwrap();
        let mut order = Vec::new();
        let result = run_both_with(|dir| {
            order.push(dir);
            Ok::<_, RunError>(fixture())
        });
        assert_eq!(order, [Direction::Download, Direction::Upload]);
        assert!(result.complete());
        assert!(result.summary(5201).contains("Status: Complete"));

        order.clear();
        let first = run_both_with(|dir| {
            order.push(dir);
            Err::<Stats, _>(RunError::Timeout)
        });
        assert_eq!(order, [Direction::Download]);
        assert!(!first.complete());
        assert!(first.download.is_none() && first.upload.is_none());
        assert!(first.summary(5201).contains("Upload: Not started"));

        for cancelled in [false, true] {
            order.clear();
            let partial = run_both_with(|dir| {
                order.push(dir);
                if dir == Direction::Download {
                    Ok(fixture())
                } else if cancelled {
                    Err(RunError::Cancelled)
                } else {
                    Err(RunError::Timeout)
                }
            });
            assert_eq!(order, [Direction::Download, Direction::Upload]);
            assert!(!partial.complete());
            assert!(partial.download.is_some() && partial.upload.is_none());
            let text = partial.summary(5201);
            assert!(text.contains("Status: Partial"));
            assert!(text.contains("Download: Complete"));
            assert!(text.contains("Upload: Incomplete"));
            assert!(!text.contains("Upload: Complete"));
        }
        let cancel = AtomicBool::new(true);
        assert!(matches!(
            run_both(5201, &cancel).failure,
            Some((Direction::Download, RunError::Cancelled))
        ));
    }

    #[test]
    fn direct_loopback_arguments_are_bounded() {
        let cmd = command(5201, Direction::Upload);
        assert_eq!(cmd.as_std().get_program(), "iperf3");
        assert_eq!(
            cmd.as_std().get_args().collect::<Vec<_>>(),
            [
                "-c",
                "127.0.0.1",
                "-p",
                "5201",
                "-t",
                "2",
                "-P",
                "1",
                "-b",
                "10M",
                "-J"
            ]
        );
    }
    #[test]
    fn download_requests_reverse_only_and_retains_all_bounds() {
        for streaming in [false, true] {
            let cmd = command_mode(5201, Direction::Download, streaming);
            let args = cmd.as_std().get_args().collect::<Vec<_>>();
            assert_eq!(
                &args[..11],
                [
                    "-c",
                    "127.0.0.1",
                    "-p",
                    "5201",
                    "-t",
                    "2",
                    "-P",
                    "1",
                    "-b",
                    "10M",
                    "-R"
                ]
            );
            if streaming {
                assert_eq!(&args[11..], ["--json-stream", "--forceflush"]);
            } else {
                assert_eq!(&args[11..], ["-J"]);
            }
        }
    }
    #[test]
    fn captures_both_pipes_and_rejects_overflow() {
        let cancel = AtomicBool::new(false);
        let runtime = rt();
        let out = runtime
            .block_on(capture(
                fake("both"),
                &cancel,
                Duration::from_secs(3),
                200_000,
                200_000,
            ))
            .unwrap();
        assert!(out.status.success());
        assert!(
            out.stdout
                .windows(100_000)
                .any(|s| s.iter().all(|b| *b == b'a'))
        );
        assert_eq!(out.stderr.len(), 100_000);
        assert!(matches!(
            runtime.block_on(capture(
                fake("both"),
                &cancel,
                Duration::from_secs(3),
                1024,
                200_000
            )),
            Err(RunError::Overflow("stdout"))
        ));
        assert!(matches!(
            runtime.block_on(capture(
                fake("both"),
                &cancel,
                Duration::from_secs(3),
                200_000,
                1024
            )),
            Err(RunError::Overflow("stderr"))
        ));
    }
    #[test]
    fn timeout_and_cancel_stop_child_promptly() {
        let cancel = AtomicBool::new(false);
        let runtime = rt();
        let t = std::time::Instant::now();
        assert!(matches!(
            runtime.block_on(capture(
                fake("wait"),
                &cancel,
                Duration::from_millis(100),
                1024,
                1024
            )),
            Err(RunError::Timeout)
        ));
        assert!(t.elapsed() < Duration::from_secs(3));
        let t = std::time::Instant::now();
        let result = runtime.block_on(async {
            let signal = async {
                time::sleep(Duration::from_millis(100)).await;
                cancel.store(true, Ordering::Release);
            };
            let (result, ()) = tokio::join!(
                capture(fake("wait"), &cancel, Duration::from_secs(3), 1024, 1024),
                signal
            );
            result
        });
        assert!(matches!(result, Err(RunError::Cancelled)));
        assert!(t.elapsed() < Duration::from_secs(3));
        assert!(matches!(
            runtime.block_on(capture(
                fake("wait"),
                &cancel,
                Duration::from_secs(3),
                1024,
                1024
            )),
            Err(RunError::Cancelled)
        ));
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn timeout_waits_until_child_is_reaped() {
        let path = std::env::temp_dir().join(format!("speedra-test-child-{}", std::process::id()));
        let _file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        let mut cmd = fake("wait");
        cmd.env("SPEEDRA_TEST_PIDFILE", &path);
        let cancelled = AtomicBool::new(false);
        let result = rt().block_on(capture(cmd, &cancelled, Duration::from_secs(1), 1024, 1024));
        let pid = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        assert!(matches!(result, Err(RunError::Timeout)));
        let pid: u32 = pid
            .parse()
            .expect("test child started and recorded its PID");
        assert!(
            !std::path::Path::new(&format!("/proc/{pid}")).exists(),
            "test child must have been reaped"
        );
    }
    #[test]
    fn process_status_precedes_json_and_missing_exe_is_distinct() {
        let cancel = AtomicBool::new(false);
        let runtime = rt();
        assert!(matches!(
            runtime.block_on(capture(
                Command::new("speedra-test-no-such-exe-8341"),
                &cancel,
                Duration::from_secs(2),
                1024,
                1024
            )),
            Err(RunError::Spawn(_))
        ));
        let mut failure = runtime
            .block_on(capture(
                fake("fail"),
                &cancel,
                Duration::from_secs(3),
                1024,
                1024,
            ))
            .unwrap();
        failure.stdout = include_bytes!("../fixtures/offline.json").to_vec();
        let err = parse_output(failure).unwrap_err();
        assert!(matches!(err, RunError::Exit(_, _)));
        assert!(!err.to_string().contains('\x1b'));
        let mut success = runtime
            .block_on(capture(
                fake("both"),
                &cancel,
                Duration::from_secs(3),
                200_000,
                200_000,
            ))
            .unwrap();
        success.stdout = include_bytes!("../fixtures/offline.json").to_vec();
        let status = success.status;
        assert!(parse_output(success).is_ok());
        for invalid in [b"".as_slice(), b"{}", b"\xff"] {
            assert!(matches!(
                parse_output(Captured {
                    status,
                    stdout: invalid.to_vec(),
                    stderr: Vec::new()
                }),
                Err(RunError::Parse(_))
            ));
        }
    }
    #[test]
    fn nonzero_json_error_is_only_a_bounded_sanitized_diagnostic() {
        let cancel = AtomicBool::new(false);
        let runtime = rt();
        let mut failure = runtime
            .block_on(capture(
                fake("fail"),
                &cancel,
                Duration::from_secs(3),
                1024,
                1024,
            ))
            .unwrap();
        // The helper harness writes its own stdout header; inject representative
        // iperf3 -J data while keeping its actual failed child exit and stderr.
        let message = format!("failed\x1b[2J\n{}", "x".repeat(500));
        failure.stdout =
            serde_json::to_vec(&serde_json::json!({"error": message, "private": "ignored field"}))
                .unwrap();
        let detail = failure_detail(&failure);
        assert!(
            detail.starts_with("JSON error: failed\\u{1b}[2J\\n"),
            "{detail}"
        );
        assert!(detail.ends_with("..."));
        assert!(detail.len() <= "JSON error: ".len() + 300);
        assert!(!detail.contains("ignored field"));
        assert!(!detail.contains('\x1b') && !detail.contains('\n'));
        assert!(matches!(parse_output(failure), Err(RunError::Exit(_, _))));
        let mut fallback = runtime
            .block_on(capture(
                fake("fail"),
                &cancel,
                Duration::from_secs(3),
                1024,
                1024,
            ))
            .unwrap();
        for invalid in [
            br#"{"nested":{"error":"ignore"}}"#.as_slice(),
            br#"["ignore"]"#,
            br#"{"error":123}"#,
            br#"{"error":"ignore"} trailing"#,
            br#"{"error":"   "}"#,
            b"\xff",
        ] {
            fallback.stdout = invalid.to_vec();
            let detail = failure_detail(&fallback);
            assert!(detail.starts_with("stderr: failure"), "{detail}");
            assert!(!detail.contains("ignore"));
        }
        fallback.stderr.clear();
        assert!(failure_detail(&fallback).is_empty());
    }
    #[test]
    fn help_probe_selects_streaming_only_for_both_exact_options() {
        assert!(supports_stream(
            b"  --json-stream  NDJSON\n  --forceflush  flush"
        ));
        assert!(!supports_stream(b"--json-stream-full-output --forceflush"));
        assert!(!supports_stream(b"--json-stream"));
        assert!(!supports_stream(b"--forceflush -J"));
        assert!(!supports_stream(b"\xff --json-stream --forceflush"));
        let cmd = command_mode(5201, Direction::Upload, true);
        assert_eq!(
            cmd.as_std().get_args().collect::<Vec<_>>(),
            [
                "-c",
                "127.0.0.1",
                "-p",
                "5201",
                "-t",
                "2",
                "-P",
                "1",
                "-b",
                "10M",
                "--json-stream",
                "--forceflush"
            ]
        );
    }
    #[test]
    fn staged_reader_publishes_only_real_interval_before_final_end() {
        use tokio::io::AsyncWriteExt;
        let progress = LiveProgress::default();
        let cancel = AtomicBool::new(false);
        let rt = rt();
        rt.block_on(async {
            let (mut writer,reader)=tokio::io::duplex(8192);
            let staged=async {
                writer.write_all(b"{\"event\":\"start\",\"data\":{}}\n").await.unwrap();
                time::sleep(Duration::from_millis(30)).await;
                let mut samples=Vec::new();progress.snapshot(&mut samples);assert!(samples.is_empty());
                writer.write_all(b"{\"event\":\"interval\",\"data\":{\"sum\":{\"bits_per_second\":0}}}\n").await.unwrap();
                time::sleep(Duration::from_millis(50)).await;
                progress.snapshot(&mut samples);assert_eq!(samples,vec![Sample{index:1,mbps:0.0}]);
                writer.write_all(b"{\"event\":\"end\",\"data\":{\"sum_sent\":{\"bits_per_second\":0,\"bytes\":0,\"seconds\":1}}}\n").await.unwrap();
                writer.shutdown().await.unwrap();
            };
            let (decoder,())=tokio::join!(read_stream(reader,&progress,&cancel, Direction::Upload),staged);
            let stats=decoder.unwrap().finish().unwrap();assert_eq!(stats.intervals,vec![0.0]);
        });
    }
    #[test]
    fn valid_stream_end_with_nonzero_exit_is_not_success() {
        let cancel = AtomicBool::new(false);
        let runtime = rt();
        let failure = runtime
            .block_on(capture(
                fake("fail"),
                &cancel,
                Duration::from_secs(3),
                1024,
                1024,
            ))
            .unwrap();
        let mut decoder = StreamDecoder::default();
        decoder.push(b"{\"event\":\"start\",\"data\":{}}\n{\"event\":\"end\",\"data\":{\"sum_sent\":{\"bits_per_second\":0,\"bytes\":0,\"seconds\":1}}}\n",|_|{}).unwrap();
        assert!(matches!(
            finalize_stream(Captured {
                status: failure.status,
                stdout: decoder,
                stderr: failure.stderr
            }),
            Err(RunError::Exit(_, _))
        ));
    }
}
