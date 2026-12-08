// SPDX-License-Identifier: GPL-3.0-or-later
//! GPU Link history section against a fake `opos-linkctl` shell script.
#![cfg(unix)]

use std::{
    fs,
    io::{ErrorKind, Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
    process::{Command, Output, Stdio},
    sync::{
        atomic::{AtomicUsize, Ordering},
        PoisonError, RwLock,
    },
};

/// Behaviour comes from the environment; every call appends its argv to a log.
const FAKE: &str = r#"#!/bin/sh
printf '%s\n' "$*" >> "$FAKE_LOG"
case "$1 $2" in
"history stats")
    if [ -n "$FAKE_STATS_BIG" ]; then
        i=0
        while [ "$i" -lt 600 ]; do
            printf 'entries=1\n'
            i=$((i + 1))
        done
        exit 0
    fi
    printf '%s' "$FAKE_STATS_OUT"
    printf '%s' "$FAKE_STATS_ERR_RAW" >&2
    [ -z "$FAKE_STATS_KILL" ] || kill -9 $$
    # exec, so the kill on timeout reaches the sleep itself.
    [ -z "$FAKE_STATS_HANG" ] || exec sleep "$FAKE_STATS_HANG"
    exit "${FAKE_STATS_EXIT:-0}"
    ;;
"history clear")
    [ "$3" = "--confirm" ] || exit 2
    [ -z "$FAKE_CLEAR_KILL" ] || kill -9 $$
    [ -z "$FAKE_CLEAR_HANG" ] || exec sleep "$FAKE_CLEAR_HANG"
    [ -z "$FAKE_CLEAR_DELAY" ] || sleep "$FAKE_CLEAR_DELAY"
    if [ -n "$FAKE_CLEAR_BIG" ]; then
        # 200000 bytes: more than a pipe holds and far over the stats limit.
        i=0
        while [ "$i" -lt 2000 ]; do
            printf '%0100d' 0
            i=$((i + 1))
        done
    fi
    if [ -n "$FAKE_CLEAR_ERR" ]; then
        printf '%s\n' "$FAKE_CLEAR_ERR" >&2
    fi
    printf '%s' "$FAKE_CLEAR_ERR_RAW" >&2
    exit "${FAKE_CLEAR_EXIT:-0}"
    ;;
esac
exit 64
"#;

const STATS_OK: &str = "entries=12\nbytes=34567\noldest_unix=1796112900\n";
const SHOWN_OK: &str =
    "GPU Link history\nEntries: 12\nSize: 34567 bytes\nOldest: 1796112900 (unix seconds)\n";

/// Executing a file that any process still holds open for writing fails with
/// ETXTBSY, and a fork in another test thread briefly copies such a handle.
/// Scripts are written under the write lock and children start under the read
/// lock, so no fork overlaps an open script.
static SPAWN: RwLock<()> = RwLock::new(());
static NEXT: AtomicUsize = AtomicUsize::new(0);

struct Fake {
    dir: PathBuf,
}

impl Fake {
    fn new() -> Self {
        // A stale directory from an earlier run with the same pid is skipped,
        // never reused or removed.
        let dir = loop {
            let dir = std::env::temp_dir().join(format!(
                "opos-history-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&dir) {
                Ok(()) => break dir,
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(error) => panic!("cannot create {}: {error}", dir.display()),
            }
        };
        let fake = Self { dir };
        let _guard = SPAWN.write().unwrap_or_else(PoisonError::into_inner);
        let mut script = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o755)
            .open(fake.script())
            .unwrap();
        script.write_all(FAKE.as_bytes()).unwrap();
        drop(script);
        fake
    }

    fn script(&self) -> PathBuf {
        self.dir.join("opos-linkctl")
    }

    fn log(&self) -> Vec<String> {
        match fs::read_to_string(self.dir.join("argv.log")) {
            Ok(log) => log.lines().map(String::from).collect(),
            Err(_) => Vec::new(),
        }
    }

    /// Runs `opos-settings --screen history --linkctl <fake>` plus `args`.
    fn settings(&self, args: &[&str], env: &[(&str, &str)]) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_opos-settings"));
        command
            .args(["--screen", "history", "--linkctl"])
            .arg(self.script())
            .args(args)
            .env("FAKE_LOG", self.dir.join("argv.log"))
            .envs(env.iter().copied());
        run(command)
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        // Best effort: a panic here would abort a test that is already failing.
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn run(mut command: Command) -> Output {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let child = {
        let _guard = SPAWN.read().unwrap_or_else(PoisonError::into_inner);
        command.spawn().unwrap()
    };
    child.wait_with_output().unwrap()
}

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap()
}

#[test]
fn stats_success() {
    let fake = Fake::new();
    let output = fake.settings(&[], &[("FAKE_STATS_OUT", STATS_OK)]);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stdout(&output), SHOWN_OK);
    assert_eq!(fake.log(), ["history stats"]);
}

#[test]
fn empty_history() {
    let fake = Fake::new();
    let output = fake.settings(
        &[],
        &[("FAKE_STATS_OUT", "entries=0\nbytes=0\noldest_unix=0\n")],
    );
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stdout(&output), "GPU Link history\nNo history\n");
}

#[test]
fn malformed_or_inconsistent_stats_are_degraded() {
    let fake = Fake::new();
    for (name, stats, reason) in [
        (
            "unknown key",
            "entries=1\nbytes=2\nnewest_unix=3\n",
            "bad output",
        ),
        ("missing key", "entries=1\nbytes=2\n", "bad output"),
        (
            "duplicate key",
            "entries=1\nentries=1\noldest_unix=3\n",
            "bad output",
        ),
        (
            "bad number",
            "entries=twelve\nbytes=2\noldest_unix=3\n",
            "bad output",
        ),
        (
            "overflow",
            "entries=18446744073709551616\nbytes=2\noldest_unix=3\n",
            "bad output",
        ),
        (
            "extra line",
            "entries=1\nbytes=2\noldest_unix=3\nextra=4\n",
            "bad output",
        ),
        (
            "blank line",
            "entries=1\nbytes=2\noldest_unix=3\n\n",
            "bad output",
        ),
        ("no output", "", "bad output"),
        (
            "oldest without entries",
            "entries=0\nbytes=0\noldest_unix=3\n",
            "inconsistent values",
        ),
        (
            "negative oldest without entries",
            "entries=0\nbytes=0\noldest_unix=-3\n",
            "inconsistent values",
        ),
        (
            "bytes without entries",
            "entries=0\nbytes=4096\noldest_unix=0\n",
            "inconsistent values",
        ),
        (
            "leading zeros",
            "entries=007\nbytes=2\noldest_unix=3\n",
            "bad output",
        ),
        (
            "minus zero",
            "entries=0\nbytes=0\noldest_unix=-0\n",
            "bad output",
        ),
    ] {
        let output = fake.settings(&[], &[("FAKE_STATS_OUT", stats)]);
        assert_eq!(output.status.code(), Some(0), "{name}");
        assert_eq!(
            stdout(&output),
            format!("GPU Link history\nHistory unavailable (degraded): {reason}\n"),
            "{name}"
        );
    }
}

/// Output captured from the real `opos-linkctl` shim talking to a running
/// history daemon, replayed byte for byte by the fake.
const REAL_EMPTY: &str = include_str!("fixtures/real-linkctl/stats-empty.stdout");
const REAL_TWO_ENTRIES: &str = include_str!("fixtures/real-linkctl/stats-two-entries.stdout");
const REAL_OLDEST_ZERO: &str = include_str!("fixtures/real-linkctl/stats-oldest-zero.stdout");
const REAL_OLDEST_NEGATIVE: &str =
    include_str!("fixtures/real-linkctl/stats-oldest-negative.stdout");
/// Stderr of the real shim with no daemon running; it exited 1 with no stdout.
const REAL_NO_DAEMON_ERR: &str = include_str!("fixtures/real-linkctl/stats-no-daemon.stderr");

#[test]
fn real_shim_stats_are_shown() {
    let fake = Fake::new();
    for (name, stats, body) in [
        ("empty", REAL_EMPTY, "No history\n"),
        (
            "two entries",
            REAL_TWO_ENTRIES,
            "Entries: 2\nSize: 55 bytes\nOldest: 1796112900 (unix seconds)\n",
        ),
        (
            "oldest at the epoch",
            REAL_OLDEST_ZERO,
            "Entries: 1\nSize: 35 bytes\nOldest: 0 (unix seconds)\n",
        ),
        (
            "oldest before the epoch",
            REAL_OLDEST_NEGATIVE,
            "Entries: 2\nSize: 77 bytes\nOldest: -86400 (unix seconds)\n",
        ),
    ] {
        let output = fake.settings(&[], &[("FAKE_STATS_OUT", stats)]);
        assert_eq!(output.status.code(), Some(0), "{name}");
        assert_eq!(
            stdout(&output),
            format!("GPU Link history\n{body}"),
            "{name}"
        );
    }
}

#[test]
fn real_shim_without_a_daemon_is_degraded_and_clear_fails() {
    assert_eq!(
        REAL_NO_DAEMON_ERR,
        "opos-linkctl: history service unavailable or invalid reply\n"
    );
    let no_daemon = [
        ("FAKE_STATS_EXIT", "1"),
        ("FAKE_STATS_ERR_RAW", REAL_NO_DAEMON_ERR),
        ("FAKE_CLEAR_EXIT", "1"),
        ("FAKE_CLEAR_ERR_RAW", REAL_NO_DAEMON_ERR),
    ];
    let degraded = "GPU Link history\nHistory unavailable (degraded): exit 1\n";

    let fake = Fake::new();
    let output = fake.settings(&[], &no_daemon);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stdout(&output), degraded);
    assert_eq!(fake.log(), ["history stats"]);

    let fake = Fake::new();
    let output = fake.settings(&["--clear", "--confirm"], &no_daemon);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        stdout(&output),
        format!(
            "{degraded}Clear failed: opos-linkctl: history service unavailable or invalid reply\n"
        )
    );
    assert!(!stdout(&output).contains("Cleared"));
    assert_eq!(fake.log(), ["history stats", "history clear --confirm"]);
}

#[test]
fn missing_binary_is_not_available() {
    let fake = Fake::new();
    let mut command = Command::new(env!("CARGO_BIN_EXE_opos-settings"));
    command
        .args(["--screen", "history", "--linkctl"])
        .arg(fake.dir.join("no-such-linkctl"));
    let output = run(command);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stdout(&output), "GPU Link history\nHistory not available\n");
    assert!(output.stderr.is_empty());
}

#[test]
fn injected_root_without_linkctl_never_runs_a_host_shim() {
    let fake = Fake::new();
    // A shim named opos-linkctl is first on PATH, yet must not be run.
    let mut command = Command::new(env!("CARGO_BIN_EXE_opos-settings"));
    command
        .args(["--screen", "history", "--root"])
        .arg(&fake.dir)
        .env("PATH", &fake.dir)
        .env("FAKE_LOG", fake.dir.join("argv.log"))
        .env("FAKE_STATS_OUT", STATS_OK);
    let output = run(command);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stdout(&output), "GPU Link history\nHistory not available\n");
    assert!(fake.log().is_empty());
}

#[test]
fn default_shim_is_found_on_path() {
    let fake = Fake::new();
    let mut command = Command::new(env!("CARGO_BIN_EXE_opos-settings"));
    command
        .args(["--screen", "history"])
        .env("PATH", format!("{}:/usr/bin:/bin", fake.dir.display()))
        .env("FAKE_LOG", fake.dir.join("argv.log"))
        .env("FAKE_STATS_OUT", STATS_OK);
    let output = run(command);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stdout(&output), SHOWN_OK);
    assert_eq!(fake.log(), ["history stats"]);
}

#[test]
fn stats_nonzero_exit_is_degraded_even_with_valid_output() {
    let fake = Fake::new();
    let output = fake.settings(
        &[],
        &[("FAKE_STATS_OUT", STATS_OK), ("FAKE_STATS_EXIT", "1")],
    );
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        stdout(&output),
        "GPU Link history\nHistory unavailable (degraded): exit 1\n"
    );
}

#[test]
fn oversized_stats_output_is_degraded() {
    let fake = Fake::new();
    let output = fake.settings(&[], &[("FAKE_STATS_BIG", "1")]);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        stdout(&output),
        "GPU Link history\nHistory unavailable (degraded): output too large\n"
    );
}

#[test]
fn clear_without_confirm_prompts_and_never_calls_clear() {
    let fake = Fake::new();
    let output = fake.settings(&["--clear"], &[("FAKE_STATS_OUT", STATS_OK)]);
    assert_eq!(output.status.code(), Some(3));
    assert_eq!(
        stdout(&output),
        format!("{SHOWN_OK}Confirm required: re-run with --clear --confirm\n")
    );
    let log = fake.log();
    assert_eq!(log, ["history stats"]);
    assert!(!log.iter().any(|argv| argv.contains("clear")));
}

#[test]
fn clear_with_confirm_shows_cleared_after_stats() {
    let fake = Fake::new();
    let output = fake.settings(&["--clear", "--confirm"], &[("FAKE_STATS_OUT", STATS_OK)]);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stdout(&output), format!("{SHOWN_OK}Cleared\n"));
    assert_eq!(fake.log(), ["history stats", "history clear --confirm"]);
}

#[test]
fn clear_storage_error_surfaces_first_stderr_line() {
    let fake = Fake::new();
    let output = fake.settings(
        &["--clear", "--confirm"],
        &[
            ("FAKE_STATS_OUT", STATS_OK),
            ("FAKE_CLEAR_EXIT", "1"),
            ("FAKE_CLEAR_ERR", "store locked\x1b[0m\nsecond line"),
        ],
    );
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        stdout(&output),
        format!("{SHOWN_OK}Clear failed: store locked\u{fffd}[0m\n")
    );
    assert!(!stdout(&output).contains("Cleared"));
}

#[test]
fn clear_storage_error_without_message_uses_a_fallback() {
    let fake = Fake::new();
    let output = fake.settings(
        &["--clear", "--confirm"],
        &[("FAKE_STATS_OUT", STATS_OK), ("FAKE_CLEAR_EXIT", "1")],
    );
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        stdout(&output),
        format!("{SHOWN_OK}Clear failed: storage error\n")
    );
}

#[test]
fn clear_exit_two_is_an_internal_bug() {
    let fake = Fake::new();
    let output = fake.settings(
        &["--clear", "--confirm"],
        &[("FAKE_STATS_OUT", STATS_OK), ("FAKE_CLEAR_EXIT", "2")],
    );
    assert_eq!(output.status.code(), Some(70));
    assert_eq!(
        stdout(&output),
        format!("{SHOWN_OK}Internal error: clear rejected by opos-linkctl (bug)\n")
    );
}

#[test]
fn clear_with_unexpected_exit_code_is_unknown() {
    let fake = Fake::new();
    let output = fake.settings(
        &["--clear", "--confirm"],
        &[("FAKE_STATS_OUT", STATS_OK), ("FAKE_CLEAR_EXIT", "9")],
    );
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        stdout(&output),
        format!("{SHOWN_OK}Clear status unknown: exit 9\n")
    );
}

#[test]
fn confirmed_clear_with_a_missing_shim_exits_four() {
    let fake = Fake::new();
    let mut command = Command::new(env!("CARGO_BIN_EXE_opos-settings"));
    command
        .args(["--screen", "history", "--linkctl"])
        .arg(fake.dir.join("no-such-linkctl"))
        .args(["--clear", "--confirm"]);
    let output = run(command);
    assert_eq!(output.status.code(), Some(4));
    assert_eq!(
        stdout(&output),
        "GPU Link history\nHistory not available\nNot cleared: history not available\n"
    );
    assert!(!stdout(&output).contains("\nCleared"));
}

#[test]
fn clear_is_not_killed_by_large_stdout() {
    let fake = Fake::new();
    let output = fake.settings(
        &["--clear", "--confirm"],
        &[("FAKE_STATS_OUT", STATS_OK), ("FAKE_CLEAR_BIG", "1")],
    );
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stdout(&output), format!("{SHOWN_OK}Cleared\n"));
}

#[test]
fn clear_storage_error_survives_large_stdout() {
    let fake = Fake::new();
    let output = fake.settings(
        &["--clear", "--confirm"],
        &[
            ("FAKE_STATS_OUT", STATS_OK),
            ("FAKE_CLEAR_BIG", "1"),
            ("FAKE_CLEAR_EXIT", "1"),
            ("FAKE_CLEAR_ERR", "disk full"),
        ],
    );
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        stdout(&output),
        format!("{SHOWN_OK}Clear failed: disk full\n")
    );
}

/// Decision: the user confirmed, so the clear is attempted even when the
/// stats could not be read.
#[test]
fn confirmed_clear_is_still_attempted_when_stats_are_degraded() {
    let fake = Fake::new();
    let output = fake.settings(
        &["--clear", "--confirm"],
        &[("FAKE_STATS_OUT", STATS_OK), ("FAKE_STATS_EXIT", "1")],
    );
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        stdout(&output),
        "GPU Link history\nHistory unavailable (degraded): exit 1\nCleared\n"
    );
    assert_eq!(fake.log(), ["history stats", "history clear --confirm"]);
}

#[test]
fn stats_timeout_is_degraded() {
    let fake = Fake::new();
    // Stats get 2 seconds; the valid output must not be shown.
    let output = fake.settings(
        &[],
        &[("FAKE_STATS_OUT", STATS_OK), ("FAKE_STATS_HANG", "30")],
    );
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        stdout(&output),
        "GPU Link history\nHistory unavailable (degraded): timed out\n"
    );
}

#[test]
fn stats_killed_by_a_signal_is_degraded() {
    let fake = Fake::new();
    let output = fake.settings(
        &[],
        &[("FAKE_STATS_OUT", STATS_OK), ("FAKE_STATS_KILL", "1")],
    );
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        stdout(&output),
        "GPU Link history\nHistory unavailable (degraded): no exit code\n"
    );
}

/// Slow by design: the clear deadline is 10 seconds.
#[test]
fn clear_timeout_is_unknown() {
    let fake = Fake::new();
    let output = fake.settings(
        &["--clear", "--confirm"],
        &[("FAKE_STATS_OUT", STATS_OK), ("FAKE_CLEAR_HANG", "60")],
    );
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        stdout(&output),
        format!("{SHOWN_OK}Clear status unknown: timed out\n")
    );
}

#[test]
fn clear_killed_by_a_signal_is_unknown() {
    let fake = Fake::new();
    let output = fake.settings(
        &["--clear", "--confirm"],
        &[("FAKE_STATS_OUT", STATS_OK), ("FAKE_CLEAR_KILL", "1")],
    );
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        stdout(&output),
        format!("{SHOWN_OK}Clear status unknown: no exit code\n")
    );
}

/// Once the clear has run, a lost stdout must not change the exit code to the
/// usage code 2.
#[test]
fn exit_code_is_the_clear_outcome_when_stdout_is_gone() {
    for (clear_exit, expected) in [("0", 0), ("1", 1)] {
        let fake = Fake::new();
        let mut command = Command::new(env!("CARGO_BIN_EXE_opos-settings"));
        command
            .args(["--screen", "history", "--linkctl"])
            .arg(fake.script())
            .args(["--clear", "--confirm"])
            .env("FAKE_LOG", fake.dir.join("argv.log"))
            .env("FAKE_STATS_OUT", STATS_OK)
            .env("FAKE_CLEAR_DELAY", "1")
            .env("FAKE_CLEAR_EXIT", clear_exit)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = {
            let _guard = SPAWN.read().unwrap_or_else(PoisonError::into_inner);
            command.spawn().unwrap()
        };
        // Read the stats, then close the pipe while the clear is still running.
        let mut pipe = child.stdout.take().unwrap();
        let mut shown = vec![0; SHOWN_OK.len()];
        pipe.read_exact(&mut shown).unwrap();
        assert_eq!(shown, SHOWN_OK.as_bytes());
        drop(pipe);
        let output = child.wait_with_output().unwrap();
        assert_eq!(
            output.status.code(),
            Some(expected),
            "clear exit {clear_exit}"
        );
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("cannot write output"),
            "clear exit {clear_exit}"
        );
        assert_eq!(fake.log(), ["history stats", "history clear --confirm"]);
    }
}

#[test]
fn history_flag_misuse_is_a_usage_error_and_runs_nothing() {
    let fake = Fake::new();
    let script = fake.script();
    let script = script.to_str().unwrap();
    for args in [
        &["--screen", "history", "--linkctl", script, "--confirm"][..],
        &["--screen", "about", "--linkctl", script, "--clear"],
        &["--screen", "about", "--linkctl", script, "--confirm"],
        &["--screen", "about", "--linkctl", script],
        &["--linkctl", script, "--clear", "--confirm"],
    ] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_opos-settings"));
        command
            .args(args)
            .env("FAKE_LOG", fake.dir.join("argv.log"))
            .env("FAKE_STATS_OUT", STATS_OK);
        let output = run(command);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
        assert!(!output.stderr.is_empty(), "{args:?}");
    }
    assert!(fake.log().is_empty());
}
