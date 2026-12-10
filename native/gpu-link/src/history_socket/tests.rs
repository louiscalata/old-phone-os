// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use crate::history::{Entry, EntryKind, HistoryError, HistoryStore, MemoryStore};
use std::io::{BufRead, BufReader};
use std::os::unix::fs::symlink;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

const TEST_TIMEOUT: Duration = Duration::from_secs(2);
static NEXT_DIR: AtomicUsize = AtomicUsize::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        loop {
            let path = std::env::temp_dir().join(format!(
                "gh-{}-{}",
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
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

// A stoppable test accept loop shares production connection admission and
// handling. The public serve loop itself is exercised separately below.
struct Server {
    dir: TempDir,
    stop: Arc<AtomicBool>,
    active: Arc<AtomicUsize>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Server {
    fn new(store: Arc<dyn HistoryStore>) -> Self {
        let dir = TempDir::new();
        let listener = bind(&dir.socket()).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let active = Arc::new(AtomicUsize::new(0));
        let thread_stop = Arc::clone(&stop);
        let thread_active = Arc::clone(&active);
        let service = Arc::new(HistoryService::new(store));
        let thread = thread::spawn(move || loop {
            let (stream, _) = listener.accept().unwrap();
            if thread_stop.load(Ordering::Acquire) {
                break;
            }
            spawn_connection(stream, Arc::clone(&service), &thread_active);
        });
        Self {
            dir,
            stop,
            active,
            thread: Some(thread),
        }
    }
    fn request(&self, line: &str) -> String {
        request(&self.dir.socket(), line, TEST_TIMEOUT).unwrap()
    }
    fn connect(&self) -> UnixStream {
        self.connect_with_timeout(TEST_TIMEOUT)
    }
    fn connect_with_timeout(&self, timeout: Duration) -> UnixStream {
        let stream = UnixStream::connect(self.dir.socket()).unwrap();
        stream.set_read_timeout(Some(timeout)).unwrap();
        stream.set_write_timeout(Some(TEST_TIMEOUT)).unwrap();
        stream
    }
    fn subscriber(&self) -> BufReader<UnixStream> {
        self.subscriber_with_timeout(TEST_TIMEOUT)
    }
    fn subscriber_with_timeout(&self, timeout: Duration) -> BufReader<UnixStream> {
        let mut stream = self.connect_with_timeout(timeout);
        stream.write_all(b"SUBSCRIBE\n").unwrap();
        let mut reader = BufReader::new(stream);
        assert_eq!(line(&mut reader), "OK subscribed\n");
        reader
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = UnixStream::connect(self.dir.socket());
        self.thread.take().unwrap().join().unwrap();
    }
}

fn line(reader: &mut impl BufRead) -> String {
    let mut reply = String::new();
    reader.read_line(&mut reply).unwrap();
    reply
}

fn wait_for(mut condition: impl FnMut() -> bool) {
    let start = Instant::now();
    while !condition() {
        assert!(start.elapsed() < TEST_TIMEOUT, "condition timed out");
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn stats_clear_and_subscribe_round_trips() {
    let store = Arc::new(MemoryStore::new());
    store
        .append(&Entry {
            at_unix: -123,
            kind: EntryKind::Ask,
            text: "synthetic".into(),
        })
        .unwrap();
    let server = Server::new(store.clone());
    let mut subscriber = server.subscriber_with_timeout(Duration::from_millis(100));
    assert_eq!(
        parse_stats_reply(&server.request("STATS")),
        Some(store.stats().unwrap())
    );
    assert_eq!(server.request("CLEAR 0"), "ERR ConfirmRequired");
    assert_eq!(store.stats().unwrap().entries, 1);
    assert_eq!(parse_clear_reply(&server.request("CLEAR 1")), Ok(1));
    let event = line(&mut subscriber);
    let timestamp = event.strip_prefix("CLEARED cleared=1 at_unix=").unwrap();
    assert!(timestamp.trim_end().parse::<i64>().is_ok());
    assert!(store.list().unwrap().is_empty());
    assert_eq!(
        server.request("STATS"),
        "OK entries=0 bytes=0 oldest_unix=0"
    );
    let error = subscriber.read_line(&mut String::new()).unwrap_err();
    assert!(matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    ));
    drop(subscriber);
    wait_for(|| server.active.load(Ordering::Acquire) == 0);
}

#[test]
fn junk_invalid_utf8_and_overlong_requests_are_rejected() {
    let server = Server::new(Arc::new(MemoryStore::new()));
    for request in [
        b"junk\n".to_vec(),
        b"\n".to_vec(),
        b"STATS\r\n".to_vec(),
        b"STATS \n".to_vec(),
        b"CLEAR 2\n".to_vec(),
        b"\xff\n".to_vec(),
        [vec![b'x'; 64], vec![b'\n']].concat(),
        vec![b'x'; 65],
    ] {
        let mut stream = server.connect();
        stream.write_all(&request).unwrap();
        assert_eq!(line(&mut BufReader::new(stream)), "ERR BadRequest\n");
        wait_for(|| server.active.load(Ordering::Acquire) == 0);
    }
    let mut stream = server.connect();
    stream.write_all(b"STATS").unwrap();
    stream.shutdown(std::net::Shutdown::Write).unwrap();
    assert_eq!(line(&mut BufReader::new(stream)), "ERR BadRequest\n");
}

#[test]
fn bind_creates_parents_replaces_stale_socket_and_sets_mode() {
    let dir = TempDir::new();
    let path = dir.0.join("sub/s");
    drop(bind(&path).unwrap());
    assert!(fs::symlink_metadata(&path).unwrap().file_type().is_socket());
    let _listener = bind(&path).unwrap();
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o660
    );
}

#[test]
fn bind_preserves_regular_files_directories_and_symlinks() {
    let dir = TempDir::new();
    let path = dir.socket();
    fs::write(&path, b"synthetic sentinel").unwrap();
    assert_eq!(
        bind(&path).unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
    assert_eq!(fs::read(&path).unwrap(), b"synthetic sentinel");
    for target in [path.clone(), dir.0.join("absent"), dir.0.join("socket")] {
        let listener = (target.file_name().unwrap() == "socket").then(|| bind(&target).unwrap());
        let link = dir.0.join("link");
        symlink(&target, &link).unwrap();
        assert_eq!(
            bind(&link).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read_link(&link).unwrap(), target);
        fs::remove_file(&link).unwrap();
        drop(listener);
    }
    assert_eq!(
        bind(&dir.0).unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
}

#[test]
fn connection_cap_closes_extras_and_reclaims_idle_subscribers() {
    let server = Server::new(Arc::new(MemoryStore::new()));
    let mut subscribers: Vec<_> = (0..8).map(|_| server.subscriber()).collect();
    assert_eq!(server.active.load(Ordering::Acquire), 8);
    for _ in 0..3 {
        let mut extra = server.connect();
        let mut byte = [0];
        match extra.read(&mut byte) {
            Ok(0) => {}
            Err(error) if error.kind() == io::ErrorKind::ConnectionReset => {}
            other => panic!("extra connection was not closed: {other:?}"),
        }
    }
    drop(subscribers.pop());
    wait_for(|| server.active.load(Ordering::Acquire) == 7);
    assert_eq!(
        server.request("STATS"),
        "OK entries=0 bytes=0 oldest_unix=0"
    );
    drop(subscribers);
    wait_for(|| server.active.load(Ordering::Acquire) == 0);
}

#[test]
fn idle_request_times_out_but_subscriber_remains_open() {
    let server = Server::new(Arc::new(MemoryStore::new()));
    let mut subscriber = server.subscriber();
    let mut idle = server.connect_with_timeout(Duration::from_secs(7));
    idle.write_all(b"STA").unwrap();
    let start = Instant::now();
    assert_eq!(line(&mut BufReader::new(idle)), "ERR BadRequest\n");
    assert!(start.elapsed() >= Duration::from_secs(4));
    assert!(start.elapsed() < Duration::from_secs(7));
    assert_eq!(server.request("CLEAR 1"), "OK cleared=0");
    assert!(line(&mut subscriber).starts_with("CLEARED cleared=0 at_unix="));
}

#[test]
fn public_serve_dispatches_a_queued_client_and_reports_accept_failure() {
    let dir = TempDir::new();
    let listener = bind(&dir.socket()).unwrap();
    listener.set_nonblocking(true).unwrap();
    let mut client = UnixStream::connect(dir.socket()).unwrap();
    client.set_read_timeout(Some(TEST_TIMEOUT)).unwrap();
    client.set_write_timeout(Some(TEST_TIMEOUT)).unwrap();
    client.write_all(b"STATS\n").unwrap();
    let error = serve(
        listener,
        Arc::new(HistoryService::new(Arc::new(MemoryStore::new()))),
    )
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
    assert_eq!(
        line(&mut BufReader::new(client)),
        "OK entries=0 bytes=0 oldest_unix=0\n"
    );
}

struct BrokenStore;
impl HistoryStore for BrokenStore {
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
        Err(HistoryError::Io("/synthetic/private\npath".into()))
    }
    fn clear(&self) -> Result<u64, HistoryError> {
        panic!("synthetic store panic")
    }
}

#[test]
fn errors_are_sanitized_and_panics_release_connection_slots() {
    let server = Server::new(Arc::new(BrokenStore));
    assert_eq!(server.request("STATS"), "ERR Io history storage failure");
    wait_for(|| server.active.load(Ordering::Acquire) == 0);
    let mut stream = server.connect();
    stream.write_all(b"CLEAR 1\n").unwrap();
    assert_eq!(stream.read(&mut [0_u8; 1]).unwrap(), 0);
    wait_for(|| server.active.load(Ordering::Acquire) == 0);
    assert_eq!(server.request("CLEAR 0"), "ERR ConfirmRequired");
}

#[test]
fn client_parsers_reject_malformed_replies() {
    assert_eq!(
        parse_clear_reply("OK cleared=18446744073709551615\n"),
        Ok(u64::MAX)
    );
    assert_eq!(
        parse_clear_reply("ERR ConfirmRequired"),
        Err(ClientError::ConfirmRequired)
    );
    assert_eq!(
        parse_clear_reply("ERR Io storage failed"),
        Err(ClientError::Io("history storage failure".into()))
    );
    for reply in [
        "OK cleared=-1",
        "OK cleared=+1",
        "OK cleared=1 extra",
        "OK cleared=",
        "OK cleared=18446744073709551616",
        "ERR Io ",
        "ERR Io bad\rpath",
        "ERR Io bad\npath",
        "ERR BadRequest",
        "OK cleared=1\n\n",
    ] {
        assert_eq!(
            parse_clear_reply(reply),
            Err(ClientError::Protocol),
            "{reply:?}"
        );
    }
    let valid = "OK entries=2 bytes=34 oldest_unix=-9223372036854775808\n";
    assert_eq!(parse_stats_reply(valid).unwrap().oldest_unix, i64::MIN);
    for reply in [
        "OK entries=0 bytes=0 oldest_unix=1",
        "OK entries=-1 bytes=0 oldest_unix=0",
        "OK entries=+1 bytes=0 oldest_unix=0",
        "OK entries=1 bytes=0 oldest_unix=+1",
        "OK entries=1 bytes=0 oldest_unix=9223372036854775808",
        "OK entries=1 bytes=0 oldest_unix=0 extra",
        "OK bytes=0 entries=0 oldest_unix=0",
        "OK entries=1  bytes=0 oldest_unix=0",
        "OK entries=1 bytes=0 oldest_unix=0\r\n",
    ] {
        assert_eq!(parse_stats_reply(reply), None, "{reply:?}");
    }
}

#[test]
fn request_validates_input_and_bounds_wait_for_reply() {
    let dir = TempDir::new();
    for command in ["STATS\nCLEAR 1", "STATS\r", &"x".repeat(65)] {
        assert_eq!(
            request(&dir.socket(), command, TEST_TIMEOUT)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
    }
    assert_eq!(
        request(&dir.socket(), "STATS", Duration::ZERO)
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidInput
    );
    let listener = bind(&dir.socket()).unwrap();
    // A listening socket queues the connection but never sends a reply.
    let start = Instant::now();
    let error = request(&dir.socket(), "STATS", Duration::from_millis(100)).unwrap_err();
    assert!(matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    ));
    assert!(start.elapsed() < TEST_TIMEOUT);
    drop(listener);
}

#[test]
fn buffered_reply_is_read_after_peer_has_closed() {
    let (mut client, mut peer) = UnixStream::pair().unwrap();
    client.set_nonblocking(true).unwrap();
    peer.set_nonblocking(true).unwrap();
    peer.write_all(b"OK cleared=0\n").unwrap();
    drop(peer);
    assert_eq!(
        read_line(&mut client, MAX_REPLY, Instant::now() + TEST_TIMEOUT).unwrap(),
        "OK cleared=0"
    );
}

#[test]
fn trickled_bytes_do_not_extend_the_line_deadline() {
    let (mut client, mut peer) = UnixStream::pair().unwrap();
    client.set_nonblocking(true).unwrap();
    peer.set_nonblocking(true).unwrap();
    let writer = thread::spawn(move || {
        for _ in 0..100 {
            if peer.write_all(b"x").is_err() {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
    });
    let start = Instant::now();
    let timeout = Duration::from_millis(150);
    let error = read_line(&mut client, MAX_LINE, start + timeout).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    assert!(start.elapsed() >= timeout);
    assert!(start.elapsed() < TEST_TIMEOUT);
    drop(client);
    writer.join().unwrap();
}

#[test]
fn unconsumed_writes_stop_at_the_deadline() {
    let (mut client, _peer) = UnixStream::pair().unwrap();
    client.set_nonblocking(true).unwrap();
    let start = Instant::now();
    let timeout = Duration::from_millis(100);
    let error =
        write_before(&mut client, &vec![b'x'; 4 * 1024 * 1024], start + timeout).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    assert!(start.elapsed() >= timeout);
    assert!(start.elapsed() < TEST_TIMEOUT);
}
