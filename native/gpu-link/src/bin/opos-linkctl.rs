// SPDX-License-Identifier: GPL-3.0-or-later
// Written by Codex.
//! Settings' history client. Storage DEFAULTs and OPEN questions remain in history.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::mpsc;
use std::time::Duration;

use opos_gpu_link::history_socket::{parse_clear_reply, parse_stats_reply, request};

const SOCKET: &str = "/run/opos-linkd/history.sock";
const TIMEOUT: Duration = Duration::from_secs(5);
const USAGE: &str = "Usage: opos-linkctl [--socket PATH] history stats | history clear --confirm | --help | --version";

#[derive(Debug, PartialEq, Eq)]
enum Action {
    Help,
    Version,
    Stats(PathBuf),
    Clear(PathBuf),
}

fn parse_args(args: &[OsString], env_socket: Option<OsString>) -> Result<Action, &'static str> {
    if args == ["--help"] {
        return Ok(Action::Help);
    }
    if args == ["--version"] {
        return Ok(Action::Version);
    }
    let (socket, args) = if args.first().is_some_and(|arg| arg == "--socket") {
        let value = args.get(1).ok_or(USAGE)?;
        if value.is_empty() || value.as_encoded_bytes().starts_with(b"--") {
            return Err(USAGE);
        }
        (PathBuf::from(value), &args[2..])
    } else {
        (
            PathBuf::from(env_socket.unwrap_or_else(|| SOCKET.into())),
            args,
        )
    };
    if args == ["history", "stats"] {
        Ok(Action::Stats(socket))
    } else if args == ["history", "clear", "--confirm"] {
        Ok(Action::Clear(socket))
    } else {
        // In particular, unconfirmed clear is rejected before any connection.
        Err(USAGE)
    }
}

fn bounded_request(socket: PathBuf, command: &'static str) -> Result<String, &'static str> {
    let (send, receive) = mpsc::channel();
    // request() bounds write/read together, but std's Unix connect may block.
    // This one-shot process also bounds connect: main exits on timeout without
    // joining the worker. Never change socket timeouts after the peer closes.
    std::thread::Builder::new()
        .name("history-request".into())
        .spawn(move || {
            let _ = send.send(request(&socket, command, TIMEOUT));
        })
        .map_err(|_| "cannot start history request")?;
    receive
        .recv_timeout(TIMEOUT)
        .map_err(|_| "history request timed out")?
        .map_err(|_| "history service unavailable or invalid reply")
}

fn run(action: Action) -> Result<(), String> {
    match action {
        Action::Help => println!("{USAGE}"),
        Action::Version => println!("opos-linkctl {}", env!("CARGO_PKG_VERSION")),
        Action::Stats(socket) => {
            let reply = bounded_request(socket, "STATS")?;
            let stats = parse_stats_reply(&reply).ok_or("invalid history stats reply")?;
            println!(
                "entries={}\nbytes={}\noldest_unix={}",
                stats.entries, stats.bytes, stats.oldest_unix
            );
        }
        Action::Clear(socket) => {
            let reply = bounded_request(socket, "CLEAR 1")?;
            parse_clear_reply(&reply).map_err(|error| error.to_string())?;
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let action = match parse_args(&args, std::env::var_os("OPOS_LINKD_HISTORY_SOCKET")) {
        Ok(action) => action,
        Err(message) => {
            eprintln!("opos-linkctl: {message}");
            return ExitCode::from(2);
        }
    };
    match run(action) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("opos-linkctl: {message}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str], socket: Option<&str>) -> Result<Action, &'static str> {
        parse_args(
            &args.iter().map(OsString::from).collect::<Vec<_>>(),
            socket.map(OsString::from),
        )
    }

    #[test]
    fn commands_and_socket_precedence() {
        assert_eq!(
            parse(&["history", "stats"], None),
            Ok(Action::Stats(SOCKET.into()))
        );
        assert_eq!(
            parse(&["history", "clear", "--confirm"], Some("env")),
            Ok(Action::Clear("env".into()))
        );
        assert_eq!(
            parse(&["--socket", "explicit", "history", "stats"], Some("env")),
            Ok(Action::Stats("explicit".into()))
        );
    }

    #[test]
    fn help_and_version_are_standalone() {
        assert_eq!(parse(&["--help"], None), Ok(Action::Help));
        assert_eq!(parse(&["--version"], None), Ok(Action::Version));
        for args in [
            vec!["--help", "extra"],
            vec!["--version", "extra"],
            vec!["history", "--help"],
        ] {
            assert!(parse(&args, None).is_err());
        }
    }

    #[test]
    fn rejects_missing_extra_and_unknown_arguments() {
        for args in [
            vec![],
            vec!["history"],
            vec!["history", "clear"],
            vec!["--socket"],
            vec!["--socket", "--help"],
            vec!["--socket", "", "history", "stats"],
            vec!["--socket", "path"],
            vec!["--unknown"],
            vec!["other", "stats"],
            vec!["history", "unknown"],
            vec!["history", "stats", "--confirm"],
            vec!["history", "clear", "--unknown"],
            vec!["history", "clear", "--confirm", "extra"],
            vec!["--socket", "one", "--socket", "two", "history", "stats"],
        ] {
            assert!(parse(&args, None).is_err(), "{args:?}");
        }
    }

    #[test]
    fn accepts_non_unicode_socket_but_rejects_non_unicode_command() {
        use std::os::unix::ffi::OsStringExt;
        let path = OsString::from_vec(vec![b'/', 0xff]);
        assert_eq!(
            parse_args(
                &[
                    "--socket".into(),
                    path.clone(),
                    "history".into(),
                    "stats".into()
                ],
                None
            ),
            Ok(Action::Stats(path.clone().into()))
        );
        assert!(parse_args(&["history".into(), path], None).is_err());
    }
}
