mod parser;
mod runner;
mod ui;
use std::{
    env,
    ffi::OsString,
    fs::{self, File},
    io::{self, IsTerminal, Read, Write},
    path::Path,
    process::ExitCode,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
const MAX_FIXTURE_BYTES: u64 = 4 * 1024 * 1024;
const VERSION: &str = "Speedra 2.0 Rust prototype (0.1.0)";
const USAGE: &str = "Usage: speedra-rust --fixture FILE [--plain]\n       speedra-rust --loopback PORT [--plain]\n       speedra-rust --help | --version\nOffline by default; --loopback explicitly runs a short local-only iperf3 test.";
#[derive(Debug, PartialEq, Eq)]
enum Mode {
    Help,
    Version,
    Fixture { path: OsString, plain: bool },
    Loopback { port: u16, plain: bool },
}
fn parse_cli(args: &[OsString]) -> Result<Mode, &'static str> {
    match args {
        [flag] if flag == "--help" => Ok(Mode::Help),
        [flag] if flag == "--version" => Ok(Mode::Version),
        [flag, path] if flag == "--fixture" => Ok(Mode::Fixture {
            path: path.clone(),
            plain: false,
        }),
        [flag, path, plain] if flag == "--fixture" && plain == "--plain" => Ok(Mode::Fixture {
            path: path.clone(),
            plain: true,
        }),
        [flag, port] if flag == "--loopback" => Ok(Mode::Loopback {
            port: parse_port(port)?,
            plain: false,
        }),
        [flag, port, plain] if flag == "--loopback" && plain == "--plain" => Ok(Mode::Loopback {
            port: parse_port(port)?,
            plain: true,
        }),
        _ => Err(USAGE),
    }
}
fn parse_port(port: &OsString) -> Result<u16, &'static str> {
    port.to_str()
        .and_then(|s| s.parse().ok())
        .filter(|p| *p != 0)
        .ok_or("Loopback port must be an integer from 1 to 65535")
}
fn load_fixture(path: &Path) -> Result<parser::Stats, Box<dyn std::error::Error>> {
    if !fs::metadata(path)?.is_file() {
        return Err("fixture must be a regular file".into());
    }
    let file = File::open(path)?;
    if !file.metadata()?.is_file() {
        return Err("fixture must be a regular file".into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_FIXTURE_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_FIXTURE_BYTES {
        return Err("fixture exceeds 4 MiB".into());
    }
    Ok(parser::parse(&bytes)?)
}
// A downstream consumer may intentionally stop reading (e.g. `head`).
fn write_output(mut output: impl Write, text: &str) -> io::Result<()> {
    match output
        .write_all(text.as_bytes())
        .and_then(|_| output.flush())
    {
        Err(err) if err.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        result => result,
    }
}

fn run(args: &[OsString]) -> Result<(), Box<dyn std::error::Error>> {
    match parse_cli(args)? {
        Mode::Help => write_output(io::stdout().lock(), &format!("{USAGE}\n"))?,
        Mode::Version => write_output(io::stdout().lock(), &format!("{VERSION}\n"))?,
        Mode::Fixture { path, plain } => {
            let stats = load_fixture(Path::new(&path))?;
            if plain {
                write_output(io::stdout().lock(), &stats.summary(parser::Source::Offline))?;
            } else {
                if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
                    return Err(
                        "Interactive view needs a TTY. Use --plain for redirected output.".into(),
                    );
                }
                ui::run(stats)?;
            }
        }
        Mode::Loopback { port, plain } => {
            if !plain && (!io::stdin().is_terminal() || !io::stdout().is_terminal()) {
                return Err(
                    "Interactive view needs a TTY. Use --plain for redirected output.".into(),
                );
            }
            let cancel = Arc::new(AtomicBool::new(false));
            let handler = Arc::clone(&cancel);
            ctrlc::set_handler(move || handler.store(true, Ordering::Release))?;
            if plain {
                let _ = writeln!(
                    io::stderr(),
                    "Running iperf3 on 127.0.0.1:{port} (local only; Ctrl-C cancels)"
                );
                let stats = runner::run_loopback(port, &cancel)?;
                if cancel.load(Ordering::Acquire) {
                    return Err(runner::RunError::Cancelled.into());
                }
                write_output(
                    io::stdout().lock(),
                    &stats.summary(parser::Source::Loopback(port)),
                )?;
            } else {
                ui::run_loopback(port, cancel)?;
            }
        }
    }
    Ok(())
}
fn main() -> ExitCode {
    match run(&env::args_os().skip(1).collect::<Vec<_>>()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("{err}");
            ExitCode::from(2)
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn closed_output_is_not_a_panic_but_other_io_errors_propagate() {
        struct BadWriter(io::ErrorKind);
        impl Write for BadWriter {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(self.0.into())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        assert!(write_output(BadWriter(io::ErrorKind::BrokenPipe), "example").is_ok());
        assert_eq!(
            write_output(BadWriter(io::ErrorKind::PermissionDenied), "example")
                .unwrap_err()
                .kind(),
            io::ErrorKind::PermissionDenied
        );
    }
    #[test]
    fn commands_are_strict() {
        let args = |items: &[&str]| items.iter().map(OsString::from).collect::<Vec<_>>();
        assert_eq!(parse_cli(&args(&["--help"])), Ok(Mode::Help));
        assert_eq!(parse_cli(&args(&["--version"])), Ok(Mode::Version));
        assert_eq!(
            parse_cli(&args(&["--fixture", "local.json", "--plain"])),
            Ok(Mode::Fixture {
                path: "local.json".into(),
                plain: true
            })
        );
        assert!(parse_cli(&args(&["--fixture"])).is_err());
        assert!(parse_cli(&args(&["--unknown"])).is_err());
        assert_eq!(
            parse_cli(&args(&["--loopback", "5201", "--plain"])),
            Ok(Mode::Loopback {
                port: 5201,
                plain: true
            })
        );
        assert!(parse_cli(&args(&["--loopback", "0"])).is_err());
        assert!(parse_cli(&args(&["--loopback", "65536"])).is_err());
        assert!(parse_cli(&args(&["--loopback", "example.com"])).is_err());
        assert!(parse_cli(&args(&["--loopback", "5201", "--host", "127.0.0.1"])).is_err());
    }
}
