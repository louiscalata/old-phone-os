// SPDX-License-Identifier: GPL-3.0-or-later
use std::{cell::RefCell, fs::File, io, os::unix::fs::PermissionsExt};

use super::*;

fn injected() -> io::Error {
    io::Error::other("synthetic sync failure")
}
fn no_temp(dir: &Path) {
    assert!(!dir.join("history.log.tmp").exists());
}

#[test]
fn tmp_sync_failure_keeps_log_generation_and_entries() {
    let temp = TempDir::new();
    let store = temp.store();
    store.append(&entry(1, "kept")).unwrap();
    let dir = temp.history();
    let before = fs::read(dir.join("history.log")).unwrap();
    let steps = RefCell::new(Vec::new());
    let result = store.clear_with_sync(
        |file| {
            steps.borrow_mut().push("tmp sync");
            assert_eq!(file.metadata()?.len(), 0);
            assert_eq!(file.metadata()?.permissions().mode() & 0o777, 0o600);
            assert_eq!(fs::read(dir.join("history.log"))?, before);
            Err(injected())
        },
        |_| {
            steps.borrow_mut().push("dir sync");
            panic!("directory sync must not run after failed tmp sync")
        },
    );
    assert!(matches!(result, Err(HistoryError::Io(_))));
    assert_eq!(*steps.borrow(), ["tmp sync"]);
    assert_eq!(store.generation(), 0);
    assert_eq!(store.list().unwrap(), vec![entry(1, "kept")]);
    assert_eq!(fs::read(dir.join("history.log")).unwrap(), before);
    no_temp(&dir);
    assert_eq!(store.clear().unwrap(), 1);
    no_temp(&dir);
}

#[test]
fn rename_failure_cleans_tmp_without_advancing_generation() {
    let temp = TempDir::new();
    let store = temp.store();
    store.append(&entry(1, "kept")).unwrap();
    let dir = temp.history();
    let log = dir.join("history.log");
    let backup = dir.join("saved-log");
    let before = fs::read(&log).unwrap();
    let steps = RefCell::new(Vec::new());
    let result = store.clear_with_sync(
        |file| {
            steps.borrow_mut().push("tmp sync");
            file.sync_all()?;
            // Inject the obstruction only after clear has counted the entries.
            fs::rename(&log, &backup)?;
            fs::create_dir(&log)?;
            fs::write(log.join("obstruction"), b"synthetic obstruction")?;
            Ok(())
        },
        |_| {
            steps.borrow_mut().push("dir sync");
            panic!("directory sync must not run after failed rename")
        },
    );
    assert!(matches!(result, Err(HistoryError::Io(_))));
    assert_eq!(*steps.borrow(), ["tmp sync"]);
    assert_eq!(store.generation(), 0);
    assert_eq!(fs::read(&backup).unwrap(), before);
    assert_eq!(
        fs::read(log.join("obstruction")).unwrap(),
        b"synthetic obstruction"
    );
    no_temp(&dir);
    fs::remove_dir_all(&log).unwrap();
    fs::rename(backup, log).unwrap();
    assert_eq!(store.list().unwrap(), vec![entry(1, "kept")]);
    assert!(store.append_at(0, &entry(2, "still current")).unwrap());
}

#[test]
fn dir_sync_failure_fences_stale_work_after_visible_replacement() {
    let temp = TempDir::new();
    let store = temp.store();
    store.append(&entry(1, "removed")).unwrap();
    let dir = temp.history();
    let steps = RefCell::new(Vec::new());
    let result = store.clear_with_sync(
        |file| {
            steps.borrow_mut().push("tmp sync");
            assert!(!fs::read(dir.join("history.log"))?.is_empty());
            file.sync_all()
        },
        |path| {
            // Seeing an empty log and no temporary name proves rename came first.
            assert_eq!(fs::metadata(path.join("history.log"))?.len(), 0);
            no_temp(path);
            steps.borrow_mut().push("renamed");
            steps.borrow_mut().push("dir sync");
            Err(injected())
        },
    );
    assert!(matches!(result, Err(HistoryError::Io(_))));
    assert_eq!(*steps.borrow(), ["tmp sync", "renamed", "dir sync"]);
    assert_eq!(store.generation(), 1);
    empty(&store);
    assert!(!store.append_at(0, &entry(2, "stale")).unwrap());
    empty(&store);
    no_temp(&dir);
    assert!(store.append_at(1, &entry(3, "current")).unwrap());
    assert_eq!(store.list().unwrap(), vec![entry(3, "current")]);
}

#[test]
fn successful_clear_orders_sync_rename_sync_and_survives_reopen() {
    let temp = TempDir::new();
    let store = temp.store();
    store.append(&entry(1, "removed")).unwrap();
    let dir = temp.history();
    let steps = RefCell::new(Vec::new());
    let count = store
        .clear_with_sync(
            |file| {
                assert!(dir.join("history.log.tmp").exists());
                assert!(!fs::read(dir.join("history.log"))?.is_empty());
                file.sync_all()?;
                steps.borrow_mut().push("tmp sync");
                Ok(())
            },
            |path| {
                assert_eq!(fs::metadata(path.join("history.log"))?.len(), 0);
                no_temp(path);
                steps.borrow_mut().push("renamed");
                clear::sync_dir(path)?;
                steps.borrow_mut().push("dir sync");
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(count, 1);
    assert_eq!(*steps.borrow(), ["tmp sync", "renamed", "dir sync"]);
    assert_eq!(store.generation(), 1);
    drop(store);
    empty(&temp.store());
}

#[test]
fn readonly_directory_clear_fails_without_changes_unless_permissions_bypassed() {
    let temp = TempDir::new();
    let store = temp.store();
    store.append(&entry(1, "kept")).unwrap();
    let dir = temp.history();
    let before = fs::read(dir.join("history.log")).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o500)).unwrap();
    let probe = dir.join("permission-probe");
    if File::create(&probe).is_ok() {
        fs::remove_file(probe).unwrap();
        eprintln!("SKIP: process bypasses mode 0500 (root or equivalent privileges)");
        return;
    }
    assert!(matches!(store.clear(), Err(HistoryError::Io(_))));
    assert_eq!(store.generation(), 0);
    assert_eq!(store.list().unwrap(), vec![entry(1, "kept")]);
    assert_eq!(fs::read(dir.join("history.log")).unwrap(), before);
    no_temp(&dir);
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(store.clear().unwrap(), 1);
}
