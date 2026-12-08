// SPDX-License-Identifier: GPL-3.0-or-later
use crate::{
    manifest::{CaptureMode, ExtraFile, Manifest},
    partitions, sha256,
};
use std::{
    collections::HashSet,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, PartialEq)]
pub enum Finding {
    MissingRequired {
        name: String,
    },
    MissingFile {
        name: String,
        file: String,
    },
    NotRegularFile {
        name: String,
        file: String,
    },
    Truncated {
        name: String,
        expected: u64,
        actual: u64,
    },
    Oversize {
        name: String,
        expected: u64,
        actual: u64,
    },
    HashMismatch {
        name: String,
        expected: String,
        actual: String,
    },
    BadSha256Format {
        name: String,
    },
    DuplicateName {
        name: String,
    },
    UnsafeFileName {
        name: String,
        file: String,
    },
    InvalidPartitionName {
        name: String,
    },
    EmptyImage {
        name: String,
    },
    ExtraFileMissing {
        path: String,
    },
    ExtraFileSizeMismatch {
        path: String,
        expected: u64,
        actual: u64,
    },
    ExtraFileHashMismatch {
        path: String,
    },
    UnsafeExtraPath {
        path: String,
    },
    ManifestUnreadable {
        reason: String,
    },
    RecoveryImageMissing,
    RecoveryImageBad {
        reason: String,
    },
    LiveCaptureOfVolatile {
        name: String,
    },
    ActiveSlotNotA {
        slot: String,
    },
    UnexpectedExtraFile {
        file: String,
    },
}
impl Finding {
    pub fn is_error(&self) -> bool {
        !matches!(
            self,
            Self::LiveCaptureOfVolatile { .. }
                | Self::ActiveSlotNotA { .. }
                | Self::UnexpectedExtraFile { .. }
        )
    }
    pub fn message(&self) -> String {
        match self {
            Self::MissingRequired { name } => format!("Required partition {name} is missing."),
            Self::MissingFile { name, file } => format!("Partition {name} file {file} is missing or unreadable."),
            Self::NotRegularFile { name, file } => format!("Partition {name} file {file} is not a regular file."),
            Self::Truncated { name, expected, actual } => format!("Partition {name} is truncated: expected {expected} bytes, found {actual} bytes."),
            Self::Oversize { name, expected, actual } => format!("Partition {name} is oversized: expected {expected} bytes, found {actual} bytes."),
            Self::HashMismatch { name, expected, actual } => format!("Partition {name} hash differs: expected {expected}, found {actual}."),
            Self::BadSha256Format { name } => format!("Partition {name} requires exactly 64 lowercase hexadecimal SHA256 characters."),
            Self::DuplicateName { name } => format!("Partition {name} occurs more than once."),
            Self::UnsafeFileName { name, file } => format!("Partition {name} has unsafe file name {file}."),
            Self::InvalidPartitionName { name } => format!("Partition name {name} is invalid."),
            Self::EmptyImage { name } => format!("Partition {name} has an empty image of 0 bytes."),
            Self::ExtraFileMissing { path } => format!("Extra file {path} is missing, unreadable or not regular."),
            Self::ExtraFileSizeMismatch { path, expected, actual } => format!("Extra file {path} has wrong size: expected {expected} bytes, found {actual} bytes."),
            Self::ExtraFileHashMismatch { path } => format!("Extra file {path} has an invalid or mismatched SHA256 hash."),
            Self::UnsafeExtraPath { path } => format!("Extra file path {path} is unsafe."),
            Self::ManifestUnreadable { reason } => format!("Manifest is unreadable: {reason}."),
            Self::RecoveryImageMissing => "Required recovery image entry is missing.".into(),
            Self::RecoveryImageBad { reason } => format!("Recovery image is invalid: {reason}."),
            Self::LiveCaptureOfVolatile { name } => format!("Partition {name} was captured live and may be inconsistent."),
            Self::ActiveSlotNotA { slot } => format!("Active slot {slot} is not a."),
            Self::UnexpectedExtraFile { file } => format!("File {file} is not listed in the manifest."),
        }
    }
}
#[derive(Debug)]
pub struct Report {
    pub findings: Vec<Finding>,
}
impl Report {
    pub fn ok(&self) -> bool {
        self.errors().is_empty()
    }
    pub fn errors(&self) -> Vec<&Finding> {
        self.findings.iter().filter(|f| f.is_error()).collect()
    }
    pub fn warnings(&self) -> Vec<&Finding> {
        self.findings.iter().filter(|f| !f.is_error()).collect()
    }
}
fn hash_ok(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn safe_file(s: &str) -> bool {
    !s.is_empty() && s != "." && !s.contains("..") && !s.contains(['/', '\\', ':', '\0'])
}
fn safe_extra(s: &str) -> bool {
    s != "manifest.json"
        && !s.contains(['\\', ':', '\0'])
        && s.split('/')
            .all(|p| !p.is_empty() && p != "." && !p.contains(".."))
}
fn regular_dir(dir: &Path) -> io::Result<()> {
    if !fs::symlink_metadata(dir)?.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "backup directory is not a regular directory",
        ));
    }
    Ok(())
}
// Check every component beneath the supplied root before opening the file.
fn metadata(dir: &Path, rel: &str) -> io::Result<fs::Metadata> {
    regular_dir(dir)?;
    let mut path = dir.to_path_buf();
    let parts: Vec<_> = rel.split('/').collect();
    for (i, part) in parts.iter().enumerate() {
        path.push(part);
        let m = fs::symlink_metadata(&path)?;
        if m.file_type().is_symlink() || (i + 1 < parts.len() && !m.is_dir()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "symlink or non-directory path component",
            ));
        }
        if i + 1 == parts.len() {
            return Ok(m);
        }
    }
    Err(io::Error::new(io::ErrorKind::InvalidInput, "empty path"))
}
fn check_extra(e: &ExtraFile, dir: &Path) -> Option<Finding> {
    if !safe_extra(&e.path) {
        return Some(Finding::UnsafeExtraPath {
            path: e.path.clone(),
        });
    }
    let m = match metadata(dir, &e.path) {
        Ok(m) if m.is_file() => m,
        _ => {
            return Some(Finding::ExtraFileMissing {
                path: e.path.clone(),
            })
        }
    };
    if m.len() != e.size {
        return Some(Finding::ExtraFileSizeMismatch {
            path: e.path.clone(),
            expected: e.size,
            actual: m.len(),
        });
    }
    if !hash_ok(&e.sha256)
        || !matches!(sha256::sha256_file(&dir.join(&e.path)), Ok((h, n)) if h == e.sha256 && n == e.size)
    {
        return Some(Finding::ExtraFileHashMismatch {
            path: e.path.clone(),
        });
    }
    None
}
fn walk(dir: &Path, rel: &Path, known: &HashSet<String>, findings: &mut Vec<Finding>) {
    let entries = match fs::read_dir(dir.join(rel)) {
        Ok(e) => e,
        Err(e) => {
            findings.push(Finding::ManifestUnreadable {
                reason: format!("cannot inspect {}: {e}", dir.join(rel).display()),
            });
            return;
        }
    };
    let mut entries: Vec<_> = entries.collect();
    entries.sort_by_key(|e| e.as_ref().ok().map(|e| e.file_name()));
    for entry in entries {
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                findings.push(Finding::ManifestUnreadable {
                    reason: format!("directory entry: {e}"),
                });
                continue;
            }
        };
        let path = rel.join(entry.file_name());
        let m = match fs::symlink_metadata(entry.path()) {
            Ok(m) => m,
            Err(e) => {
                findings.push(Finding::ManifestUnreadable {
                    reason: format!("{}: {e}", path.display()),
                });
                continue;
            }
        };
        if m.is_dir() {
            walk(dir, &path, known, findings);
        } else if m.is_file() {
            let file = path
                .to_string_lossy()
                .replace(std::path::MAIN_SEPARATOR, "/");
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if !known.contains(&file)
                && name != "manifest.json"
                && !name.starts_with("manifest.prev-")
            {
                findings.push(Finding::UnexpectedExtraFile { file });
            }
        }
    }
}
pub fn validate_dir(
    m: &Manifest,
    dir: &Path,
    required: &[String],
    require_recovery: bool,
) -> Report {
    let mut findings = Vec::new();
    let mut names = HashSet::new();
    let mut known = HashSet::new();
    for name in required {
        if m.image(name).is_none() {
            findings.push(Finding::MissingRequired { name: name.clone() });
        }
    }
    if m.active_slot != "a" {
        findings.push(Finding::ActiveSlotNotA {
            slot: m.active_slot.clone(),
        });
    }
    for e in &m.images {
        let name = e.name.clone();
        if !partitions::is_valid_name(&name) {
            findings.push(Finding::InvalidPartitionName { name: name.clone() });
        }
        if !names.insert(name.clone()) {
            findings.push(Finding::DuplicateName { name: name.clone() });
        }
        if !hash_ok(&e.sha256) {
            findings.push(Finding::BadSha256Format { name: name.clone() });
        }
        if e.size == 0 {
            findings.push(Finding::EmptyImage { name: name.clone() });
        }
        if e.mode == CaptureMode::Live && partitions::is_volatile_when_live(&name) {
            findings.push(Finding::LiveCaptureOfVolatile { name: name.clone() });
        }
        if !safe_file(&e.file) {
            findings.push(Finding::UnsafeFileName {
                name,
                file: e.file.clone(),
            });
            continue;
        }
        known.insert(e.file.clone());
        let meta = match metadata(dir, &e.file) {
            Ok(meta) => meta,
            Err(err) => {
                findings.push(if err.kind() == io::ErrorKind::InvalidInput {
                    Finding::NotRegularFile {
                        name,
                        file: e.file.clone(),
                    }
                } else {
                    Finding::MissingFile {
                        name,
                        file: e.file.clone(),
                    }
                });
                continue;
            }
        };
        if !meta.is_file() {
            findings.push(Finding::NotRegularFile {
                name,
                file: e.file.clone(),
            });
            continue;
        }
        let actual = meta.len();
        if actual == 0 && e.size != 0 {
            findings.push(Finding::EmptyImage { name: name.clone() });
        }
        if actual < e.size {
            findings.push(Finding::Truncated {
                name,
                expected: e.size,
                actual,
            });
        } else if actual > e.size {
            findings.push(Finding::Oversize {
                name,
                expected: e.size,
                actual,
            });
        } else if hash_ok(&e.sha256) {
            match sha256::sha256_file(&dir.join(&e.file)) {
                Ok((actual, n)) if n == e.size => {
                    if actual != e.sha256 {
                        findings.push(Finding::HashMismatch {
                            name,
                            expected: e.sha256.clone(),
                            actual,
                        });
                    }
                }
                _ => findings.push(Finding::MissingFile {
                    name,
                    file: e.file.clone(),
                }),
            }
        }
    }
    for e in &m.extra_files {
        if safe_extra(&e.path) {
            known.insert(e.path.clone());
        }
        if let Some(f) = check_extra(e, dir) {
            findings.push(f);
        }
    }
    if let Some(e) = &m.recovery_image {
        if safe_extra(&e.path) {
            known.insert(e.path.clone());
        }
        if !e.path.starts_with("recovery/") {
            findings.push(Finding::RecoveryImageBad {
                reason: format!("{} must start with recovery/", e.path),
            });
        } else if let Some(f) = check_extra(e, dir) {
            findings.push(Finding::RecoveryImageBad {
                reason: f.message(),
            });
        }
    } else if require_recovery {
        findings.push(Finding::RecoveryImageMissing);
    }
    if let Err(e) = regular_dir(dir) {
        findings.push(Finding::ManifestUnreadable {
            reason: format!("{}: {e}", dir.display()),
        });
    } else {
        walk(dir, Path::new(""), &known, &mut findings);
    }
    Report { findings }
}
// The private seal is required by the verified-backup API.
#[allow(clippy::manual_non_exhaustive)]
#[derive(Debug)]
pub struct VerifiedBackup {
    pub dir: PathBuf,
    pub manifest: Manifest,
    pub manifest_sha256: String,
    pub image_count: usize,
    pub recovery_image_present: bool,
    pub misc_image: Option<PathBuf>,
    pub warnings: Vec<Finding>,
    _seal: (),
}
fn read_manifest(path: &Path) -> io::Result<(Manifest, String)> {
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "manifest is not a regular file",
        ));
    }
    let bytes = fs::read(path)?;
    let text = std::str::from_utf8(&bytes).map_err(invalid)?;
    let m = Manifest::from_json_str(text).map_err(invalid)?;
    Ok((m, sha256::sha256_hex(&bytes)))
}
fn manifest_location(dir: &Path, path: &Path) -> io::Result<()> {
    regular_dir(dir)?;
    if let Ok(rel) = path.strip_prefix(dir) {
        let rel = rel
            .to_str()
            .ok_or_else(|| invalid("manifest path is not UTF-8"))?;
        if rel.is_empty()
            || rel.contains(['\\', ':', '\0'])
            || rel
                .split('/')
                .any(|p| p.is_empty() || p == "." || p == "..")
        {
            return Err(invalid("unsafe manifest path"));
        }
        if !metadata(dir, rel)?.is_file() {
            return Err(invalid("manifest is not a regular file"));
        }
    } else {
        for ancestor in path.ancestors().filter(|p| !p.as_os_str().is_empty()) {
            if fs::symlink_metadata(ancestor)?.file_type().is_symlink() {
                return Err(invalid("symlink in manifest path"));
            }
        }
    }
    Ok(())
}
fn invalid(e: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, e.to_string())
}
pub fn verify_backup_dir(
    dir: &Path,
    manifest_path: Option<&Path>,
    required: &[String],
    require_recovery: bool,
) -> Result<VerifiedBackup, Report> {
    let path = manifest_path
        .map(Path::to_path_buf)
        .unwrap_or_else(|| dir.join("manifest.json"));
    let (m, manifest_sha256) = manifest_location(dir, &path)
        .and_then(|()| read_manifest(&path))
        .map_err(|e| Report {
            findings: vec![Finding::ManifestUnreadable {
                reason: format!("{}: {e}", path.display()),
            }],
        })?;
    let report = validate_dir(&m, dir, required, require_recovery);
    if !report.ok() {
        return Err(report);
    }
    Ok(VerifiedBackup {
        dir: dir.into(),
        image_count: m.images.len(),
        recovery_image_present: m.recovery_image.is_some(),
        misc_image: m.image("misc").map(|e| dir.join(&e.file)),
        manifest: m,
        manifest_sha256,
        warnings: report.findings,
        _seal: (),
    })
}
fn exists(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}
fn part_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".part");
    name.into()
}
fn stage(path: &Path, bytes: &[u8]) -> io::Result<PathBuf> {
    let part = part_path(path);
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&part)?;
    if let Err(e) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(&part);
        return Err(e);
    }
    Ok(part)
}
pub fn write_manifest(dir: &Path, m: &Manifest) -> io::Result<()> {
    regular_dir(dir)?;
    let path = dir.join("manifest.json");
    if exists(&path)? {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "manifest.json exists",
        ));
    }
    let part = stage(&path, m.to_json_string().as_bytes())?;
    let result = (|| {
        let reservation = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        drop(reservation);
        if let Err(e) = fs::rename(&part, &path) {
            let _ = fs::remove_file(&path);
            return Err(e);
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(part);
    }
    result
}
pub fn attach_recovery(
    dir: &Path,
    manifest_path: Option<&Path>,
    rel_path: &str,
) -> io::Result<String> {
    if !safe_extra(rel_path) || !rel_path.starts_with("recovery/") {
        return Err(invalid(
            "recovery path must be safe and start with recovery/",
        ));
    }
    let meta = metadata(dir, rel_path)?;
    if !meta.is_file() {
        return Err(invalid("recovery image is not a regular file"));
    }
    let (hash, size) = sha256::sha256_file(&dir.join(rel_path))?;
    let path = manifest_path
        .map(Path::to_path_buf)
        .unwrap_or_else(|| dir.join("manifest.json"));
    manifest_location(dir, &path)?;
    let (mut m, _) = read_manifest(&path)?;
    m.recovery_image = Some(ExtraFile {
        path: rel_path.into(),
        size,
        sha256: hash,
    });
    let bytes = m.to_json_string().into_bytes();
    let part = stage(&path, &bytes)?;
    let result = (|| {
        let parent = path.parent().unwrap_or(dir);
        let mut n: u64 = 1;
        let previous = loop {
            let p = parent.join(format!("manifest.prev-{n}.json"));
            match fs::OpenOptions::new().write(true).create_new(true).open(&p) {
                Ok(reservation) => {
                    drop(reservation);
                    break p;
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
            n = n
                .checked_add(1)
                .ok_or_else(|| invalid("no free manifest history name"))?;
        };
        if let Err(e) = fs::rename(&path, &previous) {
            let _ = fs::remove_file(&previous);
            return Err(e);
        }
        if let Err(e) = fs::rename(&part, &path) {
            let _ = fs::rename(&previous, &path);
            return Err(e);
        }
        Ok(sha256::sha256_hex(&bytes))
    })();
    if result.is_err() {
        let _ = fs::remove_file(part);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::{ImageEntry, Transport};
    use std::sync::atomic::{AtomicU64, Ordering};
    struct Fixture {
        dir: PathBuf,
        m: Manifest,
    }
    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let dir = std::env::temp_dir().join(format!(
                "opos-duo-validate-{}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&dir).unwrap();
            fs::write(dir.join("misc.img"), b"abc").unwrap();
            let m = Manifest {
                created_utc: "<TIME>".into(),
                android_build: "<BUILD>".into(),
                bootloader: "<BOOTLOADER>".into(),
                active_slot: "a".into(),
                mode: CaptureMode::RamBoot,
                transport: Transport::Ingest,
                images: vec![ImageEntry {
                    name: "misc".into(),
                    file: "misc.img".into(),
                    size: 3,
                    sha256: sha256::sha256_hex(b"abc"),
                    captured_utc: "<TIME>".into(),
                    mode: CaptureMode::RamBoot,
                }],
                extra_files: vec![],
                recovery_image: None,
            };
            Self { dir, m }
        }
        fn report(&self) -> Report {
            validate_dir(&self.m, &self.dir, &["misc".into()], false)
        }
        fn rejects(&self, expected: Finding) {
            let r = self.report();
            assert!(!r.ok(), "{r:?}");
            assert!(
                r.findings.contains(&expected),
                "expected {expected:?}, got {r:?}"
            );
        }
        fn extra(&mut self) {
            fs::create_dir(self.dir.join("inventory")).unwrap();
            fs::write(self.dir.join("inventory/list.txt"), b"abc").unwrap();
            self.m.extra_files.push(ExtraFile {
                path: "inventory/list.txt".into(),
                size: 3,
                sha256: sha256::sha256_hex(b"abc"),
            });
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.dir).unwrap();
        }
    }
    #[test]
    fn complete_backup() {
        let f = Fixture::new();
        assert!(f.report().ok());
    }
    #[test]
    fn truncated() {
        let f = Fixture::new();
        fs::write(f.dir.join("misc.img"), b"ab").unwrap();
        f.rejects(Finding::Truncated {
            name: "misc".into(),
            expected: 3,
            actual: 2,
        });
    }
    #[test]
    fn oversize() {
        let f = Fixture::new();
        fs::write(f.dir.join("misc.img"), b"abcd").unwrap();
        f.rejects(Finding::Oversize {
            name: "misc".into(),
            expected: 3,
            actual: 4,
        });
    }
    #[test]
    fn corrupted() {
        let f = Fixture::new();
        fs::write(f.dir.join("misc.img"), b"abd").unwrap();
        f.rejects(Finding::HashMismatch {
            name: "misc".into(),
            expected: sha256::sha256_hex(b"abc"),
            actual: sha256::sha256_hex(b"abd"),
        });
    }
    #[test]
    fn missing_partition() {
        let mut f = Fixture::new();
        f.m.images.clear();
        f.rejects(Finding::MissingRequired {
            name: "misc".into(),
        });
    }
    #[test]
    fn missing_file() {
        let f = Fixture::new();
        fs::remove_file(f.dir.join("misc.img")).unwrap();
        f.rejects(Finding::MissingFile {
            name: "misc".into(),
            file: "misc.img".into(),
        });
    }
    #[test]
    fn wrong_manifest_hash() {
        let mut f = Fixture::new();
        f.m.images[0].sha256 = "0".repeat(64);
        f.rejects(Finding::HashMismatch {
            name: "misc".into(),
            expected: "0".repeat(64),
            actual: sha256::sha256_hex(b"abc"),
        });
    }
    #[test]
    fn hash_format() {
        for hash in ["A".repeat(64), "a".repeat(63)] {
            let mut f = Fixture::new();
            f.m.images[0].sha256 = hash;
            f.rejects(Finding::BadSha256Format {
                name: "misc".into(),
            });
        }
    }
    #[test]
    fn duplicate() {
        let mut f = Fixture::new();
        f.m.images.push(f.m.images[0].clone());
        f.rejects(Finding::DuplicateName {
            name: "misc".into(),
        });
    }
    #[test]
    fn unsafe_image_names() {
        for file in ["../evil.img", "a/b.img", "", ".", "a\\b", "a:b", "a..b"] {
            let mut f = Fixture::new();
            f.m.images[0].file = file.into();
            f.rejects(Finding::UnsafeFileName {
                name: "misc".into(),
                file: file.into(),
            });
        }
    }
    #[cfg(unix)]
    #[test]
    fn symlink_image() {
        let f = Fixture::new();
        fs::rename(f.dir.join("misc.img"), f.dir.join("real.img")).unwrap();
        std::os::unix::fs::symlink("real.img", f.dir.join("misc.img")).unwrap();
        f.rejects(Finding::NotRegularFile {
            name: "misc".into(),
            file: "misc.img".into(),
        });
    }
    #[test]
    fn directory_image() {
        let f = Fixture::new();
        fs::remove_file(f.dir.join("misc.img")).unwrap();
        fs::create_dir(f.dir.join("misc.img")).unwrap();
        f.rejects(Finding::NotRegularFile {
            name: "misc".into(),
            file: "misc.img".into(),
        });
    }
    #[test]
    fn empty_image() {
        let mut f = Fixture::new();
        fs::write(f.dir.join("misc.img"), b"").unwrap();
        f.m.images[0].size = 0;
        f.m.images[0].sha256 = sha256::sha256_hex(b"");
        f.rejects(Finding::EmptyImage {
            name: "misc".into(),
        });
    }
    #[test]
    fn invalid_partition() {
        let mut f = Fixture::new();
        f.m.images[0].name = "Bad".into();
        f.rejects(Finding::InvalidPartitionName { name: "Bad".into() });
    }
    #[test]
    fn extra_missing() {
        let mut f = Fixture::new();
        f.extra();
        fs::remove_file(f.dir.join("inventory/list.txt")).unwrap();
        f.rejects(Finding::ExtraFileMissing {
            path: "inventory/list.txt".into(),
        });
    }
    #[test]
    fn extra_size() {
        let mut f = Fixture::new();
        f.extra();
        f.m.extra_files[0].size = 4;
        f.rejects(Finding::ExtraFileSizeMismatch {
            path: "inventory/list.txt".into(),
            expected: 4,
            actual: 3,
        });
    }
    #[test]
    fn extra_hash() {
        let mut f = Fixture::new();
        f.extra();
        f.m.extra_files[0].sha256 = "0".repeat(64);
        f.rejects(Finding::ExtraFileHashMismatch {
            path: "inventory/list.txt".into(),
        });
    }
    #[test]
    fn unsafe_extra() {
        for path in [
            "../x",
            "/x",
            "a//b",
            "a/../b",
            "a\\b",
            "C:x",
            "manifest.json",
            "./x",
        ] {
            let mut f = Fixture::new();
            f.extra();
            f.m.extra_files[0].path = path.into();
            f.rejects(Finding::UnsafeExtraPath { path: path.into() });
        }
    }
    #[cfg(unix)]
    #[test]
    fn symlink_extra_ancestor() {
        let mut f = Fixture::new();
        f.extra();
        fs::rename(f.dir.join("inventory"), f.dir.join("actual")).unwrap();
        std::os::unix::fs::symlink("actual", f.dir.join("inventory")).unwrap();
        f.rejects(Finding::ExtraFileMissing {
            path: "inventory/list.txt".into(),
        });
    }
    #[test]
    fn recovery_requirement() {
        let f = Fixture::new();
        assert!(f.report().ok());
        let r = validate_dir(&f.m, &f.dir, &[], true);
        assert_eq!(r.errors(), vec![&Finding::RecoveryImageMissing]);
    }
    #[test]
    fn recovery_bad_hash() {
        let mut f = Fixture::new();
        fs::create_dir(f.dir.join("recovery")).unwrap();
        fs::write(f.dir.join("recovery/stock.zip"), b"abc").unwrap();
        f.m.recovery_image = Some(ExtraFile {
            path: "recovery/stock.zip".into(),
            size: 3,
            sha256: "0".repeat(64),
        });
        f.rejects(Finding::RecoveryImageBad {
            reason: Finding::ExtraFileHashMismatch {
                path: "recovery/stock.zip".into(),
            }
            .message(),
        });
    }
    #[test]
    fn warnings_only() {
        let mut f = Fixture::new();
        let mut e = f.m.images[0].clone();
        e.name = "persist".into();
        e.mode = CaptureMode::Live;
        f.m.images.push(e);
        f.m.active_slot = "b".into();
        fs::create_dir(f.dir.join("notes")).unwrap();
        fs::write(f.dir.join("notes/unlisted.txt"), b"note").unwrap();
        let r = f.report();
        assert!(r.ok());
        assert_eq!(r.warnings().len(), 3);
        assert!(r.findings.contains(&Finding::LiveCaptureOfVolatile {
            name: "persist".into()
        }));
        assert!(r
            .findings
            .contains(&Finding::ActiveSlotNotA { slot: "b".into() }));
        assert!(r.findings.contains(&Finding::UnexpectedExtraFile {
            file: "notes/unlisted.txt".into()
        }));
    }
    #[test]
    fn unreadable_manifests() {
        let f = Fixture::new();
        for bytes in [None, Some(b"not JSON".as_slice())] {
            if let Some(bytes) = bytes {
                fs::write(f.dir.join("manifest.json"), bytes).unwrap();
            }
            let r = verify_backup_dir(&f.dir, None, &[], false).unwrap_err();
            assert!(matches!(
                r.findings.as_slice(),
                [Finding::ManifestUnreadable { .. }]
            ));
        }
    }
    fn snapshot(dir: &Path) -> Vec<(PathBuf, u64, std::time::SystemTime)> {
        fn visit(root: &Path, rel: &Path, out: &mut Vec<(PathBuf, u64, std::time::SystemTime)>) {
            for e in fs::read_dir(root.join(rel)).unwrap() {
                let e = e.unwrap();
                let p = rel.join(e.file_name());
                let m = fs::symlink_metadata(e.path()).unwrap();
                out.push((p.clone(), m.len(), m.modified().unwrap()));
                if m.is_dir() {
                    visit(root, &p, out);
                }
            }
        }
        let mut out = Vec::new();
        visit(dir, Path::new(""), &mut out);
        out.sort();
        out
    }
    #[test]
    fn validation_is_read_only() {
        let mut f = Fixture::new();
        f.extra();
        write_manifest(&f.dir, &f.m).unwrap();
        let before = snapshot(&f.dir);
        assert!(verify_backup_dir(&f.dir, None, &["misc".into()], false).is_ok());
        assert_eq!(snapshot(&f.dir), before);
        f.m.images[0].size = 999;
        assert!(!f.report().ok());
        assert_eq!(snapshot(&f.dir), before);
    }
    #[test]
    fn refuses_overwrite() {
        let f = Fixture::new();
        write_manifest(&f.dir, &f.m).unwrap();
        let bytes = fs::read(f.dir.join("manifest.json")).unwrap();
        assert_eq!(
            write_manifest(&f.dir, &f.m).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(f.dir.join("manifest.json")).unwrap(), bytes);
    }
    #[test]
    fn attach_and_history() {
        let f = Fixture::new();
        write_manifest(&f.dir, &f.m).unwrap();
        let old = fs::read(f.dir.join("manifest.json")).unwrap();
        fs::create_dir(f.dir.join("recovery")).unwrap();
        fs::write(f.dir.join("recovery/stock.zip"), b"stock").unwrap();
        let hash = attach_recovery(&f.dir, None, "recovery/stock.zip").unwrap();
        assert_eq!(fs::read(f.dir.join("manifest.prev-1.json")).unwrap(), old);
        let verified = verify_backup_dir(&f.dir, None, &["misc".into()], true).unwrap();
        assert_eq!(verified.manifest_sha256, hash);
        assert!(verified.recovery_image_present);
        assert_eq!(verified.image_count, 1);
        assert_eq!(verified.misc_image, Some(f.dir.join("misc.img")));
        assert!(verified.warnings.is_empty());
        attach_recovery(&f.dir, None, "recovery/stock.zip").unwrap();
        assert!(f.dir.join("manifest.prev-2.json").is_file());
        assert_eq!(fs::read(f.dir.join("manifest.prev-1.json")).unwrap(), old);
        for p in ["misc.img", "recovery/../misc.img", "/recovery/stock.zip"] {
            assert!(attach_recovery(&f.dir, None, p).is_err());
        }
    }
    #[test]
    fn staging_collision_preserves_files() {
        let f = Fixture::new();
        fs::write(f.dir.join("manifest.json.part"), b"keep").unwrap();
        assert_eq!(
            write_manifest(&f.dir, &f.m).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(f.dir.join("manifest.json.part")).unwrap(), b"keep");
    }
    #[cfg(unix)]
    #[test]
    fn rejects_manifest_symlink_ancestor() {
        let f = Fixture::new();
        fs::create_dir(f.dir.join("actual")).unwrap();
        fs::write(f.dir.join("actual/manifest.json"), f.m.to_json_string()).unwrap();
        std::os::unix::fs::symlink("actual", f.dir.join("alias")).unwrap();
        let path = f.dir.join("alias/manifest.json");
        let r = verify_backup_dir(&f.dir, Some(&path), &[], false).unwrap_err();
        assert!(matches!(
            r.findings.as_slice(),
            [Finding::ManifestUnreadable { .. }]
        ));
    }
    #[test]
    fn history_never_overwrites() {
        let f = Fixture::new();
        write_manifest(&f.dir, &f.m).unwrap();
        fs::create_dir(f.dir.join("recovery")).unwrap();
        fs::write(f.dir.join("recovery/stock.zip"), b"stock").unwrap();
        fs::write(f.dir.join("manifest.prev-1.json"), b"keep").unwrap();
        attach_recovery(&f.dir, None, "recovery/stock.zip").unwrap();
        assert_eq!(
            fs::read(f.dir.join("manifest.prev-1.json")).unwrap(),
            b"keep"
        );
        assert!(f.dir.join("manifest.prev-2.json").is_file());
    }
}
