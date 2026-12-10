// SPDX-License-Identifier: GPL-3.0-or-later
//! Unix-only, local History transport. Each connection accepts one request.
//! Request lines contain at most 64 bytes, excluding the required LF. CRLF,
//! invalid UTF-8, extra whitespace and unknown commands are rejected.
//! SUBSCRIBE keeps the connection open until disconnect or write failure.
//! The socket directory must be controlled by the service manager, which also
//! supplies group ownership. The protocol does not add authentication.
//!
//! This adapter does not decide the OPEN host OS targets or other amendment
//! questions documented in [`crate::history`].

#![cfg(unix)]

use std::fmt;
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};

use crate::history::Stats;
use crate::history_service::{HistoryService, ServiceError};

const MAX_LINE: usize = 64;
const MAX_REPLY: usize = 256;
const MAX_CONNECTIONS: usize = 8;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
const IO_POLL: Duration = Duration::from_millis(5);
const SUBSCRIBER_POLL: Duration = Duration::from_millis(50);

/// Replace an existing socket, refusing files, directories and symlinks.
/// Call only in a trusted directory; this does not arbitrate two live servers.
pub fn bind(path: &Path) -> io::Result<UnixListener> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)?;
    }
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_socket() => fs::remove_file(path)?,
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "refusing to replace a non-socket",
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let listener = UnixListener::bind(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o660))?;
    Ok(listener)
}

/// Accept until the listener fails. Client I/O runs only in connection threads;
/// excess clients are closed immediately. Panics release the connection slot.
pub fn serve(listener: UnixListener, service: Arc<HistoryService>) -> io::Result<()> {
    let active = Arc::new(AtomicUsize::new(0));
    loop {
        match listener.accept() {
            Ok((stream, _)) => spawn_connection(stream, Arc::clone(&service), &active),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
}

struct ConnectionSlot(Arc<AtomicUsize>);

impl Drop for ConnectionSlot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn spawn_connection(stream: UnixStream, service: Arc<HistoryService>, active: &Arc<AtomicUsize>) {
    // Configure before any I/O. Nonblocking deadlines avoid changing socket
    // timeouts after a peer closes (which can fail with EINVAL on macOS).
    if stream.set_nonblocking(true).is_err() {
        return;
    }
    let deadline = Instant::now() + REQUEST_TIMEOUT;
    let mut count = active.load(Ordering::Acquire);
    loop {
        if count >= MAX_CONNECTIONS {
            return;
        }
        match active.compare_exchange_weak(count, count + 1, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => break,
            Err(current) => count = current,
        }
    }
    let slot = ConnectionSlot(Arc::clone(active));
    // On spawn failure the closure (including stream and slot) is dropped.
    let _ = thread::Builder::new()
        .name("history-client".to_owned())
        .spawn(move || {
            let _slot = slot;
            let _ = catch_unwind(AssertUnwindSafe(|| {
                handle_connection(stream, &service, deadline)
            }));
        });
}

fn handle_connection(
    mut stream: UnixStream,
    service: &HistoryService,
    deadline: Instant,
) -> io::Result<()> {
    let line = match read_line(&mut stream, MAX_LINE, deadline) {
        Ok(line) => line,
        // Allow a bounded error reply even when the request deadline expired.
        Err(_) => {
            return write_before(
                &mut stream,
                b"ERR BadRequest\n",
                Instant::now() + REQUEST_TIMEOUT,
            );
        }
    };
    let reply = match line.as_str() {
        "STATS" => match service.stats() {
            Ok(stats) => format!(
                "OK entries={} bytes={} oldest_unix={}\n",
                stats.entries, stats.bytes, stats.oldest_unix
            ),
            Err(error) => error_reply(error),
        },
        "CLEAR 0" | "CLEAR 1" => match service.clear(line == "CLEAR 1") {
            Ok(cleared) => format!("OK cleared={cleared}\n"),
            Err(error) => error_reply(error),
        },
        "SUBSCRIBE" => return subscribe(stream, service),
        _ => "ERR BadRequest\n".to_owned(),
    };
    write_before(
        &mut stream,
        reply.as_bytes(),
        Instant::now() + REQUEST_TIMEOUT,
    )
}

fn error_reply(error: ServiceError) -> String {
    match error {
        ServiceError::ConfirmRequired => "ERR ConfirmRequired\n".to_owned(),
        ServiceError::Io(_) => format!("ERR Io {error}\n"),
    }
}

fn subscribe(mut stream: UnixStream, service: &HistoryService) -> io::Result<()> {
    // Register before acknowledging so a clear immediately after the ACK
    // cannot be missed. The ACK is always written before any queued event.
    let events = service.subscribe();
    stream.write_all(b"OK subscribed\n")?;
    loop {
        // No request timeout for subscribers. Polling the read half observes
        // idle peer closes without a second thread or an OS-specific syscall.
        match stream.read(&mut [0_u8; 1]) {
            Ok(_) => return Ok(()), // EOF or unexpected data after SUBSCRIBE.
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
        match events.recv_timeout(SUBSCRIBER_POLL) {
            Ok(event) => stream.write_all(
                format!(
                    "CLEARED cleared={} at_unix={}\n",
                    event.cleared, event.at_unix
                )
                .as_bytes(),
            )?,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
        }
    }
}

fn remaining(deadline: Instant) -> io::Result<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|remaining| !remaining.is_zero())
        .ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "socket I/O timed out"))
}

// The caller configures nonblocking mode before any I/O. One fixed deadline
// bounds the entire line, including a peer that trickles bytes without LF.
fn read_line(stream: &mut UnixStream, limit: usize, deadline: Instant) -> io::Result<String> {
    let mut bytes = Vec::with_capacity(limit);
    loop {
        remaining(deadline)?;
        let mut byte = [0];
        match stream.read(&mut byte) {
            Ok(0) => return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "missing LF")),
            Ok(_) if byte[0] == b'\n' => {
                return String::from_utf8(bytes)
                    .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid UTF-8"));
            }
            Ok(_) if bytes.len() == limit => {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "line too long"));
            }
            Ok(_) => bytes.push(byte[0]),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(remaining(deadline)?.min(IO_POLL));
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
}

fn write_before(stream: &mut UnixStream, mut bytes: &[u8], deadline: Instant) -> io::Result<()> {
    while !bytes.is_empty() {
        remaining(deadline)?;
        match stream.write(bytes) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "socket write failed",
                ))
            }
            Ok(written) => bytes = &bytes[written..],
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(remaining(deadline)?.min(IO_POLL));
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// Send one command and return its first reply without LF. One `timeout` bounds
/// the write and reply read together; std's local socket connect has no timeout.
/// SUBSCRIBE callers needing events should retain their own UnixStream.
pub fn request(path: &Path, line: &str, timeout: Duration) -> io::Result<String> {
    let line = line.strip_suffix('\n').unwrap_or(line);
    if line.len() > MAX_LINE || line.contains(['\n', '\r']) || timeout.is_zero() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid request",
        ));
    }
    let mut stream = UnixStream::connect(path)?;
    stream.set_nonblocking(true)?;
    let deadline = Instant::now()
        .checked_add(timeout)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "timeout too large"))?;
    write_before(&mut stream, format!("{line}\n").as_bytes(), deadline)?;
    read_line(&mut stream, MAX_REPLY, deadline)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientError {
    ConfirmRequired,
    Io(String),
    Protocol,
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::ConfirmRequired => "confirmation required",
            Self::Io(_) => "history storage failure",
            Self::Protocol => "invalid history reply",
        })
    }
}

impl std::error::Error for ClientError {}

fn reply_text(reply: &str) -> Option<&str> {
    let reply = reply.strip_suffix('\n').unwrap_or(reply);
    (reply.len() <= MAX_REPLY && !reply.chars().any(char::is_control)).then_some(reply)
}

fn unsigned(text: &str) -> Option<u64> {
    (!text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| text.parse().ok())
        .flatten()
}

pub fn parse_stats_reply(reply: &str) -> Option<Stats> {
    let mut fields = reply_text(reply)?.split(' ');
    if fields.next()? != "OK" {
        return None;
    }
    let entries = unsigned(fields.next()?.strip_prefix("entries=")?)?;
    let bytes = unsigned(fields.next()?.strip_prefix("bytes=")?)?;
    let oldest = fields.next()?.strip_prefix("oldest_unix=")?;
    let digits = oldest.strip_prefix('-').unwrap_or(oldest);
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let oldest_unix = oldest.parse().ok()?;
    if fields.next().is_some() || (entries == 0 && oldest_unix != 0) {
        return None;
    }
    Some(Stats {
        entries,
        bytes,
        oldest_unix,
    })
}

pub fn parse_clear_reply(reply: &str) -> Result<u64, ClientError> {
    let reply = reply_text(reply).ok_or(ClientError::Protocol)?;
    if reply == "ERR ConfirmRequired" {
        return Err(ClientError::ConfirmRequired);
    }
    if let Some(message) = reply.strip_prefix("ERR Io ") {
        if message.is_empty() {
            return Err(ClientError::Protocol);
        }
        // Treat the remote error text as untrusted; don't copy private paths.
        return Err(ClientError::Io("history storage failure".to_owned()));
    }
    unsigned(
        reply
            .strip_prefix("OK cleared=")
            .ok_or(ClientError::Protocol)?,
    )
    .ok_or(ClientError::Protocol)
}

#[cfg(test)]
mod tests;
