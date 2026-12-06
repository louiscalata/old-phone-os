// SPDX-License-Identifier: Apache-2.0
//! opos-linkd: the OPOS GPU Link service, supervised by systemd.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::Duration;

const HEALTHZ_RESPONSE: &[u8] =
    b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 3\r\n\
      Connection: close\r\n\r\nok\n";
const NOT_FOUND_RESPONSE: &[u8] =
    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
const TOO_LARGE_RESPONSE: &[u8] = b"HTTP/1.1 431 Request Header Fields Too Large\r\n\
      Content-Length: 0\r\nConnection: close\r\n\r\n";
const MAX_HEAD_SIZE: usize = 8192;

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

fn print_usage() {
    eprintln!("Usage: opos-linkd [OPTIONS]");
    eprintln!("  --listen ADDR      Listen address (default 127.0.0.1:8767)");
    eprintln!("  --state-dir DIR    State directory");
    eprintln!("  --version          Print version and exit");
    eprintln!("  --help             Print this help and exit");
}

fn notify_systemd() {
    let path = match std::env::var("NOTIFY_SOCKET") {
        Ok(p) if p.starts_with('/') => p,
        _ => return,
    };
    if let Ok(dg) = std::os::unix::net::UnixDatagram::unbound() {
        let _ = dg.send_to(b"READY=1\nSTATUS=listening\n", &path);
    }
}

fn read_head(stream: &mut TcpStream) -> std::io::Result<Vec<u8>> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        if buf.windows(4).any(|w| w == b"\r\n\r\n") || buf.len() > MAX_HEAD_SIZE {
            break;
        }
    }
    Ok(buf)
}

fn handle_client(mut stream: TcpStream) {
    let head = match read_head(&mut stream) {
        Ok(h) => h,
        Err(_) => return,
    };
    let response = route(&head);
    let _ = stream.write_all(response);
    let _ = stream.flush();
}

fn main() {
    let mut listen_addr = String::from("127.0.0.1:8767");
    let mut state_dir =
        std::env::var("STATE_DIRECTORY").unwrap_or_else(|_| String::from("/var/lib/opos-linkd"));

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--listen" => match args.next() {
                Some(v) => listen_addr = v,
                None => {
                    eprintln!("--listen requires an argument");
                    std::process::exit(2);
                }
            },
            "--state-dir" => match args.next() {
                Some(v) => state_dir = v,
                None => {
                    eprintln!("--state-dir requires an argument");
                    std::process::exit(2);
                }
            },
            "--version" => {
                println!("opos-linkd {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            "--help" => {
                print_usage();
                std::process::exit(0);
            }
            _ => {
                print_usage();
                std::process::exit(2);
            }
        }
    }

    if let Err(e) = std::fs::create_dir_all(&state_dir) {
        eprintln!("Failed to create state dir: {}", e);
        std::process::exit(1);
    }

    let listener = match TcpListener::bind(&listen_addr) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("Failed to bind {}: {}", listen_addr, e);
            std::process::exit(1);
        }
    };

    notify_systemd();

    for stream in listener.incoming() {
        match stream {
            Ok(s) => handle_client(s),
            Err(_) => continue,
        }
    }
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
}
