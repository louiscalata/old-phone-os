// SPDX-License-Identifier: GPL-3.0-or-later
use std::{fs, io, path::Path};

#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

pub(super) fn prepare_dir(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        match fs::symlink_metadata(path) {
            Ok(metadata) => {
                // `symlink_metadata` does not follow links, so a symlink to a
                // directory is rejected here as well as any non-directory.
                if metadata.file_type().is_symlink() || !metadata.is_dir() {
                    return Err(invalid("history directory must be a real directory"));
                }
                // An existing directory must end up with exactly 0o700,
                // whatever permission or special bits it currently carries.
                repair(path, 0o700)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                fs::DirBuilder::new()
                    .recursive(true)
                    .mode(0o700)
                    .create(path)?;
                // Unconditional: the umask or an inherited setgid bit may have
                // altered the mode requested at creation.
                fs::set_permissions(path, fs::Permissions::from_mode(0o700))
            }
            Err(error) => Err(error),
        }
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// Fails unless `path` is a regular file. Symlinks are not followed, so a
/// symlink, FIFO, device node, socket or directory is rejected.
pub(super) fn require_regular_file(path: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    let file_type = metadata.file_type();
    if file_type.is_symlink() || !file_type.is_file() {
        return Err(invalid("history log must be a regular file"));
    }
    Ok(())
}

/// Forces `path` to exactly `mode`. The full mode is compared, including the
/// owner bits and setuid/setgid/sticky, so modes such as 0o000, 0o400, 0o500
/// or 0o4600 are repaired as well as group/other-accessible ones. Symlinks
/// are refused rather than followed.
pub(super) fn repair(path: &Path, mode: u32) -> io::Result<()> {
    #[cfg(unix)]
    {
        let metadata = fs::symlink_metadata(path)?;
        if metadata.file_type().is_symlink() {
            return Err(invalid("history path must not be a symbolic link"));
        }
        if metadata.permissions().mode() & 0o7777 != mode {
            fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = (path, mode);
        Err(io::ErrorKind::Unsupported.into())
    }
}

pub(super) fn create_private(path: &Path) -> io::Result<fs::File> {
    #[cfg(unix)]
    {
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)?;
        if let Err(error) = file.set_permissions(fs::Permissions::from_mode(0o600)) {
            // This path was exclusively created above; do not leave a newly
            // created log or temporary file behind if setting its mode fails.
            let _ = fs::remove_file(path);
            return Err(error);
        }
        Ok(file)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Err(io::ErrorKind::Unsupported.into())
    }
}
