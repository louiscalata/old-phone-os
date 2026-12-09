// SPDX-License-Identifier: GPL-3.0-or-later

use crate::{runner::Runner, safety, sha256, validate::VerifiedBackup};
use std::{
    collections::HashMap,
    fmt, fs,
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pin {
    pub boot_sha256: String,
    pub boot_bytes: u64,
    pub boot_purpose: String,
    pub boot_debug_shell: String,
    pub rootfs_sha256: String,
    pub rootfs_bytes: u64,
}

pub struct StageRequest {
    pub pin: Pin,
    pub boot_image: PathBuf,
    pub rootfs_image: PathBuf,
    pub boot_record: Option<PathBuf>,
    pub userdata_size: u64,
    pub ack_userdata_wipe: bool,
    pub execute: bool,
    pub allow_device_writes: bool,
    pub confirmation: Option<String>,
    /// The `--serial` selector given on the command line.
    pub serial: Option<String>,
    /// Expected device serial from `OPOS_DUO_EXPECTED_SERIAL` (never stored in the repo).
    ///
    /// `None` means read `OPOS_DUO_EXPECTED_SERIAL` from the environment. Tests pass a value
    /// so they do not depend on the process environment.
    pub expected_serial: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StageError {
    Refused(String),
    NotConfirmed(String),
    Device(String),
    Mismatch(String),
}

impl fmt::Display for StageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(message)
            | Self::NotConfirmed(message)
            | Self::Device(message)
            | Self::Mismatch(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for StageError {}

fn valid_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn positive_u64(key: &str, value: &str) -> Result<u64, String> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(format!("{key}: expected a decimal u64 greater than zero"));
    }
    let number = value
        .parse::<u64>()
        .map_err(|_| format!("{key}: expected a decimal u64 greater than zero"))?;
    if number == 0 {
        return Err(format!("{key}: expected a decimal u64 greater than zero"));
    }
    Ok(number)
}

pub fn parse_pin(text: &str) -> Result<Pin, String> {
    let mut values = HashMap::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, value) = line
            .split_once('=')
            .ok_or_else(|| format!("{line}: expected key=value"))?;
        if !matches!(
            key,
            "boot_sha256"
                | "boot_bytes"
                | "boot_purpose"
                | "boot_debug_shell"
                | "rootfs_sha256"
                | "rootfs_bytes"
        ) {
            return Err(format!("{key}: unknown key"));
        }
        if values.insert(key, value).is_some() {
            return Err(format!("{key}: duplicate key"));
        }
        if value == "UNSET" {
            return Err(format!("{key}: invalid value"));
        }
    }

    let get = |key: &str| {
        values
            .get(key)
            .copied()
            .ok_or_else(|| format!("{key}: missing key"))
    };

    let boot_sha256 = get("boot_sha256")?;
    if !valid_sha256(boot_sha256) {
        return Err("boot_sha256: expected 64 lowercase hexadecimal characters".into());
    }
    let boot_bytes = positive_u64("boot_bytes", get("boot_bytes")?)?;
    let boot_purpose = get("boot_purpose")?;
    if boot_purpose != "ram-test" {
        return Err("boot_purpose: expected ram-test".into());
    }
    let boot_debug_shell = get("boot_debug_shell")?;
    if !matches!(boot_debug_shell, "present" | "absent") {
        return Err("boot_debug_shell: expected present or absent".into());
    }
    let rootfs_sha256 = get("rootfs_sha256")?;
    if !valid_sha256(rootfs_sha256) {
        return Err("rootfs_sha256: expected 64 lowercase hexadecimal characters".into());
    }
    let rootfs_bytes = positive_u64("rootfs_bytes", get("rootfs_bytes")?)?;

    Ok(Pin {
        boot_sha256: boot_sha256.into(),
        boot_bytes,
        boot_purpose: boot_purpose.into(),
        boot_debug_shell: boot_debug_shell.into(),
        rootfs_sha256: rootfs_sha256.into(),
        rootfs_bytes,
    })
}

pub fn stage_token(boot_sha256: &str, rootfs_sha256: &str) -> String {
    let input = format!("stage:ramtest:{boot_sha256}:{rootfs_sha256}");
    let digest = sha256::sha256_hex(input.as_bytes());
    format!("STAGE-{}", &digest[..12])
}

fn line(out: &mut dyn Write, text: &str) -> Result<(), StageError> {
    writeln!(out, "{text}").map_err(|error| StageError::Device(error.to_string()))
}

fn refuse(out: &mut dyn Write, message: impl Into<String>) -> Result<(), StageError> {
    let message = message.into();
    line(out, &message)?;
    Err(StageError::Refused(message))
}

fn not_confirmed(out: &mut dyn Write, message: impl Into<String>) -> Result<(), StageError> {
    let message = message.into();
    line(out, &message)?;
    Err(StageError::NotConfirmed(message))
}

fn device_error(out: &mut dyn Write, message: impl Into<String>) -> Result<(), StageError> {
    let message = message.into();
    line(out, &message)?;
    Err(StageError::Device(message))
}

fn mismatch(out: &mut dyn Write, message: impl Into<String>) -> Result<(), StageError> {
    let message = message.into();
    line(out, &message)?;
    Err(StageError::Mismatch(message))
}

fn contains_vbmeta(path: &Path) -> bool {
    path.file_name().is_some_and(|name| {
        name.to_string_lossy()
            .to_ascii_lowercase()
            .contains("vbmeta")
    })
}

fn default_record_path(path: &Path) -> PathBuf {
    let mut value = path.as_os_str().to_os_string();
    value.push(".boot-record.txt");
    value.into()
}

fn verify_record(path: &Path, pin: &Pin) -> Result<(), String> {
    let text =
        fs::read_to_string(path).map_err(|error| format!("boot record is unavailable: {error}"))?;
    let expected = [
        format!("boot_img_sha256={}", pin.boot_sha256),
        format!("boot_img_bytes={}", pin.boot_bytes),
        "flashed=no".to_owned(),
        "purpose=ram-test".to_owned(),
        format!("rootfs_sha256={}", pin.rootfs_sha256),
    ];
    let mut entries: Vec<(String, String)> = Vec::new();
    for raw in text.lines() {
        let raw = raw.trim_start_matches('\u{feff}').trim();
        if let Some((key, value)) = raw.split_once('=') {
            entries.push((key.trim().to_owned(), value.trim().to_owned()));
        }
    }
    for key in [
        "boot_img_sha256",
        "boot_img_bytes",
        "flashed",
        "purpose",
        "INITRAMFS_DEBUG_SHELL",
        "rootfs_sha256",
    ] {
        if entries.iter().filter(|(k, _)| k == key).count() != 1 {
            return Err(format!("boot record requires exactly one {key}"));
        }
    }
    for wanted in &expected {
        let (key, value) = wanted.split_once('=').expect("expected lines have a key");
        if !entries.iter().any(|(k, v)| k == key && v == value) {
            return Err(format!("boot record requires exactly one {wanted}"));
        }
    }
    // "present" needs the RAM-test marker; "absent" needs the image sign-off wording
    // "removed" (README: REMOVED, not disabled). Any other value is refused.
    let wanted_shell = if pin.boot_debug_shell == "present" {
        "enabled-ram-test-only"
    } else {
        "removed"
    };
    if !entries
        .iter()
        .any(|(k, v)| k == "INITRAMFS_DEBUG_SHELL" && v == wanted_shell)
    {
        return Err("boot record and pin disagree about the debug shell".into());
    }
    Ok(())
}

/// True when `/proc/mounts` text shows a block device mounted on `/data`.
fn data_is_block_mount(mounts: &str) -> bool {
    mounts.lines().any(|entry| {
        let mut fields = entry.split_whitespace();
        matches!(
            (fields.next(), fields.next()),
            (Some(device), Some("/data")) if device.starts_with("/dev/")
        )
    })
}

pub const EXPECTED_SERIAL_ENV: &str = "OPOS_DUO_EXPECTED_SERIAL";

fn valid_serial(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._:-".contains(&byte))
}

/// Check the given serial against the expected one. Messages never repeat a serial value.
fn check_serial_pin(serial: Option<&str>, expected: Option<&str>) -> Result<(), String> {
    let Some(serial) = serial else {
        return Err("stage needs --serial <SERIAL> (device-identity check)".into());
    };
    let Some(expected) = expected.filter(|value| !value.trim().is_empty()) else {
        return Err(format!(
            "no expected serial: set {EXPECTED_SERIAL_ENV} in the local environment (it is never stored in the repo)"
        ));
    };
    if !valid_serial(serial) || !valid_serial(expected.trim()) {
        return Err("serial has an invalid form".into());
    }
    if serial != expected.trim() {
        return Err("--serial does not match the expected serial from the local pin".into());
    }
    Ok(())
}

fn adb_args(serial: Option<&str>, command: &[&str]) -> Vec<String> {
    let mut args = Vec::with_capacity(command.len() + 2);
    if let Some(serial) = serial {
        args.extend(["-s".into(), serial.into()]);
    }
    args.extend(command.iter().map(|value| (*value).to_owned()));
    args
}

fn run_adb(
    runner: &dyn Runner,
    serial: Option<&str>,
    command: &[String],
    context: &str,
) -> Result<crate::runner::Output, StageError> {
    runner
        .run(
            "adb",
            &adb_args(
                serial,
                &command.iter().map(String::as_str).collect::<Vec<_>>(),
            ),
        )
        .map_err(|error| StageError::Device(format!("{context}: {error}")))
}

/// True when `adb devices` lists exactly one device, in state `device` or `recovery`,
/// and (when a serial is given) that device's serial equals it.
fn one_adb_device_matches(text: &str, serial: Option<&str>) -> bool {
    let rows: Vec<(&str, &str)> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("List of devices"))
        .filter_map(|line| line.split_once(char::is_whitespace))
        .map(|(id, state)| (id, state.trim()))
        .filter(|(_, state)| matches!(*state, "device" | "recovery"))
        .collect();
    rows.len() == 1 && serial.is_none_or(|wanted| rows[0].0 == wanted)
}

/// Stage a pinned rootfs for a RAM test boot; stock dumps are not required.
pub fn stage(
    runner: &dyn Runner,
    serial: Option<&str>,
    backup: Option<&VerifiedBackup>,
    req: &StageRequest,
    out: &mut dyn Write,
) -> Result<(), StageError> {
    let record = req
        .boot_record
        .clone()
        .unwrap_or_else(|| default_record_path(&req.boot_image));

    let expected_serial = req
        .expected_serial
        .clone()
        .or_else(|| std::env::var(EXPECTED_SERIAL_ENV).ok());
    check_serial_pin(req.serial.as_deref(), expected_serial.as_deref())
        .map_err(|message| refuse(out, message).unwrap_err())?;
    if serial != req.serial.as_deref() {
        return refuse(
            out,
            "the serial used for adb calls differs from the pinned request serial",
        );
    }
    line(
        out,
        "OK --serial matches the expected serial from the local pin",
    )?;

    match backup {
        None => line(
            out,
            "NOTE no stock dumps given: not required for the RAM test boot; boot_a, boot_b, dtbo_a and dtbo_b dumps are required before any permanent install",
        )?,
        Some(backup) => match crate::bootplan::check_dump_gate(backup) {
            Ok(()) => line(
                out,
                "OK dumps: boot_a, boot_b, dtbo_a and dtbo_b match the recorded manifest (size and sha256); not required for the RAM test boot",
            )?,
            Err(message) => line(
                out,
                &format!(
                    "NOTE {message}; not required for the RAM test boot, required before any permanent install"
                ),
            )?,
        },
    }

    for path in [&req.boot_image, &req.rootfs_image, &record] {
        if contains_vbmeta(path) {
            return refuse(
                out,
                format!(
                    "STOP: {} contains vbmeta. This tool never writes vbmeta",
                    path.display()
                ),
            );
        }
    }
    line(out, "OK image paths do not name vbmeta")?;

    for path in [&req.boot_image, &req.rootfs_image, &record] {
        let regular = fs::symlink_metadata(path)
            .map(|metadata| metadata.file_type().is_file())
            .unwrap_or(false);
        if !regular {
            return refuse(
                out,
                format!("{}: must be an existing regular file", path.display()),
            );
        }
    }
    if req.rootfs_image.to_string_lossy().starts_with('-') {
        return refuse(out, "rootfs image path must not start with '-'");
    }

    let boot_size = fs::metadata(&req.boot_image)
        .map(|metadata| metadata.len())
        .map_err(|error| format!("boot image is unavailable: {error}"))
        .map_err(|message| refuse(out, message).unwrap_err())?;
    if boot_size != req.pin.boot_bytes {
        return refuse(
            out,
            format!(
                "boot image size mismatch: expected {} bytes, found {boot_size}",
                req.pin.boot_bytes
            ),
        );
    }
    line(out, "OK boot image size")?;

    let (boot_hash, boot_bytes) = sha256::sha256_file(&req.boot_image)
        .map_err(|error| format!("boot image is unreadable: {error}"))
        .map_err(|message| refuse(out, message).unwrap_err())?;
    if boot_bytes != req.pin.boot_bytes || boot_hash != req.pin.boot_sha256 {
        return refuse(out, "boot image sha256 does not match the pin");
    }
    line(out, "OK boot image sha256")?;

    for partition in ["boot_a", "boot_b"] {
        if let Some(entry) = backup.and_then(|backup| backup.manifest.image(partition)) {
            if let Err(message) = safety::check_image_fits(partition, boot_size, Some(entry.size)) {
                return refuse(out, message);
            }
            line(out, &format!("OK boot image fits {partition}"))?;
        }
    }

    let rootfs_size = fs::metadata(&req.rootfs_image)
        .map(|metadata| metadata.len())
        .map_err(|error| format!("rootfs image is unavailable: {error}"))
        .map_err(|message| refuse(out, message).unwrap_err())?;
    if rootfs_size != req.pin.rootfs_bytes {
        return refuse(
            out,
            format!(
                "rootfs image size mismatch: expected {} bytes, found {rootfs_size}",
                req.pin.rootfs_bytes
            ),
        );
    }
    line(out, "OK rootfs image size")?;

    let (rootfs_hash, rootfs_bytes) = sha256::sha256_file(&req.rootfs_image)
        .map_err(|error| format!("rootfs image is unreadable: {error}"))
        .map_err(|message| refuse(out, message).unwrap_err())?;
    if rootfs_bytes != req.pin.rootfs_bytes || rootfs_hash != req.pin.rootfs_sha256 {
        return refuse(out, "rootfs image sha256 does not match the pin");
    }
    line(out, "OK rootfs image sha256")?;

    if req.userdata_size == 0 {
        return refuse(out, "unknown userdata size");
    }
    if rootfs_size > req.userdata_size {
        return refuse(
            out,
            format!(
                "rootfs image {rootfs_size} bytes exceeds userdata size {} bytes",
                req.userdata_size
            ),
        );
    }
    line(out, "OK rootfs image fits userdata")?;

    verify_record(&record, &req.pin).map_err(|message| refuse(out, message).unwrap_err())?;
    line(out, "OK boot record")?;

    if !req.ack_userdata_wipe {
        return refuse(
            out,
            "userdata wipe was approved by Louis for the first RAM boot only; pass --ack-userdata-wipe",
        );
    }
    line(out, "OK userdata wipe acknowledgement")?;

    let rootfs_path = req
        .rootfs_image
        .to_str()
        .ok_or_else(|| "rootfs image path is not UTF-8".to_owned())
        .map_err(|message| refuse(out, message).unwrap_err())?;
    let token = stage_token(&req.pin.boot_sha256, &req.pin.rootfs_sha256);

    if req.pin.boot_debug_shell == "present" {
        line(
            out,
            "boot.img: RAM test boot only (debug shell present); never persistent",
        )?;
    } else {
        line(out, "boot.img: RAM test boot")?;
    }
    line(
        out,
        "boot.img is never written to any partition by this tool; the operator runs fastboot boot",
    )?;
    line(
        out,
        &format!(
            "rootfs: adb push {rootfs_path} /data/rootfs.img into the formatted, mounted userdata (datapart=/dev/sda6 is loop-mounted by the initramfs)"
        ),
    )?;
    line(
        out,
        "this tool never reboots, never formats userdata and never runs fastboot boot",
    )?;
    line(
        out,
        "then: size and sha256 of /data/rootfs.img are checked on the device",
    )?;
    line(out, &format!("confirmation token: {token}"))?;

    if !req.execute {
        line(
            out,
            "NOT EXECUTED: requires --execute --allow-device-writes --ack-userdata-wipe --confirm TOKEN",
        )?;
        return Ok(());
    }
    if !req.allow_device_writes {
        return not_confirmed(out, "allow_device_writes is required for staging");
    }
    if req.confirmation.as_deref() != Some(token.as_str()) {
        return not_confirmed(
            out,
            "confirmation token does not match this verified backup and pinned images",
        );
    }

    let state = run_adb(
        runner,
        serial,
        &["get-state".into()],
        "could not get adb state",
    )?;
    let devices = run_adb(
        runner,
        None,
        &["devices".into()],
        "could not list adb devices",
    )?;
    if devices.status != 0
        || !one_adb_device_matches(&String::from_utf8_lossy(&devices.stdout), serial)
    {
        return device_error(
            out,
            "adb devices must list exactly one connected device (device or recovery) whose serial equals --serial",
        );
    }
    line(out, "OK connected device serial equals --serial")?;

    if state.status != 0 || String::from_utf8_lossy(&state.stdout).trim() != "recovery" {
        return device_error(out, "adb must report recovery before staging");
    }
    line(out, "OK adb state is recovery")?;

    let uid = run_adb(
        runner,
        serial,
        &["shell".into(), "id -u".into()],
        "could not verify shell uid",
    )?;
    if uid.status != 0 || String::from_utf8_lossy(&uid.stdout).trim() != "0" {
        return device_error(out, "the recovery shell uid is not root");
    }
    line(out, "OK recovery shell uid is root")?;

    let mounts = run_adb(
        runner,
        serial,
        &["shell".into(), "cat /proc/mounts".into()],
        "could not read the mount table",
    )?;
    if mounts.status != 0 || !data_is_block_mount(&String::from_utf8_lossy(&mounts.stdout)) {
        return device_error(
            out,
            "/data is not a mounted block device (format and mount userdata from recovery first); nothing was pushed",
        );
    }
    line(out, "OK /data is a mounted block device")?;

    let push = run_adb(
        runner,
        serial,
        &["push".into(), rootfs_path.into(), "/data/rootfs.img".into()],
        "could not push rootfs image",
    )?;
    if push.status != 0 {
        return device_error(out, format!("adb push exited with status {}", push.status));
    }
    line(out, "OK rootfs image pushed")?;

    let size = run_adb(
        runner,
        serial,
        &["shell".into(), "wc -c < /data/rootfs.img".into()],
        "could not check staged rootfs size",
    )?;
    if size.status != 0
        || String::from_utf8_lossy(&size.stdout).trim() != req.pin.rootfs_bytes.to_string()
    {
        return mismatch(
            out,
            "staged rootfs size differs; nothing was deleted and nothing was retried; any earlier /data/rootfs.img was overwritten by this push",
        );
    }
    line(out, "OK staged rootfs size")?;

    let hash = run_adb(
        runner,
        serial,
        &["shell".into(), "sha256sum /data/rootfs.img".into()],
        "could not check staged rootfs sha256",
    )?;
    if hash.status != 0
        || String::from_utf8_lossy(&hash.stdout)
            .split_whitespace()
            .next()
            != Some(req.pin.rootfs_sha256.as_str())
    {
        return mismatch(
            out,
            "staged rootfs sha256 differs; nothing was deleted and nothing was retried; the file stays for inspection",
        );
    }

    line(
        out,
        "OK staged /data/rootfs.img (size and sha256 verified on the device)",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pin_text() -> String {
        let hash = "a".repeat(64);
        format!(
            "boot_sha256={hash}\nboot_bytes=1\nboot_purpose=ram-test\n\
             boot_debug_shell=present\nrootfs_sha256={hash}\nrootfs_bytes=2\n"
        )
    }

    #[test]
    fn parses_valid_pin() {
        assert!(parse_pin(&pin_text()).is_ok());
    }

    #[test]
    fn ignores_comments_and_blank_lines() {
        assert!(parse_pin(&format!("# note\n\n{}", pin_text())).is_ok());
    }

    #[test]
    fn rejects_missing_boot_sha256() {
        assert!(parse_pin(&pin_text().replace("boot_sha256=", "missing=")).is_err());
    }

    #[test]
    fn rejects_missing_boot_bytes() {
        assert!(parse_pin(&pin_text().replace("boot_bytes=1\n", "")).is_err());
    }

    #[test]
    fn rejects_missing_boot_purpose() {
        assert!(parse_pin(&pin_text().replace("boot_purpose=ram-test\n", "")).is_err());
    }

    #[test]
    fn rejects_missing_debug_shell() {
        assert!(parse_pin(&pin_text().replace("boot_debug_shell=present\n", "")).is_err());
    }

    #[test]
    fn rejects_missing_rootfs_sha256() {
        assert!(parse_pin(&pin_text().replace("rootfs_sha256=", "missing=")).is_err());
    }

    #[test]
    fn rejects_missing_rootfs_bytes() {
        assert!(parse_pin(&pin_text().replace("rootfs_bytes=2\n", "")).is_err());
    }

    #[test]
    fn rejects_duplicate_key() {
        assert!(parse_pin(&(pin_text() + "boot_bytes=3\n")).is_err());
    }

    #[test]
    fn rejects_unknown_key() {
        assert!(parse_pin(&(pin_text() + "unknown=value\n")).is_err());
    }

    #[test]
    fn rejects_unset() {
        assert!(parse_pin(&pin_text().replace("boot_bytes=1", "boot_bytes=UNSET")).is_err());
    }

    #[test]
    fn rejects_line_without_equals() {
        assert!(parse_pin(&(pin_text() + "invalid\n")).is_err());
    }

    #[test]
    fn rejects_uppercase_hash() {
        assert!(parse_pin(&pin_text().replace(&"a".repeat(64), &"A".repeat(64))).is_err());
    }

    #[test]
    fn rejects_short_hash() {
        assert!(parse_pin(&pin_text().replace(&"a".repeat(64), "abc")).is_err());
    }

    #[test]
    fn rejects_zero_boot_bytes() {
        assert!(parse_pin(&pin_text().replace("boot_bytes=1", "boot_bytes=0")).is_err());
    }

    #[test]
    fn rejects_zero_rootfs_bytes() {
        assert!(parse_pin(&pin_text().replace("rootfs_bytes=2", "rootfs_bytes=0")).is_err());
    }

    #[test]
    fn rejects_bad_purpose() {
        assert!(
            parse_pin(&pin_text().replace("boot_purpose=ram-test", "boot_purpose=live")).is_err()
        );
    }

    #[test]
    fn rejects_bad_debug_shell() {
        assert!(
            parse_pin(&pin_text().replace("boot_debug_shell=present", "boot_debug_shell=yes"))
                .is_err()
        );
    }

    #[test]
    fn accepts_absent_debug_shell() {
        assert!(parse_pin(&pin_text().replace("present", "absent")).is_ok());
    }

    #[test]
    fn token_is_deterministic() {
        let token = stage_token(&"a".repeat(64), &"b".repeat(64));
        assert_eq!(token, stage_token(&"a".repeat(64), &"b".repeat(64)));
    }

    #[test]
    fn token_has_expected_format() {
        let token = stage_token(&"a".repeat(64), &"b".repeat(64));
        assert!(token.starts_with("STAGE-"));
        assert_eq!(token.len(), 18);
        assert!(token[6..]
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)));
    }

    #[test]
    fn token_changes_with_boot() {
        assert_ne!(
            stage_token(&"a".repeat(64), &"b".repeat(64)),
            stage_token(&"d".repeat(64), &"b".repeat(64))
        );
    }

    #[test]
    fn token_changes_with_rootfs() {
        assert_ne!(
            stage_token(&"a".repeat(64), &"b".repeat(64)),
            stage_token(&"a".repeat(64), &"d".repeat(64))
        );
    }

    #[test]
    fn valid_hash_accepts_lowercase_hex() {
        assert!(valid_sha256(&"0123456789abcdef".repeat(4)));
    }

    #[test]
    fn valid_hash_rejects_non_hex() {
        assert!(!valid_sha256(&"g".repeat(64)));
    }

    #[test]
    fn valid_hash_rejects_wrong_length() {
        assert!(!valid_sha256("abcd"));
    }

    #[test]
    fn detects_vbmeta_case_insensitively() {
        assert!(contains_vbmeta(Path::new("BOOT.VBMETA.bin")));
    }

    #[test]
    fn ignores_unrelated_file_names() {
        assert!(!contains_vbmeta(Path::new("boot-image.bin")));
    }

    #[test]
    fn default_record_path_is_adjacent() {
        assert_eq!(
            default_record_path(Path::new("boot.img")),
            PathBuf::from("boot.img.boot-record.txt")
        );
    }

    #[test]
    fn record_requires_all_lines() {
        let pin = parse_pin(&pin_text()).unwrap();
        let path = std::env::temp_dir().join("opos-stage-record-test");
        let _ = fs::remove_file(&path);
        fs::write(&path, "flashed=no\n").unwrap();
        assert!(verify_record(&path, &pin).is_err());
        let _ = fs::remove_file(path);
    }

    fn good_record(pin: &Pin) -> String {
        format!(
            "boot_img_sha256={}\nboot_img_bytes={}\nflashed=no\npurpose=ram-test\n\
             INITRAMFS_DEBUG_SHELL=enabled-ram-test-only\nrootfs_sha256={}\n",
            pin.boot_sha256, pin.boot_bytes, pin.rootfs_sha256
        )
    }

    fn check_record(name: &str, text: &str, pin: &Pin) -> Result<(), String> {
        let path = std::env::temp_dir().join(format!("opos-stage-record-{name}"));
        fs::write(&path, text).unwrap();
        let result = verify_record(&path, pin);
        let _ = fs::remove_file(path);
        result
    }

    #[test]
    fn good_record_passes_and_tolerates_spacing() {
        let pin = parse_pin(&pin_text()).unwrap();
        assert!(check_record("good", &good_record(&pin), &pin).is_ok());
        let spaced = good_record(&pin).replace("flashed=no", "  flashed = no \r");
        assert!(check_record("spaced", &spaced, &pin).is_ok());
    }

    #[test]
    fn duplicate_or_contradictory_debug_shell_lines_are_refused_for_both_pins() {
        let present = parse_pin(&pin_text()).unwrap();
        let absent =
            parse_pin(&pin_text().replace("boot_debug_shell=present", "boot_debug_shell=absent"))
                .unwrap();
        let removed = good_record(&absent).replace("enabled-ram-test-only", "removed");
        assert!(check_record("absent-ok", &removed, &absent).is_ok());
        let both = format!("{removed}INITRAMFS_DEBUG_SHELL=enabled-ram-test-only\n");
        assert!(check_record("absent-both", &both, &absent).is_err());
        let good = good_record(&present);
        for (name, extra) in [
            ("present-removed", "INITRAMFS_DEBUG_SHELL=removed\n"),
            (
                "present-dup",
                "INITRAMFS_DEBUG_SHELL=enabled-ram-test-only\n",
            ),
        ] {
            let text = format!("{good}{extra}");
            assert!(check_record(name, &text, &present).is_err(), "{name}");
        }
    }

    #[test]
    fn contradictory_or_duplicate_record_lines_are_refused() {
        let pin = parse_pin(&pin_text()).unwrap();
        let good = good_record(&pin);
        for (name, text) in [
            ("flashed-yes", format!("{good}flashed=yes\n")),
            ("purpose-twice", format!("{good}purpose=persistent\n")),
            (
                "shell-disabled",
                format!("{good}INITRAMFS_DEBUG_SHELL=disabled\n"),
            ),
            (
                "indented-mismatch",
                format!("{good}  boot_img_sha256={}\n", "b".repeat(64)),
            ),
            (
                "flashed-only-yes",
                good.replace("flashed=no", "flashed=yes"),
            ),
        ] {
            assert!(check_record(name, &text, &pin).is_err(), "{name}");
        }
    }

    #[test]
    fn pin_and_record_must_agree_about_the_debug_shell() {
        let absent =
            parse_pin(&pin_text().replace("boot_debug_shell=present", "boot_debug_shell=absent"))
                .unwrap();
        assert!(check_record("disagree", &good_record(&absent), &absent).is_err());
    }

    #[test]
    fn matching_absent_debug_shell_record_is_accepted() {
        let pin =
            parse_pin(&pin_text().replace("boot_debug_shell=present", "boot_debug_shell=absent"))
                .unwrap();
        let record = good_record(&pin).replace(
            "INITRAMFS_DEBUG_SHELL=enabled-ram-test-only",
            "INITRAMFS_DEBUG_SHELL=removed",
        );
        assert_eq!(check_record("absent-removed", &record, &pin), Ok(()));
    }

    #[test]
    fn absent_pin_refuses_every_record_value_except_removed() {
        let pin =
            parse_pin(&pin_text().replace("boot_debug_shell=present", "boot_debug_shell=absent"))
                .unwrap();
        for (index, value) in [
            "enabled",
            "enabled-persistent",
            "yes",
            "",
            "disabled",
            "enabled-ram-test-only",
        ]
        .into_iter()
        .enumerate()
        {
            let record = good_record(&pin).replace(
                "INITRAMFS_DEBUG_SHELL=enabled-ram-test-only",
                &format!("INITRAMFS_DEBUG_SHELL={value}"),
            );
            assert!(
                check_record(&format!("absent-bad-{index}"), &record, &pin).is_err(),
                "{value:?}"
            );
        }
    }

    #[test]
    fn stage_refuses_when_serial_parameter_differs_from_the_pinned_request_serial() {
        use crate::runner::{MockRunner, WritePolicy};
        let dir = std::env::temp_dir().join(format!("opos-stage-serial-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let (boot, rootfs) = (dir.join("boot.img"), dir.join("rootfs.img"));
        fs::write(&boot, b"b").unwrap();
        fs::write(&rootfs, b"rr").unwrap();
        let pin = Pin {
            boot_sha256: sha256::sha256_hex(b"b"),
            boot_bytes: 1,
            boot_purpose: "ram-test".into(),
            boot_debug_shell: "present".into(),
            rootfs_sha256: sha256::sha256_hex(b"rr"),
            rootfs_bytes: 2,
        };
        fs::write(default_record_path(&boot), good_record(&pin)).unwrap();
        let token = stage_token(&pin.boot_sha256, &pin.rootfs_sha256);
        let ok = |text: &str| crate::runner::MockReply::Out {
            status: 0,
            stdout: text.as_bytes().to_vec(),
            stderr: Vec::new(),
        };
        for serial in [None, Some("WRONG-DEV")] {
            // Mocks answer the exact argv the call will use (with or without `-s <serial>`),
            // so a missing refusal would reach the push instead of failing early on an
            // unmatched command.
            let mock = MockRunner::new_install(WritePolicy {
                allow_rootfs_push: true,
                ..Default::default()
            });
            let selector: Vec<&str> = serial.map_or(vec![], |value| vec!["-s", value]);
            fn adb_argv<'a>(selector: &[&'a str], tail: &[&'a str]) -> Vec<&'a str> {
                let mut argv = vec!["adb"];
                argv.extend(selector);
                argv.extend(tail);
                argv
            }
            let with = |tail: &[&'static str]| adb_argv(&selector, tail);
            mock.on(&with(&["get-state"]), ok("recovery\n"));
            mock.on(
                &with(&["devices"]),
                ok("List of devices attached\nWRONG-DEV\trecovery\n"),
            );
            mock.on(&with(&["shell", "id -u"]), ok("0\n"));
            mock.on(
                &with(&["shell", "cat /proc/mounts"]),
                ok("/dev/block/sda6 /data ext4 rw 0 0\n"),
            );
            mock.on(&with(&["push"]), ok(""));
            let req = StageRequest {
                pin: pin.clone(),
                boot_image: boot.clone(),
                rootfs_image: rootfs.clone(),
                boot_record: None,
                userdata_size: 1024 * 1024,
                ack_userdata_wipe: true,
                execute: true,
                allow_device_writes: true,
                confirmation: Some(token.clone()),
                serial: Some("EXPECTED-123".into()),
                expected_serial: Some("EXPECTED-123".into()),
            };
            let mut out = Vec::new();
            let result = stage(&mock, serial, None, &req, &mut out);
            assert!(
                matches!(&result, Err(StageError::Refused(message)) if message.contains("differs from the pinned request serial")),
                "serial {serial:?}: {result:?}"
            );
            assert!(
                mock.calls().is_empty(),
                "device was touched with serial {serial:?}: {:?}",
                mock.calls()
            );
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn data_must_be_a_mounted_block_device() {
        assert!(data_is_block_mount("/dev/block/sda6 /data ext4 rw 0 0\n"));
        assert!(data_is_block_mount(
            "tmpfs /tmp tmpfs rw 0 0\n/dev/block/dm-3 /data f2fs rw 0 0\n"
        ));
        assert!(!data_is_block_mount(""));
        assert!(!data_is_block_mount(
            "rootfs / rootfs rw 0 0\ntmpfs /data tmpfs rw 0 0\n"
        ));
        assert!(!data_is_block_mount("/dev/block/sda6 /datax ext4 rw 0 0\n"));
    }

    #[test]
    fn shipped_pin_file_parses_with_the_expected_values() {
        let pin = parse_pin(include_str!("../pins/first-ram-boot.pin")).unwrap();
        assert_eq!(
            pin.boot_sha256,
            "db19bc0ff4df7908b8bd76d8bea2e1371da5fe5fcecaddf36d0295bb6945c5f6"
        );
        assert_eq!(pin.boot_bytes, 34_074_624);
        assert_eq!(pin.boot_debug_shell, "present");
        assert_eq!(
            pin.rootfs_sha256,
            "50827135ccf173af5bcb169819089cc45499db95bc88e69ba91dd208e36c25a5"
        );
        assert_eq!(pin.rootfs_bytes, 2_798_649_344);
    }

    const FAKE: &str = "FAKE-SERIAL-123";

    #[test]
    fn serial_pin_requires_serial_and_expected_value() {
        assert!(check_serial_pin(Some(FAKE), Some(FAKE)).is_ok());
        assert!(check_serial_pin(Some(FAKE), Some("  FAKE-SERIAL-123 ")).is_ok());
        assert!(check_serial_pin(None, Some(FAKE))
            .unwrap_err()
            .contains("--serial"));
        assert!(check_serial_pin(Some(FAKE), None)
            .unwrap_err()
            .contains(EXPECTED_SERIAL_ENV));
        assert!(check_serial_pin(Some(FAKE), Some("  ")).is_err());
    }

    #[test]
    fn serial_pin_refuses_a_mismatch_without_printing_the_serial() {
        let error = check_serial_pin(Some(FAKE), Some("FAKE-SERIAL-999")).unwrap_err();
        assert!(error.contains("does not match"));
        assert!(!error.contains(FAKE));
        assert!(!error.contains("999"));
    }

    #[test]
    fn serial_pin_refuses_an_invalid_form() {
        assert!(check_serial_pin(Some("bad serial"), Some("bad serial")).is_err());
        assert!(check_serial_pin(Some("a/b"), Some("a/b")).is_err());
    }

    #[test]
    fn connected_device_must_be_the_one_named_by_serial() {
        let header = "List of devices attached\n";
        assert!(one_adb_device_matches(
            &format!("{header}{FAKE}\tdevice\n"),
            Some(FAKE)
        ));
        assert!(one_adb_device_matches(
            &format!("{header}{FAKE}\trecovery\n"),
            Some(FAKE)
        ));
        assert!(!one_adb_device_matches(
            &format!("{header}OTHER-FAKE\tdevice\n"),
            Some(FAKE)
        ));
        assert!(!one_adb_device_matches(header, Some(FAKE)));
        assert!(!one_adb_device_matches(
            &format!("{header}{FAKE}\tdevice\nOTHER-FAKE\tdevice\n"),
            Some(FAKE)
        ));
        assert!(!one_adb_device_matches(
            &format!("{header}{FAKE}\tunauthorized\n"),
            Some(FAKE)
        ));
    }
}
