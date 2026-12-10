// SPDX-License-Identifier: GPL-3.0-or-later
//! Generation-fenced history storage. Use one store instance per directory;
//! clones of an `Arc<FileStore>` share its lock. Multiple independent instances
//! or processes writing the same directory are not supported.
//!
//! DEFAULT pending Louis: history lives under userdata, unencrypted at rest,
//! with directory mode 0700 and file mode 0600. Encryption plugs in via [`Codec`].
//! DEFAULT pending Louis: the caller fails closed if opening history fails;
//! the inference backend stays off until a model is installed. This module
//! does not install a model or wire up the daemon.
//!
//! Still OPEN: retention/export, encryption keys and crypto-erase evidence,
//! non-Rust engine approval, host OS targets, battery cutoff, and model
//! class/licence/downloads. Permission enforcement currently requires Unix;
//! other platforms return an I/O error rather than claiming private storage.

mod clear;
mod error;
mod file;
mod memory;
mod permissions;
mod record;

pub use error::HistoryError;
pub use file::FileStore;
pub use memory::MemoryStore;

pub const MAX_TEXT_BYTES: usize = 16384;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum EntryKind {
    Ask = 1,
    Answer = 2,
    Note = 3,
    Rewrite = 4,
}

impl EntryKind {
    pub fn from_u8(value: u8) -> Option<Self> {
        match value {
            1 => Some(Self::Ask),
            2 => Some(Self::Answer),
            3 => Some(Self::Note),
            4 => Some(Self::Rewrite),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub at_unix: i64,
    pub kind: EntryKind,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stats {
    pub entries: u64,
    /// Actual log length, including any incomplete tail; MemoryStore uses the
    /// equivalent identity-encoded record length.
    pub bytes: u64,
    /// Louis's decision, Dec 8: empty is 0 everywhere, including CLI and D-Bus.
    /// Use `entries == 0` to distinguish empty from a real Unix timestamp of 0.
    pub oldest_unix: i64,
}

pub trait Codec: Send + Sync {
    fn encode(&self, plain: &[u8]) -> Vec<u8>;
    fn decode(&self, encoded: &[u8]) -> Result<Vec<u8>, HistoryError>;
}

/// DEFAULT unencrypted pending Louis; encryption belongs behind `Codec`.
#[derive(Debug, Default)]
pub struct IdentityCodec;

impl Codec for IdentityCodec {
    fn encode(&self, plain: &[u8]) -> Vec<u8> {
        plain.to_vec()
    }

    fn decode(&self, encoded: &[u8]) -> Result<Vec<u8>, HistoryError> {
        Ok(encoded.to_vec())
    }
}

pub trait HistoryStore: Send + Sync {
    fn append(&self, entry: &Entry) -> Result<(), HistoryError>;
    /// Starts at zero for each opened store; only replacing the log on clear
    /// advances it. This is an in-process work fence, not a persisted counter.
    fn generation(&self) -> u64;
    /// Returns false for stale work. The check and append share clear's lock.
    /// Oversized text is rejected even when the generation is stale.
    fn append_at(&self, generation: u64, entry: &Entry) -> Result<bool, HistoryError>;
    fn list(&self) -> Result<Vec<Entry>, HistoryError>;
    fn stats(&self) -> Result<Stats, HistoryError>;
    /// Returns the removed count only after durable replacement. If directory
    /// sync fails after rename, returns an error but still advances generation.
    fn clear(&self) -> Result<u64, HistoryError>;
}

#[cfg(test)]
mod tests;
