// SPDX-License-Identifier: GPL-3.0-or-later
use std::{
    fs::{self, OpenOptions},
    io::{self, Read},
    path::Path,
};

/// Read at most 64 KiB from a regular file, following symlinks.
pub fn small_text(path: impl AsRef<Path>) -> io::Result<String> {
    const LIMIT: u64 = 64 * 1024;
    let path = path.as_ref();
    let unavailable = || {
        io::Error::new(
            io::ErrorKind::NotFound,
            "not a regular file of at most 64 KiB",
        )
    };
    if !fs::metadata(path)?.is_file() {
        return Err(unavailable());
    }

    let mut options = OpenOptions::new();
    options.read(true);
    // A concurrent replacement with a FIFO must not block the open on our Linux and macOS targets.
    #[cfg(all(
        target_os = "linux",
        any(
            target_arch = "aarch64",
            target_arch = "arm",
            target_arch = "riscv64",
            target_arch = "x86",
            target_arch = "x86_64",
        )
    ))]
    {
        use std::os::unix::fs::OpenOptionsExt;
        const O_NONBLOCK: i32 = 0x800;
        options.custom_flags(O_NONBLOCK);
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        const O_NONBLOCK: i32 = 0x0004;
        options.custom_flags(O_NONBLOCK);
    }

    let mut file = options.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > LIMIT {
        return Err(unavailable());
    }
    let mut contents = Vec::new();
    file.by_ref().take(LIMIT).read_to_end(&mut contents)?;
    // Sysfs lengths need not match the content. If the budget ran out, require
    // the file size to confirm a complete read.
    if contents.len() as u64 == LIMIT && file.metadata()?.len() != LIMIT {
        return Err(unavailable());
    }
    String::from_utf8(contents).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}
