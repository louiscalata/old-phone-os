// SPDX-License-Identifier: GPL-3.0-or-later
use std::{fs, io::Write, os::unix::fs::symlink};

use super::*;

#[test]
fn append_after_torn_tail_keeps_both_entries() {
    let temp = TempDir::new();
    let store = temp.store();
    let first = entry(1, "first");
    let second = entry(2, "second");
    store.append(&first).unwrap();

    // Simulate a partial append: a length prefix announcing far more bytes
    // than actually follow it.
    let mut log = fs::OpenOptions::new()
        .append(true)
        .open(temp.history().join("history.log"))
        .unwrap();
    log.write_all(&100u32.to_le_bytes()).unwrap();
    log.write_all(&[1, 2, 3]).unwrap();
    log.sync_all().unwrap();
    drop(log);

    store.append(&second).unwrap();
    let expected = vec![first, second];
    assert_eq!(store.list().unwrap(), expected);

    drop(store);
    let reopened = temp.store();
    assert_eq!(reopened.list().unwrap(), expected);
}

#[test]
fn open_rejects_symlinked_log() {
    let temp = TempDir::new();
    drop(temp.store());
    let log = temp.history().join("history.log");
    let target = temp.history().join("elsewhere.log");
    fs::write(&target, b"").unwrap();
    fs::remove_file(&log).unwrap();
    symlink(&target, &log).unwrap();

    assert!(FileStore::open(temp.history(), Box::new(IdentityCodec)).is_err());
}

#[test]
fn open_rejects_symlinked_directory() {
    let temp = TempDir::new();
    let target = temp.history().with_file_name("real-dir");
    fs::create_dir(&target).unwrap();
    symlink(&target, temp.history()).unwrap();

    assert!(FileStore::open(temp.history(), Box::new(IdentityCodec)).is_err());
}
