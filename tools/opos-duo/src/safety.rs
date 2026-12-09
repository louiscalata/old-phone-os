// SPDX-License-Identifier: GPL-3.0-or-later

//! Non-bypassable refusals: OPOS Duo research section 2.3: no EDL rescue exists for the Duo 1, so a brick is permanent.
use crate::partitions;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HardBlock {
    FlashingLockOrUnlock,
    AvbCustomKey,
    VbmetaWrite,
    GptEdit,
    SlotFlagEdit,
    OemCommand,
    NeverWritePartition,
    WholePartitionDd,
}
impl HardBlock {
    pub fn message(&self) -> String {
        let reason = match self {
            Self::FlashingLockOrUnlock => "Bootloader flashing verbs other than get_unlock_ability are permanently refused",
            Self::AvbCustomKey => "Custom AVB keys are refused",
            Self::VbmetaWrite => "All vbmeta writes and verification-disabling flags are refused",
            Self::GptEdit => "GPT and whole-device edits are refused",
            Self::SlotFlagEdit => "Slot flag edits are refused, including fastboot set_active: on any slot problem STOP and escalate to Louis; this tool never changes the slot",
            Self::OemCommand => "OEM commands other than exactly oem device-info are refused",
            Self::NeverWritePartition => "The partition is on the never-write list including every vbmeta*, xbl_config_a/b and the whole boot chain; on this unit the _b copies of vbmeta_system and xbl_config are larger than the _a copies, so no size can be assumed equal",
            Self::WholePartitionDd => "Write by image size only and never raw-dd a whole partition; an explicit count= is required",
        };
        format!("{reason} (OPOS Duo research section 2.3: no EDL rescue exists for the Duo 1, so a brick is permanent)")
    }
}

pub fn rollback_writable(name: &str) -> bool {
    matches!(name, "boot_a" | "boot_b" | "dtbo_a" | "dtbo_b")
}
pub fn hard_block_partition(name: &str) -> Option<HardBlock> {
    if name.starts_with("vbmeta") {
        Some(HardBlock::VbmetaWrite)
    } else if name.contains("avb_custom_key") || name.contains("avb-custom-key") {
        Some(HardBlock::AvbCustomKey)
    } else if name != "misc" && partitions::never_write(name) && !rollback_writable(name) {
        Some(HardBlock::NeverWritePartition)
    } else {
        None
    }
}

/// Sizes are per partition name; _a and _b may differ.
pub fn check_image_fits(
    partition: &str,
    image_size: u64,
    partition_size: Option<u64>,
) -> Result<(), String> {
    if let Some(block) = hard_block_partition(partition) {
        return Err(block.message());
    }
    let size = partition_size.ok_or("partition size unknown: take it from the verified backup manifest, never from the other slot")?;
    if image_size == 0 {
        return Err(format!("{partition}: image size is zero"));
    }
    if image_size > size {
        return Err(format!(
            "{partition}: image {image_size} bytes exceeds partition {size} bytes"
        ));
    }
    Ok(())
}

/// Read-only OEM exception: research raw bootloader-facts.
pub fn hard_block_argv(program: &str, args: &[String]) -> Option<HardBlock> {
    use HardBlock::*;
    let lowered: Vec<String> = args.iter().map(|s| s.to_ascii_lowercase()).collect();
    let w: Vec<&str> = lowered
        .iter()
        .flat_map(|s| s.split_ascii_whitespace())
        .collect();
    let has = |s: &str| w.contains(&s);
    if w.iter()
        .enumerate()
        .any(|(i, s)| *s == "flashing" && w.get(i + 1) != Some(&"get_unlock_ability"))
    {
        return Some(FlashingLockOrUnlock);
    }
    if w.iter()
        .any(|s| s.contains("avb_custom_key") || s.contains("avb-custom-key"))
    {
        return Some(AvbCustomKey);
    }
    let program_name = program.rsplit(['/', '\\']).next().unwrap_or(program);
    let fastboot = program_name.eq_ignore_ascii_case("fastboot") || has("fastboot");
    // fastboot also accepts `flash:raw` and `format[:<fs>[:<size>]]`; other programs keep
    // exact words so a `format:%s` argument to e.g. `stat` is not a write.
    let flash = |s: &str| s == "flash" || (fastboot && verb(s) == "flash");
    let write = w.iter().any(|s| {
        matches!(
            *s,
            "erase" | "write" | "wipe" | "--disable-verity" | "--disable-verification"
        ) || flash(s)
            || *s == "format"
            || (fastboot && verb(s) == "format")
            || s.starts_with("of=")
    });
    if has("--disable-verity")
        || has("--disable-verification")
        || (write && w.iter().any(|s| s.starts_with("vbmeta")))
        || w.iter()
            .any(|s| s.starts_with("of=/dev/block/by-name/vbmeta"))
    {
        return Some(VbmetaWrite);
    }
    if w.iter().any(|s| {
        matches!(
            *s,
            "sgdisk"
                | "gdisk"
                | "cgdisk"
                | "sfdisk"
                | "fdisk"
                | "cfdisk"
                | "parted"
                | "partx"
                | "partprobe"
                | "blkdiscard"
        ) || whole_device(s)
    }) || (has("gpt") && (w.iter().any(|s| flash(s)) || has("write") || has("erase")))
    {
        return Some(GptEdit);
    }
    if w.iter()
        .any(|s| matches!(*s, "qbootctl" | "bootctl" | "set-slot-active"))
    {
        return Some(SlotFlagEdit);
    }
    if w.iter()
        .any(|s| *s == "set_active" || s.starts_with("--set-active"))
    {
        return Some(SlotFlagEdit);
    }
    // fastboot also accepts `-a[slot]` and unambiguous long-option prefixes such as `--set-a=b`.
    if fastboot
        && w.iter().any(|s| {
            let option = s.split('=').next().unwrap_or(s);
            (s.starts_with("-a") && !s.starts_with("--"))
                || (option.len() >= 3
                    && option.starts_with("--")
                    && "--set-active".starts_with(option))
                || (s.starts_with("--set-a") && !s.starts_with("--set-active"))
        })
    {
        return Some(SlotFlagEdit);
    }
    if fastboot
        && w.iter()
            .enumerate()
            .any(|(i, s)| *s == "oem" && w.get(i + 1..) != Some(&["device-info"][..]))
    {
        return Some(OemCommand);
    }
    for (i, word) in w.iter().enumerate() {
        let name = if fastboot && (*word == "erase" || flash(word) || verb(word) == "format") {
            w.get(i + 1).copied()
        } else if word.starts_with("of=/dev/block/") {
            word.rsplit('/').next()
        } else {
            None
        };
        if let Some(name) = name {
            if name.starts_with("vbmeta") {
                return Some(VbmetaWrite);
            }
            if name != "misc" && partitions::never_write(name) && !rollback_writable(name) {
                return Some(NeverWritePartition);
            }
        }
    }
    if w.iter()
        .any(|s| s.starts_with("of=/dev/block") || s.starts_with("of=/dev/disk"))
        && !w.iter().any(|s| s.starts_with("count="))
    {
        return Some(WholePartitionDd);
    }
    None
}
fn verb(word: &str) -> &str {
    word.split(':').next().unwrap_or(word)
}
fn whole_device(word: &str) -> bool {
    let target = word
        .strip_prefix("of=/dev/block/")
        .or_else(|| word.strip_prefix("of=/dev/"));
    target.is_some_and(|s| {
        (s.len() == 3 && s.starts_with("sd") && s.as_bytes()[2].is_ascii_lowercase())
            || (s.starts_with("mmcblk") && s[6..].bytes().all(|b| b.is_ascii_digit()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn argv(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }
    #[test]
    fn short_set_active_prefixes_with_equals_are_blocked() {
        for arg in ["--se=a", "--se=b", "--set=a", "--set=b", "--set-=b"] {
            assert_eq!(
                hard_block_argv("fastboot", &argv(&[arg])),
                Some(HardBlock::SlotFlagEdit),
                "{arg}"
            );
        }
    }
    #[test]
    fn fastboot_flash_raw_and_typed_format_are_blocked() {
        let blocked = |a: &[&str]| hard_block_argv("fastboot", &argv(a));
        assert_eq!(
            blocked(&["flash:raw", "vbmeta_a", "k.img"]),
            Some(HardBlock::VbmetaWrite)
        );
        assert_eq!(
            blocked(&["flash:raw", "xbl_config_b", "k.img"]),
            Some(HardBlock::NeverWritePartition)
        );
        assert_eq!(
            blocked(&["format:ext4", "vbmeta_a"]),
            Some(HardBlock::VbmetaWrite)
        );
        assert_eq!(
            blocked(&["format:ext4", "xbl_config_b"]),
            Some(HardBlock::NeverWritePartition)
        );
    }
    #[test]
    fn fastboot_is_detected_by_path() {
        let blocked = |a: &[&str]| hard_block_argv("/usr/bin/fastboot", &argv(a));
        assert_eq!(
            blocked(&["flash", "xbl_config_b", "x.img"]),
            Some(HardBlock::NeverWritePartition)
        );
        assert_eq!(blocked(&["oem", "unlock"]), Some(HardBlock::OemCommand));
        assert_eq!(blocked(&["-ab"]), Some(HardBlock::SlotFlagEdit));
    }
    #[test]
    fn flash_raw_to_gpt_is_a_gpt_edit() {
        for verb in ["flash", "flash:raw"] {
            assert_eq!(
                hard_block_argv("fastboot", &argv(&[verb, "gpt", "gpt.bin"])),
                Some(HardBlock::GptEdit),
                "{verb}"
            );
        }
    }
    #[test]
    fn format_and_flash_prefixes_only_count_for_fastboot() {
        for program in ["adb", "stat"] {
            assert_eq!(
                hard_block_argv(
                    program,
                    &argv(&["shell", "stat", "-c", "format:%s", "vbmeta_a"])
                ),
                None,
                "{program}"
            );
        }
        assert_eq!(
            hard_block_argv("fastboot", &argv(&["format:ext4", "vbmeta_a"])),
            Some(HardBlock::VbmetaWrite)
        );
    }
    #[test]
    fn exact_format_word_is_a_vbmeta_write_for_any_program() {
        assert_eq!(
            hard_block_argv("adb", &argv(&["shell", "format", "vbmeta_a"])),
            Some(HardBlock::VbmetaWrite)
        );
    }
    #[test]
    fn only_a_literal_fastboot_program_can_run_so_variants_are_refused_by_the_runner() {
        use crate::runner::{check_install_write, check_read_only, WritePolicy};
        let policy = WritePolicy::default();
        for (program, args) in [
            ("fastboot.exe", vec!["--se=b"]),
            (
                r"C:\platform-tools\fastboot.exe",
                vec!["flash", "xbl_config_b", "x.img"],
            ),
            ("sudo", vec!["/usr/bin/fastboot", "oem", "unlock"]),
        ] {
            let args = argv(&args);
            assert!(check_read_only(program, &args).is_err(), "{program}");
            assert!(
                check_install_write(program, &args, &policy).is_err(),
                "{program}"
            );
        }
    }
    #[test]
    fn hard_blocks() {
        for (p, args, want) in [
            (
                "fastboot",
                vec!["flashing", "lock"],
                Some(HardBlock::FlashingLockOrUnlock),
            ),
            (
                "fastboot",
                vec!["flashing", "unlock"],
                Some(HardBlock::FlashingLockOrUnlock),
            ),
            ("fastboot", vec!["flashing", "get_unlock_ability"], None),
            ("fastboot", vec!["oem", "device-info"], None),
            (
                "fastboot",
                vec!["oem", "device-info", "extra"],
                Some(HardBlock::OemCommand),
            ),
            (
                "adb",
                vec!["shell", "dd if=x of=/dev/block/by-name/userdata"],
                Some(HardBlock::WholePartitionDd),
            ),
            (
                "adb",
                vec![
                    "shell",
                    "dd if=/dev/zero of=/dev/block/by-name/misc bs=2048 count=1",
                ],
                None,
            ),
        ] {
            assert_eq!(
                hard_block_argv(p, &args.iter().map(|s| s.to_string()).collect::<Vec<_>>()),
                want,
                "{p} {args:?}"
            );
        }
        for n in [
            "xbl_config_a",
            "xbl_config_b",
            "vbmeta_a",
            "vbmeta_system_b",
            "xbl_a",
        ] {
            assert!(hard_block_partition(n).is_some(), "{n}");
        }
        for n in ["userdata", "misc", "boot_a", "dtbo_b"] {
            assert_eq!(hard_block_partition(n), None, "{n}");
        }
    }
    #[test]
    fn sizes() {
        assert!(
            check_image_fits("boot_a", 96 * 1024 * 1024, Some(96 * 1024 * 1024)).is_ok(),
            "equal"
        );
        assert!(check_image_fits("boot_b", 11, Some(10)).is_err(), "larger");
        assert!(check_image_fits("boot_a", 0, Some(10)).is_err(), "zero");
        assert!(check_image_fits("boot_a", 1, None).is_err(), "unknown");
        assert!(
            check_image_fits("xbl_config_b", 1, Some(10)).is_err(),
            "blocked"
        );
    }
    #[test]
    fn complete_argv_matrix() {
        use HardBlock::*;
        for (program, args, expected) in [
            (
                "fastboot",
                vec!["flashing", "lock_critical"],
                Some(FlashingLockOrUnlock),
            ),
            (
                "fastboot",
                vec!["flashing", "unlock_critical"],
                Some(FlashingLockOrUnlock),
            ),
            (
                "fastboot",
                vec!["flashing", "get_unlock_state"],
                Some(FlashingLockOrUnlock),
            ),
            (
                "fastboot",
                vec!["flashing", "unknown"],
                Some(FlashingLockOrUnlock),
            ),
            (
                "fastboot",
                vec!["-s", "test", "flashing", "lock"],
                Some(FlashingLockOrUnlock),
            ),
            ("fastboot", vec!["flashing"], Some(FlashingLockOrUnlock)),
            (
                "FASTBOOT",
                vec!["FLASHING", "LOCK"],
                Some(FlashingLockOrUnlock),
            ),
            (
                "fastboot",
                vec!["getvar x; fastboot flashing lock"],
                Some(FlashingLockOrUnlock),
            ),
            (
                "fastboot",
                vec!["erase", "avb_custom_key"],
                Some(AvbCustomKey),
            ),
            (
                "fastboot",
                vec!["flash", "avb_custom_key", "key.bin"],
                Some(AvbCustomKey),
            ),
            ("fastboot", vec!["oem", "set-avb-key"], Some(OemCommand)),
            ("fastboot", vec!["oem", "unlock"], Some(OemCommand)),
            (
                "fastboot",
                vec!["flash", "vbmeta_a", "x.img"],
                Some(VbmetaWrite),
            ),
            ("fastboot", vec!["erase", "vbmeta_b"], Some(VbmetaWrite)),
            (
                "fastboot",
                vec!["erase", "vbmeta_system_b"],
                Some(VbmetaWrite),
            ),
            (
                "fastboot",
                vec!["--disable-verity", "flash", "vbmeta", "v.img"],
                Some(VbmetaWrite),
            ),
            (
                "fastboot",
                vec!["--disable-verification"],
                Some(VbmetaWrite),
            ),
            (
                "adb",
                vec![
                    "shell",
                    "su",
                    "-c",
                    "dd if=x of=/dev/block/by-name/vbmeta_a",
                ],
                Some(VbmetaWrite),
            ),
            (
                "adb",
                vec![
                    "shell",
                    "su",
                    "-c",
                    "dd if=x of=/dev/block/by-name/vbmeta_system_a",
                ],
                Some(VbmetaWrite),
            ),
            (
                "fastboot",
                vec!["flash", "xbl_config_a", "x.img"],
                Some(NeverWritePartition),
            ),
            (
                "fastboot",
                vec!["flash", "xbl_config_b", "x.img"],
                Some(NeverWritePartition),
            ),
            (
                "adb",
                vec![
                    "shell",
                    "su",
                    "-c",
                    "dd if=x of=/dev/block/by-name/xbl_config_b bs=4096 count=1",
                ],
                Some(NeverWritePartition),
            ),
            (
                "adb",
                vec![
                    "shell",
                    "su",
                    "-c",
                    "sgdisk --attributes=1:set:50 /dev/block/sda",
                ],
                Some(GptEdit),
            ),
            (
                "adb",
                vec!["shell", "su", "-c", "parted /dev/block/sdc"],
                Some(GptEdit),
            ),
            (
                "adb",
                vec!["shell", "su", "-c", "dd if=x of=/dev/block/sda"],
                Some(GptEdit),
            ),
            (
                "adb",
                vec!["shell", "su", "-c", "qbootctl -a"],
                Some(SlotFlagEdit),
            ),
            ("fastboot", vec!["getvar", "current-slot"], None),
            ("adb", vec!["devices"], None),
            ("fastboot", vec!["boot", "twrp.img"], None),
            ("fastboot", vec!["flash", "userdata", "u.img"], None),
            (
                "adb",
                vec![
                    "shell",
                    "su",
                    "-c",
                    "dd if=/dev/block/by-name/persist bs=1048576",
                ],
                None,
            ),
            ("fastboot", vec!["set_active", "a"], Some(SlotFlagEdit)),
            ("fastboot", vec!["set_active", "b"], Some(SlotFlagEdit)),
            ("fastboot", vec!["--set-active=a"], Some(SlotFlagEdit)),
            ("fastboot", vec!["--set-active=b"], Some(SlotFlagEdit)),
            ("fastboot", vec!["-a"], Some(SlotFlagEdit)),
            ("fastboot", vec!["-ab"], Some(SlotFlagEdit)),
            ("fastboot", vec!["--set-a=b"], Some(SlotFlagEdit)),
            ("fastboot", vec!["--set-ac=b"], Some(SlotFlagEdit)),
        ] {
            let a: Vec<String> = args.iter().map(|s| s.to_string()).collect();
            assert_eq!(hard_block_argv(program, &a), expected, "{program} {args:?}");
        }
    }
    #[test]
    fn rollback_and_per_slot_sizes() {
        for n in ["boot_a", "boot_b", "dtbo_a", "dtbo_b"] {
            assert!(rollback_writable(n), "{n}");
        }
        for n in [
            "vbmeta_a",
            "vbmeta_system_b",
            "xbl_config_a",
            "boot",
            "dtbo",
            "userdata",
        ] {
            assert!(!rollback_writable(n), "{n}");
        }
        assert_eq!(
            hard_block_partition("avb_custom_key"),
            Some(HardBlock::AvbCustomKey),
            "custom key"
        );
        assert!(check_image_fits("boot_a", 10, Some(10)).is_ok(), "slot a");
        assert!(
            check_image_fits("boot_b", 10, Some(9)).is_err(),
            "slot b independently smaller"
        );
        assert!(
            check_image_fits("boot_b", 10, Some(11)).is_ok(),
            "slot b independently larger"
        );
        let msg = check_image_fits("boot_b", 11, Some(10)).unwrap_err();
        for text in ["boot_b", "11", "10"] {
            assert!(msg.contains(text), "{text}");
        }
    }
    #[test]
    fn no_switches() {
        let source = include_str!("safety.rs");
        assert!(!source.contains(&["std::", "env"].concat()), "environment");
        for name in ["override", "allow", "force"] {
            assert!(!source.contains(&format!("{name}:")), "{name}");
        }
    }
}
