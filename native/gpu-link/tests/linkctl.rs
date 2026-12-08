// SPDX-License-Identifier: GPL-3.0-or-later
// Written by Codex. All history entries and service failures are synthetic.
#![cfg(unix)]

use opos_gpu_link::history::{
    Entry, EntryKind, FileStore, HistoryError, HistoryStore, IdentityCodec, MemoryStore, Stats,
};
use opos_gpu_link::history_service::HistoryService;
use opos_gpu_link::history_socket::{bind, serve};
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

static NEXT_DIR: AtomicUsize = AtomicUsize::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        loop {
            let path = std::env::temp_dir().join(format!(
                "lc-{}-{}",
                std::process::id(),
                NEXT_DIR.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("temp dir: {error}"),
            }
        }
    }

    fn socket(&self) -> PathBuf {
        self.0.join("s")
    }

    fn serve(&self, store: Arc<dyn HistoryStore>) {
        let listener = bind(&self.socket()).unwrap();
        // Public serve owns its accept loop until process exit. The temp path
        // is removed by Drop; no external daemon or device is contacted.
        thread::spawn(move || serve(listener, Arc::new(HistoryService::new(store))));
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn cli(args: &[&str], socket: Option<&Path>, env_socket: Option<&Path>) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_opos-linkctl"));
    command.env_remove("OPOS_LINKD_HISTORY_SOCKET");
    if let Some(path) = env_socket {
        command.env("OPOS_LINKD_HISTORY_SOCKET", path);
    }
    if let Some(path) = socket {
        command.arg("--socket").arg(path);
    }
    command.args(args).output().unwrap()
}

fn success(output: &Output, stdout: &str) {
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(output.stdout, stdout.as_bytes());
    assert!(output.stderr.is_empty(), "{output:?}");
}

fn failure(output: &Output, code: i32) {
    assert_eq!(output.status.code(), Some(code), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    let stderr = std::str::from_utf8(&output.stderr).unwrap();
    assert!(stderr.starts_with("opos-linkctl: "), "{stderr:?}");
    assert!(stderr.ends_with('\n'), "{stderr:?}");
    assert_eq!(stderr.lines().count(), 1, "{stderr:?}");
    assert!(!stderr.contains('\r'));
}

fn fill(store: &dyn HistoryStore) {
    for (at_unix, text) in [(42, "synthetic"), (-7, "test")] {
        store
            .append(&Entry {
                at_unix,
                kind: EntryKind::Note,
                text: text.into(),
            })
            .unwrap();
    }
}

#[test]
fn memory_stats_empty_and_filled_are_exact() {
    let dir = TempDir::new();
    let store = Arc::new(MemoryStore::new());
    dir.serve(store.clone());
    success(
        &cli(&["history", "stats"], Some(&dir.socket()), None),
        "entries=0\nbytes=0\noldest_unix=0\n",
    );
    fill(store.as_ref());
    success(
        &cli(&["history", "stats"], Some(&dir.socket()), None),
        "entries=2\nbytes=39\noldest_unix=-7\n",
    );
}

#[test]
fn file_stats_and_confirmed_clear_really_empty_the_store() {
    let dir = TempDir::new();
    let store = Arc::new(FileStore::open(dir.0.join("userdata"), Box::new(IdentityCodec)).unwrap());
    fill(store.as_ref());
    dir.serve(store.clone());
    success(
        &cli(&["history", "stats"], Some(&dir.socket()), None),
        "entries=2\nbytes=39\noldest_unix=-7\n",
    );
    success(
        &cli(
            &["history", "clear", "--confirm"],
            Some(&dir.socket()),
            None,
        ),
        "",
    );
    assert!(store.list().unwrap().is_empty());
    assert_eq!(
        fs::metadata(dir.0.join("userdata/history.log"))
            .unwrap()
            .len(),
        0
    );
    success(
        &cli(&["history", "stats"], Some(&dir.socket()), None),
        "entries=0\nbytes=0\noldest_unix=0\n",
    );
}

struct ClearStore {
    inner: MemoryStore,
    fail: bool,
    calls: AtomicUsize,
    completed: Mutex<Option<Instant>>,
}

impl ClearStore {
    fn new(fail: bool) -> Self {
        let inner = MemoryStore::new();
        fill(&inner);
        Self {
            inner,
            fail,
            calls: AtomicUsize::new(0),
            completed: Mutex::new(None),
        }
    }
}

impl HistoryStore for ClearStore {
    fn append(&self, entry: &Entry) -> Result<(), HistoryError> {
        self.inner.append(entry)
    }
    fn generation(&self) -> u64 {
        self.inner.generation()
    }
    fn append_at(&self, generation: u64, entry: &Entry) -> Result<bool, HistoryError> {
        self.inner.append_at(generation, entry)
    }
    fn list(&self) -> Result<Vec<Entry>, HistoryError> {
        self.inner.list()
    }
    fn stats(&self) -> Result<Stats, HistoryError> {
        self.inner.stats()
    }
    fn clear(&self) -> Result<u64, HistoryError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.fail {
            return Err(HistoryError::Io("synthetic failure\nprivate-path".into()));
        }
        thread::sleep(Duration::from_millis(300));
        let count = self.inner.clear()?;
        *self.completed.lock().unwrap() = Some(Instant::now());
        Ok(count)
    }
}

#[test]
fn clear_success_waits_for_store_completion() {
    let dir = TempDir::new();
    let store = Arc::new(ClearStore::new(false));
    dir.serve(store.clone());
    let started = Instant::now();
    let output = cli(
        &["history", "clear", "--confirm"],
        Some(&dir.socket()),
        None,
    );
    let exited = Instant::now();
    success(&output, "");
    let completed = store
        .completed
        .lock()
        .unwrap()
        .expect("clear completed before CLI exit");
    assert!(completed <= exited);
    assert!(completed.duration_since(started) >= Duration::from_millis(300));
    assert_eq!(store.calls.load(Ordering::SeqCst), 1);
    assert!(store.list().unwrap().is_empty());
}

#[test]
fn failing_clear_reports_one_line_and_preserves_entries() {
    let dir = TempDir::new();
    let store = Arc::new(ClearStore::new(true));
    let before = store.list().unwrap();
    dir.serve(store.clone());
    let output = cli(
        &["history", "clear", "--confirm"],
        Some(&dir.socket()),
        None,
    );
    failure(&output, 1);
    assert_eq!(output.stderr, b"opos-linkctl: history storage failure\n");
    assert_eq!(store.list().unwrap(), before);
    assert_eq!(store.generation(), 0);
    assert_eq!(store.calls.load(Ordering::SeqCst), 1);
}

// Records any pending connection, even one that sends no command. Since the
// child has exited before inspection, absence cannot be a server scheduling race.
struct RecordingService {
    listener: UnixListener,
    connections: usize,
    requests: Vec<String>,
    store: MemoryStore,
}

impl RecordingService {
    fn new(path: &Path) -> Self {
        let listener = bind(path).unwrap();
        listener.set_nonblocking(true).unwrap();
        let store = MemoryStore::new();
        fill(&store);
        Self {
            listener,
            connections: 0,
            requests: Vec::new(),
            store,
        }
    }

    fn record_pending(&mut self) {
        loop {
            match self.listener.accept() {
                Ok((mut stream, _)) => {
                    self.connections += 1;
                    let mut request = String::new();
                    stream.read_to_string(&mut request).unwrap();
                    self.requests.push(request);
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) => panic!("accept: {error}"),
            }
        }
    }
}

#[test]
fn unconfirmed_clear_and_usage_errors_send_no_request() {
    let dir = TempDir::new();
    let mut recording = RecordingService::new(&dir.socket());
    let before = recording.store.list().unwrap();
    for args in [
        vec!["history", "clear"],
        vec![],
        vec!["history"],
        vec!["--unknown"],
        vec!["history", "stats", "extra"],
        vec!["history", "clear", "--confirm", "extra"],
    ] {
        let output = cli(&args, None, Some(&dir.socket()));
        failure(&output, 2);
        assert!(String::from_utf8_lossy(&output.stderr).contains("Usage:"));
    }
    recording.record_pending();
    assert_eq!(recording.connections, 0);
    assert!(recording.requests.is_empty());
    assert_eq!(recording.store.list().unwrap(), before);
    assert_eq!(recording.store.generation(), 0);
}

#[test]
fn missing_socket_value_and_unknown_subcommand_are_usage_errors() {
    for args in [
        vec!["--socket"],
        vec!["history", "unknown"],
        vec!["history", "stats", "--unknown"],
    ] {
        failure(&cli(&args, None, None), 2);
    }
}

#[test]
fn unreachable_socket_fails_for_stats_and_clear() {
    let dir = TempDir::new();
    for args in [
        vec!["history", "stats"],
        vec!["history", "clear", "--confirm"],
    ] {
        failure(&cli(&args, Some(&dir.socket()), None), 1);
    }
}

#[test]
fn environment_socket_works_and_explicit_socket_wins() {
    let empty = TempDir::new();
    empty.serve(Arc::new(MemoryStore::new()));
    let filled = TempDir::new();
    let store = Arc::new(MemoryStore::new());
    fill(store.as_ref());
    filled.serve(store.clone());
    success(
        &cli(&["history", "stats"], None, Some(&filled.socket())),
        "entries=2\nbytes=39\noldest_unix=-7\n",
    );
    success(
        &cli(
            &["history", "stats"],
            Some(&empty.socket()),
            Some(&filled.socket()),
        ),
        "entries=0\nbytes=0\noldest_unix=0\n",
    );
    success(
        &cli(
            &["history", "clear", "--confirm"],
            None,
            Some(&filled.socket()),
        ),
        "",
    );
    assert!(store.list().unwrap().is_empty());
}

#[test]
fn help_and_version_have_only_stdout() {
    let version = format!("opos-linkctl {}\n", env!("CARGO_PKG_VERSION"));
    success(&cli(&["--version"], None, None), &version);
    let help = cli(&["--help"], None, None);
    assert_eq!(help.status.code(), Some(0));
    assert!(help.stderr.is_empty());
    assert!(String::from_utf8(help.stdout)
        .unwrap()
        .starts_with("Usage: opos-linkctl "));
}

fn read_request(stream: &mut UnixStream) -> String {
    stream.set_nonblocking(true).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut bytes = Vec::new();
    loop {
        assert!(Instant::now() < deadline, "request deadline");
        let mut byte = [0];
        match stream.read(&mut byte) {
            Ok(1) => {
                bytes.push(byte[0]);
                if byte[0] == b'\n' {
                    return String::from_utf8(bytes).unwrap();
                }
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(5))
            }
            other => panic!("request read: {other:?}"),
        }
    }
}

#[test]
fn malformed_and_error_replies_never_succeed() {
    for (args, expected) in [
        (vec!["history", "stats"], "STATS\n"),
        (vec!["history", "clear", "--confirm"], "CLEAR 1\n"),
    ] {
        for reply in [
            "ERR Io synthetic\n",
            "ERR ConfirmRequired\n",
            "garbage\n",
            "OK cleared=no\n",
            "OK entries=1 bytes=2 oldest_unix=no\n",
            "OK cleared=1 extra\n",
            "OK cleared=1\r\n",
            "OK",
            "",
        ] {
            let dir = TempDir::new();
            let listener = bind(&dir.socket()).unwrap();
            let server = thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                assert_eq!(read_request(&mut stream), expected);
                stream.write_all(reply.as_bytes()).unwrap();
            });
            failure(&cli(&args, Some(&dir.socket()), None), 1);
            server.join().unwrap();
        }
    }
}

#[test]
fn silent_service_is_bounded_by_five_seconds() {
    let dir = TempDir::new();
    let listener = bind(&dir.socket()).unwrap();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        assert_eq!(read_request(&mut stream), "STATS\n");
        thread::sleep(Duration::from_secs(6));
    });
    let started = Instant::now();
    failure(&cli(&["history", "stats"], Some(&dir.socket()), None), 1);
    let elapsed = started.elapsed();
    assert!(elapsed >= Duration::from_secs(4), "{elapsed:?}");
    // One second of scheduling allowance around the production five-second cap.
    assert!(elapsed < Duration::from_secs(6), "{elapsed:?}");
    server.join().unwrap();
}
