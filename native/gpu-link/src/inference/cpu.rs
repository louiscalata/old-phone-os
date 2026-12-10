// SPDX-License-Identifier: GPL-3.0-or-later
//! CPU inference backend.
//!
//! [`Engine`] is the seam where a llama.cpp-class engine (a child process or
//! a library) plugs in. No real engine and no model is supplied here; only
//! the deterministic [`StubEngine`] exists, for tests and documentation.
//!
//! DEFAULT pending Louis: the backend is OFF until a model file is installed
//! and explicitly enabled.
//!
//! Still OPEN (not decided here): model class/licence/downloads, approval of
//! a non-Rust engine, retention, encryption, battery cutoff.

use std::sync::atomic::{AtomicBool, Ordering};

use super::{
    valid_answer_text, BackendKind, Chunk, Finish, InferenceBackend, InferenceError, Work,
    MAX_ANSWER_BYTES,
};

/// Maximum characters kept from an engine failure message.
const MAX_ENGINE_MESSAGE_CHARS: usize = 120;

/// Largest chunk the echo stub emits, in bytes.
const STUB_CHUNK_BYTES: usize = 7;

/// A text completion engine.
pub trait Engine: Send + Sync {
    /// Completes `prompt`, passing text pieces to `emit` and producing at
    /// most `max_bytes` bytes. `emit` returning `false` means stop.
    fn complete(
        &self,
        prompt: &str,
        max_bytes: usize,
        emit: &mut dyn FnMut(&str) -> bool,
    ) -> Result<Finish, String>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StubMode {
    Echo,
    Endless,
    Failing,
}

/// Deterministic stand-in engine for tests and documentation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StubEngine {
    mode: StubMode,
}

impl StubEngine {
    /// Streams `"stub: "` plus the prompt's last line in small chunks.
    pub fn echo() -> Self {
        StubEngine {
            mode: StubMode::Echo,
        }
    }

    /// Streams `"x"` until stopped or `max_bytes` is reached.
    pub fn endless() -> Self {
        StubEngine {
            mode: StubMode::Endless,
        }
    }

    /// Always fails with a message containing a newline and a path.
    pub fn failing() -> Self {
        StubEngine {
            mode: StubMode::Failing,
        }
    }
}

/// Largest index `<= max` that is a char boundary of `s`.
fn floor_boundary(s: &str, max: usize) -> usize {
    let mut end = max.min(s.len());
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    end
}

impl Engine for StubEngine {
    fn complete(
        &self,
        prompt: &str,
        max_bytes: usize,
        emit: &mut dyn FnMut(&str) -> bool,
    ) -> Result<Finish, String> {
        match self.mode {
            StubMode::Echo => {
                let line = prompt.lines().last().unwrap_or("");
                let full = format!("stub: {line}");
                let cut = floor_boundary(&full, max_bytes);
                let truncated = cut < full.len();
                let mut rest = &full[..cut];
                while !rest.is_empty() {
                    let mut end = floor_boundary(rest, STUB_CHUNK_BYTES);
                    if end == 0 {
                        end = rest.len();
                    }
                    let (head, tail) = rest.split_at(end);
                    if !emit(head) {
                        return Ok(Finish::Stop);
                    }
                    rest = tail;
                }
                if truncated {
                    Ok(Finish::Length)
                } else {
                    Ok(Finish::Stop)
                }
            }
            StubMode::Endless => {
                let mut sent = 0usize;
                while sent < max_bytes {
                    if !emit("x") {
                        return Ok(Finish::Stop);
                    }
                    sent += 1;
                }
                Ok(Finish::Length)
            }
            StubMode::Failing => Err("engine failed\n /secret/path".to_owned()),
        }
    }
}

/// Keeps only the first line of an engine message, with control characters
/// replaced and the length bounded, so later lines (which may carry paths)
/// are never surfaced.
fn sanitise_engine_message(msg: &str) -> String {
    msg.lines()
        .next()
        .unwrap_or("")
        .chars()
        .take(MAX_ENGINE_MESSAGE_CHARS)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_owned()
}

/// CPU backend: an [`Engine`] plus the "model installed" switch.
pub struct CpuBackend {
    engine: Box<dyn Engine>,
    model_installed: bool,
}

impl CpuBackend {
    /// Wraps `engine`; the backend is available only if `model_installed`.
    pub fn new(engine: Box<dyn Engine>, model_installed: bool) -> Self {
        CpuBackend {
            engine,
            model_installed,
        }
    }
}

impl InferenceBackend for CpuBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::Cpu
    }

    fn available(&self) -> bool {
        self.model_installed
    }

    fn generate(
        &self,
        work: &Work,
        cancel: &AtomicBool,
        sink: &mut dyn FnMut(Chunk<'_>) -> bool,
    ) -> Result<Finish, InferenceError> {
        if !self.available() {
            return Err(InferenceError::NotAvailable);
        }
        if cancel.load(Ordering::SeqCst) {
            return Err(InferenceError::Cancelled);
        }
        let start = work.partial.len();
        if start > MAX_ANSWER_BYTES {
            return Err(InferenceError::PartialTooLong);
        }
        let budget = MAX_ANSWER_BYTES - start;
        if budget == 0 {
            return Ok(Finish::Length);
        }
        let prompt = if work.partial.is_empty() {
            work.question.clone()
        } else {
            format!("{}\n{}", work.question, work.partial)
        };

        let mut offset = start;
        let mut outcome: Option<Result<Finish, InferenceError>> = None;
        let result = self.engine.complete(&prompt, budget, &mut |text: &str| {
            if cancel.load(Ordering::SeqCst) {
                outcome = Some(Err(InferenceError::Cancelled));
                return false;
            }
            if !valid_answer_text(text) {
                outcome = Some(Err(InferenceError::BadText));
                return false;
            }
            if text.is_empty() {
                return true;
            }
            let room = MAX_ANSWER_BYTES.saturating_sub(offset);
            let full = text.len() >= room;
            let piece = if full {
                &text[..floor_boundary(text, room)]
            } else {
                text
            };
            if !piece.is_empty() {
                if !sink(Chunk {
                    offset,
                    text: piece,
                }) {
                    outcome = Some(Err(InferenceError::Cancelled));
                    return false;
                }
                offset += piece.len();
            }
            if full {
                outcome = Some(Ok(Finish::Length));
                return false;
            }
            true
        });

        if let Some(decided) = outcome {
            return decided;
        }
        match result {
            Ok(_) if offset >= MAX_ANSWER_BYTES => Ok(Finish::Length),
            Ok(finish) => Ok(finish),
            Err(msg) => Err(InferenceError::Engine(sanitise_engine_message(&msg))),
        }
    }
}
