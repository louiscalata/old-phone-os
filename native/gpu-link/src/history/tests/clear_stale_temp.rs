// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;

#[test]
fn stale_clear_temp_does_not_block_clear() {
    let temp = TempDir::new();
    let store = temp.store();
    store.append(&entry(1, "first")).unwrap();
    store.append(&entry(2, "second")).unwrap();
    let dir = temp.history();
    let stale = dir.join("history.log.tmp");
    fs::write(&stale, b"junk").unwrap();
    assert_eq!(store.clear().unwrap(), 2);
    assert!(!stale.exists());
    assert_eq!(fs::metadata(dir.join("history.log")).unwrap().len(), 0);
    assert!(store.list().unwrap().is_empty());
    assert_eq!(store.generation(), 1);
}
