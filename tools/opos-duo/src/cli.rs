// SPDX-License-Identifier: GPL-3.0-or-later

//! Host CLI: OPOS Duo research section 2.5 (backup first) and section 2.4
//! (Microsoft recovery image). Recovery images are optional; verified backups
//! gate writes. Device access always requires an explicit execution request.

use crate::{
    backup::{self, BackupOptions, TransportKind},
    bootplan::{self, BootMode, BootRequest},
    manifest::CaptureMode,
    misc::{self, MiscState, RootMode, ZeroMiscFlags},
    partitions::{extended_backup_names, required_backup_names},
    restore::{self, RestoreFlags, RestoreMode},
    runner::{Output, Runner, StreamResult},
    stage, truth,
    validate::{self, Finding, VerifiedBackup},
};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    fmt, fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

const HELP: &str = "opos-duo: host-side Surface Duo backup and restore\n\
Usage: opos-duo COMMAND [OPTIONS]\n\
\n\
Commands:\n\
  help | --help | (no args)\n\
  backup --out DIR [--transport adb-su|fastboot-fetch] [--serial S] [--execute] [--allow-fastboot] [--extended] [--include-super] [--include-userdata] [--ram-boot] [--skip-space-check]\n\
  verify --dir DIR [--manifest FILE] [--extended] [--require-recovery]\n\
  attach-recovery --dir DIR --file recovery/<name> [--manifest FILE]\n\
  misc-check --dir DIR [--manifest FILE]\n\
  zero-misc --dir DIR [--manifest FILE] [--serial S] [--root-mode su|recovery] [--execute] [--allow-device-writes] [--confirm TOKEN]\n\
  bootloader-truth [--serial S] [--execute] [--allow-fastboot]\n\
  restore --dir DIR [--manifest FILE] [--serial S] --targets boot_a[,dtbo_a,...] --mode fastbootd|dd [--su] [--execute] [--allow-fastboot] [--allow-device-writes] [--confirm TOKEN]\n\
  plan-boot [--backup DIR] [--manifest FILE] --mode ram|fastbootd|dd --boot-image FILE [--dtbo-image FILE] [--rootfs-image FILE] [--image-dir DIR] [--flag TEXT]... [--userdata-size BYTES] [--ack-userdata-wipe] [--max-download-size BYTES] [--pin FILE] [--debug-shell-removed] [--restore-rehearsed] [--stock-ram-boot-proven]\n\
  stage [--dir DIR] [--manifest FILE] --pin FILE --boot-image FILE --rootfs-image FILE [--boot-record FILE] --userdata-size BYTES --ack-userdata-wipe --serial S [--execute] [--allow-device-writes] [--confirm TOKEN]\n\
\n\
Dry run is the default for every device command: without --execute there are no device calls.\n\
Backup reads only. Fastboot access also requires --allow-fastboot.\n\
Only zero-misc, restore and stage write to the device; execution requires --allow-device-writes and the matching --confirm token.\n\
Restore targets are limited to boot_a, boot_b, dtbo_a and dtbo_b; vbmeta restore is BLOCKED.\n\
plan-boot is always a plan, never executed; first-boot writes target boot_a and dtbo_a only.\n\
--backup is optional for --mode ram. Louis decided to skip the boot/dtbo dump copy until before a permanent install: stage and plan-boot --mode ram do not need the dumps; every persistent mode (fastbootd, dd) requires --backup DIR holding boot_a, boot_b, dtbo_a and dtbo_b dumps whose size and sha256 match the manifest.\n\
The passwordless USB root shell is accepted for the first RAM test boot only; persistent plan-boot modes require image sign-off that it is REMOVED (not disabled), then --debug-shell-removed.\n\
Persistent plan-boot modes also refuse the debug-shell boot image (known hash, --pin, or its boot record; no override) and need --stock-ram-boot-proven (a RAM boot of the stock boot image came up, no writes), hash-verified stock boot_a, boot_b, dtbo_a and dtbo_b in the backup, and --restore-rehearsed after the restore rehearsal and a separate yes from Louis.\n\
stage verifies boot.img and opos-rootfs.img (size and sha256) against the required --pin file and the boot record; its only device write is adb push of the rootfs to /data/rootfs.img from recovery, then an on-device size and sha256 check. It never reboots, never formats userdata and never runs fastboot boot. boot.img is for the RAM test boot only.\n\
The tool never reboots the device. For bootloader-truth, an operator handles rebooting after Louis's yes.\n\
Nothing in this tool unlocks or locks the bootloader.\n\
There is no unlock, lock, flash, erase, set-active or reboot subcommand.\n\
A Microsoft recovery image is optional: the verified backup is the gate.\n\
verify, attach-recovery and misc-check operate on host files; attach-recovery updates the manifest.\n\
Defaults: backup transport adb-su, capture mode live; zero-misc root mode recovery.\n\
The default manifest is DIR/manifest.json; an explicit --manifest FILE is used as supplied.\n\
plan-boot requires a known --max-download-size BYTES; omission leaves it unknown and refuses the plan.\n\
Serial selectors are redacted as <SERIAL> in output.\n";

struct CliError {
    code: i32,
    messages: Vec<String>,
}

impl CliError {
    fn usage(message: impl Into<String>) -> Self {
        Self {
            code: 2,
            messages: vec![message.into()],
        }
    }

    fn failure(error: impl fmt::Display) -> Self {
        Self {
            code: 1,
            messages: vec![error.to_string()],
        }
    }
}

struct Options<'a> {
    values: BTreeMap<&'a str, Vec<&'a str>>,
}

impl<'a> Options<'a> {
    fn parse(args: &'a [String], values: &str, switches: &str) -> Result<Self, CliError> {
        let mut parsed = Self {
            values: BTreeMap::new(),
        };
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            let flag = arg.as_str();
            let value = if values.split_whitespace().any(|known| known == flag) {
                let value = args
                    .next()
                    .filter(|value| {
                        !value.is_empty() && (flag == "--flag" || !value.starts_with("--"))
                    })
                    .ok_or_else(|| CliError::usage(format!("{flag} requires a value")))?;
                value.as_str()
            } else if switches.split_whitespace().any(|known| known == flag) {
                ""
            } else {
                // Do not echo unrecognized arguments: they may contain a selector.
                return Err(CliError::usage("unknown flag or unexpected argument"));
            };
            if flag != "--flag" && parsed.values.contains_key(flag) {
                return Err(CliError::usage(format!("{flag} may only be supplied once")));
            }
            parsed.values.entry(flag).or_default().push(value);
        }
        Ok(parsed)
    }

    fn get(&self, flag: &str) -> Option<&'a str> {
        self.values.get(flag).map(|values| values[0])
    }

    fn has(&self, flag: &str) -> bool {
        self.values.contains_key(flag)
    }

    fn required(&self, flag: &str) -> Result<&'a str, CliError> {
        self.get(flag)
            .ok_or_else(|| CliError::usage(format!("{flag} is required")))
    }

    fn number(&self, flag: &str) -> Result<Option<u64>, CliError> {
        self.get(flag)
            .map(|value| {
                if !value.bytes().all(|byte| byte.is_ascii_digit()) {
                    return Err(CliError::usage(format!(
                        "{flag} requires unsigned decimal bytes"
                    )));
                }
                value.parse().map_err(|_| {
                    CliError::usage(format!("{flag} requires unsigned decimal bytes within u64"))
                })
            })
            .transpose()
    }

    fn manifest(&self) -> Option<&Path> {
        self.get("--manifest").map(Path::new)
    }
}

fn verified(
    options: &Options<'_>,
    dir_flag: &str,
    misc_required: bool,
) -> Result<VerifiedBackup, CliError> {
    let dir = Path::new(options.required(dir_flag)?);
    let mut required = required_backup_names();
    if options.has("--extended") {
        required.extend(extended_backup_names());
    }
    validate::verify_backup_dir(
        dir,
        options.manifest(),
        &required,
        options.has("--require-recovery"),
    )
    .map_err(|report| CliError {
        code: 1,
        messages: report
            .errors()
            .into_iter()
            .map(|finding| match finding {
                Finding::MissingRequired { name } if misc_required && name == "misc" => {
                    "misc image missing from the backup".into()
                }
                Finding::HashMismatch { .. } => format!("HashMismatch: {}", finding.message()),
                _ => finding.message(),
            })
            .collect(),
    })
}

/// The RAM test boot only needs the four dump partitions, as `stage` does.
fn verified_dumps(options: &Options<'_>, dir_flag: &str) -> Result<VerifiedBackup, CliError> {
    let dir = Path::new(options.required(dir_flag)?);
    let mut required = bootplan::DUMP_GATE_PARTITIONS
        .iter()
        .map(|name| (*name).to_owned())
        .collect::<Vec<_>>();
    if options.has("--extended") {
        required.extend(extended_backup_names());
    }
    validate::verify_backup_dir(
        dir,
        options.manifest(),
        &required,
        options.has("--require-recovery"),
    )
    .map_err(|report| CliError {
        code: 1,
        messages: report.errors().into_iter().map(|f| f.message()).collect(),
    })
}

fn misc_state(backup: &VerifiedBackup) -> Result<MiscState, CliError> {
    let path = backup
        .misc_image
        .as_deref()
        .ok_or_else(|| CliError::failure("misc image missing from the backup"))?;
    misc::inspect_misc_file(path).map_err(CliError::failure)
}

fn state_name(state: &MiscState) -> &'static str {
    match state {
        MiscState::Clean => "Clean",
        MiscState::ParkingBrake => "ParkingBrake",
        MiscState::Poisoned { .. } => "Poisoned",
        MiscState::OtherPending { .. } => "OtherPending",
        MiscState::TooShort { .. } => "TooShort",
    }
}

const IMAGE_DIR_MAX_DEPTH: usize = 8;

fn collect_image_files(dir: &Path, depth: usize, files: &mut Vec<PathBuf>) -> Result<(), CliError> {
    for entry in fs::read_dir(dir).map_err(CliError::failure)? {
        let entry = entry.map_err(CliError::failure)?;
        let kind = entry.file_type().map_err(CliError::failure)?;
        if kind.is_file() || kind.is_symlink() {
            // A symlink is listed by name only so a `vbmeta*` link is still refused; it is never followed.
            files.push(entry.path());
        } else if kind.is_dir() {
            files.push(entry.path());
            if depth >= IMAGE_DIR_MAX_DEPTH {
                return Err(CliError::failure(
                    "--image-dir is nested deeper than 8 directories",
                ));
            }
            collect_image_files(&entry.path(), depth + 1, files)?;
        }
    }
    Ok(())
}

/// Every regular file under --image-dir, recursively (a kernel package can ship
/// `boot/vbmeta.img-<version>`), sorted for a deterministic plan.
fn image_files(dir: Option<&str>) -> Result<Vec<PathBuf>, CliError> {
    let mut files = Vec::new();
    if let Some(dir) = dir {
        // A trailing `/` or `/.` makes lstat follow a symlink; `components` drops both.
        let bare: PathBuf = Path::new(dir).components().collect();
        if !fs::symlink_metadata(if bare.as_os_str().is_empty() {
            Path::new(dir)
        } else {
            &bare
        })
        .map_err(CliError::failure)?
        .is_dir()
        {
            return Err(CliError::failure("--image-dir must be a regular directory"));
        }
        collect_image_files(Path::new(dir), 0, &mut files)?;
        files.sort();
    }
    Ok(files)
}

fn read_pin(path: &str) -> Result<stage::Pin, CliError> {
    let text = fs::read_to_string(path)
        .map_err(|error| CliError::failure(format!("cannot read --pin file: {error}")))?;
    stage::parse_pin(&text)
        .map_err(|error| CliError::failure(format!("invalid --pin file: {error}")))
}

fn dispatch(
    args: &[String],
    read_runner: &dyn Runner,
    write_runner: &dyn Runner,
    out: &mut Vec<u8>,
) -> Result<i32, CliError> {
    let command = args.first().map(String::as_str).unwrap_or("help");
    let tail = args.get(1..).unwrap_or_default();
    let (values, switches) = match command {
        "help" | "--help" => ("", ""),
        "backup" => (
            "--out --transport --serial",
            "--execute --allow-fastboot --extended --include-super --include-userdata --ram-boot --skip-space-check",
        ),
        "verify" => ("--dir --manifest", "--extended --require-recovery"),
        "attach-recovery" => ("--dir --file --manifest", ""),
        "misc-check" => ("--dir --manifest", ""),
        "zero-misc" => (
            "--dir --manifest --serial --root-mode --confirm",
            "--execute --allow-device-writes",
        ),
        "bootloader-truth" => ("--serial", "--execute --allow-fastboot"),
        "restore" => (
            "--dir --manifest --serial --targets --mode --confirm",
            "--su --execute --allow-fastboot --allow-device-writes",
        ),
        "plan-boot" => (
            "--backup --manifest --mode --boot-image --dtbo-image --rootfs-image --image-dir --flag --userdata-size --max-download-size --pin",
            "--ack-userdata-wipe --debug-shell-removed --restore-rehearsed --stock-ram-boot-proven",
        ),
        "stage" => (
            "--dir --manifest --pin --boot-image --rootfs-image --boot-record --userdata-size --serial --confirm",
            "--ack-userdata-wipe --execute --allow-device-writes",
        ),
        _ => return Err(CliError::usage("unknown subcommand")),
    };
    let options = Options::parse(tail, values, switches)?;
    let serial = options.get("--serial");
    if serial.is_some_and(|value| {
        value.len() > 64
            || !value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"._:-".contains(&byte))
    }) {
        return Err(CliError::usage("invalid --serial selector"));
    }
    match command {
        "help" | "--help" => out.extend_from_slice(HELP.as_bytes()),
        "backup" => {
            let opts = BackupOptions {
                out_dir: options.required("--out")?.into(),
                serial: serial.map(str::to_owned),
                transport: match options.get("--transport").unwrap_or("adb-su") {
                    "adb-su" => TransportKind::AdbSu,
                    "fastboot-fetch" => TransportKind::FastbootFetch,
                    _ => {
                        return Err(CliError::usage(
                            "--transport must be adb-su or fastboot-fetch",
                        ))
                    }
                },
                execute: options.has("--execute"),
                allow_fastboot: options.has("--allow-fastboot"),
                include_extended: options.has("--extended"),
                include_super: options.has("--include-super"),
                include_userdata: options.has("--include-userdata"),
                declared_mode: if options.has("--ram-boot") {
                    CaptureMode::RamBoot
                } else {
                    CaptureMode::Live
                },
                skip_space_check: options.has("--skip-space-check"),
            };
            backup::run_backup(read_runner, &opts, out).map_err(CliError::failure)?;
        }
        "verify" => {
            let backup = verified(&options, "--dir", false)?;
            writeln!(
                out,
                "VERIFIED: {} images, manifest sha256 {}",
                backup.image_count, backup.manifest_sha256
            )
            .map_err(CliError::failure)?;
            for warning in backup.warnings {
                writeln!(out, "WARNING: {}", warning.message()).map_err(CliError::failure)?;
            }
            writeln!(out, "RECOVERY IMAGE: {}", if backup.recovery_image_present {
                "present"
            } else {
                "not attached (optional: the verified backup is the gate, a Microsoft recovery image is not required)"
            }).map_err(CliError::failure)?;
        }
        "attach-recovery" => {
            let hash = validate::attach_recovery(
                Path::new(options.required("--dir")?),
                options.manifest(),
                options.required("--file")?,
            )
            .map_err(CliError::failure)?;
            writeln!(out, "RECOVERY IMAGE: attached, manifest sha256 {hash}")
                .map_err(CliError::failure)?;
        }
        "misc-check" => {
            let backup = verified(&options, "--dir", true)?;
            let state = misc_state(&backup)?;
            writeln!(out, "MISC: {}: {}", state_name(&state), state.describe())
                .map_err(CliError::failure)?;
            return Ok(i32::from(!matches!(
                state,
                MiscState::Clean | MiscState::ParkingBrake
            )));
        }
        "zero-misc" => {
            let flags = ZeroMiscFlags {
                root_mode: match options.get("--root-mode").unwrap_or("recovery") {
                    "su" => RootMode::Su,
                    "recovery" => RootMode::RecoveryShell,
                    _ => return Err(CliError::usage("--root-mode must be su or recovery")),
                },
                execute: options.has("--execute"),
                allow_device_writes: options.has("--allow-device-writes"),
                confirmation: options.get("--confirm").map(str::to_owned),
            };
            let backup = verified(&options, "--dir", true)?;
            if flags.execute {
                if !flags.allow_device_writes {
                    return Err(CliError::failure(misc::MiscError::NotConfirmed(
                        "Device writes are not enabled for zero-misc.".into(),
                    )));
                }
                if flags.confirmation.as_deref()
                    != Some(misc::zero_misc_token(&backup.manifest_sha256).as_str())
                {
                    return Err(CliError::failure(misc::MiscError::NotConfirmed(
                        "The zero-misc confirmation token does not match the verified backup manifest.".into(),
                    )));
                }
                misc::zero_misc(write_runner, serial, &backup, &flags, out)
                    .map_err(CliError::failure)?;
            } else {
                // zero_misc itself reads live misc even in dry run; stay host-only here.
                let state = misc_state(&backup)?;
                writeln!(out, "backed-up misc: {}", state.describe()).map_err(CliError::failure)?;
                writeln!(out, "DRY RUN: live misc was not inspected; zeroing is conditional on a poisoned live BCB.").map_err(CliError::failure)?;
                let selector = if serial.is_some() { " -s <SERIAL>" } else { "" };
                let root = if flags.root_mode == RootMode::Su {
                    " su -c"
                } else {
                    ""
                };
                writeln!(out, "PLAN: adb{selector} shell{root} 'dd if=/dev/zero of=/dev/block/by-name/misc bs=2048 count=1'").map_err(CliError::failure)?;
                writeln!(
                    out,
                    "PLAN: verify root, write once, then re-read 2048 bytes; never retry."
                )
                .map_err(CliError::failure)?;
                writeln!(
                    out,
                    "dry run: confirmation token: {}",
                    misc::zero_misc_token(&backup.manifest_sha256)
                )
                .map_err(CliError::failure)?;
                writeln!(
                    out,
                    "NOT EXECUTED: requires --execute --allow-device-writes --confirm TOKEN"
                )
                .map_err(CliError::failure)?;
            }
        }
        "bootloader-truth" => {
            let report = truth::run_truth(
                read_runner,
                serial,
                options.has("--execute"),
                options.has("--allow-fastboot"),
                out,
            )
            .map_err(|error| {
                // Failed discovery embeds a listing, including unselected identifiers.
                let prefix = "fastboot devices must list exactly one device:";
                let prefix = serial.map_or_else(
                    || prefix.to_owned(),
                    |serial| prefix.replace(serial, "<SERIAL>"),
                );
                if error.starts_with(&prefix) {
                    CliError::failure("fastboot devices must list exactly one device")
                } else {
                    CliError::failure(error)
                }
            })?;
            write!(out, "{}", report.render()).map_err(CliError::failure)?;
        }
        "restore" => {
            let targets = options
                .required("--targets")?
                .split(',')
                .map(str::to_owned)
                .collect::<Vec<_>>();
            let mode = match options.required("--mode")? {
                "fastbootd" => RestoreMode::Fastbootd,
                "dd" => RestoreMode::Dd,
                _ => return Err(CliError::usage("--mode must be fastbootd or dd")),
            };
            let flags = RestoreFlags {
                execute: options.has("--execute"),
                allow_fastboot: options.has("--allow-fastboot"),
                allow_device_writes: options.has("--allow-device-writes"),
                use_su: options.has("--su"),
                confirmation: options.get("--confirm").map(str::to_owned),
            };
            let backup = verified(&options, "--dir", false)?;
            restore::run_restore(write_runner, serial, &backup, &targets, mode, &flags, out)
                .map_err(CliError::failure)?;
        }
        "plan-boot" => {
            let mode = match options.required("--mode")? {
                "ram" => BootMode::RamBoot,
                "fastbootd" => BootMode::WriteFastbootd,
                "dd" => BootMode::WriteDd,
                _ => return Err(CliError::usage("--mode must be ram, fastbootd or dd")),
            };
            let userdata_size = options.number("--userdata-size")?;
            let max_download_size = options.number("--max-download-size")?.unwrap_or(0);
            let mut debug_shell_boot_shas = Vec::new();
            if let Some(pin_path) = options.get("--pin") {
                let pin = read_pin(pin_path)?;
                if pin.boot_debug_shell == "present" {
                    debug_shell_boot_shas.push(pin.boot_sha256);
                }
            }
            let request = BootRequest {
                mode,
                boot_image: options.required("--boot-image")?.into(),
                dtbo_image: options.get("--dtbo-image").map(PathBuf::from),
                rootfs_image: options.get("--rootfs-image").map(PathBuf::from),
                extra_files: image_files(options.get("--image-dir"))?,
                flags: options
                    .values
                    .get("--flag")
                    .into_iter()
                    .flatten()
                    .map(|value| (*value).to_owned())
                    .collect(),
                userdata_wipe_ack: options.has("--ack-userdata-wipe"),
                debug_shell_removed: options.has("--debug-shell-removed"),
                restore_rehearsed: options.has("--restore-rehearsed"),
                stock_ram_boot_proven: options.has("--stock-ram-boot-proven"),
                debug_shell_boot_shas,
                userdata_size,
                max_download_size,
            };
            let backup = match mode {
                BootMode::RamBoot => {
                    if options.has("--backup") {
                        Some(verified_dumps(&options, "--backup").map_err(|mut error| {
                            error.messages.insert(
                                0,
                                "--backup did not verify as a backup with the four dumps; stopping (omit --backup to plan the RAM test boot without one)".to_owned(),
                            );
                            error
                        })?)
                    } else {
                        None
                    }
                }
                BootMode::WriteFastbootd | BootMode::WriteDd => {
                    if !options.has("--backup") {
                        return Err(CliError::failure(
                            "persistent plan-boot modes need --backup DIR holding the boot_a, boot_b, dtbo_a and dtbo_b dumps (take the read-only dumps first)",
                        ));
                    }
                    Some(verified(&options, "--backup", false)?)
                }
            };
            let plan = bootplan::plan_boot(&request, backup.as_ref());
            writeln!(out, "{}", bootplan::render_plan(&plan)).map_err(CliError::failure)?;
            return Ok(i32::from(!plan.ok()));
        }
        "stage" => {
            let pin = read_pin(options.required("--pin")?)?;
            let request = stage::StageRequest {
                pin,
                boot_image: options.required("--boot-image")?.into(),
                rootfs_image: options.required("--rootfs-image")?.into(),
                boot_record: options.get("--boot-record").map(PathBuf::from),
                userdata_size: options
                    .number("--userdata-size")?
                    .ok_or_else(|| CliError::usage("--userdata-size is required"))?,
                ack_userdata_wipe: options.has("--ack-userdata-wipe"),
                execute: options.has("--execute"),
                allow_device_writes: options.has("--allow-device-writes"),
                confirmation: options.get("--confirm").map(str::to_owned),
                serial: serial.map(str::to_owned),
                expected_serial: std::env::var(stage::EXPECTED_SERIAL_ENV).ok(),
            };
            let names = bootplan::DUMP_GATE_PARTITIONS
                .iter()
                .map(|name| (*name).to_owned())
                .collect::<Vec<_>>();
            let backup = if let Some(dir) = options.get("--dir") {
                match validate::verify_backup_dir(Path::new(dir), options.manifest(), &names, false)
                {
                    Ok(backup) => Some(backup),
                    Err(_) => {
                        writeln!(
                            out,
                            "NOTE --dir did not verify as a backup with the four dumps; continuing without it (not required for the RAM test boot)"
                        )
                        .map_err(CliError::failure)?;
                        None
                    }
                }
            } else {
                None
            };
            stage::stage(write_runner, serial, backup.as_ref(), &request, out)
                .map_err(CliError::failure)?;
        }
        _ => unreachable!(),
    }
    Ok(0)
}

// Retain discovery selectors only in memory for redaction; forward calls unchanged.
struct PrivateRunner<'a> {
    inner: &'a dyn Runner,
    serials: &'a RefCell<Vec<String>>,
}

impl Runner for PrivateRunner<'_> {
    fn run(&self, program: &str, args: &[String]) -> io::Result<Output> {
        let output = self.inner.run(program, args)?;
        let offset = if args.first().is_some_and(|arg| arg == "-s") {
            2
        } else {
            0
        };
        if matches!(program, "adb" | "fastboot")
            && args.len() == offset + 1
            && args[offset] == "devices"
        {
            let mut serials = self.serials.borrow_mut();
            // Device rows are on stdout; stderr only carries free-text diagnostics.
            for bytes in [&output.stdout] {
                for line in String::from_utf8_lossy(bytes).lines() {
                    let mut fields = line.split_whitespace();
                    if let (Some(serial), Some(state)) = (fields.next(), fields.next()) {
                        // Free-text diagnostics (`no device`, `error: no devices/emulators
                        // found`, `adb: device offline`) are not device rows.
                        let diagnostic = serial == "no" || serial.ends_with(':');
                        let state_ok = match state {
                            "fastboot" | "device" | "recovery" | "offline" | "unauthorized" => true,
                            "no" => fields.next() == Some("permissions"),
                            _ => false,
                        };
                        if !diagnostic && state_ok && !serials.iter().any(|known| known == serial) {
                            serials.push(serial.to_owned());
                        }
                    }
                }
            }
        }
        Ok(output)
    }

    fn stream(
        &self,
        program: &str,
        args: &[String],
        sink: &mut dyn Write,
    ) -> io::Result<StreamResult> {
        self.inner.stream(program, args, sink)
    }
}

fn redact(bytes: &[u8], serials: &[String]) -> String {
    let mut text = String::from_utf8_lossy(bytes).into_owned();
    if serials.is_empty() {
        return text;
    }
    // Some module loggers also redact their own already-rendered placeholders.
    for serial in serials {
        let expanded = "<SERIAL>".replace(serial, "<SERIAL>");
        if expanded != "<SERIAL>" {
            while text.contains(&expanded) {
                text = text.replace(&expanded, "<SERIAL>");
            }
        }
    }
    let mut remaining = text.as_str();
    let mut output = String::with_capacity(text.len());
    while !remaining.is_empty() {
        // Preserve module placeholders; replace overlapping selectors in one pass.
        if let Some(rest) = remaining.strip_prefix("<SERIAL>") {
            output.push_str("<SERIAL>");
            remaining = rest;
        } else if let Some(serial) = serials
            .iter()
            .filter(|serial| remaining.starts_with(serial.as_str()))
            .max_by_key(|serial| serial.len())
        {
            output.push_str("<SERIAL>");
            remaining = &remaining[serial.len()..];
        } else {
            let ch = remaining.chars().next().expect("nonempty output");
            output.push(ch);
            remaining = &remaining[ch.len_utf8()..];
        }
    }
    output
}

/// Run with a shared runner; callers can supply a MockRunner for host-only tests.
pub fn run(args: &[String], runner: &dyn Runner, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    run_with(args, runner, runner, out, err)
}

/// Dispatch with separate read and write runners. Without --execute neither runs.
pub fn run_with(
    args: &[String],
    read_runner: &dyn Runner,
    write_runner: &dyn Runner,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    let serials = RefCell::new(
        args.windows(2)
            .filter(|pair| {
                pair[0] == "--serial" && !pair[1].is_empty() && !pair[1].starts_with("--")
            })
            .map(|pair| pair[1].clone())
            .collect::<Vec<_>>(),
    );
    let read = PrivateRunner {
        inner: read_runner,
        serials: &serials,
    };
    let write = PrivateRunner {
        inner: write_runner,
        serials: &serials,
    };
    let mut output = Vec::new();
    let mut errors = Vec::new();
    let code = match dispatch(args, &read, &write, &mut output) {
        Ok(code) => code,
        Err(error) => {
            for message in error.messages {
                let _ = writeln!(errors, "ERROR: {message}");
            }
            if error.code == 2 {
                errors.extend_from_slice(HELP.as_bytes());
            }
            error.code
        }
    };
    let serials = serials.borrow();
    let output_result = out.write_all(redact(&output, &serials).as_bytes());
    let error_result = err.write_all(redact(&errors, &serials).as_bytes());
    if output_result.is_err() || error_result.is_err() {
        1
    } else {
        code
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        manifest::{ImageEntry, Manifest, Transport},
        runner::{MockReply, MockRunner, WritePolicy},
        sha256,
    };
    use std::{
        io,
        sync::atomic::{AtomicUsize, Ordering},
        time::{SystemTime, UNIX_EPOCH},
    };

    static TEMP_SEQUENCE: AtomicUsize = AtomicUsize::new(0);
    const FAKE_SERIAL: &str = "FAKE-SERIAL-123";

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("opos-duo-cli-{stamp}-{sequence}"));
            fs::create_dir(&path).unwrap();
            Self(fs::canonicalize(path).unwrap())
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    struct Fixture {
        root: TempDir,
        dir: PathBuf,
    }

    impl Fixture {
        fn new(misc_bytes: Option<&[u8]>, extended: bool) -> Self {
            let root = TempDir::new();
            let dir = root.0.join("backup");
            fs::create_dir(&dir).unwrap();
            let mut names = required_backup_names();
            if extended {
                names.extend(extended_backup_names());
            }
            let mut images = Vec::new();
            for name in names {
                let bytes = if name == "misc" {
                    let Some(bytes) = misc_bytes else { continue };
                    bytes.to_vec()
                } else {
                    vec![0x5a; 4096]
                };
                let file = format!("{name}.img");
                fs::write(dir.join(&file), &bytes).unwrap();
                images.push(ImageEntry {
                    name,
                    file,
                    size: bytes.len() as u64,
                    sha256: sha256::sha256_hex(&bytes),
                    captured_utc: "2024-01-01T00:00:00Z".into(),
                    mode: CaptureMode::RamBoot,
                });
            }
            validate::write_manifest(
                &dir,
                &Manifest {
                    created_utc: "2024-01-01T00:00:00Z".into(),
                    android_build: "<BUILD>".into(),
                    bootloader: "<BOOTLOADER>".into(),
                    active_slot: "a".into(),
                    mode: CaptureMode::RamBoot,
                    transport: Transport::Ingest,
                    images,
                    extra_files: Vec::new(),
                    recovery_image: None,
                },
            )
            .unwrap();
            Self { root, dir }
        }

        fn clean() -> Self {
            Self::new(Some(&vec![0; misc::BCB_LEN]), false)
        }

        fn path(&self) -> &str {
            self.dir.to_str().unwrap()
        }

        fn verified(&self) -> VerifiedBackup {
            validate::verify_backup_dir(&self.dir, None, &required_backup_names(), false).unwrap()
        }

        fn image(&self, name: &str) -> PathBuf {
            let path = self.root.0.join(name);
            fs::write(&path, vec![0x33; 4096]).unwrap();
            path
        }

        fn recovery(&self) {
            fs::create_dir(self.dir.join("recovery")).unwrap();
            fs::write(self.dir.join("recovery/image.zip"), b"synthetic recovery").unwrap();
        }

        fn plan_args(&self, mode: &str, boot: &Path) -> Vec<String> {
            strings(&[
                "plan-boot",
                "--backup",
                self.path(),
                "--mode",
                mode,
                "--boot-image",
                boot.to_str().unwrap(),
                "--max-download-size",
                "8192",
            ])
        }
    }

    struct ResultText {
        code: i32,
        out: String,
        err: String,
    }

    fn strings(args: &[&str]) -> Vec<String> {
        args.iter().map(|arg| (*arg).to_owned()).collect()
    }

    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// Run the CLI with the fake expected serial set in the environment (serialised across tests).
    fn invoke_stage(args: &[String], read: &MockRunner, write: &MockRunner) -> ResultText {
        let _guard = ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let previous = std::env::var(stage::EXPECTED_SERIAL_ENV).ok();
        // SAFETY: every stage test that touches this variable holds ENV_LOCK.
        unsafe { std::env::set_var(stage::EXPECTED_SERIAL_ENV, FAKE_SERIAL) };
        let result = invoke(args, read, write);
        unsafe {
            match previous {
                Some(value) => std::env::set_var(stage::EXPECTED_SERIAL_ENV, value),
                None => std::env::remove_var(stage::EXPECTED_SERIAL_ENV),
            }
        }
        result
    }

    fn invoke(args: &[String], read: &MockRunner, write: &MockRunner) -> ResultText {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_with(args, read, write, &mut out, &mut err);
        ResultText {
            code,
            out: String::from_utf8(out).unwrap(),
            err: String::from_utf8(err).unwrap(),
        }
    }

    fn no_calls(args: &[String], expected: i32) -> ResultText {
        no_calls_with(args, expected, false)
    }

    fn no_calls_stage(args: &[String], expected: i32) -> ResultText {
        no_calls_with(args, expected, true)
    }

    fn no_calls_with(args: &[String], expected: i32, stage: bool) -> ResultText {
        let read = MockRunner::new();
        let write = install_runner();
        let result = if stage {
            invoke_stage(args, &read, &write)
        } else {
            invoke(args, &read, &write)
        };
        assert_eq!(
            result.code, expected,
            "stdout: {}\nstderr: {}",
            result.out, result.err
        );
        assert_eq!(read.call_count(), 0, "read runner was called");
        assert_eq!(write.call_count(), 0, "write runner was called");
        result
    }

    fn install_runner() -> MockRunner {
        MockRunner::new_install(WritePolicy {
            allow_persistent_boot_flash: false,
            allow_rollback_restore: true,
            allow_rootfs_push: true,
        })
    }

    fn reply(bytes: &[u8]) -> MockReply {
        MockReply::Out {
            status: 0,
            stdout: bytes.to_vec(),
            stderr: Vec::new(),
        }
    }

    fn poisoned() -> Vec<u8> {
        let mut bytes = vec![0; misc::BCB_LEN];
        bytes[..13].copy_from_slice(b"boot-recovery");
        let recovery = b"recovery\n--wipe_data\n";
        bytes[64..64 + recovery.len()].copy_from_slice(recovery);
        bytes
    }

    #[test]
    fn help_aliases_print_identical_usage_without_runner_calls() {
        for args in [strings(&[]), strings(&["help"]), strings(&["--help"])] {
            let result = no_calls(&args, 0);
            assert_eq!(result.out, HELP);
            assert!(result.err.is_empty());
        }
    }

    #[test]
    fn every_subcommand_without_execute_leaves_both_runners_unused() {
        let fixture = Fixture::clean();
        fixture.recovery();
        let boot = fixture.image("opos-boot.img");
        let output = fixture.root.0.join("new-backup");
        let mut commands = vec![
            strings(&["help"]),
            strings(&["backup", "--out", output.to_str().unwrap()]),
            strings(&["verify", "--dir", fixture.path()]),
            strings(&[
                "attach-recovery",
                "--dir",
                fixture.path(),
                "--file",
                "recovery/image.zip",
            ]),
            strings(&["misc-check", "--dir", fixture.path()]),
            strings(&["zero-misc", "--dir", fixture.path()]),
            strings(&["bootloader-truth", "--allow-fastboot"]),
            strings(&[
                "restore",
                "--dir",
                fixture.path(),
                "--targets",
                "boot_a,dtbo_a",
                "--mode",
                "dd",
            ]),
        ];
        commands.push(fixture.plan_args("ram", &boot));
        for args in commands {
            no_calls(&args, 0);
        }
        assert!(!output.exists());
    }

    #[test]
    fn verify_reports_images_hash_warnings_and_optional_recovery() {
        let fixture = Fixture::clean();
        fs::write(fixture.dir.join("unlisted.txt"), b"host note").unwrap();
        let result = no_calls(&strings(&["verify", "--dir", fixture.path()]), 0);
        let backup = fixture.verified();
        assert!(result.out.contains(&format!(
            "VERIFIED: {} images, manifest sha256 {}",
            required_backup_names().len(),
            backup.manifest_sha256
        )));
        assert!(result
            .out
            .contains("WARNING: File unlisted.txt is not listed in the manifest."));
        assert!(result.out.contains("RECOVERY IMAGE: not attached (optional: the verified backup is the gate, a Microsoft recovery image is not required)"));
    }

    #[test]
    fn verify_detects_corrupted_bytes_and_reports_every_error() {
        let fixture = Fixture::clean();
        for name in ["boot_a", "dtbo_a"] {
            let path = fixture.dir.join(format!("{name}.img"));
            let mut bytes = fs::read(&path).unwrap();
            bytes[0] ^= 1;
            fs::write(path, bytes).unwrap();
        }
        let result = no_calls(&strings(&["verify", "--dir", fixture.path()]), 1);
        assert!(result.out.is_empty());
        assert_eq!(result.err.matches("ERROR: HashMismatch:").count(), 2);
        assert!(result.err.contains("Partition boot_a hash differs"));
        assert!(result.err.contains("Partition dtbo_a hash differs"));
    }

    #[test]
    fn verify_extended_requires_and_accepts_extended_images() {
        let basic = Fixture::clean();
        let result = no_calls(
            &strings(&["verify", "--dir", basic.path(), "--extended"]),
            1,
        );
        assert!(result.err.contains("Required partition xbl_a is missing"));
        let extended = Fixture::new(Some(&vec![0; misc::BCB_LEN]), true);
        no_calls(
            &strings(&["verify", "--dir", extended.path(), "--extended"]),
            0,
        );
    }

    #[test]
    fn attaching_recovery_changes_manifest_and_satisfies_opt_in_requirement() {
        let fixture = Fixture::clean();
        fixture.recovery();
        let before = fs::read(fixture.dir.join("manifest.json")).unwrap();
        no_calls(
            &strings(&["verify", "--dir", fixture.path(), "--require-recovery"]),
            1,
        );
        let attached = no_calls(
            &strings(&[
                "attach-recovery",
                "--dir",
                fixture.path(),
                "--file",
                "recovery/image.zip",
            ]),
            0,
        );
        let after = fs::read(fixture.dir.join("manifest.json")).unwrap();
        assert_ne!(before, after);
        assert_eq!(
            fs::read(fixture.dir.join("manifest.prev-1.json")).unwrap(),
            before
        );
        assert!(attached.out.contains(&sha256::sha256_hex(&after)));
        let verified = no_calls(
            &strings(&["verify", "--dir", fixture.path(), "--require-recovery"]),
            0,
        );
        assert!(verified.out.contains("RECOVERY IMAGE: present"));
    }

    #[test]
    fn explicit_manifest_is_used_as_supplied_for_all_backup_consumers() {
        let fixture = Fixture::clean();
        fixture.recovery();
        let manifest = fixture.root.0.join("alternate.json");
        fs::rename(fixture.dir.join("manifest.json"), &manifest).unwrap();
        let boot = fixture.image("opos-boot.img");
        let mut commands = vec![
            strings(&["verify", "--dir", fixture.path()]),
            strings(&["misc-check", "--dir", fixture.path()]),
            strings(&["zero-misc", "--dir", fixture.path()]),
            strings(&[
                "restore",
                "--dir",
                fixture.path(),
                "--targets",
                "boot_a",
                "--mode",
                "dd",
            ]),
            fixture.plan_args("ram", &boot),
            strings(&[
                "attach-recovery",
                "--dir",
                fixture.path(),
                "--file",
                "recovery/image.zip",
            ]),
        ];
        for args in &mut commands {
            args.extend(strings(&["--manifest", manifest.to_str().unwrap()]));
            no_calls(args, 0);
        }
        assert!(!fixture.dir.join("manifest.json").exists());
    }

    #[test]
    fn attach_recovery_refuses_unsafe_or_missing_files_without_calls() {
        let fixture = Fixture::clean();
        for file in ["../outside.img", "boot_a.img", "recovery/missing.img"] {
            no_calls(
                &strings(&["attach-recovery", "--dir", fixture.path(), "--file", file]),
                1,
            );
        }
    }

    #[test]
    fn backup_dry_run_maps_options_and_redacts_serial() {
        let temp = TempDir::new();
        let out_dir = temp.0.join("new-backup");
        let result = no_calls(
            &strings(&[
                "backup",
                "--out",
                out_dir.to_str().unwrap(),
                "--serial",
                FAKE_SERIAL,
                "--extended",
                "--include-super",
                "--include-userdata",
                "--ram-boot",
                "--skip-space-check",
            ]),
            0,
        );
        assert!(result.out.contains("DRY RUN"));
        assert!(result.out.contains("xbl_a"));
        assert!(result.out.contains("super"));
        assert!(result.out.contains("userdata"));
        assert!(result.out.contains("-s <SERIAL>"));
        assert!(!result.out.contains(FAKE_SERIAL));
        assert!(!result.out.contains("blocked until"));
        assert!(!out_dir.exists());
        no_calls(
            &strings(&[
                "backup",
                "--out",
                out_dir.to_str().unwrap(),
                "--transport",
                "fastboot-fetch",
            ]),
            1,
        );
        let fastboot = no_calls(
            &strings(&[
                "backup",
                "--out",
                out_dir.to_str().unwrap(),
                "--transport",
                "fastboot-fetch",
                "--allow-fastboot",
            ]),
            0,
        );
        assert!(fastboot.out.contains("fastboot fetch"));
    }

    #[test]
    fn misc_check_reports_each_state_and_missing_misc() {
        let mut parking = vec![0; misc::BCB_LEN];
        parking[..19].copy_from_slice(b"bootonce-bootloader");
        let mut pending = vec![0; misc::BCB_LEN];
        pending[..7].copy_from_slice(b"pending");
        let cases = [
            (vec![0; misc::BCB_LEN], "Clean", 0),
            (parking, "ParkingBrake", 0),
            (poisoned(), "Poisoned", 1),
            (pending, "OtherPending", 1),
            (vec![0; 8], "TooShort", 1),
        ];
        for (bytes, state, code) in cases {
            let fixture = Fixture::new(Some(&bytes), false);
            let result = no_calls(&strings(&["misc-check", "--dir", fixture.path()]), code);
            assert!(result.out.starts_with(&format!("MISC: {state}: ")));
        }
        let missing = Fixture::new(None, false);
        let result = no_calls(&strings(&["misc-check", "--dir", missing.path()]), 1);
        assert!(result.err.contains("misc image missing from the backup"));
    }

    #[test]
    fn zero_misc_dry_run_needs_misc_but_not_recovery_or_write_approval() {
        let fixture = Fixture::new(Some(&poisoned()), false);
        assert!(!fixture.verified().recovery_image_present);
        for mode in [None, Some("recovery"), Some("su")] {
            let mut args = strings(&[
                "zero-misc",
                "--dir",
                fixture.path(),
                "--serial",
                FAKE_SERIAL,
            ]);
            if let Some(mode) = mode {
                args.extend(strings(&["--root-mode", mode]));
            }
            let result = no_calls(&args, 0);
            assert!(result.out.contains("NOT EXECUTED"));
            assert!(result.out.contains("bs=2048 count=1"));
            assert!(result
                .out
                .contains(&misc::zero_misc_token(&fixture.verified().manifest_sha256)));
            assert!(result.out.contains("-s <SERIAL>"));
            assert_eq!(result.out.contains("shell su -c"), mode == Some("su"));
            assert!(!result.out.contains(FAKE_SERIAL));
        }
        let missing = Fixture::new(None, false);
        no_calls(&strings(&["zero-misc", "--dir", missing.path()]), 1);
    }

    #[test]
    fn bootloader_truth_requires_fastboot_approval_even_for_dry_run() {
        no_calls(&strings(&["bootloader-truth"]), 1);
        let result = no_calls(
            &strings(&[
                "bootloader-truth",
                "--allow-fastboot",
                "--serial",
                FAKE_SERIAL,
            ]),
            0,
        );
        assert!(result.out.contains("LOCK STATE: UNKNOWN (dry run)"));
        assert!(result.out.contains("fastboot -s <SERIAL>"));
        assert!(!result.out.contains(FAKE_SERIAL));
    }

    #[test]
    fn restore_blocks_all_forbidden_targets_before_runner_calls() {
        let fixture = Fixture::clean();
        for target in ["vbmeta_a", "vbmeta_system_b", "xbl_config_b"] {
            let result = no_calls(
                &strings(&[
                    "restore",
                    "--dir",
                    fixture.path(),
                    "--targets",
                    target,
                    "--mode",
                    "dd",
                ]),
                1,
            );
            if target.starts_with("vbmeta") {
                assert!(result.err.contains("BLOCKED"));
            }
        }
    }

    #[test]
    fn restore_dry_runs_both_modes_and_redacts_commands() {
        let fixture = Fixture::clean();
        for mode in ["dd", "fastbootd"] {
            let result = no_calls(
                &strings(&[
                    "restore",
                    "--dir",
                    fixture.path(),
                    "--targets",
                    "boot_a,dtbo_a,boot_b,dtbo_b",
                    "--mode",
                    mode,
                    "--allow-fastboot",
                    "--su",
                    "--serial",
                    FAKE_SERIAL,
                ]),
                0,
            );
            assert!(result.out.contains("<SERIAL>"));
            assert!(!result.out.contains(FAKE_SERIAL));
            assert!(result.out.contains("RESTORE-"));
        }
        no_calls(
            &strings(&[
                "restore",
                "--dir",
                fixture.path(),
                "--targets",
                "boot_a",
                "--mode",
                "fastbootd",
            ]),
            1,
        );
    }

    #[test]
    fn restore_rejects_empty_duplicate_and_unrecognized_targets() {
        let fixture = Fixture::clean();
        for targets in ["boot_a,", ",boot_a", "boot_a,boot_a", "userdata"] {
            no_calls(
                &strings(&[
                    "restore",
                    "--dir",
                    fixture.path(),
                    "--targets",
                    targets,
                    "--mode",
                    "dd",
                ]),
                1,
            );
        }
    }

    #[test]
    fn plan_boot_succeeds_in_all_modes_without_b_slot_write_targets() {
        let fixture = Fixture::clean();
        let boot = fixture.image("opos-boot.img");
        let dtbo = fixture.image("opos-dtbo.img");
        for mode in ["ram", "fastbootd", "dd"] {
            let mut args = fixture.plan_args(mode, &boot);
            if mode != "ram" {
                args.extend(strings(&["--dtbo-image", dtbo.to_str().unwrap()]));
                args.push("--debug-shell-removed".into());
                args.push("--restore-rehearsed".into());
                args.push("--stock-ram-boot-proven".into());
            }
            let result = no_calls(&args, 0);
            assert!(result.out.contains("NOT EXECUTED"));
            assert!(!result.out.contains("flash boot_b"));
            assert!(!result.out.contains("flash dtbo_b"));
            assert!(!result.out.contains("of=/dev/block/by-name/boot_b"));
            assert!(!result.out.contains("of=/dev/block/by-name/dtbo_b"));
            if mode == "fastbootd" {
                assert!(result.out.contains("fastboot flash boot_a"));
                assert!(result.out.contains("fastboot flash dtbo_a"));
            }
        }
    }

    #[test]
    fn plan_boot_ram_refuses_a_dtbo_image() {
        let fixture = Fixture::clean();
        let boot = fixture.image("opos-boot.img");
        let dtbo = fixture.image("opos-dtbo.img");
        let mut args = fixture.plan_args("ram", &boot);
        args.extend(strings(&["--dtbo-image", dtbo.to_str().unwrap()]));
        let result = no_calls(&args, 1);
        assert!(result
            .out
            .contains("REFUSED: RAM boot cannot apply a separate dtbo image"));
        assert_eq!(result.out.matches("REFUSED:").count(), 1);
        assert!(!result.out.contains("fastboot flash dtbo_a"));
        assert!(!result.out.contains("fastboot boot"));

        let missing = fixture.path().to_string() + "/no-such-dtbo.img";
        let mut args = fixture.plan_args("ram", &boot);
        args.extend(strings(&["--dtbo-image", &missing]));
        let result = no_calls(&args, 1);
        assert_eq!(result.out.matches("REFUSED:").count(), 1);
        assert!(result
            .out
            .contains("REFUSED: RAM boot cannot apply a separate dtbo image"));
    }

    #[test]
    fn plan_boot_ram_allows_an_optional_backup() {
        let fixture = Fixture::clean();
        let boot = fixture.image("opos-boot.img");
        let without_backup = strings(&[
            "plan-boot",
            "--mode",
            "ram",
            "--boot-image",
            boot.to_str().unwrap(),
            "--max-download-size",
            "8192",
        ]);
        no_calls(&without_backup, 0);
        no_calls(&fixture.plan_args("ram", &boot), 0);
    }

    #[test]
    fn plan_boot_ram_does_not_silently_ignore_corrupted_backup() {
        let fixture = Fixture::clean();
        let boot = fixture.image("opos-boot.img");
        let boot_a = fixture.dir.join("boot_a.img");
        let mut bytes = fs::read(&boot_a).unwrap();
        bytes[0] ^= 0xff;
        fs::write(&boot_a, bytes).unwrap();
        let result = no_calls(&fixture.plan_args("ram", &boot), 1);
        assert!(result.err.contains("--backup"), "{}", result.err);
        assert!(!result.out.contains("NOTE --backup"), "{}", result.out);
    }

    #[test]
    fn plan_boot_ram_does_not_silently_ignore_missing_backup_dir() {
        let fixture = Fixture::clean();
        let boot = fixture.image("opos-boot.img");
        let missing = fixture.root.0.join("no-such-backup");
        let args = strings(&[
            "plan-boot",
            "--backup",
            missing.to_str().unwrap(),
            "--mode",
            "ram",
            "--boot-image",
            boot.to_str().unwrap(),
            "--max-download-size",
            "8192",
        ]);
        let result = no_calls(&args, 1);
        assert!(result.err.contains("--backup"), "{}", result.err);
        assert!(!result.out.contains("NOTE --backup"), "{}", result.out);
    }

    #[cfg(unix)]
    #[test]
    fn image_files_rejects_symlink_dir_with_trailing_slash() {
        let fixture = Fixture::clean();
        let images = fixture.root.0.join("images");
        fs::create_dir(&images).unwrap();
        let linked = fixture.root.0.join("linked-images");
        std::os::unix::fs::symlink(&images, &linked).unwrap();
        let with_slash = format!("{}/", linked.display());
        assert!(image_files(Some(&with_slash)).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn image_files_rejects_symlink_dir_with_trailing_dot() {
        let fixture = Fixture::clean();
        let images = fixture.root.0.join("images");
        fs::create_dir(&images).unwrap();
        let linked = fixture.root.0.join("linked-images");
        std::os::unix::fs::symlink(&images, &linked).unwrap();
        for suffix in ["/.", "/./", "//."] {
            let path = format!("{}{suffix}", linked.display());
            assert!(image_files(Some(&path)).is_err(), "{path}");
        }
        // A real directory spelled with the same suffixes stays valid.
        let real = format!("{}/.", images.display());
        assert!(image_files(Some(&real)).is_ok());
    }

    #[test]
    fn private_runner_ignores_state_word_diagnostics_on_stderr() {
        let inner = MockRunner::new();
        inner.on(
            &["adb", "devices"],
            MockReply::Out {
                status: 1,
                stdout: Vec::new(),
                stderr: b"device offline\nin recovery mode\nthe device is offline\n".to_vec(),
            },
        );
        let serials = RefCell::new(Vec::new());
        let runner = PrivateRunner {
            inner: &inner,
            serials: &serials,
        };
        runner.run("adb", &strings(&["devices"])).unwrap();
        assert!(serials.borrow().is_empty(), "{:?}", serials.borrow());
    }

    #[test]
    fn private_runner_still_records_real_device_rows() {
        let inner = MockRunner::new();
        inner.on(
            &["adb", "devices"],
            MockReply::Out {
                status: 0,
                stdout: b"List of devices attached\nABC123\tdevice\nXYZ9\tunauthorized\n".to_vec(),
                stderr: Vec::new(),
            },
        );
        inner.on(
            &["fastboot", "devices"],
            MockReply::Out {
                status: 0,
                stdout: b"FB777\tfastboot\n".to_vec(),
                stderr: Vec::new(),
            },
        );
        let serials = RefCell::new(Vec::new());
        let runner = PrivateRunner {
            inner: &inner,
            serials: &serials,
        };
        runner.run("adb", &strings(&["devices"])).unwrap();
        runner.run("fastboot", &strings(&["devices"])).unwrap();
        assert_eq!(*serials.borrow(), ["ABC123", "XYZ9", "FB777"]);
    }

    #[test]
    fn plan_boot_ram_accepts_four_dump_backup_without_misc() {
        let fixture = Fixture::new(None, false);
        let boot = fixture.image("opos-boot.img");
        let result = no_calls(&fixture.plan_args("ram", &boot), 0);
        assert!(!result.out.contains("NOTE --backup"), "{}", result.out);
    }

    #[test]
    fn private_runner_does_not_treat_devices_stderr_words_as_serials() {
        let inner = MockRunner::new();
        inner.on(
            &["fastboot", "devices"],
            MockReply::Out {
                status: 1,
                stdout: Vec::new(),
                stderr: b"no device\nerror: no devices/emulators found\n".to_vec(),
            },
        );
        inner.on(
            &["adb", "devices"],
            MockReply::Out {
                status: 1,
                stdout: Vec::new(),
                stderr: b"adb: device offline\n".to_vec(),
            },
        );
        let serials = RefCell::new(Vec::new());
        let runner = PrivateRunner {
            inner: &inner,
            serials: &serials,
        };
        runner.run("fastboot", &strings(&["devices"])).unwrap();
        runner.run("adb", &strings(&["devices"])).unwrap();
        assert!(serials.borrow().is_empty(), "{:?}", serials.borrow());
    }

    #[test]
    fn private_runner_ignores_diagnostic_lines_on_stdout_but_keeps_no_permissions_row() {
        let inner = MockRunner::new();
        inner.on(
            &["adb", "devices"],
            MockReply::Out {
                status: 0,
                stdout: b"no device\nerror: no devices/emulators found\nadb: device offline\nSER1\tno permissions\n"
                    .to_vec(),
                stderr: Vec::new(),
            },
        );
        let serials = RefCell::new(Vec::new());
        let runner = PrivateRunner {
            inner: &inner,
            serials: &serials,
        };
        runner.run("adb", &strings(&["devices"])).unwrap();
        assert_eq!(*serials.borrow(), ["SER1"]);
    }

    #[test]
    fn raw_serial_scan_does_not_redact_adjacent_flag_names() {
        let result = no_calls(
            &strings(&["backup", "--out", "/tmp/dir", "--serial", "--execute"]),
            2,
        );
        assert!(result.err.contains("--execute"), "{}", result.err);
    }

    #[test]
    fn plan_boot_persistent_modes_require_backup_before_device_calls() {
        let fixture = Fixture::clean();
        let boot = fixture.image("opos-boot.img");
        for mode in ["fastbootd", "dd"] {
            let args = strings(&[
                "plan-boot",
                "--mode",
                mode,
                "--boot-image",
                boot.to_str().unwrap(),
                "--max-download-size",
                "8192",
                "--debug-shell-removed",
                "--stock-ram-boot-proven",
                "--restore-rehearsed",
            ]);
            let result = no_calls(&args, 1);
            assert!(result
                .err
                .contains("boot_a, boot_b, dtbo_a and dtbo_b dumps"));
        }
    }

    #[test]
    fn plan_boot_persistent_modes_require_each_verified_dump() {
        for mode in ["fastbootd", "dd"] {
            for name in bootplan::DUMP_GATE_PARTITIONS {
                for change in ["delete", "size", "hash"] {
                    let fixture = Fixture::clean();
                    let boot = fixture.image("opos-boot.img");
                    let path = fixture.dir.join(format!("{name}.img"));
                    match change {
                        "delete" => fs::remove_file(&path).unwrap(),
                        "size" => fs::write(&path, vec![0x44; 17]).unwrap(),
                        "hash" => {
                            let mut bytes = fs::read(&path).unwrap();
                            bytes[0] ^= 1;
                            fs::write(&path, bytes).unwrap();
                        }
                        _ => unreachable!(),
                    }
                    let mut args = fixture.plan_args(mode, &boot);
                    args.extend(strings(&[
                        "--debug-shell-removed",
                        "--stock-ram-boot-proven",
                        "--restore-rehearsed",
                    ]));
                    let result = no_calls(&args, 1);
                    assert!(
                        result.out.contains(name)
                            || result.err.contains(name)
                            || result.out.contains("HashMismatch")
                            || result.err.contains("HashMismatch")
                            || result.out.contains("missing")
                            || result.err.contains("missing")
                            || result.out.contains("size")
                            || result.err.contains("size")
                            || result.out.contains("sha256")
                            || result.err.contains("sha256"),
                        "{mode} {name} {change}: {} {}",
                        result.out,
                        result.err
                    );
                }
            }
        }
    }

    #[test]
    fn plan_boot_rejects_the_retired_debug_shell_disabled_flag() {
        let fixture = Fixture::clean();
        let boot = fixture.image("opos-boot.img");
        for mode in ["ram", "fastbootd", "dd"] {
            let mut args = fixture.plan_args(mode, &boot);
            args.push("--debug-shell-disabled".into());
            let result = no_calls(&args, 2);
            assert!(result.err.contains("unknown flag or unexpected argument"));
            assert!(!result.out.contains("NOT EXECUTED"));
        }
    }

    #[test]
    fn plan_boot_persistent_modes_require_debug_shell_removed() {
        let fixture = Fixture::clean();
        let boot = fixture.image("opos-boot.img");
        let refusal = "REFUSED: persistent install refused: the OPOS image's passwordless USB root shell must be REMOVED (not disabled) first (Louis, Dec 8 10:26 AM: keep it for the first RAM test boot only; remove it before any permanent install); confirm the image sign-off says it is removed, then pass --debug-shell-removed";

        for mode in ["fastbootd", "dd"] {
            let mut args = fixture.plan_args(mode, &boot);
            args.push("--restore-rehearsed".into());
            args.push("--stock-ram-boot-proven".into());
            let refused = no_calls(&args, 1);
            assert_eq!(refused.out.lines().next(), Some(refusal));
            assert_eq!(refused.out.matches("REFUSED:").count(), 1);
            assert!(refused.err.is_empty());

            args.push("--debug-shell-removed".into());
            let accepted = no_calls(&args, 0);
            assert!(!accepted.out.contains("REFUSED:"));
            assert!(accepted.out.contains("NOT EXECUTED: this is a plan only"));
            assert!(accepted.err.is_empty());
        }
    }

    #[test]
    fn plan_boot_refuses_nested_kernel_package_vbmeta_in_every_mode() {
        let fixture = Fixture::clean();
        let boot = fixture.image("opos-boot.img");
        let images = fixture.root.0.join("kernel-pkg");
        fs::create_dir_all(images.join("boot/deeper")).unwrap();
        fs::write(images.join("boot/config-4.14-190-test"), b"fine").unwrap();
        for (name, expected_in) in [
            ("boot/vbmeta.img-4.14-190-test", "boot"),
            ("boot/deeper/VBMETA.IMG-4.14-190-test", "boot/deeper"),
        ] {
            let path = images.join(name);
            fs::write(&path, b"blocked").unwrap();
            for mode in ["ram", "fastbootd", "dd"] {
                let mut args = fixture.plan_args(mode, &boot);
                args.extend(strings(&["--image-dir", images.to_str().unwrap()]));
                if mode != "ram" {
                    args.extend(strings(&["--debug-shell-removed", "--restore-rehearsed"]));
                }
                let result = no_calls(&args, 1);
                assert!(result
                    .out
                    .starts_with("REFUSED: STOP: the OPOS image needs a vbmeta change ("));
                assert!(result.out.contains("This tool never writes vbmeta."));
                assert!(result.out.contains(expected_in));
                assert_eq!(result.out.matches("REFUSED:").count(), 1);
            }
            fs::remove_file(&path).unwrap();
        }
        // Without any vbmeta file the same directory plans normally.
        let args = fixture.plan_args("ram", &boot);
        let mut args = args;
        args.extend(strings(&["--image-dir", images.to_str().unwrap()]));
        assert!(no_calls(&args, 0).out.contains("NOT EXECUTED"));
    }

    #[test]
    #[cfg(unix)]
    fn image_dir_scan_never_follows_symlinks_and_is_depth_limited() {
        let fixture = Fixture::clean();
        let outside = fixture.root.0.join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("vbmeta.img"), b"x").unwrap();
        let images = fixture.root.0.join("linked");
        fs::create_dir(&images).unwrap();
        std::os::unix::fs::symlink(&outside, images.join("link")).unwrap();
        assert_eq!(
            image_files(images.to_str()).ok().unwrap(),
            vec![images.join("link")]
        );

        let mut deep = fixture.root.0.join("deep");
        fs::create_dir(&deep).unwrap();
        let top = deep.clone();
        for i in 0..10 {
            deep = deep.join(format!("d{i}"));
            fs::create_dir(&deep).unwrap();
        }
        assert!(image_files(top.to_str()).is_err());
    }

    #[test]
    fn plan_boot_stops_for_vbmeta_files_and_repeated_dash_prefixed_flags() {
        let fixture = Fixture::clean();
        let boot = fixture.image("opos-boot.img");
        let images = fixture.root.0.join("images");
        fs::create_dir(&images).unwrap();
        fs::write(images.join("vbmeta.img"), b"blocked").unwrap();
        for mode in ["ram", "fastbootd", "dd"] {
            let mut args = fixture.plan_args(mode, &boot);
            args.extend(strings(&["--image-dir", images.to_str().unwrap()]));
            let result = no_calls(&args, 1);
            assert_eq!(
                result.out,
                format!(
                    "REFUSED: STOP: the OPOS image needs a vbmeta change ({}). This tool never writes vbmeta. Flag it to Surface Duo Bot and do nothing else.\nNOT EXECUTED: this is a plan only\n",
                    images.join("vbmeta.img").display()
                )
            );
            for flag in ["--disable-verity", "--disable-verification", "avb"] {
                let mut args = fixture.plan_args(mode, &boot);
                args.extend(strings(&["--flag", "ordinary", "--flag", flag]));
                assert_eq!(
                    no_calls(&args, 1).out,
                    format!(
                        "REFUSED: STOP: the OPOS image needs a vbmeta change ({flag}). This tool never writes vbmeta. Flag it to Surface Duo Bot and do nothing else.\nNOT EXECUTED: this is a plan only\n"
                    )
                );
            }
        }
    }

    #[test]
    fn plan_boot_requires_known_download_size_and_userdata_acknowledgment() {
        let fixture = Fixture::clean();
        let boot = fixture.image("opos-boot.img");
        let mut args = fixture.plan_args("ram", &boot);
        args.truncate(args.len() - 2);
        assert!(no_calls(&args, 1)
            .out
            .contains("max download size is unknown or zero"));
        let rootfs = fixture.image("rootfs.img");
        let mut args = fixture.plan_args("ram", &boot);
        args.extend(strings(&["--rootfs-image", rootfs.to_str().unwrap()]));
        let refused = no_calls(&args, 1);
        assert!(refused.out.contains("userdata will be wiped"));
        assert!(refused.out.contains("userdata size is unknown"));
        args.extend(strings(&["--userdata-size", "4096", "--ack-userdata-wipe"]));
        no_calls(&args, 0);
    }

    #[test]
    fn plan_boot_scans_nested_image_directories_for_vbmeta() {
        let fixture = Fixture::clean();
        let boot = fixture.image("opos-boot.img");
        let images = fixture.root.0.join("images");
        fs::create_dir_all(images.join("nested")).unwrap();
        fs::write(images.join("nested/vbmeta.img"), b"nested").unwrap();
        let mut args = fixture.plan_args("ram", &boot);
        args.extend(strings(&["--image-dir", images.to_str().unwrap()]));
        assert!(no_calls(&args, 1).out.contains("vbmeta change"));
    }

    #[cfg(unix)]
    #[test]
    fn plan_boot_refuses_vbmeta_named_symlinks_and_rejects_symlink_directory() {
        use std::os::unix::fs::symlink;
        let fixture = Fixture::clean();
        let boot = fixture.image("opos-boot.img");
        let images = fixture.root.0.join("images");
        fs::create_dir(&images).unwrap();
        symlink(&boot, images.join("vbmeta.img")).unwrap();
        let mut args = fixture.plan_args("ram", &boot);
        args.extend(strings(&["--image-dir", images.to_str().unwrap()]));
        assert!(no_calls(&args, 1).out.contains("vbmeta change"));
        let linked = fixture.root.0.join("linked-images");
        symlink(&images, &linked).unwrap();
        let mut args = fixture.plan_args("ram", &boot);
        args.extend(strings(&["--image-dir", linked.to_str().unwrap()]));
        no_calls(&args, 1);
    }

    const TEST_REFUSAL_RESTORE: &str = "REFUSED: persistent install refused: the restore rehearsal must be completed first, then a separate yes from Louis; pass --restore-rehearsed only after both";
    const TEST_REFUSAL_DEBUG_BOOT: &str = "REFUSED: persistent install refused: this boot image carries the passwordless USB root shell and is for the first RAM test boot only (Louis, Dec 8 10:26 AM); it can never be written to boot_a";

    fn pin_text(boot: &[u8], rootfs: &[u8], debug_shell: &str) -> String {
        format!(
            "# test pin\nboot_sha256={}\nboot_bytes={}\nboot_purpose=ram-test\nboot_debug_shell={debug_shell}\nrootfs_sha256={}\nrootfs_bytes={}\n",
            sha256::sha256_hex(boot),
            boot.len(),
            sha256::sha256_hex(rootfs),
            rootfs.len()
        )
    }

    #[test]
    fn plan_boot_persistent_modes_require_restore_rehearsal() {
        let fixture = Fixture::clean();
        let boot = fixture.image("opos-boot.img");
        for mode in ["fastbootd", "dd"] {
            let mut args = fixture.plan_args(mode, &boot);
            args.push("--debug-shell-removed".into());
            args.push("--stock-ram-boot-proven".into());
            let refused = no_calls(&args, 1);
            assert_eq!(refused.out.lines().next(), Some(TEST_REFUSAL_RESTORE));
            assert_eq!(refused.out.matches("REFUSED:").count(), 1);
            args.push("--restore-rehearsed".into());
            assert!(!no_calls(&args, 0).out.contains("REFUSED:"));
        }
        // RAM boot needs neither flag.
        assert!(!no_calls(&fixture.plan_args("ram", &boot), 0)
            .out
            .contains("REFUSED:"));
    }

    #[test]
    fn plan_boot_pin_marks_the_debug_shell_boot_image_ram_only_with_no_override() {
        let fixture = Fixture::clean();
        let boot = fixture.image("opos-boot.img");
        let boot_bytes = fs::read(&boot).unwrap();
        let pin = fixture.root.0.join("test.pin");
        fs::write(&pin, pin_text(&boot_bytes, b"rootfs", "present")).unwrap();
        for mode in ["fastbootd", "dd"] {
            let mut args = fixture.plan_args(mode, &boot);
            args.extend(strings(&[
                "--debug-shell-removed",
                "--restore-rehearsed",
                "--stock-ram-boot-proven",
                "--pin",
                pin.to_str().unwrap(),
            ]));
            let refused = no_calls(&args, 1);
            assert_eq!(refused.out.lines().next(), Some(TEST_REFUSAL_DEBUG_BOOT));
            assert_eq!(refused.out.matches("REFUSED:").count(), 1);
        }
        // The same pin does not stop the RAM boot plan.
        let mut ram = fixture.plan_args("ram", &boot);
        ram.extend(strings(&["--pin", pin.to_str().unwrap()]));
        assert!(!no_calls(&ram, 0).out.contains("REFUSED:"));
        // A pin saying the debug shell is absent does not refuse a persistent plan.
        fs::write(&pin, pin_text(&boot_bytes, b"rootfs", "absent")).unwrap();
        let mut ok = fixture.plan_args("fastbootd", &boot);
        ok.extend(strings(&[
            "--debug-shell-removed",
            "--restore-rehearsed",
            "--stock-ram-boot-proven",
            "--pin",
            pin.to_str().unwrap(),
        ]));
        assert!(!no_calls(&ok, 0).out.contains("REFUSED:"));
        // A broken or missing pin is an error, never silently ignored.
        fs::write(&pin, "boot_sha256=UNSET\n").unwrap();
        let mut bad = fixture.plan_args("ram", &boot);
        bad.extend(strings(&["--pin", pin.to_str().unwrap()]));
        assert_eq!(no_calls(&bad, 1).code, 1);
        let mut missing = fixture.plan_args("ram", &boot);
        missing.extend(strings(&[
            "--pin",
            fixture.root.0.join("nope.pin").to_str().unwrap(),
        ]));
        assert_eq!(no_calls(&missing, 1).code, 1);
    }

    struct StageFixture {
        base: Fixture,
        boot: PathBuf,
        rootfs: PathBuf,
        pin: PathBuf,
        rootfs_bytes: Vec<u8>,
    }

    impl StageFixture {
        fn new() -> Self {
            let base = Fixture::clean();
            let boot = base.image("opos-boot.img");
            let boot_bytes = fs::read(&boot).unwrap();
            let rootfs_bytes = vec![0x44; 8192];
            let rootfs = base.root.0.join("opos-rootfs.img");
            fs::write(&rootfs, &rootfs_bytes).unwrap();
            let pin = base.root.0.join("stage.pin");
            fs::write(&pin, pin_text(&boot_bytes, &rootfs_bytes, "present")).unwrap();
            fs::write(
                base.root.0.join("opos-boot.img.boot-record.txt"),
                format!(
                    "boot_img=opos-boot.img\nboot_img_sha256={}\nboot_img_bytes={}\nflashed=no\npurpose=ram-test\nINITRAMFS_DEBUG_SHELL=enabled-ram-test-only\npersistent_install=forbidden\nrootfs_sha256={}\n",
                    sha256::sha256_hex(&boot_bytes),
                    boot_bytes.len(),
                    sha256::sha256_hex(&rootfs_bytes)
                ),
            )
            .unwrap();
            Self {
                base,
                boot,
                rootfs,
                pin,
                rootfs_bytes,
            }
        }

        fn args(&self, extra: &[&str]) -> Vec<String> {
            self.args_with_dir(extra, true)
        }

        fn args_no_dir(&self, extra: &[&str]) -> Vec<String> {
            self.args_with_dir(extra, false)
        }

        fn args_with_dir(&self, extra: &[&str], include_dir: bool) -> Vec<String> {
            let mut args = strings(&[
                "stage",
                "--pin",
                self.pin.to_str().unwrap(),
                "--boot-image",
                self.boot.to_str().unwrap(),
                "--rootfs-image",
                self.rootfs.to_str().unwrap(),
                "--userdata-size",
                "1048576",
                "--ack-userdata-wipe",
            ]);
            if include_dir {
                args.splice(1..1, strings(&["--dir", self.base.path()]));
            }
            args.extend(strings(&["--serial", FAKE_SERIAL]));
            args.extend(strings(extra));
            args
        }
    }

    #[test]
    fn stage_refuses_when_the_expected_serial_env_is_unset_or_differs() {
        let fixture = StageFixture::new();
        let _guard = ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let previous = std::env::var(stage::EXPECTED_SERIAL_ENV).ok();
        let read = MockRunner::new();
        let write = install_runner();

        // SAFETY: this test holds ENV_LOCK, as does invoke_stage.
        unsafe { std::env::remove_var(stage::EXPECTED_SERIAL_ENV) };
        for args in [fixture.args(&[]), fixture.args_no_dir(&[])] {
            let unset = invoke(&args, &read, &write);
            assert_eq!(unset.code, 1);
            assert!(
                unset.err.contains(stage::EXPECTED_SERIAL_ENV),
                "{}",
                unset.err
            );
        }

        unsafe { std::env::set_var(stage::EXPECTED_SERIAL_ENV, "OTHER-FAKE-SERIAL") };
        let differs = invoke(&fixture.args(&[]), &read, &write);
        assert_eq!(differs.code, 1);
        assert!(differs.err.contains("does not match"), "{}", differs.err);
        assert!(
            !differs.err.contains("OTHER-FAKE-SERIAL")
                && !differs.out.contains("OTHER-FAKE-SERIAL")
        );

        unsafe {
            match previous {
                Some(value) => std::env::set_var(stage::EXPECTED_SERIAL_ENV, value),
                None => std::env::remove_var(stage::EXPECTED_SERIAL_ENV),
            }
        }
        assert_eq!(read.call_count(), 0);
        assert_eq!(write.call_count(), 0);
    }

    #[test]
    fn stage_requires_the_serial_flag() {
        let fixture = StageFixture::new();
        let mut args = fixture.args(&[]);
        let index = args.iter().position(|a| a == "--serial").unwrap();
        args.drain(index..index + 2);
        let result = no_calls_stage(&args, 1);
        assert!(result.err.contains("--serial"), "{}", result.err);
    }

    #[test]
    fn stage_dry_run_does_not_need_the_dumps() {
        let fixture = StageFixture::new();
        let without_dir = no_calls_stage(&fixture.args_no_dir(&[]), 0);
        assert!(without_dir.out.contains("STAGE-"));
        assert!(without_dir.out.contains("NOTE no stock dumps given"));

        for name in bootplan::DUMP_GATE_PARTITIONS {
            for change in ["delete", "alter"] {
                let fixture = StageFixture::new();
                let path = fixture.base.dir.join(format!("{name}.img"));
                if change == "delete" {
                    fs::remove_file(&path).unwrap();
                } else {
                    let mut bytes = fs::read(&path).unwrap();
                    bytes[0] ^= 0xff;
                    fs::write(&path, bytes).unwrap();
                }
                let with_dir = no_calls_stage(&fixture.args(&[]), 0);
                assert!(with_dir.out.contains(
                    "NOTE --dir did not verify as a backup with the four dumps; continuing without it (not required for the RAM test boot)"
                ));
                let token = with_dir
                    .out
                    .split_whitespace()
                    .find(|word| word.starts_with("STAGE-"))
                    .unwrap();
                let no_dir_token = without_dir
                    .out
                    .split_whitespace()
                    .find(|word| word.starts_with("STAGE-"))
                    .unwrap();
                assert_eq!(token, no_dir_token, "{name} {change}");
            }
        }
    }

    #[test]
    fn stage_dry_run_verifies_host_files_and_makes_no_device_calls() {
        let fixture = StageFixture::new();
        let result = no_calls_stage(&fixture.args(&[]), 0);
        assert!(result
            .out
            .contains("boot.img: RAM test boot only (debug shell present); never persistent"));
        assert!(result.out.contains("NOT EXECUTED: requires --execute --allow-device-writes --ack-userdata-wipe --confirm TOKEN"));
        assert!(result.out.contains("STAGE-"));
        assert!(result.err.is_empty());
    }

    #[test]
    fn stage_requires_pin_userdata_size_and_wipe_ack_and_rejects_bad_input() {
        let fixture = StageFixture::new();
        let full = fixture.args(&[]);
        for flag in ["--pin", "--userdata-size", "--boot-image", "--rootfs-image"] {
            let mut args = full.clone();
            let i = args.iter().position(|a| a == flag).unwrap();
            args.drain(i..i + 2);
            assert_eq!(no_calls_stage(&args, 2).code, 2, "{flag}");
        }
        let mut no_ack = full.clone();
        no_ack.retain(|a| a != "--ack-userdata-wipe");
        let refused = no_calls_stage(&no_ack, 1);
        assert!(
            refused.out.contains("--ack-userdata-wipe")
                || refused.err.contains("--ack-userdata-wipe")
        );
        fs::write(&fixture.pin, "boot_sha256=UNSET\n").unwrap();
        assert_eq!(no_calls_stage(&full, 1).code, 1);
    }

    #[test]
    fn stage_execute_stops_before_the_push_when_data_is_not_a_block_mount() {
        let fixture = StageFixture::new();
        let dry = no_calls_stage(&fixture.args(&[]), 0);
        let token = dry
            .out
            .split_whitespace()
            .find(|word| word.starts_with("STAGE-"))
            .unwrap()
            .to_owned();
        let read = MockRunner::new();
        let write = install_runner();
        write.on(
            &["adb", "devices"],
            reply(format!("{FAKE_SERIAL}\trecovery\n").as_bytes()),
        );
        write.on(
            &["adb", "-s", FAKE_SERIAL, "get-state"],
            reply(b"recovery\n"),
        );
        write.on(&["adb", "-s", FAKE_SERIAL, "shell", "id -u"], reply(b"0\n"));
        write.on(
            &["adb", "-s", FAKE_SERIAL, "shell", "cat /proc/mounts"],
            reply(b"tmpfs /data tmpfs rw 0 0\n"),
        );
        let args = fixture.args(&["--execute", "--allow-device-writes", "--confirm", &token]);
        let result = invoke_stage(&args, &read, &write);
        assert_eq!(result.code, 1, "{}{}", result.out, result.err);
        assert!(write
            .calls()
            .iter()
            .all(|call| !call.iter().any(|arg| arg == "push")));
    }

    #[test]
    fn stage_execute_without_dumps_pushes_once() {
        let fixture = StageFixture::new();
        let dry = no_calls_stage(&fixture.args_no_dir(&[]), 0);
        let token = dry
            .out
            .split_whitespace()
            .find(|word| word.starts_with("STAGE-"))
            .unwrap()
            .to_owned();
        let read = MockRunner::new();
        let write = install_runner();
        write.on(
            &["adb", "devices"],
            reply(format!("{FAKE_SERIAL}\trecovery\n").as_bytes()),
        );
        let rootfs_sha = sha256::sha256_hex(&fixture.rootfs_bytes);
        write.on(
            &["adb", "-s", FAKE_SERIAL, "get-state"],
            reply(b"recovery\n"),
        );
        write.on(&["adb", "-s", FAKE_SERIAL, "shell", "id -u"], reply(b"0\n"));
        write.on(
            &["adb", "-s", FAKE_SERIAL, "shell", "cat /proc/mounts"],
            reply(b"/dev/block/sda6 /data ext4 rw 0 0\n"),
        );
        write.on(&["adb", "-s", FAKE_SERIAL, "push"], reply(b""));
        write.on(
            &[
                "adb",
                "-s",
                FAKE_SERIAL,
                "shell",
                "wc -c < /data/rootfs.img",
            ],
            reply(b"8192\n"),
        );
        write.on(
            &[
                "adb",
                "-s",
                FAKE_SERIAL,
                "shell",
                "sha256sum /data/rootfs.img",
            ],
            reply(format!("{rootfs_sha}  /data/rootfs.img\n").as_bytes()),
        );
        let args =
            fixture.args_no_dir(&["--execute", "--allow-device-writes", "--confirm", &token]);
        let result = invoke_stage(&args, &read, &write);
        assert_eq!(result.code, 0, "{}{}", result.out, result.err);
        assert_eq!(read.call_count(), 0);
        let calls = write.calls();
        assert_eq!(calls.len(), 7, "{calls:?}");
        assert_eq!(
            calls
                .iter()
                .filter(|call| call.iter().any(|arg| arg == "push"))
                .count(),
            1
        );
        assert!(calls.iter().all(|call| !call
            .iter()
            .any(|arg| arg.contains("fastboot") || arg == "reboot" || arg == "boot")));
    }

    #[test]
    fn stage_execute_gates_make_no_device_call_and_the_happy_path_pushes_once() {
        let fixture = StageFixture::new();
        // Dry run prints the token; take it from there.
        let dry = no_calls_stage(&fixture.args(&[]), 0);
        let token = dry
            .out
            .split_whitespace()
            .find(|word| word.starts_with("STAGE-"))
            .unwrap()
            .to_owned();
        for extra in [
            vec!["--execute"],
            vec!["--execute", "--allow-device-writes"],
            vec![
                "--execute",
                "--allow-device-writes",
                "--confirm",
                "STAGE-000000000000",
            ],
            vec!["--execute", "--confirm", token.as_str()],
        ] {
            let result = no_calls_stage(&fixture.args(&extra), 1);
            assert!(result.err.contains("ERROR") || result.out.contains("NOT"));
        }
        let read = MockRunner::new();
        let write = install_runner();
        write.on(
            &["adb", "devices"],
            reply(format!("{FAKE_SERIAL}\trecovery\n").as_bytes()),
        );
        let rootfs_sha = sha256::sha256_hex(&fixture.rootfs_bytes);
        write.on(
            &["adb", "-s", FAKE_SERIAL, "get-state"],
            reply(b"recovery\n"),
        );
        write.on(&["adb", "-s", FAKE_SERIAL, "shell", "id -u"], reply(b"0\n"));
        write.on(
            &["adb", "-s", FAKE_SERIAL, "shell", "cat /proc/mounts"],
            reply(b"/dev/block/sda6 /data ext4 rw 0 0\n"),
        );
        write.on(&["adb", "-s", FAKE_SERIAL, "push"], reply(b""));
        write.on(
            &[
                "adb",
                "-s",
                FAKE_SERIAL,
                "shell",
                "wc -c < /data/rootfs.img",
            ],
            reply(b"8192\n"),
        );
        write.on(
            &[
                "adb",
                "-s",
                FAKE_SERIAL,
                "shell",
                "sha256sum /data/rootfs.img",
            ],
            reply(format!("{rootfs_sha}  /data/rootfs.img\n").as_bytes()),
        );
        let args = fixture.args(&["--execute", "--allow-device-writes", "--confirm", &token]);
        let result = invoke_stage(&args, &read, &write);
        assert_eq!(
            result.code, 0,
            "stdout: {}\nstderr: {}",
            result.out, result.err
        );
        assert_eq!(read.call_count(), 0);
        let calls = write.calls();
        assert_eq!(calls.len(), 7, "{calls:?}");
        assert_eq!(
            calls
                .iter()
                .filter(|c| c.iter().any(|a| a == "push"))
                .count(),
            1
        );
        assert!(calls.iter().all(|c| !c
            .iter()
            .any(|a| a.contains("fastboot") || a == "reboot" || a == "boot")));
    }

    #[test]
    fn unknown_flags_and_forbidden_subcommands_are_usage_errors() {
        for command in [
            "help",
            "backup",
            "verify",
            "attach-recovery",
            "misc-check",
            "zero-misc",
            "bootloader-truth",
            "restore",
            "plan-boot",
        ] {
            let result = no_calls(&strings(&[command, "--not-a-flag"]), 2);
            assert!(result.err.contains("Usage: opos-duo"));
            assert!(result.out.is_empty());
        }
        for command in [
            "unlock",
            "lock",
            "flash",
            "erase",
            "set-active",
            "reboot",
            "not-a-command",
        ] {
            let result = no_calls(&strings(&[command]), 2);
            assert!(result.err.contains("unknown subcommand"));
        }
    }

    #[test]
    fn malformed_options_fail_before_device_calls() {
        let fixture = Fixture::clean();
        let cases = [
            strings(&["backup"]),
            strings(&["backup", "--out"]),
            strings(&["backup", "--out", ""]),
            strings(&["backup", "--out", "--execute"]),
            strings(&["backup", "--out", fixture.path(), "--transport", "other"]),
            strings(&["backup", "--out", fixture.path(), "--execute", "--execute"]),
            strings(&["verify", "--dir", fixture.path(), "--execute"]),
            strings(&["verify", "--dir", fixture.path(), "extra"]),
            strings(&["attach-recovery", "--dir", fixture.path()]),
            strings(&["zero-misc", "--dir", fixture.path(), "--root-mode", "other"]),
            strings(&["restore", "--dir", fixture.path(), "--targets", "boot_a"]),
            strings(&[
                "restore",
                "--dir",
                fixture.path(),
                "--targets",
                "boot_a",
                "--mode",
                "ram",
            ]),
            strings(&[
                "plan-boot",
                "--backup",
                fixture.path(),
                "--mode",
                "other",
                "--boot-image",
                "unused",
            ]),
            strings(&[
                "plan-boot",
                "--backup",
                fixture.path(),
                "--mode",
                "ram",
                "--boot-image",
                "unused",
                "--execute",
            ]),
            strings(&["bootloader-truth", "--serial", "bad selector"]),
        ];
        for args in cases {
            no_calls(&args, 2);
        }
        for number in ["-1", "+1", "12x", "18446744073709551616"] {
            let args = strings(&[
                "plan-boot",
                "--backup",
                fixture.path(),
                "--mode",
                "ram",
                "--boot-image",
                "unused",
                "--max-download-size",
                number,
            ]);
            no_calls(&args, 2);
        }
    }

    #[test]
    fn serial_is_not_echoed_by_parser_errors_or_unknown_subcommands() {
        for args in [
            strings(&[FAKE_SERIAL]),
            strings(&[
                "backup",
                "--out",
                "unused",
                "--serial",
                FAKE_SERIAL,
                "--serial",
                "<SECOND-SERIAL>",
            ]),
            strings(&["bootloader-truth", "--serial", FAKE_SERIAL, FAKE_SERIAL]),
        ] {
            let result = no_calls(&args, 2);
            assert!(!result.out.contains(FAKE_SERIAL));
            assert!(!result.err.contains(FAKE_SERIAL));
            assert!(!result.err.contains("<SECOND-SERIAL>"));
        }
    }

    #[test]
    fn backup_execute_uses_only_read_runner_and_redacts_io_failure() {
        let temp = TempDir::new();
        let output = temp.0.join("new-backup");
        let read = MockRunner::new();
        let write = install_runner();
        read.on(
            &["adb", "-s", FAKE_SERIAL, "devices"],
            MockReply::Io(format!("unavailable {FAKE_SERIAL}")),
        );
        let result = invoke(
            &strings(&[
                "backup",
                "--out",
                output.to_str().unwrap(),
                "--execute",
                "--serial",
                FAKE_SERIAL,
            ]),
            &read,
            &write,
        );
        assert_eq!(result.code, 1);
        assert_eq!(read.call_count(), 1);
        assert_eq!(write.call_count(), 0);
        assert!(result.err.contains("<SERIAL>"));
        assert!(!result.err.contains(FAKE_SERIAL));
    }

    #[test]
    fn truth_execute_uses_only_read_runner() {
        let read = MockRunner::new();
        let write = install_runner();
        read.on(&["fastboot"], reply(b""));
        read.on(&["fastboot", "devices"], reply(b"<SERIAL> fastboot\n"));
        read.on(
            &["fastboot", "getvar", "unlocked"],
            reply(b"unlocked: yes\n"),
        );
        let result = invoke(
            &strings(&["bootloader-truth", "--execute", "--allow-fastboot"]),
            &read,
            &write,
        );
        assert_eq!(result.code, 0, "{}", result.err);
        assert_eq!(read.call_count(), 13);
        assert_eq!(write.call_count(), 0);
        assert!(result.out.contains("LOCK STATE: UNLOCKED"));
    }

    #[test]
    fn truth_failed_discovery_never_prints_device_identifiers() {
        for selected in [false, true] {
            let read = MockRunner::new();
            let write = install_runner();
            let listing = format!("{FAKE_SERIAL} fastboot\n<OTHER-SERIAL> fastboot\n");
            read.on(&["fastboot"], reply(listing.as_bytes()));
            let mut args = strings(&["bootloader-truth", "--execute", "--allow-fastboot"]);
            if selected {
                args.extend(strings(&["--serial", FAKE_SERIAL]));
            }
            let result = invoke(&args, &read, &write);
            assert_eq!(result.code, 1);
            assert_eq!(read.call_count(), 1);
            assert_eq!(write.call_count(), 0);
            for text in [&result.out, &result.err] {
                assert!(!text.contains(FAKE_SERIAL));
                assert!(!text.contains("<OTHER-SERIAL>"));
            }
        }
    }

    #[test]
    fn truth_discovered_serial_is_redacted_from_successful_reports_and_query_errors() {
        let read = MockRunner::new();
        let write = install_runner();
        read.on(&["fastboot"], reply(b""));
        read.on(
            &["fastboot", "devices"],
            reply(format!("{FAKE_SERIAL} fastboot\n").as_bytes()),
        );
        read.on(
            &["fastboot", "oem", "device-info"],
            reply(format!("Device unlocked: true\nDevice serial: {FAKE_SERIAL}\n").as_bytes()),
        );
        read.on(
            &["fastboot", "getvar", "product"],
            MockReply::Io(format!("failed for {FAKE_SERIAL}")),
        );
        let result = invoke(
            &strings(&["bootloader-truth", "--execute", "--allow-fastboot"]),
            &read,
            &write,
        );
        assert_eq!(result.code, 0, "{}", result.err);
        assert_eq!(read.call_count(), 13);
        assert_eq!(write.call_count(), 0);
        assert!(result.out.contains("<SERIAL>"));
        assert!(!result.out.contains(FAKE_SERIAL));
        assert!(!result.err.contains(FAKE_SERIAL));
    }

    #[test]
    fn zero_misc_execute_routes_live_read_to_write_runner_in_both_root_modes() {
        let fixture = Fixture::clean();
        let token = misc::zero_misc_token(&fixture.verified().manifest_sha256);
        for su in [false, true] {
            let read = MockRunner::new();
            let write = install_runner();
            let command = if su {
                strings(&[
                    "adb",
                    "shell",
                    "su",
                    "-c",
                    "'dd if=/dev/block/by-name/misc bs=2048 count=1'",
                ])
            } else {
                strings(&[
                    "adb",
                    "shell",
                    "dd if=/dev/block/by-name/misc bs=2048 count=1",
                ])
            };
            write.on(
                &command.iter().map(String::as_str).collect::<Vec<_>>(),
                reply(&vec![0; misc::BCB_LEN]),
            );
            let mut args = strings(&[
                "zero-misc",
                "--dir",
                fixture.path(),
                "--execute",
                "--allow-device-writes",
                "--confirm",
                &token,
            ]);
            if su {
                args.extend(strings(&["--root-mode", "su"]));
            }
            let result = invoke(&args, &read, &write);
            assert_eq!(result.code, 0, "{}", result.err);
            assert_eq!(read.call_count(), 0);
            assert_eq!(write.calls(), vec![command]);
            assert!(result.out.contains("nothing to do"));
        }
    }

    #[test]
    fn zero_misc_refuses_missing_approval_and_bad_token_before_any_live_read() {
        let fixture = Fixture::new(Some(&poisoned()), false);
        for allow in [false, true] {
            let read = MockRunner::new();
            let write = install_runner();
            write.on(
                &[
                    "adb",
                    "shell",
                    "dd if=/dev/block/by-name/misc bs=2048 count=1",
                ],
                reply(&poisoned()),
            );
            let mut args = strings(&["zero-misc", "--dir", fixture.path(), "--execute"]);
            if allow {
                args.extend(strings(&["--allow-device-writes", "--confirm", "wrong"]));
            }
            let result = invoke(&args, &read, &write);
            assert_eq!(result.code, 1);
            assert_eq!(read.call_count(), 0);
            assert_eq!(write.call_count(), 0);
            assert!(result.err.contains(if allow {
                "token does not match"
            } else {
                "writes are not enabled"
            }));
        }
    }

    #[test]
    fn zero_misc_runner_io_error_redacts_serial() {
        let fixture = Fixture::clean();
        let token = misc::zero_misc_token(&fixture.verified().manifest_sha256);
        let read = MockRunner::new();
        let write = install_runner();
        write.on(
            &["adb"],
            MockReply::Io(format!("unavailable {FAKE_SERIAL}")),
        );
        let result = invoke(
            &strings(&[
                "zero-misc",
                "--dir",
                fixture.path(),
                "--execute",
                "--allow-device-writes",
                "--confirm",
                &token,
                "--serial",
                FAKE_SERIAL,
            ]),
            &read,
            &write,
        );
        assert_eq!(result.code, 1);
        assert_eq!(read.call_count(), 0);
        assert_eq!(write.call_count(), 1);
        assert!(!result.err.contains(FAKE_SERIAL));
        assert!(result.err.contains("<SERIAL>"));
    }

    #[test]
    fn zero_misc_writes_once_then_rereads_without_retrying_on_poisoned_result() {
        let fixture = Fixture::new(Some(&poisoned()), false);
        let token = misc::zero_misc_token(&fixture.verified().manifest_sha256);
        let read = MockRunner::new();
        let write = install_runner();
        let read_script = "dd if=/dev/block/by-name/misc bs=2048 count=1";
        let zero_script = "dd if=/dev/zero of=/dev/block/by-name/misc bs=2048 count=1";
        write.on(&["adb", "shell", read_script], reply(&poisoned()));
        write.on(&["adb", "shell", "id -u"], reply(b"0\n"));
        write.on(&["adb", "shell", zero_script], reply(b""));
        let result = invoke(
            &strings(&[
                "zero-misc",
                "--dir",
                fixture.path(),
                "--execute",
                "--allow-device-writes",
                "--confirm",
                &token,
            ]),
            &read,
            &write,
        );
        assert_eq!(result.code, 1);
        assert!(result.err.contains("misc was not clean after zeroing"));
        assert_eq!(read.call_count(), 0);
        assert_eq!(
            write.calls(),
            vec![
                strings(&["adb", "shell", read_script]),
                strings(&["adb", "shell", "id -u"]),
                strings(&["adb", "shell", zero_script]),
                strings(&["adb", "shell", read_script]),
            ]
        );
    }

    #[test]
    fn serial_redaction_preserves_placeholder_for_overlapping_selectors() {
        let result = no_calls(
            &strings(&["bootloader-truth", "--allow-fastboot", "--serial", "SERIAL"]),
            0,
        );
        assert!(result.out.contains("fastboot -s <SERIAL> devices"));
        assert!(!result.out.contains("<<SERIAL>>"));
    }

    #[test]
    fn restore_execute_approval_failures_make_no_calls() {
        let fixture = Fixture::clean();
        for extra in [
            strings(&[]),
            strings(&["--allow-device-writes", "--confirm", "wrong"]),
        ] {
            let mut args = strings(&[
                "restore",
                "--dir",
                fixture.path(),
                "--targets",
                "boot_a",
                "--mode",
                "dd",
                "--execute",
            ]);
            args.extend(extra);
            no_calls(&args, 1);
        }
    }

    #[test]
    fn restore_fastbootd_execute_uses_only_write_runner() {
        let fixture = Fixture::clean();
        let read = MockRunner::new();
        let write = install_runner();
        for (command, response) in [
            (vec!["fastboot", "devices"], "<SERIAL> fastboot\n"),
            (
                vec!["fastboot", "getvar", "is-userspace"],
                "is-userspace: yes\n",
            ),
            (
                vec!["fastboot", "getvar", "product"],
                "product: surfaceduo\n",
            ),
            (
                vec!["fastboot", "getvar", "battery-level"],
                "battery-level: 50\n",
            ),
            (vec!["fastboot", "flash", "boot_a"], ""),
        ] {
            write.on(&command, reply(response.as_bytes()));
        }
        let token =
            restore::restore_token(&fixture.verified().manifest_sha256, &strings(&["boot_a"]));
        let result = invoke(
            &strings(&[
                "restore",
                "--dir",
                fixture.path(),
                "--targets",
                "boot_a",
                "--mode",
                "fastbootd",
                "--execute",
                "--allow-fastboot",
                "--allow-device-writes",
                "--confirm",
                &token,
            ]),
            &read,
            &write,
        );
        assert_eq!(result.code, 0, "{}", result.err);
        assert_eq!(read.call_count(), 0);
        assert_eq!(write.call_count(), 5);
        assert_eq!(
            write.calls()[4][..3],
            strings(&["fastboot", "flash", "boot_a"])
        );
    }

    #[test]
    fn restore_dd_execute_uses_only_write_runner_and_bounded_dd() {
        let fixture = Fixture::clean();
        let backup = fixture.verified();
        let hash = &backup.manifest.image("boot_a").unwrap().sha256;
        let token = restore::restore_token(&backup.manifest_sha256, &strings(&["boot_a"]));
        for su in [false, true] {
            let read = MockRunner::new();
            let write = install_runner();
            write.on(&["adb", "devices"], reply(b"<SERIAL> recovery\n"));
            write.on(&["adb", "push"], reply(b""));
            for (script, response) in [
                ("id -u", "0\n"),
                ("sha256sum /data/local/tmp/opos-restore.img", hash.as_str()),
                ("dd if=/data/local/tmp/opos-restore.img of=/dev/block/by-name/boot_a bs=4096 count=1", ""),
                ("dd if=/dev/block/by-name/boot_a bs=4096 count=1 | sha256sum", hash.as_str()),
            ] {
                let command = if su { vec!["adb", "shell", "su", "-c", script] } else { vec!["adb", "shell", script] };
                write.on(&command, reply(response.as_bytes()));
            }
            let mut args = strings(&[
                "restore",
                "--dir",
                fixture.path(),
                "--targets",
                "boot_a",
                "--mode",
                "dd",
                "--execute",
                "--allow-device-writes",
                "--confirm",
                &token,
            ]);
            if su {
                args.push("--su".into());
            }
            let result = invoke(&args, &read, &write);
            assert_eq!(result.code, 0, "{}", result.err);
            assert_eq!(read.call_count(), 0);
            assert_eq!(write.call_count(), 6);
            for call in write.calls() {
                if let Some(script) = call.iter().find(|arg| arg.starts_with("dd ")) {
                    assert!(script.contains("count=1"));
                }
            }
        }
    }

    #[test]
    fn shared_runner_entry_point_works_without_device_access() {
        let runner = MockRunner::new();
        let mut out = Vec::new();
        let mut err = Vec::new();
        assert_eq!(run(&strings(&["help"]), &runner, &mut out, &mut err), 0);
        assert_eq!(out, HELP.as_bytes());
        assert!(err.is_empty());
        assert_eq!(runner.call_count(), 0);
    }

    #[test]
    fn output_failure_returns_failure_code() {
        struct BrokenWriter;
        impl Write for BrokenWriter {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::Error::new(io::ErrorKind::BrokenPipe, "closed"))
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let read = MockRunner::new();
        let write = install_runner();
        assert_eq!(
            run_with(
                &strings(&["help"]),
                &read,
                &write,
                &mut BrokenWriter,
                &mut Vec::new()
            ),
            1
        );
        assert_eq!(read.call_count(), 0);
        assert_eq!(write.call_count(), 0);
    }
}
