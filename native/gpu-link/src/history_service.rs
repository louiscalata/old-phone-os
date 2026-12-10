// SPDX-License-Identifier: GPL-3.0-or-later
//! Adapter-independent History contract. D-Bus names are reserved for a future
//! adapter; this module neither owns a bus name nor starts a transport.
//!
//! Storage DEFAULTs and OPEN amendment questions remain those in [`crate::history`].

use std::fmt;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::history::{HistoryError, HistoryStore, Stats};

pub const BUS_NAME: &str = "os.opos.GpuLink1";
pub const OBJECT_PATH: &str = "/os/opos/GpuLink1";
pub const INTERFACE: &str = "os.opos.GpuLink1.History";
pub const ERR_CONFIRM_REQUIRED: &str = "os.opos.GpuLink1.Error.ConfirmRequired";
pub const ERR_IO: &str = "os.opos.GpuLink1.Error.Io";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServiceError {
    ConfirmRequired,
    Io(String),
}

impl ServiceError {
    pub fn dbus_name(&self) -> &'static str {
        match self {
            Self::ConfirmRequired => ERR_CONFIRM_REQUIRED,
            Self::Io(_) => ERR_IO,
        }
    }
}

impl fmt::Display for ServiceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Even custom stores can supply paths or control characters. Never
        // expose their text through Display or a transport error reply.
        f.write_str(match self {
            Self::ConfirmRequired => "confirmation required",
            Self::Io(_) => "history storage failure",
        })
    }
}

impl std::error::Error for ServiceError {}

impl From<HistoryError> for ServiceError {
    fn from(_: HistoryError) -> Self {
        Self::Io("history storage failure".to_owned())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClearedEvent {
    pub cleared: u64,
    pub at_unix: i64,
}

pub struct HistoryService {
    store: Arc<dyn HistoryStore>,
    subscribers: Mutex<Vec<mpsc::Sender<ClearedEvent>>>,
}

impl HistoryService {
    pub fn new(store: Arc<dyn HistoryStore>) -> Self {
        Self {
            store,
            subscribers: Mutex::new(Vec::new()),
        }
    }

    pub fn stats(&self) -> Result<Stats, ServiceError> {
        self.store.stats().map_err(Into::into)
    }

    pub fn clear(&self, confirm: bool) -> Result<u64, ServiceError> {
        if !confirm {
            return Err(ServiceError::ConfirmRequired);
        }
        let cleared = self.store.clear()?;
        // The store's successful return is the durability boundary. No event
        // is sent on any failure, including a failure after a store rename.
        let event = ClearedEvent {
            cleared,
            at_unix: unix_seconds(SystemTime::now()),
        };
        self.subscribers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .retain(|subscriber| subscriber.send(event).is_ok());
        Ok(cleared)
    }

    pub fn subscribe(&self) -> mpsc::Receiver<ClearedEvent> {
        let (sender, receiver) = mpsc::channel();
        self.subscribers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(sender);
        receiver
    }
}

fn unix_seconds(time: SystemTime) -> i64 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(duration) => duration.as_secs().min(i64::MAX as u64) as i64,
        Err(error) => {
            let duration = error.duration();
            let seconds = duration.as_secs().min(i64::MAX as u64) as i64;
            (-seconds).saturating_sub(i64::from(duration.subsec_nanos() != 0))
        }
    }
}

#[cfg(test)]
mod tests;
