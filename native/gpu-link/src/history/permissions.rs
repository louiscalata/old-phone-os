// SPDX-License-Identifier: GPL-3.0-or-later
use std::{fs, io, path::Path};

#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};

pub(super) fn prepare_dir(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        if path.exists() {
            // An existing directory must end up with exactly 0o700, whatever
            // permission or special bits it currently carries.
            repair(path, 0o700)
        } else {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(path)?;
            // Unconditional: the umask or an inherited setgid bit may have
            // altered the mode requested at creation.
            fs::set_permissions(path, fs::Permissions::from_mode(0o700))
        }
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// Forces `path` to exactly `mode`. The full mode is compared, including the
/// owner bits and setuid/setgid/sticky, so modes such as 0o000, 0o400, 0o500
/// or 0o4600 are repaired as well as group/other-accessible ones.
pub(super) fn repair(path: &Path, mode: u32) -> io::Result<()> {
    #[cfg(unix)]
    {
        if fs::metadata(path)?.permissions().mode() & 0o7777 != mode {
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
