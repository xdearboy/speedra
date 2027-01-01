use crate::{
    parser::{Direction, Stats},
    runner::{DualResult, RunError},
};
use serde::Serialize;

#[derive(Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Provenance {
    OfflineFixture,
    LiveLoopback,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum Scope {
    Recording,
    LocalOnly,
}

#[derive(Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Status {
    Complete,
    Partial,
    Failed,
    Cancelled,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum LegStatus {
    Complete,
    Incomplete,
    NotStarted,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum LegDirection {
    Upload,
    Download,
    Unspecified,
}
impl From<Option<Direction>> for LegDirection {
    fn from(direction: Option<Direction>) -> Self {
        match direction {
            Some(Direction::Upload) => Self::Upload,
            Some(Direction::Download) => Self::Download,
            None => Self::Unspecified,
        }
    }
}

/// Stable categorical errors only. Never serialize process output, paths or diagnostics.
#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ErrorKind {
    InvalidFixture,
    FixtureRead,
    SignalSetup,
    ProcessIo,
    ProcessSpawn,
    OutputLimit,
    Timeout,
    Cancelled,
    ProcessExit,
    InvalidResult,
    InvalidStream,
    Cleanup,
}
impl From<&RunError> for ErrorKind {
    fn from(error: &RunError) -> Self {
        match error {
            RunError::Io(_) => Self::ProcessIo,
            RunError::Spawn(_) => Self::ProcessSpawn,
            RunError::Overflow(_) => Self::OutputLimit,
            RunError::Timeout => Self::Timeout,
            RunError::Cancelled => Self::Cancelled,
            RunError::Exit(..) => Self::ProcessExit,
            RunError::Parse(_) => Self::InvalidResult,
            RunError::Stream(_) => Self::InvalidStream,
            RunError::Cleanup(_) => Self::Cleanup,
        }
    }
}

#[derive(Serialize)]
struct Interval {
    ordinal: usize,
    average_mbps: f64,
}

#[derive(Serialize)]
struct Measurement {
    sender_throughput_mbps: f64,
    bytes: u64,
    duration_seconds: f64,
    rtt_ms: Option<f64>,
    retransmits: Option<u64>,
    client_intervals: Vec<Interval>,
}
impl From<&Stats> for Measurement {
    fn from(stats: &Stats) -> Self {
        // Stats always retains a parallel ordinal vector; preserve omitted gaps.
        debug_assert_eq!(stats.intervals.len(), stats.interval_indices.len());
        Self {
            sender_throughput_mbps: stats.mbps,
            bytes: stats.bytes,
            duration_seconds: stats.seconds,
            rtt_ms: stats.rtt_ms,
            retransmits: stats.retransmits,
            client_intervals: stats
                .interval_indices
                .iter()
                .zip(&stats.intervals)
                .map(|(&ordinal, &average_mbps)| Interval {
                    ordinal,
                    average_mbps,
                })
                .collect(),
        }
    }
}

#[derive(Serialize)]
struct Leg {
    direction: LegDirection,
    status: LegStatus,
    measurement: Option<Measurement>,
    error_kind: Option<ErrorKind>,
}
impl Leg {
    fn completed(direction: Option<Direction>, stats: &Stats) -> Self {
        Self {
            direction: direction.into(),
            status: LegStatus::Complete,
            measurement: Some(stats.into()),
            error_kind: None,
        }
    }
    fn incomplete(direction: Option<Direction>, error: ErrorKind) -> Self {
        Self {
            direction: direction.into(),
            status: LegStatus::Incomplete,
            measurement: None,
            error_kind: Some(error),
        }
    }
    fn not_started(direction: Direction) -> Self {
        Self {
            direction: Some(direction).into(),
            status: LegStatus::NotStarted,
            measurement: None,
            error_kind: None,
        }
    }
}

#[derive(Serialize)]
pub(crate) struct Report {
    schema_version: u32,
    source: Provenance,
    scope: Scope,
    status: Status,
    legs: Vec<Leg>,
}
impl Report {
    fn new(source: Provenance, status: Status, legs: Vec<Leg>) -> Self {
        Self {
            schema_version: 1,
            source,
            scope: match source {
                Provenance::OfflineFixture => Scope::Recording,
                Provenance::LiveLoopback => Scope::LocalOnly,
            },
            status,
            legs,
        }
    }
    pub fn complete(&self) -> bool {
        self.status == Status::Complete
    }
    pub fn offline(stats: &Stats) -> Self {
        Self::new(
            Provenance::OfflineFixture,
            Status::Complete,
            vec![Leg::completed(stats.direction, stats)],
        )
    }
    pub fn fixture_error(error: ErrorKind) -> Self {
        Self::new(
            Provenance::OfflineFixture,
            Status::Failed,
            vec![Leg::incomplete(None, error)],
        )
    }
    pub fn loopback(direction: Direction, result: Result<Stats, RunError>) -> Self {
        match result {
            Ok(stats) => Self::loopback_complete(direction, &stats),
            Err(error) => Self::loopback_error(direction, (&error).into()),
        }
    }
    pub fn loopback_complete(direction: Direction, stats: &Stats) -> Self {
        Self::new(
            Provenance::LiveLoopback,
            Status::Complete,
            vec![Leg::completed(Some(direction), stats)],
        )
    }
    pub fn loopback_error(direction: Direction, error: ErrorKind) -> Self {
        Self::new(
            Provenance::LiveLoopback,
            if matches!(error, ErrorKind::Cancelled) {
                Status::Cancelled
            } else {
                Status::Failed
            },
            vec![Leg::incomplete(Some(direction), error)],
        )
    }
    pub fn both_error(error: ErrorKind) -> Self {
        Self::new(
            Provenance::LiveLoopback,
            Status::Failed,
            vec![
                Leg::incomplete(Some(Direction::Download), error),
                Leg::not_started(Direction::Upload),
            ],
        )
    }
    pub fn both(result: &DualResult<RunError>) -> Self {
        let status = if result.complete() {
            Status::Complete
        } else if result.download.is_some() {
            Status::Partial
        } else if matches!(result.failure, Some((_, RunError::Cancelled))) {
            Status::Cancelled
        } else {
            Status::Failed
        };
        let legs = [
            (Direction::Download, result.download.as_ref()),
            (Direction::Upload, result.upload.as_ref()),
        ]
        .into_iter()
        .map(|(direction, stats)| {
            if let Some(stats) = stats {
                Leg::completed(Some(direction), stats)
            } else if let Some((failed, error)) = &result.failure
                && *failed == direction
            {
                Leg::incomplete(Some(direction), error.into())
            } else {
                Leg::not_started(direction)
            }
        })
        .collect();
        Self::new(Provenance::LiveLoopback, status, legs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn test_stats() -> Stats {
        Stats {
            mbps: 0.0,
            bytes: 0,
            seconds: 0.0,
            direction: None,
            rtt_ms: None,
            retransmits: Some(0),
            intervals: vec![0.0, 12.5],
            interval_indices: vec![2, 4],
        }
    }

    fn representation(report: &Report) -> Value {
        serde_json::to_value(report).unwrap()
    }

    #[test]
    fn offline_recording_exact_schema_and_zero_gaps() {
        let got = representation(&Report::offline(&test_stats()));
        assert_eq!(
            got,
            json!({
                "schema_version": 1,
                "source": "offline_fixture",
                "scope": "recording",
                "status": "complete",
                "legs": [{
                    "direction": "unspecified",
                    "status": "complete",
                    "error_kind": null,
                    "measurement": {
                        "sender_throughput_mbps": 0.0, "bytes": 0,
                        "duration_seconds": 0.0, "rtt_ms": null, "retransmits": 0,
                        "client_intervals": [
                            {"ordinal": 2, "average_mbps": 0.0},
                            {"ordinal": 4, "average_mbps": 12.5}
                        ],
                    }
                }]
            })
        );
    }

    #[test]
    fn fixture_preserves_recorded_direction_and_fractional_results() {
        let mut stats = crate::parser::parse(include_bytes!("../fixtures/offline.json")).unwrap();
        stats.direction = Some(Direction::Download);
        let got = representation(&Report::offline(&stats));
        assert_eq!(got["legs"][0]["direction"], "download");
        let m = &got["legs"][0]["measurement"];
        assert_eq!(m["rtt_ms"], 12.75);
        assert_eq!(m["bytes"], 73_750_000);
        assert_eq!(m["client_intervals"].as_array().unwrap().len(), 5);
        assert!((m["sender_throughput_mbps"].as_f64().unwrap() - 118.00000015).abs() < 1e-10);
    }

    #[test]
    fn fixture_failure_has_no_measurement_or_detail() {
        let r = Report::fixture_error(ErrorKind::InvalidFixture);
        assert!(!r.complete());
        let got = representation(&r);
        assert_eq!(got["status"], "failed");
        assert_eq!(got["legs"][0]["status"], "incomplete");
        assert_eq!(got["legs"][0]["measurement"], Value::Null);
        assert_eq!(got["legs"][0]["error_kind"], "invalid_fixture");
    }

    #[test]
    fn loopback_failure_is_categorical_and_cancel_not_success() {
        let got = representation(&Report::loopback(
            Direction::Download,
            Err(RunError::Cancelled),
        ));
        assert_eq!(got["scope"], "local_only");
        assert_eq!(got["source"], "live_loopback");
        assert_eq!(got["status"], "cancelled");
        assert_eq!(got["legs"][0]["direction"], "download");
        assert_eq!(got["legs"][0]["measurement"], Value::Null);
        assert_eq!(got["legs"][0]["error_kind"], "cancelled");
        let report = Report::loopback(
            Direction::Upload,
            Err(RunError::Stream("private raw output".into())),
        );
        assert!(!report.complete());
        assert!(!serde_json::to_string(&report).unwrap().contains("private"));
        assert_eq!(
            representation(&report)["legs"][0]["error_kind"],
            "invalid_stream"
        );
    }

    #[test]
    fn dual_has_ordered_separate_measurements_and_no_unconfirmed_stats() {
        let result = crate::runner::run_both_with(|direction| match direction {
            Direction::Download => Ok(test_stats()),
            Direction::Upload => Err(RunError::Cancelled),
        });
        let r = Report::both(&result);
        assert!(!r.complete());
        let got = representation(&r);
        assert_eq!(got["status"], "partial");
        assert_eq!(got["legs"][0]["direction"], "download");
        assert_eq!(got["legs"][0]["status"], "complete");
        assert_eq!(got["legs"][1]["direction"], "upload");
        assert_eq!(got["legs"][1]["status"], "incomplete");
        assert_eq!(got["legs"][1]["error_kind"], "cancelled");
        assert_eq!(got["legs"][1]["measurement"], Value::Null);

        let first = crate::runner::run_both_with(|_| Err(RunError::Timeout));
        let got = representation(&Report::both(&first));
        assert_eq!(got["status"], "failed");
        assert_eq!(got["legs"][0]["error_kind"], "timeout");
        assert_eq!(got["legs"][1]["status"], "not_started");
        assert_eq!(got["legs"][1]["measurement"], Value::Null);

        let complete = crate::runner::run_both_with::<RunError>(|dir| {
            let mut s = test_stats();
            s.mbps = if dir == Direction::Download {
                10.0
            } else {
                20.0
            };
            Ok(s)
        });
        let r = Report::both(&complete);
        assert!(r.complete());
        let got = representation(&r);
        assert_eq!(
            got["legs"][0]["measurement"]["sender_throughput_mbps"],
            10.0
        );
        assert_eq!(
            got["legs"][1]["measurement"]["sender_throughput_mbps"],
            20.0
        );
    }
}
