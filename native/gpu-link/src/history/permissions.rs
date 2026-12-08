// SPDX-License-Identifier: GPL-3.0-or-later
use std::{fs, io, path::Path};

#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};

pub(super) fn prepare_dir(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        if path.exists() {
            repair(path, 0o700)
        } else {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(path)?;
            fs::set_permissions(path, fs::Permissions::from_mode(0o700))
        }
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Err(io::ErrorKind::Unsupported.into())
    }
}

pub(super) fn repair(path: &Path, mode: u32) -> io::Result<()> {
    #[cfg(unix)]
    {
        if fs::metadata(path)?.permissions().mode() & 0o077 != 0 {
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
