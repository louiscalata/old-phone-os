// SPDX-License-Identifier: GPL-3.0-or-later
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};

use super::{clear, permissions, record, Codec, Entry, HistoryError, HistoryStore, Stats};

pub struct FileStore {
    dir: PathBuf,
    codec: Box<dyn Codec>,
    generation: Mutex<u64>,
}

impl FileStore {
    pub fn open(dir: impl AsRef<Path>, codec: Box<dyn Codec>) -> Result<Self, HistoryError> {
        let dir = dir.as_ref();
        permissions::prepare_dir(dir)?;
        // The store is not shared yet, so no clear of it can be in flight: a
        // temporary file found here was left by an interrupted clear.
        clear::remove_stale_temp(dir)?;
        let path = dir.join("history.log");
        let (mut file, created) = open_log(&path)?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        let (_, boundary) = record::parse(&bytes, codec.as_ref())?;
        if boundary != bytes.len() {
            file.set_len(boundary as u64)?;
            file.sync_all()?;
        }
        if created {
            file.sync_all()?;
            clear::sync_dir(dir)?;
        }
        Ok(Self {
            dir: dir.to_owned(),
            codec,
            generation: Mutex::new(0),
        })
    }

    // Every caller holds the generation lock, including unconditional appends.
    fn append_locked(&self, entry: &Entry) -> Result<(), HistoryError> {
        let bytes = record::encode(entry, self.codec.as_ref())?;
        let (mut file, created) = open_log(&self.dir.join("history.log"))?;
        // A previously failed append may have left a torn record behind. New
        // records must start at the last complete record boundary, otherwise
        // they would be hidden behind the torn tail.
        let mut existing = Vec::new();
        file.read_to_end(&mut existing)?;
        let (_, boundary) = record::parse(&existing, self.codec.as_ref())?;
        let original_len = boundary as u64;
        if boundary != existing.len() {
            file.set_len(original_len)?;
            file.sync_all()?;
        }
        file.seek(SeekFrom::Start(original_len))?;
        if let Err(error) = file.write_all(&bytes).and_then(|()| file.sync_all()) {
            // Best effort: do not leave a partial or unacknowledged record.
            let _ = file.set_len(original_len);
            let _ = file.sync_all();
            return Err(error.into());
        }
        if created {
            clear::sync_dir(&self.dir)?;
        }
        Ok(())
    }

    fn read_locked(&self) -> Result<(Vec<Entry>, u64), HistoryError> {
        let bytes = fs::read(self.dir.join("history.log"))?;
        let (entries, _) = record::parse(&bytes, self.codec.as_ref())?;
        Ok((entries, bytes.len() as u64))
    }

    pub(super) fn clear_with_sync(
        &self,
        sync_file: impl FnOnce(&File) -> io::Result<()>,
        sync_dir: impl FnOnce(&Path) -> io::Result<()>,
    ) -> Result<u64, HistoryError> {
        let mut generation = self.generation.lock().unwrap();
        let next = generation
            .checked_add(1)
            .ok_or_else(|| HistoryError::Io("history generation exhausted".to_owned()))?;
        let (entries, _) = self.read_locked()?;
        clear::clear_dir_with_sync(&self.dir, sync_file, sync_dir, || *generation = next)?;
        Ok(entries.len() as u64)
    }
}

fn open_log(path: &Path) -> io::Result<(File, bool)> {
    match permissions::create_private(path) {
        Ok(file) => Ok((file, true)),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            // Symlinks, FIFOs, devices and directories are never a valid log.
            permissions::require_regular_file(path)?;
            permissions::repair(path, 0o600)?;
            Ok((OpenOptions::new().read(true).write(true).open(path)?, false))
        }
        Err(error) => Err(error),
    }
}

impl HistoryStore for FileStore {
    fn append(&self, entry: &Entry) -> Result<(), HistoryError> {
        record::validate(entry)?;
        let _guard = self.generation.lock().unwrap();
        self.append_locked(entry)
    }

    fn generation(&self) -> u64 {
        *self.generation.lock().unwrap()
    }

    fn append_at(&self, generation: u64, entry: &Entry) -> Result<bool, HistoryError> {
        record::validate(entry)?;
        let current = self.generation.lock().unwrap();
        if *current != generation {
            return Ok(false);
        }
        self.append_locked(entry)?;
        Ok(true)
    }

    fn list(&self) -> Result<Vec<Entry>, HistoryError> {
        let _guard = self.generation.lock().unwrap();
        Ok(self.read_locked()?.0)
    }

    fn stats(&self) -> Result<Stats, HistoryError> {
        let _guard = self.generation.lock().unwrap();
        let (entries, bytes) = self.read_locked()?;
        Ok(record::stats(&entries, bytes))
    }

    fn clear(&self) -> Result<u64, HistoryError> {
        self.clear_with_sync(File::sync_all, clear::sync_dir)
    }
}
