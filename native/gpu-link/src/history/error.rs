// SPDX-License-Identifier: GPL-3.0-or-later
use std::{fmt, io};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HistoryError {
    Io(String),
    TooLarge,
    Corrupt,
}

impl fmt::Display for HistoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(message) => write!(f, "history I/O error: {message}"),
            Self::TooLarge => f.write_str("history text or encoded record is too large"),
            Self::Corrupt => f.write_str("corrupt history record"),
        }
    }
}

impl std::error::Error for HistoryError {}

impl From<io::Error> for HistoryError {
    fn from(error: io::Error) -> Self {
        // Never forward custom error text: it may contain a private path.
        Self::Io(format!("{:?}", error.kind()))
    }
}
