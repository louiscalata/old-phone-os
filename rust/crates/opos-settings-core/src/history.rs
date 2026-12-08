// SPDX-License-Identifier: GPL-3.0-or-later
//! GPU Link history section: pure model, strict parser and view lines.
//!
//! Shim contract (v1), the only interface Settings uses:
//! - `opos-linkctl history stats` prints exactly three `key=value` lines,
//!   `entries=<u64>`, `bytes=<u64>` and `oldest_unix=<i64, 0 if empty>`, and exits 0.
//!   `oldest_unix` is the minimum entry timestamp in signed Unix seconds; only
//!   `entries == 0` marks an empty store, since a real timestamp may be zero
//!   or negative.
//! - `opos-linkctl history clear --confirm` exits 0 only after the clear is
//!   durable, 2 if `--confirm` is missing, and 1 on a storage error with a
//!   one-line message on stderr.

pub const HISTORY_TITLE: &str = "GPU Link history";
pub const CONFIRM_REQUIRED: &str = "Confirm required: re-run with --clear --confirm";
/// Longest stderr excerpt shown to the user, in characters.
pub const STDERR_LINE_CAP: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HistoryStats {
    pub entries: u64,
    pub bytes: u64,
    pub oldest_unix: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DegradedReason {
    BadOutput,
    Inconsistent,
    TimedOut,
    OutputTooLarge,
    /// The shim exited nonzero; `None` means it had no exit code (a signal).
    Exit(Option<i32>),
    CannotRun,
}

impl DegradedReason {
    pub fn copy(self) -> String {
        match self {
            Self::BadOutput => "bad output".into(),
            Self::Inconsistent => "inconsistent values".into(),
            Self::TimedOut => "timed out".into(),
            Self::OutputTooLarge => "output too large".into(),
            Self::Exit(Some(code)) => format!("exit {code}"),
            Self::Exit(None) => "no exit code".into(),
            Self::CannotRun => "cannot run".into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryState {
    Available(HistoryStats),
    Empty,
    NotAvailable,
    Degraded(DegradedReason),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClearOutcome {
    /// The shim exited 0: the clear is durable.
    Cleared,
    /// The shim exited 1; holds its sanitised first stderr line.
    StorageError(String),
    /// Timeout, signal or an exit code outside the contract.
    Unknown(DegradedReason),
    NotAvailable,
    /// The shim exited 2 (`--confirm` missing), which Settings never omits.
    InternalBug,
}

impl ClearOutcome {
    pub fn line(&self) -> String {
        match self {
            Self::Cleared => "Cleared".into(),
            Self::StorageError(message) => format!("Clear failed: {message}"),
            Self::Unknown(reason) => format!("Clear status unknown: {}", reason.copy()),
            Self::NotAvailable => "Not cleared: history not available".into(),
            Self::InternalBug => "Internal error: clear rejected by opos-linkctl (bug)".into(),
        }
    }

    /// Exit code for the Settings binary. Only `Cleared` is 0, so a script
    /// can never read "nothing was cleared" as success.
    pub fn exit_code(&self) -> i32 {
        match self {
            Self::Cleared => 0,
            Self::StorageError(_) | Self::Unknown(_) => 1,
            Self::NotAvailable => 4,
            Self::InternalBug => 70,
        }
    }
}

/// Canonical decimal only: `0`, or digits with no leading zero, with one
/// leading `-` where allowed. `+`, `-0` and `007` are rejected.
fn digits<T: std::str::FromStr>(value: &str, allow_minus: bool) -> Option<T> {
    let (negative, magnitude) = match value.strip_prefix('-') {
        Some(rest) if allow_minus => (true, rest),
        _ => (false, value),
    };
    let canonical = match magnitude.as_bytes() {
        [b'0'] => !negative,
        [b'1'..=b'9', rest @ ..] => rest.iter().all(u8::is_ascii_digit),
        _ => false,
    };
    if !canonical {
        return None;
    }
    value.parse().ok()
}

/// Strict parse: exactly the three keys once each, in any order, one per line.
/// One final newline is optional; nothing else is tolerated.
pub fn parse_stats(output: &[u8]) -> Result<HistoryStats, DegradedReason> {
    let bad = DegradedReason::BadOutput;
    let text = std::str::from_utf8(output).map_err(|_| bad)?;
    let text = text.strip_suffix('\n').unwrap_or(text);
    let (mut entries, mut bytes, mut oldest_unix) = (None, None, None);
    for line in text.split('\n') {
        let (key, value) = line.split_once('=').ok_or(bad)?;
        let seen = match key {
            "entries" => entries
                .replace(digits::<u64>(value, false).ok_or(bad)?)
                .is_some(),
            "bytes" => bytes
                .replace(digits::<u64>(value, false).ok_or(bad)?)
                .is_some(),
            "oldest_unix" => oldest_unix
                .replace(digits::<i64>(value, true).ok_or(bad)?)
                .is_some(),
            _ => return Err(bad),
        };
        if seen {
            return Err(bad);
        }
    }
    // No unknown key and no repeat, so three values means exactly three lines.
    match (entries, bytes, oldest_unix) {
        (Some(entries), Some(bytes), Some(oldest_unix)) => Ok(HistoryStats {
            entries,
            bytes,
            oldest_unix,
        }),
        _ => Err(bad),
    }
}

/// Maps parsed stats to a display state, rejecting inconsistent values.
/// Only `entries == 0` means empty, and then bytes and oldest must be zero
/// too. With entries, `oldest_unix` is the minimum entry timestamp in signed
/// Unix seconds, so zero (the epoch) and negative values are real timestamps.
pub fn classify(stats: HistoryStats) -> HistoryState {
    match (stats.entries, stats.bytes, stats.oldest_unix) {
        (0, 0, 0) => HistoryState::Empty,
        (0, _, _) => HistoryState::Degraded(DegradedReason::Inconsistent),
        _ => HistoryState::Available(stats),
    }
}

pub fn history_lines(state: &HistoryState) -> Vec<String> {
    let mut lines = vec![HISTORY_TITLE.to_string()];
    match state {
        HistoryState::Available(stats) => lines.extend([
            format!("Entries: {}", stats.entries),
            format!("Size: {} bytes", stats.bytes),
            format!("Oldest: {} (unix seconds)", stats.oldest_unix),
        ]),
        HistoryState::Empty => lines.push("No history".into()),
        HistoryState::NotAvailable => lines.push("History not available".into()),
        HistoryState::Degraded(reason) => {
            lines.push(format!("History unavailable (degraded): {}", reason.copy()))
        }
    }
    lines
}

/// Invisible characters that can reorder or hide text on a terminal: zero-width
/// and directional marks, bidi embeddings, overrides and isolates.
fn is_bidi_or_format(c: char) -> bool {
    matches!(
        c,
        '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
    )
}

/// First stderr line for display: lossy UTF-8, control, bidi and format
/// characters replaced, capped at [`STDERR_LINE_CAP`] characters. Empty input
/// gives a fixed fallback.
pub fn first_stderr_line(stderr: &[u8]) -> String {
    let text = String::from_utf8_lossy(stderr);
    let line = text.split('\n').next().unwrap_or("");
    let line = line.strip_suffix('\r').unwrap_or(line);
    if line.trim().is_empty() {
        return "storage error".into();
    }
    line.chars()
        .take(STDERR_LINE_CAP)
        .map(|c| match c {
            c if c.is_control() || is_bidi_or_format(c) => '\u{fffd}',
            c => c,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const OK: HistoryStats = HistoryStats {
        entries: 12,
        bytes: 34567,
        oldest_unix: 1_796_112_900,
    };

    #[test]
    fn parses_any_key_order_with_optional_final_newline() {
        for text in [
            "entries=12\nbytes=34567\noldest_unix=1796112900\n",
            "entries=12\nbytes=34567\noldest_unix=1796112900",
            "oldest_unix=1796112900\nentries=12\nbytes=34567\n",
            "bytes=34567\noldest_unix=1796112900\nentries=12\n",
        ] {
            assert_eq!(parse_stats(text.as_bytes()), Ok(OK), "{text:?}");
        }
    }

    #[test]
    fn parses_limits_and_negative_oldest() {
        let text = format!("entries={}\nbytes=0\noldest_unix={}\n", u64::MAX, i64::MIN);
        assert_eq!(
            parse_stats(text.as_bytes()),
            Ok(HistoryStats {
                entries: u64::MAX,
                bytes: 0,
                oldest_unix: i64::MIN
            })
        );
    }

    #[test]
    fn rejects_malformed_output() {
        let cases: &[(&str, &[u8])] = &[
            ("empty", b""),
            ("only newline", b"\n"),
            ("unknown key", b"entries=1\nbytes=2\nnewest_unix=3\n"),
            ("missing key", b"entries=1\nbytes=2\n"),
            ("duplicate key", b"entries=1\nentries=1\noldest_unix=3\n"),
            (
                "duplicate fourth",
                b"entries=1\nbytes=2\noldest_unix=3\nbytes=2\n",
            ),
            (
                "extra line",
                b"entries=1\nbytes=2\noldest_unix=3\nextra=4\n",
            ),
            ("trailing blank", b"entries=1\nbytes=2\noldest_unix=3\n\n"),
            ("leading blank", b"\nentries=1\nbytes=2\noldest_unix=3\n"),
            ("inner blank", b"entries=1\n\nbytes=2\noldest_unix=3\n"),
            ("no equals", b"entries 1\nbytes=2\noldest_unix=3\n"),
            ("empty value", b"entries=\nbytes=2\noldest_unix=3\n"),
            ("plus sign", b"entries=+1\nbytes=2\noldest_unix=3\n"),
            ("plus oldest", b"entries=1\nbytes=2\noldest_unix=+3\n"),
            ("minus zero", b"entries=0\nbytes=0\noldest_unix=-0\n"),
            ("leading zeros", b"entries=007\nbytes=2\noldest_unix=3\n"),
            ("double zero", b"entries=0\nbytes=00\noldest_unix=0\n"),
            (
                "leading zero oldest",
                b"entries=1\nbytes=2\noldest_unix=03\n",
            ),
            (
                "negative leading zero",
                b"entries=1\nbytes=2\noldest_unix=-03\n",
            ),
            ("negative entries", b"entries=-1\nbytes=2\noldest_unix=3\n"),
            ("negative bytes", b"entries=1\nbytes=-2\noldest_unix=3\n"),
            ("bare minus", b"entries=1\nbytes=2\noldest_unix=-\n"),
            ("double minus", b"entries=1\nbytes=2\noldest_unix=--3\n"),
            ("hex", b"entries=0x1\nbytes=2\noldest_unix=3\n"),
            ("letters", b"entries=one\nbytes=2\noldest_unix=3\n"),
            ("decimal point", b"entries=1.0\nbytes=2\noldest_unix=3\n"),
            (
                "space before value",
                b"entries= 1\nbytes=2\noldest_unix=3\n",
            ),
            ("space after value", b"entries=1 \nbytes=2\noldest_unix=3\n"),
            ("space in key", b"entries =1\nbytes=2\noldest_unix=3\n"),
            ("uppercase key", b"Entries=1\nbytes=2\noldest_unix=3\n"),
            ("crlf", b"entries=1\r\nbytes=2\r\noldest_unix=3\r\n"),
            ("nul", b"entries=1\0\nbytes=2\noldest_unix=3\n"),
            (
                "u64 overflow",
                b"entries=18446744073709551616\nbytes=2\noldest_unix=3\n",
            ),
            (
                "i64 overflow",
                b"entries=1\nbytes=2\noldest_unix=9223372036854775808\n",
            ),
            (
                "i64 underflow",
                b"entries=1\nbytes=2\noldest_unix=-9223372036854775809\n",
            ),
            ("invalid utf-8", b"entries=1\nbytes=2\noldest_unix=3\xff\n"),
            (
                "non-ascii digit",
                "entries=\u{0661}\nbytes=2\noldest_unix=3\n".as_bytes(),
            ),
        ];
        for (name, output) in cases {
            assert_eq!(
                parse_stats(output),
                Err(DegradedReason::BadOutput),
                "{name}"
            );
        }
    }

    #[test]
    fn classifies_empty_available_and_inconsistent() {
        let stats = |entries, oldest_unix| HistoryStats {
            entries,
            bytes: 0,
            oldest_unix,
        };
        assert_eq!(classify(stats(0, 0)), HistoryState::Empty);
        assert_eq!(classify(OK), HistoryState::Available(OK));
        let bytes_without_entries = HistoryStats {
            entries: 0,
            bytes: 4096,
            oldest_unix: 0,
        };
        for bad in [stats(0, 5), stats(0, -1), bytes_without_entries] {
            assert_eq!(
                classify(bad),
                HistoryState::Degraded(DegradedReason::Inconsistent),
                "{bad:?}"
            );
        }
    }

    /// With entries, every `oldest_unix` is a real timestamp: the epoch itself,
    /// before it, and both i64 limits.
    #[test]
    fn entries_with_any_oldest_are_available() {
        for oldest_unix in [0, -1, -86_400, 1, i64::MIN, i64::MAX] {
            for bytes in [0, 35] {
                let stats = HistoryStats {
                    entries: 1,
                    bytes,
                    oldest_unix,
                };
                assert_eq!(classify(stats), HistoryState::Available(stats), "{stats:?}");
            }
        }
    }

    /// Values the real shim printed for entries at and before the epoch.
    #[test]
    fn epoch_and_pre_epoch_oldest_are_parsed_and_shown() {
        for (output, oldest_line) in [
            (
                "entries=1\nbytes=35\noldest_unix=0\n",
                "Oldest: 0 (unix seconds)",
            ),
            (
                "entries=2\nbytes=77\noldest_unix=-86400\n",
                "Oldest: -86400 (unix seconds)",
            ),
        ] {
            let state = classify(parse_stats(output.as_bytes()).unwrap());
            assert!(matches!(state, HistoryState::Available(_)), "{output:?}");
            assert_eq!(history_lines(&state)[3], oldest_line, "{output:?}");
        }
    }

    #[test]
    fn parses_zero_and_rejects_non_canonical_numbers() {
        assert_eq!(
            parse_stats(b"entries=0\nbytes=0\noldest_unix=0\n"),
            Ok(HistoryStats {
                entries: 0,
                bytes: 0,
                oldest_unix: 0
            })
        );
        assert_eq!(digits::<u64>("10", false), Some(10));
        assert_eq!(digits::<i64>("-10", true), Some(-10));
        for value in ["", "-", "+0", "+1", "-0", "00", "007", "-007", "--1", "1-"] {
            assert_eq!(digits::<i64>(value, true), None, "{value:?}");
        }
        assert_eq!(digits::<u64>("-1", false), None);
    }

    #[test]
    fn view_lines_for_each_state() {
        assert_eq!(
            history_lines(&HistoryState::Available(OK)),
            [
                "GPU Link history",
                "Entries: 12",
                "Size: 34567 bytes",
                "Oldest: 1796112900 (unix seconds)",
            ]
        );
        assert_eq!(
            history_lines(&HistoryState::Empty),
            ["GPU Link history", "No history"]
        );
        assert_eq!(
            history_lines(&HistoryState::NotAvailable),
            ["GPU Link history", "History not available"]
        );
        assert_eq!(
            history_lines(&HistoryState::Degraded(DegradedReason::Exit(Some(1)))),
            ["GPU Link history", "History unavailable (degraded): exit 1"]
        );
    }

    #[test]
    fn clear_outcome_lines_and_exit_codes() {
        let cases = [
            (ClearOutcome::Cleared, "Cleared", 0),
            (
                ClearOutcome::StorageError("disk full".into()),
                "Clear failed: disk full",
                1,
            ),
            (
                ClearOutcome::Unknown(DegradedReason::TimedOut),
                "Clear status unknown: timed out",
                1,
            ),
            (
                ClearOutcome::NotAvailable,
                "Not cleared: history not available",
                4,
            ),
            (
                ClearOutcome::InternalBug,
                "Internal error: clear rejected by opos-linkctl (bug)",
                70,
            ),
        ];
        for (outcome, line, code) in cases {
            assert_eq!(outcome.line(), line);
            assert_eq!(outcome.exit_code(), code);
        }
    }

    #[test]
    fn stderr_line_is_first_sanitised_and_capped() {
        assert_eq!(first_stderr_line(b"disk full\nmore\n"), "disk full");
        assert_eq!(first_stderr_line(b"disk full\r\n"), "disk full");
        assert_eq!(first_stderr_line(b""), "storage error");
        assert_eq!(first_stderr_line(b"  \nsecond\n"), "storage error");
        assert_eq!(
            first_stderr_line(b"a\x1b[31mb\xff\tc"),
            "a\u{fffd}[31mb\u{fffd}\u{fffd}c"
        );
        for hidden in [
            '\u{061c}', '\u{200b}', '\u{200d}', '\u{200f}', '\u{202a}', '\u{202e}', '\u{2066}',
            '\u{2069}',
        ] {
            assert_eq!(
                first_stderr_line(format!("a{hidden}b").as_bytes()),
                "a\u{fffd}b",
                "{:04x}",
                hidden as u32
            );
        }
        // Neighbours of the replaced ranges, and ordinary text, pass through.
        let kept = "\u{061b}\u{200a}\u{2010} \u{e9}\u{4e2d}";
        assert_eq!(first_stderr_line(kept.as_bytes()), kept);
        let long = "\u{e9}".repeat(STDERR_LINE_CAP + 50);
        assert_eq!(
            first_stderr_line(long.as_bytes()),
            "\u{e9}".repeat(STDERR_LINE_CAP)
        );
    }
}
