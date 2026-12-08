// SPDX-License-Identifier: GPL-3.0-or-later
//! Notes and Rewrite on top of any [`InferenceBackend`].
//!
//! Both features build a prompt from a fixed instruction header plus the
//! user text, run it through the backend like any other question, and save
//! the generated text as one history entry.
//!
//! DEFAULT pending Louis: the CPU backend is OFF until a model file is
//! installed and explicitly enabled; while it is off both features return
//! [`InferenceError::NotAvailable`] without touching history.
//!
//! Still OPEN (not decided here):
//! - model class, model licence and how/whether models are downloaded;
//! - approval of a non-Rust engine;
//! - retention of notes and rewrites;
//! - encryption of stored text;
//! - battery cutoff for CPU inference.
//!
//! History API used here: `HistoryStore::generation(&self) -> u64`,
//! `HistoryStore::append_at(&self, u64, &Entry) -> Result<bool, HistoryError>`
//! and `Entry { kind, at_unix, text }`. Only [`entry`] and [`save`] depend
//! on these.

use std::sync::atomic::AtomicBool;

use super::{valid_answer_text, Chunk, InferenceBackend, InferenceError, Work, MAX_QUESTION_BYTES};
use crate::history::{Entry, EntryKind, HistoryStore};

/// Instruction header for Notes.
const NOTES_HEADER: &str = "Turn the following text into short, clear notes.\n\n";

/// Rewrite style.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    /// Shorter and to the point.
    Concise,
    /// Formal tone.
    Formal,
    /// Friendly tone.
    Friendly,
}

impl Style {
    fn header(self) -> &'static str {
        match self {
            Style::Concise => "Rewrite the following text to be concise.\n\n",
            Style::Formal => "Rewrite the following text in a formal tone.\n\n",
            Style::Friendly => "Rewrite the following text in a friendly tone.\n\n",
        }
    }
}

/// Result of a Notes or Rewrite run.
///
/// `saved` is `false` when the text was generated but not written to
/// history: either history was cleared while generating (the stale write is
/// suppressed) or the history store failed. The text is returned either way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    /// The generated text.
    pub text: String,
    /// Whether the text was saved to history.
    pub saved: bool,
}

fn build_prompt(header: &str, text: &str) -> Result<String, InferenceError> {
    if text.trim().is_empty() || !valid_answer_text(text) {
        return Err(InferenceError::BadText);
    }
    if header.len().saturating_add(text.len()) > MAX_QUESTION_BYTES {
        return Err(InferenceError::QuestionTooLong);
    }
    let mut prompt = String::with_capacity(header.len() + text.len());
    prompt.push_str(header);
    prompt.push_str(text);
    Ok(prompt)
}

/// Builds the Notes prompt: a fixed header plus `text`.
///
/// `text` must not be empty or whitespace-only and must satisfy the answer
/// text rule (newline and tab allowed), else `BadText`. The whole prompt
/// must fit in [`MAX_QUESTION_BYTES`], else `QuestionTooLong`.
pub fn notes_prompt(text: &str) -> Result<String, InferenceError> {
    build_prompt(NOTES_HEADER, text)
}

/// Builds the Rewrite prompt for `style`; same rules as [`notes_prompt`].
pub fn rewrite_prompt(text: &str, style: Style) -> Result<String, InferenceError> {
    build_prompt(style.header(), text)
}

/// Builds a history entry.
fn entry(kind: EntryKind, text: &str, now_unix: i64) -> Entry {
    Entry {
        kind,
        at_unix: now_unix,
        text: text.to_owned(),
    }
}

/// Saves one entry if history was not cleared since `generation`.
fn save(
    history: &dyn HistoryStore,
    generation: u64,
    kind: EntryKind,
    text: &str,
    now_unix: i64,
) -> bool {
    history
        .append_at(generation, &entry(kind, text, now_unix))
        .unwrap_or(false)
}

fn run(
    backend: &dyn InferenceBackend,
    history: &dyn HistoryStore,
    prompt: Result<String, InferenceError>,
    kind: EntryKind,
    now_unix: i64,
    cancel: &AtomicBool,
) -> Result<Outcome, InferenceError> {
    if !backend.available() {
        return Err(InferenceError::NotAvailable);
    }
    let prompt = prompt?;
    let work = Work::new(&prompt, "")?;
    // Taken before generating so a Clear during generation wins.
    let generation = history.generation();
    let mut text = String::new();
    backend.generate(&work, cancel, &mut |chunk: Chunk<'_>| {
        text.push_str(chunk.text);
        true
    })?;
    let saved = save(history, generation, kind, &text, now_unix);
    Ok(Outcome { text, saved })
}

/// Generates notes from `text` and saves them as one `Note` entry.
///
/// Returns `Err` only when generation fails (including `NotAvailable`,
/// checked before history is touched). If history was cleared while
/// generating, or the history store fails, the result is still `Ok` with
/// `saved == false`: the text is never lost silently.
pub fn run_notes(
    backend: &dyn InferenceBackend,
    history: &dyn HistoryStore,
    text: &str,
    now_unix: i64,
    cancel: &AtomicBool,
) -> Result<Outcome, InferenceError> {
    run(
        backend,
        history,
        notes_prompt(text),
        EntryKind::Note,
        now_unix,
        cancel,
    )
}

/// Rewrites `text` in `style` and saves the result as one `Rewrite` entry.
///
/// Error and `saved` behaviour is the same as [`run_notes`].
pub fn run_rewrite(
    backend: &dyn InferenceBackend,
    history: &dyn HistoryStore,
    text: &str,
    style: Style,
    now_unix: i64,
    cancel: &AtomicBool,
) -> Result<Outcome, InferenceError> {
    run(
        backend,
        history,
        rewrite_prompt(text, style),
        EntryKind::Rewrite,
        now_unix,
        cancel,
    )
}
