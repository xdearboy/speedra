//! Strict bounded decoder for the iperf3 3.18 --json-stream NDJSON protocol.
use crate::parser::{self, Direction, Stats};
use serde::Deserialize;

const MAX_LINE: usize = 256 * 1024;
const MAX_TOTAL: usize = 4 * 1024 * 1024;
const MAX_INTERVALS: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub index: usize,
    pub mbps: f64,
}

#[derive(Debug)]
pub enum DecodeError {
    Invalid(&'static str),
    Json,
    Utf8,
    Iperf(String),
    Metrics(parser::ParseError),
}
impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(msg) => write!(f, "Invalid iperf3 stream: {msg}"),
            Self::Json => write!(f, "Invalid iperf3 stream JSON event"),
            Self::Utf8 => write!(f, "Invalid iperf3 stream UTF-8"),
            Self::Iperf(_) => write!(f, "iperf3 reported a JSON error"),
            Self::Metrics(err) => write!(f, "{err}"),
        }
    }
}
impl std::error::Error for DecodeError {}

#[derive(Deserialize)]
#[serde(tag = "event", content = "data", rename_all = "snake_case")]
enum Event {
    Start(serde_json::Value),
    Interval(Interval),
    End(parser::End),
    Error(String),
}
#[derive(Deserialize)]
struct Interval {
    sum: Sum,
}
#[derive(Deserialize)]
struct Sum {
    bits_per_second: f64,
    #[serde(default)]
    omitted: bool,
}

#[derive(Default)]
pub struct StreamDecoder {
    line: Vec<u8>,
    total: usize,
    started: bool,
    direction: Option<Direction>,
    expected: Option<Direction>,
    interval_count: usize,
    samples: Vec<Sample>,
    end: Option<parser::End>,
    failed: bool,
}

impl StreamDecoder {
    pub fn expecting(direction: Direction) -> Self {
        Self {
            expected: Some(direction),
            ..Self::default()
        }
    }
    pub fn push(
        &mut self,
        input: &[u8],
        mut on_sample: impl FnMut(&[Sample]),
    ) -> Result<(), DecodeError> {
        if self.failed {
            return Err(DecodeError::Invalid("decoder already failed"));
        }
        let result = self.push_inner(input, &mut on_sample);
        if result.is_err() {
            self.failed = true;
        }
        result
    }
    fn push_inner(
        &mut self,
        input: &[u8],
        on_sample: &mut impl FnMut(&[Sample]),
    ) -> Result<(), DecodeError> {
        if input.len() > MAX_TOTAL - self.total {
            return Err(DecodeError::Invalid("stdout exceeds total stream cap"));
        }
        self.total += input.len();
        for segment in input.split_inclusive(|b| *b == b'\n') {
            if segment.len() > MAX_LINE - self.line.len() {
                return Err(DecodeError::Invalid("NDJSON line exceeds cap"));
            }
            self.line.extend_from_slice(segment);
            if segment.last() == Some(&b'\n') {
                let line = std::mem::take(&mut self.line);
                let text = std::str::from_utf8(&line).map_err(|_| DecodeError::Utf8)?;
                let text = text.trim_end_matches('\n').trim_end_matches('\r');
                let event: Event = serde_json::from_str(text).map_err(|_| DecodeError::Json)?;
                if self.end.is_some() {
                    return Err(DecodeError::Invalid("event after end"));
                }
                match event {
                    Event::Start(data) => {
                        if self.started || !data.is_object() {
                            return Err(DecodeError::Invalid("duplicate or invalid start"));
                        }
                        self.direction =
                            parser::direction_from_start(&data).map_err(DecodeError::Metrics)?;
                        if let Some(expected) = self.expected {
                            parser::check_direction(self.direction, expected)
                                .map_err(DecodeError::Metrics)?;
                        }
                        self.started = true;
                    }
                    Event::Interval(interval) => {
                        if !self.started {
                            return Err(DecodeError::Invalid("interval before start"));
                        }
                        if self.interval_count >= MAX_INTERVALS {
                            return Err(DecodeError::Invalid("too many intervals"));
                        }
                        self.interval_count += 1;
                        let mbps = parser::rate(interval.sum.bits_per_second)
                            .map_err(DecodeError::Metrics)?;
                        // iperf3's documented omitted warm-up rows are not measured
                        // result samples, but their original ordinal is preserved.
                        if !interval.sum.omitted {
                            self.samples.push(Sample {
                                index: self.interval_count,
                                mbps,
                            });
                            on_sample(&self.samples);
                        }
                    }
                    Event::End(end) => {
                        if !self.started {
                            return Err(DecodeError::Invalid("end before start"));
                        }
                        self.end = Some(end);
                    }
                    Event::Error(detail) => return Err(DecodeError::Iperf(detail)),
                }
            }
        }
        Ok(())
    }
    // Called only after the actual process has exited successfully and all
    // stream/stderr bytes have been drained by the runner.
    pub fn finish(self) -> Result<Stats, DecodeError> {
        if self.failed {
            return Err(DecodeError::Invalid("decoder already failed"));
        }
        if !self.line.is_empty() {
            return Err(DecodeError::Invalid("truncated NDJSON line"));
        }
        let end = self.end.ok_or(DecodeError::Invalid("missing end event"))?;
        let (indices, intervals) = self
            .samples
            .into_iter()
            .map(|sample| (sample.index, sample.mbps))
            .unzip();
        let mut stats =
            parser::stats_from_end(end, intervals, indices).map_err(DecodeError::Metrics)?;
        stats.direction = self.direction;
        Ok(stats)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const START: &[u8] = b"{\"event\":\"start\",\"data\":{}}\r\n";
    const INTERVAL: &[u8] = b"{\"event\":\"interval\",\"data\":{\"sum\":{\"bits_per_second\":2500000.5,\"omitted\":false}}}\n";
    const ZERO: &[u8] = b"{\"event\":\"interval\",\"data\":{\"sum\":{\"bits_per_second\":0}}}\n";
    const OMITTED: &[u8] = b"{\"event\":\"interval\",\"data\":{\"sum\":{\"bits_per_second\":5000000,\"omitted\":true}}}\n";
    const END: &[u8] = b"{\"event\":\"end\",\"data\":{\"sum_sent\":{\"bits_per_second\":1250000,\"bytes\":3000,\"seconds\":2},\"streams\":[{\"receiver\":{\"mean_rtt\":1500}}]}}\n";

    #[test]
    fn reverse_mismatch_fails_before_any_sample() {
        let start = b"{\"event\":\"start\",\"data\":{\"test_start\":{\"reverse\":1}}}\n";
        let mut decoder = StreamDecoder::expecting(Direction::Upload);
        assert!(
            decoder
                .push(start, |_| panic!("unexpected sample"))
                .is_err()
        );
        assert!(
            decoder
                .push(INTERVAL, |_| panic!("unexpected sample"))
                .is_err()
        );
        let mut decoder = StreamDecoder::expecting(Direction::Download);
        decoder.push(start, |_| {}).unwrap();
        decoder.push(INTERVAL, |_| {}).unwrap();
        decoder.push(END, |_| {}).unwrap();
        let stats = decoder.finish().unwrap();
        assert_eq!(stats.direction, Some(Direction::Download));
    }
    #[test]
    fn chunks_crlf_and_multiple_lines_preserve_measured_indices_and_zero() {
        let mut d = StreamDecoder::default();
        let mut seen = Vec::new();
        d.push(&START[..5], |_| panic!("no samples before interval"))
            .unwrap();
        d.push(&START[5..], |_| panic!("no samples at start"))
            .unwrap();
        d.push(OMITTED, |_| panic!("no samples for omitted interval"))
            .unwrap();
        d.push(&INTERVAL[..20], |_| panic!("incomplete interval"))
            .unwrap();
        d.push(&[&INTERVAL[20..], ZERO, END].concat(), |s| {
            seen.push(s.to_vec())
        })
        .unwrap();
        assert_eq!(seen.len(), 2);
        assert_eq!(
            seen[0],
            vec![Sample {
                index: 2,
                mbps: 2.5000005
            }]
        );
        assert_eq!(
            seen[1][1],
            Sample {
                index: 3,
                mbps: 0.0
            }
        );
        let stats = d.finish().unwrap();
        assert_eq!(stats.interval_indices, vec![2, 3]);
        assert_eq!(stats.intervals, vec![2.5000005, 0.0]);
        assert_eq!(stats.mbps, 1.25);
        assert_eq!(stats.rtt_ms, Some(1.5));
    }
    #[test]
    fn malformed_truncated_utf8_bounds_and_order_are_never_success() {
        for input in [
            b"oops\n".as_slice(),
            b"\xff\n",
            INTERVAL,
            END,
            b"{\"event\":\"start\",\"data\":[]}\n",
            b"{\"event\":\"unknown\",\"data\":{}}\n",
        ] {
            let mut d = StreamDecoder::default();
            assert!(d.push(input, |_| {}).is_err());
            assert!(d.finish().is_err());
        }
        for tail in [
            START,
            b"{\"event\":\"interval\",\"data\":{\"sum\":{\"bits_per_second\":-1}}}\n",
            b"{\"event\":\"error\",\"data\":\"failed\"}\n",
        ] {
            let mut d = StreamDecoder::default();
            d.push(START, |_| {}).unwrap();
            assert!(d.push(tail, |_| {}).is_err());
            assert!(d.finish().is_err());
        }
        let mut d = StreamDecoder::default();
        d.push(START, |_| {}).unwrap();
        d.push(&END[..END.len() - 1], |_| {}).unwrap();
        assert!(d.finish().is_err());
        let mut d = StreamDecoder::default();
        d.push(&[START, END].concat(), |_| {}).unwrap();
        assert!(d.push(END, |_| {}).is_err());
        assert!(d.finish().is_err());
        let mut d = StreamDecoder::default();
        d.push(START, |_| {}).unwrap();
        assert!(d.finish().is_err());
        let mut d = StreamDecoder::default();
        assert!(d.push(&vec![b'a'; MAX_LINE + 1], |_| {}).is_err());
        let mut d = StreamDecoder::default();
        assert!(d.push(&vec![b'a'; MAX_TOTAL + 1], |_| {}).is_err());
    }
    #[test]
    fn error_before_start_and_following_end_remain_failure() {
        let mut d = StreamDecoder::default();
        assert!(matches!(d.push(b"{\"event\":\"error\",\"data\":\"connection refused\"}\n{\"event\":\"end\",\"data\":{}}\n", |_|{}),Err(DecodeError::Iperf(_))));
        assert!(d.push(END, |_| {}).is_err());
        assert!(d.finish().is_err());
    }
}
