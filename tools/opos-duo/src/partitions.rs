// SPDX-License-Identifier: GPL-3.0-or-later

//! Pure data and pure functions for partition names and classification.
//! No I/O, no device access.

/// Classification of a partition by role.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    BootChain,
    SecureOrIdentity,
    VerifiedBoot,
    BackupFirst,
    Boot,
    Super,
    UserData,
    Misc,
    Unknown,
}

/// Split a by-name block device name into base and optional slot letter.
/// Only a trailing `_a` or `_b` is treated as a slot.
pub fn split_slot(name: &str) -> (&str, Option<char>) {
    let bytes = name.as_bytes();
    if bytes.len() >= 3 {
        let slot = bytes[bytes.len() - 1];
        if bytes[bytes.len() - 2] == b'_' && (slot == b'a' || slot == b'b') {
            return (&name[..name.len() - 2], Some(slot as char));
        }
    }
    (name, None)
}

/// True for names of 1..=48 chars, only [a-z0-9_], not starting with '_'.
pub fn is_valid_name(name: &str) -> bool {
    let len = name.len();
    if len == 0 || len > 48 {
        return false;
    }
    if name.starts_with('_') {
        return false;
    }
    name.bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// Classify by base name (slot suffix ignored).
pub fn classify(name: &str) -> Class {
    let (base, _) = split_slot(name);
    match base {
        "xbl" | "xbl_config" | "abl" | "aop" | "tz" | "hyp" => Class::BootChain,
        "devcfg" | "keymaster" | "cmnlib" | "cmnlib64" | "qupfw" | "uefisecapp" | "sftpfw"
        | "devinfo" | "apdp" | "uefivarstore" | "logfs" | "secdata" | "ddr" => {
            Class::SecureOrIdentity
        }
        "vbmeta" | "vbmeta_system" | "dtbo" => Class::VerifiedBoot,
        "boot" => Class::Boot,
        "super" => Class::Super,
        "userdata" | "metadata" => Class::UserData,
        "misc" | "frp" => Class::Misc,
        "persist" | "modemst1" | "modemst2" | "fsg" | "fsc" | "sfpd" | "modem" | "dsp"
        | "bluetooth" => Class::BackupFirst,
        _ => Class::Unknown,
    }
}

/// True for every partition except `userdata`.
pub fn never_write(name: &str) -> bool {
    let (base, _) = split_slot(name);
    base != "userdata"
}

/// Bases that must be present in a backup, unslotted.
pub const REQUIRED_BACKUP_BASES_UNSLOTTED: &[&str] = &[
    "persist",
    "modemst1",
    "modemst2",
    "fsg",
    "fsc",
    "sfpd",
    "uefivarstore",
    "misc",
    "metadata",
    "devinfo",
    "apdp",
];

/// Bases that must be present in a backup, slotted (each as _a and _b).
pub const REQUIRED_BACKUP_BASES_SLOTTED: &[&str] =
    &["modem", "dsp", "bluetooth", "boot", "vbmeta", "dtbo"];

/// Required backup names: unslotted names, then each slotted base as _a and _b.
/// Sorted and deduplicated.
pub fn required_backup_names() -> Vec<String> {
    expand_names(
        REQUIRED_BACKUP_BASES_UNSLOTTED,
        REQUIRED_BACKUP_BASES_SLOTTED,
    )
}

/// Bases backed up only when asked, slotted.
pub const EXTENDED_BACKUP_BASES_SLOTTED: &[&str] = &[
    "xbl",
    "xbl_config",
    "abl",
    "aop",
    "tz",
    "hyp",
    "devcfg",
    "keymaster",
    "cmnlib",
    "cmnlib64",
    "qupfw",
    "uefisecapp",
    "sftpfw",
    "vbmeta_system",
];

/// Bases backed up only when asked, unslotted.
pub const EXTENDED_BACKUP_BASES_UNSLOTTED: &[&str] = &["logfs", "secdata", "ddr", "frp"];

/// Extended backup names: same expansion as `required_backup_names`.
pub fn extended_backup_names() -> Vec<String> {
    expand_names(
        EXTENDED_BACKUP_BASES_UNSLOTTED,
        EXTENDED_BACKUP_BASES_SLOTTED,
    )
}

/// Bases whose live capture is not self-consistent.
pub const VOLATILE_WHEN_LIVE: &[&str] = &["persist", "modemst1", "modemst2", "fsg", "fsc", "sfpd"];

/// True if a live capture of this partition is not self-consistent.
pub fn is_volatile_when_live(name: &str) -> bool {
    let (base, _) = split_slot(name);
    VOLATILE_WHEN_LIVE.contains(&base)
}

/// Partitions backed up only when asked.
pub const BIG_OPTIONAL: &[&str] = &["super", "userdata"];

/// True only for the device-unique calibration and radio partitions.
pub fn restorable_by_dd(name: &str) -> bool {
    let (base, _) = split_slot(name);
    matches!(
        base,
        "persist" | "modemst1" | "modemst2" | "fsg" | "fsc" | "sfpd"
    )
}

/// True for `userdata` only.
pub fn is_wipe_target(name: &str) -> bool {
    let (base, _) = split_slot(name);
    base == "userdata"
}

fn expand_names(unslotted: &[&str], slotted: &[&str]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for base in unslotted {
        out.push((*base).to_string());
    }
    for base in slotted {
        out.push(format!("{}_a", base));
        out.push(format!("{}_b", base));
    }
    out.sort();
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_spec_names() -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for base in REQUIRED_BACKUP_BASES_UNSLOTTED {
            names.push((*base).to_string());
        }
        for base in REQUIRED_BACKUP_BASES_SLOTTED {
            names.push(format!("{}_a", base));
            names.push(format!("{}_b", base));
        }
        for base in EXTENDED_BACKUP_BASES_UNSLOTTED {
            names.push((*base).to_string());
        }
        for base in EXTENDED_BACKUP_BASES_SLOTTED {
            names.push(format!("{}_a", base));
            names.push(format!("{}_b", base));
        }
        for base in VOLATILE_WHEN_LIVE {
            names.push((*base).to_string());
        }
        for base in BIG_OPTIONAL {
            names.push((*base).to_string());
        }
        names.push("unknown_thing".to_string());
        names
    }

    #[test]
    fn split_slot_cases() {
        assert_eq!(split_slot("boot_a"), ("boot", Some('a')));
        assert_eq!(split_slot("boot_b"), ("boot", Some('b')));
        assert_eq!(split_slot("persist"), ("persist", None));
        assert_eq!(split_slot("xbl_config_b"), ("xbl_config", Some('b')));
        assert_eq!(split_slot("xbl_config_a"), ("xbl_config", Some('a')));
        // Only a trailing _a or _b is a slot.
        assert_eq!(split_slot("vbmeta_system"), ("vbmeta_system", None));
        assert_eq!(split_slot("_a"), ("_a", None));
        // A trailing _b is a slot, so the base is "a".
        assert_eq!(split_slot("a_b"), ("a", Some('b')));
        assert_eq!(split_slot(""), ("", None));
        assert_eq!(split_slot("boot_c"), ("boot_c", None));
        assert_eq!(split_slot("boot_aa"), ("boot_aa", None));
        assert_eq!(split_slot("a"), ("a", None));
    }

    #[test]
    fn is_valid_name_accepts() {
        assert!(is_valid_name("boot"));
        assert!(is_valid_name("boot_a"));
        assert!(is_valid_name("xbl_config_b"));
        assert!(is_valid_name("modemst1"));
        assert!(is_valid_name("a"));
        assert!(is_valid_name(&"a".repeat(48)));
    }

    #[test]
    fn is_valid_name_rejects() {
        assert!(!is_valid_name(""));
        assert!(!is_valid_name("Boot"));
        assert!(!is_valid_name("boot a"));
        assert!(!is_valid_name("../x"));
        assert!(!is_valid_name("boot/a"));
        assert!(!is_valid_name(&"a".repeat(49)));
        assert!(!is_valid_name("_x"));
        assert!(!is_valid_name("boot-a"));
    }

    #[test]
    fn classify_boot_chain() {
        for name in ["xbl", "xbl_config", "abl", "aop", "tz", "hyp"] {
            assert_eq!(classify(name), Class::BootChain, "{}", name);
        }
    }

    #[test]
    fn classify_secure_or_identity() {
        for name in [
            "devcfg",
            "keymaster",
            "cmnlib",
            "cmnlib64",
            "qupfw",
            "uefisecapp",
            "sftpfw",
            "devinfo",
            "apdp",
            "uefivarstore",
            "logfs",
            "secdata",
            "ddr",
        ] {
            assert_eq!(classify(name), Class::SecureOrIdentity, "{}", name);
        }
    }

    #[test]
    fn classify_verified_boot() {
        for name in ["vbmeta", "vbmeta_system", "dtbo"] {
            assert_eq!(classify(name), Class::VerifiedBoot, "{}", name);
        }
    }

    #[test]
    fn classify_boot_super_userdata_misc() {
        assert_eq!(classify("boot"), Class::Boot);
        assert_eq!(classify("super"), Class::Super);
        assert_eq!(classify("userdata"), Class::UserData);
        assert_eq!(classify("metadata"), Class::UserData);
        assert_eq!(classify("misc"), Class::Misc);
        assert_eq!(classify("frp"), Class::Misc);
    }

    #[test]
    fn classify_backup_first() {
        for name in [
            "persist",
            "modemst1",
            "modemst2",
            "fsg",
            "fsc",
            "sfpd",
            "modem",
            "dsp",
            "bluetooth",
        ] {
            assert_eq!(classify(name), Class::BackupFirst, "{}", name);
        }
    }

    #[test]
    fn classify_unknown() {
        assert_eq!(classify("unknown_thing"), Class::Unknown);
        assert_eq!(classify(""), Class::Unknown);
        assert_eq!(classify("BOOT"), Class::Unknown);
    }

    #[test]
    fn classify_ignores_slot() {
        assert_eq!(classify("boot_a"), classify("boot"));
        assert_eq!(classify("boot_b"), classify("boot"));
        assert_eq!(classify("persist_a"), classify("persist"));
        assert_eq!(classify("xbl_config_b"), Class::BootChain);
        assert_eq!(classify("vbmeta_system_a"), Class::VerifiedBoot);
    }

    #[test]
    fn never_write_false_only_for_userdata() {
        assert!(!never_write("userdata"));
        for name in all_spec_names() {
            if name == "userdata" {
                continue;
            }
            assert!(never_write(&name), "{}", name);
        }
        assert!(never_write("unknown_thing"));
        assert!(never_write(""));
    }

    #[test]
    fn never_write_false_for_userdata_slots() {
        assert!(!never_write("userdata_a"));
        assert!(!never_write("userdata_b"));
    }

    #[test]
    fn required_backup_names_count_and_content() {
        let names = required_backup_names();
        assert_eq!(names.len(), 23);
        assert!(names.contains(&"boot_a".to_string()));
        assert!(names.contains(&"boot_b".to_string()));
        assert!(names.contains(&"persist".to_string()));
        assert!(names.contains(&"uefivarstore".to_string()));
        assert!(names.contains(&"devinfo".to_string()));
        assert!(names.contains(&"apdp".to_string()));
        assert!(names.contains(&"vbmeta_a".to_string()));
        assert!(names.contains(&"dtbo_b".to_string()));
    }

    #[test]
    fn required_backup_names_sorted_and_unique() {
        let names = required_backup_names();
        let mut sorted = names.clone();
        sorted.sort();
        assert_eq!(names, sorted);
        let mut deduped = names.clone();
        let len_before = deduped.len();
        deduped.dedup();
        assert_eq!(deduped.len(), len_before);
    }

    #[test]
    fn required_backup_names_never_write() {
        for name in required_backup_names() {
            assert!(never_write(&name), "{}", name);
        }
    }

    #[test]
    fn extended_backup_names_expansion() {
        let names = extended_backup_names();
        // 4 unslotted + 14 slotted bases * 2 = 32
        assert_eq!(names.len(), 32);
        assert!(names.contains(&"logfs".to_string()));
        assert!(names.contains(&"secdata".to_string()));
        assert!(names.contains(&"ddr".to_string()));
        assert!(names.contains(&"frp".to_string()));
        assert!(names.contains(&"xbl_a".to_string()));
        assert!(names.contains(&"xbl_b".to_string()));
        assert!(names.contains(&"vbmeta_system_a".to_string()));
        assert!(names.contains(&"vbmeta_system_b".to_string()));
        let mut sorted = names.clone();
        sorted.sort();
        assert_eq!(names, sorted);
        let mut deduped = names.clone();
        let len_before = deduped.len();
        deduped.dedup();
        assert_eq!(deduped.len(), len_before);
    }

    #[test]
    fn extended_backup_names_never_write() {
        for name in extended_backup_names() {
            assert!(never_write(&name), "{}", name);
        }
    }

    #[test]
    fn extended_and_required_do_not_overlap() {
        let required = required_backup_names();
        let extended = extended_backup_names();
        for name in &extended {
            assert!(!required.contains(name), "{}", name);
        }
    }

    #[test]
    fn volatile_when_live() {
        for name in VOLATILE_WHEN_LIVE {
            assert!(is_volatile_when_live(name), "{}", name);
            assert!(is_volatile_when_live(&format!("{}_a", name)), "{}", name);
        }
        assert!(!is_volatile_when_live("boot"));
        assert!(!is_volatile_when_live("userdata"));
        assert!(!is_volatile_when_live("misc"));
        assert!(!is_volatile_when_live(""));
    }

    #[test]
    fn volatile_names_subset_of_required() {
        let required = required_backup_names();
        for name in VOLATILE_WHEN_LIVE {
            assert!(required.contains(&name.to_string()), "{}", name);
        }
    }

    #[test]
    fn restorable_by_dd_is_exactly_six() {
        let six = ["persist", "modemst1", "modemst2", "fsg", "fsc", "sfpd"];
        for name in six {
            assert!(restorable_by_dd(name), "{}", name);
        }
        for name in [
            "metadata",
            "misc",
            "frp",
            "xbl",
            "xbl_config",
            "abl",
            "aop",
            "tz",
            "hyp",
            "devcfg",
            "keymaster",
            "cmnlib",
            "cmnlib64",
            "qupfw",
            "uefisecapp",
            "sftpfw",
            "devinfo",
            "apdp",
            "uefivarstore",
            "logfs",
            "secdata",
            "ddr",
            "vbmeta",
            "vbmeta_system",
            "dtbo",
            "boot",
            "super",
            "userdata",
            "modem",
            "dsp",
            "bluetooth",
            "unknown_thing",
            "",
        ] {
            assert!(!restorable_by_dd(name), "{}", name);
        }
    }

    #[test]
    fn is_wipe_target_is_userdata_only() {
        assert!(is_wipe_target("userdata"));
        for name in all_spec_names() {
            if name == "userdata" {
                continue;
            }
            assert!(!is_wipe_target(&name), "{}", name);
        }
        assert!(!is_wipe_target(""));
    }

    #[test]
    fn big_optional_contents() {
        assert_eq!(BIG_OPTIONAL, &["super", "userdata"]);
    }

    #[test]
    fn all_spec_names_are_valid() {
        for name in all_spec_names() {
            assert!(is_valid_name(&name), "{}", name);
        }
    }
}
