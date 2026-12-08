// SPDX-License-Identifier: GPL-3.0-or-later

//! First-boot planning for OPOS Duo research section 2.1 (RAM boot, fastbootd/dd, AVB gap).
//! Safety constraints follow OPOS Duo research section 2.3 (risks).

use crate::{safety, validate::VerifiedBackup};
use std::{
    fs,
    path::{Path, PathBuf},
};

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

fn required_backup_missing(backup: &VerifiedBackup) -> Option<String> {
    ["boot_a", "dtbo_a", "boot_b", "dtbo_b"]
        .iter()
        .any(|name| backup.manifest.image(name).is_none())
        .then(|| {
            "verified backup lacks boot_a, dtbo_a, boot_b or dtbo_b; no rollback possible".into()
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
        "preflight: fastboot getvar current-slot must report a; if b, fastboot set_active a and re-read"
            .into(),
        "preflight: battery must be at least 50 percent".into(),
        "preflight: misc must be Clean or ParkingBrake; run opos-duo misc-check".into(),
        "preflight: verified backup manifest must be unchanged".into(),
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

/// Create a pure, non-executing first-boot plan.
pub fn plan_boot(req: &BootRequest, backup: &VerifiedBackup) -> BootPlan {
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

    if let Some(refusal) = required_backup_missing(backup) {
        return BootPlan {
            steps: Vec::new(),
            warnings: Vec::new(),
            refusals: vec![refusal],
            needs_persistent_approval: false,
        };
    }

    let mut plan = BootPlan {
        steps: Vec::new(),
        warnings: Vec::new(),
        refusals: Vec::new(),
        needs_persistent_approval: matches!(req.mode, BootMode::WriteFastbootd | BootMode::WriteDd),
    };

    match req.mode {
        BootMode::RamBoot => plan.warnings.push(
            "this image may keep a passwordless USB root shell on the cable: accepted for the first RAM test boot only (Louis, Dec 8 10:26 AM); it must be removed before any persistent install".into(),
        ),
        BootMode::WriteFastbootd | BootMode::WriteDd if !req.debug_shell_removed => {
            plan.refusals.push(
                "persistent install refused: the OPOS image's passwordless USB root shell must be REMOVED (not disabled) first (Louis, Dec 8 10:26 AM: keep it for the first RAM test boot only; remove it before any permanent install); confirm the image sign-off says it is removed, then pass --debug-shell-removed".into(),
            );
        }
        _ => {}
    }

    let boot_size = match image_size(&req.boot_image) {
        Ok(size) => Some(size),
        Err(refusal) => {
            plan.refusals.push(refusal);
            None
        }
    };

    let dtbo_size = match req.dtbo_image.as_deref().map(image_size).transpose() {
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
            .push("max download size is unknown or zero".into());
    }

    if let Some(size) = boot_size {
        let partition_size = backup.manifest.image("boot_a").map(|entry| entry.size);
        if let Err(refusal) = safety::check_image_fits("boot_a", size, partition_size) {
            plan.refusals.push(refusal);
        }
    }

    if let Some(size) = dtbo_size {
        let partition_size = backup.manifest.image("dtbo_a").map(|entry| entry.size);
        if let Err(refusal) = safety::check_image_fits("dtbo_a", size, partition_size) {
            plan.refusals.push(refusal);
        }
    }

    if let Some(size) = rootfs_size {
        if !req.userdata_wipe_ack {
            plan.refusals
                .push("userdata will be wiped: acknowledge it".into());
        }

        match req.userdata_size {
            Some(userdata_size) if size > userdata_size => plan.refusals.push(format!(
                "rootfs image {size} bytes exceeds userdata {userdata_size} bytes"
            )),
            Some(_) => {}
            None => plan.refusals.push("userdata size is unknown".into()),
        }

        if size > req.max_download_size {
            plan.warnings.push(
                "not applicable: the rootfs goes over adb push, not fastboot download".into(),
            );
        }
    }

    if matches!(req.mode, BootMode::WriteDd) {
        for (label, size) in [("boot", boot_size), ("dtbo", dtbo_size)] {
            if let Some(size) = size {
                if size % 4096 != 0 {
                    plan.refusals.push(format!(
                        "dd {label} image size must be a multiple of 4096 bytes"
                    ));
                } else if size / 4096 > 24576 {
                    plan.refusals.push(format!(
                        "dd {label} image exceeds 24576 blocks of 4096 bytes"
                    ));
                }
            }
        }
    }

    if matches!(req.mode, BootMode::RamBoot)
        && boot_size.is_some_and(|size| size > 60 * 1024 * 1024)
    {
        plan.warnings.push(
            "RAM boot image exceeds 60 MiB; ABL limit is about 60 MiB kernel and 40 MB ramdisk"
                .into(),
        );
    }

    if plan.needs_persistent_approval {
        plan.warnings
            .push("persistent install is a separate approval (A5) from Louis".into());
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
            plan.steps.push("reboot to fastbootd".into());
            plan.steps
                .push("fastboot getvar is-userspace must report yes".into());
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

    plan.steps.push(rollback_step(req.dtbo_image.is_some()));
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
    lines.push("NOT EXECUTED: this is a plan only".into());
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
                    name: name.into(),
                    file,
                    size: 4096 * 8,
                    sha256: sha256::sha256_file(&path).unwrap().0,
                    captured_utc: "2024-01-01T00:00:00Z".into(),
                    mode: CaptureMode::RamBoot,
                }
            })
            .collect();

        let manifest = Manifest {
            created_utc: "2024-01-01T00:00:00Z".into(),
            android_build: "test".into(),
            bootloader: "test".into(),
            active_slot: "a".into(),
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
            userdata_wipe_ack: false,
            userdata_size: None,
            max_download_size: 4096 * 16,
        }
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

        let uppercase_error =
            vbmeta_preflight(&[PathBuf::from("VBMETA_system.img")], &[]).unwrap_err();
        assert!(uppercase_error.starts_with("STOP:"));

        let flag_error = vbmeta_preflight(&[], &["--disable-verity".into()]).unwrap_err();
        assert_eq!(
            flag_error,
            "STOP: the OPOS image needs a vbmeta change (--disable-verity). This tool never writes vbmeta. Flag it to Surface Duo Bot and do nothing else."
        );

        for flag in [
            "--disable_verity",
            "--disable_verification",
            "vbmeta-something",
            "avb_key",
            "--avb-custom-key",
        ] {
            assert!(vbmeta_preflight(&[], &[flag.into()]).is_err());
        }
    }

    #[test]
    fn ram_boot_plan_is_non_persistent_and_rendered() {
        let temp = TempDir::new();
        let verified = backup(&temp, false);
        let plan = plan_boot(&request(&temp, BootMode::RamBoot), &verified);

        assert!(plan.ok());
        assert_eq!(plan.warnings, [
            "this image may keep a passwordless USB root shell on the cable: accepted for the first RAM test boot only (Louis, Dec 8 10:26 AM); it must be removed before any persistent install"
        ]);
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
    fn vbmeta_extra_stops_planning_before_all_other_checks() {
        let temp = TempDir::new();
        let verified = backup(&temp, true);
        for mode in [
            BootMode::RamBoot,
            BootMode::WriteFastbootd,
            BootMode::WriteDd,
        ] {
            let mut req = request(&temp, mode);
            req.extra_files.push(temp.0.join("vbmeta.img"));
            fs::remove_file(&req.boot_image).unwrap();
            req.max_download_size = 0;

            let plan = plan_boot(&req, &verified);
            assert_eq!(
                plan.refusals,
                [vbmeta_message(req.extra_files[0].display())]
            );
            assert!(plan.steps.is_empty());
            assert!(plan.warnings.is_empty());
            assert!(!plan.needs_persistent_approval);
        }
    }

    #[test]
    fn persistent_modes_require_debug_shell_removed_signoff() {
        let temp = TempDir::new();
        let verified = backup(&temp, false);
        for mode in [BootMode::WriteFastbootd, BootMode::WriteDd] {
            let mut req = request(&temp, mode);
            let refused = plan_boot(&req, &verified);
            assert!(!refused.ok());
            assert_eq!(refused.refusals, [
                "persistent install refused: the OPOS image's passwordless USB root shell must be REMOVED (not disabled) first (Louis, Dec 8 10:26 AM: keep it for the first RAM test boot only; remove it before any permanent install); confirm the image sign-off says it is removed, then pass --debug-shell-removed"
            ]);
            assert!(refused.steps.is_empty());
            assert!(refused.needs_persistent_approval);

            req.debug_shell_removed = true;
            let accepted = plan_boot(&req, &verified);
            assert!(accepted.ok());
            assert!(!accepted.steps.is_empty());
            assert!(accepted.needs_persistent_approval);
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
        let plan = plan_boot(&no_ack, &verified);
        assert!(plan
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
    fn rootfs_over_download_limit_is_only_a_warning() {
        let temp = TempDir::new();
        let verified = backup(&temp, false);
        let rootfs = temp.0.join("rootfs.img");
        write_image(&rootfs, 8192);

        let mut req = request(&temp, BootMode::RamBoot);
        req.rootfs_image = Some(rootfs);
        req.userdata_wipe_ack = true;
        req.userdata_size = Some(8192);
        req.max_download_size = 4096;

        let plan = plan_boot(&req, &verified);
        assert!(plan.ok());
        assert!(plan.warnings.iter().any(|warning| {
            warning == "not applicable: the rootfs goes over adb push, not fastboot download"
        }));
    }

    #[test]
    fn missing_backup_copy_is_the_only_backup_refusal() {
        let temp = TempDir::new();
        let verified = backup(&temp, true);
        let plan = plan_boot(&request(&temp, BootMode::RamBoot), &verified);

        assert_eq!(plan.refusals.len(), 1);
        assert_eq!(
            plan.refusals[0],
            "verified backup lacks boot_a, dtbo_a, boot_b or dtbo_b; no rollback possible"
        );
    }

    #[test]
    fn persistent_modes_limit_targets_and_dd_requires_blocks() {
        let temp = TempDir::new();
        let verified = backup(&temp, false);

        let mut req = request(&temp, BootMode::WriteFastbootd);
        req.debug_shell_removed = true;
        let fastbootd = plan_boot(&req, &verified);
        assert!(fastbootd.ok());
        assert!(fastbootd.needs_persistent_approval);
        assert!(fastbootd
            .warnings
            .iter()
            .any(|warning| warning.contains("A5")));

        for step in &fastbootd.steps {
            assert!(!step.contains("boot_b"));
            assert!(!step.contains("dtbo_b"));
            assert!(!step.contains("vbmeta"));
            assert!(!step.contains("userdata erase"));
        }

        let mut dd = request(&temp, BootMode::WriteDd);
        dd.debug_shell_removed = true;
        write_image(&dd.boot_image, 4097);
        let plan = plan_boot(&dd, &verified);
        assert!(!plan.ok());
        assert!(plan
            .refusals
            .iter()
            .any(|refusal| refusal.contains("multiple of 4096")));
    }

    #[test]
    fn write_dd_plans_dtbo_with_exact_root_shell_commands() {
        let temp = TempDir::new();
        let verified = backup(&temp, false);
        let mut req = request(&temp, BootMode::WriteDd);
        req.debug_shell_removed = true;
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
        assert!(plan
            .steps
            .iter()
            .all(|step| !step.contains("boot_b") && !step.contains("dtbo_b")));
    }
}
