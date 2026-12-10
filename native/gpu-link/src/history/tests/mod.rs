// SPDX-License-Identifier: GPL-3.0-or-later
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use super::*;

#[cfg(unix)]
mod append_boundary;
#[cfg(unix)]
mod clear_failures;
#[cfg(unix)]
mod clear_stale_temp;
mod concurrency;
mod records;
#[cfg(unix)]
mod storage;

static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        loop {
            let path = std::env::temp_dir().join(format!(
                "opos-history-{}-{}",
                std::process::id(),
                NEXT_DIR.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("cannot create test directory: {e}"),
            }
        }
    }

    fn history(&self) -> PathBuf {
        self.0.join("userdata")
    }
    #[cfg(unix)]
    fn store(&self) -> FileStore {
        FileStore::open(self.history(), Box::new(IdentityCodec)).unwrap()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        #[cfg(unix)]
        fn restore(path: &Path) {
            use std::os::unix::fs::PermissionsExt;
            if path.is_dir() {
                let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
                if let Ok(children) = fs::read_dir(path) {
                    for child in children.flatten() {
                        restore(&child.path());
                    }
                }
            }
        }
        #[cfg(unix)]
        restore(&self.0);
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn entry(at_unix: i64, text: &str) -> Entry {
    Entry {
        at_unix,
        kind: EntryKind::Ask,
        text: text.to_owned(),
    }
}

fn empty(store: &dyn HistoryStore) {
    assert_eq!(store.list().unwrap(), Vec::<Entry>::new());
    assert_eq!(
        store.stats().unwrap(),
        Stats {
            entries: 0,
            bytes: 0,
            oldest_unix: 0
        }
    );
}
