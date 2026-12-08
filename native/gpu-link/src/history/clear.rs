// SPDX-License-Identifier: GPL-3.0-or-later
use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};

use super::permissions;

const TEMP_NAME: &str = "history.log.tmp";

struct TempFile(Option<PathBuf>);

impl Drop for TempFile {
    fn drop(&mut self) {
        if let Some(path) = &self.0 {
            let _ = fs::remove_file(path);
        }
    }
}

pub(super) fn sync_dir(dir: &Path) -> io::Result<()> {
    File::open(dir)?.sync_all()
}

/// Removes a temporary file left behind by an interrupted clear (crash, kill
/// or an ignored cleanup failure). A missing file is fine; any other error is
/// returned. Callers must ensure no clear of this directory is in flight:
/// either the store mutex is held or the store is not yet shared.
pub(super) fn remove_stale_temp(dir: &Path) -> io::Result<()> {
    match fs::remove_file(dir.join(TEMP_NAME)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// Caller holds the store mutex throughout. `replaced` fences stale work
/// immediately after rename, before the fallible directory durability barrier.
pub(super) fn clear_dir_with_sync(
    dir: &Path,
    sync_file: impl FnOnce(&File) -> io::Result<()>,
    sync_directory: impl FnOnce(&Path) -> io::Result<()>,
    replaced: impl FnOnce(),
) -> io::Result<()> {
    let temp_path = dir.join(TEMP_NAME);
    // The store mutex is held, so any existing temporary file is stale and
    // must not make the exclusive create below fail with AlreadyExists.
    remove_stale_temp(dir)?;
    let file = permissions::create_private(&temp_path)?;
    let mut temp = TempFile(Some(temp_path.clone()));
    sync_file(&file)?;
    fs::rename(temp_path, dir.join("history.log"))?;
    temp.0 = None;
    replaced();
    sync_directory(dir)
}
