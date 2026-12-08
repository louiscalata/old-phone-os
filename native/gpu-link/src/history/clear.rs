// SPDX-License-Identifier: GPL-3.0-or-later
use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};

use super::permissions;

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

/// Caller holds the store mutex throughout. `replaced` fences stale work
/// immediately after rename, before the fallible directory durability barrier.
pub(super) fn clear_dir_with_sync(
    dir: &Path,
    sync_file: impl FnOnce(&File) -> io::Result<()>,
    sync_directory: impl FnOnce(&Path) -> io::Result<()>,
    replaced: impl FnOnce(),
) -> io::Result<()> {
    let temp_path = dir.join("history.log.tmp");
    let file = permissions::create_private(&temp_path)?;
    let mut temp = TempFile(Some(temp_path.clone()));
    sync_file(&file)?;
    fs::rename(temp_path, dir.join("history.log"))?;
    temp.0 = None;
    replaced();
    sync_directory(dir)
}
