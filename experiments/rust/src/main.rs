mod export;
mod export_file;
mod menu;
mod parser;
mod profiles;
mod runner;
mod stream;
mod ui;
use parser::Direction;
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
const USAGE: &str = "Usage: speedra-rust [--interactive [--profile-file FILE]]\n       speedra-rust --fixture FILE [--plain|--json]\n       speedra-rust --loopback PORT [--upload|--download|--both] [--plain|--json]\n       speedra-rust --help | --version\nProfiles: --profiles [--profile-file FILE] list|save|select|import-preview|import-apply.\nInteractive selection needs a TTY. No network traffic until explicit start.";
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Output {
    #[default]
    Tui,
    Plain,
    Json,
}
fn parse_output(flag: &OsString) -> Option<Output> {
    match flag.to_str() {
        Some("--plain") => Some(Output::Plain),
        Some("--json") => Some(Output::Json),
        _ => None,
    }
}
#[derive(Debug, PartialEq, Eq)]
enum Mode {
    Profiles(profiles::Command),
    Interactive,
    InteractiveProfiles(OsString),
    Help,
    Version,
    Fixture {
        path: OsString,
        output: Output,
    },
    Both {
        port: u16,
        output: Output,
    },
    Loopback {
        port: u16,
        output: Output,
        direction: Direction,
    },
}
fn parse_cli(args: &[OsString]) -> Result<Mode, &'static str> {
    match args {
        [flag, rest @ ..] if flag == "--profiles" => Ok(Mode::Profiles(profiles::parse(rest)?)),
        [] => Ok(Mode::Interactive),
        [flag] if flag == "--interactive" => Ok(Mode::Interactive),
        [flag, profile, path]
            if flag == "--interactive" && profile == "--profile-file" && !path.is_empty() =>
        {
            Ok(Mode::InteractiveProfiles(path.clone()))
        }
        [flag] if flag == "--help" => Ok(Mode::Help),
        [flag] if flag == "--version" => Ok(Mode::Version),
        [flag, path] if flag == "--fixture" => Ok(Mode::Fixture {
            path: path.clone(),
            output: Output::Tui,
        }),
        [flag, path, output] if flag == "--fixture" => Ok(Mode::Fixture {
            path: path.clone(),
            output: parse_output(output).ok_or(USAGE)?,
        }),
        [flag, port, options @ ..] if flag == "--loopback" => {
            if matches!(options.first(), Some(both) if both == "--both") {
                let output = match options {
                    [_] => Output::Tui,
                    [_, flag] => parse_output(flag).ok_or(USAGE)?,
                    _ => return Err(USAGE),
                };
                return Ok(Mode::Both {
                    port: parse_port(port)?,
                    output,
                });
            }
            let (direction, output_flags) = match options.first().and_then(|f| f.to_str()) {
                Some("--upload") => (Direction::Upload, &options[1..]),
                Some("--download") => (Direction::Download, &options[1..]),
                _ => (Direction::Upload, options),
            };
            let output = match output_flags {
                [] => Output::Tui,
                [flag] => parse_output(flag).ok_or(USAGE)?,
                _ => return Err(USAGE),
            };
            Ok(Mode::Loopback {
                port: parse_port(port)?,
                output,
                direction,
            })
        }
        _ => Err(USAGE),
    }
}
fn parse_port(port: &OsString) -> Result<u16, &'static str> {
    port.to_str()
        .and_then(menu::parse_port)
        .ok_or("Loopback port must be ASCII digits 1-65535")
}
fn require_tty() -> Result<(), &'static str> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        Err(
            "Interactive view needs a TTY. Use --plain or --json with --fixture FILE or --loopback PORT.",
        )
    } else {
        Ok(())
    }
}
fn signal_flag() -> Result<Arc<AtomicBool>, ctrlc::Error> {
    let signal = Arc::new(AtomicBool::new(false));
    let handler = Arc::clone(&signal);
    ctrlc::set_handler(move || handler.store(true, Ordering::Release))?;
    Ok(signal)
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

fn write_report(report: export::Report) -> Result<(), Box<dyn std::error::Error>> {
    let complete = report.complete();
    let mut encoded = serde_json::to_string(&report)?;
    encoded.push('\n');
    write_output(io::stdout().lock(), &encoded)?;
    if complete {
        Ok(())
    } else {
        Err("Result incomplete; see JSON status and error_kind".into())
    }
}

fn run(args: &[OsString]) -> Result<(), Box<dyn std::error::Error>> {
    match parse_cli(args)? {
        Mode::Profiles(cmd) => write_output(io::stdout().lock(), &profiles::run(cmd)?)?,
        Mode::Interactive => {
            require_tty()?;
            ui::interactive(signal_flag()?, None)?;
        }
        Mode::InteractiveProfiles(path) => {
            require_tty()?;
            ui::interactive(signal_flag()?, Some(Path::new(&path)))?;
        }
        Mode::Help => write_output(io::stdout().lock(), &format!("{USAGE}\n"))?,
        Mode::Version => write_output(io::stdout().lock(), &format!("{VERSION}\n"))?,
        Mode::Fixture { path, output } => {
            if output == Output::Json {
                let report = match load_fixture(Path::new(&path)) {
                    Ok(stats) => export::Report::offline(&stats),
                    Err(err) => export::Report::fixture_error(
                        if err.downcast_ref::<parser::ParseError>().is_some() {
                            export::ErrorKind::InvalidFixture
                        } else {
                            export::ErrorKind::FixtureRead
                        },
                    ),
                };
                return write_report(report);
            }
            let stats = load_fixture(Path::new(&path))?;
            if output == Output::Plain {
                write_output(io::stdout().lock(), &stats.summary(parser::Source::Offline))?;
            } else {
                require_tty()?;
                ui::run(stats)?;
            }
        }
        Mode::Both { port, output } => {
            if output == Output::Json {
                let report = match signal_flag() {
                    Ok(signal) => export::Report::both(&runner::run_both(port, &signal)),
                    Err(_) => export::Report::both_error(export::ErrorKind::SignalSetup),
                };
                return write_report(report);
            }
            if output == Output::Tui {
                require_tty()?;
            }
            let signal = signal_flag()?;
            if output == Output::Plain {
                let result = runner::run_both(port, &signal);
                write_output(io::stdout().lock(), &result.summary(port))?;
                if !result.complete() {
                    return Err("Dual loopback incomplete; see per-direction results".into());
                }
            } else {
                ui::run_both(port, signal)?;
            }
        }
        Mode::Loopback {
            port,
            output,
            direction,
        } => {
            if output == Output::Json {
                let report = match signal_flag() {
                    Ok(signal) => {
                        let result = runner::run_loopback(port, direction, &signal);
                        // Match plain mode's final cancel check, without discarding other errors.
                        let result = result.and_then(|stats| {
                            if signal.load(Ordering::Acquire) {
                                Err(runner::RunError::Cancelled)
                            } else {
                                Ok(stats)
                            }
                        });
                        export::Report::loopback(direction, result)
                    }
                    Err(_) => {
                        export::Report::loopback_error(direction, export::ErrorKind::SignalSetup)
                    }
                };
                return write_report(report);
            }
            if output == Output::Tui {
                require_tty()?;
            }
            let cancel = signal_flag()?;
            if output == Output::Plain {
                let _ = writeln!(
                    io::stderr(),
                    "Running iperf3 on 127.0.0.1:{port} ({}, local only; Ctrl-C cancels)",
                    direction.label()
                );
                let stats = runner::run_loopback(port, direction, &cancel)?;
                if cancel.load(Ordering::Acquire) {
                    return Err(runner::RunError::Cancelled.into());
                }
                write_output(
                    io::stdout().lock(),
                    &stats.summary(parser::Source::Loopback(port, direction)),
                )?;
            } else {
                ui::run_loopback(port, direction, cancel)?;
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
    fn json_is_explicit_and_exclusive() {
        let args = |items: &[&str]| items.iter().map(OsString::from).collect::<Vec<_>>();
        assert_eq!(
            parse_cli(&args(&["--fixture", "local.json", "--json"])),
            Ok(Mode::Fixture {
                path: "local.json".into(),
                output: Output::Json
            })
        );
        assert_eq!(
            parse_cli(&args(&["--loopback", "5201", "--json"])),
            Ok(Mode::Loopback {
                port: 5201,
                direction: Direction::Upload,
                output: Output::Json
            })
        );
        assert_eq!(
            parse_cli(&args(&["--loopback", "5201", "--download", "--json"])),
            Ok(Mode::Loopback {
                port: 5201,
                direction: Direction::Download,
                output: Output::Json
            })
        );
        assert_eq!(
            parse_cli(&args(&["--loopback", "5201", "--both", "--json"])),
            Ok(Mode::Both {
                port: 5201,
                output: Output::Json
            })
        );
        for invalid in [
            vec!["--json"],
            vec!["--interactive", "--json"],
            vec!["--fixture", "f", "--plain", "--json"],
            vec!["--fixture", "f", "--json", "--json"],
            vec!["--loopback", "5201", "--both", "--plain", "--json"],
            vec!["--loopback", "5201", "--json", "--upload"],
            vec!["--profiles", "--json"],
        ] {
            assert!(parse_cli(&args(&invalid)).is_err(), "{invalid:?}");
        }
    }
    #[test]
    fn commands_are_strict() {
        let args = |items: &[&str]| items.iter().map(OsString::from).collect::<Vec<_>>();
        assert_eq!(parse_cli(&args(&[])), Ok(Mode::Interactive));
        assert_eq!(parse_cli(&args(&["--interactive"])), Ok(Mode::Interactive));
        assert_eq!(
            parse_cli(&args(&["--interactive", "--profile-file", "temp.json"])),
            Ok(Mode::InteractiveProfiles("temp.json".into()))
        );
        assert!(parse_cli(&args(&["--interactive", "--profile-file", ""])).is_err());
        assert!(parse_cli(&args(&["--fixture", "x", "--profile-file", "temp.json"])).is_err());
        assert!(parse_cli(&args(&["--profiles", "--profile-file", "", "list"])).is_err());
        assert!(parse_cli(&args(&["--interactive", "--plain"])).is_err());
        assert_eq!(parse_cli(&args(&["--help"])), Ok(Mode::Help));
        assert_eq!(parse_cli(&args(&["--version"])), Ok(Mode::Version));
        assert_eq!(
            parse_cli(&args(&["--fixture", "local.json", "--plain"])),
            Ok(Mode::Fixture {
                path: "local.json".into(),
                output: Output::Plain
            })
        );
        assert!(parse_cli(&args(&["--fixture"])).is_err());
        assert!(parse_cli(&args(&["--unknown"])).is_err());
        assert_eq!(
            parse_cli(&args(&["--loopback", "5201", "--plain"])),
            Ok(Mode::Loopback {
                port: 5201,
                output: Output::Plain,
                direction: Direction::Upload
            })
        );
        assert_eq!(
            parse_cli(&args(&["--loopback", "5201", "--download", "--plain"])),
            Ok(Mode::Loopback {
                port: 5201,
                output: Output::Plain,
                direction: Direction::Download
            })
        );
        assert_eq!(
            parse_cli(&args(&["--loopback", "5201", "--both", "--plain"])),
            Ok(Mode::Both {
                port: 5201,
                output: Output::Plain
            })
        );
        assert!(parse_cli(&args(&["--loopback", "5201", "--both", "--upload"])).is_err());
        assert!(parse_cli(&args(&["--loopback", "5201", "--download", "--upload"])).is_err());
        assert!(parse_cli(&args(&["--fixture", "local.json", "--download"])).is_err());
        assert!(parse_cli(&args(&["--loopback", "0"])).is_err());
        assert!(parse_cli(&args(&["--loopback", "65536"])).is_err());
        assert!(parse_cli(&args(&["--loopback", "example.com"])).is_err());
        assert!(parse_cli(&args(&["--loopback", "5201", "--host", "127.0.0.1"])).is_err());
    }
}
