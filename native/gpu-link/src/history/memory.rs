// SPDX-License-Identifier: GPL-3.0-or-later
use std::sync::Mutex;

use super::{record, Entry, HistoryError, HistoryStore, Stats};

#[derive(Default)]
struct State {
    generation: u64,
    entries: Vec<Entry>,
}

/// In-memory store for tests, with the same generation fence as FileStore.
#[derive(Default)]
pub struct MemoryStore {
    state: Mutex<State>,
}

impl MemoryStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl HistoryStore for MemoryStore {
    fn append(&self, entry: &Entry) -> Result<(), HistoryError> {
        record::validate(entry)?;
        self.state.lock().unwrap().entries.push(entry.clone());
        Ok(())
    }

    fn generation(&self) -> u64 {
        self.state.lock().unwrap().generation
    }

    fn append_at(&self, generation: u64, entry: &Entry) -> Result<bool, HistoryError> {
        record::validate(entry)?;
        let mut state = self.state.lock().unwrap();
        if state.generation != generation {
            return Ok(false);
        }
        state.entries.push(entry.clone());
        Ok(true)
    }

    fn list(&self) -> Result<Vec<Entry>, HistoryError> {
        Ok(self.state.lock().unwrap().entries.clone())
    }

    fn stats(&self) -> Result<Stats, HistoryError> {
        let state = self.state.lock().unwrap();
        let bytes = state.entries.iter().map(|e| 13 + e.text.len() as u64).sum();
        Ok(record::stats(&state.entries, bytes))
    }

    fn clear(&self) -> Result<u64, HistoryError> {
        let mut state = self.state.lock().unwrap();
        let next = state
            .generation
            .checked_add(1)
            .ok_or_else(|| HistoryError::Io("history generation exhausted".to_owned()))?;
        let count = state.entries.len() as u64;
        state.entries.clear();
        state.generation = next;
        Ok(count)
    }
}
