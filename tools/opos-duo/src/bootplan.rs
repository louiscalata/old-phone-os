// SPDX-License-Identifier: GPL-3.0-or-later

//! First-boot planning for OPOS Duo research section 2.1 (RAM boot, fastbootd/dd, AVB gap).
//! Safety constraints follow OPOS Duo research section 2.3 (risks).
//!
//! Planning is pure: nothing here executes a command. The vbmeta preflight is always the
//! first check and returns a single refusal on its own.
//!
//! The persistent modes (`WriteFastbootd` and `WriteDd`) carry extra gates, reported
//! in this order:
//!
//! 1. the passwordless USB root shell must be removed from the image (`debug_shell_removed`);
//! 2. the restore rehearsal must be completed and separately approved (`restore_rehearsed`);
//!    this needs known-good stock `boot_a` and `dtbo_a` images, hash-verified in the backup
//!    (checked here, reported as a refusal when absent), and proof that `fastboot boot` of the
//!    stock boot image came up (`stock_ram_boot_proven`, a RAM boot with no writes);
//! 3. the boot image must not be a debug-shell (RAM-test-only) image. An image is treated as
//!    one when its SHA-256 equals [`KNOWN_DEBUG_SHELL_BOOT_SHA256`] or an entry of
//!    `debug_shell_boot_shas` (case-insensitive), or when the sibling record file
//!    `<boot image file name>.boot-record.txt` marks it as RAM-test-only or cannot be read.
//!    This gate has no override; `debug_shell_removed` does not lift it.
//!
//! The verified backup dumps (`boot_a`, `boot_b`, `dtbo_a`, and `dtbo_b`) are required for
//! persistent modes only. `RamBoot` does not require them and only keeps its debug-shell warning.

use crate::{safety, sha256, validate::VerifiedBackup};
use std::{
    fs,
    path::{Path, PathBuf},
};

/// SHA-256 of the boot image reserved for the first RAM test boot.
pub const KNOWN_DEBUG_SHELL_BOOT_SHA256: &str =
    "db19bc0ff4df7908b8bd76d8bea2e1371da5fe5fcecaddf36d0295bb6945c5f6";

/// Backup partitions that must have matching dump files before a persistent install.
pub const DUMP_GATE_PARTITIONS: [&str; 4] = ["boot_a", "boot_b", "dtbo_a", "dtbo_b"];

const DEBUG_SHELL_REFUSAL: &str = "persistent install refused: this boot image carries the passwordless USB root shell and is for the first RAM test boot only (Louis, Dec 8 10:26 AM); it can never be written to boot_a";
const STOCK_RAM_BOOT_REFUSAL: &str = "persistent install refused: prove first that `fastboot boot` of the stock boot_a image comes up (a RAM boot, no writes); pass --stock-ram-boot-proven only after that";
const RESTORE_REHEARSAL_REFUSAL: &str = "persistent install refused: the restore rehearsal must be completed first, then a separate yes from Louis; pass --restore-rehearsed only after both";
const DEBUG_SHELL_REMOVED_REFUSAL: &str = "persistent install refused: the OPOS image's passwordless USB root shell must be REMOVED (not disabled) first (Louis, Dec 8 10:26 AM: keep it for the first RAM test boot only; remove it before any permanent install); confirm the image sign-off says it is removed, then pass --debug-shell-removed";

/// Suffix appended to the boot image file name to find its sibling record file.
const BOOT_RECORD_SUFFIX: &str = ".boot-record.txt";

/// Record lines that mark a boot image as a debug-shell (RAM-test-only) image.
const DEBUG_SHELL_RECORD_LINES: [&str; 3] = [
    "INITRAMFS_DEBUG_SHELL=enabled-ram-test-only",
    "purpose=ram-test",
    "persistent_install=forbidden",
];

/// The first OPOS boot method.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BootMode {
    RamBoot,
    WriteFastbootd,
    WriteDd,
}

/// Inputs for a first-boot plan.
pub struct BootRequest {
    pub mode: BootMode,
    pub boot_image: PathBuf,
    pub dtbo_image: Option<PathBuf>,
    pub rootfs_image: Option<PathBuf>,
    pub extra_files: Vec<PathBuf>,
    pub flags: Vec<String>,
    pub debug_shell_removed: bool,
    /// Set only after the restore rehearsal is done and Louis has given a separate yes.
    pub restore_rehearsed: bool,
    /// Set only after `fastboot boot` of the stock boot image was seen to come up (no writes).
    pub stock_ram_boot_proven: bool,
    /// SHA-256 values of boot images known to carry the USB root debug shell.
    pub debug_shell_boot_shas: Vec<String>,
    pub userdata_wipe_ack: bool,
    pub userdata_size: Option<u64>,
    pub max_download_size: u64,
}

/// A non-executing first-boot plan.
pub struct BootPlan {
    pub steps: Vec<String>,
    pub warnings: Vec<String>,
    pub refusals: Vec<String>,
    pub needs_persistent_approval: bool,
}

impl BootPlan {
    /// True when planning found no refusal.
    pub fn ok(&self) -> bool {
        self.refusals.is_empty()
    }
}

fn final_component_contains(path: &Path, needle: &str) -> bool {
    path.file_name()
        .is_some_and(|name| name.to_string_lossy().to_ascii_lowercase().contains(needle))
}

fn vbmeta_message(which: impl std::fmt::Display) -> String {
    format!(
        "STOP: the OPOS image needs a vbmeta change ({}). This tool never writes vbmeta. Flag it to Surface Duo Bot and do nothing else.",
        which
    )
}

/// Refuse image sets that request an AVB or vbmeta change.
pub fn vbmeta_preflight(files: &[PathBuf], flags: &[String]) -> Result<(), String> {
    for file in files {
        if final_component_contains(file, "vbmeta") {
            return Err(vbmeta_message(file.display()));
        }
    }

    for flag in flags {
        let lowered = flag.to_ascii_lowercase();
        if [
            "vbmeta",
            "disable-verity",
            "disable-verification",
            "disable_verity",
            "disable_verification",
            "avb",
        ]
        .iter()
        .any(|blocked| lowered.contains(blocked))
        {
            return Err(vbmeta_message(flag));
        }
    }

    Ok(())
}

fn image_size(path: &Path) -> Result<u64, String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("{}: cannot inspect image: {error}", path.display()))?;
    if !metadata.file_type().is_file() {
        return Err(format!("{}: image is not a regular file", path.display()));
    }
    if metadata.len() == 0 {
        return Err(format!("{}: image size is zero", path.display()));
    }
    Ok(metadata.len())
}

/// Check that all persistent-install rollback dumps remain present and unchanged.
pub fn check_dump_gate(backup: &VerifiedBackup) -> Result<(), String> {
    for name in DUMP_GATE_PARTITIONS {
        let Some(entry) = backup.manifest.image(name) else {
            return Err(format!("dump gate: the backup manifest has no {name} entry; take the read-only dumps of boot_a, boot_b, dtbo_a and dtbo_b first"));
        };
        let path = backup.dir.join(&entry.file);
        let regular = fs::symlink_metadata(&path)
            .map(|metadata| metadata.file_type().is_file())
            .unwrap_or(false);
        if !regular {
            return Err(format!(
                "dump gate: the {name} dump is missing or not a regular file"
            ));
        }
        match sha256::sha256_file(&path) {
            Ok((hash, size)) if size == entry.size && hash == entry.sha256 => {}
            Ok(_) => {
                return Err(format!(
                    "dump gate: the {name} dump size or sha256 differs from the manifest"
                ));
            }
            Err(_) => return Err(format!("dump gate: the {name} dump cannot be read")),
        }
    }
    Ok(())
}

fn required_backup_missing(backup: &VerifiedBackup) -> Option<String> {
    ["boot_a", "dtbo_a", "boot_b", "dtbo_b"]
        .iter()
        .any(|name| backup.manifest.image(name).is_none())
        .then(|| {
            String::from(
                "verified backup lacks boot_a, dtbo_a, boot_b or dtbo_b; no rollback possible",
            )
        })
}

fn rollback_step(has_dtbo: bool) -> String {
    let targets = if has_dtbo { "boot_a,dtbo_a" } else { "boot_a" };
    format!(
        "rollback: opos-duo restore --targets {targets} from the verified backup (boot and dtbo only, by image size)"
    )
}

fn preflight_steps() -> Vec<String> {
    vec![
        String::from(
            "preflight: fastboot getvar current-slot must report a; if it reports b, STOP and escalate to Louis (never change the slot)",
        ),
        String::from("preflight: battery must be at least 50 percent"),
        String::from("preflight: misc must be Clean or ParkingBrake; run opos-duo misc-check"),
        String::from("preflight: verified backup manifest must be unchanged"),
    ]
}

fn dd_steps(path: &Path, target: &str, size: u64) -> [String; 3] {
    let count = size / 4096;
    [
        format!(
            "adb push {} /data/local/tmp/opos-restore.img",
            path.display()
        ),
        format!(
            "dd if=/data/local/tmp/opos-restore.img of=/dev/block/by-name/{target} bs=4096 count={count} (from a root shell)"
        ),
        format!(
            "dd if=/dev/block/by-name/{target} bs=4096 count={count} | sha256sum; compare with the host SHA-256 of {}",
            path.display()
        ),
    ]
}

/// Path of the sibling record file: `<boot image file name>.boot-record.txt` in the same
/// directory as the boot image.
fn record_path(boot_image: &Path) -> Option<PathBuf> {
    let mut name = boot_image.file_name()?.to_os_string();
    name.push(BOOT_RECORD_SUFFIX);
    Some(boot_image.with_file_name(name))
}

/// True when the sibling record marks the image as a debug-shell image, or when the record
/// exists but cannot be read. A missing record is not a refusal by itself.
fn normalise_record_line(line: &str) -> String {
    let line = line.trim_start_matches('\u{feff}').trim();
    match line.split_once('=') {
        Some((key, value)) => format!("{}={}", key.trim(), value.trim()).to_ascii_lowercase(),
        None => line.to_ascii_lowercase(),
    }
}

/// True when the sibling record file is absent (the debug-shell record check then has nothing
/// to read; the known hash, `--pin` and the runbook's check-persistent-image.sh step remain).
fn debug_shell_record_missing(boot_image: &Path) -> bool {
    record_path(boot_image).is_some_and(|path| {
        matches!(
            fs::symlink_metadata(&path),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound
        )
    })
}

fn debug_shell_record_refuses(boot_image: &Path) -> bool {
    let Some(path) = record_path(boot_image) else {
        return false;
    };

    let missing = matches!(
        fs::symlink_metadata(&path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound
    );
    if missing {
        return false;
    }

    match fs::read_to_string(&path) {
        Ok(contents) => contents.lines().any(|line| {
            let line = normalise_record_line(line);
            DEBUG_SHELL_RECORD_LINES
                .iter()
                .any(|known| normalise_record_line(known) == line)
        }),
        Err(_) => true,
    }
}

/// True when the SHA-256 of the boot image is a known debug-shell image hash.
fn debug_shell_hash_matches(boot_image: &Path, hashes: &[String]) -> Result<bool, String> {
    let (actual, _) = sha256::sha256_file(boot_image)
        .map_err(|error| format!("{}: cannot read image: {error}", boot_image.display()))?;

    Ok(actual.eq_ignore_ascii_case(KNOWN_DEBUG_SHELL_BOOT_SHA256)
        || hashes
            .iter()
            .any(|known| actual.eq_ignore_ascii_case(known.trim())))
}

/// Create a pure, non-executing first-boot plan.
///
/// A verified backup is required for persistent modes only; `RamBoot` may proceed without one.
pub fn plan_boot(req: &BootRequest, backup: Option<&VerifiedBackup>) -> BootPlan {
    let mut all_files = vec![req.boot_image.clone()];
    if let Some(path) = &req.dtbo_image {
        all_files.push(path.clone());
    }
    if let Some(path) = &req.rootfs_image {
        all_files.push(path.clone());
    }
    all_files.extend(req.extra_files.iter().cloned());

    if let Err(refusal) = vbmeta_preflight(&all_files, &req.flags) {
        return BootPlan {
            steps: Vec::new(),
            warnings: Vec::new(),
            refusals: vec![refusal],
            needs_persistent_approval: false,
        };
    }

    let persistent = matches!(req.mode, BootMode::WriteFastbootd | BootMode::WriteDd);
    if persistent {
        let Some(backup) = backup else {
            return BootPlan {
                steps: Vec::new(),
                warnings: Vec::new(),
                refusals: vec![String::from(
                    "persistent install refused: a verified backup holding boot_a, boot_b, dtbo_a and dtbo_b dumps is required; take the read-only dumps first",
                )],
                needs_persistent_approval: false,
            };
        };
        if let Some(refusal) = required_backup_missing(backup) {
            return BootPlan {
                steps: Vec::new(),
                warnings: Vec::new(),
                refusals: vec![refusal],
                needs_persistent_approval: false,
            };
        }
        if let Err(message) = check_dump_gate(backup) {
            return BootPlan {
                steps: Vec::new(),
                warnings: Vec::new(),
                refusals: vec![format!("persistent install refused: {message}")],
                needs_persistent_approval: false,
            };
        }
    }
    let mut plan = BootPlan {
        steps: Vec::new(),
        warnings: Vec::new(),
        refusals: Vec::new(),
        needs_persistent_approval: persistent,
    };

    match req.mode {
        BootMode::RamBoot => plan.warnings.push(String::from(
            "this image may keep a passwordless USB root shell on the cable: accepted for the first RAM test boot only (Louis, Dec 8 10:26 AM); it must be removed before any persistent install",
        )),
        BootMode::WriteFastbootd | BootMode::WriteDd if !req.debug_shell_removed => {
            plan.refusals.push(String::from(DEBUG_SHELL_REMOVED_REFUSAL));
        }
        _ => {}
    }

    if persistent && !req.restore_rehearsed {
        plan.refusals.push(String::from(RESTORE_REHEARSAL_REFUSAL));
    }

    if persistent && !req.stock_ram_boot_proven {
        plan.refusals.push(String::from(STOCK_RAM_BOOT_REFUSAL));
    }

    let boot_size = match image_size(&req.boot_image) {
        Ok(size) => Some(size),
        Err(refusal) => {
            plan.refusals.push(refusal);
            None
        }
    };

    if persistent {
        // The record check does not depend on the image being readable. The hash check is
        // only attempted for an image that passed inspection; an image that cannot be
        // hashed keeps its own unreadable-image refusal and does not, for that reason
        // alone, gain the debug-shell refusal.
        let mut debug_shell = debug_shell_record_refuses(&req.boot_image);
        if boot_size.is_some() {
            match debug_shell_hash_matches(&req.boot_image, &req.debug_shell_boot_shas) {
                Ok(matched) => debug_shell |= matched,
                Err(refusal) => plan.refusals.push(refusal),
            }
        }
        if debug_shell {
            plan.refusals.push(String::from(DEBUG_SHELL_REFUSAL));
        } else if debug_shell_record_missing(&req.boot_image) {
            plan.warnings.push(String::from(
                "no boot record next to the boot image: the debug-shell check used only the known hash and --pin; run boot/check-persistent-image.sh --report on the image (runbook U7(b)) and require verdict=allowed",
            ));
        }
    }

    if matches!(req.mode, BootMode::RamBoot) && req.dtbo_image.is_some() {
        plan.refusals
            .push(String::from("RAM boot cannot apply a separate dtbo image"));
    }

    // A RAM boot already refused any dtbo image above; do not inspect it again.
    let dtbo_image = req
        .dtbo_image
        .as_deref()
        .filter(|_| !matches!(req.mode, BootMode::RamBoot));
    let dtbo_size = match dtbo_image.map(image_size).transpose() {
        Ok(size) => size,
        Err(refusal) => {
            plan.refusals.push(refusal);
            None
        }
    };

    let rootfs_size = match req.rootfs_image.as_deref().map(image_size).transpose() {
        Ok(size) => size,
        Err(refusal) => {
            plan.refusals.push(refusal);
            None
        }
    };

    if req.max_download_size == 0 {
        plan.refusals
            .push(String::from("max download size is unknown or zero"));
    }

    // A RAM boot downloads only the boot image; dtbo is not sent, so only a
    // fastbootd write checks it. A zero limit already has its own refusal.
    if req.max_download_size != 0
        && matches!(req.mode, BootMode::RamBoot | BootMode::WriteFastbootd)
    {
        for (name, size) in [("boot", boot_size), ("dtbo", dtbo_size)] {
            if size.is_some_and(|size| size > req.max_download_size) {
                plan.refusals.push(format!(
                    "{name} image exceeds the fastboot max download size of {} bytes",
                    req.max_download_size
                ));
            }
        }
    }

    if let Some(size) = boot_size {
        let partition_size = backup
            .and_then(|backup| backup.manifest.image("boot_a"))
            .map(|entry| entry.size);
        if persistent || partition_size.is_some() {
            if let Err(refusal) = safety::check_image_fits("boot_a", size, partition_size) {
                plan.refusals.push(refusal);
            }
        }
    }

    if let Some(size) = dtbo_size {
        let partition_size = backup
            .and_then(|backup| backup.manifest.image("dtbo_a"))
            .map(|entry| entry.size);
        if persistent || partition_size.is_some() {
            if let Err(refusal) = safety::check_image_fits("dtbo_a", size, partition_size) {
                plan.refusals.push(refusal);
            }
        }
    }

    if let Some(size) = rootfs_size {
        if !req.userdata_wipe_ack {
            plan.refusals
                .push(String::from("userdata will be wiped: acknowledge it"));
        }

        match req.userdata_size {
            Some(userdata_size) if size > userdata_size => plan.refusals.push(format!(
                "rootfs image {size} bytes exceeds userdata {userdata_size} bytes"
            )),
            Some(_) => {}
            None => plan.refusals.push(String::from("userdata size is unknown")),
        }

        if size > req.max_download_size {
            plan.warnings.push(String::from(
                "not applicable: the rootfs goes over adb push, not fastboot download",
            ));
        }
    }

    if let (BootMode::WriteDd, Some(size)) = (req.mode, boot_size) {
        if size % 4096 != 0 {
            plan.refusals.push(String::from(
                "dd boot image size must be a multiple of 4096 bytes",
            ));
        } else if size / 4096 > 24576 {
            plan.refusals.push(String::from(
                "dd boot image exceeds 24576 blocks of 4096 bytes",
            ));
        }
    }

    if let (BootMode::WriteDd, Some(size)) = (req.mode, dtbo_size) {
        if size % 4096 != 0 {
            plan.refusals.push(String::from(
                "dd dtbo image size must be a multiple of 4096 bytes",
            ));
        }
    }

    if matches!(req.mode, BootMode::RamBoot)
        && boot_size.is_some_and(|size| size > 60 * 1024 * 1024)
    {
        plan.warnings.push(String::from(
            "RAM boot image exceeds 60 MiB; ABL limit is about 60 MiB kernel and 40 MB ramdisk",
        ));
    }

    if plan.needs_persistent_approval {
        plan.warnings.push(String::from(
            "persistent install is a separate approval (A5) from Louis",
        ));
    }

    if !plan.ok() {
        return plan;
    }

    plan.steps = preflight_steps();

    if let Some(rootfs) = &req.rootfs_image {
        plan.steps.push(format!(
            "userdata preparation: from RAM-booted recovery, format userdata after accepted wipe; adb push {} /data/rootfs.img",
            rootfs.display()
        ));
    }

    match req.mode {
        BootMode::RamBoot => plan.steps.push(format!(
            "fastboot boot {} (RAM only; one attempt per image; no retry; a crash follows the slot-wedge/misc runbook procedure)",
            req.boot_image.display()
        )),
        BootMode::WriteFastbootd => {
            plan.steps.push(String::from("reboot to fastbootd"));
            plan.steps
                .push(String::from("fastboot getvar is-userspace must report yes"));
            plan.steps.push(format!(
                "fastboot flash boot_a {}",
                req.boot_image.display()
            ));
            if let Some(dtbo) = &req.dtbo_image {
                plan.steps
                    .push(format!("fastboot flash dtbo_a {}", dtbo.display()));
            }
        }
        BootMode::WriteDd => {
            let boot_size = boot_size.expect("validated boot image has a size");
            plan.steps
                .extend(dd_steps(&req.boot_image, "boot_a", boot_size));

            if let (Some(dtbo), Some(size)) = (&req.dtbo_image, dtbo_size) {
                plan.steps.extend(dd_steps(dtbo, "dtbo_a", size));
            }
        }
    }

    // A RAM boot never writes dtbo_a, so there is nothing of it to roll back.
    plan.steps.push(rollback_step(
        req.dtbo_image.is_some() && !matches!(req.mode, BootMode::RamBoot),
    ));
    plan
}

/// Render a plan without executing any command.
pub fn render_plan(plan: &BootPlan) -> String {
    let mut lines = Vec::new();
    lines.extend(
        plan.refusals
            .iter()
            .map(|refusal| format!("REFUSED: {refusal}")),
    );
    lines.extend(
        plan.warnings
            .iter()
            .map(|warning| format!("WARNING: {warning}")),
    );
    lines.extend(
        plan.steps
            .iter()
            .enumerate()
            .map(|(index, step)| format!("{}. {step}", index + 1)),
    );
    lines.push(String::from("NOT EXECUTED: this is a plan only"));
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        manifest::{CaptureMode, ImageEntry, Manifest, Transport},
        sha256,
        validate::{verify_backup_dir, VerifiedBackup},
    };
    use std::{
        fs,
        path::Path,
        sync::atomic::{AtomicU64, Ordering},
        time::{SystemTime, UNIX_EPOCH},
    };

    const DEBUG_SHELL_TEXT: &str = "persistent install refused: this boot image carries the passwordless USB root shell and is for the first RAM test boot only (Louis, Dec 8 10:26 AM); it can never be written to boot_a";
    const STOCK_TEXT: &str = "persistent install refused: prove first that `fastboot boot` of the stock boot_a image comes up (a RAM boot, no writes); pass --stock-ram-boot-proven only after that";
    const REHEARSAL_TEXT: &str = "persistent install refused: the restore rehearsal must be completed first, then a separate yes from Louis; pass --restore-rehearsed only after both";
    const SHELL_REMOVED_TEXT: &str = "persistent install refused: the OPOS image's passwordless USB root shell must be REMOVED (not disabled) first (Louis, Dec 8 10:26 AM: keep it for the first RAM test boot only; remove it before any permanent install); confirm the image sign-off says it is removed, then pass --debug-shell-removed";
    const RAM_BOOT_WARNING_TEXT: &str = "this image may keep a passwordless USB root shell on the cable: accepted for the first RAM test boot only (Louis, Dec 8 10:26 AM); it must be removed before any persistent install";

    const PERSISTENT_MODES: [BootMode; 2] = [BootMode::WriteFastbootd, BootMode::WriteDd];
    const RECORD_LINES: [&str; 3] = [
        "INITRAMFS_DEBUG_SHELL=enabled-ram-test-only",
        "purpose=ram-test",
        "persistent_install=forbidden",
    ];

    static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let sequence = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let path = std::env::temp_dir().join(format!("opos-duo-bootplan-{nanos}-{sequence}"));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn write_image(path: &Path, bytes: usize) {
        fs::write(path, vec![7_u8; bytes]).unwrap();
    }

    fn backup(temp: &TempDir, omit_dtbo_b: bool) -> VerifiedBackup {
        let dir = temp.0.join("backup");
        fs::create_dir(&dir).unwrap();
        let names = if omit_dtbo_b {
            vec!["boot_a", "boot_b", "dtbo_a"]
        } else {
            vec!["boot_a", "boot_b", "dtbo_a", "dtbo_b"]
        };

        let images = names
            .into_iter()
            .map(|name| {
                let file = format!("{name}.img");
                let path = dir.join(&file);
                write_image(&path, 4096 * 8);
                ImageEntry {
                    name: String::from(name),
                    file,
                    size: 4096 * 8,
                    sha256: sha256::sha256_file(&path).unwrap().0,
                    captured_utc: String::from("2024-01-01T00:00:00Z"),
                    mode: CaptureMode::RamBoot,
                }
            })
            .collect();

        let manifest = Manifest {
            created_utc: String::from("2024-01-01T00:00:00Z"),
            android_build: String::from("test"),
            bootloader: String::from("test"),
            active_slot: String::from("a"),
            mode: CaptureMode::RamBoot,
            transport: Transport::Ingest,
            images,
            extra_files: Vec::new(),
            recovery_image: None,
        };

        crate::validate::write_manifest(&dir, &manifest).unwrap();
        verify_backup_dir(&dir, None, &Vec::new(), false).unwrap()
    }

    fn request(temp: &TempDir, mode: BootMode) -> BootRequest {
        let boot_image = temp.0.join("boot.img");
        write_image(&boot_image, 4096);
        BootRequest {
            mode,
            boot_image,
            dtbo_image: None,
            rootfs_image: None,
            extra_files: Vec::new(),
            flags: Vec::new(),
            debug_shell_removed: false,
            restore_rehearsed: false,
            stock_ram_boot_proven: false,
            debug_shell_boot_shas: Vec::new(),
            userdata_wipe_ack: false,
            userdata_size: None,
            max_download_size: 4096 * 16,
        }
    }

    fn persistent_request(temp: &TempDir, mode: BootMode) -> BootRequest {
        let mut req = request(temp, mode);
        req.debug_shell_removed = true;
        req.restore_rehearsed = true;
        req.stock_ram_boot_proven = true;
        req
    }

    fn test_record_path(req: &BootRequest) -> PathBuf {
        super::record_path(&req.boot_image).unwrap()
    }

    fn boot_sha(req: &BootRequest) -> String {
        sha256::sha256_file(&req.boot_image).unwrap().0
    }

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| String::from(*item)).collect()
    }

    fn plan_boot(req: &BootRequest, backup: &VerifiedBackup) -> BootPlan {
        super::plan_boot(req, Some(backup))
    }

    #[test]
    fn fastboot_modes_refuse_boot_image_exceeding_max_download_size() {
        let temp = TempDir::new();
        let mut req = request(&temp, BootMode::RamBoot);
        req.max_download_size = 2048;

        let plan = super::plan_boot(&req, None);
        assert!(!plan.ok());
        assert_eq!(
            plan.refusals,
            vec![String::from(
                "boot image exceeds the fastboot max download size of 2048 bytes"
            )]
        );
    }

    #[test]
    fn write_fastbootd_refuses_dtbo_image_exceeding_max_download_size() {
        let temp = TempDir::new();
        let verified = backup(&temp, false);
        let mut req = persistent_request(&temp, BootMode::WriteFastbootd);
        let dtbo = temp.0.join("dtbo.img");
        write_image(&dtbo, 8192);
        req.dtbo_image = Some(dtbo);
        req.max_download_size = 4096;

        let plan = plan_boot(&req, &verified);
        assert!(plan.refusals.contains(&String::from(
            "dtbo image exceeds the fastboot max download size of 4096 bytes"
        )));
    }

    #[test]
    fn write_dd_is_not_limited_by_max_download_size() {
        let temp = TempDir::new();
        let verified = backup(&temp, false);
        let mut req = persistent_request(&temp, BootMode::WriteDd);
        req.max_download_size = 2048;

        let plan = plan_boot(&req, &verified);
        assert!(!plan
            .refusals
            .iter()
            .any(|refusal| refusal.contains("max download size")));
    }

    #[test]
    fn ram_boot_does_not_check_unused_dtbo_against_max_download_size() {
        let temp = TempDir::new();
        let mut req = request(&temp, BootMode::RamBoot);
        let dtbo = temp.0.join("dtbo.img");
        write_image(&dtbo, 8192);
        req.dtbo_image = Some(dtbo);
        req.max_download_size = 4096;

        let plan = super::plan_boot(&req, None);
        assert_eq!(
            plan.refusals,
            vec![String::from("RAM boot cannot apply a separate dtbo image")]
        );
    }

    #[test]
    fn zero_max_download_size_gives_one_refusal() {
        let temp = TempDir::new();
        let mut req = request(&temp, BootMode::RamBoot);
        req.max_download_size = 0;

        let plan = super::plan_boot(&req, None);
        assert_eq!(
            plan.refusals,
            vec![String::from("max download size is unknown or zero")]
        );
    }

    #[test]
    fn ram_boot_refuses_a_dtbo_image() {
        let temp = TempDir::new();
        let verified = backup(&temp, false);
        let mut req = request(&temp, BootMode::RamBoot);
        let dtbo = temp.0.join("dtbo.img");
        write_image(&dtbo, 4096);
        req.dtbo_image = Some(dtbo);

        for plan in [plan_boot(&req, &verified), super::plan_boot(&req, None)] {
            assert!(!plan.ok());
            assert_eq!(
                plan.refusals,
                vec![String::from("RAM boot cannot apply a separate dtbo image")]
            );
            assert!(plan.steps.is_empty());
        }
    }

    #[test]
    fn ram_boot_dtbo_image_gives_one_refusal_whatever_the_path() {
        let temp = TempDir::new();
        let verified = backup(&temp, false);
        let empty = temp.0.join("empty-dtbo.img");
        write_image(&empty, 0);
        let oversized = temp.0.join("big-dtbo.img");
        write_image(&oversized, 4096 * 20);
        let missing = temp.0.join("missing-dtbo.img");

        for dtbo in [missing, empty, oversized, temp.0.clone()] {
            let mut req = request(&temp, BootMode::RamBoot);
            req.max_download_size = 4096 * 32;
            req.dtbo_image = Some(dtbo);
            for plan in [plan_boot(&req, &verified), super::plan_boot(&req, None)] {
                assert_eq!(
                    plan.refusals,
                    vec![String::from("RAM boot cannot apply a separate dtbo image")]
                );
                assert!(plan.steps.is_empty());
            }
        }
    }

    #[test]
    fn ram_boot_dtbo_image_larger_than_dtbo_a_gives_one_refusal_with_backup() {
        let temp = TempDir::new();
        let verified = backup(&temp, false);
        let mut req = request(&temp, BootMode::RamBoot);
        let dtbo = temp.0.join("big-dtbo.img");
        write_image(&dtbo, 4096 * 9);
        req.dtbo_image = Some(dtbo);
        req.max_download_size = 4096 * 32;

        let plan = plan_boot(&req, &verified);
        assert_eq!(
            plan.refusals,
            vec![String::from("RAM boot cannot apply a separate dtbo image")]
        );
        assert!(plan.steps.is_empty());
    }

    #[test]
    fn preflight_detects_vbmeta_files_and_flags() {
        assert!(vbmeta_preflight(
            &[PathBuf::from("boot.img"), PathBuf::from("rootfs.img")],
            &[]
        )
        .is_ok());

        let file_error = vbmeta_preflight(&[PathBuf::from("vbmeta.img")], &[]).unwrap_err();
        assert_eq!(
            file_error,
            "STOP: the OPOS image needs a vbmeta change (vbmeta.img). This tool never writes vbmeta. Flag it to Surface Duo Bot and do nothing else."
        );

        assert!(vbmeta_preflight(&[PathBuf::from("VBMETA_system.img")], &[]).is_err());

        for flag in ["--disable-verity", "--avb-custom-key"] {
            assert!(vbmeta_preflight(&[], &[String::from(flag)]).is_err());
        }
    }

    #[test]
    fn ram_boot_plan_is_non_persistent_and_rendered() {
        let temp = TempDir::new();
        let verified = backup(&temp, false);
        let plan = plan_boot(&request(&temp, BootMode::RamBoot), &verified);

        assert!(plan.ok());
        assert!(plan.steps.iter().any(|step| step.contains("fastboot boot")));
        assert!(!plan
            .steps
            .iter()
            .any(|step| step.contains("fastboot flash")));
        assert!(plan.steps.last().unwrap().starts_with("rollback:"));
        assert!(render_plan(&plan).ends_with("NOT EXECUTED: this is a plan only"));

        for step in &plan.steps {
            for forbidden in ["flashing", "vbmeta", "lock", "xbl"] {
                assert!(!step.contains(forbidden));
            }
        }
    }

    #[test]
    fn current_slot_preflight_step_text_is_exact() {
        let temp = TempDir::new();
        let verified = backup(&temp, false);

        let ram = plan_boot(&request(&temp, BootMode::RamBoot), &verified);
        assert!(ram.ok());
        assert_eq!(
            ram.steps[0],
            "preflight: fastboot getvar current-slot must report a; if it reports b, STOP and escalate to Louis (never change the slot)"
        );

        for mode in PERSISTENT_MODES {
            let plan = plan_boot(&persistent_request(&temp, mode), &verified);
            assert!(plan.ok());
            assert_eq!(
                plan.steps[0],
                "preflight: fastboot getvar current-slot must report a; if it reports b, STOP and escalate to Louis (never change the slot)"
            );
        }
    }

    #[test]
    fn vbmeta_extra_stops_planning_before_all_other_checks() {
        let temp = TempDir::new();
        let verified = backup(&temp, true);
        let mut req = request(&temp, BootMode::WriteDd);
        req.extra_files.push(temp.0.join("vbmeta.img"));
        req.debug_shell_boot_shas
            .push(boot_sha(&req).to_ascii_uppercase());
        req.max_download_size = 0;

        let plan = plan_boot(&req, &verified);
        assert_eq!(
            plan.refusals,
            vec![vbmeta_message(req.extra_files[0].display())]
        );
        assert!(plan.steps.is_empty());
        assert!(plan.warnings.is_empty());
        assert!(!plan.needs_persistent_approval);
    }

    #[test]
    fn vbmeta_wins_alone_over_shell_rehearsal_and_debug_shell_image() {
        let temp = TempDir::new();
        let verified = backup(&temp, false);

        for mode in PERSISTENT_MODES {
            // All three persistent triggers are present: shell not removed, no rehearsal,
            // and a debug-shell boot image by both hash and record.
            let mut req = request(&temp, mode);
            req.debug_shell_boot_shas.push(boot_sha(&req));
            fs::write(test_record_path(&req), "purpose=ram-test\n").unwrap();
            req.flags.push(String::from("--disable-verity"));

            let plan = plan_boot(&req, &verified);
            assert_eq!(plan.refusals, vec![vbmeta_message("--disable-verity")]);
            assert!(plan.steps.is_empty());
            assert!(plan.warnings.is_empty());
            assert!(!plan.needs_persistent_approval);

            // The same holds for a vbmeta file among the extra files.
            let mut file_req = request(&temp, mode);
            file_req.debug_shell_boot_shas.push(boot_sha(&file_req));
            file_req.extra_files.push(temp.0.join("vbmeta_a.img"));

            let file_plan = plan_boot(&file_req, &verified);
            assert_eq!(
                file_plan.refusals,
                vec![vbmeta_message(file_req.extra_files[0].display())]
            );
            assert!(file_plan.steps.is_empty());

            fs::remove_file(test_record_path(&req)).unwrap();
        }
    }

    #[test]
    fn persistent_modes_require_shell_removal_and_restore_rehearsal() {
        let temp = TempDir::new();
        let verified = backup(&temp, false);

        for mode in PERSISTENT_MODES {
            let mut req = request(&temp, mode);
            let refused = plan_boot(&req, &verified);
            assert_eq!(
                refused.refusals,
                vec![
                    String::from(DEBUG_SHELL_REMOVED_REFUSAL),
                    String::from(RESTORE_REHEARSAL_REFUSAL),
                    String::from(STOCK_RAM_BOOT_REFUSAL)
                ]
            );
            assert!(refused.steps.is_empty());

            req.debug_shell_removed = true;
            let rehearsal_refused = plan_boot(&req, &verified);
            assert_eq!(
                rehearsal_refused.refusals,
                vec![
                    String::from(RESTORE_REHEARSAL_REFUSAL),
                    String::from(STOCK_RAM_BOOT_REFUSAL)
                ]
            );
            assert!(rehearsal_refused.steps.is_empty());

            req.restore_rehearsed = true;
            req.stock_ram_boot_proven = true;
            req.stock_ram_boot_proven = true;
            let accepted = plan_boot(&req, &verified);
            assert!(accepted.ok());
            assert!(!accepted.steps.is_empty());
            assert!(accepted.needs_persistent_approval);
        }
    }

    #[test]
    fn restore_rehearsal_gate_refuses_without_flag_and_accepts_with_it() {
        let temp = TempDir::new();
        let verified = backup(&temp, false);

        for mode in PERSISTENT_MODES {
            let mut req = request(&temp, mode);
            req.debug_shell_removed = true;

            let refused = plan_boot(&req, &verified);
            assert_eq!(refused.refusals, strings(&[REHEARSAL_TEXT, STOCK_TEXT]));
            assert!(refused.steps.is_empty());
            assert!(refused.needs_persistent_approval);

            req.restore_rehearsed = true;
            req.stock_ram_boot_proven = true;
            req.stock_ram_boot_proven = true;
            let accepted = plan_boot(&req, &verified);
            assert!(accepted.ok());
            assert!(!accepted.steps.is_empty());
            assert!(accepted.steps.last().unwrap().starts_with("rollback:"));
        }
    }

    #[test]
    fn restore_rehearsal_alone_does_not_lift_shell_removal_refusal() {
        let temp = TempDir::new();
        let verified = backup(&temp, false);

        for mode in PERSISTENT_MODES {
            let mut req = request(&temp, mode);
            req.restore_rehearsed = true;
            req.stock_ram_boot_proven = true;
            req.stock_ram_boot_proven = true;

            let plan = plan_boot(&req, &verified);
            assert_eq!(plan.refusals, strings(&[SHELL_REMOVED_TEXT]));
            assert!(plan.steps.is_empty());
        }
    }

    #[test]
    fn ram_boot_does_not_need_restore_rehearsal_or_shell_removal() {
        let temp = TempDir::new();
        let verified = backup(&temp, false);
        let req = request(&temp, BootMode::RamBoot);
        assert!(!req.restore_rehearsed);
        assert!(!req.debug_shell_removed);

        let plan = plan_boot(&req, &verified);
        assert!(plan.ok());
        assert!(!plan.needs_persistent_approval);
        assert_eq!(plan.warnings, strings(&[RAM_BOOT_WARNING_TEXT]));
    }

    #[test]
    fn listed_debug_shell_sha_refuses_even_with_removal_and_rehearsal_flags() {
        let temp = TempDir::new();
        let verified = backup(&temp, false);

        for mode in PERSISTENT_MODES {
            let mut req = persistent_request(&temp, mode);
            assert!(req.debug_shell_removed);
            assert!(req.restore_rehearsed);
            let actual = boot_sha(&req);
            assert_eq!(actual, actual.to_ascii_lowercase());
            req.debug_shell_boot_shas.push(actual);

            let plan = plan_boot(&req, &verified);
            assert_eq!(plan.refusals, strings(&[DEBUG_SHELL_TEXT]));
            assert!(plan.steps.is_empty());
        }
    }

    #[test]
    fn debug_shell_hash_refuses_persistent_modes_case_insensitively() {
        let temp = TempDir::new();
        let verified = backup(&temp, false);

        for mode in PERSISTENT_MODES {
            let mut req = persistent_request(&temp, mode);
            let actual = boot_sha(&req);
            req.debug_shell_boot_shas.push(actual.to_ascii_uppercase());

            let plan = plan_boot(&req, &verified);
            assert_eq!(plan.refusals, vec![String::from(DEBUG_SHELL_REFUSAL)]);
            assert!(plan.steps.is_empty());
        }
    }

    #[test]
    fn debug_shell_sha_is_found_among_other_listed_shas() {
        let temp = TempDir::new();
        let verified = backup(&temp, false);

        for mode in PERSISTENT_MODES {
            let mut req = persistent_request(&temp, mode);
            let actual = boot_sha(&req);
            req.debug_shell_boot_shas.push("0".repeat(64));
            req.debug_shell_boot_shas.push(actual);
            req.debug_shell_boot_shas.push("f".repeat(64));

            let plan = plan_boot(&req, &verified);
            assert_eq!(plan.refusals, strings(&[DEBUG_SHELL_TEXT]));
            assert!(plan.steps.is_empty());
        }
    }

    #[test]
    fn unrelated_listed_sha_does_not_refuse() {
        let temp = TempDir::new();
        let verified = backup(&temp, false);

        for mode in PERSISTENT_MODES {
            let mut req = persistent_request(&temp, mode);
            req.debug_shell_boot_shas.push("0".repeat(64));

            let plan = plan_boot(&req, &verified);
            assert!(plan.ok());
            assert!(!plan.steps.is_empty());
        }
    }

    #[test]
    fn known_debug_shell_constant_is_lowercase_hex() {
        assert_eq!(KNOWN_DEBUG_SHELL_BOOT_SHA256.len(), 64);
        assert!(KNOWN_DEBUG_SHELL_BOOT_SHA256
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')));
    }

    #[test]
    fn debug_shell_record_lines_refuse_persistent_modes() {
        let temp = TempDir::new();
        let verified = backup(&temp, false);

        for line in RECORD_LINES {
            for mode in PERSISTENT_MODES {
                let req = persistent_request(&temp, mode);
                fs::write(test_record_path(&req), format!("{line}\r\n")).unwrap();

                let plan = plan_boot(&req, &verified);
                assert_eq!(plan.refusals, vec![String::from(DEBUG_SHELL_REFUSAL)]);
                assert!(plan.steps.is_empty());
                fs::remove_file(test_record_path(&req)).unwrap();
            }
        }
    }

    #[test]
    fn debug_shell_record_line_is_found_among_other_lines() {
        let temp = TempDir::new();
        let verified = backup(&temp, false);

        for line in RECORD_LINES {
            for mode in PERSISTENT_MODES {
                let req = persistent_request(&temp, mode);

                // Unix line endings, surrounded by unrelated lines.
                fs::write(
                    test_record_path(&req),
                    format!("flashed=no\n{line}\nnote=first boot\n"),
                )
                .unwrap();
                let plan = plan_boot(&req, &verified);
                assert_eq!(plan.refusals, strings(&[DEBUG_SHELL_TEXT]));
                assert!(plan.steps.is_empty());

                // Last line without a trailing newline.
                fs::write(test_record_path(&req), format!("flashed=no\r\n{line}")).unwrap();
                let plan = plan_boot(&req, &verified);
                assert_eq!(plan.refusals, strings(&[DEBUG_SHELL_TEXT]));
                assert!(plan.steps.is_empty());

                fs::remove_file(test_record_path(&req)).unwrap();
            }
        }
    }

    #[test]
    fn debug_shell_record_is_named_after_the_boot_image_file() {
        let temp = TempDir::new();
        let req = request(&temp, BootMode::RamBoot);

        assert_eq!(
            test_record_path(&req),
            temp.0.join("boot.img.boot-record.txt")
        );
    }

    #[test]
    fn debug_shell_removed_flag_does_not_lift_record_refusal() {
        let temp = TempDir::new();
        let verified = backup(&temp, false);

        for mode in PERSISTENT_MODES {
            let req = persistent_request(&temp, mode);
            assert!(req.debug_shell_removed);
            fs::write(
                test_record_path(&req),
                "INITRAMFS_DEBUG_SHELL=enabled-ram-test-only\n",
            )
            .unwrap();

            let plan = plan_boot(&req, &verified);
            assert_eq!(plan.refusals, strings(&[DEBUG_SHELL_TEXT]));
            assert!(plan.steps.is_empty());
            fs::remove_file(test_record_path(&req)).unwrap();
        }
    }

    #[test]
    fn unrelated_debug_shell_record_does_not_refuse() {
        let temp = TempDir::new();
        let verified = backup(&temp, false);
        let req = persistent_request(&temp, BootMode::WriteFastbootd);
        fs::write(test_record_path(&req), "flashed=no\n").unwrap();

        assert!(plan_boot(&req, &verified).ok());
    }

    #[test]
    fn unrelated_record_lines_do_not_refuse_either_persistent_mode() {
        let temp = TempDir::new();
        let verified = backup(&temp, false);

        for mode in PERSISTENT_MODES {
            let req = persistent_request(&temp, mode);
            fs::write(
                test_record_path(&req),
                "flashed=no\r\npurpose=ram-test-extra\n# persistent_install=forbidden\nINITRAMFS_DEBUG_SHELL=removed\n",
            )
            .unwrap();

            let plan = plan_boot(&req, &verified);
            assert!(plan.ok());
            assert!(!plan.steps.is_empty());
            fs::remove_file(test_record_path(&req)).unwrap();
        }
    }

    #[test]
    fn missing_debug_shell_record_does_not_refuse() {
        let temp = TempDir::new();
        let verified = backup(&temp, false);

        for mode in PERSISTENT_MODES {
            let req = persistent_request(&temp, mode);
            assert!(!test_record_path(&req).exists());

            let plan = plan_boot(&req, &verified);
            assert!(plan.ok());
            assert!(!plan.steps.is_empty());
        }
    }

    #[test]
    fn unreadable_debug_shell_record_refuses() {
        let temp = TempDir::new();
        let verified = backup(&temp, false);
        let req = persistent_request(&temp, BootMode::WriteFastbootd);
        fs::create_dir(test_record_path(&req)).unwrap();

        assert_eq!(
            plan_boot(&req, &verified).refusals,
            vec![String::from(DEBUG_SHELL_REFUSAL)]
        );
    }

    #[test]
    fn directory_record_refuses_both_persistent_modes() {
        let temp = TempDir::new();
        let verified = backup(&temp, false);

        for mode in PERSISTENT_MODES {
            let req = persistent_request(&temp, mode);
            fs::create_dir(test_record_path(&req)).unwrap();

            let plan = plan_boot(&req, &verified);
            assert_eq!(plan.refusals, strings(&[DEBUG_SHELL_TEXT]));
            assert!(plan.steps.is_empty());
            fs::remove_dir(test_record_path(&req)).unwrap();
        }
    }

    #[test]
    fn ram_boot_ignores_debug_shell_record() {
        let temp = TempDir::new();
        let verified = backup(&temp, false);
        let req = request(&temp, BootMode::RamBoot);
        fs::write(
            test_record_path(&req),
            "INITRAMFS_DEBUG_SHELL=enabled-ram-test-only\n",
        )
        .unwrap();

        let plan = plan_boot(&req, &verified);
        assert!(plan.ok());
        assert!(plan
            .warnings
            .iter()
            .any(|warning| warning.contains("root shell")));
    }

    #[test]
    fn ram_boot_plans_with_any_debug_shell_marker_and_keeps_its_warning() {
        let temp = TempDir::new();
        let verified = backup(&temp, false);

        for line in RECORD_LINES {
            let mut req = request(&temp, BootMode::RamBoot);
            req.debug_shell_boot_shas.push(boot_sha(&req));
            fs::write(test_record_path(&req), format!("{line}\n")).unwrap();

            let plan = plan_boot(&req, &verified);
            assert!(plan.ok());
            assert!(plan.refusals.is_empty());
            assert!(!plan.needs_persistent_approval);
            assert_eq!(plan.warnings, strings(&[RAM_BOOT_WARNING_TEXT]));
            assert!(plan.steps.iter().any(|step| step.contains("fastboot boot")));
            fs::remove_file(test_record_path(&req)).unwrap();
        }

        let req = request(&temp, BootMode::RamBoot);
        fs::create_dir(test_record_path(&req)).unwrap();
        let plan = plan_boot(&req, &verified);
        assert!(plan.ok());
        assert_eq!(plan.warnings, strings(&[RAM_BOOT_WARNING_TEXT]));
    }

    #[test]
    fn persistent_refusals_accumulate_in_required_order() {
        let temp = TempDir::new();
        let verified = backup(&temp, false);

        for mode in PERSISTENT_MODES {
            let mut req = request(&temp, mode);
            req.debug_shell_boot_shas.push(boot_sha(&req));

            let plan = plan_boot(&req, &verified);
            assert_eq!(
                plan.refusals,
                vec![
                    String::from(DEBUG_SHELL_REMOVED_REFUSAL),
                    String::from(RESTORE_REHEARSAL_REFUSAL),
                    String::from(STOCK_RAM_BOOT_REFUSAL),
                    String::from(DEBUG_SHELL_REFUSAL)
                ]
            );
            assert!(plan.steps.is_empty());
        }
    }

    #[test]
    fn all_three_triggers_accumulate_with_exact_texts_and_no_duplicates() {
        let temp = TempDir::new();
        let verified = backup(&temp, false);

        for mode in PERSISTENT_MODES {
            // Both the hash and the record mark the image; the refusal appears once.
            let mut req = request(&temp, mode);
            req.debug_shell_boot_shas.push(boot_sha(&req));
            req.debug_shell_boot_shas
                .push(boot_sha(&req).to_ascii_uppercase());
            fs::write(
                test_record_path(&req),
                "INITRAMFS_DEBUG_SHELL=enabled-ram-test-only\npurpose=ram-test\npersistent_install=forbidden\n",
            )
            .unwrap();

            let plan = plan_boot(&req, &verified);
            assert_eq!(
                plan.refusals,
                strings(&[
                    SHELL_REMOVED_TEXT,
                    REHEARSAL_TEXT,
                    STOCK_TEXT,
                    DEBUG_SHELL_TEXT
                ])
            );
            assert!(plan.steps.is_empty());
            assert_eq!(
                plan.refusals
                    .iter()
                    .filter(|refusal| *refusal == DEBUG_SHELL_TEXT)
                    .count(),
                1
            );

            // Rehearsal and debug-shell image only.
            req.debug_shell_removed = true;
            let plan = plan_boot(&req, &verified);
            assert_eq!(
                plan.refusals,
                strings(&[REHEARSAL_TEXT, STOCK_TEXT, DEBUG_SHELL_TEXT])
            );
            assert!(plan.steps.is_empty());

            // Shell removal and debug-shell image only.
            req.debug_shell_removed = false;
            req.restore_rehearsed = true;
            req.stock_ram_boot_proven = true;
            req.stock_ram_boot_proven = true;
            let plan = plan_boot(&req, &verified);
            assert_eq!(
                plan.refusals,
                strings(&[SHELL_REMOVED_TEXT, DEBUG_SHELL_TEXT])
            );
            assert!(plan.steps.is_empty());

            fs::remove_file(test_record_path(&req)).unwrap();
        }
    }

    #[test]
    fn record_trigger_accumulates_after_shell_and_rehearsal() {
        let temp = TempDir::new();
        let verified = backup(&temp, false);

        for mode in PERSISTENT_MODES {
            let req = request(&temp, mode);
            fs::write(test_record_path(&req), "persistent_install=forbidden\r\n").unwrap();

            let plan = plan_boot(&req, &verified);
            assert_eq!(
                plan.refusals,
                strings(&[
                    SHELL_REMOVED_TEXT,
                    REHEARSAL_TEXT,
                    STOCK_TEXT,
                    DEBUG_SHELL_TEXT
                ])
            );
            assert!(plan.steps.is_empty());
            fs::remove_file(test_record_path(&req)).unwrap();
        }
    }

    #[test]
    fn missing_boot_image_keeps_unreadable_refusal_without_debug_shell_refusal() {
        let temp = TempDir::new();
        let verified = backup(&temp, false);

        for mode in PERSISTENT_MODES {
            let mut req = persistent_request(&temp, mode);
            req.boot_image = temp.0.join("missing.img");

            let plan = plan_boot(&req, &verified);
            assert_eq!(plan.refusals.len(), 1);
            assert!(plan.refusals[0].contains("cannot inspect image"));
            assert!(!plan
                .refusals
                .iter()
                .any(|refusal| refusal == DEBUG_SHELL_TEXT));
            assert!(plan.steps.is_empty());
        }
    }

    #[test]
    fn oversized_boot_and_zero_size_images_are_refused() {
        let temp = TempDir::new();
        let verified = backup(&temp, false);

        let oversized = request(&temp, BootMode::RamBoot);
        write_image(&oversized.boot_image, 4096 * 8 + 1);
        assert!(!plan_boot(&oversized, &verified).ok());

        let empty = request(&temp, BootMode::RamBoot);
        fs::write(&empty.boot_image, []).unwrap();
        assert!(!plan_boot(&empty, &verified).ok());
    }

    #[test]
    fn rootfs_requires_acknowledgement_and_space() {
        let temp = TempDir::new();
        let verified = backup(&temp, false);
        let rootfs = temp.0.join("rootfs.img");
        write_image(&rootfs, 4096);

        let mut no_ack = request(&temp, BootMode::RamBoot);
        no_ack.rootfs_image = Some(rootfs.clone());
        no_ack.userdata_size = Some(8192);
        assert!(plan_boot(&no_ack, &verified)
            .refusals
            .iter()
            .any(|refusal| refusal == "userdata will be wiped: acknowledge it"));

        let mut too_large = request(&temp, BootMode::RamBoot);
        too_large.rootfs_image = Some(rootfs);
        too_large.userdata_wipe_ack = true;
        too_large.userdata_size = Some(1);
        assert!(!plan_boot(&too_large, &verified).ok());
    }

    #[test]
    fn ram_boot_does_not_require_a_backup_or_all_dump_entries() {
        let temp = TempDir::new();
        let req = request(&temp, BootMode::RamBoot);

        assert!(super::plan_boot(&req, None).ok());

        let incomplete = backup(&temp, true);
        assert!(super::plan_boot(&req, Some(&incomplete)).ok());
    }

    #[test]
    fn debug_shell_record_matching_ignores_case_spacing_and_bom() {
        let temp = TempDir::new();
        let verified = backup(&temp, false);
        let variants = [
            "purpose=ram-test ",
            "  purpose=ram-test",
            "PURPOSE=RAM-TEST",
            "purpose = ram-test",
            "\u{feff}purpose=ram-test",
            "Persistent_Install=Forbidden\t",
        ];
        for variant in variants {
            for mode in PERSISTENT_MODES {
                let req = persistent_request(&temp, mode);
                fs::write(test_record_path(&req), format!("{variant}\n")).unwrap();
                let plan = plan_boot(&req, &verified);
                assert_eq!(
                    plan.refusals,
                    vec![String::from(DEBUG_SHELL_REFUSAL)],
                    "{variant:?}"
                );
                fs::remove_file(test_record_path(&req)).unwrap();
            }
        }
    }

    #[test]
    fn missing_record_in_persistent_mode_warns_about_the_image_check() {
        let temp = TempDir::new();
        let verified = backup(&temp, false);
        for mode in PERSISTENT_MODES {
            let req = persistent_request(&temp, mode);
            let plan = plan_boot(&req, &verified);
            assert!(plan.ok(), "{:?}", plan.refusals);
            assert!(plan
                .warnings
                .iter()
                .any(|warning| warning.contains("check-persistent-image.sh")));
        }
    }

    #[test]
    fn dd_refuses_a_dtbo_image_that_is_not_a_multiple_of_4096() {
        let temp = TempDir::new();
        let verified = backup(&temp, false);
        let mut req = persistent_request(&temp, BootMode::WriteDd);
        let dtbo = temp.0.join("dtbo.img");
        write_image(&dtbo, 4096 + 1);
        req.dtbo_image = Some(dtbo.clone());
        let plan = plan_boot(&req, &verified);
        assert!(plan
            .refusals
            .iter()
            .any(|refusal| refusal.contains("dtbo image size must be a multiple of 4096")));

        write_image(&dtbo, 100);
        let plan = plan_boot(&req, &verified);
        assert!(!plan.ok());

        write_image(&dtbo, 4096 * 2);
        let plan = plan_boot(&req, &verified);
        assert!(plan.ok(), "{:?}", plan.refusals);
    }

    #[test]
    fn stock_ram_boot_proof_is_its_own_persistent_gate() {
        let temp = TempDir::new();
        let verified = backup(&temp, false);
        for mode in PERSISTENT_MODES {
            let mut req = persistent_request(&temp, mode);
            assert!(plan_boot(&req, &verified).ok());
            req.stock_ram_boot_proven = false;
            let plan = plan_boot(&req, &verified);
            assert_eq!(plan.refusals, strings(&[STOCK_TEXT]));
            assert!(plan.steps.is_empty());
        }
        let mut ram = request(&temp, BootMode::RamBoot);
        ram.stock_ram_boot_proven = false;
        assert!(plan_boot(&ram, &verified).ok());
    }

    #[test]
    fn persistent_modes_require_all_rollback_manifest_entries() {
        for name in DUMP_GATE_PARTITIONS {
            let temp = TempDir::new();
            let mut verified = backup(&temp, false);
            verified.manifest.images.retain(|entry| entry.name != name);
            for mode in PERSISTENT_MODES {
                let req = persistent_request(&temp, mode);
                let plan = plan_boot(&req, &verified);
                assert_eq!(
                    plan.refusals,
                    strings(&["verified backup lacks boot_a, dtbo_a, boot_b or dtbo_b; no rollback possible"]),
                    "{name}"
                );
            }
        }
    }

    #[test]
    fn persistent_modes_limit_targets_and_dd_requires_blocks() {
        let temp = TempDir::new();
        let verified = backup(&temp, false);

        let req = persistent_request(&temp, BootMode::WriteFastbootd);
        let fastbootd = plan_boot(&req, &verified);
        assert!(fastbootd.ok());
        assert!(fastbootd.needs_persistent_approval);

        for step in &fastbootd.steps {
            assert!(!step.contains("boot_b"));
            assert!(!step.contains("dtbo_b"));
            assert!(!step.contains("vbmeta"));
            assert!(!step.contains("userdata erase"));
        }

        let dd = persistent_request(&temp, BootMode::WriteDd);
        write_image(&dd.boot_image, 4097);
        assert!(plan_boot(&dd, &verified)
            .refusals
            .iter()
            .any(|refusal| refusal.contains("multiple of 4096")));
    }

    #[test]
    fn write_dd_plans_dtbo_with_exact_root_shell_commands() {
        let temp = TempDir::new();
        let verified = backup(&temp, false);
        let mut req = persistent_request(&temp, BootMode::WriteDd);
        let dtbo = temp.0.join("dtbo.img");
        write_image(&dtbo, 8192);
        req.dtbo_image = Some(dtbo.clone());

        let plan = plan_boot(&req, &verified);
        assert!(plan.ok());
        assert!(plan.steps.iter().any(|step| {
            step == &format!(
                "adb push {} /data/local/tmp/opos-restore.img",
                dtbo.display()
            )
        }));
        assert!(plan.steps.iter().any(|step| {
            step == "dd if=/data/local/tmp/opos-restore.img of=/dev/block/by-name/dtbo_a bs=4096 count=2 (from a root shell)"
        }));
        assert!(plan.steps.iter().any(|step| {
            step == &format!(
                "dd if=/dev/block/by-name/dtbo_a bs=4096 count=2 | sha256sum; compare with the host SHA-256 of {}",
                dtbo.display()
            )
        }));
    }

    #[test]
    fn dump_gate_accepts_matching_dumps_and_names_missing_entries() {
        let temp = TempDir::new();
        let verified = backup(&temp, false);
        assert!(check_dump_gate(&verified).is_ok());

        for name in DUMP_GATE_PARTITIONS {
            let temp = TempDir::new();
            let mut incomplete = backup(&temp, false);
            incomplete
                .manifest
                .images
                .retain(|entry| entry.name != name);
            let refusal = check_dump_gate(&incomplete).unwrap_err();
            assert!(refusal.contains(name));
        }
    }

    #[test]
    fn dump_gate_refuses_changed_or_deleted_dumps() {
        for name in DUMP_GATE_PARTITIONS {
            let temp = TempDir::new();
            let verified = backup(&temp, false);
            let entry = verified.manifest.image(name).unwrap();
            let path = verified.dir.join(&entry.file);

            fs::remove_file(&path).unwrap();
            assert!(check_dump_gate(&verified).unwrap_err().contains(name));

            write_image(&path, 1);
            assert!(check_dump_gate(&verified).unwrap_err().contains(name));

            write_image(&path, entry.size as usize);
            let mut bytes = fs::read(&path).unwrap();
            bytes[0] ^= 1;
            fs::write(&path, bytes).unwrap();
            assert!(check_dump_gate(&verified).unwrap_err().contains(name));
        }
    }

    #[test]
    fn persistent_modes_require_a_verified_backup() {
        let temp = TempDir::new();
        for mode in PERSISTENT_MODES {
            let req = persistent_request(&temp, mode);
            let plan = super::plan_boot(&req, None);
            assert_eq!(
                plan.refusals,
                strings(&[
                    "persistent install refused: a verified backup holding boot_a, boot_b, dtbo_a and dtbo_b dumps is required; take the read-only dumps first"
                ])
            );
            assert!(plan.steps.is_empty());
            assert!(plan.warnings.is_empty());
            assert!(!plan.needs_persistent_approval);
        }
    }

    #[test]
    fn persistent_modes_refuse_each_changed_rollback_dump() {
        for mode in PERSISTENT_MODES {
            for name in DUMP_GATE_PARTITIONS {
                let temp = TempDir::new();
                let verified = backup(&temp, false);
                let entry = verified.manifest.image(name).unwrap();
                let path = verified.dir.join(&entry.file);
                let req = persistent_request(&temp, mode);

                fs::remove_file(&path).unwrap();
                let plan = super::plan_boot(&req, Some(&verified));
                assert!(!plan.ok());
                assert_eq!(plan.refusals.len(), 1);
                assert!(plan.refusals[0].contains(name));

                write_image(&path, 1);
                let plan = super::plan_boot(&req, Some(&verified));
                assert!(!plan.ok());
                assert_eq!(plan.refusals.len(), 1);
                assert!(plan.refusals[0].contains(name));

                write_image(&path, entry.size as usize);
                let mut bytes = fs::read(&path).unwrap();
                bytes[0] ^= 1;
                fs::write(&path, bytes).unwrap();
                let plan = super::plan_boot(&req, Some(&verified));
                assert!(!plan.ok());
                assert_eq!(plan.refusals.len(), 1);
                assert!(plan.refusals[0].contains(name));
            }
        }
    }
}
