// SPDX-License-Identifier: GPL-3.0-or-later
//! Inference backends behind the GPU Link interface.
//!
//! The remote GPU Link (see `docs/gpu-link.md`) takes a question plus an
//! optional stored `partial` answer prefix and streams answer text back as
//! `{offset, text, done, finish}`. This module describes the same contract
//! as a Rust trait, [`InferenceBackend`], so that a local CPU backend
//! ([`cpu::CpuBackend`]) can sit behind the same interface.
//!
//! The remote link itself is the Python phone service and is **not**
//! implemented here. [`BackendKind::RemoteGpu`] is reserved for a future
//! adapter that implements this same trait; no fake remote exists in this
//! crate. CPU work is never reported as GPU work: every backend states its
//! kind through [`InferenceBackend::kind`].
//!
//! DEFAULT pending Louis: the CPU backend is OFF until a model file is
//! installed and the backend is explicitly enabled (see [`config`]).
//!
//! Still OPEN (not decided here):
//! - model class, model licence and how/whether models are downloaded;
//! - approval of a non-Rust engine (llama.cpp-class child process or library);
//! - retention of questions, answers, notes and rewrites;
//! - encryption of stored text;
//! - battery cutoff for CPU inference.

pub mod config;
pub mod cpu;
pub mod features;

#[cfg(test)]
mod tests_core;
#[cfg(test)]
mod tests_features;

use std::fmt;
use std::sync::atomic::AtomicBool;

pub use crate::proto::{MAX_ANSWER_BYTES, MAX_QUESTION_BYTES};

/// Maximum number of characters of an engine message shown by `Display`.
const MAX_ENGINE_MESSAGE_CHARS: usize = 120;

/// Where the work is actually done. CPU work must never be reported as GPU.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendKind {
    /// Reserved for a future adapter to the remote GPU Link.
    RemoteGpu,
    /// Local CPU inference.
    Cpu,
}

/// Why a finished answer ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Finish {
    /// The model stopped by itself.
    Stop,
    /// The answer byte cap was reached.
    Length,
}

impl Finish {
    /// Wire name: `stop` or `length`.
    pub fn as_str(&self) -> &'static str {
        match self {
            Finish::Stop => "stop",
            Finish::Length => "length",
        }
    }
}

/// Errors from an inference backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InferenceError {
    /// The question exceeds [`MAX_QUESTION_BYTES`].
    QuestionTooLong,
    /// The partial answer exceeds [`MAX_ANSWER_BYTES`].
    PartialTooLong,
    /// Text breaks the answer text rule.
    BadText,
    /// The backend is off or no model is installed.
    NotAvailable,
    /// The work was cancelled.
    Cancelled,
    /// The engine failed; the message is sanitised when displayed.
    Engine(String),
}

impl fmt::Display for InferenceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            InferenceError::QuestionTooLong => f.write_str("question too long"),
            InferenceError::PartialTooLong => f.write_str("partial answer too long"),
            InferenceError::BadText => f.write_str("text contains forbidden characters"),
            InferenceError::NotAvailable => f.write_str("backend not available"),
            InferenceError::Cancelled => f.write_str("cancelled"),
            InferenceError::Engine(msg) => {
                let clean: String = msg
                    .chars()
                    .take(MAX_ENGINE_MESSAGE_CHARS)
                    .map(|c| if c.is_control() { ' ' } else { c })
                    .collect();
                write!(f, "engine error: {clean}")
            }
        }
    }
}

impl std::error::Error for InferenceError {}

/// The answer text rule: no control characters below U+0020 except newline
/// and tab, and none from U+007F to U+009F.
pub fn valid_answer_text(s: &str) -> bool {
    s.chars().all(|c| c == '\n' || c == '\t' || !c.is_control())
}

/// One validated unit of work: a question and an optional stored prefix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Work {
    /// The question (at most [`MAX_QUESTION_BYTES`] bytes).
    pub question: String,
    /// Answer text already stored (at most [`MAX_ANSWER_BYTES`] bytes).
    pub partial: String,
}

impl Work {
    /// Validates sizes and the answer text rule for both fields.
    pub fn new(question: &str, partial: &str) -> Result<Work, InferenceError> {
        if question.len() > MAX_QUESTION_BYTES {
            return Err(InferenceError::QuestionTooLong);
        }
        if partial.len() > MAX_ANSWER_BYTES {
            return Err(InferenceError::PartialTooLong);
        }
        if !valid_answer_text(question) || !valid_answer_text(partial) {
            return Err(InferenceError::BadText);
        }
        Ok(Work {
            question: question.to_owned(),
            partial: partial.to_owned(),
        })
    }
}

/// A piece of answer text; `offset` counts UTF-8 bytes already stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chunk<'a> {
    /// Bytes of answer stored before this chunk.
    pub offset: usize,
    /// New answer text.
    pub text: &'a str,
}

/// The interface shared by the remote GPU Link and local backends.
pub trait InferenceBackend: Send + Sync {
    /// Where the work is done.
    fn kind(&self) -> BackendKind;

    /// Whether the backend can take work now.
    fn available(&self) -> bool;

    /// Streams answer text to `sink`, starting at offset `work.partial.len()`.
    ///
    /// The sink returns `false` to stop, in which case the result is
    /// `Err(InferenceError::Cancelled)`. `cancel` is checked between chunks
    /// and also yields `Err(InferenceError::Cancelled)`. The total answer
    /// never exceeds [`MAX_ANSWER_BYTES`]; reaching the cap yields
    /// `Ok(Finish::Length)`, cut on a character boundary.
    fn generate(
        &self,
        work: &Work,
        cancel: &AtomicBool,
        sink: &mut dyn FnMut(Chunk<'_>) -> bool,
    ) -> Result<Finish, InferenceError>;
}
