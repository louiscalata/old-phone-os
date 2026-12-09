// SPDX-License-Identifier: GPL-3.0-or-later

//! OPOS Duo research section 2.1 (flashing works from fastbootd or dd, bootloader
//! fastboot answers Device Error).
//! OPOS Duo research section 2.4 (restore).

use crate::{
    runner::{self, Runner},
    safety, sha256,
    validate::VerifiedBackup,
};
use std::{collections::HashSet, fmt, fs, io::Write};

const POLICY: runner::WritePolicy = runner::WritePolicy {
    allow_persistent_boot_flash: false,
    allow_rollback_restore: true,
    allow_rootfs_push: false,
};

/// Restore transport.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestoreMode {
    Fastbootd,
    Dd,
}

/// Explicit restore approvals.
#[derive(Default)]
pub struct RestoreFlags {
    pub execute: bool,
    pub allow_fastboot: bool,
    pub allow_device_writes: bool,
    pub use_su: bool,
    pub confirmation: Option<String>,
}

/// Restore failure.
#[derive(Debug)]
pub enum RestoreError {
    Refused(String),
    NotConfirmed(String),
    Device { target: String, detail: String },
    Mismatch { target: String, detail: String },
}

impl fmt::Display for RestoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(detail) => write!(f, "restore refused: {detail}"),
            Self::NotConfirmed(detail) => write!(f, "restore not confirmed: {detail}"),
            Self::Device { target, detail } => {
                write!(f, "device command failed for {target}: {detail}")
            }
            Self::Mismatch { target, detail } => {
                write!(f, "backup mismatch for {target}: {detail}")
            }
        }
    }
}

impl std::error::Error for RestoreError {}

struct RestoreImage {
    target: String,
    path: String,
    size: u64,
    sha256: String,
}

fn selector_args(serial: Option<&str>) -> Vec<String> {
    match serial {
        Some(value) => vec!["-s".into(), value.into()],
        None => Vec::new(),
    }
}

fn selected_args(serial: Option<&str>, command: &[&str]) -> Vec<String> {
    let mut args = selector_args(serial);
    args.extend(command.iter().map(|arg| (*arg).to_owned()));
    args
}

fn shell_args(serial: Option<&str>, use_su: bool, script: String) -> Vec<String> {
    let mut args = selector_args(serial);
    args.push("shell".into());
    if use_su {
        args.push("su".into());
        args.push("-c".into());
    }
    args.push(script);
    args
}

fn command_text(program: &str, args: &[String]) -> String {
    let mut text = String::from(program);
    let mut redact_next = false;
    for arg in args {
        text.push(' ');
        if redact_next {
            text.push_str("<SERIAL>");
            redact_next = false;
        } else {
            if !arg.is_empty()
                && arg
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_./:=+-".contains(&b))
            {
                text.push_str(arg);
            } else {
                text.push('\'');
                text.push_str(&arg.replace('\'', "'\"'\"'"));
                text.push('\'');
            }
            redact_next = arg == "-s";
        }
    }
    text
}

fn device_error(target: &str, detail: impl fmt::Display) -> RestoreError {
    RestoreError::Device {
        target: target.into(),
        detail: detail.to_string(),
    }
}

fn checked_run(
    runner: &dyn Runner,
    target: &str,
    program: &str,
    args: &[String],
) -> Result<runner::Output, RestoreError> {
    runner::check_install_write(program, args, &POLICY)
        .map_err(|detail| device_error(target, detail))?;
    runner
        .run(program, args)
        .map_err(|error| device_error(target, format!("{program} I/O failure: {:?}", error.kind())))
}

fn successful(
    runner: &dyn Runner,
    target: &str,
    program: &str,
    args: &[String],
) -> Result<runner::Output, RestoreError> {
    let output = checked_run(runner, target, program, args)?;
    if output.status != 0 {
        return Err(device_error(
            target,
            format!("{program} exited with status {}", output.status),
        ));
    }
    Ok(output)
}

fn output_text(output: &runner::Output) -> String {
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.push('\n');
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    text
}

fn exactly_one_device(text: &str, serial: Option<&str>, mode: RestoreMode) -> bool {
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    let mut row = lines.next();
    if mode == RestoreMode::Dd && row == Some("List of devices attached") {
        row = lines.next();
    }
    let Some(row) = row else {
        return false;
    };
    if lines.next().is_some() {
        return false;
    }
    let mut fields = row.split_whitespace();
    let name = fields.next();
    let state = fields.next();
    name.is_some()
        && serial.is_none_or(|selected| name == Some(selected))
        && fields.next().is_none()
        && match mode {
            RestoreMode::Fastbootd => state == Some("fastboot"),
            RestoreMode::Dd => matches!(state, Some("device" | "recovery")),
        }
}

fn battery_level(text: &str) -> Option<u32> {
    text.lines().find_map(|line| {
        let (_, value) = line.split_once("battery-level:")?;
        value.split_whitespace().next()?.parse::<u32>().ok()
    })
}

fn first_field(text: &str) -> Option<&str> {
    text.split_whitespace().next()
}

fn verify_images(
    backup: &VerifiedBackup,
    targets: &[String],
    mode: RestoreMode,
) -> Result<Vec<RestoreImage>, RestoreError> {
    if targets.is_empty() {
        return Err(RestoreError::Refused(
            "no rollback targets were selected".into(),
        ));
    }

    let mut seen = HashSet::new();
    for target in targets {
        if target.starts_with("vbmeta") {
            return Err(RestoreError::Refused(
                "vbmeta restore is BLOCKED: vbmeta is on the hard never-list; this tool never writes it"
                    .into(),
            ));
        }
        if !seen.insert(target.as_str()) {
            return Err(RestoreError::Refused(format!(
                "duplicate rollback target {target}"
            )));
        }
        if !safety::rollback_writable(target) {
            return Err(RestoreError::Refused(format!(
                "{target} is outside the rollback set"
            )));
        }
        if let Some(block) = safety::hard_block_partition(target) {
            return Err(RestoreError::Refused(block.message()));
        }
    }

    let mut images = Vec::new();
    for target in targets {
        let entry = backup.manifest.image(target).ok_or_else(|| {
            RestoreError::Refused(format!("the verified backup has no image for {target}"))
        })?;
        let path = backup.dir.join(&entry.file);
        let metadata = fs::symlink_metadata(&path).map_err(|error| {
            RestoreError::Refused(format!("backup image for {target} is unavailable: {error}"))
        })?;
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(RestoreError::Refused(format!(
                "backup image for {target} is not a regular file"
            )));
        }
        if metadata.len() != entry.size || entry.size == 0 {
            return Err(RestoreError::Refused(format!(
                "backup image for {target} has an unexpected size"
            )));
        }
        if mode == RestoreMode::Dd && (entry.size % 4096 != 0 || entry.size / 4096 > 24576) {
            return Err(RestoreError::Refused(format!(
                "backup image for {target} cannot be written as 4096-byte blocks"
            )));
        }
        safety::check_image_fits(target, entry.size, Some(entry.size))
            .map_err(RestoreError::Refused)?;
        let mut file = fs::File::open(&path).map_err(|error| {
            RestoreError::Refused(format!("backup image for {target} is unreadable: {error}"))
        })?;
        let (hash, bytes) = sha256::sha256_reader(&mut file).map_err(|error| {
            RestoreError::Refused(format!("backup image for {target} is unreadable: {error}"))
        })?;
        if bytes != entry.size || hash != entry.sha256 {
            return Err(RestoreError::Refused(
                "backup file changed after verification".into(),
            ));
        }
        images.push(RestoreImage {
            target: target.clone(),
            path: path
                .to_str()
                .ok_or_else(|| {
                    RestoreError::Refused(format!("backup image path for {target} is not UTF-8"))
                })?
                .to_owned(),
            size: entry.size,
            sha256: entry.sha256.clone(),
        });
    }
    Ok(images)
}

/// Build the confirmation token for a verified rollback set.
pub fn restore_token(manifest_sha256: &str, targets: &[String]) -> String {
    let mut names = targets.to_vec();
    names.sort();
    format!(
        "RESTORE-{}-{}",
        names.join("+"),
        manifest_sha256.chars().take(12).collect::<String>()
    )
}

fn preflight_commands(serial: Option<&str>, mode: RestoreMode, use_su: bool) -> Vec<Vec<String>> {
    match mode {
        RestoreMode::Fastbootd => vec![
            selected_args(serial, &["devices"]),
            selected_args(serial, &["getvar", "is-userspace"]),
            selected_args(serial, &["getvar", "product"]),
            selected_args(serial, &["getvar", "battery-level"]),
        ],
        RestoreMode::Dd => vec![
            selected_args(serial, &["devices"]),
            shell_args(serial, use_su, "id -u".into()),
        ],
    }
}

fn image_commands(
    image: &RestoreImage,
    serial: Option<&str>,
    mode: RestoreMode,
    use_su: bool,
) -> Vec<Vec<String>> {
    match mode {
        RestoreMode::Fastbootd => vec![selected_args(
            serial,
            &["flash", &image.target, &image.path],
        )],
        RestoreMode::Dd => {
            let count = image.size / 4096;
            vec![
                selected_args(serial, &["push", &image.path, "/data/local/tmp/opos-restore.img"]),
                shell_args(serial, use_su, "sha256sum /data/local/tmp/opos-restore.img".into()),
                shell_args(serial, use_su, format!("dd if=/data/local/tmp/opos-restore.img of=/dev/block/by-name/{} bs=4096 count={count}", image.target)),
                shell_args(serial, use_su, format!("dd if=/dev/block/by-name/{} bs=4096 count={count} | sha256sum", image.target)),
            ]
        }
    }
}

fn log_line(log: &mut dyn Write, text: &str) -> Result<(), RestoreError> {
    writeln!(log, "{text}").map_err(|_| device_error("log", "could not write restore log"))
}

fn check_commands(
    images: &[RestoreImage],
    serial: Option<&str>,
    mode: RestoreMode,
    use_su: bool,
) -> Result<(), RestoreError> {
    let program = match mode {
        RestoreMode::Fastbootd => "fastboot",
        RestoreMode::Dd => "adb",
    };
    for args in preflight_commands(serial, mode, use_su) {
        runner::check_read_only(program, &args)
            .map_err(|detail| device_error("preflight", detail))?;
        runner::check_install_write(program, &args, &POLICY)
            .map_err(|detail| device_error("preflight", detail))?;
    }
    for image in images {
        for args in image_commands(image, serial, mode, use_su) {
            runner::check_install_write(program, &args, &POLICY)
                .map_err(|detail| device_error(&image.target, detail))?;
        }
    }
    Ok(())
}

fn dry_run(
    images: &[RestoreImage],
    serial: Option<&str>,
    mode: RestoreMode,
    flags: &RestoreFlags,
    token: &str,
    log: &mut dyn Write,
) -> Result<(), RestoreError> {
    log_line(log, "restores boot and dtbo only, by image size")?;
    log_line(log, "vbmeta is never written")?;
    let program = match mode {
        RestoreMode::Fastbootd => "fastboot",
        RestoreMode::Dd => "adb",
    };
    for args in preflight_commands(serial, mode, flags.use_su) {
        log_line(log, &format!("would run {}", command_text(program, &args)))?;
    }
    for image in images {
        let count = image.size / 4096;
        log_line(
            log,
            &format!(
                "{}: {} bytes, count={count} (size/4096)",
                image.target, image.size
            ),
        )?;
        for args in image_commands(image, serial, mode, flags.use_su) {
            log_line(log, &format!("would run {}", command_text(program, &args)))?;
        }
    }
    log_line(log, &format!("confirmation token: {token}"))
}

fn preflight_fastbootd(runner: &dyn Runner, serial: Option<&str>) -> Result<(), RestoreError> {
    let commands = preflight_commands(serial, RestoreMode::Fastbootd, false);
    let devices = successful(runner, "preflight", "fastboot", &commands[0])?;
    if !exactly_one_device(
        &String::from_utf8_lossy(&devices.stdout),
        serial,
        RestoreMode::Fastbootd,
    ) {
        return Err(RestoreError::Refused(
            "fastbootd must list exactly one device".into(),
        ));
    }

    for (args, (name, expected)) in commands[1..3]
        .iter()
        .zip([("is-userspace", "yes"), ("product", "surfaceduo")])
    {
        let output = successful(runner, "preflight", "fastboot", args)?;
        if crate::backup::getvar_value(&output_text(&output), name).as_deref() != Some(expected) {
            if name == "is-userspace" {
                return Err(RestoreError::Refused(
                    "not in fastbootd: the bootloader's fastboot answers Device Error for boot writes on this unit; reboot into fastbootd"
                        .into(),
                ));
            }
            return Err(RestoreError::Refused(
                "fastbootd product is not surfaceduo".into(),
            ));
        }
    }

    let output = successful(runner, "preflight", "fastboot", &commands[3])?;
    if battery_level(&output_text(&output)).is_none_or(|level| level < 30) {
        return Err(RestoreError::Refused(
            "battery level must be at least 30".into(),
        ));
    }
    Ok(())
}

fn preflight_dd(
    runner: &dyn Runner,
    serial: Option<&str>,
    use_su: bool,
) -> Result<(), RestoreError> {
    let commands = preflight_commands(serial, RestoreMode::Dd, use_su);
    let devices = successful(runner, "preflight", "adb", &commands[0])?;
    if !exactly_one_device(
        &String::from_utf8_lossy(&devices.stdout),
        serial,
        RestoreMode::Dd,
    ) {
        return Err(RestoreError::Refused(
            "adb must list exactly one device in device or recovery state".into(),
        ));
    }
    let output = successful(runner, "preflight", "adb", &commands[1])?;
    if String::from_utf8_lossy(&output.stdout).trim() != "0" {
        return Err(RestoreError::Refused(
            "root shell is required for dd restore".into(),
        ));
    }
    Ok(())
}

fn restore_fastbootd(
    runner: &dyn Runner,
    serial: Option<&str>,
    images: &[RestoreImage],
    log: &mut dyn Write,
) -> Result<(), RestoreError> {
    for image in images {
        let commands = image_commands(image, serial, RestoreMode::Fastbootd, false);
        successful(runner, &image.target, "fastboot", &commands[0])?;
        log_line(
            log,
            &format!(
                "{} written; read-back check must be done in Dd mode or after boot",
                image.target
            ),
        )?;
    }
    Ok(())
}

fn restore_dd(
    runner: &dyn Runner,
    serial: Option<&str>,
    use_su: bool,
    images: &[RestoreImage],
) -> Result<(), RestoreError> {
    for image in images {
        let commands = image_commands(image, serial, RestoreMode::Dd, use_su);
        successful(runner, &image.target, "adb", &commands[0])?;

        let pushed = successful(runner, &image.target, "adb", &commands[1])?;
        if first_field(&String::from_utf8_lossy(&pushed.stdout)) != Some(image.sha256.as_str()) {
            return Err(RestoreError::Mismatch {
                target: image.target.clone(),
                detail:
                    "pushed image hash differs from the verified backup; this target was not written and no later target was attempted"
                        .into(),
            });
        }

        successful(runner, &image.target, "adb", &commands[2])?;

        let output = successful(runner, &image.target, "adb", &commands[3])?;
        if first_field(&String::from_utf8_lossy(&output.stdout)) != Some(image.sha256.as_str()) {
            return Err(RestoreError::Mismatch {
                target: image.target.clone(),
                detail: "the partition now differs from the backup; nothing else was written after this mismatch; earlier targets, if any, were already restored"
                    .into(),
            });
        }
    }
    Ok(())
}

/// Restore boot and dtbo images from a verified backup.
pub fn run_restore(
    runner: &dyn Runner,
    serial: Option<&str>,
    backup: &VerifiedBackup,
    targets: &[String],
    mode: RestoreMode,
    flags: &RestoreFlags,
    log: &mut dyn Write,
) -> Result<(), RestoreError> {
    let images = verify_images(backup, targets, mode)?;
    if mode == RestoreMode::Fastbootd && !flags.allow_fastboot {
        return Err(RestoreError::Refused(
            "fastbootd restore requires allow_fastboot".into(),
        ));
    }

    let token = restore_token(&backup.manifest_sha256, targets);
    if !flags.execute {
        check_commands(&images, serial, mode, flags.use_su)?;
        return dry_run(&images, serial, mode, flags, &token, log);
    }
    if !flags.allow_device_writes {
        return Err(RestoreError::NotConfirmed(
            "allow_device_writes is required".into(),
        ));
    }
    if flags.confirmation.as_deref() != Some(token.as_str()) {
        return Err(RestoreError::NotConfirmed(
            "confirmation token does not match this verified backup and target set".into(),
        ));
    }

    check_commands(&images, serial, mode, flags.use_su)?;

    match mode {
        RestoreMode::Fastbootd => {
            preflight_fastbootd(runner, serial)?;
            restore_fastbootd(runner, serial, &images, log)
        }
        RestoreMode::Dd => {
            preflight_dd(runner, serial, flags.use_su)?;
            restore_dd(runner, serial, flags.use_su, &images)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        manifest::{CaptureMode, ImageEntry, Manifest, Transport},
        runner::{MockReply, MockRunner, WritePolicy},
        validate,
    };
    use std::{
        fs,
        path::PathBuf,
        sync::atomic::{AtomicUsize, Ordering},
        time::{SystemTime, UNIX_EPOCH},
    };

    static TEMP_SEQUENCE: AtomicUsize = AtomicUsize::new(0);

    struct TempBackup {
        dir: PathBuf,
        backup: VerifiedBackup,
    }

    impl Drop for TempBackup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    fn reply(text: &str) -> MockReply {
        MockReply::Out {
            status: 0,
            stdout: text.as_bytes().to_vec(),
            stderr: Vec::new(),
        }
    }

    fn failed_reply() -> MockReply {
        MockReply::Out {
            status: 1,
            stdout: Vec::new(),
            stderr: b"failed".to_vec(),
        }
    }

    fn temp_dir() -> PathBuf {
        let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("opos-duo-restore-{nanos}-{sequence}"));
        fs::create_dir(&dir).unwrap();
        dir
    }

    fn backup_with(names: &[&str], size: usize) -> TempBackup {
        let dir = temp_dir();
        let mut images = Vec::new();
        for name in names {
            let file = format!("{name}.img");
            let bytes = vec![name.as_bytes()[0]; size];
            fs::write(dir.join(&file), &bytes).unwrap();
            images.push(ImageEntry {
                name: (*name).into(),
                file,
                size: size as u64,
                sha256: sha256::sha256_hex(&bytes),
                captured_utc: "2024-01-01T00:00:00Z".into(),
                mode: CaptureMode::RamBoot,
            });
        }
        let manifest = Manifest {
            created_utc: "2024-01-01T00:00:00Z".into(),
            android_build: "<BUILD>".into(),
            bootloader: "<BOOTLOADER>".into(),
            active_slot: "a".into(),
            mode: CaptureMode::RamBoot,
            transport: Transport::Ingest,
            images,
            extra_files: Vec::new(),
            recovery_image: None,
        };
        validate::write_manifest(&dir, &manifest).unwrap();
        let required = names
            .iter()
            .map(|name| (*name).to_owned())
            .collect::<Vec<_>>();
        let backup = validate::verify_backup_dir(&dir, None, &required, false).unwrap();
        TempBackup { dir, backup }
    }

    fn full_backup() -> TempBackup {
        backup_with(&["boot_a", "boot_b", "dtbo_a", "dtbo_b", "vbmeta_a"], 8192)
    }

    fn flags(execute: bool) -> RestoreFlags {
        RestoreFlags {
            execute,
            allow_fastboot: true,
            allow_device_writes: true,
            use_su: false,
            confirmation: None,
        }
    }

    fn install_runner() -> MockRunner {
        MockRunner::new_install(WritePolicy {
            allow_persistent_boot_flash: false,
            allow_rollback_restore: true,
            allow_rootfs_push: false,
        })
    }

    fn token(backup: &VerifiedBackup, targets: &[String]) -> String {
        restore_token(&backup.manifest_sha256, targets)
    }

    fn confirmed(backup: &VerifiedBackup, targets: &[String]) -> RestoreFlags {
        RestoreFlags {
            confirmation: Some(token(backup, targets)),
            ..flags(true)
        }
    }

    fn argv(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|part| (*part).to_owned()).collect()
    }

    fn assert_policies(calls: &[Vec<String>]) {
        for call in calls {
            assert!(
                runner::check_install_write(&call[0], &call[1..], &POLICY).is_ok(),
                "{call:?}"
            );
            let writing = call
                .iter()
                .any(|arg| arg == "push" || arg == "flash" || arg.contains("of=/dev/block/"));
            assert_eq!(
                runner::check_read_only(&call[0], &call[1..]).is_err(),
                writing,
                "{call:?}"
            );
        }
    }

    fn expected_dd(
        fixture: &TempBackup,
        target: &str,
        use_su: bool,
        serial: Option<&str>,
    ) -> Vec<Vec<String>> {
        let path = fixture.dir.join(format!("{target}.img"));
        let count = fixture.backup.manifest.image(target).unwrap().size / 4096;
        let mut calls = vec![
            argv(&["adb", "devices"]),
            argv(&["adb", "shell", "id -u"]),
            argv(&["adb", "push", path.to_str().unwrap(), "/data/local/tmp/opos-restore.img"]),
            argv(&["adb", "shell", "sha256sum /data/local/tmp/opos-restore.img"]),
            argv(&["adb", "shell", &format!("dd if=/data/local/tmp/opos-restore.img of=/dev/block/by-name/{target} bs=4096 count={count}")]),
            argv(&["adb", "shell", &format!("dd if=/dev/block/by-name/{target} bs=4096 count={count} | sha256sum")]),
        ];
        for call in &mut calls {
            if use_su && call[1] == "shell" {
                call.splice(2..2, argv(&["su", "-c"]));
            }
            if let Some(serial) = serial {
                call.splice(1..1, argv(&["-s", serial]));
            }
        }
        calls
    }

    fn dd_replies(
        runner: &MockRunner,
        fixture: &TempBackup,
        target: &str,
        use_su: bool,
        serial: Option<&str>,
    ) -> Vec<Vec<String>> {
        let calls = expected_dd(fixture, target, use_su, serial);
        let hash = &fixture.backup.manifest.image(target).unwrap().sha256;
        let listing = format!(
            "List of devices attached\n{} recovery\n\n",
            serial.unwrap_or("<SERIAL>")
        );
        for (call, output) in calls
            .iter()
            .zip([listing.as_str(), "0\n", "", hash, "", hash])
        {
            runner.on(
                &call.iter().map(String::as_str).collect::<Vec<_>>(),
                reply(output),
            );
        }
        calls
    }

    fn fastboot_preflight(runner: &MockRunner) {
        runner.on(&["fastboot", "devices"], reply("<SERIAL> fastboot\n"));
        runner.on(
            &["fastboot", "getvar", "is-userspace"],
            reply("is-userspace: yes\n"),
        );
        runner.on(
            &["fastboot", "getvar", "product"],
            reply("product: surfaceduo\n"),
        );
        runner.on(
            &["fastboot", "getvar", "battery-level"],
            reply("battery-level: 50\n"),
        );
    }

    fn dd_preflight(runner: &MockRunner, use_su: bool) {
        runner.on(&["adb", "devices"], reply("<SERIAL> device\n"));
        if use_su {
            runner.on(&["adb", "shell", "su", "-c", "id -u"], reply("0\n"));
        } else {
            runner.on(&["adb", "shell", "id -u"], reply("0\n"));
        }
    }

    #[test]
    fn vbmeta_target_is_blocked_without_calls() {
        let fixture = full_backup();
        let runner = install_runner();
        let result = run_restore(
            &runner,
            None,
            &fixture.backup,
            &["vbmeta_a".into()],
            RestoreMode::Dd,
            &flags(false),
            &mut Vec::new(),
        );
        assert!(
            matches!(result, Err(RestoreError::Refused(text)) if text.contains("vbmeta restore is BLOCKED"))
        );
        assert_eq!(runner.call_count(), 0);
    }

    #[test]
    fn non_rollback_targets_are_refused() {
        let fixture = full_backup();
        for target in ["vbmeta_system_b", "xbl_config_b", "userdata", "misc"] {
            let runner = install_runner();
            let result = run_restore(
                &runner,
                None,
                &fixture.backup,
                &[target.into()],
                RestoreMode::Dd,
                &flags(false),
                &mut Vec::new(),
            );
            assert!(matches!(result, Err(RestoreError::Refused(_))));
            assert_eq!(runner.call_count(), 0);
        }
    }

    #[test]
    fn empty_and_duplicate_targets_are_refused() {
        let fixture = full_backup();
        let runner = install_runner();
        let empty: Vec<String> = Vec::new();
        assert!(matches!(
            run_restore(
                &runner,
                None,
                &fixture.backup,
                &empty,
                RestoreMode::Dd,
                &flags(false),
                &mut Vec::new()
            ),
            Err(RestoreError::Refused(_))
        ));
        let duplicate = vec!["boot_a".into(), "boot_a".into()];
        assert!(matches!(
            run_restore(
                &runner,
                None,
                &fixture.backup,
                &duplicate,
                RestoreMode::Dd,
                &flags(false),
                &mut Vec::new()
            ),
            Err(RestoreError::Refused(_))
        ));
        assert_eq!(runner.call_count(), 0);
    }

    #[test]
    fn absent_backup_image_is_refused() {
        let fixture = backup_with(&["boot_a"], 8192);
        let runner = install_runner();
        let result = run_restore(
            &runner,
            None,
            &fixture.backup,
            &["dtbo_a".into()],
            RestoreMode::Dd,
            &flags(false),
            &mut Vec::new(),
        );
        assert!(
            matches!(result, Err(RestoreError::Refused(text)) if text.contains("no image for dtbo_a"))
        );
        assert_eq!(runner.call_count(), 0);
    }

    #[test]
    fn dd_requires_4096_byte_image_size() {
        let fixture = backup_with(&["boot_a"], 17);
        let runner = install_runner();
        assert!(matches!(
            run_restore(
                &runner,
                None,
                &fixture.backup,
                &["boot_a".into()],
                RestoreMode::Dd,
                &flags(false),
                &mut Vec::new()
            ),
            Err(RestoreError::Refused(_))
        ));
        assert_eq!(runner.call_count(), 0);
    }

    #[test]
    fn changed_backup_file_is_refused() {
        let fixture = full_backup();
        fs::write(fixture.dir.join("boot_a.img"), vec![9u8; 8192]).unwrap();
        let runner = install_runner();
        let result = run_restore(
            &runner,
            None,
            &fixture.backup,
            &["boot_a".into()],
            RestoreMode::Dd,
            &flags(false),
            &mut Vec::new(),
        );
        assert!(
            matches!(result, Err(RestoreError::Refused(text)) if text == "backup file changed after verification")
        );
        assert_eq!(runner.call_count(), 0);
    }

    #[test]
    fn fastboot_requires_explicit_allowance_even_dry_run() {
        let fixture = full_backup();
        let runner = install_runner();
        let mut restore_flags = flags(false);
        restore_flags.allow_fastboot = false;
        assert!(matches!(
            run_restore(
                &runner,
                None,
                &fixture.backup,
                &["boot_a".into()],
                RestoreMode::Fastbootd,
                &restore_flags,
                &mut Vec::new()
            ),
            Err(RestoreError::Refused(_))
        ));
        assert_eq!(runner.call_count(), 0);
    }

    #[test]
    fn dry_run_logs_token_and_statements_without_calls() {
        let fixture = full_backup();
        let runner = install_runner();
        let targets = vec!["boot_a".into()];
        let mut log = Vec::new();
        run_restore(
            &runner,
            Some("FAKE-SERIAL-123"),
            &fixture.backup,
            &targets,
            RestoreMode::Dd,
            &flags(false),
            &mut log,
        )
        .unwrap();
        let text = String::from_utf8(log).unwrap();
        assert!(text.contains(&token(&fixture.backup, &targets)));
        assert!(text.contains("restores boot and dtbo only, by image size"));
        assert!(text.contains("vbmeta is never written"));
        assert!(!text.contains("FAKE-SERIAL-123"));
        assert_eq!(runner.call_count(), 0);
    }

    #[test]
    fn wrong_token_makes_no_calls() {
        let fixture = full_backup();
        let runner = install_runner();
        let mut restore_flags = flags(true);
        restore_flags.confirmation = Some("wrong".into());
        assert!(matches!(
            run_restore(
                &runner,
                None,
                &fixture.backup,
                &["boot_a".into()],
                RestoreMode::Dd,
                &restore_flags,
                &mut Vec::new()
            ),
            Err(RestoreError::NotConfirmed(_))
        ));
        assert_eq!(runner.call_count(), 0);
    }

    #[test]
    fn fastboot_execute_has_expected_calls() {
        let fixture = full_backup();
        let runner = install_runner();
        fastboot_preflight(&runner);
        runner.on(&["fastboot", "flash", "boot_a"], reply(""));
        let targets = vec!["boot_a".into()];
        let mut restore_flags = flags(true);
        restore_flags.confirmation = Some(token(&fixture.backup, &targets));
        run_restore(
            &runner,
            None,
            &fixture.backup,
            &targets,
            RestoreMode::Fastbootd,
            &restore_flags,
            &mut Vec::new(),
        )
        .unwrap();
        let image = fixture.dir.join("boot_a.img").display().to_string();
        assert_eq!(
            runner.calls(),
            vec![
                vec!["fastboot".into(), "devices".into()],
                vec!["fastboot".into(), "getvar".into(), "is-userspace".into()],
                vec!["fastboot".into(), "getvar".into(), "product".into()],
                vec!["fastboot".into(), "getvar".into(), "battery-level".into()],
                vec!["fastboot".into(), "flash".into(), "boot_a".into(), image],
            ]
        );
        assert_policies(&runner.calls());
    }

    #[test]
    fn non_userspace_fastboot_refuses_before_flash() {
        let fixture = full_backup();
        let runner = install_runner();
        runner.on(&["fastboot", "devices"], reply("<SERIAL> fastboot\n"));
        runner.on(
            &["fastboot", "getvar", "is-userspace"],
            reply("is-userspace: no\n"),
        );
        let targets = vec!["boot_a".into()];
        let mut restore_flags = flags(true);
        restore_flags.confirmation = Some(token(&fixture.backup, &targets));
        assert!(matches!(
            run_restore(
                &runner,
                None,
                &fixture.backup,
                &targets,
                RestoreMode::Fastbootd,
                &restore_flags,
                &mut Vec::new()
            ),
            Err(RestoreError::Refused(_))
        ));
        assert_eq!(runner.call_count(), 2);
    }

    #[test]
    fn dd_execute_uses_expected_order_and_count() {
        let fixture = full_backup();
        let runner = install_runner();
        dd_preflight(&runner, false);
        let hash = fixture
            .backup
            .manifest
            .image("boot_a")
            .unwrap()
            .sha256
            .clone();
        runner.on(&["adb", "push"], reply(""));
        runner.on(
            &["adb", "shell", "sha256sum /data/local/tmp/opos-restore.img"],
            reply(&format!("{hash}  opos-restore.img\n")),
        );
        runner.on(
            &[
                "adb",
                "shell",
                "dd if=/data/local/tmp/opos-restore.img of=/dev/block/by-name/boot_a bs=4096 count=2",
            ],
            reply(""),
        );
        runner.on(
            &[
                "adb",
                "shell",
                "dd if=/dev/block/by-name/boot_a bs=4096 count=2 | sha256sum",
            ],
            reply(&format!("{hash}  -\n")),
        );
        let targets = vec!["boot_a".into()];
        let mut restore_flags = flags(true);
        restore_flags.confirmation = Some(token(&fixture.backup, &targets));
        run_restore(
            &runner,
            None,
            &fixture.backup,
            &targets,
            RestoreMode::Dd,
            &restore_flags,
            &mut Vec::new(),
        )
        .unwrap();
        let calls = runner.calls();
        assert_eq!(calls, expected_dd(&fixture, "boot_a", false, None));
        assert_policies(&calls);
    }

    #[test]
    fn pushed_hash_mismatch_prevents_dd_write() {
        let fixture = full_backup();
        let runner = install_runner();
        dd_preflight(&runner, false);
        runner.on(&["adb", "push"], reply(""));
        runner.on(
            &["adb", "shell", "sha256sum /data/local/tmp/opos-restore.img"],
            reply("different\n"),
        );
        let targets = vec!["boot_a".into()];
        let mut restore_flags = flags(true);
        restore_flags.confirmation = Some(token(&fixture.backup, &targets));
        assert!(matches!(
            run_restore(
                &runner,
                None,
                &fixture.backup,
                &targets,
                RestoreMode::Dd,
                &restore_flags,
                &mut Vec::new()
            ),
            Err(RestoreError::Mismatch { .. })
        ));
        assert_eq!(runner.call_count(), 4);
    }

    #[test]
    fn read_back_mismatch_is_reported() {
        let fixture = full_backup();
        let runner = install_runner();
        dd_preflight(&runner, false);
        let hash = fixture
            .backup
            .manifest
            .image("boot_a")
            .unwrap()
            .sha256
            .clone();
        runner.on(&["adb", "push"], reply(""));
        runner.on(
            &["adb", "shell", "sha256sum /data/local/tmp/opos-restore.img"],
            reply(&hash),
        );
        runner.on(
            &[
                "adb",
                "shell",
                "dd if=/data/local/tmp/opos-restore.img of=/dev/block/by-name/boot_a bs=4096 count=2",
            ],
            reply(""),
        );
        runner.on(
            &[
                "adb",
                "shell",
                "dd if=/dev/block/by-name/boot_a bs=4096 count=2 | sha256sum",
            ],
            reply("different"),
        );
        let targets = vec!["boot_a".into()];
        let mut restore_flags = flags(true);
        restore_flags.confirmation = Some(token(&fixture.backup, &targets));
        assert!(matches!(
            run_restore(
                &runner,
                None,
                &fixture.backup,
                &targets,
                RestoreMode::Dd,
                &restore_flags,
                &mut Vec::new()
            ),
            Err(RestoreError::Mismatch { detail, .. }) if detail.contains("nothing else was written")
        ));
    }

    #[test]
    fn first_target_failure_does_not_continue() {
        let fixture = full_backup();
        let runner = install_runner();
        dd_preflight(&runner, false);
        runner.on(&["adb", "push"], failed_reply());
        let targets = vec!["boot_a".into(), "dtbo_a".into()];
        let mut restore_flags = flags(true);
        restore_flags.confirmation = Some(token(&fixture.backup, &targets));
        assert!(matches!(
            run_restore(
                &runner,
                None,
                &fixture.backup,
                &targets,
                RestoreMode::Dd,
                &restore_flags,
                &mut Vec::new()
            ),
            Err(RestoreError::Device { .. })
        ));
        assert_eq!(runner.call_count(), 3);
        assert!(!runner
            .calls()
            .iter()
            .flatten()
            .any(|argument| argument.contains("dtbo_a")));
    }

    #[test]
    fn su_wraps_dd_scripts() {
        let fixture = full_backup();
        let runner = install_runner();
        dd_preflight(&runner, true);
        let hash = fixture
            .backup
            .manifest
            .image("boot_a")
            .unwrap()
            .sha256
            .clone();
        runner.on(&["adb", "push"], reply(""));
        runner.on(
            &[
                "adb",
                "shell",
                "su",
                "-c",
                "sha256sum /data/local/tmp/opos-restore.img",
            ],
            reply(&hash),
        );
        runner.on(
            &[
                "adb",
                "shell",
                "su",
                "-c",
                "dd if=/data/local/tmp/opos-restore.img of=/dev/block/by-name/boot_a bs=4096 count=2",
            ],
            reply(""),
        );
        runner.on(
            &[
                "adb",
                "shell",
                "su",
                "-c",
                "dd if=/dev/block/by-name/boot_a bs=4096 count=2 | sha256sum",
            ],
            reply(&hash),
        );
        let targets = vec!["boot_a".into()];
        let mut restore_flags = flags(true);
        restore_flags.use_su = true;
        restore_flags.confirmation = Some(token(&fixture.backup, &targets));
        run_restore(
            &runner,
            None,
            &fixture.backup,
            &targets,
            RestoreMode::Dd,
            &restore_flags,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(runner.calls(), expected_dd(&fixture, "boot_a", true, None));
        assert_policies(&runner.calls());
    }

    #[test]
    fn regular_file_check_refuses_directory() {
        let fixture = full_backup();
        let image = fixture.dir.join("boot_a.img");
        fs::remove_file(&image).unwrap();
        fs::create_dir(&image).unwrap();
        let runner = install_runner();
        assert!(matches!(
            run_restore(
                &runner,
                None,
                &fixture.backup,
                &["boot_a".into()],
                RestoreMode::Dd,
                &flags(false),
                &mut Vec::new()
            ),
            Err(RestoreError::Refused(_))
        ));
    }

    #[test]
    fn execute_requires_write_permission_and_confirmation_in_both_modes() {
        let fixture = full_backup();
        let targets = argv(&["boot_a"]);
        for mode in [RestoreMode::Fastbootd, RestoreMode::Dd] {
            for (allow, confirmation) in [
                (false, Some(token(&fixture.backup, &targets))),
                (true, None),
                (true, Some("wrong".into())),
            ] {
                let runner = install_runner();
                let mut flags = flags(true);
                flags.allow_device_writes = allow;
                flags.confirmation = confirmation;
                assert!(matches!(
                    run_restore(
                        &runner,
                        None,
                        &fixture.backup,
                        &targets,
                        mode,
                        &flags,
                        &mut Vec::new()
                    ),
                    Err(RestoreError::NotConfirmed(_))
                ));
                assert_eq!(runner.call_count(), 0);
            }
        }
    }

    #[test]
    fn default_flags_make_dd_a_dry_run_without_requiring_fastboot() {
        let fixture = full_backup();
        let runner = install_runner();
        run_restore(
            &runner,
            None,
            &fixture.backup,
            &argv(&["boot_a"]),
            RestoreMode::Dd,
            &RestoreFlags::default(),
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(runner.call_count(), 0);
        assert!(!fixture.backup.recovery_image_present);
    }

    #[test]
    fn complete_dry_run_commands_are_redacted_in_both_modes() {
        let fixture = full_backup();
        let targets = argv(&["boot_a"]);
        let image_path = fixture.dir.join("boot_a.img");
        for mode in [RestoreMode::Fastbootd, RestoreMode::Dd] {
            let runner = install_runner();
            let mut log = Vec::new();
            let mut flags = flags(false);
            flags.use_su = true;
            run_restore(
                &runner,
                Some("FAKE-SERIAL-123"),
                &fixture.backup,
                &targets,
                mode,
                &flags,
                &mut log,
            )
            .unwrap();
            let text = String::from_utf8(log).unwrap();
            assert!(!text.contains("FAKE-SERIAL-123"));
            assert!(text.contains("8192 bytes, count=2"));
            let lines: Vec<_> = text
                .lines()
                .filter_map(|line| line.strip_prefix("would run "))
                .collect();
            if mode == RestoreMode::Dd {
                assert_eq!(lines, vec![
                    "adb -s <SERIAL> devices".to_owned(),
                    "adb -s <SERIAL> shell su -c 'id -u'".into(),
                    command_text("adb", &argv(&["-s", "FAKE-SERIAL-123", "push", image_path.to_str().unwrap(), "/data/local/tmp/opos-restore.img"])),
                    "adb -s <SERIAL> shell su -c 'sha256sum /data/local/tmp/opos-restore.img'".into(),
                    "adb -s <SERIAL> shell su -c 'dd if=/data/local/tmp/opos-restore.img of=/dev/block/by-name/boot_a bs=4096 count=2'".into(),
                    "adb -s <SERIAL> shell su -c 'dd if=/dev/block/by-name/boot_a bs=4096 count=2 | sha256sum'".into(),
                ]);
            } else {
                assert_eq!(
                    lines,
                    vec![
                        "fastboot -s <SERIAL> devices".to_owned(),
                        "fastboot -s <SERIAL> getvar is-userspace".into(),
                        "fastboot -s <SERIAL> getvar product".into(),
                        "fastboot -s <SERIAL> getvar battery-level".into(),
                        command_text(
                            "fastboot",
                            &argv(&[
                                "-s",
                                "FAKE-SERIAL-123",
                                "flash",
                                "boot_a",
                                image_path.to_str().unwrap()
                            ])
                        ),
                    ]
                );
            }
            assert_eq!(runner.call_count(), 0);
        }
    }

    #[test]
    fn every_dd_target_executes_with_serial_and_both_shell_wrappers() {
        let fixture = full_backup();
        for target in ["boot_a", "boot_b", "dtbo_a", "dtbo_b"] {
            for use_su in [false, true] {
                let runner = install_runner();
                let calls = dd_replies(&runner, &fixture, target, use_su, Some("FAKE-SERIAL-123"));
                let targets = argv(&[target]);
                let mut flags = confirmed(&fixture.backup, &targets);
                flags.use_su = use_su;
                flags.allow_fastboot = false;
                let mut log = Vec::new();
                run_restore(
                    &runner,
                    Some("FAKE-SERIAL-123"),
                    &fixture.backup,
                    &targets,
                    RestoreMode::Dd,
                    &flags,
                    &mut log,
                )
                .unwrap();
                assert_eq!(runner.calls(), calls);
                assert_policies(&calls);
                assert!(!String::from_utf8(log).unwrap().contains("FAKE-SERIAL-123"));
            }
        }
    }

    #[test]
    fn dd_preserves_requested_order_and_runs_preflight_only_once() {
        let fixture = full_backup();
        let runner = install_runner();
        let mut calls = dd_replies(&runner, &fixture, "boot_b", false, None);
        let second = dd_replies(&runner, &fixture, "boot_a", false, None);
        calls.extend_from_slice(&second[2..]);
        let targets = argv(&["boot_b", "boot_a"]);
        run_restore(
            &runner,
            None,
            &fixture.backup,
            &targets,
            RestoreMode::Dd,
            &confirmed(&fixture.backup, &targets),
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(runner.calls(), calls);
        assert_eq!(calls.len(), 10);
        assert_policies(&calls);
    }

    #[test]
    fn each_dd_failure_stops_without_retry_or_next_target() {
        let fixture = full_backup();
        let targets = argv(&["boot_a", "dtbo_a"]);
        for failing in 2..6 {
            for io_error in [false, true] {
                let runner = install_runner();
                let calls = dd_replies(&runner, &fixture, "boot_a", false, None);
                let failure = if io_error {
                    MockReply::Io("FAKE-SERIAL-123: failed".into())
                } else {
                    failed_reply()
                };
                runner.on(
                    &calls[failing]
                        .iter()
                        .map(String::as_str)
                        .collect::<Vec<_>>(),
                    failure,
                );
                let mut log = Vec::new();
                let error = run_restore(
                    &runner,
                    None,
                    &fixture.backup,
                    &targets,
                    RestoreMode::Dd,
                    &confirmed(&fixture.backup, &targets),
                    &mut log,
                )
                .unwrap_err();
                assert!(
                    matches!(&error, RestoreError::Device { target, .. } if target == "boot_a")
                );
                assert!(!error.to_string().contains("FAKE-SERIAL-123"));
                assert_eq!(runner.calls(), calls[..=failing]);
            }
        }
    }

    #[test]
    fn both_dd_hash_mismatches_stop_before_later_targets() {
        let fixture = full_backup();
        let targets = argv(&["boot_a", "dtbo_a"]);
        for failing in [3, 5] {
            let runner = install_runner();
            let calls = dd_replies(&runner, &fixture, "boot_a", false, None);
            runner.on(
                &calls[failing]
                    .iter()
                    .map(String::as_str)
                    .collect::<Vec<_>>(),
                reply("mismatch"),
            );
            assert!(
                matches!(run_restore(&runner, None, &fixture.backup, &targets, RestoreMode::Dd, &confirmed(&fixture.backup, &targets), &mut Vec::new()), Err(RestoreError::Mismatch { target, .. }) if target == "boot_a")
            );
            assert_eq!(runner.calls(), calls[..=failing]);
        }
    }

    #[test]
    fn fastboot_serial_stderr_getvars_and_failure_stop_are_supported() {
        let fixture = full_backup();
        let targets = argv(&["boot_b", "dtbo_b"]);
        for fail in [false, true] {
            let runner = install_runner();
            let commands = [
                (argv(&["devices"]), "FAKE-SERIAL-123 fastboot\n"),
                (
                    argv(&["getvar", "is-userspace"]),
                    "(bootloader) is-userspace: yes\n",
                ),
                (
                    argv(&["getvar", "product"]),
                    "(bootloader) product: surfaceduo\n",
                ),
                (
                    argv(&["getvar", "battery-level"]),
                    "(bootloader) battery-level: 30\n",
                ),
                (
                    argv(&[
                        "flash",
                        "boot_b",
                        fixture.dir.join("boot_b.img").to_str().unwrap(),
                    ]),
                    "",
                ),
                (
                    argv(&[
                        "flash",
                        "dtbo_b",
                        fixture.dir.join("dtbo_b.img").to_str().unwrap(),
                    ]),
                    "",
                ),
            ];
            let mut calls = Vec::new();
            for (index, (args, output)) in commands.into_iter().enumerate() {
                let mut call = argv(&["fastboot", "-s", "FAKE-SERIAL-123"]);
                call.extend(args);
                let response = MockReply::Out {
                    status: i32::from(fail && index == 4),
                    stdout: if index == 0 {
                        output.as_bytes().to_vec()
                    } else {
                        Vec::new()
                    },
                    stderr: if index == 0 {
                        Vec::new()
                    } else {
                        output.as_bytes().to_vec()
                    },
                };
                runner.on(
                    &call.iter().map(String::as_str).collect::<Vec<_>>(),
                    response,
                );
                calls.push(call);
            }
            let mut log = Vec::new();
            let result = run_restore(
                &runner,
                Some("FAKE-SERIAL-123"),
                &fixture.backup,
                &targets,
                RestoreMode::Fastbootd,
                &confirmed(&fixture.backup, &targets),
                &mut log,
            );
            if fail {
                assert!(
                    matches!(result, Err(RestoreError::Device { target, .. }) if target == "boot_b")
                );
                calls.pop();
            } else {
                result.unwrap();
                assert!(String::from_utf8_lossy(&log)
                    .contains("read-back check must be done in Dd mode or after boot"));
            }
            assert_eq!(runner.calls(), calls);
            assert_policies(&calls);
            assert!(!String::from_utf8(log).unwrap().contains("FAKE-SERIAL-123"));
        }
    }

    #[test]
    fn ambiguous_or_unready_device_lists_are_refused() {
        let fixture = full_backup();
        let targets = argv(&["boot_a"]);
        for (mode, program, listings) in [
            (
                RestoreMode::Fastbootd,
                "fastboot",
                vec![
                    "",
                    "<SERIAL> fastboot\n<SERIAL> fastboot\n",
                    "<SERIAL> offline\n",
                    "garbage\n",
                    "<SERIAL> fastboot\nmalformed\n",
                ],
            ),
            (
                RestoreMode::Dd,
                "adb",
                vec![
                    "List of devices attached\n",
                    "<SERIAL> unauthorized\n",
                    "<SERIAL> device\n<SERIAL> offline\n",
                    "<SERIAL> device\n<SERIAL> recovery\n",
                    "<SERIAL> device extra\n",
                ],
            ),
        ] {
            for listing in listings {
                let runner = install_runner();
                runner.on(&[program, "devices"], reply(listing));
                assert!(matches!(
                    run_restore(
                        &runner,
                        None,
                        &fixture.backup,
                        &targets,
                        mode,
                        &confirmed(&fixture.backup, &targets),
                        &mut Vec::new()
                    ),
                    Err(RestoreError::Refused(_))
                ));
                assert_eq!(runner.calls(), vec![argv(&[program, "devices"])]);
            }
        }
    }

    #[test]
    fn selected_device_must_match_listing_and_selector_must_pass_policy() {
        let fixture = full_backup();
        let targets = argv(&["boot_a"]);
        for (mode, program, state) in [
            (RestoreMode::Fastbootd, "fastboot", "fastboot"),
            (RestoreMode::Dd, "adb", "device"),
        ] {
            let runner = install_runner();
            runner.on(
                &[program, "-s", "FAKE-SERIAL-123", "devices"],
                reply(&format!("<SERIAL> {state}\n")),
            );
            assert!(matches!(
                run_restore(
                    &runner,
                    Some("FAKE-SERIAL-123"),
                    &fixture.backup,
                    &targets,
                    mode,
                    &confirmed(&fixture.backup, &targets),
                    &mut Vec::new()
                ),
                Err(RestoreError::Refused(_))
            ));
            assert_eq!(runner.call_count(), 1);
            let runner = install_runner();
            assert!(matches!(
                run_restore(
                    &runner,
                    Some("<SERIAL>"),
                    &fixture.backup,
                    &targets,
                    mode,
                    &confirmed(&fixture.backup, &targets),
                    &mut Vec::new()
                ),
                Err(RestoreError::Device { .. })
            ));
            assert_eq!(runner.call_count(), 0);
        }
    }

    #[test]
    fn wrong_product_or_insufficient_battery_prevents_flash() {
        let fixture = full_backup();
        let targets = argv(&["boot_a"]);
        for (field, output, calls) in [
            ("product", "product: other", 3),
            ("battery-level", "battery-level: 29", 4),
            ("battery-level", "battery-level: unknown", 4),
            ("battery-level", "", 4),
        ] {
            let runner = install_runner();
            fastboot_preflight(&runner);
            runner.on(&["fastboot", "getvar", field], reply(output));
            assert!(matches!(
                run_restore(
                    &runner,
                    None,
                    &fixture.backup,
                    &targets,
                    RestoreMode::Fastbootd,
                    &confirmed(&fixture.backup, &targets),
                    &mut Vec::new()
                ),
                Err(RestoreError::Refused(_))
            ));
            assert_eq!(runner.call_count(), calls);
        }
    }

    #[test]
    fn non_root_or_stderr_only_root_output_prevents_dd() {
        let fixture = full_backup();
        let targets = argv(&["boot_a"]);
        for output in [
            reply("2000\n"),
            reply("0\n2000"),
            MockReply::Out {
                status: 0,
                stdout: Vec::new(),
                stderr: b"0\n".to_vec(),
            },
        ] {
            let runner = install_runner();
            dd_preflight(&runner, false);
            runner.on(&["adb", "shell", "id -u"], output);
            assert!(matches!(
                run_restore(
                    &runner,
                    None,
                    &fixture.backup,
                    &targets,
                    RestoreMode::Dd,
                    &confirmed(&fixture.backup, &targets),
                    &mut Vec::new()
                ),
                Err(RestoreError::Refused(_))
            ));
            assert_eq!(runner.call_count(), 2);
        }
    }

    #[test]
    fn every_file_is_checked_before_any_device_call() {
        for length in [0, 4096, 8193] {
            let fixture = full_backup();
            fs::write(fixture.dir.join("boot_b.img"), vec![0; length]).unwrap();
            let runner = install_runner();
            let targets = argv(&["boot_a", "boot_b"]);
            assert!(matches!(
                run_restore(
                    &runner,
                    None,
                    &fixture.backup,
                    &targets,
                    RestoreMode::Fastbootd,
                    &confirmed(&fixture.backup, &targets),
                    &mut Vec::new()
                ),
                Err(RestoreError::Refused(_))
            ));
            assert_eq!(runner.call_count(), 0);
        }
        let fixture = full_backup();
        fs::remove_file(fixture.dir.join("boot_b.img")).unwrap();
        let runner = install_runner();
        let targets = argv(&["boot_a", "boot_b"]);
        assert!(matches!(
            run_restore(
                &runner,
                None,
                &fixture.backup,
                &targets,
                RestoreMode::Dd,
                &confirmed(&fixture.backup, &targets),
                &mut Vec::new()
            ),
            Err(RestoreError::Refused(_))
        ));
        assert_eq!(runner.call_count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn symlink_replacing_a_verified_image_is_refused() {
        let fixture = full_backup();
        fs::remove_file(fixture.dir.join("boot_a.img")).unwrap();
        std::os::unix::fs::symlink("boot_b.img", fixture.dir.join("boot_a.img")).unwrap();
        let runner = install_runner();
        let targets = argv(&["boot_a"]);
        assert!(
            matches!(run_restore(&runner, None, &fixture.backup, &targets, RestoreMode::Dd, &confirmed(&fixture.backup, &targets), &mut Vec::new()), Err(RestoreError::Refused(text)) if text.contains("not a regular file"))
        );
        assert_eq!(runner.call_count(), 0);
    }

    #[test]
    fn dd_refuses_a_count_above_the_runner_limit_before_hashing() {
        let mut fixture = full_backup();
        let size = 4096 * 24577;
        fs::OpenOptions::new()
            .write(true)
            .open(fixture.dir.join("boot_a.img"))
            .unwrap()
            .set_len(size)
            .unwrap();
        fixture
            .backup
            .manifest
            .images
            .iter_mut()
            .find(|entry| entry.name == "boot_a")
            .unwrap()
            .size = size;
        let runner = install_runner();
        assert!(
            matches!(run_restore(&runner, None, &fixture.backup, &argv(&["boot_a"]), RestoreMode::Dd, &flags(false), &mut Vec::new()), Err(RestoreError::Refused(text)) if text.contains("4096-byte blocks"))
        );
        assert_eq!(runner.call_count(), 0);
    }

    #[test]
    fn dd_uses_each_slots_own_verified_size() {
        let mut fixture = full_backup();
        let bytes = vec![7u8; 4096];
        fs::write(fixture.dir.join("boot_b.img"), &bytes).unwrap();
        let entry = fixture
            .backup
            .manifest
            .images
            .iter_mut()
            .find(|entry| entry.name == "boot_b")
            .unwrap();
        entry.size = bytes.len() as u64;
        entry.sha256 = sha256::sha256_hex(&bytes);
        fs::remove_file(fixture.dir.join("manifest.json")).unwrap();
        validate::write_manifest(&fixture.dir, &fixture.backup.manifest).unwrap();
        fixture.backup =
            validate::verify_backup_dir(&fixture.dir, None, &argv(&["boot_a", "boot_b"]), false)
                .unwrap();
        for (target, count) in [("boot_a", 2), ("boot_b", 1)] {
            let runner = install_runner();
            let calls = dd_replies(&runner, &fixture, target, false, None);
            let targets = argv(&[target]);
            run_restore(
                &runner,
                None,
                &fixture.backup,
                &targets,
                RestoreMode::Dd,
                &confirmed(&fixture.backup, &targets),
                &mut Vec::new(),
            )
            .unwrap();
            assert_eq!(runner.calls(), calls);
            assert!(calls[4]
                .last()
                .unwrap()
                .ends_with(&format!("bs=4096 count={count}")));
        }
    }

    #[test]
    fn stderr_hash_cannot_authorize_a_write() {
        let fixture = full_backup();
        let runner = install_runner();
        let calls = dd_replies(&runner, &fixture, "boot_a", false, None);
        runner.on(
            &calls[3].iter().map(String::as_str).collect::<Vec<_>>(),
            MockReply::Out {
                status: 0,
                stdout: Vec::new(),
                stderr: fixture
                    .backup
                    .manifest
                    .image("boot_a")
                    .unwrap()
                    .sha256
                    .as_bytes()
                    .to_vec(),
            },
        );
        let targets = argv(&["boot_a"]);
        assert!(matches!(
            run_restore(
                &runner,
                None,
                &fixture.backup,
                &targets,
                RestoreMode::Dd,
                &confirmed(&fixture.backup, &targets),
                &mut Vec::new()
            ),
            Err(RestoreError::Mismatch { .. })
        ));
        assert_eq!(runner.calls(), calls[..4]);
    }

    #[test]
    fn command_text_preserves_argument_boundaries_and_redacts_selector() {
        assert_eq!(
            command_text(
                "adb",
                &argv(&[
                    "-s",
                    "FAKE-SERIAL-123",
                    "push",
                    "/tmp/backup's image.img",
                    "/data/local/tmp/opos-restore.img"
                ])
            ),
            "adb -s <SERIAL> push '/tmp/backup'\"'\"'s image.img' /data/local/tmp/opos-restore.img"
        );
    }

    #[test]
    fn restore_token_sorts_targets() {
        let targets = vec!["dtbo_b".into(), "boot_a".into()];
        assert_eq!(
            restore_token("0123456789abcdef", &targets),
            "RESTORE-boot_a+dtbo_b-0123456789ab"
        );
    }

    #[test]
    fn fastbootd_product_prefix_is_refused() {
        let fixture = full_backup();
        let targets = argv(&["boot_a"]);
        let runner = install_runner();
        fastboot_preflight(&runner);
        runner.on(
            &["fastboot", "getvar", "product"],
            reply("(bootloader) product: surfaceduo2\n"),
        );
        runner.on(&["fastboot", "flash", "boot_a"], reply(""));
        let result = run_restore(
            &runner,
            None,
            &fixture.backup,
            &targets,
            RestoreMode::Fastbootd,
            &confirmed(&fixture.backup, &targets),
            &mut Vec::new(),
        );
        assert!(matches!(result, Err(RestoreError::Refused(_))));
        assert!(!runner
            .calls()
            .iter()
            .any(|call| call.contains(&"flash".to_owned())));
    }

    #[test]
    fn fastbootd_is_userspace_prefix_is_refused() {
        let fixture = full_backup();
        let targets = argv(&["boot_a"]);
        let runner = install_runner();
        fastboot_preflight(&runner);
        runner.on(
            &["fastboot", "getvar", "is-userspace"],
            reply("(bootloader) is-userspace: yesno\n"),
        );
        runner.on(&["fastboot", "flash", "boot_a"], reply(""));
        let result = run_restore(
            &runner,
            None,
            &fixture.backup,
            &targets,
            RestoreMode::Fastbootd,
            &confirmed(&fixture.backup, &targets),
            &mut Vec::new(),
        );
        assert!(matches!(result, Err(RestoreError::Refused(_))));
        assert!(!runner
            .calls()
            .iter()
            .any(|call| call.contains(&"flash".to_owned())));
    }
}
