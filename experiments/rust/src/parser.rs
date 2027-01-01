use serde::Deserialize;
use std::{error::Error, fmt};
#[derive(Debug)]
pub enum ParseError {
    Utf8(std::str::Utf8Error),
    Json(serde_json::Error),
    Invalid(&'static str),
}
impl fmt::Display for ParseError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Utf8(err) => write!(out, "Invalid iperf3 JSON: input must be UTF-8 ({err})"),
            Self::Json(err) => write!(out, "Invalid iperf3 JSON: {err}"),
            Self::Invalid(field) => write!(out, "Invalid iperf3 JSON: {field}"),
        }
    }
}
impl Error for ParseError {}
impl From<serde_json::Error> for ParseError {
    fn from(err: serde_json::Error) -> Self {
        Self::Json(err)
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Direction {
    #[default]
    Upload,
    Download,
}
impl Direction {
    pub fn label(self) -> &'static str {
        match self {
            Self::Upload => "Upload",
            Self::Download => "Download",
        }
    }
    pub fn flow(self) -> &'static str {
        match self {
            Self::Upload => "client -> server",
            Self::Download => "server -> client",
        }
    }
}
pub(crate) fn direction_from_start(
    start: &serde_json::Value,
) -> Result<Option<Direction>, ParseError> {
    let Some(reverse) = start.get("test_start").and_then(|v| v.get("reverse")) else {
        return Ok(None);
    };
    match reverse.as_u64() {
        Some(0) => Ok(Some(Direction::Upload)),
        Some(1) => Ok(Some(Direction::Download)),
        _ => Err(ParseError::Invalid(
            "start.test_start.reverse must be 0 or 1",
        )),
    }
}
pub(crate) fn check_direction(
    actual: Option<Direction>,
    expected: Direction,
) -> Result<(), ParseError> {
    if actual.is_some_and(|direction| direction != expected) {
        Err(ParseError::Invalid(
            "iperf3 direction does not match requested direction",
        ))
    } else {
        Ok(())
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Offline,
    Loopback(u16, Direction),
}
impl Source {
    pub fn label(self) -> String {
        match self {
            Self::Offline => "OFFLINE FIXTURE (not a live measurement)".into(),
            Self::Loopback(port, direction) => format!(
                "LIVE LOOPBACK (127.0.0.1:{port}, not internet speed) | {}",
                direction.label()
            ),
        }
    }
}
#[derive(Debug, PartialEq)]
pub struct Stats {
    pub mbps: f64,
    pub direction: Option<Direction>,
    pub bytes: u64,
    pub seconds: f64,
    pub rtt_ms: Option<f64>,
    pub retransmits: Option<u64>,
    pub intervals: Vec<f64>,
    pub interval_indices: Vec<usize>,
}
impl Stats {
    pub fn rtt_text(&self) -> String {
        self.rtt_ms
            .map_or_else(|| "n/a".into(), |ms| format!("{ms:.2} ms"))
    }
    pub fn retransmits_text(&self) -> String {
        self.retransmits
            .map_or_else(|| "n/a".into(), |n| n.to_string())
    }
    pub fn summary(&self, source: Source) -> String {
        format!(
            "{}\nThroughput: {:.2} Mbps\nRTT: {}\nBytes: {}\nDuration: {:.2} s\nRetransmits: {}\nIntervals: {}\n",
            match source {
                Source::Offline => format!(
                    "{}\nDirection: {}",
                    source.label(),
                    self.direction.map_or("unspecified", Direction::label)
                ),
                Source::Loopback(_, direction) => format!(
                    "{}\nDirection: {} ({}) | sender summary; client intervals",
                    source.label(),
                    direction.label(),
                    direction.flow()
                ),
            },
            self.mbps,
            self.rtt_text(),
            self.bytes,
            self.seconds,
            self.retransmits_text(),
            self.intervals.len()
        )
    }
}
#[derive(Deserialize)]
struct Raw {
    #[serde(default)]
    start: serde_json::Value,
    end: End,
    intervals: Vec<Interval>,
}
#[derive(Deserialize)]
pub(crate) struct End {
    sum_sent: Sent,
    #[serde(default)]
    streams: Vec<Stream>,
}
#[derive(Deserialize)]
struct Sent {
    bits_per_second: f64,
    bytes: u64,
    seconds: f64,
    retransmits: Option<u64>,
}
#[derive(Deserialize)]
struct Interval {
    sum: IntervalSum,
}
#[derive(Deserialize)]
struct IntervalSum {
    bits_per_second: f64,
}
#[derive(Deserialize)]
struct Stream {
    sender: Option<Rtt>,
    receiver: Option<Rtt>,
}
#[derive(Deserialize)]
struct Rtt {
    mean_rtt: Option<f64>,
}
pub(crate) fn rate(bps: f64) -> Result<f64, ParseError> {
    if bps.is_finite() && bps >= 0.0 {
        Ok(bps / 1_000_000.0)
    } else {
        Err(ParseError::Invalid(
            "bits_per_second must be finite and nonnegative",
        ))
    }
}
pub fn parse(input: &[u8]) -> Result<Stats, ParseError> {
    // Validate the entire input, including unknown fields that Serde may skip.
    let input = std::str::from_utf8(input).map_err(ParseError::Utf8)?;
    let raw: Raw = serde_json::from_str(input)?;
    let intervals = raw
        .intervals
        .into_iter()
        .map(|row| rate(row.sum.bits_per_second))
        .collect::<Result<Vec<_>, _>>()?;
    let indices = (1..=intervals.len()).collect();
    let mut stats = stats_from_end(raw.end, intervals, indices)?;
    stats.direction = direction_from_start(&raw.start)?;
    Ok(stats)
}

pub(crate) fn stats_from_end(
    end: End,
    intervals: Vec<f64>,
    interval_indices: Vec<usize>,
) -> Result<Stats, ParseError> {
    let sent = end.sum_sent;
    if !sent.seconds.is_finite() || sent.seconds < 0.0 {
        return Err(ParseError::Invalid(
            "seconds must be finite and nonnegative",
        ));
    }
    let rtt_ms = end.streams.first().and_then(|stream| {
        stream
            .sender
            .as_ref()
            .and_then(|r| r.mean_rtt)
            .or_else(|| stream.receiver.as_ref().and_then(|r| r.mean_rtt))
            .filter(|us| us.is_finite() && *us > 0.0)
            .map(|us| us / 1000.0)
    });
    if intervals.len() != interval_indices.len() {
        return Err(ParseError::Invalid("interval indices do not match samples"));
    }
    Ok(Stats {
        mbps: rate(sent.bits_per_second)?,
        direction: None,
        bytes: sent.bytes,
        seconds: sent.seconds,
        rtt_ms,
        retransmits: sent.retransmits,
        intervals,
        interval_indices,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    const FIXTURE: &[u8] = include_bytes!("../fixtures/offline.json");
    #[test]
    fn parses_fractional_summary_and_intervals() {
        let s = parse(FIXTURE).unwrap();
        assert!((s.mbps - 118.00000015).abs() < 1e-10);
        assert_eq!(s.rtt_ms, Some(12.75));
        assert_eq!(s.bytes, 73_750_000);
        assert_eq!(s.seconds, 5.0);
        assert_eq!(s.retransmits, Some(2));
        assert_eq!(s.intervals.len(), 5);
        assert!((s.intervals[0] - 105.0000005).abs() < 1e-10);
    }
    #[test]
    fn zero_is_valid_and_missing_rtt_optional() {
        let s=parse(br#"{"end":{"sum_sent":{"bits_per_second":0,"bytes":0,"seconds":0}},"intervals":[{"sum":{"bits_per_second":0}}]}"#).unwrap();
        assert_eq!(s.mbps, 0.0);
        assert_eq!(s.rtt_ms, None);
        assert_eq!(s.retransmits, None);
        assert_eq!(s.intervals, vec![0.0]);
    }
    #[test]
    fn reverse_metadata_is_optional_strict_and_direction_checked() {
        assert_eq!(parse(FIXTURE).unwrap().direction, None);
        let mut fixture: serde_json::Value = serde_json::from_slice(FIXTURE).unwrap();
        for (reverse, direction) in [(0, Direction::Upload), (1, Direction::Download)] {
            fixture["start"] = serde_json::json!({"test_start":{"reverse":reverse}});
            let stats = parse(&serde_json::to_vec(&fixture).unwrap()).unwrap();
            assert_eq!(stats.direction, Some(direction));
            assert!(check_direction(stats.direction, direction).is_ok());
            let other = if reverse == 0 {
                Direction::Download
            } else {
                Direction::Upload
            };
            assert!(check_direction(stats.direction, other).is_err());
        }
        for bad in [
            serde_json::json!(2),
            serde_json::json!("1"),
            serde_json::json!(true),
            serde_json::json!(null),
        ] {
            fixture["start"]["test_start"]["reverse"] = bad;
            assert!(parse(&serde_json::to_vec(&fixture).unwrap()).is_err());
        }
    }
    #[test]
    fn receiver_rtt_fallback() {
        let s=parse(br#"{"end":{"sum_sent":{"bits_per_second":0,"bytes":0,"seconds":0},"streams":[{"sender":{},"receiver":{"mean_rtt":1234}}]},"intervals":[]}"#).unwrap();
        assert_eq!(s.rtt_ms, Some(1.234));
    }
    #[test]
    fn sender_zero_rtt_remains_unavailable_for_v1_parity() {
        let stats = parse(br#"{"end":{"sum_sent":{"bits_per_second":0,"bytes":0,"seconds":0},"streams":[{"sender":{"mean_rtt":0},"receiver":{"mean_rtt":1234}}]},"intervals":[]}"#).unwrap();
        assert_eq!(stats.rtt_ms, None);
    }
    #[test]
    fn validates_utf8_even_in_unknown_fields() {
        let with_note = |note: &[u8]| {
            let mut input = b"{\"unknown\":\"".to_vec();
            input.extend_from_slice(note);
            input.extend_from_slice(br#"","end":{"sum_sent":{"bits_per_second":0,"bytes":0,"seconds":0}},"intervals":[]}"#);
            input
        };
        assert!(parse(&with_note("café".as_bytes())).is_ok());
        assert!(matches!(
            parse(&with_note(&[0xff])),
            Err(ParseError::Utf8(_))
        ));
    }
    #[test]
    fn rejects_bad_missing_negative_and_malformed_interval() {
        for invalid in [b"{".as_slice(),b"{}",br#"{"end":{"sum_sent":{"bits_per_second":-1,"bytes":0,"seconds":0}},"intervals":[]}"#,br#"{"end":{"sum_sent":{"bits_per_second":1,"bytes":0,"seconds":0}},"intervals":[{}, {"sum":{"bits_per_second":5}}]}"#,br#"{"end":{"sum_sent":{"bits_per_second":1,"bytes":0,"seconds":0}},"intervals":[{"sum":{"bits_per_second":-5}}]}"#] { assert!(parse(invalid).is_err()); }
        let mut trailing = FIXTURE.to_vec();
        trailing.extend_from_slice(b" true");
        assert!(parse(&trailing).is_err());
    }
}
