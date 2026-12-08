// SPDX-License-Identifier: GPL-3.0-or-later
//! Tests for the inference core: `Work`, `CpuBackend` and `config`.
//!
//! Only stub engines are used; no model and no real engine is involved.
//!
//! Notes on scope:
//! - `StubEngine::wide()` does not exist in `cpu.rs`, and this job creates
//!   only this file, so the multibyte engine is the local [`WideEngine`]
//!   defined below. It can move into `cpu.rs` as `StubEngine::wide()` later.
//! - `history::MemoryStore` is not used here: the core types under test do
//!   not touch a store, and its interface was not available to this file.

use std::sync::atomic::{AtomicBool, Ordering};

use super::config::{BackendConfig, BackendStatus};
use super::cpu::{CpuBackend, Engine, StubEngine};
use super::{
    valid_answer_text, BackendKind, Chunk, Finish, InferenceBackend, InferenceError, Work,
    MAX_ANSWER_BYTES, MAX_QUESTION_BYTES,
};

/// Streams "é" (two bytes) until stopped or `max_bytes` is reached.
struct WideEngine;

impl Engine for WideEngine {
    fn complete(
        &self,
        _prompt: &str,
        max_bytes: usize,
        emit: &mut dyn FnMut(&str) -> bool,
    ) -> Result<Finish, String> {
        let mut sent = 0usize;
        while sent < max_bytes {
            if !emit("é") {
                return Ok(Finish::Stop);
            }
            sent += 2;
        }
        Ok(Finish::Length)
    }
}

/// Emits one good piece and then a piece holding a control character.
struct BadTextEngine;

impl Engine for BadTextEngine {
    fn complete(
        &self,
        _prompt: &str,
        _max_bytes: usize,
        emit: &mut dyn FnMut(&str) -> bool,
    ) -> Result<Finish, String> {
        if !emit("ok ") {
            return Ok(Finish::Stop);
        }
        if !emit("bad\u{7}text") {
            return Ok(Finish::Stop);
        }
        Ok(Finish::Stop)
    }
}

type Collected = Vec<(usize, String)>;

fn run(backend: &CpuBackend, work: &Work) -> (Result<Finish, InferenceError>, Collected) {
    let cancel = AtomicBool::new(false);
    let mut chunks: Collected = Vec::new();
    let result = backend.generate(work, &cancel, &mut |c: Chunk<'_>| {
        chunks.push((c.offset, c.text.to_owned()));
        true
    });
    (result, chunks)
}

fn assert_contiguous(start: usize, chunks: &Collected) -> usize {
    let mut expected = start;
    for (offset, text) in chunks {
        assert_eq!(*offset, expected);
        assert!(!text.is_empty());
        assert!(valid_answer_text(text));
        expected += text.len();
    }
    expected
}

fn joined(chunks: &Collected) -> String {
    chunks.iter().map(|(_, t)| t.as_str()).collect()
}

fn ready(engine: StubEngine) -> CpuBackend {
    CpuBackend::new(Box::new(engine), true)
}

// ---- Work validation ----

#[test]
fn work_question_at_limit_is_ok() {
    let q = "q".repeat(MAX_QUESTION_BYTES);
    assert_eq!(MAX_QUESTION_BYTES, 4096);
    let work = Work::new(&q, "").unwrap();
    assert_eq!(work.question.len(), 4096);
    assert!(work.partial.is_empty());
}

#[test]
fn work_question_over_limit_is_rejected() {
    let q = "q".repeat(MAX_QUESTION_BYTES + 1);
    assert_eq!(Work::new(&q, ""), Err(InferenceError::QuestionTooLong));
}

#[test]
fn work_partial_limits() {
    assert_eq!(MAX_ANSWER_BYTES, 12288);
    let ok = "p".repeat(MAX_ANSWER_BYTES);
    assert!(Work::new("q", &ok).is_ok());
    let too_long = "p".repeat(MAX_ANSWER_BYTES + 1);
    assert_eq!(
        Work::new("q", &too_long),
        Err(InferenceError::PartialTooLong)
    );
}

#[test]
fn work_rejects_control_characters() {
    assert_eq!(Work::new("a\u{0}b", ""), Err(InferenceError::BadText));
    assert_eq!(Work::new("a\u{1b}b", ""), Err(InferenceError::BadText));
    assert_eq!(Work::new("a\rb", ""), Err(InferenceError::BadText));
    assert_eq!(Work::new("q", "a\u{7}b"), Err(InferenceError::BadText));
}

#[test]
fn work_rejects_del_and_c1() {
    assert_eq!(Work::new("a\u{7f}b", ""), Err(InferenceError::BadText));
    assert_eq!(Work::new("a\u{80}b", ""), Err(InferenceError::BadText));
    assert_eq!(Work::new("a\u{9f}b", ""), Err(InferenceError::BadText));
    assert_eq!(Work::new("q", "a\u{85}b"), Err(InferenceError::BadText));
}

#[test]
fn work_allows_tab_newline_and_unicode() {
    let work = Work::new("line one\n\tline two é ✓", "so\tfar\n").unwrap();
    assert_eq!(work.question, "line one\n\tline two é ✓");
    assert_eq!(work.partial, "so\tfar\n");
    assert!(valid_answer_text("\u{a0}ok"));
}

#[test]
fn finish_wire_names() {
    assert_eq!(Finish::Stop.as_str(), "stop");
    assert_eq!(Finish::Length.as_str(), "length");
}

// ---- CpuBackend ----

#[test]
fn cpu_backend_reports_cpu_kind() {
    let on = ready(StubEngine::echo());
    let off = CpuBackend::new(Box::new(StubEngine::echo()), false);
    assert_eq!(on.kind(), BackendKind::Cpu);
    assert_eq!(off.kind(), BackendKind::Cpu);
    assert_ne!(on.kind(), BackendKind::RemoteGpu);
}

#[test]
fn cpu_backend_off_is_not_available() {
    let backend = CpuBackend::new(Box::new(StubEngine::echo()), false);
    assert!(!backend.available());
    let work = Work::new("hello", "").unwrap();
    let (result, chunks) = run(&backend, &work);
    assert_eq!(result, Err(InferenceError::NotAvailable));
    assert!(chunks.is_empty());
}

#[test]
fn echo_streams_contiguous_offsets_from_zero() {
    let backend = ready(StubEngine::echo());
    assert!(backend.available());
    let work = Work::new("hello world", "").unwrap();
    let (result, chunks) = run(&backend, &work);
    assert_eq!(result, Ok(Finish::Stop));
    assert!(chunks.len() > 1);
    assert_eq!(chunks[0].0, 0);
    let end = assert_contiguous(0, &chunks);
    assert_eq!(joined(&chunks), "stub: hello world");
    assert_eq!(end, "stub: hello world".len());
}

#[test]
fn echo_handles_multibyte_text() {
    let backend = ready(StubEngine::echo());
    let work = Work::new("héllo wörld ✓✓✓", "").unwrap();
    let (result, chunks) = run(&backend, &work);
    assert_eq!(result, Ok(Finish::Stop));
    assert_contiguous(0, &chunks);
    assert_eq!(joined(&chunks), "stub: héllo wörld ✓✓✓");
}

#[test]
fn continuation_starts_at_partial_len() {
    let backend = ready(StubEngine::echo());
    let partial = "é so far";
    let work = Work::new("hello", partial).unwrap();
    let (result, chunks) = run(&backend, &work);
    assert_eq!(result, Ok(Finish::Stop));
    assert!(!chunks.is_empty());
    assert_eq!(chunks[0].0, partial.len());
    let end = assert_contiguous(partial.len(), &chunks);
    assert_eq!(end, partial.len() + joined(&chunks).len());
    assert!(joined(&chunks).starts_with("stub: "));
}

#[test]
fn endless_is_capped_exactly() {
    let backend = ready(StubEngine::endless());
    let work = Work::new("go", "").unwrap();
    let (result, chunks) = run(&backend, &work);
    assert_eq!(result, Ok(Finish::Length));
    let end = assert_contiguous(0, &chunks);
    assert_eq!(end, MAX_ANSWER_BYTES);
}

#[test]
fn endless_with_partial_is_capped_exactly() {
    let backend = ready(StubEngine::endless());
    let partial = "p".repeat(12000);
    let work = Work::new("go", &partial).unwrap();
    let (result, chunks) = run(&backend, &work);
    assert_eq!(result, Ok(Finish::Length));
    let end = assert_contiguous(12000, &chunks);
    assert_eq!(end, MAX_ANSWER_BYTES);
}

#[test]
fn full_partial_finishes_with_length_and_no_chunks() {
    let backend = ready(StubEngine::endless());
    let partial = "p".repeat(MAX_ANSWER_BYTES);
    let work = Work::new("go", &partial).unwrap();
    let (result, chunks) = run(&backend, &work);
    assert_eq!(result, Ok(Finish::Length));
    assert!(chunks.is_empty());
}

#[test]
fn wide_engine_fills_cap_exactly_when_even() {
    let backend = CpuBackend::new(Box::new(WideEngine), true);
    let work = Work::new("go", "").unwrap();
    let (result, chunks) = run(&backend, &work);
    assert_eq!(result, Ok(Finish::Length));
    let end = assert_contiguous(0, &chunks);
    assert_eq!(end, MAX_ANSWER_BYTES);
    assert!(chunks.iter().all(|(_, t)| t == "é"));
}

#[test]
fn wide_engine_cuts_on_char_boundary() {
    let backend = CpuBackend::new(Box::new(WideEngine), true);
    // One byte stored leaves an odd budget: the last "é" cannot fit.
    let work = Work::new("go", "a").unwrap();
    let (result, chunks) = run(&backend, &work);
    assert_eq!(result, Ok(Finish::Length));
    let end = assert_contiguous(1, &chunks);
    assert!(end <= MAX_ANSWER_BYTES);
    assert_eq!(end, MAX_ANSWER_BYTES - 1);
    assert!(chunks.iter().all(|(_, t)| t == "é"));
}

#[test]
fn cancel_before_start_yields_cancelled() {
    let backend = ready(StubEngine::endless());
    let work = Work::new("go", "").unwrap();
    let cancel = AtomicBool::new(true);
    let mut count = 0usize;
    let result = backend.generate(&work, &cancel, &mut |_c: Chunk<'_>| {
        count += 1;
        true
    });
    assert_eq!(result, Err(InferenceError::Cancelled));
    assert_eq!(count, 0);
}

#[test]
fn cancel_during_stream_yields_cancelled() {
    let backend = ready(StubEngine::endless());
    let work = Work::new("go", "").unwrap();
    let cancel = AtomicBool::new(false);
    let mut count = 0usize;
    let result = backend.generate(&work, &cancel, &mut |_c: Chunk<'_>| {
        count += 1;
        if count == 3 {
            cancel.store(true, Ordering::SeqCst);
        }
        true
    });
    assert_eq!(result, Err(InferenceError::Cancelled));
    assert_eq!(count, 3);
}

#[test]
fn sink_returning_false_yields_cancelled() {
    let backend = ready(StubEngine::endless());
    let work = Work::new("go", "").unwrap();
    let cancel = AtomicBool::new(false);
    let mut count = 0usize;
    let result = backend.generate(&work, &cancel, &mut |_c: Chunk<'_>| {
        count += 1;
        count < 2
    });
    assert_eq!(result, Err(InferenceError::Cancelled));
    assert_eq!(count, 2);
}

#[test]
fn failing_engine_message_is_sanitised() {
    let backend = ready(StubEngine::failing());
    let work = Work::new("go", "").unwrap();
    let (result, chunks) = run(&backend, &work);
    assert!(chunks.is_empty());
    match result {
        Err(InferenceError::Engine(msg)) => {
            assert!(!msg.contains("/secret/path"));
            assert!(!msg.contains('\n'));
            let shown = InferenceError::Engine(msg).to_string();
            assert!(shown.starts_with("engine error"));
            assert!(!shown.contains("/secret/path"));
            assert!(!shown.contains('\n'));
        }
        other => panic!("expected engine error, got {other:?}"),
    }
}

#[test]
fn engine_error_display_has_no_control_characters() {
    let long = format!("first\nsecond\r\u{1b}{}", "z".repeat(500));
    let shown = InferenceError::Engine(long).to_string();
    assert!(!shown.chars().any(char::is_control));
    assert!(shown.chars().count() <= 200);
}

#[test]
fn bad_chunk_text_is_rejected() {
    let backend = CpuBackend::new(Box::new(BadTextEngine), true);
    let work = Work::new("go", "").unwrap();
    let (result, chunks) = run(&backend, &work);
    assert_eq!(result, Err(InferenceError::BadText));
    assert_eq!(chunks, vec![(0usize, "ok ".to_owned())]);
}

// ---- config ----

fn temp_path(tag: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "opos-linkd-tests-core-{}-{}",
        std::process::id(),
        tag
    ))
}

#[test]
fn config_is_off_by_default() {
    let cfg = BackendConfig::from_env_values(None, None);
    assert!(!cfg.enabled);
    assert_eq!(cfg.status, BackendStatus::Off);
    assert_eq!(cfg.model, None);
}

#[test]
fn config_only_exact_one_enables() {
    for value in ["", "0", "true", "yes", "on", " 1", "1 ", "11"] {
        let cfg = BackendConfig::from_env_values(Some(value), None);
        assert!(!cfg.enabled, "value {value:?}");
        assert_eq!(cfg.status, BackendStatus::Off);
    }
}

#[test]
fn config_model_without_enable_stays_off() {
    let path = temp_path("off-model");
    std::fs::write(&path, b"not a model").unwrap();
    let cfg = BackendConfig::from_env_values(None, path.to_str());
    let _ = std::fs::remove_file(&path);
    assert_eq!(cfg.status, BackendStatus::Off);
}

#[test]
fn config_enabled_without_model_is_no_model() {
    let cfg = BackendConfig::from_env_values(Some("1"), None);
    assert!(cfg.enabled);
    assert_eq!(cfg.status, BackendStatus::NoModel);
    let empty = BackendConfig::from_env_values(Some("1"), Some(""));
    assert_eq!(empty.status, BackendStatus::NoModel);
    assert_eq!(empty.model, None);
}

#[test]
fn config_relative_path_is_no_model() {
    let cfg = BackendConfig::from_env_values(Some("1"), Some("Cargo.toml"));
    assert_eq!(cfg.status, BackendStatus::NoModel);
    let cfg = BackendConfig::from_env_values(Some("1"), Some("./Cargo.toml"));
    assert_eq!(cfg.status, BackendStatus::NoModel);
}

#[test]
fn config_missing_file_is_no_model() {
    let path = temp_path("missing");
    let _ = std::fs::remove_file(&path);
    let cfg = BackendConfig::from_env_values(Some("1"), path.to_str());
    assert_eq!(cfg.status, BackendStatus::NoModel);
}

#[test]
fn config_directory_is_no_model() {
    let dir = temp_path("dir");
    std::fs::create_dir_all(&dir).unwrap();
    let cfg = BackendConfig::from_env_values(Some("1"), dir.to_str());
    let _ = std::fs::remove_dir(&dir);
    assert_eq!(cfg.status, BackendStatus::NoModel);
}

#[cfg(unix)]
#[test]
fn config_symlink_is_no_model() {
    let target = temp_path("link-target");
    let link = temp_path("link");
    std::fs::write(&target, b"not a model").unwrap();
    let _ = std::fs::remove_file(&link);
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let cfg = BackendConfig::from_env_values(Some("1"), link.to_str());
    let _ = std::fs::remove_file(&link);
    let _ = std::fs::remove_file(&target);
    assert_eq!(cfg.status, BackendStatus::NoModel);
}

#[test]
fn config_real_file_is_ready() {
    let path = temp_path("ready");
    std::fs::write(&path, b"not a model").unwrap();
    let cfg = BackendConfig::from_env_values(Some("1"), path.to_str());
    let _ = std::fs::remove_file(&path);
    assert!(cfg.enabled);
    assert_eq!(cfg.status, BackendStatus::Ready);
    assert_eq!(cfg.model.as_deref(), Some(path.as_path()));
}

#[test]
fn status_line_and_debug_never_contain_the_path() {
    let path = temp_path("status");
    let path_str = path.to_str().unwrap().to_owned();
    std::fs::write(&path, b"not a model").unwrap();
    let ready = BackendConfig::from_env_values(Some("1"), Some(&path_str));
    let off = BackendConfig::from_env_values(None, Some(&path_str));
    let _ = std::fs::remove_file(&path);
    let no_model = BackendConfig::from_env_values(Some("1"), Some(&path_str));

    assert_eq!(off.status_line(), "cpu backend: off");
    assert_eq!(no_model.status_line(), "cpu backend: no model installed");
    assert_eq!(ready.status_line(), "cpu backend: ready");

    for cfg in [&off, &no_model, &ready] {
        let line = cfg.status_line();
        assert!(!line.contains(&path_str));
        assert!(!line.contains("opos-linkd-tests-core"));
        assert!(!line.contains('\n'));
        let debug = format!("{cfg:?}");
        assert!(!debug.contains(&path_str));
        assert!(!debug.contains("opos-linkd-tests-core"));
    }
}

#[test]
fn backend_follows_config_status() {
    let off = BackendConfig::from_env_values(None, None);
    let backend = CpuBackend::new(
        Box::new(StubEngine::echo()),
        off.status == BackendStatus::Ready,
    );
    assert!(!backend.available());
    let work = Work::new("hello", "").unwrap();
    let (result, _) = run(&backend, &work);
    assert_eq!(result, Err(InferenceError::NotAvailable));
}
