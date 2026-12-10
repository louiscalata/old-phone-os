// SPDX-License-Identifier: GPL-3.0-or-later
//! Tests for Notes and Rewrite. Stub engines only; no model is used.

use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use super::cpu::{CpuBackend, Engine, StubEngine};
use super::features::{notes_prompt, rewrite_prompt, run_notes, run_rewrite, Outcome, Style};
use super::{Finish, InferenceError, MAX_QUESTION_BYTES};
use crate::history::{Entry, EntryKind, HistoryError, HistoryStore, MemoryStore, Stats};

/// Engine that clears history from inside `complete`, then emits text.
struct ClearingEngine {
    store: Arc<MemoryStore>,
}

impl Engine for ClearingEngine {
    fn complete(
        &self,
        _prompt: &str,
        _max_bytes: usize,
        emit: &mut dyn FnMut(&str) -> bool,
    ) -> Result<Finish, String> {
        let _ = self.store.clear();
        emit("made after clear");
        Ok(Finish::Stop)
    }
}

/// History store whose every fallible operation fails.
struct FailingStore;

fn io_error() -> HistoryError {
    HistoryError::Io("failing store".to_owned())
}

impl HistoryStore for FailingStore {
    fn append(&self, _entry: &Entry) -> Result<(), HistoryError> {
        Err(io_error())
    }

    fn generation(&self) -> u64 {
        0
    }

    fn append_at(&self, _generation: u64, _entry: &Entry) -> Result<bool, HistoryError> {
        Err(io_error())
    }

    fn list(&self) -> Result<Vec<Entry>, HistoryError> {
        Err(io_error())
    }

    fn stats(&self) -> Result<Stats, HistoryError> {
        Err(io_error())
    }

    fn clear(&self) -> Result<u64, HistoryError> {
        Err(io_error())
    }
}

fn echo_backend() -> CpuBackend {
    CpuBackend::new(Box::new(StubEngine::echo()), true)
}

fn entries(store: &MemoryStore) -> Vec<Entry> {
    store.list().unwrap_or_default()
}

#[test]
fn prompts_contain_the_text_and_fit() {
    let notes = notes_prompt("buy milk\n\tand eggs").unwrap();
    assert!(notes.ends_with("buy milk\n\tand eggs"));
    assert!(notes.len() <= MAX_QUESTION_BYTES);
    for style in [Style::Concise, Style::Formal, Style::Friendly] {
        let p = rewrite_prompt("hello there", style).unwrap();
        assert!(p.ends_with("hello there"));
        assert!(p.len() <= MAX_QUESTION_BYTES);
    }
    assert_ne!(
        rewrite_prompt("a", Style::Formal).unwrap(),
        rewrite_prompt("a", Style::Friendly).unwrap()
    );
}

#[test]
fn prompts_reject_empty_and_whitespace() {
    assert_eq!(notes_prompt(""), Err(InferenceError::BadText));
    assert_eq!(notes_prompt(" \n\t "), Err(InferenceError::BadText));
    assert_eq!(
        rewrite_prompt("", Style::Concise),
        Err(InferenceError::BadText)
    );
    assert_eq!(
        rewrite_prompt("   ", Style::Formal),
        Err(InferenceError::BadText)
    );
}

#[test]
fn prompts_reject_control_characters() {
    assert_eq!(notes_prompt("a\u{7}b"), Err(InferenceError::BadText));
    assert_eq!(notes_prompt("a\u{7f}b"), Err(InferenceError::BadText));
    assert_eq!(
        rewrite_prompt("a\u{85}b", Style::Friendly),
        Err(InferenceError::BadText)
    );
    assert_eq!(
        rewrite_prompt("a\rb", Style::Concise),
        Err(InferenceError::BadText)
    );
}

#[test]
fn prompts_reject_too_long_text() {
    let long = "a".repeat(MAX_QUESTION_BYTES);
    assert_eq!(notes_prompt(&long), Err(InferenceError::QuestionTooLong));
    assert_eq!(
        rewrite_prompt(&long, Style::Concise),
        Err(InferenceError::QuestionTooLong)
    );
    let header = notes_prompt("a").unwrap().len() - 1;
    let exact = "a".repeat(MAX_QUESTION_BYTES - header);
    assert_eq!(notes_prompt(&exact).unwrap().len(), MAX_QUESTION_BYTES);
    let over = "a".repeat(MAX_QUESTION_BYTES - header + 1);
    assert_eq!(notes_prompt(&over), Err(InferenceError::QuestionTooLong));
}

#[test]
fn run_notes_saves_one_note_entry() {
    let backend = echo_backend();
    let store = MemoryStore::new();
    let cancel = AtomicBool::new(false);
    let out = run_notes(
        &backend,
        &store,
        "remember the keys",
        1_700_000_000,
        &cancel,
    )
    .unwrap();
    assert_eq!(
        out,
        Outcome {
            text: "stub: remember the keys".to_owned(),
            saved: true,
        }
    );
    let saved = entries(&store);
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].kind, EntryKind::Note);
    assert_eq!(saved[0].text, "stub: remember the keys");
}

#[test]
fn run_rewrite_saves_one_rewrite_entry() {
    let backend = echo_backend();
    let store = MemoryStore::new();
    let cancel = AtomicBool::new(false);
    let out = run_rewrite(&backend, &store, "hi all", Style::Formal, 5, &cancel).unwrap();
    assert!(out.saved);
    assert_eq!(out.text, "stub: hi all");
    let saved = entries(&store);
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].kind, EntryKind::Rewrite);
    assert_eq!(saved[0].text, "stub: hi all");
}

#[test]
fn clear_during_generation_suppresses_the_write() {
    let store = Arc::new(MemoryStore::new());
    let backend = CpuBackend::new(
        Box::new(ClearingEngine {
            store: Arc::clone(&store),
        }),
        true,
    );
    let shared: Arc<dyn HistoryStore> = store.clone();
    let cancel = AtomicBool::new(false);
    let out = run_notes(&backend, shared.as_ref(), "some text", 1, &cancel).unwrap();
    assert_eq!(out.text, "made after clear");
    assert!(!out.saved);
    assert!(entries(&store).is_empty());
}

#[test]
fn history_failure_still_returns_the_text() {
    let backend = echo_backend();
    let cancel = AtomicBool::new(false);
    let out = run_notes(&backend, &FailingStore, "keep me", 1, &cancel).unwrap();
    assert_eq!(out.text, "stub: keep me");
    assert!(!out.saved);
    let out = run_rewrite(
        &backend,
        &FailingStore,
        "keep me",
        Style::Concise,
        1,
        &cancel,
    )
    .unwrap();
    assert_eq!(out.text, "stub: keep me");
    assert!(!out.saved);
}

#[test]
fn backend_off_is_not_available_and_history_untouched() {
    let backend = CpuBackend::new(Box::new(StubEngine::echo()), false);
    let store = MemoryStore::new();
    let cancel = AtomicBool::new(false);
    assert_eq!(
        run_notes(&backend, &store, "text", 1, &cancel),
        Err(InferenceError::NotAvailable)
    );
    assert_eq!(
        run_rewrite(&backend, &store, "text", Style::Friendly, 1, &cancel),
        Err(InferenceError::NotAvailable)
    );
    assert!(entries(&store).is_empty());
}

#[test]
fn cancelled_run_saves_nothing() {
    let backend = echo_backend();
    let store = MemoryStore::new();
    let cancel = AtomicBool::new(true);
    assert_eq!(
        run_notes(&backend, &store, "text", 1, &cancel),
        Err(InferenceError::Cancelled)
    );
    assert_eq!(
        run_rewrite(&backend, &store, "text", Style::Concise, 1, &cancel),
        Err(InferenceError::Cancelled)
    );
    assert!(entries(&store).is_empty());
}

#[test]
fn engine_failure_saves_nothing() {
    let backend = CpuBackend::new(Box::new(StubEngine::failing()), true);
    let store = MemoryStore::new();
    let cancel = AtomicBool::new(false);
    let err = run_notes(&backend, &store, "text", 1, &cancel).unwrap_err();
    assert!(matches!(err, InferenceError::Engine(_)));
    assert!(entries(&store).is_empty());
}
