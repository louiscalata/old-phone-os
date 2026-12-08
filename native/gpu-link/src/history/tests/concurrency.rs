// SPDX-License-Identifier: GPL-3.0-or-later
use std::{
    sync::{Arc, Barrier},
    thread,
};

use super::*;

fn concurrent_clears(store: Arc<dyn HistoryStore>) {
    const WRITERS: usize = 4;
    const ROUNDS: usize = 40;
    let start = Arc::new(Barrier::new(WRITERS + 1));
    let mut writers = Vec::new();
    // Deterministically hold one captured generation across a clear, then
    // race subsequent appends against repeated clears without sleeps.
    for writer in 0..WRITERS {
        let store = Arc::clone(&store);
        let start = Arc::clone(&start);
        writers.push(thread::spawn(move || {
            let old = store.generation();
            start.wait();
            start.wait();
            assert!(!store.append_at(old, &entry(0, "stale")).unwrap());
            let mut accepted = 0;
            for round in 0..ROUNDS * 4 {
                let generation = store.generation();
                thread::yield_now();
                let item = entry(generation as i64, &format!("writer {writer} round {round}"));
                accepted += u64::from(store.append_at(generation, &item).unwrap());
            }
            accepted
        }));
    }
    let clearing = Arc::clone(&store);
    let clearer = thread::spawn(move || {
        start.wait();
        let mut removed = clearing.clear().unwrap();
        start.wait();
        for _ in 0..ROUNDS {
            thread::yield_now();
            removed += clearing.clear().unwrap();
        }
        removed
    });
    let mut accepted: u64 = writers
        .into_iter()
        .map(|writer| writer.join().unwrap())
        .sum();
    let removed = clearer.join().unwrap();
    let generation = store.generation();
    assert_eq!(generation, (ROUNDS + 1) as u64);
    // Keep the final-generation assertion non-vacuous regardless of scheduling.
    assert!(store
        .append_at(generation, &entry(generation as i64, "final"))
        .unwrap());
    accepted += 1;
    let remaining = store.list().unwrap();
    assert!(remaining
        .iter()
        .all(|item| item.at_unix == generation as i64));
    assert_eq!(accepted, remaining.len() as u64 + removed);
}

#[test]
fn memory_concurrent_generation_fence_and_accounting() {
    concurrent_clears(Arc::new(MemoryStore::new()));
}

#[cfg(unix)]
#[test]
fn file_concurrent_generation_fence_and_accounting() {
    let temp = TempDir::new();
    concurrent_clears(Arc::new(temp.store()));
}

#[cfg(unix)]
#[test]
fn clear_cannot_pass_an_append_in_progress() {
    use std::{
        sync::{mpsc, Mutex},
        time::Duration,
    };
    struct BlockingCodec {
        entered: mpsc::Sender<()>,
        release: Mutex<mpsc::Receiver<()>>,
    }
    impl Codec for BlockingCodec {
        fn encode(&self, bytes: &[u8]) -> Vec<u8> {
            self.entered.send(()).unwrap();
            self.release
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5))
                .unwrap();
            bytes.to_vec()
        }
        fn decode(&self, bytes: &[u8]) -> Result<Vec<u8>, HistoryError> {
            Ok(bytes.to_vec())
        }
    }
    // Test both unconditional and generation-checked appends sharing clear's lock.
    for conditional in [false, true] {
        let temp = TempDir::new();
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let store = Arc::new(
            FileStore::open(
                temp.history(),
                Box::new(BlockingCodec {
                    entered: entered_tx,
                    release: Mutex::new(release_rx),
                }),
            )
            .unwrap(),
        );
        let writing = Arc::clone(&store);
        let writer = thread::spawn(move || {
            if conditional {
                assert!(writing.append_at(0, &entry(0, "in flight")).unwrap());
            } else {
                writing.append(&entry(0, "in flight")).unwrap();
            }
        });
        entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let clearing = Arc::clone(&store);
        let (started_tx, started_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        let clearer = thread::spawn(move || {
            started_tx.send(()).unwrap();
            done_tx.send(clearing.clear()).unwrap();
        });
        started_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let early = done_rx.recv_timeout(Duration::from_millis(50));
        release_tx.send(()).unwrap();
        writer.join().unwrap();
        clearer.join().unwrap();
        assert!(matches!(early, Err(mpsc::RecvTimeoutError::Timeout)));
        assert_eq!(done_rx.recv().unwrap().unwrap(), 1);
        assert_eq!(store.generation(), 1);
        empty(store.as_ref());
    }
}
