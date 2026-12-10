// SPDX-License-Identifier: GPL-3.0-or-later
// Written by Codex gpt-6.2-sol (PR 333 fix rounds, findings 1, 2, 5, the third review and the Astra review)
//! opos-linkd: the OPOS GPU Link service, supervised by systemd.

use opos_gpu_link::history::{FileStore, IdentityCodec};
use opos_gpu_link::history_service::HistoryService;
use opos_gpu_link::history_socket;
use std::io::{self, ErrorKind, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::os::unix::net::UnixDatagram;
#[cfg(target_os = "linux")]
use std::os::{linux::net::SocketAddrExt, unix::net::SocketAddr as UnixSocketAddr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const HEALTHZ_RESPONSE: &[u8] =
    b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 3\r\n\
      Connection: close\r\n\r\nok\n";
const NOT_FOUND_RESPONSE: &[u8] =
    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
const TOO_LARGE_RESPONSE: &[u8] = b"HTTP/1.1 431 Request Header Fields Too Large\r\n\
      Content-Length: 0\r\nConnection: close\r\n\r\n";
const MAX_HEAD_SIZE: usize = 8192;
const DRAIN_LIMIT: usize = 65_536;
const HEAD_DEADLINE: Duration = Duration::from_secs(5);
const IO_TIMEOUT_SLICE: Duration = Duration::from_millis(100);
const MAX_CLIENTS: usize = 16;
const READY_MESSAGE: &[u8] = b"READY=1\nSTATUS=listening\n";

fn route(head: &[u8]) -> &'static [u8] {
    if head.len() > MAX_HEAD_SIZE {
        return TOO_LARGE_RESPONSE;
    }
    let text = match std::str::from_utf8(head) {
        Ok(s) => s,
        Err(_) => return NOT_FOUND_RESPONSE,
    };
    let request_line = text.split("\r\n").next().unwrap_or("");
    match request_line {
        "GET /healthz HTTP/1.1" | "GET /healthz HTTP/1.0" => HEALTHZ_RESPONSE,
        _ => NOT_FOUND_RESPONSE,
    }
}

const USAGE: &str = "Usage: opos-linkd --listen ADDR [OPTIONS]\n\
  \x20\x20--listen ADDR      Listen address (loopback only)\n\
  \x20\x20--state-dir DIR    State directory\n\
  \x20\x20--history-socket PATH  History socket (default: $RUNTIME_DIRECTORY/history.sock, else /run/opos-linkd/history.sock)\n\
  \x20\x20--version          Print version and exit\n\
  \x20\x20--help             Print this help and exit";

fn usage_error(message: &str) -> ! {
    eprintln!("opos-linkd: {message}");
    eprintln!("{USAGE}");
    std::process::exit(2);
}

fn parse_listen(s: &str) -> Result<SocketAddr, String> {
    let addr: SocketAddr = s
        .parse()
        .map_err(|_| format!("invalid listen address {s:?}"))?;
    if !addr.ip().is_loopback() {
        return Err(format!("listen address {s:?} is not a loopback address"));
    }
    Ok(addr)
}

fn notify_ready_to(socket: &str) -> Result<(), String> {
    let sender =
        || UnixDatagram::unbound().map_err(|e| format!("cannot create notify socket: {e}"));
    let sent = if socket.starts_with('/') {
        sender()?.send_to(READY_MESSAGE, socket)
    } else if let Some(name) = socket.strip_prefix('@') {
        #[cfg(target_os = "linux")]
        {
            let address = UnixSocketAddr::from_abstract_name(name.as_bytes())
                .map_err(|e| format!("invalid abstract notify socket: {e}"))?;
            sender()?.send_to_addr(READY_MESSAGE, &address)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = name;
            return Err("abstract sockets need Linux".into());
        }
    } else {
        return Err("NOTIFY_SOCKET must start with / or @".into());
    };
    sent.map(|_| ())
        .map_err(|e| format!("cannot notify {socket:?}: {e}"))
}

fn notify_ready() -> Result<(), String> {
    notify_ready_var(std::env::var("NOTIFY_SOCKET"))
}

fn notify_ready_var(var: Result<String, std::env::VarError>) -> Result<(), String> {
    match var {
        Ok(socket) if !socket.is_empty() => notify_ready_to(&socket),
        Ok(_) => Err("NOTIFY_SOCKET is empty".into()),
        Err(std::env::VarError::NotPresent) => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}

#[derive(Debug)]
enum HeadError {
    Incomplete,
    TooLarge,
    Io,
}

fn time_left(deadline: Instant) -> Option<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|left| !left.is_zero())
}

fn read_head(stream: &mut TcpStream, deadline: Instant) -> Result<Vec<u8>, HeadError> {
    let mut head = Vec::new();
    let mut chunk = [0; 1024];
    loop {
        let left = time_left(deadline).ok_or(HeadError::Incomplete)?;
        stream
            .set_read_timeout(Some(left.min(IO_TIMEOUT_SLICE)))
            .map_err(|_| HeadError::Io)?;
        let count = match stream.read(&mut chunk) {
            Ok(0) => return Err(HeadError::Incomplete),
            Ok(count) => count,
            Err(error) => match error.kind() {
                ErrorKind::Interrupted | ErrorKind::TimedOut | ErrorKind::WouldBlock => continue,
                _ => return Err(HeadError::Io),
            },
        };
        if time_left(deadline).is_none() {
            return Err(HeadError::Incomplete);
        }

        // A delimiter can straddle the previous chunk and this one.
        let search_start = head.len().saturating_sub(3);
        let count = count.min(MAX_HEAD_SIZE - head.len());
        head.extend_from_slice(&chunk[..count]);
        if let Some(offset) = head[search_start..]
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
        {
            head.truncate(search_start + offset + 4);
            return Ok(head);
        }
        if head.len() == MAX_HEAD_SIZE {
            return Err(HeadError::TooLarge);
        }
    }
}

struct ClientSlot(Arc<AtomicUsize>);

impl Drop for ClientSlot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

fn write_reply(stream: &mut TcpStream, mut reply: &[u8], deadline: Instant) -> io::Result<()> {
    while !reply.is_empty() {
        let left = time_left(deadline).ok_or(ErrorKind::TimedOut)?;
        stream.set_write_timeout(Some(left.min(IO_TIMEOUT_SLICE)))?;
        match stream.write(reply) {
            Ok(0) => return Err(ErrorKind::WriteZero.into()),
            Ok(count) => reply = &reply[count..],
            Err(error) => match error.kind() {
                ErrorKind::Interrupted | ErrorKind::TimedOut | ErrorKind::WouldBlock => continue,
                _ => return Err(error),
            },
        }
    }
    Ok(())
}

fn drain_input(stream: &mut TcpStream, deadline: Instant) {
    let mut chunk = [0; 1024];
    let mut remaining = DRAIN_LIMIT;
    while remaining > 0 {
        let Some(left) = time_left(deadline) else {
            return;
        };
        if stream
            .set_read_timeout(Some(left.min(IO_TIMEOUT_SLICE)))
            .is_err()
        {
            return;
        }
        let limit = remaining.min(chunk.len());
        match stream.read(&mut chunk[..limit]) {
            Ok(0) => return,
            Ok(count) => remaining -= count,
            Err(error) => match error.kind() {
                ErrorKind::Interrupted | ErrorKind::TimedOut | ErrorKind::WouldBlock => continue,
                _ => return,
            },
        }
    }
}

fn handle_client(mut stream: TcpStream, deadline: Instant) {
    let response = match read_head(&mut stream, deadline) {
        Ok(head) => route(&head),
        Err(HeadError::TooLarge) => TOO_LARGE_RESPONSE,
        Err(HeadError::Incomplete | HeadError::Io) => return,
    };
    if let Err(error) = write_reply(&mut stream, response, deadline) {
        eprintln!("opos-linkd: write failed: {}", error.kind());
        return;
    }
    let _ = stream.shutdown(Shutdown::Write);
    drain_input(&mut stream, deadline);
}

fn serve_with(listener: TcpListener, deadline: Duration) {
    let active = Arc::new(AtomicUsize::new(0));
    loop {
        let (stream, peer) = match listener.accept() {
            Ok(client) => client,
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) => {
                eprintln!("opos-linkd: accept failed: {error}");
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
        };
        if !peer.ip().is_loopback() {
            continue;
        }
        // Only the accept loop adds slots; handlers can only release them.
        if active.load(Ordering::Relaxed) >= MAX_CLIENTS {
            continue;
        }
        active.fetch_add(1, Ordering::Relaxed);

        let expires = Instant::now() + deadline;
        let slot = ClientSlot(Arc::clone(&active));
        // Dropping the closure after a failed spawn also releases the slot.
        if let Err(error) = std::thread::Builder::new().spawn(move || {
            let _slot = slot;
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                handle_client(stream, expires);
            }));
        }) {
            eprintln!("opos-linkd: client thread failed to start: {error}");
        }
    }
}

fn serve(listener: TcpListener) {
    serve_with(listener, HEAD_DEADLINE);
}

fn main() {
    let mut listen_addr = None;
    let mut state_dir =
        std::env::var("STATE_DIRECTORY").unwrap_or_else(|_| String::from("/var/lib/opos-linkd"));
    let mut history_path = std::env::var_os("RUNTIME_DIRECTORY")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/run/opos-linkd"))
        .join("history.sock");

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--listen" => {
                listen_addr = Some(
                    args.next()
                        .unwrap_or_else(|| usage_error("--listen requires an argument")),
                );
            }
            "--state-dir" => {
                state_dir = args
                    .next()
                    .unwrap_or_else(|| usage_error("--state-dir requires an argument"));
            }
            "--history-socket" => {
                history_path = args
                    .next()
                    .unwrap_or_else(|| usage_error("--history-socket requires an argument"))
                    .into();
            }
            "--version" => {
                println!(
                    "opos-linkd {}",
                    option_env!("CARGO_PKG_VERSION").unwrap_or("0.1.0")
                );
                return;
            }
            "--help" => {
                println!("{USAGE}");
                return;
            }
            _ => usage_error(&format!("unknown argument {arg:?}")),
        }
    }

    let listen_addr = listen_addr.unwrap_or_else(|| usage_error("--listen is required"));
    let listen_addr = parse_listen(&listen_addr).unwrap_or_else(|message| usage_error(&message));

    if let Err(e) = std::fs::create_dir_all(&state_dir) {
        eprintln!("opos-linkd: failed to create state dir: {e}");
        std::process::exit(1);
    }

    // Written by Codex. DEFAULT pending Louis: unencrypted userdata, 0600;
    // encryption plugs in via Codec. Fail closed before readiness or healthz.
    let store = FileStore::open(PathBuf::from(&state_dir).join("history"), Box::new(IdentityCodec))
        .unwrap_or_else(|_| {
            eprintln!("opos-linkd: cannot open history; existing history.log may be unreadable or corrupt and must be inspected or removed by an operator");
            std::process::exit(1);
        });
    let history = Arc::new(HistoryService::new(Arc::new(store)));
    let history_listener = history_socket::bind(&history_path).unwrap_or_else(|_| {
        eprintln!("opos-linkd: failed to bind history socket");
        std::process::exit(1);
    });
    if std::thread::Builder::new()
        .name("history-server".into())
        .spawn(move || {
            if history_socket::serve(history_listener, history).is_err() {
                eprintln!("opos-linkd: history socket serve failed");
                std::process::exit(1);
            }
        })
        .is_err()
    {
        eprintln!("opos-linkd: failed to start history thread");
        std::process::exit(1);
    }

    let listener = match TcpListener::bind(listen_addr) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("opos-linkd: failed to bind {listen_addr}: {e}");
            std::process::exit(1);
        }
    };

    // DEFAULT pending Louis: CPU backend off until a model is installed; not yet exposed to callers.
    eprintln!(
        "opos-linkd: {}",
        opos_gpu_link::inference::config::BackendConfig::from_env().status_line()
    );
    if let Err(msg) = notify_ready() {
        eprintln!("opos-linkd: sd_notify failed: {msg}");
        std::process::exit(1);
    }

    serve(listener);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn healthz_1_1_returns_200() {
        let head = b"GET /healthz HTTP/1.1\r\nHost: localhost\r\n\r\n";
        let resp = route(head);
        assert!(resp.starts_with(b"HTTP/1.1 200 OK"));
    }

    #[test]
    fn healthz_1_0_returns_200() {
        let head = b"GET /healthz HTTP/1.0\r\n\r\n";
        let resp = route(head);
        assert!(resp.starts_with(b"HTTP/1.1 200 OK"));
    }

    #[test]
    fn root_returns_404() {
        let head = b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n";
        let resp = route(head);
        assert!(resp.starts_with(b"HTTP/1.1 404 Not Found"));
    }

    #[test]
    fn post_healthz_returns_404() {
        let head = b"POST /healthz HTTP/1.1\r\nHost: localhost\r\n\r\n";
        let resp = route(head);
        assert!(resp.starts_with(b"HTTP/1.1 404 Not Found"));
    }

    #[test]
    fn empty_input_returns_404() {
        let resp = route(b"");
        assert!(resp.starts_with(b"HTTP/1.1 404 Not Found"));
    }

    #[test]
    fn parse_listen_requires_numeric_loopback() {
        for address in ["127.0.0.1:0", "[::1]:0"] {
            assert_eq!(parse_listen(address).unwrap(), address.parse().unwrap());
        }
        for address in ["0.0.0.0:0", "203.0.113.5:80", "localhost", ""] {
            assert!(parse_listen(address).is_err(), "{address:?}");
        }
    }

    fn temp_socket_path(tag: char) -> std::path::PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let pid = std::process::id();
        let suffix = stamp % 0x1000000;
        std::env::temp_dir().join(format!("{pid:x}-{suffix:06x}{tag}"))
    }

    fn check_notify(server: &UnixDatagram, target: &str) {
        server
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        notify_ready_to(target).unwrap();
        let mut buf = [0; 64];
        let count = server.recv(&mut buf).unwrap();
        assert_eq!(&buf[..count], b"READY=1\nSTATUS=listening\n");
        server.set_nonblocking(true).unwrap();
        assert_eq!(
            server.recv(&mut buf).unwrap_err().kind(),
            ErrorKind::WouldBlock
        );
    }

    #[test]
    fn notify_ready_to_filesystem_socket() {
        struct SocketPath(std::path::PathBuf);

        impl Drop for SocketPath {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }

        let path = temp_socket_path('s');
        let server = UnixDatagram::bind(&path).unwrap();
        let path = SocketPath(path);
        check_notify(&server, path.0.to_str().unwrap());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn notify_ready_to_linux_abstract_socket() {
        let name = format!("opos-linkd-test-{}", std::process::id());
        let addr = UnixSocketAddr::from_abstract_name(name.as_bytes()).unwrap();
        let server = UnixDatagram::bind_addr(&addr).unwrap();
        check_notify(&server, &format!("@{name}"));
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn notify_ready_to_rejects_abstract_socket() {
        assert_eq!(
            notify_ready_to("@opos-linkd-test").unwrap_err(),
            "abstract sockets need Linux"
        );
    }

    #[test]
    fn notify_ready_var_handles_absent_empty_and_non_unicode() {
        assert_eq!(
            notify_ready_var(Err(std::env::VarError::NotPresent)),
            Ok(())
        );
        assert_eq!(
            notify_ready_var(Ok(String::new())),
            Err("NOTIFY_SOCKET is empty".into())
        );
        assert!(notify_ready_var(Err(std::env::VarError::NotUnicode(
            std::ffi::OsString::from("x")
        )))
        .is_err());
    }

    #[test]
    fn notify_ready_to_rejects_bad_sockets() {
        assert!(notify_ready_to("relative/path").is_err());
        assert!(notify_ready_to(temp_socket_path('m').to_str().unwrap()).is_err());
    }

    const REQUEST: &[u8] = b"GET /healthz HTTP/1.1\r\nHost: localhost\r\n\r\n";

    fn start_server(deadline: Duration) -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || serve_with(listener, deadline));
        address
    }

    fn connect(addr: SocketAddr, read_timeout: Duration) -> TcpStream {
        let stream = TcpStream::connect(addr).unwrap();
        stream.set_read_timeout(Some(read_timeout)).unwrap();
        stream
    }

    fn receive(stream: &mut TcpStream) -> Vec<u8> {
        let mut reply = Vec::new();
        if let Err(error) = stream.read_to_end(&mut reply) {
            assert_eq!(error.kind(), ErrorKind::ConnectionReset);
        }
        reply
    }

    fn request(addr: SocketAddr, bytes: &[u8]) -> Vec<u8> {
        let mut stream = connect(addr, Duration::from_secs(8));
        stream.write_all(bytes).unwrap();
        receive(&mut stream)
    }

    #[test]
    fn live_server_answers_after_oversize_and_incomplete_heads() {
        let address = start_server(HEAD_DEADLINE);
        assert!(request(address, REQUEST).starts_with(b"HTTP/1.1 200"));
        assert!(request(address, &[b'x'; 9000]).starts_with(b"HTTP/1.1 431"));

        let short_address = start_server(Duration::from_millis(1500));
        let mut stream = connect(short_address, Duration::from_secs(8));
        let started = Instant::now();
        stream.write_all(b"GET /healthz HTTP/1.1\r\n").unwrap();
        assert!(receive(&mut stream).is_empty());
        assert!(started.elapsed() < Duration::from_secs(6));
        assert_eq!(request(short_address, REQUEST), HEALTHZ_RESPONSE);
        assert!(request(address, REQUEST).starts_with(b"HTTP/1.1 200"));
    }

    #[test]
    fn live_server_ignores_pipelined_bytes_at_the_header_limit() {
        let address = start_server(HEAD_DEADLINE);
        let mut head = b"GET /healthz HTTP/1.1\r\nX-Pad: ".to_vec();
        head.resize(MAX_HEAD_SIZE - 4, b'x');
        head.extend_from_slice(b"\r\n\r\n");
        head.extend_from_slice(REQUEST);
        assert_eq!(request(address, &head), HEALTHZ_RESPONSE);
    }

    #[test]
    fn live_server_cuts_off_slow_client() {
        let address = start_server(Duration::from_millis(1500));
        let started = Instant::now();
        let mut stream = connect(address, Duration::from_secs(8));
        let mut writer = stream.try_clone().unwrap();
        writer.write_all(b"x").unwrap();
        let trickle = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            while started.elapsed() < Duration::from_secs(6) {
                if writer.write_all(b"x").is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        });

        assert!(receive(&mut stream).is_empty());
        let ended = started.elapsed();
        assert!(ended >= Duration::from_millis(1000), "{ended:?}");
        assert!(ended < Duration::from_secs(5), "{ended:?}");
        trickle.join().unwrap();
    }

    #[test]
    fn live_server_keeps_the_reply_with_trailing_input() {
        let mut stream = connect(start_server(HEAD_DEADLINE), Duration::from_secs(8));
        let mut payload = b"GET /healthz HTTP/1.1\r\n\r\n".to_vec();
        payload.resize(payload.len() + 60_000, b'z');
        stream.write_all(&payload).unwrap();
        stream.shutdown(Shutdown::Write).unwrap();
        let mut reply = Vec::new();
        stream.read_to_end(&mut reply).unwrap();
        assert_eq!(reply, HEALTHZ_RESPONSE);
    }

    #[test]
    fn live_server_keeps_the_431_reply_with_trailing_input() {
        let mut stream = connect(start_server(HEAD_DEADLINE), Duration::from_secs(8));
        let payload = vec![b'x'; 9000 + 50_000];
        stream.write_all(&payload).unwrap();
        stream.shutdown(Shutdown::Write).unwrap();
        let mut reply = Vec::new();
        stream.read_to_end(&mut reply).unwrap();
        assert_eq!(reply, TOO_LARGE_RESPONSE);
    }
}
