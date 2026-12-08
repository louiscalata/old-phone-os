// SPDX-License-Identifier: GPL-3.0-or-later
use std::{
    fs::{self, OpenOptions},
    io::{self, Read},
    path::Path,
};

/// Read at most 64 KiB from a regular file, following symlinks.
pub fn small_text(path: impl AsRef<Path>) -> io::Result<String> {
    let path = path.as_ref();
    if !fs::metadata(path)?.is_file() {
        return Err(rejected());
    }
    read_after_precheck(path)
}

fn rejected() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "not a regular file of at most 64 KiB",
    )
}

fn read_after_precheck(path: &Path) -> io::Result<String> {
    const LIMIT: u64 = 64 * 1024;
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
        return Err(rejected());
    }
    let mut contents = Vec::new();
    file.by_ref().take(LIMIT).read_to_end(&mut contents)?;
    // Sysfs lengths need not match the content. If the budget ran out, require
    // the file size to confirm a complete read.
    if contents.len() as u64 == LIMIT && file.metadata()?.len() != LIMIT {
        return Err(rejected());
    }
    String::from_utf8(contents).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

#[cfg(all(
    test,
    any(
        target_os = "macos",
        all(
            target_os = "linux",
            any(
                target_arch = "aarch64",
                target_arch = "arm",
                target_arch = "riscv64",
                target_arch = "x86",
                target_arch = "x86_64",
            )
        )
    )
))]
mod tests {
    use super::*;
    use std::{
        os::unix::fs::DirBuilderExt, path::PathBuf, process::Command, sync::mpsc, thread,
        time::Duration,
    };

    #[test]
    fn fifo_replacement_does_not_block_open() {
        struct TestDir(PathBuf);
        impl Drop for TestDir {
            fn drop(&mut self) {
                fs::remove_dir_all(&self.0).unwrap();
            }
        }

        let base = std::env::temp_dir();
        let dir = (0..)
            .find_map(|i| {
                let path = base.join(format!("opos-fifo-{}-{i}", std::process::id()));
                match fs::DirBuilder::new().mode(0o700).create(&path) {
                    Ok(()) => Some(TestDir(path)),
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => None,
                    Err(error) => panic!("could not create FIFO test directory: {error}"),
                }
            })
            .unwrap();
        let fifo = dir.0.join("fifo");
        assert!(Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success());

        // Simulate the path changing to a FIFO after the regular-file pre-check.
        let (send, receive) = mpsc::channel();
        thread::spawn(move || {
            let _ = send.send(read_after_precheck(&fifo).map_err(|e| e.kind()));
        });
        assert_eq!(
            receive.recv_timeout(Duration::from_secs(1)),
            Ok(Err(io::ErrorKind::InvalidData))
        );
    }
}
