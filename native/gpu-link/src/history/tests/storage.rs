// SPDX-License-Identifier: GPL-3.0-or-later
use std::{fs::OpenOptions, io::Write, os::unix::fs::PermissionsExt};

use super::*;

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}
fn chmod(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

/// Permission bits plus setuid/setgid/sticky.
fn full_mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o7777
}

/// Best effort: some platforms refuse or silently drop special bits for
/// unprivileged callers. The repair must still yield the exact mode afterwards.
fn chmod_special(path: &Path, mode: u32) {
    let applied = fs::set_permissions(path, fs::Permissions::from_mode(mode)).is_ok();
    if !applied || full_mode(path) != mode {
        eprintln!("NOTE: platform did not keep special mode {mode:o}");
    }
}

#[test]
fn creates_private_directory_and_log() {
    let temp = TempDir::new();
    assert!(!temp.history().exists());
    let store = temp.store();
    assert_eq!(mode(&temp.history()), 0o700);
    assert_eq!(mode(&temp.history().join("history.log")), 0o600);
    store.append(&entry(1, "synthetic")).unwrap();
    store.clear().unwrap();
    assert_eq!(mode(&temp.history().join("history.log")), 0o600);
}

#[test]
fn repairs_existing_directory_and_log_modes() {
    let temp = TempDir::new();
    temp.store().append(&entry(1, "kept")).unwrap();
    chmod(&temp.history(), 0o775);
    chmod(&temp.history().join("history.log"), 0o664);
    let store = temp.store();
    assert_eq!(mode(&temp.history()), 0o700);
    assert_eq!(mode(&temp.history().join("history.log")), 0o600);
    assert_eq!(store.list().unwrap(), vec![entry(1, "kept")]);
}

#[test]
fn repairs_owner_restricted_directory_modes() {
    for restricted in [0o000, 0o300, 0o500] {
        let temp = TempDir::new();
        temp.store().append(&entry(1, "kept")).unwrap();
        chmod(&temp.history(), restricted);
        let store = temp.store();
        assert_eq!(full_mode(&temp.history()), 0o700);
        assert_eq!(full_mode(&temp.history().join("history.log")), 0o600);
        assert_eq!(store.list().unwrap(), vec![entry(1, "kept")]);
        store.append(&entry(2, "added")).unwrap();
        assert_eq!(
            store.list().unwrap(),
            vec![entry(1, "kept"), entry(2, "added")]
        );
    }
}

#[test]
fn repairs_directory_special_bits() {
    for special in [0o1700, 0o2700, 0o4700] {
        let temp = TempDir::new();
        temp.store().append(&entry(1, "kept")).unwrap();
        chmod_special(&temp.history(), special);
        let store = temp.store();
        assert_eq!(full_mode(&temp.history()), 0o700);
        assert_eq!(full_mode(&temp.history().join("history.log")), 0o600);
        assert_eq!(store.list().unwrap(), vec![entry(1, "kept")]);
    }
}

#[test]
fn round_trip_all_kinds_and_clear_survive_reopen() {
    let temp = TempDir::new();
    let entries: Vec<_> = [
        EntryKind::Ask,
        EntryKind::Answer,
        EntryKind::Note,
        EntryKind::Rewrite,
    ]
    .into_iter()
    .enumerate()
    .map(|(i, kind)| Entry {
        at_unix: i as i64 - 9,
        kind,
        text: format!("synthetic {i}: 🦀\n\0"),
    })
    .collect();
    {
        let store = temp.store();
        for item in &entries {
            store.append(item).unwrap();
        }
        assert_eq!(
            store.stats().unwrap().bytes,
            fs::metadata(temp.history().join("history.log"))
                .unwrap()
                .len()
        );
    }
    {
        let store = temp.store();
        assert_eq!(store.list().unwrap(), entries);
        assert_eq!(store.stats().unwrap().oldest_unix, -9);
        assert_eq!(store.clear().unwrap(), 4);
        assert!(!temp.history().join("history.log.tmp").exists());
    }
    empty(&temp.store());
}

#[test]
fn truncated_tail_recovered_before_append_at_every_boundary() {
    for tail_len in 1..record::encode(&entry(2, "second"), &IdentityCodec)
        .unwrap()
        .len()
    {
        let temp = TempDir::new();
        let first = entry(1, "first");
        let boundary = record::encode(&first, &IdentityCodec).unwrap().len() as u64;
        {
            let store = temp.store();
            store.append(&first).unwrap();
            store.append(&entry(2, "second")).unwrap();
            let log = temp.history().join("history.log");
            OpenOptions::new()
                .write(true)
                .open(&log)
                .unwrap()
                .set_len(boundary + tail_len as u64)
                .unwrap();
            assert_eq!(store.list().unwrap(), vec![first.clone()]);
            assert_eq!(
                store.stats().unwrap(),
                Stats {
                    entries: 1,
                    bytes: boundary + tail_len as u64,
                    oldest_unix: 1
                }
            );
        }
        {
            let store = temp.store();
            assert_eq!(
                fs::metadata(temp.history().join("history.log"))
                    .unwrap()
                    .len(),
                boundary
            );
            store.append(&entry(3, "third")).unwrap();
            assert_eq!(
                store.list().unwrap(),
                vec![first.clone(), entry(3, "third")]
            );
        }
        assert_eq!(temp.store().list().unwrap(), vec![first, entry(3, "third")]);
    }
}

#[test]
fn open_rejects_bad_kind_without_truncating() {
    let temp = TempDir::new();
    temp.store().append(&entry(1, "valid")).unwrap();
    let log = temp.history().join("history.log");
    let mut bytes = fs::read(&log).unwrap();
    bytes[12] = 99;
    fs::write(&log, &bytes).unwrap();
    assert!(matches!(
        FileStore::open(temp.history(), Box::new(IdentityCodec)),
        Err(HistoryError::Corrupt)
    ));
    assert_eq!(fs::read(log).unwrap(), bytes);
}

#[test]
fn open_repairs_owner_restricted_log_modes() {
    for restricted in [0o000, 0o200, 0o400] {
        let temp = TempDir::new();
        temp.store().append(&entry(1, "private")).unwrap();
        let log = temp.history().join("history.log");
        chmod(&log, restricted);
        let store = temp.store();
        assert_eq!(full_mode(&log), 0o600);
        assert_eq!(full_mode(&temp.history()), 0o700);
        assert_eq!(store.list().unwrap(), vec![entry(1, "private")]);
        store.append(&entry(2, "added")).unwrap();
        assert_eq!(
            store.list().unwrap(),
            vec![entry(1, "private"), entry(2, "added")]
        );
    }
}

#[test]
fn open_repairs_log_special_bits() {
    for special in [0o4600, 0o2600] {
        let temp = TempDir::new();
        temp.store().append(&entry(1, "private")).unwrap();
        let log = temp.history().join("history.log");
        chmod_special(&log, special);
        let store = temp.store();
        assert_eq!(full_mode(&log), 0o600);
        assert_eq!(full_mode(&temp.history()), 0o700);
        assert_eq!(store.list().unwrap(), vec![entry(1, "private")]);
    }
}

#[test]
fn open_fails_closed_when_log_is_a_directory() {
    let temp = TempDir::new();
    fs::create_dir(temp.history()).unwrap();
    let log = temp.history().join("history.log");
    fs::create_dir(&log).unwrap();
    assert!(FileStore::open(temp.history(), Box::new(IdentityCodec)).is_err());
    assert!(log.is_dir());
}

#[test]
fn open_removes_stale_clear_temp() {
    let temp = TempDir::new();
    temp.store().append(&entry(1, "kept")).unwrap();
    let stale = temp.history().join("history.log.tmp");
    fs::write(&stale, b"stale junk from an interrupted clear").unwrap();
    let store = temp.store();
    assert!(!stale.exists());
    assert_eq!(store.list().unwrap(), vec![entry(1, "kept")]);
    assert_eq!(store.clear().unwrap(), 1);
    assert!(!stale.exists());
    empty(&store);
}

struct Xor;
impl Codec for Xor {
    fn encode(&self, bytes: &[u8]) -> Vec<u8> {
        bytes.iter().map(|b| b ^ 0xa5).collect()
    }
    fn decode(&self, bytes: &[u8]) -> Result<Vec<u8>, HistoryError> {
        Ok(self.encode(bytes))
    }
}

#[test]
fn custom_codec_hides_plaintext_and_round_trips() {
    let temp = TempDir::new();
    let item = entry(-300, "synthetic plaintext needle");
    {
        let store = FileStore::open(temp.history(), Box::new(Xor)).unwrap();
        store.append(&item).unwrap();
        assert_eq!(store.list().unwrap(), vec![item.clone()]);
    }
    let bytes = fs::read(temp.history().join("history.log")).unwrap();
    assert!(!bytes
        .windows(item.text.len())
        .any(|w| w == item.text.as_bytes()));
    assert_eq!(
        FileStore::open(temp.history(), Box::new(Xor))
            .unwrap()
            .list()
            .unwrap(),
        vec![item]
    );
}

#[test]
fn codec_decode_failure_is_propagated_at_open() {
    struct Reject;
    impl Codec for Reject {
        fn encode(&self, bytes: &[u8]) -> Vec<u8> {
            bytes.to_vec()
        }
        fn decode(&self, _: &[u8]) -> Result<Vec<u8>, HistoryError> {
            Err(HistoryError::Corrupt)
        }
    }
    let temp = TempDir::new();
    temp.store().append(&entry(1, "synthetic")).unwrap();
    assert!(matches!(
        FileStore::open(temp.history(), Box::new(Reject)),
        Err(HistoryError::Corrupt)
    ));
}

#[test]
fn stats_count_encoded_disk_bytes() {
    struct Padded;
    impl Codec for Padded {
        fn encode(&self, bytes: &[u8]) -> Vec<u8> {
            let mut out = vec![42; 7];
            out.extend_from_slice(bytes);
            out
        }
        fn decode(&self, bytes: &[u8]) -> Result<Vec<u8>, HistoryError> {
            bytes
                .get(7..)
                .map(<[u8]>::to_vec)
                .ok_or(HistoryError::Corrupt)
        }
    }
    let temp = TempDir::new();
    let store = FileStore::open(temp.history(), Box::new(Padded)).unwrap();
    store.append(&entry(1, "abc")).unwrap();
    assert_eq!(store.stats().unwrap().bytes, 23);
    assert_eq!(
        fs::metadata(temp.history().join("history.log"))
            .unwrap()
            .len(),
        23
    );
}

#[test]
fn incomplete_first_record_reopens_as_empty() {
    let temp = TempDir::new();
    drop(temp.store());
    let log = temp.history().join("history.log");
    OpenOptions::new()
        .append(true)
        .open(log)
        .unwrap()
        .write_all(&[9, 0, 0])
        .unwrap();
    empty(&temp.store());
}
