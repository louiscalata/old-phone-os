// SPDX-License-Identifier: GPL-3.0-or-later
// Written by Codex. Real local processes, synthetic history only.
#![cfg(unix)]

use opos_gpu_link::history::{Entry, EntryKind, FileStore, HistoryStore, IdentityCodec};
use std::fs;
use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::os::unix::net::UnixDatagram;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

static NEXT_DIR: AtomicUsize = AtomicUsize::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        loop {
            let path = std::env::temp_dir().join(format!(
                "ld-{}-{}",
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

    fn state(&self) -> PathBuf {
        self.0.join("state")
    }

    fn log(&self) -> PathBuf {
        self.state().join("history/history.log")
    }

    fn seed(&self) {
        let store = FileStore::open(self.state().join("history"), Box::new(IdentityCodec)).unwrap();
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
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Daemon {
    child: Child,
    address: SocketAddr,
    notify: UnixDatagram,
}

impl Daemon {
    fn start(dir: &TempDir, socket: Option<&Path>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let notify_path = dir.0.join("n");
        let notify = UnixDatagram::bind(&notify_path).unwrap();
        notify.set_nonblocking(true).unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_opos-linkd"));
        command
            .arg("--listen")
            .arg(address.to_string())
            .arg("--state-dir")
            .arg(dir.state())
            .env_remove("STATE_DIRECTORY")
            .env("RUNTIME_DIRECTORY", &dir.0)
            .env("NOTIFY_SOCKET", notify_path)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(socket) = socket {
            command.arg("--history-socket").arg(socket);
        }
        drop(listener);
        Self {
            child: command.spawn().unwrap(),
            address,
            notify,
        }
    }

    fn ready(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut message = [0; 128];
        loop {
            assert!(self.child.try_wait().unwrap().is_none(), "daemon exited");
            match self.notify.recv(&mut message) {
                Ok(count) => {
                    assert_eq!(&message[..count], b"READY=1\nSTATUS=listening\n");
                    return;
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(error) => panic!("notify: {error}"),
            }
            assert!(Instant::now() < deadline, "readiness deadline");
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn health(&self) -> io::Result<String> {
        let mut stream = TcpStream::connect_timeout(&self.address, Duration::from_millis(100))?;
        stream.set_read_timeout(Some(Duration::from_millis(200)))?;
        stream.set_write_timeout(Some(Duration::from_millis(200)))?;
        stream.write_all(b"GET /healthz HTTP/1.1\r\nHost: localhost\r\n\r\n")?;
        stream.shutdown(Shutdown::Write)?;
        let mut response = String::new();
        stream.read_to_string(&mut response)?;
        Ok(response)
    }

    fn failed_before_ready(&mut self, expected: &str) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            assert!(
                self.health().is_err(),
                "healthz served during failed startup"
            );
            if let Some(status) = self.child.try_wait().unwrap() {
                assert_eq!(status.code(), Some(1));
                break;
            }
            assert!(Instant::now() < deadline, "failure exit deadline");
            thread::sleep(Duration::from_millis(10));
        }
        assert!(self.health().is_err());
        let mut message = [0; 128];
        assert_eq!(
            self.notify.recv(&mut message).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        let mut stderr = String::new();
        self.child
            .stderr
            .take()
            .unwrap()
            .read_to_string(&mut stderr)
            .unwrap();
        assert_eq!(stderr.lines().count(), 1, "{stderr:?}");
        assert_eq!(stderr, format!("opos-linkd: {expected}\n"));
        let mut stdout = Vec::new();
        self.child
            .stdout
            .take()
            .unwrap()
            .read_to_end(&mut stdout)
            .unwrap();
        assert!(stdout.is_empty());
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn cli(socket: &Path, args: &[&str], expected: &str) {
    let output = Command::new(env!("CARGO_BIN_EXE_opos-linkctl"))
        .env_remove("OPOS_LINKD_HISTORY_SOCKET")
        .arg("--socket")
        .arg(socket)
        .args(args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(output.stdout, expected.as_bytes());
    assert!(output.stderr.is_empty(), "{output:?}");
}

#[test]
fn seeded_history_is_served_cleared_and_health_stays_ok() {
    let dir = TempDir::new();
    dir.seed();
    let socket = dir.0.join("s");
    let mut daemon = Daemon::start(&dir, Some(&socket));
    daemon.ready();
    assert!(
        !dir.0.join("history.sock").exists(),
        "explicit path overrides runtime default"
    );
    cli(
        &socket,
        &["history", "stats"],
        "entries=2\nbytes=39\noldest_unix=-7\n",
    );
    cli(&socket, &["history", "clear", "--confirm"], "");
    cli(
        &socket,
        &["history", "stats"],
        "entries=0\nbytes=0\noldest_unix=0\n",
    );
    assert_eq!(fs::metadata(dir.log()).unwrap().len(), 0);
    let response = daemon.health().unwrap();
    assert!(response.starts_with("HTTP/1.1 200 OK\r\n"));
    assert!(response.ends_with("\r\n\r\nok\n"));
}

#[test]
fn runtime_directory_supplies_default_socket() {
    let dir = TempDir::new();
    let mut daemon = Daemon::start(&dir, None);
    daemon.ready();
    cli(
        &dir.0.join("history.sock"),
        &["history", "stats"],
        "entries=0\nbytes=0\noldest_unix=0\n",
    );
}

#[test]
fn regular_file_at_socket_fails_without_replacing_it() {
    let dir = TempDir::new();
    let socket = dir.0.join("s");
    fs::write(&socket, b"synthetic existing file").unwrap();
    let mut daemon = Daemon::start(&dir, Some(&socket));
    daemon.failed_before_ready("failed to bind history socket");
    assert_eq!(fs::read(socket).unwrap(), b"synthetic existing file");
}

#[test]
fn non_directory_socket_parent_fails_before_readiness() {
    let dir = TempDir::new();
    let parent = dir.0.join("p");
    fs::write(&parent, b"synthetic parent blocker").unwrap();
    let mut daemon = Daemon::start(&dir, Some(&parent.join("s")));
    daemon.failed_before_ready("failed to bind history socket");
    assert_eq!(fs::read(parent).unwrap(), b"synthetic parent blocker");
}

#[test]
fn corrupt_history_fails_before_readiness_and_preserves_log() {
    let dir = TempDir::new();
    dir.seed();
    let mut corrupt = fs::read(dir.log()).unwrap();
    corrupt[12] = 99; // Complete first record with an invalid kind, not a truncated tail.
    fs::write(dir.log(), &corrupt).unwrap();
    let socket = dir.0.join("s");
    let mut daemon = Daemon::start(&dir, Some(&socket));
    daemon.failed_before_ready("cannot open history; existing history.log may be unreadable or corrupt and must be inspected or removed by an operator");
    assert_eq!(fs::read(dir.log()).unwrap(), corrupt);
    assert!(!socket.exists());
}
