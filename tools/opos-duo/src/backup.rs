// SPDX-License-Identifier: GPL-3.0-or-later

//! Reads come from a rooted running system or a RAM-booted recovery, never from
//! the bootloader (OPOS Duo research section 2.5 item 1).
//! sha256 is verified on the host immediately (section 2.5 item 2).
//! A live capture of persist/modemst/fsg/fsc/sfpd is not self-consistent
//! (dossier 15).

use crate::{
    manifest::{CaptureMode, ExtraFile, ImageEntry, Manifest, Transport},
    partitions::{extended_backup_names, required_backup_names},
    runner::Runner,
    sha256::{self, Sha256},
    timeutil::now_utc_iso,
    validate,
};
use std::{
    fmt,
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};

pub enum TransportKind {
    AdbSu,
    FastbootFetch,
}

pub struct BackupOptions {
    pub out_dir: PathBuf,
    pub serial: Option<String>,
    pub transport: TransportKind,
    pub execute: bool,
    pub allow_fastboot: bool,
    pub include_extended: bool,
    pub include_super: bool,
    pub include_userdata: bool,
    pub declared_mode: CaptureMode,
    pub skip_space_check: bool,
}

pub fn planned_names(opts: &BackupOptions) -> Vec<String> {
    let mut names = required_backup_names();
    if opts.include_extended {
        names.extend(extended_backup_names());
    }
    if opts.include_super {
        names.push("super".into());
    }
    if opts.include_userdata {
        names.push("userdata".into());
    }
    names
}

#[derive(Debug)]
pub struct BackupSummary {
    pub dry_run: bool,
    pub names: Vec<String>,
    pub images: usize,
    pub total_bytes: u64,
    pub manifest_path: Option<PathBuf>,
    pub report_ok: Option<bool>,
}

#[derive(Debug)]
pub enum BackupError {
    Refused(String),
    Preflight(String),
    Device { name: String, detail: String },
    Io(String),
    Verify(String),
}

impl fmt::Display for BackupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(message)
            | Self::Preflight(message)
            | Self::Io(message)
            | Self::Verify(message) => f.write_str(message),
            Self::Device { name, detail } => write!(f, "{name}: {detail}"),
        }
    }
}

impl std::error::Error for BackupError {}

struct HashingWriter<W> {
    inner: W,
    hash: Sha256,
    bytes: u64,
}

impl<W> HashingWriter<W> {
    fn new(inner: W) -> Self {
        Self {
            inner,
            hash: Sha256::new(),
            bytes: 0,
        }
    }

    fn finish(self) -> (W, String, u64) {
        (
            self.inner,
            sha256::to_hex(&self.hash.finalize()),
            self.bytes,
        )
    }
}

impl<W: Write> Write for HashingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let written = self.inner.write(buf)?;
        self.hash.update(&buf[..written]);
        self.bytes += written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

fn io_error(context: &str, error: impl fmt::Display) -> BackupError {
    BackupError::Io(format!("{context}: {error}"))
}

fn log_line(log: &mut dyn Write, line: &str) -> Result<(), BackupError> {
    writeln!(log, "{line}").map_err(|error| io_error("could not write log", error))
}

fn selector_args(serial: Option<&str>) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(serial) = serial {
        args.push("-s".into());
        args.push(serial.into());
    }
    args
}

fn command_args(serial: Option<&str>, command: &[&str]) -> Vec<String> {
    let mut args = selector_args(serial);
    args.extend(command.iter().map(|part| (*part).to_owned()));
    args
}

fn adb_shell_su(serial: Option<&str>, script: String) -> Vec<String> {
    let mut args = selector_args(serial);
    args.extend(["shell".into(), "su".into(), "-c".into(), script]);
    args
}

fn plan_command(serial: Option<&str>, program: &str, command: &[String]) -> String {
    let mut parts = vec![program.to_owned()];
    if serial.is_some() {
        parts.extend(["-s".into(), "<SERIAL>".into()]);
    }
    parts.extend(command.iter().cloned());
    parts.join(" ")
}

fn one_adb_device(text: &str, serial: Option<&str>) -> bool {
    let lines: Vec<(&str, &str)> = text
        .lines()
        .map(str::trim)
        .filter_map(|line| line.split_once('\t'))
        .collect();

    lines.len() == 1
        && matches!(lines[0].1, "device" | "recovery")
        && serial.is_none_or(|wanted| lines[0].0 == wanted)
}

fn one_fastboot_device(text: &str, serial: Option<&str>) -> bool {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();

    if lines.len() != 1 {
        return false;
    }

    let mut fields = lines[0].split_whitespace();
    matches!(
        (fields.next(), fields.next(), fields.next()),
        (Some(actual), Some("fastboot"), None)
            if serial.is_none_or(|wanted| actual == wanted)
    )
}

fn command_output(
    runner: &dyn Runner,
    program: &str,
    args: &[String],
    context: &str,
) -> Result<crate::runner::Output, BackupError> {
    runner
        .run(program, args)
        .map_err(|error| BackupError::Preflight(format!("{context}: {error}")))
}

fn property(runner: &dyn Runner, serial: Option<&str>, key: &str) -> Result<String, BackupError> {
    let args = command_args(serial, &["shell", "getprop", key]);
    let output = command_output(runner, "adb", &args, "could not read device property")?;
    if output.status != 0 {
        return Err(BackupError::Preflight(
            "could not read device property".into(),
        ));
    }

    let value = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    Ok(if value.is_empty() {
        "unknown".into()
    } else {
        value
    })
}

pub(crate) fn getvar_value(text: &str, name: &str) -> Option<String> {
    for line in text.lines() {
        let line = line
            .trim()
            .strip_prefix("(bootloader)")
            .unwrap_or(line.trim())
            .trim();

        if let Some(value) = line
            .strip_prefix(name)
            .and_then(|rest| rest.strip_prefix(':'))
        {
            return Some(value.trim().into());
        }
    }
    None
}

fn preflight_adb(
    runner: &dyn Runner,
    opts: &BackupOptions,
    log: &mut dyn Write,
) -> Result<(String, String, String), BackupError> {
    let serial = opts.serial.as_deref();
    let devices = command_args(serial, &["devices"]);
    let output = command_output(runner, "adb", &devices, "adb devices failed")?;

    if output.status != 0 || !one_adb_device(&String::from_utf8_lossy(&output.stdout), serial) {
        return Err(BackupError::Preflight(
            "adb devices must list exactly one device".into(),
        ));
    }

    let id = adb_shell_su(serial, "id -u".into());
    let output = command_output(runner, "adb", &id, "could not check adb root")?;
    if output.status != 0 || String::from_utf8_lossy(&output.stdout).trim() != "0" {
        return Err(BackupError::Preflight(
            "root over adb is not available".into(),
        ));
    }

    let suffix = property(runner, serial, "ro.boot.slot_suffix")?;
    let build = property(runner, serial, "ro.build.display.id")?;
    let bootloader = property(runner, serial, "ro.bootloader")?;

    if suffix != "_a" {
        log_line(log, "WARNING: active slot is not _a")?;
    }

    Ok((suffix, build, bootloader))
}

fn preflight_fastboot(
    runner: &dyn Runner,
    opts: &BackupOptions,
    log: &mut dyn Write,
) -> Result<String, BackupError> {
    let serial = opts.serial.as_deref();
    let devices = command_args(serial, &["devices"]);
    let output = command_output(runner, "fastboot", &devices, "fastboot devices failed")?;

    if output.status != 0 || !one_fastboot_device(&String::from_utf8_lossy(&output.stdout), serial)
    {
        return Err(BackupError::Preflight(
            "fastboot devices must list exactly one device".into(),
        ));
    }

    let product = command_args(serial, &["getvar", "product"]);
    let output = command_output(
        runner,
        "fastboot",
        &product,
        "fastboot getvar product failed",
    )?;
    let product_text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    if output.status != 0 || getvar_value(&product_text, "product").as_deref() != Some("surfaceduo")
    {
        return Err(BackupError::Preflight(
            "fastboot product is not surfaceduo".into(),
        ));
    }

    let slot = command_args(serial, &["getvar", "current-slot"]);
    let output = command_output(
        runner,
        "fastboot",
        &slot,
        "fastboot getvar current-slot failed",
    )?;
    let slot_text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let slot = match getvar_value(&slot_text, "current-slot") {
        Some(slot) if output.status == 0 && !slot.is_empty() => slot,
        _ => {
            return Err(BackupError::Preflight(
                "could not read fastboot current-slot".into(),
            ))
        }
    };

    if slot != "a" {
        log_line(log, "WARNING: active slot is not a")?;
    }

    Ok(slot)
}

fn write_inventory_file(path: &Path, bytes: &[u8]) -> Result<(), BackupError> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|error| io_error("could not save inventory", error))?;
    let result = (|| -> Result<(), io::Error> {
        file.write_all(bytes)?;
        file.flush()?;
        file.sync_all()
    })();

    if let Err(error) = result {
        let _ = fs::remove_file(path);
        return Err(io_error("could not save inventory", error));
    }

    Ok(())
}

fn save_inventory(
    runner: &dyn Runner,
    serial: Option<&str>,
    dir: &Path,
    extras: &mut Vec<ExtraFile>,
    log: &mut dyn Write,
) -> Result<(), BackupError> {
    let inventory = dir.join("inventory");
    fs::create_dir_all(&inventory)
        .map_err(|error| io_error("could not create inventory", error))?;

    for (script, file_name) in [
        ("ls -l /dev/block/by-name", "by-name.txt"),
        ("cat /proc/partitions", "proc-partitions.txt"),
    ] {
        let args = adb_shell_su(serial, script.into());
        match runner.run("adb", &args) {
            Ok(output) if output.status == 0 => {
                let path = inventory.join(file_name);
                write_inventory_file(&path, &output.stdout)?;
                let (sha256, size) = sha256::sha256_file(&path)
                    .map_err(|error| io_error("could not hash inventory", error))?;
                extras.push(ExtraFile {
                    path: format!("inventory/{file_name}"),
                    size,
                    sha256,
                });
            }
            Ok(_) | Err(_) => log_line(log, "WARNING: inventory read failed")?,
        }
    }

    Ok(())
}

fn adb_sizes(
    runner: &dyn Runner,
    serial: Option<&str>,
    names: &[String],
) -> Result<Vec<u64>, BackupError> {
    names
        .iter()
        .map(|name| {
            let script = format!("blockdev --getsize64 /dev/block/by-name/{name}");
            let args = adb_shell_su(serial, script);
            let output = runner
                .run("adb", &args)
                .map_err(|error| BackupError::Device {
                    name: name.clone(),
                    detail: format!("could not read partition size: {error}"),
                })?;

            if output.status != 0 {
                return Err(BackupError::Device {
                    name: name.clone(),
                    detail: "could not read partition size".into(),
                });
            }

            String::from_utf8_lossy(&output.stdout)
                .trim()
                .parse::<u64>()
                .map_err(|_| BackupError::Device {
                    name: name.clone(),
                    detail: "partition size is not a number".into(),
                })
        })
        .collect()
}

fn total_size(sizes: &[u64]) -> Result<u64, BackupError> {
    sizes.iter().try_fold(0u64, |total, size| {
        total.checked_add(*size).ok_or_else(|| {
            BackupError::Preflight("total partition sizes exceed the supported maximum".into())
        })
    })
}

/// Read the Available column of a `df -Pk` row. The Filesystem and Mounted on
/// fields may contain spaces, so anchor on the capacity field and the three
/// numeric columns before it.
fn df_available_kib(line: &str) -> Option<u64> {
    let fields: Vec<&str> = line.split_whitespace().collect();
    // The Filesystem name needs at least one token before the numeric columns.
    // Take the last match: numeric-looking words are likelier inside the
    // Filesystem name than after the capacity field.
    (4..fields.len()).rev().find_map(|index| {
        let capacity = fields[index];
        let is_percent = capacity
            .strip_suffix('%')
            .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()));
        if capacity != "-" && !is_percent {
            return None;
        }
        // A Mounted on field must follow the capacity. Numeric noise inside a
        // Mounted on path with spaces is not followed by a path root.
        if !fields
            .get(index + 1)
            .is_some_and(|mount| mount.starts_with('/'))
        {
            return None;
        }
        fields[index - 3].parse::<u64>().ok()?;
        fields[index - 2].parse::<u64>().ok()?;
        fields[index - 1].parse::<u64>().ok()
    })
}

fn check_space(runner: &dyn Runner, dir: &Path, total: u64) -> Result<(), BackupError> {
    let args = vec!["-Pk".into(), dir.display().to_string()];
    let output = runner.run("df", &args).map_err(|_| {
        BackupError::Preflight(
            "could not check free space; pass --skip-space-check after checking free space by hand"
                .into(),
        )
    })?;

    if output.status != 0 {
        return Err(BackupError::Preflight(
            "could not check free space; pass --skip-space-check after checking free space by hand"
                .into(),
        ));
    }

    let available = String::from_utf8_lossy(&output.stdout)
        .lines()
        .last()
        .and_then(df_available_kib)
        .and_then(|kib| kib.checked_mul(1024))
        .ok_or_else(|| {
            BackupError::Preflight(
                "could not check free space; pass --skip-space-check after checking free space by hand"
                    .into(),
            )
        })?;

    let required = total
        .checked_add(total / 50)
        .and_then(|value| value.checked_add(64 * 1024 * 1024))
        .ok_or_else(|| BackupError::Preflight("required backup space exceeds u64".into()))?;

    if available < required {
        return Err(BackupError::Preflight(format!(
            "free space is {available} bytes but {required} bytes are required"
        )));
    }

    Ok(())
}

fn plan_adb(
    opts: &BackupOptions,
    names: &[String],
    log: &mut dyn Write,
) -> Result<(), BackupError> {
    let serial = opts.serial.as_deref();

    for command in [
        vec!["devices".into()],
        vec!["shell".into(), "su".into(), "-c".into(), "id -u".into()],
        vec![
            "shell".into(),
            "getprop".into(),
            "ro.boot.slot_suffix".into(),
        ],
        vec![
            "shell".into(),
            "getprop".into(),
            "ro.build.display.id".into(),
        ],
        vec!["shell".into(), "getprop".into(), "ro.bootloader".into()],
        vec![
            "shell".into(),
            "su".into(),
            "-c".into(),
            "ls -l /dev/block/by-name".into(),
        ],
        vec![
            "shell".into(),
            "su".into(),
            "-c".into(),
            "cat /proc/partitions".into(),
        ],
    ] {
        log_line(
            log,
            &format!("PLAN: {}", plan_command(serial, "adb", &command)),
        )?;
    }

    for path in [
        opts.out_dir.join("inventory/by-name.txt"),
        opts.out_dir.join("inventory/proc-partitions.txt"),
    ] {
        log_line(log, &format!("PLAN: {}", path.display()))?;
    }

    let blockdev = |name: &String| -> Vec<String> {
        vec![
            "shell".into(),
            "su".into(),
            "-c".into(),
            format!("blockdev --getsize64 /dev/block/by-name/{name}"),
        ]
    };

    // With the space check, every size is read up front; without it, each size
    // is read right before its own dd (matching run_backup_names).
    if !opts.skip_space_check {
        for name in names {
            log_line(
                log,
                &format!("PLAN: {}", plan_command(serial, "adb", &blockdev(name))),
            )?;
        }

        let command = vec!["-Pk".into(), opts.out_dir.display().to_string()];
        log_line(
            log,
            &format!("PLAN: {}", plan_command(None, "df", &command)),
        )?;
    }

    for name in names {
        if opts.skip_space_check {
            log_line(
                log,
                &format!("PLAN: {}", plan_command(serial, "adb", &blockdev(name))),
            )?;
        }
        let command = vec![
            "exec-out".into(),
            "su".into(),
            "-c".into(),
            format!("dd if=/dev/block/by-name/{name} bs=1048576"),
        ];
        log_line(
            log,
            &format!("PLAN: {}", plan_command(serial, "adb", &command)),
        )?;
        log_line(
            log,
            &format!(
                "PLAN: {}",
                opts.out_dir.join(format!("{name}.img.part")).display()
            ),
        )?;
        log_line(
            log,
            &format!(
                "PLAN: {}",
                opts.out_dir.join(format!("{name}.img")).display()
            ),
        )?;
    }

    Ok(())
}

fn plan_fastboot(
    opts: &BackupOptions,
    names: &[String],
    log: &mut dyn Write,
) -> Result<(), BackupError> {
    let serial = opts.serial.as_deref();

    for command in [
        vec!["devices".into()],
        vec!["getvar".into(), "product".into()],
        vec!["getvar".into(), "current-slot".into()],
    ] {
        log_line(
            log,
            &format!("PLAN: {}", plan_command(serial, "fastboot", &command)),
        )?;
    }

    for name in names {
        let target = opts.out_dir.join(format!("{name}.img.part"));
        let command = vec!["fetch".into(), name.clone(), target.display().to_string()];
        log_line(
            log,
            &format!("PLAN: {}", plan_command(serial, "fastboot", &command)),
        )?;
        log_line(log, &format!("PLAN: {}", target.display()))?;
        log_line(
            log,
            &format!(
                "PLAN: {}",
                opts.out_dir.join(format!("{name}.img")).display()
            ),
        )?;
    }

    Ok(())
}

fn dry_run(
    opts: &BackupOptions,
    names: &[String],
    log: &mut dyn Write,
) -> Result<BackupSummary, BackupError> {
    match opts.transport {
        TransportKind::AdbSu => plan_adb(opts, names, log)?,
        TransportKind::FastbootFetch => plan_fastboot(opts, names, log)?,
    }

    log_line(
        log,
        "DRY RUN: nothing was read or written. Add --execute to run.",
    )?;

    Ok(BackupSummary {
        dry_run: true,
        names: names.to_vec(),
        images: 0,
        total_bytes: 0,
        manifest_path: None,
        report_ok: None,
    })
}

pub fn run_backup(
    runner: &dyn Runner,
    opts: &BackupOptions,
    log: &mut dyn Write,
) -> Result<BackupSummary, BackupError> {
    run_backup_names(runner, opts, &planned_names(opts), log)
}

pub fn run_backup_names(
    runner: &dyn Runner,
    opts: &BackupOptions,
    names: &[String],
    log: &mut dyn Write,
) -> Result<BackupSummary, BackupError> {
    if matches!(opts.transport, TransportKind::FastbootFetch) && !opts.allow_fastboot {
        return Err(BackupError::Refused(
            "fastboot access is not approved; pass --allow-fastboot only after Louis approved it"
                .into(),
        ));
    }

    if !opts.execute {
        return dry_run(opts, names, log);
    }

    if opts.out_dir.exists() {
        let metadata = fs::metadata(&opts.out_dir)
            .map_err(|error| io_error("could not inspect output directory", error))?;
        let nonempty = metadata.is_dir()
            && fs::read_dir(&opts.out_dir)
                .map_err(|error| io_error("could not inspect output directory", error))?
                .next()
                .is_some();

        if !metadata.is_dir() || nonempty {
            return Err(BackupError::Refused(
                "output directory exists and is not an empty directory".into(),
            ));
        }
    }

    fs::create_dir_all(&opts.out_dir)
        .map_err(|error| io_error("could not create output directory", error))?;

    let serial = opts.serial.as_deref();
    let (active_slot, android_build, bootloader, transport, sizes, mut extras) =
        match opts.transport {
            TransportKind::AdbSu => {
                let (suffix, build, bootloader) = preflight_adb(runner, opts, log)?;
                let mut extras = Vec::new();
                save_inventory(runner, serial, &opts.out_dir, &mut extras, log)?;

                let sizes = if opts.skip_space_check {
                    Vec::new()
                } else {
                    adb_sizes(runner, serial, names)?
                };

                (
                    suffix.trim_start_matches('_').to_owned(),
                    build,
                    bootloader,
                    Transport::AdbSu,
                    sizes,
                    extras,
                )
            }
            TransportKind::FastbootFetch => {
                let slot = preflight_fastboot(runner, opts, log)?;
                (
                    slot,
                    "unknown".into(),
                    "unknown".into(),
                    Transport::FastbootFetch,
                    Vec::new(),
                    Vec::new(),
                )
            }
        };

    if matches!(opts.transport, TransportKind::AdbSu) && !opts.skip_space_check {
        check_space(runner, &opts.out_dir, total_size(&sizes)?)?;
    }

    let mut images = Vec::new();
    let mut total_bytes = 0u64;

    for (index, name) in names.iter().enumerate() {
        let part = opts.out_dir.join(format!("{name}.img.part"));
        let image = opts.out_dir.join(format!("{name}.img"));

        if part.exists() || image.exists() {
            return Err(BackupError::Refused(format!(
                "refusing to overwrite existing image for {name}"
            )));
        }

        let (sha256, size) = match opts.transport {
            TransportKind::AdbSu => {
                let expected = if opts.skip_space_check {
                    adb_sizes(runner, serial, std::slice::from_ref(name))?[0]
                } else {
                    sizes[index]
                };

                let file = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&part)
                    .map_err(|error| io_error("could not create image part", error))?;
                let mut writer = HashingWriter::new(file);
                let script = format!("dd if=/dev/block/by-name/{name} bs=1048576");
                let mut args = selector_args(serial);
                args.extend(["exec-out".into(), "su".into(), "-c".into(), script]);

                let result = runner.stream("adb", &args, &mut writer).map_err(|error| {
                    BackupError::Device {
                        name: name.clone(),
                        detail: format!("could not copy partition: {error}"),
                    }
                })?;

                let (mut file, hash, actual) = writer.finish();

                if result.status != 0 || actual != expected {
                    return Err(BackupError::Device {
                        name: name.clone(),
                        detail: format!("expected {expected} bytes and received {actual} bytes"),
                    });
                }

                file.flush()
                    .and_then(|()| file.sync_all())
                    .map_err(|error| io_error("could not sync image part", error))?;

                (hash, actual)
            }
            TransportKind::FastbootFetch => {
                let target = part.display().to_string();
                let args = command_args(serial, &["fetch", name, &target]);
                let output =
                    runner
                        .run("fastboot", &args)
                        .map_err(|error| BackupError::Device {
                            name: name.clone(),
                            detail: format!("could not fetch partition: {error}"),
                        })?;

                if output.status != 0 {
                    return Err(BackupError::Device {
                        name: name.clone(),
                        detail: "fastboot fetch failed".into(),
                    });
                }

                let (hash, size) =
                    sha256::sha256_file(&part).map_err(|error| BackupError::Device {
                        name: name.clone(),
                        detail: format!("could not hash fetched image: {error}"),
                    })?;

                if size == 0 {
                    return Err(BackupError::Device {
                        name: name.clone(),
                        detail: "fetched image has zero bytes".into(),
                    });
                }

                let mut file = File::open(&part)
                    .map_err(|error| io_error("could not open image part", error))?;
                file.flush()
                    .and_then(|()| file.sync_all())
                    .map_err(|error| io_error("could not sync image part", error))?;

                (hash, size)
            }
        };

        fs::rename(&part, &image).map_err(|error| io_error("could not finalize image", error))?;

        log_line(log, &format!("{name}: {size} bytes {}", &sha256[..12]))?;

        total_bytes = total_bytes
            .checked_add(size)
            .ok_or_else(|| BackupError::Io("total image size exceeds u64".into()))?;

        images.push(ImageEntry {
            name: name.clone(),
            file: format!("{name}.img"),
            size,
            sha256,
            captured_utc: now_utc_iso(),
            mode: opts.declared_mode,
        });
    }

    let manifest = Manifest {
        created_utc: now_utc_iso(),
        android_build,
        bootloader,
        active_slot: if active_slot.is_empty() {
            "unknown".into()
        } else {
            active_slot
        },
        mode: opts.declared_mode,
        transport,
        images,
        extra_files: std::mem::take(&mut extras),
        recovery_image: None,
    };

    validate::write_manifest(&opts.out_dir, &manifest)
        .map_err(|error| io_error("could not write manifest", error))?;

    match validate::verify_backup_dir(&opts.out_dir, None, names, false) {
        Ok(verified) => {
            for warning in verified.warnings {
                log_line(log, &format!("WARNING: {}", warning.message()))?;
            }
        }
        Err(report) => {
            let message = report
                .errors()
                .first()
                .map(|finding| finding.message())
                .or_else(|| report.findings.first().map(|finding| finding.message()))
                .unwrap_or_else(|| "backup verification failed".into());
            return Err(BackupError::Verify(message));
        }
    }

    log_line(
        log,
        "RECOVERY IMAGE: not required; the verified backup manifest is the gate (Louis, Dec 5 8:19 PM).",
    )?;

    Ok(BackupSummary {
        dry_run: false,
        names: names.to_vec(),
        images: names.len(),
        total_bytes,
        manifest_path: Some(opts.out_dir.join("manifest.json")),
        report_ok: Some(true),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        runner::{check_read_only, MockReply, MockRunner},
        sha256::sha256_hex,
    };
    use std::{
        fs,
        sync::atomic::{AtomicUsize, Ordering},
    };

    static NEXT_DIR: AtomicUsize = AtomicUsize::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let number = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "opos-duo-backup-{label}-{}-{number}",
            std::process::id()
        ))
    }

    fn options(dir: PathBuf, execute: bool) -> BackupOptions {
        BackupOptions {
            out_dir: dir,
            serial: Some("FAKE-SERIAL-123".into()),
            transport: TransportKind::AdbSu,
            execute,
            allow_fastboot: false,
            include_extended: false,
            include_super: false,
            include_userdata: false,
            declared_mode: CaptureMode::RamBoot,
            skip_space_check: false,
        }
    }

    fn out(stdout: &[u8]) -> MockReply {
        MockReply::Out {
            status: 0,
            stdout: stdout.to_vec(),
            stderr: Vec::new(),
        }
    }

    fn adb_ready(mock: &MockRunner, names: &[String], data: &[&[u8]]) {
        mock.on(
            &["adb", "-s", "FAKE-SERIAL-123", "devices"],
            out(b"FAKE-SERIAL-123\tdevice\n"),
        );
        mock.on(
            &["adb", "-s", "FAKE-SERIAL-123", "shell", "su", "-c", "id -u"],
            out(b"0\n"),
        );
        mock.on(
            &[
                "adb",
                "-s",
                "FAKE-SERIAL-123",
                "shell",
                "getprop",
                "ro.boot.slot_suffix",
            ],
            out(b"_a\n"),
        );
        mock.on(
            &[
                "adb",
                "-s",
                "FAKE-SERIAL-123",
                "shell",
                "getprop",
                "ro.build.display.id",
            ],
            out(b"test-build\n"),
        );
        mock.on(
            &[
                "adb",
                "-s",
                "FAKE-SERIAL-123",
                "shell",
                "getprop",
                "ro.bootloader",
            ],
            out(b"test-bootloader\n"),
        );
        mock.on(
            &[
                "adb",
                "-s",
                "FAKE-SERIAL-123",
                "shell",
                "su",
                "-c",
                "ls -l /dev/block/by-name",
            ],
            out(b"inventory\n"),
        );
        mock.on(
            &[
                "adb",
                "-s",
                "FAKE-SERIAL-123",
                "shell",
                "su",
                "-c",
                "cat /proc/partitions",
            ],
            out(b"partitions\n"),
        );

        for (name, bytes) in names.iter().zip(data.iter()) {
            let size_script = format!("blockdev --getsize64 /dev/block/by-name/{name}");
            mock.on(
                &[
                    "adb",
                    "-s",
                    "FAKE-SERIAL-123",
                    "shell",
                    "su",
                    "-c",
                    &size_script,
                ],
                out(format!("{}\n", bytes.len()).as_bytes()),
            );

            let dd_script = format!("dd if=/dev/block/by-name/{name} bs=1048576");
            mock.on(
                &[
                    "adb",
                    "-s",
                    "FAKE-SERIAL-123",
                    "exec-out",
                    "su",
                    "-c",
                    &dd_script,
                ],
                out(bytes),
            );
        }

        mock.on(
            &["df", "-Pk"],
            out(
                b"Filesystem 1024-blocks Used Available Capacity Mounted on\nhost 1 1 999999999 1% /tmp\n",
            ),
        );
    }

    fn names() -> Vec<String> {
        vec!["alpha".into(), "beta".into(), "gamma".into()]
    }

    #[test]
    fn dry_run_makes_no_calls_creates_nothing_and_redacts_serial() {
        let dir = temp_dir("dry-run");
        let mock = MockRunner::new();
        let opts = options(dir.clone(), false);
        let mut log = Vec::new();

        let result = run_backup_names(&mock, &opts, &names(), &mut log).expect("dry run succeeds");
        let text = String::from_utf8(log).expect("log is utf8");

        assert!(result.dry_run);
        assert_eq!(mock.call_count(), 0);
        assert!(!dir.exists());
        assert!(text.contains("PLAN: adb -s <SERIAL> devices"));
        assert!(!text.contains("FAKE-SERIAL-123"));
        assert!(text.ends_with("DRY RUN: nothing was read or written. Add --execute to run.\n"));
    }

    #[test]
    fn fastboot_requires_approval_even_in_dry_run() {
        let dir = temp_dir("fastboot-refused");
        let mock = MockRunner::new();
        let mut opts = options(dir, false);
        opts.transport = TransportKind::FastbootFetch;
        let mut log = Vec::new();

        let error = run_backup_names(&mock, &opts, &names(), &mut log).expect_err("must refuse");

        assert!(matches!(error, BackupError::Refused(_)));
        assert_eq!(mock.call_count(), 0);
    }

    #[test]
    fn full_adb_backup_writes_images_manifest_and_verifies() {
        let dir = temp_dir("full");
        let mock = MockRunner::new();
        let partition_names = names();
        let bytes: [&[u8]; 3] = [b"alpha image", b"beta image", b"gamma image"];
        adb_ready(&mock, &partition_names, &bytes);
        let opts = options(dir.clone(), true);
        let mut log = Vec::new();

        let result =
            run_backup_names(&mock, &opts, &partition_names, &mut log).expect("backup succeeds");

        assert_eq!(result.images, 3);

        for (name, data) in partition_names.iter().zip(bytes.iter()) {
            let image = fs::read(dir.join(format!("{name}.img"))).expect("image exists");
            assert_eq!(image, *data);
            assert_eq!(sha256_hex(&image), sha256_hex(data));
        }

        assert!(dir.join("manifest.json").is_file());
        assert!(validate::verify_backup_dir(&dir, None, &partition_names, false).is_ok());

        let log = String::from_utf8(log).expect("log");
        assert!(log.ends_with(
            "RECOVERY IMAGE: not required; the verified backup manifest is the gate (Louis, Dec 5 8:19 PM).\n"
        ));

        fs::remove_dir_all(dir).expect("cleanup");
    }

    #[test]
    fn truncated_stream_leaves_part_and_no_manifest() {
        let dir = temp_dir("truncated");
        let mock = MockRunner::new();
        let partition_names = vec!["alpha".into()];
        adb_ready(&mock, &partition_names, &[b"short"]);
        mock.on(
            &[
                "adb",
                "-s",
                "FAKE-SERIAL-123",
                "shell",
                "su",
                "-c",
                "blockdev --getsize64 /dev/block/by-name/alpha",
            ],
            out(b"10\n"),
        );
        let opts = options(dir.clone(), true);
        let mut log = Vec::new();

        let error =
            run_backup_names(&mock, &opts, &partition_names, &mut log).expect_err("truncated");

        assert!(matches!(error, BackupError::Device { .. }));
        assert!(dir.join("alpha.img.part").is_file());
        assert!(!dir.join("manifest.json").exists());

        fs::remove_dir_all(dir).expect("cleanup");
    }

    #[test]
    fn multiple_devices_stop_before_dd() {
        let dir = temp_dir("multiple-devices");
        let mock = MockRunner::new();
        mock.on(
            &["adb", "-s", "FAKE-SERIAL-123", "devices"],
            out(b"one\tdevice\ntwo\tdevice\n"),
        );
        let opts = options(dir.clone(), true);
        let mut log = Vec::new();

        let error = run_backup_names(&mock, &opts, &names(), &mut log).expect_err("preflight");

        assert!(matches!(error, BackupError::Preflight(_)));
        assert!(!mock
            .calls()
            .iter()
            .any(|argv| argv.iter().any(|value| value.starts_with("dd if="))));

        fs::remove_dir_all(dir).expect("cleanup");
    }

    #[test]
    fn non_root_stops_before_dd() {
        let dir = temp_dir("non-root");
        let mock = MockRunner::new();
        mock.on(
            &["adb", "-s", "FAKE-SERIAL-123", "devices"],
            out(b"FAKE-SERIAL-123\tdevice\n"),
        );
        mock.on(
            &["adb", "-s", "FAKE-SERIAL-123", "shell", "su", "-c", "id -u"],
            out(b"2000\n"),
        );
        let opts = options(dir.clone(), true);
        let mut log = Vec::new();

        let error = run_backup_names(&mock, &opts, &names(), &mut log).expect_err("non-root");

        assert!(
            matches!(error, BackupError::Preflight(message) if message == "root over adb is not available")
        );
        assert!(!mock
            .calls()
            .iter()
            .any(|argv| argv.iter().any(|value| value.starts_with("dd if="))));

        fs::remove_dir_all(dir).expect("cleanup");
    }

    #[test]
    fn nonempty_output_directory_is_refused() {
        let dir = temp_dir("nonempty");
        fs::create_dir_all(&dir).expect("create");
        fs::write(dir.join("existing"), b"x").expect("write");
        let mock = MockRunner::new();
        let opts = options(dir.clone(), true);
        let mut log = Vec::new();

        let error = run_backup_names(&mock, &opts, &names(), &mut log).expect_err("refused");

        assert!(matches!(error, BackupError::Refused(_)));
        assert_eq!(mock.call_count(), 0);

        fs::remove_dir_all(dir).expect("cleanup");
    }

    #[test]
    fn all_mock_calls_are_read_only() {
        let dir = temp_dir("readonly");
        let mock = MockRunner::new();
        let partition_names = names();
        let bytes: [&[u8]; 3] = [b"a", b"bb", b"ccc"];
        adb_ready(&mock, &partition_names, &bytes);
        let opts = options(dir.clone(), true);
        let mut log = Vec::new();

        run_backup_names(&mock, &opts, &partition_names, &mut log).expect("backup succeeds");

        for argv in mock.calls() {
            assert!(check_read_only(&argv[0], &argv[1..]).is_ok(), "{argv:?}");
        }

        fs::remove_dir_all(dir).expect("cleanup");
    }

    #[test]
    fn manifest_and_log_do_not_contain_serial() {
        let dir = temp_dir("serial-hygiene");
        let mock = MockRunner::new();
        let partition_names = names();
        let bytes: [&[u8]; 3] = [b"one", b"two", b"three"];
        adb_ready(&mock, &partition_names, &bytes);
        let opts = options(dir.clone(), true);
        let mut log = Vec::new();

        run_backup_names(&mock, &opts, &partition_names, &mut log).expect("backup succeeds");

        let manifest = fs::read_to_string(dir.join("manifest.json")).expect("manifest");
        let log = String::from_utf8(log).expect("log");

        assert!(!manifest.contains("FAKE-SERIAL-123"));
        assert!(!log.contains("FAKE-SERIAL-123"));

        fs::remove_dir_all(dir).expect("cleanup");
    }

    fn fastboot_options(label: &str) -> BackupOptions {
        let mut opts = options(temp_dir(label), true);
        opts.transport = TransportKind::FastbootFetch;
        opts.allow_fastboot = true;
        opts
    }

    fn fastboot_mock(product: &[u8], slot: MockReply) -> MockRunner {
        let mock = MockRunner::new();
        mock.on(
            &["fastboot", "-s", "FAKE-SERIAL-123", "devices"],
            out(b"FAKE-SERIAL-123\tfastboot\n"),
        );
        mock.on(
            &["fastboot", "-s", "FAKE-SERIAL-123", "getvar", "product"],
            out(product),
        );
        mock.on(
            &[
                "fastboot",
                "-s",
                "FAKE-SERIAL-123",
                "getvar",
                "current-slot",
            ],
            slot,
        );
        mock
    }

    #[test]
    fn fastboot_backup_refuses_surfaceduo2_product() {
        let mock = fastboot_mock(
            b"(bootloader) product: surfaceduo2\n",
            out(b"current-slot: a\n"),
        );
        let opts = fastboot_options("fb-prod");
        assert!(matches!(
            preflight_fastboot(&mock, &opts, &mut Vec::new()),
            Err(BackupError::Preflight(_))
        ));
    }

    #[test]
    fn failed_current_slot_getvar_must_fail_preflight() {
        let mock = fastboot_mock(
            b"(bootloader) product: surfaceduo\n",
            MockReply::Out {
                status: 1,
                stdout: Vec::new(),
                stderr: b"FAILED\nFinished. Total time: 0.001s\n".to_vec(),
            },
        );
        let opts = fastboot_options("fb-slot");
        assert!(matches!(
            preflight_fastboot(&mock, &opts, &mut Vec::new()),
            Err(BackupError::Preflight(_))
        ));
    }

    #[test]
    fn missing_current_slot_line_must_fail_preflight() {
        let mock = fastboot_mock(
            b"(bootloader) product: surfaceduo\n",
            out(b"Finished. Total time: 0.001s\n"),
        );
        let opts = fastboot_options("fb-slot2");
        assert!(matches!(
            preflight_fastboot(&mock, &opts, &mut Vec::new()),
            Err(BackupError::Preflight(_))
        ));
    }

    #[test]
    fn one_adb_device_rejects_extra_devices_and_accepts_recovery() {
        assert!(!one_adb_device(
            "List of devices attached\nDEV1\tdevice\nDEV2\toffline\n",
            None
        ));
        assert!(!one_adb_device(
            "List of devices attached\nDEV1\tdevice\nDEV2\trecovery\n",
            None
        ));
        assert!(one_adb_device(
            "List of devices attached\nDEV1\trecovery\n",
            Some("DEV1")
        ));
    }

    #[test]
    fn write_inventory_file_must_not_delete_preexisting_file() {
        let dir = temp_dir("inv-exists");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("by-name.txt");
        fs::write(&path, b"original").unwrap();
        assert!(write_inventory_file(&path, b"new").is_err());
        assert_eq!(fs::read(&path).unwrap(), b"original");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn check_space_handles_whitespace_in_filesystem_column() {
        let header = "Filesystem 1024-blocks Used Available Capacity Mounted on\n";
        let mock = MockRunner::new();
        mock.on(
            &["df", "-Pk"],
            out(
                format!("{header}//nas/Phone Backups 1000000 999000 1000 99% /mnt/backups\n")
                    .as_bytes(),
            ),
        );
        match check_space(&mock, Path::new("/mnt/backups"), 100 * 1024 * 1024) {
            Err(BackupError::Preflight(message)) => {
                assert!(message.contains("free space is 1024000 bytes"), "{message}")
            }
            other => panic!("expected low-space refusal, got {other:?}"),
        }

        let mock = MockRunner::new();
        mock.on(
            &["df", "-Pk"],
            out(
                format!("{header}//nas/Phone Backups 1000000 1000 999000 1% /mnt/backups\n")
                    .as_bytes(),
            ),
        );
        check_space(&mock, Path::new("/mnt/backups"), 100 * 1024 * 1024).expect("enough space");
    }

    #[test]
    fn df_available_kib_rejects_numeric_noise_and_malformed_rows() {
        // Numeric-looking words and "-" inside the Filesystem name.
        assert_eq!(
            df_available_kib(
                "//nas/Backup 2026 12 09 - Main 10000000 1000 9999000 1% /mnt/backups"
            ),
            Some(9_999_000)
        );
        assert_eq!(
            df_available_kib(
                "//nas/Archive 2026 01 9999999 - Disk 1000000 999000 1000 99% /mnt/backups"
            ),
            Some(1000)
        );
        // A word ending in '%' without a numeric prefix is not a capacity.
        assert_eq!(
            df_available_kib("//nas/share 1 2 9999999 foo% 1000000 999000 1000 99% /mnt/backups"),
            Some(1000)
        );
        // No Filesystem token before the three numeric columns.
        assert_eq!(df_available_kib("1000000 1000 999000 1%"), None);
        // Ordinary rows still parse.
        assert_eq!(
            df_available_kib("/dev/disk3s5 488245288 300000000 100000000 75% /System/Volumes/Data"),
            Some(100_000_000)
        );
        assert_eq!(df_available_kib("fs 100 50 50 - /mnt"), Some(50));
    }

    #[test]
    fn df_available_kib_ignores_numeric_noise_inside_mount_path() {
        assert_eq!(
            df_available_kib(
                "/dev/disk4s1 1000000 999000 1000 99% /Volumes/Backup 2026 12 9999999 - Main"
            ),
            Some(1000)
        );
        assert_eq!(
            df_available_kib(
                "/dev/disk4s1 10000000 1000 9999000 1% /Volumes/Backup 2026 12 09 - Main"
            ),
            Some(9_999_000)
        );
    }

    #[test]
    fn empty_current_slot_value_must_fail_preflight() {
        let mock = fastboot_mock(
            b"(bootloader) product: surfaceduo\n",
            out(b"current-slot: \nFinished. Total time: 0.001s\n"),
        );
        let opts = fastboot_options("fb-slot-empty");
        assert!(matches!(
            preflight_fastboot(&mock, &opts, &mut Vec::new()),
            Err(BackupError::Preflight(_))
        ));
    }

    #[test]
    fn nonzero_status_with_current_slot_line_must_fail_preflight() {
        let mock = fastboot_mock(
            b"(bootloader) product: surfaceduo\n",
            MockReply::Out {
                status: 1,
                stdout: Vec::new(),
                stderr: b"(bootloader) current-slot: a\nFAILED\n".to_vec(),
            },
        );
        let opts = fastboot_options("fb-slot-status");
        assert!(matches!(
            preflight_fastboot(&mock, &opts, &mut Vec::new()),
            Err(BackupError::Preflight(_))
        ));
    }

    #[test]
    fn dry_run_plan_includes_blockdev_when_skip_space_check_is_set() {
        let mock = MockRunner::new();
        let mut opts = options(temp_dir("plan-skip-space"), false);
        opts.skip_space_check = true;
        let mut log = Vec::new();
        run_backup_names(&mock, &opts, &["alpha".into()], &mut log).unwrap();
        let text = String::from_utf8(log).unwrap();
        assert!(text.contains("blockdev --getsize64 /dev/block/by-name/alpha"));
    }

    #[test]
    fn dry_run_plan_interleaves_blockdev_and_dd_when_skip_space_check_is_set() {
        let mock = MockRunner::new();
        let mut opts = options(temp_dir("plan-skip-order"), false);
        opts.skip_space_check = true;
        let mut log = Vec::new();
        run_backup_names(&mock, &opts, &["alpha".into(), "beta".into()], &mut log).unwrap();
        let text = String::from_utf8(log).unwrap();
        assert!(!text.contains("df -Pk"));
        let position = |needle: &str| text.find(needle).unwrap_or_else(|| panic!("{needle}"));
        let block_alpha = position("blockdev --getsize64 /dev/block/by-name/alpha");
        let dd_alpha = position("dd if=/dev/block/by-name/alpha");
        let block_beta = position("blockdev --getsize64 /dev/block/by-name/beta");
        let dd_beta = position("dd if=/dev/block/by-name/beta");
        assert!(block_alpha < dd_alpha && dd_alpha < block_beta && block_beta < dd_beta);
    }

    #[test]
    fn dry_run_plan_lists_blockdev_then_df_then_dd_without_skip() {
        let mock = MockRunner::new();
        let opts = options(temp_dir("plan-order"), false);
        let mut log = Vec::new();
        run_backup_names(&mock, &opts, &["alpha".into(), "beta".into()], &mut log).unwrap();
        let text = String::from_utf8(log).unwrap();
        let position = |needle: &str| text.find(needle).unwrap_or_else(|| panic!("{needle}"));
        assert!(
            position("blockdev --getsize64 /dev/block/by-name/beta") < position("df -Pk")
                && position("df -Pk") < position("dd if=/dev/block/by-name/alpha")
        );
    }
}
