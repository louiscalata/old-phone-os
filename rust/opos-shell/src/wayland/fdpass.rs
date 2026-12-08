// SPDX-License-Identifier: GPL-3.0-or-later
// Written by claude-mythos-5-2

//! File descriptor passing over a Unix stream socket (`SCM_RIGHTS`).
//!
//! Stable std cannot send file descriptors: `SocketAncillary` and
//! `send_vectored_with_ancillary` are still unstable. Wayland needs exactly
//! one such call (`wl_shm.create_pool`), so this module declares `sendmsg`
//! from the libc that std already links and contains the only unsafe code in
//! the crate.
//!
//! The `msghdr` and `cmsghdr` layouts used here match glibc and musl on
//! 64-bit little-endian Linux. musl declares some fields as `int` plus
//! explicit padding where glibc uses `size_t`; a `usize` field covers both
//! when the padding is zero, which it is on little-endian targets.

use std::io;
use std::os::fd::{AsRawFd, RawFd};
use std::os::raw::{c_int, c_void};
use std::os::unix::net::UnixStream;

const _: () = assert!(std::mem::size_of::<usize>() == 8);
const _: () = assert!(cfg!(target_endian = "little"));

const SOL_SOCKET: c_int = 1;
const SCM_RIGHTS: c_int = 1;
const MSG_NOSIGNAL: c_int = 0x4000;
/// `CMSG_LEN(sizeof(int))`: 16 byte header plus the 4 byte descriptor.
const CMSG_LEN_ONE_FD: u64 = 20;
/// `CMSG_SPACE(sizeof(int))`: the header plus the descriptor, 8-aligned.
const CMSG_SPACE_ONE_FD: usize = 24;

#[repr(C)]
#[allow(dead_code)]
struct IoVec {
    base: *const c_void,
    len: usize,
}

#[repr(C)]
#[allow(dead_code)]
struct MsgHdr {
    name: *mut c_void,
    namelen: u32,
    iov: *const IoVec,
    iovlen: usize,
    control: *mut c_void,
    controllen: usize,
    flags: c_int,
}

extern "C" {
    fn sendmsg(sockfd: c_int, msg: *const MsgHdr, flags: c_int) -> isize;
}

/// Sends `bytes` on `stream` with `fd` attached as `SCM_RIGHTS` ancillary data.
///
/// The whole of `bytes` must be accepted by the socket in one call; a short
/// send is reported as [`io::ErrorKind::WriteZero`] because the descriptor
/// has already been transferred and the call cannot simply be retried.
/// A call interrupted by a signal before anything was sent (`EINTR`) is
/// retried.
pub fn send_with_fd(stream: &UnixStream, bytes: &[u8], fd: RawFd) -> io::Result<()> {
    // Build the cmsghdr as bytes, then move it into 8-aligned storage.
    let mut raw = [0u8; CMSG_SPACE_ONE_FD];
    raw[0..8].copy_from_slice(&CMSG_LEN_ONE_FD.to_ne_bytes());
    raw[8..12].copy_from_slice(&SOL_SOCKET.to_ne_bytes());
    raw[12..16].copy_from_slice(&SCM_RIGHTS.to_ne_bytes());
    raw[16..20].copy_from_slice(&fd.to_ne_bytes());
    let mut control = [0u64; 3];
    for (word, chunk) in control.iter_mut().zip(raw.chunks_exact(8)) {
        let mut eight = [0u8; 8];
        eight.copy_from_slice(chunk);
        *word = u64::from_ne_bytes(eight);
    }

    let iov = IoVec {
        base: bytes.as_ptr().cast::<c_void>(),
        len: bytes.len(),
    };
    let msg = MsgHdr {
        name: std::ptr::null_mut(),
        namelen: 0,
        iov: &iov,
        iovlen: 1,
        control: control.as_mut_ptr().cast::<c_void>(),
        controllen: CMSG_SPACE_ONE_FD,
        flags: 0,
    };

    let sent = loop {
        // SAFETY: `msg` is a properly laid out `msghdr` for 64-bit
        // little-endian Linux (see the module docs and the compile-time
        // pointer width and endianness assertions). It points at `iov`,
        // which references `bytes` (valid for `bytes.len()` readable bytes),
        // and at `control`, a 24 byte, 8-aligned buffer holding one complete
        // `cmsghdr` with a single descriptor. All of these outlive the call,
        // `sendmsg` only reads through the pointers, and the socket
        // descriptor is valid because it is borrowed from a live
        // `UnixStream`.
        let sent = unsafe { sendmsg(stream.as_raw_fd(), &msg, MSG_NOSIGNAL) };
        if sent >= 0 {
            break sent;
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    };
    if sent as usize != bytes.len() {
        return Err(io::Error::new(
            io::ErrorKind::WriteZero,
            "short sendmsg while passing a file descriptor",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    use std::io::Read;

    #[test]
    fn sends_bytes_alongside_a_descriptor() {
        let (tx, mut rx) = UnixStream::pair().unwrap();
        let path = std::env::temp_dir().join(format!("opos-shell-fdpass-{}", std::process::id()));
        let file = File::create(&path).unwrap();
        let result = send_with_fd(&tx, b"abcd", file.as_raw_fd());
        let _ = std::fs::remove_file(&path);
        result.unwrap();

        let mut got = [0u8; 4];
        rx.read_exact(&mut got).unwrap();
        assert_eq!(&got, b"abcd");
    }

    #[test]
    fn invalid_descriptor_is_an_error() {
        let (tx, _rx) = UnixStream::pair().unwrap();
        assert!(send_with_fd(&tx, b"abcd", -1).is_err());
    }
}
