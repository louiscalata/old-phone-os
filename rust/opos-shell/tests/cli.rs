// SPDX-License-Identifier: GPL-3.0-or-later
// Written by Qwen4-35B-A3B; review fixes by Codex gpt-6.2-sol

//! Integration tests for the `opos-shell` command line.

use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_opos-shell");

const USAGE: &str = "opos-shell: usage: opos-shell [kiosk|run] | opos-shell plan [--posture NAME] | opos-shell settings-launch --x N --y N [--posture NAME]\n";

fn shell(args: &[&str]) -> Output {
    Command::new(BIN)
        .args(args)
        .output()
        .expect("run opos-shell")
}

fn stdout_of(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).expect("utf-8 stdout")
}

fn stderr_of(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).expect("utf-8 stderr")
}

#[test]
fn plan_prints_the_spanned_layout() {
    let out = shell(&["plan"]);
    assert!(out.status.success());
    assert_eq!(stderr_of(&out), "");
    assert_eq!(
        stdout_of(&out),
        "posture=spanned\n\
         gpu_link=0,0,2784,1800\n\
         settings_hotspot=2688,0,96,96\n\
         dark=1350,0,84,1800\n\
         span_hinge=true\n"
    );
}

#[cfg(unix)]
#[test]
fn plan_with_broken_stdout_exits_two() {
    use std::process::Stdio;

    // Keep the write end after the child closes the read end of its stdin pipe.
    let mut reader = Command::new(BIN)
        .arg("unknown")
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start pipe reader");
    let writer = reader.stdin.take().expect("pipe writer");
    reader.wait_with_output().expect("wait for pipe reader");

    let out = Command::new(BIN)
        .arg("plan")
        .stdout(Stdio::from(writer))
        .output()
        .expect("run opos-shell with a broken pipe");
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr_of(&out).starts_with("opos-shell: failed to write plan: "));
}

#[test]
fn plan_with_explicit_spanned_matches_the_default() {
    let out = shell(&["plan", "--posture", "spanned"]);
    assert!(out.status.success());
    assert_eq!(
        stdout_of(&out),
        stdout_of(&shell(&["plan"])),
        "explicit spanned must equal the default posture"
    );
}

#[test]
fn closed_has_no_hotspot() {
    let out = shell(&["plan", "--posture", "closed"]);
    assert!(out.status.success());
    let text = stdout_of(&out);
    assert!(text.contains("settings_hotspot=none\n"), "got {text}");
    assert!(text.starts_with("posture=closed\n"), "got {text}");
}

#[test]
fn single_right_uses_the_right_panel() {
    let out = shell(&["plan", "--posture", "single-right"]);
    assert!(out.status.success());
    let text = stdout_of(&out);
    assert!(text.contains("gpu_link=1434,0,1350,1800\n"), "got {text}");
}

#[test]
fn unknown_posture_exits_two() {
    let out = shell(&["plan", "--posture", "sideways"]);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(stdout_of(&out), "");
    assert_eq!(stderr_of(&out), "opos-shell: unknown posture sideways\n");
}

// Always terminate and reap the exact child, including if an assertion fails.
struct KioskChild(std::process::Child);

impl Drop for KioskChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn assert_kiosk_stays_running(args: &[&str]) {
    let mut child = KioskChild(
        Command::new(BIN)
            .args(args)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("start kiosk"),
    );
    std::thread::sleep(std::time::Duration::from_millis(400));
    assert!(child.0.try_wait().expect("check kiosk status").is_none());
}

#[test]
fn no_arguments_keeps_running() {
    assert_kiosk_stays_running(&[]);
}

#[test]
fn kiosk_keeps_running() {
    assert_kiosk_stays_running(&["kiosk"]);
}

#[test]
fn run_alias_keeps_running() {
    assert_kiosk_stays_running(&["run"]);
}

#[test]
fn kiosk_and_run_reject_extra_arguments() {
    for command in ["kiosk", "run"] {
        let out = shell(&[command, "extra"]);
        assert_eq!(out.status.code(), Some(2));
        assert_eq!(stdout_of(&out), "");
        assert_eq!(stderr_of(&out), USAGE);
    }
}

#[test]
fn missing_posture_value_exits_two() {
    let out = shell(&["plan", "--posture"]);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(stdout_of(&out), "");
    assert_eq!(stderr_of(&out), USAGE);
}

#[test]
fn extra_arguments_exit_two() {
    let out = shell(&["plan", "extra"]);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(stdout_of(&out), "");
    assert_eq!(stderr_of(&out), USAGE);
}

#[test]
fn extra_argument_takes_precedence_over_unknown_posture() {
    let out = shell(&["plan", "--posture", "nope", "extra"]);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(stdout_of(&out), "");
    assert_eq!(stderr_of(&out), USAGE);
}

#[cfg(unix)]
#[test]
fn non_utf8_argument_exits_two_with_usage() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let out = Command::new(BIN)
        .args(["plan", "--posture"])
        .arg(OsStr::from_bytes(b"\xff"))
        .output()
        .expect("run opos-shell");
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(stdout_of(&out), "");
    assert_eq!(stderr_of(&out), USAGE);
}

#[test]
fn unknown_subcommand_exits_two() {
    let out = shell(&["frobnicate"]);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(stdout_of(&out), "");
    assert_eq!(stderr_of(&out), USAGE);
}

#[test]
fn settings_launch_reports_hits_misses_and_closed() {
    for (args, expected) in [
        (
            vec!["--x", "2783", "--y", "0"],
            "/usr/libexec/opos/opos-settings",
        ),
        (vec!["--x", "2687", "--y", "0"], "none"),
        (vec!["--x", "2784", "--y", "0"], "none"),
        (vec!["--x", "2783", "--y", "96"], "none"),
        (vec!["--x", "-1", "--y", "0"], "none"),
        (
            vec!["--x", "2783", "--y", "0", "--posture", "closed"],
            "none",
        ),
        (
            vec!["--posture", "single-left", "--y", "0", "--x", "1349"],
            "/usr/libexec/opos/opos-settings",
        ),
    ] {
        let mut command = vec!["settings-launch"];
        command.extend(args);
        let out = shell(&command);
        assert!(out.status.success());
        assert_eq!(stdout_of(&out), format!("settings_launch={expected}\n"));
        assert_eq!(stderr_of(&out), "");
    }
}

#[test]
fn settings_launch_invalid_coordinates_exit_two() {
    for flag in ["--x", "--y"] {
        for value in ["nope", "1.5", "NaN", "2147483648", "-2147483649", ""] {
            let other = if flag == "--x" { "--y" } else { "--x" };
            let out = shell(&["settings-launch", flag, value, other, "0"]);
            assert_eq!(out.status.code(), Some(2));
            assert_eq!(stdout_of(&out), "");
            assert!(stderr_of(&out).contains(&format!("invalid coordinate for {flag}")));
        }
    }
}

#[test]
fn settings_launch_usage_errors_exit_two() {
    for args in [
        vec![],
        vec!["--x", "0"],
        vec!["--y", "0"],
        vec!["--x", "0", "--y"],
        vec!["--x", "0", "--y", "0", "extra"],
        vec!["--x", "0", "--y", "0", "--z", "0"],
        vec!["--x", "0", "--y", "0", "--x", "1"],
        vec![
            "--x",
            "0",
            "--y",
            "0",
            "--posture",
            "closed",
            "--posture",
            "tent",
        ],
    ] {
        let mut command = vec!["settings-launch"];
        command.extend(args);
        let out = shell(&command);
        assert_eq!(out.status.code(), Some(2));
        assert_eq!(stdout_of(&out), "");
        assert_eq!(stderr_of(&out), USAGE);
    }
    let out = shell(&[
        "settings-launch",
        "--x",
        "0",
        "--y",
        "0",
        "--posture",
        "sideways",
    ]);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(stdout_of(&out), "");
    assert_eq!(stderr_of(&out), "opos-shell: unknown posture sideways\n");
}
