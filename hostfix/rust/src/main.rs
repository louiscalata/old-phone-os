// SPDX-License-Identifier: GPL-3.0-or-later
use std::ffi::{c_int, c_void, OsStr};
use std::io::{self, ErrorKind};
use std::path::Path;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};

use opos_hostfix::posture;

// Linux and macOS libc values on the supported host architectures.
const F_GETFD: c_int = 1;
const SIGPIPE: c_int = 13;
const SIGXFSZ: c_int = 25;
const SIG_IGN: usize = 1;
const SIG_ERR: usize = usize::MAX;

extern "C" {
    fn fcntl(fd: c_int, cmd: c_int, ...) -> c_int;
    fn signal(sig: c_int, handler: usize) -> usize;
    fn write(fd: c_int, buf: *const c_void, count: usize) -> isize;
}

static INHERITED_STDOUT_OPEN: AtomicBool = AtomicBool::new(false);

extern "C" fn record_inherited_stdout() {
    // F_GETFD takes no third argument and reports a closed descriptor as an error.
    let open = unsafe { fcntl(1, F_GETFD) } >= 0;
    INHERITED_STDOUT_OPEN.store(open, Ordering::Relaxed);
}

// Rust's entry point can reopen a closed fd 1 before calling main.
#[used]
#[cfg_attr(target_os = "linux", link_section = ".init_array")]
#[cfg_attr(target_os = "macos", link_section = "__DATA,__mod_init_func")]
static BEFORE_RUST_MAIN: extern "C" fn() = record_inherited_stdout;

fn write_all(fd: c_int, mut data: &[u8]) -> io::Result<()> {
    while !data.is_empty() {
        // The slice remains live throughout the call. write returns at most its length.
        let written = unsafe { write(fd, data.as_ptr().cast(), data.len()) };
        match written {
            0 => return Err(ErrorKind::WriteZero.into()),
            n if n > 0 => data = &data[n as usize..],
            _ => {
                let error = io::Error::last_os_error();
                if error.kind() != ErrorKind::Interrupted {
                    return Err(error);
                }
            }
        }
    }
    Ok(())
}

fn run() -> Result<(), &'static str> {
    // SIG_IGN is the libc sentinel for both dispositions.
    if unsafe { signal(SIGPIPE, SIG_IGN) } == SIG_ERR
        || unsafe { signal(SIGXFSZ, SIG_IGN) } == SIG_ERR
    {
        return Err("unable to ignore write signals");
    }

    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(OsStr::new("posture")) {
        return Err("usage: opos-hostfix posture [FILE]");
    }
    let path = args.next();
    if args.next().is_some() {
        return Err("usage: opos-hostfix posture [FILE]");
    }
    let output = posture::run(path.as_deref().map(Path::new))?;
    if !INHERITED_STDOUT_OPEN.load(Ordering::Relaxed) {
        return Err("stdout is unavailable");
    }
    write_all(1, output.as_bytes()).map_err(|_| "unable to write stdout")
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            let _ = write_all(2, format!("opos-hostfix: {message}\n").as_bytes());
            ExitCode::from(2)
        }
    }
}
