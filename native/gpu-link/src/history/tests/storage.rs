// SPDX-License-Identifier: GPL-3.0-or-later
use std::{fs::OpenOptions, io::Write, os::unix::fs::PermissionsExt};

use super::*;

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}
fn chmod(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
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
fn open_rejects_unreadable_log_unless_permissions_are_bypassed() {
    let temp = TempDir::new();
    temp.store().append(&entry(1, "private")).unwrap();
    let log = temp.history().join("history.log");
    chmod(&log, 0o000);
    if fs::File::open(&log).is_ok() {
        eprintln!("SKIP: process bypasses mode 000 (root or equivalent privileges)");
        chmod(&log, 0o600);
        return;
    }
    assert!(matches!(
        FileStore::open(temp.history(), Box::new(IdentityCodec)),
        Err(HistoryError::Io(_))
    ));
    assert_eq!(mode(&log), 0);
    chmod(&log, 0o600);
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
