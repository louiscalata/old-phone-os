// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use crate::history::{Entry, EntryKind, MemoryStore};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

#[derive(Default)]
struct FailingStore {
    calls: AtomicUsize,
}

impl HistoryStore for FailingStore {
    fn append(&self, _: &Entry) -> Result<(), HistoryError> {
        unreachable!()
    }
    fn generation(&self) -> u64 {
        unreachable!()
    }
    fn append_at(&self, _: u64, _: &Entry) -> Result<bool, HistoryError> {
        unreachable!()
    }
    fn list(&self) -> Result<Vec<Entry>, HistoryError> {
        unreachable!()
    }
    fn stats(&self) -> Result<Stats, HistoryError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Err(HistoryError::Io("/synthetic/private/path\nerror".into()))
    }
    fn clear(&self) -> Result<u64, HistoryError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Err(HistoryError::Io("/synthetic/private/path\nerror".into()))
    }
}

#[test]
fn confirmation_does_not_touch_store() {
    let store = Arc::new(FailingStore::default());
    let service = HistoryService::new(store.clone());
    let events = service.subscribe();
    assert_eq!(service.clear(false), Err(ServiceError::ConfirmRequired));
    assert_eq!(store.calls.load(Ordering::SeqCst), 0);
    assert_eq!(events.try_recv(), Err(mpsc::TryRecvError::Empty));
}

#[test]
fn storage_failures_are_io_and_emit_nothing() {
    let store = Arc::new(FailingStore::default());
    let service = HistoryService::new(store.clone());
    let events = service.subscribe();
    for error in [
        service.clear(true).unwrap_err(),
        service.stats().unwrap_err(),
    ] {
        assert!(matches!(error, ServiceError::Io(_)));
        assert_eq!(error.dbus_name(), ERR_IO);
        assert_eq!(error.to_string(), "history storage failure");
    }
    assert_eq!(store.calls.load(Ordering::SeqCst), 2);
    assert_eq!(events.try_recv(), Err(mpsc::TryRecvError::Empty));
}

#[test]
fn successful_clear_emits_once_to_each_subscriber_after_store_is_empty() {
    let store = Arc::new(MemoryStore::new());
    store
        .append(&Entry {
            at_unix: 123,
            kind: EntryKind::Note,
            text: "synthetic".into(),
        })
        .unwrap();
    let service = HistoryService::new(store.clone());
    let events = service.subscribe();
    let second = service.subscribe();
    drop(service.subscribe());
    let before = unix_seconds(SystemTime::now());
    assert_eq!(service.clear(true).unwrap(), 1);
    let event = events.recv_timeout(Duration::from_secs(1)).unwrap();
    assert_eq!(event.cleared, 1);
    assert!((before..=unix_seconds(SystemTime::now())).contains(&event.at_unix));
    assert!(store.list().unwrap().is_empty());
    assert_eq!(service.stats().unwrap().oldest_unix, 0);
    assert_eq!(second.try_recv().unwrap(), event);
    assert_eq!(events.try_recv(), Err(mpsc::TryRecvError::Empty));
    assert_eq!(second.try_recv(), Err(mpsc::TryRecvError::Empty));
    assert_eq!(service.subscribers.lock().unwrap().len(), 2);
    // A confirmed empty clear is still successful and emits one zero event.
    assert_eq!(service.clear(true).unwrap(), 0);
    assert_eq!(events.try_recv().unwrap().cleared, 0);
    assert_eq!(events.try_recv(), Err(mpsc::TryRecvError::Empty));
}

#[test]
fn poisoned_subscriber_lock_is_recovered() {
    let service = HistoryService::new(Arc::new(MemoryStore::new()));
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _guard = service.subscribers.lock().unwrap();
        panic!("synthetic poison");
    }));
    let events = service.subscribe();
    assert_eq!(service.clear(true).unwrap(), 0);
    assert_eq!(events.try_recv().unwrap().cleared, 0);
}

#[test]
fn stable_names_safe_display_and_pre_epoch_time() {
    assert_eq!(BUS_NAME, "os.opos.GpuLink1");
    assert_eq!(OBJECT_PATH, "/os/opos/GpuLink1");
    assert_eq!(INTERFACE, "os.opos.GpuLink1.History");
    assert_eq!(
        ServiceError::ConfirmRequired.dbus_name(),
        ERR_CONFIRM_REQUIRED
    );
    assert_eq!(
        ServiceError::ConfirmRequired.to_string(),
        "confirmation required"
    );
    assert_eq!(
        ServiceError::Io("/synthetic/path\r\nsecret".into()).to_string(),
        "history storage failure"
    );
    for error in [HistoryError::TooLarge, HistoryError::Corrupt] {
        assert!(matches!(ServiceError::from(error), ServiceError::Io(_)));
    }
    assert_eq!(unix_seconds(UNIX_EPOCH), 0);
    assert_eq!(unix_seconds(UNIX_EPOCH - Duration::from_millis(1)), -1);
    assert_eq!(unix_seconds(UNIX_EPOCH - Duration::from_secs(2)), -2);
}
