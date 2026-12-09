// SPDX-License-Identifier: GPL-3.0-or-later

use crate::runner::Runner;
use std::io::Write;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LockState {
    Unlocked,
    Locked,
    Unknown(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryResult {
    pub query: String,
    pub supported: bool,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TruthReport {
    pub results: Vec<QueryResult>,
    pub lock: LockState,
    pub unlock_ability: Option<u8>,
    pub current_slot: Option<String>,
    pub slot_unbootable_a: Option<bool>,
    pub slot_unbootable_b: Option<bool>,
    pub battery_percent: Option<u8>,
}

impl TruthReport {
    pub fn render(&self) -> String {
        let mut out = String::new();

        for result in &self.results {
            let state = if result.supported {
                "supported"
            } else {
                "NOT SUPPORTED/FAILED"
            };
            out.push_str(&format!("{}: {}: {}\n", result.query, state, result.value));
        }

        match &self.lock {
            LockState::Unlocked => out.push_str("LOCK STATE: UNLOCKED\n"),
            LockState::Locked => out.push_str("LOCK STATE: LOCKED\n"),
            LockState::Unknown(reason) => {
                out.push_str(&format!("LOCK STATE: UNKNOWN ({reason})\n"));
            }
        }

        match self.unlock_ability {
            Some(value) => out.push_str(&format!("UNLOCK ABILITY: {value}\n")),
            None => out.push_str("UNLOCK ABILITY: UNKNOWN\n"),
        }

        match self.current_slot.as_deref() {
            Some("a") => out.push_str("CURRENT SLOT: a\n"),
            Some("b") => out.push_str("CURRENT SLOT: b\n"),
            _ => out.push_str("CURRENT SLOT: unknown\n"),
        }

        out.push_str(
            "AVB CUSTOM KEY: UNKNOWN (no documented getvar or oem query for it on this bootloader; never write or erase it)\n",
        );
        out.push_str("Android props are not used for the lock decision.\n");
        out
    }
}

pub fn parse_getvar(output: &str, var: &str) -> Option<String> {
    if var.is_empty() {
        return None;
    }

    output.lines().find_map(|line| {
        let line = line.trim();
        let line = line
            .strip_prefix("(bootloader)")
            .unwrap_or(line)
            .trim_start();
        let value = line.strip_prefix(var)?.strip_prefix(':')?;
        Some(value.trim().to_owned())
    })
}

fn lock_value(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "yes" | "true" => Some(true),
        "no" | "false" => Some(false),
        _ => None,
    }
}

fn device_info_lock_state(output: &str) -> Option<bool> {
    output.lines().find_map(|line| {
        let lowered = line.to_ascii_lowercase();
        if lowered.contains("critical") {
            return None;
        }

        let marker = "device unlocked:";
        let start = lowered.find(marker)?;
        let value = line[start + marker.len()..].split_whitespace().next()?;

        match value.to_ascii_lowercase().as_str() {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        }
    })
}

pub fn decide_lock_state(getvar_unlocked: Option<&str>, device_info: Option<&str>) -> LockState {
    let getvar = getvar_unlocked.and_then(lock_value);
    let info = device_info.and_then(device_info_lock_state);

    match (getvar, info) {
        (Some(a), Some(b)) if a != b => LockState::Unknown("sources disagree".into()),
        (Some(true), _) | (_, Some(true)) => LockState::Unlocked,
        (Some(false), _) | (_, Some(false)) => LockState::Locked,
        (None, None) => LockState::Unknown("no answer".into()),
    }
}

pub fn parse_unlock_ability(output: &str) -> Option<u8> {
    let mut answer = None;

    for line in output.lines() {
        let line = line
            .trim()
            .strip_prefix("(bootloader)")
            .unwrap_or(line.trim())
            .trim();

        let value = if let Some(value) = line
            .strip_prefix("get_unlock_ability:")
            .or_else(|| line.strip_prefix("unlock_ability:"))
        {
            value.trim()
        } else if line.bytes().all(|byte| byte.is_ascii_digit()) && !line.is_empty() {
            line
        } else {
            continue;
        };

        let parsed = match value {
            "0" => 0,
            "1" => 1,
            _ => return None,
        };

        if answer.is_some_and(|previous| previous != parsed) {
            return None;
        }
        answer = Some(parsed);
    }

    answer
}

fn redact(text: impl AsRef<str>, serial: Option<&str>) -> String {
    let text = text.as_ref();
    match serial.filter(|value| !value.is_empty()) {
        Some(serial) => text.replace(serial, "<SERIAL>"),
        None => text.to_owned(),
    }
}

fn log_line(log: &mut dyn Write, text: &str, serial: Option<&str>) -> Result<(), String> {
    writeln!(log, "{}", redact(text, serial)).map_err(|error| redact(error.to_string(), serial))
}

fn raw_combined_output(stdout: &[u8], stderr: &[u8]) -> String {
    let mut output = String::from_utf8_lossy(stdout).into_owned();
    if !output.is_empty() && !stderr.is_empty() {
        output.push('\n');
    }
    output.push_str(&String::from_utf8_lossy(stderr));
    output.trim().to_owned()
}

fn combined_output(stdout: &[u8], stderr: &[u8], serial: Option<&str>) -> String {
    redact(raw_combined_output(stdout, stderr), serial)
}

fn failed_output(status: i32, output: &str) -> bool {
    let lowered = output.to_ascii_lowercase();
    status != 0
        || lowered.contains("unknown command")
        || lowered.contains("not supported")
        || lowered.contains("failed")
}

fn failure_reason(status: i32, output: String) -> String {
    if output.is_empty() {
        format!("exit status {status}")
    } else if status == 0 {
        output
    } else {
        format!("exit status {status}: {output}")
    }
}

fn command_args(serial: Option<&str>, command: &[&str]) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(serial) = serial {
        args.push("-s".into());
        args.push(serial.into());
    }
    args.extend(command.iter().map(|part| (*part).to_owned()));
    args
}

fn plan_command(serial: Option<&str>, command: &[&str]) -> String {
    let mut parts = vec!["fastboot".to_owned()];
    if serial.is_some() {
        parts.extend(["-s".into(), "<SERIAL>".into()]);
    }
    parts.extend(command.iter().map(|part| (*part).to_owned()));
    parts.join(" ")
}

fn one_fastboot_device(output: &str, expected_serial: Option<&str>) -> bool {
    let lines: Vec<&str> = output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();

    if lines.len() != 1 {
        return false;
    }

    let mut fields = lines[0].split_whitespace();
    match (fields.next(), fields.next(), fields.next()) {
        // `fastboot devices` prints hardware serials, so a transport selector such as
        // `usb:1-2` or `tcp:host` (it contains ':') cannot be compared with the listing.
        (Some(listed), Some("fastboot"), None) => expected_serial
            .filter(|value| !value.is_empty() && !value.contains(':'))
            .is_none_or(|expected| listed == expected),
        _ => false,
    }
}

fn read_query(
    runner: &dyn Runner,
    serial: Option<&str>,
    query: &str,
    command: &[&str],
) -> QueryResult {
    let args = command_args(serial, command);

    match runner.run("fastboot", &args) {
        Ok(output) => {
            let text = combined_output(&output.stdout, &output.stderr, serial);
            if failed_output(output.status, &text) {
                QueryResult {
                    query: query.into(),
                    supported: false,
                    value: redact(failure_reason(output.status, text), serial),
                }
            } else {
                QueryResult {
                    query: query.into(),
                    supported: true,
                    value: redact(text, serial),
                }
            }
        }
        Err(error) => QueryResult {
            query: query.into(),
            supported: false,
            value: redact(error.to_string(), serial),
        },
    }
}

fn supported_value<'a>(results: &'a [QueryResult], query: &str) -> Option<&'a str> {
    results
        .iter()
        .find(|result| result.query == query && result.supported)
        .map(|result| result.value.as_str())
}

fn getvar_from_results(results: &[QueryResult], query: &str, var: &str) -> Option<String> {
    supported_value(results, query).and_then(|value| parse_getvar(value, var))
}

fn slot_value(value: Option<String>) -> Option<String> {
    match value.as_deref() {
        Some("a") => Some("a".into()),
        Some("b") => Some("b".into()),
        _ => None,
    }
}

fn flag_value(value: Option<String>) -> Option<bool> {
    match value.as_deref().map(str::to_ascii_lowercase).as_deref() {
        Some("yes" | "true" | "1") => Some(true),
        Some("no" | "false" | "0") => Some(false),
        _ => None,
    }
}

fn battery_value(value: Option<String>) -> Option<u8> {
    value
        .and_then(|value| value.parse::<u8>().ok())
        .filter(|value| *value <= 100)
}

pub fn run_truth(
    runner: &dyn Runner,
    serial: Option<&str>,
    execute: bool,
    allow_fastboot: bool,
    log: &mut dyn Write,
) -> Result<TruthReport, String> {
    if !allow_fastboot {
        return Err(redact(
            "fastboot access is not approved; obtain Louis's yes before querying bootloader facts",
            serial,
        ));
    }

    let commands = [
        ("getvar unlocked", &["getvar", "unlocked"][..]),
        ("getvar secure", &["getvar", "secure"][..]),
        ("getvar current-slot", &["getvar", "current-slot"][..]),
        (
            "getvar slot-unbootable:a",
            &["getvar", "slot-unbootable:a"][..],
        ),
        (
            "getvar slot-unbootable:b",
            &["getvar", "slot-unbootable:b"][..],
        ),
        ("getvar is-userspace", &["getvar", "is-userspace"][..]),
        ("getvar unlock_ability", &["getvar", "unlock_ability"][..]),
        (
            "flashing get_unlock_ability",
            &["flashing", "get_unlock_ability"][..],
        ),
        ("oem device-info", &["oem", "device-info"][..]),
        ("getvar product", &["getvar", "product"][..]),
        ("getvar battery-level", &["getvar", "battery-level"][..]),
        (
            "getvar version-bootloader",
            &["getvar", "version-bootloader"][..],
        ),
    ];

    if !execute {
        log_line(
            log,
            &format!("PLAN: {}", plan_command(serial, &["devices"])),
            serial,
        )?;
        for (_, command) in commands {
            log_line(
                log,
                &format!("PLAN: {}", plan_command(serial, command)),
                serial,
            )?;
        }
        log_line(
            log,
            "The tool never reboots the device: the operator must already have it in bootloader fastboot, which needs its own yes from Louis.",
            serial,
        )?;

        return Ok(TruthReport {
            results: Vec::new(),
            lock: LockState::Unknown("dry run".into()),
            unlock_ability: None,
            current_slot: None,
            slot_unbootable_a: None,
            slot_unbootable_b: None,
            battery_percent: None,
        });
    }

    let device_args = command_args(serial, &["devices"]);
    let device_output = runner
        .run("fastboot", &device_args)
        .map_err(|error| redact(format!("fastboot devices failed: {error}"), serial))?;
    let devices = combined_output(&device_output.stdout, &device_output.stderr, serial);

    let raw_devices = raw_combined_output(&device_output.stdout, &device_output.stderr);
    if device_output.status != 0 || !one_fastboot_device(&raw_devices, serial) {
        return Err(redact(
            format!("fastboot devices must list exactly one device: {devices}"),
            serial,
        ));
    }

    // OPOS Duo research section 2.1 (what the Duo 1 bootloader does).
    // raw bootloader-facts: oem device-info works; flashing unlock needs OEM unlocking on in Android and erases userdata.
    let results: Vec<QueryResult> = commands
        .iter()
        .map(|(query, command)| read_query(runner, serial, query, command))
        .collect();

    let unlocked = getvar_from_results(&results, "getvar unlocked", "unlocked");
    let device_info = supported_value(&results, "oem device-info");
    let unlock_ability = supported_value(&results, "getvar unlock_ability")
        .and_then(parse_unlock_ability)
        .or_else(|| {
            supported_value(&results, "flashing get_unlock_ability").and_then(parse_unlock_ability)
        });

    Ok(TruthReport {
        lock: decide_lock_state(unlocked.as_deref(), device_info),
        unlock_ability,
        current_slot: slot_value(getvar_from_results(
            &results,
            "getvar current-slot",
            "current-slot",
        )),
        slot_unbootable_a: flag_value(getvar_from_results(
            &results,
            "getvar slot-unbootable:a",
            "slot-unbootable:a",
        )),
        slot_unbootable_b: flag_value(getvar_from_results(
            &results,
            "getvar slot-unbootable:b",
            "slot-unbootable:b",
        )),
        battery_percent: battery_value(getvar_from_results(
            &results,
            "getvar battery-level",
            "battery-level",
        )),
        results,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runner::{check_read_only, MockReply, MockRunner};

    fn reply(stderr: &str) -> MockReply {
        MockReply::Out {
            status: 0,
            stdout: Vec::new(),
            stderr: stderr.as_bytes().to_vec(),
        }
    }

    fn setup_runner(unlocked: &str, device_info: &str, ability: &str) -> MockRunner {
        let runner = MockRunner::new();
        runner.on(&["fastboot", "devices"], reply("<SERIAL>\tfastboot\n"));
        runner.on(
            &["fastboot", "getvar", "unlocked"],
            reply(&format!("(bootloader) unlocked: {unlocked}\n")),
        );
        runner.on(&["fastboot", "oem", "device-info"], reply(device_info));
        runner.on(
            &["fastboot", "getvar", "unlock_ability"],
            reply(&format!("unlock_ability: {ability}\n")),
        );
        runner.on(
            &["fastboot", "flashing", "get_unlock_ability"],
            reply("get_unlock_ability: 1\n"),
        );
        runner.on(
            &["fastboot", "getvar", "current-slot"],
            reply("current-slot: a\n"),
        );
        runner.on(
            &["fastboot", "getvar", "slot-unbootable:a"],
            reply("slot-unbootable:a: no\n"),
        );
        runner.on(
            &["fastboot", "getvar", "slot-unbootable:b"],
            reply("slot-unbootable:b: yes\n"),
        );
        runner.on(&["fastboot"], reply("value: available\n"));
        runner
    }

    #[test]
    fn run_truth_rejects_mismatched_serial_in_devices_output() {
        let runner = MockRunner::new();
        runner.on(
            &["fastboot", "-s", "EXPECTED-SERIAL", "devices"],
            MockReply::Out {
                status: 0,
                stdout: b"OTHER-SERIAL\tfastboot\n".to_vec(),
                stderr: Vec::new(),
            },
        );

        let mut log = Vec::new();
        let result = run_truth(&runner, Some("EXPECTED-SERIAL"), true, true, &mut log);
        assert!(result.is_err());
        assert_eq!(runner.call_count(), 1);
    }

    #[test]
    fn run_truth_accepts_transport_selector_with_one_listed_device() {
        let runner = setup_runner("yes", "", "1");
        runner.on(
            &["fastboot", "-s", "usb:1-2", "devices"],
            MockReply::Out {
                status: 0,
                stdout: b"0F1234567890\tfastboot\n".to_vec(),
                stderr: Vec::new(),
            },
        );

        let mut log = Vec::new();
        let result = run_truth(&runner, Some("usb:1-2"), true, true, &mut log);
        assert!(result.is_ok(), "{result:?}");
    }

    #[test]
    fn parses_getvar_styles_and_missing_values() {
        assert_eq!(
            parse_getvar("unlocked: yes\n", "unlocked"),
            Some("yes".into())
        );
        assert_eq!(
            parse_getvar("(bootloader) current-slot: b\n", "current-slot"),
            Some("b".into())
        );
        assert_eq!(parse_getvar("secure: yes\n", "unlocked"), None);
    }

    #[test]
    fn decides_all_lock_combinations() {
        assert_eq!(decide_lock_state(Some("yes"), None), LockState::Unlocked);
        assert_eq!(decide_lock_state(Some("true"), None), LockState::Unlocked);
        assert_eq!(decide_lock_state(Some("no"), None), LockState::Locked);
        assert_eq!(decide_lock_state(Some("false"), None), LockState::Locked);
        assert_eq!(
            decide_lock_state(None, Some("Device unlocked: true")),
            LockState::Unlocked
        );
        assert_eq!(
            decide_lock_state(None, Some("Device unlocked: false")),
            LockState::Locked
        );
        assert_eq!(
            decide_lock_state(Some("yes"), Some("Device unlocked: false")),
            LockState::Unknown("sources disagree".into())
        );
        assert_eq!(
            decide_lock_state(Some("no"), Some("Device unlocked: true")),
            LockState::Unknown("sources disagree".into())
        );
        assert_eq!(
            decide_lock_state(None, Some("Device critical unlocked: true")),
            LockState::Unknown("no answer".into())
        );
        assert_eq!(
            decide_lock_state(None, None),
            LockState::Unknown("no answer".into())
        );
    }

    #[test]
    fn device_info_rejects_malformed_unlock_values() {
        assert_eq!(
            decide_lock_state(None, Some("Device unlocked: trueish")),
            LockState::Unknown("no answer".into())
        );
        assert_eq!(
            decide_lock_state(None, Some("Device unlocked: false-extra")),
            LockState::Unknown("no answer".into())
        );
    }

    #[test]
    fn parses_unlock_ability() {
        assert_eq!(parse_unlock_ability("get_unlock_ability: 1"), Some(1));
        assert_eq!(parse_unlock_ability("unlock_ability: 0"), Some(0));
        assert_eq!(parse_unlock_ability("1"), Some(1));
        assert_eq!(parse_unlock_ability("2"), None);
        assert_eq!(parse_unlock_ability("garbage"), None);
    }

    #[test]
    fn dry_run_does_not_call_runner() {
        let runner = MockRunner::new();
        let mut log = Vec::new();
        let report = run_truth(&runner, None, false, true, &mut log).unwrap();

        assert_eq!(runner.call_count(), 0);
        assert_eq!(report.lock, LockState::Unknown("dry run".into()));
        assert!(String::from_utf8(log)
            .unwrap()
            .contains("PLAN: fastboot devices"));

        let mut denied_log = Vec::new();
        assert!(run_truth(&runner, None, false, false, &mut denied_log).is_err());
        assert_eq!(runner.call_count(), 0);
    }

    #[test]
    fn locked_bootloader_renders_summary() {
        let runner = setup_runner("no", "Device unlocked: false\n", "1");
        let mut log = Vec::new();
        let report = run_truth(&runner, None, true, true, &mut log).unwrap();

        assert_eq!(report.lock, LockState::Locked);
        assert!(report.render().contains("LOCK STATE: LOCKED"));
        assert!(report.render().contains("AVB CUSTOM KEY: UNKNOWN"));
    }

    #[test]
    fn unlocked_and_disagreeing_bootloaders_are_reported() {
        let runner = setup_runner("yes", "Device unlocked: true\n", "1");
        let mut log = Vec::new();
        assert_eq!(
            run_truth(&runner, None, true, true, &mut log).unwrap().lock,
            LockState::Unlocked
        );

        let runner = setup_runner("yes", "Device unlocked: false\n", "1");
        let mut log = Vec::new();
        assert_eq!(
            run_truth(&runner, None, true, true, &mut log).unwrap().lock,
            LockState::Unknown("sources disagree".into())
        );
    }

    #[test]
    fn unsupported_oem_query_does_not_abort() {
        let runner = setup_runner("no", "Device unlocked: false\n", "1");
        runner.on(
            &["fastboot", "oem", "device-info"],
            MockReply::Out {
                status: 1,
                stdout: Vec::new(),
                stderr: b"FAILED (remote: not supported)\n".to_vec(),
            },
        );

        let mut log = Vec::new();
        let report = run_truth(&runner, None, true, true, &mut log).unwrap();
        assert_eq!(report.lock, LockState::Locked);
        assert!(report
            .results
            .iter()
            .any(|result| result.query == "oem device-info" && !result.supported));
    }

    #[test]
    fn two_devices_are_rejected() {
        let runner = MockRunner::new();
        runner.on(
            &["fastboot", "devices"],
            reply("<SERIAL>\tfastboot\n<SERIAL>\tfastboot\n"),
        );

        let mut log = Vec::new();
        assert!(run_truth(&runner, None, true, true, &mut log).is_err());
    }

    #[test]
    fn every_recorded_call_is_read_only() {
        let runner = setup_runner("no", "Device unlocked: false\n", "1");
        let mut log = Vec::new();
        run_truth(&runner, None, true, true, &mut log).unwrap();

        for argv in runner.calls() {
            assert_eq!(argv[0], "fastboot");
            assert!(check_read_only(&argv[0], &argv[1..]).is_ok());
        }
    }

    #[test]
    fn serial_is_not_rendered_or_logged() {
        let serial = "FAKE-SERIAL-123";
        let runner = setup_runner("no", "Device unlocked: false\n", "1");
        runner.on(
            &["fastboot", "-s", serial, "devices"],
            reply(&format!("{serial}\tfastboot\n")),
        );
        runner.on(
            &["fastboot", "-s", serial, "getvar", "unlocked"],
            reply("unlocked: no\n"),
        );
        runner.on(
            &["fastboot", "-s", serial, "oem", "device-info"],
            reply("Device unlocked: false\n"),
        );
        runner.on(
            &["fastboot", "-s", serial, "getvar", "unlock_ability"],
            reply("unlock_ability: 1\n"),
        );

        let mut log = Vec::new();
        let report = run_truth(&runner, Some(serial), true, true, &mut log).unwrap();
        assert!(!report.render().contains(serial));
        assert!(!String::from_utf8(log).unwrap().contains(serial));

        let mut dry_log = Vec::new();
        run_truth(&runner, Some(serial), false, true, &mut dry_log).unwrap();
        assert!(!String::from_utf8(dry_log).unwrap().contains(serial));
    }

    #[test]
    fn serial_in_failing_query_output_is_redacted() {
        let serial = "FAKE-SERIAL-123";
        let runner = MockRunner::new();
        runner.on(
            &["fastboot", "-s", serial, "devices"],
            reply(&format!("{serial}\tfastboot\n")),
        );
        runner.on(
            &["fastboot", "-s", serial, "getvar", "unlocked"],
            MockReply::Out {
                status: 1,
                stdout: Vec::new(),
                stderr: format!("FAILED for {serial}\n").into_bytes(),
            },
        );

        let mut log = Vec::new();
        let report = run_truth(&runner, Some(serial), true, true, &mut log).unwrap();

        assert!(!report.render().contains(serial));
        assert!(!String::from_utf8(log).unwrap().contains(serial));
        assert!(report
            .results
            .iter()
            .any(|result| result.query == "getvar unlocked"
                && !result.supported
                && result.value.contains("<SERIAL>")));
    }

    #[test]
    fn serial_in_devices_io_error_is_redacted() {
        let serial = "FAKE-SERIAL-123";
        let runner = MockRunner::new();
        runner.on(
            &["fastboot", "-s", serial, "devices"],
            MockReply::Io(format!("could not contact {serial}")),
        );

        let mut log = Vec::new();
        let error = run_truth(&runner, Some(serial), true, true, &mut log).unwrap_err();

        assert!(!error.contains(serial));
        assert!(error.contains("<SERIAL>"));
        assert!(!String::from_utf8(log).unwrap().contains(serial));
    }

    #[test]
    fn serial_in_devices_stderr_error_is_redacted() {
        let serial = "FAKE-SERIAL-123";
        let runner = MockRunner::new();
        runner.on(
            &["fastboot", "-s", serial, "devices"],
            MockReply::Out {
                status: 1,
                stdout: Vec::new(),
                stderr: format!("FAILED for {serial}\n").into_bytes(),
            },
        );

        let mut log = Vec::new();
        let error = run_truth(&runner, Some(serial), true, true, &mut log).unwrap_err();

        assert!(!error.contains(serial));
        assert!(error.contains("<SERIAL>"));
        assert!(!String::from_utf8(log).unwrap().contains(serial));
    }
}
