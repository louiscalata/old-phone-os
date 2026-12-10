// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;

#[test]
fn kinds_and_wire_layout() {
    let kinds = [
        EntryKind::Ask,
        EntryKind::Answer,
        EntryKind::Note,
        EntryKind::Rewrite,
    ];
    for (index, kind) in kinds.into_iter().enumerate() {
        assert_eq!(EntryKind::from_u8((index + 1) as u8), Some(kind));
        let item = Entry {
            at_unix: -123,
            kind,
            text: "é".to_owned(),
        };
        let bytes = record::encode(&item, &IdentityCodec).unwrap();
        assert_eq!(&bytes[..4], &11u32.to_le_bytes());
        assert_eq!(&bytes[4..12], &(-123i64).to_le_bytes());
        assert_eq!(bytes[12], kind as u8);
        assert_eq!(&bytes[13..], "é".as_bytes());
        assert_eq!(
            record::parse(&bytes, &IdentityCodec).unwrap(),
            (vec![item], bytes.len())
        );
    }
    for invalid in [0, 5, 255] {
        assert_eq!(EntryKind::from_u8(invalid), None);
    }
}

#[test]
fn errors_do_not_expose_io_paths() {
    let error = HistoryError::from(std::io::Error::new(
        std::io::ErrorKind::PermissionDenied,
        "private/userdata/history.log",
    ));
    assert_eq!(error.to_string(), "history I/O error: PermissionDenied");
    assert!(!format!("{error:?}").contains("private"));
    let _: &dyn std::error::Error = &error;
    assert!(!HistoryError::TooLarge.to_string().is_empty());
    assert!(!HistoryError::Corrupt.to_string().is_empty());
}

#[test]
fn complete_bad_records_are_not_truncated_tails() {
    for payload in [
        vec![],
        vec![0; 8],
        vec![0; 9],
        {
            let mut p = vec![0; 10];
            p[8] = 1;
            p[9] = 255;
            p
        },
        {
            let mut p = vec![0; 10 + MAX_TEXT_BYTES];
            p[8] = 1;
            p
        },
    ] {
        let mut bytes = (payload.len() as u32).to_le_bytes().to_vec();
        bytes.extend(payload);
        assert_eq!(
            record::parse(&bytes, &IdentityCodec),
            Err(HistoryError::Corrupt)
        );
    }
}

#[test]
fn every_incomplete_tail_boundary_is_ignored() {
    let first = entry(1, "first");
    let prefix = record::encode(&first, &IdentityCodec).unwrap();
    let second = record::encode(&entry(2, "second"), &IdentityCodec).unwrap();
    for end in 1..second.len() {
        let mut bytes = prefix.clone();
        bytes.extend_from_slice(&second[..end]);
        assert_eq!(
            record::parse(&bytes, &IdentityCodec).unwrap(),
            (vec![first.clone()], prefix.len())
        );
    }
}

fn store_contract(store: &dyn HistoryStore) {
    empty(store);
    assert_eq!(store.generation(), 0);
    store.append(&entry(30, "é")).unwrap();
    assert!(store.append_at(0, &entry(-5, "abc")).unwrap());
    assert_eq!(store.generation(), 0);
    assert_eq!(
        store.stats().unwrap(),
        Stats {
            entries: 2,
            bytes: 31,
            oldest_unix: -5
        }
    );
    let oversized = entry(0, &"é".repeat(MAX_TEXT_BYTES / 2 + 1));
    assert_eq!(store.append(&oversized), Err(HistoryError::TooLarge));
    assert_eq!(store.append_at(0, &oversized), Err(HistoryError::TooLarge));
    assert_eq!(store.append_at(99, &oversized), Err(HistoryError::TooLarge));
    assert!(!store.append_at(99, &entry(0, "future")).unwrap());
    assert_eq!(store.stats().unwrap().entries, 2);
    assert_eq!(store.clear().unwrap(), 2);
    assert_eq!(store.generation(), 1);
    empty(store);
    assert!(!store.append_at(0, &entry(1, "stale")).unwrap());
    assert_eq!(store.generation(), 1);
    empty(store);
    let maximum = entry(0, &"x".repeat(MAX_TEXT_BYTES));
    store.append(&maximum).unwrap();
    assert!(store.append_at(1, &maximum).unwrap());
    assert_eq!(store.generation(), 1);
    assert_eq!(store.stats().unwrap().oldest_unix, 0);
    assert_eq!(store.clear().unwrap(), 2);
    assert_eq!(store.clear().unwrap(), 0);
    assert_eq!(store.generation(), 3);
    empty(store);
}

#[test]
fn memory_contract() {
    store_contract(&MemoryStore::new());
}

#[cfg(unix)]
#[test]
fn file_contract() {
    let temp = TempDir::new();
    store_contract(&temp.store());
    assert_eq!(
        fs::metadata(temp.history().join("history.log"))
            .unwrap()
            .len(),
        0
    );
    empty(&temp.store());
}
