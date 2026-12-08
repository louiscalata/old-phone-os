// SPDX-License-Identifier: GPL-3.0-or-later
//! CPU backend configuration.
//!
//! DEFAULT pending Louis: the backend is OFF until a model file is installed
//! and the backend is explicitly enabled with `OPOS_LINKD_CPU_BACKEND=1` and
//! `OPOS_LINKD_CPU_MODEL=<absolute path>`.
//!
//! Still OPEN (not decided here): model class/licence/downloads, approval of
//! a non-Rust engine, retention, encryption, battery cutoff.

use std::fmt;
use std::path::PathBuf;

/// Environment variable that enables the CPU backend when set to `1`.
pub const ENV_ENABLE: &str = "OPOS_LINKD_CPU_BACKEND";
/// Environment variable naming the installed model file.
pub const ENV_MODEL: &str = "OPOS_LINKD_CPU_MODEL";

/// Resolved state of the CPU backend.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum BackendStatus {
    /// Not enabled (the default).
    Off,
    /// Enabled, but no usable model file is installed.
    NoModel,
    /// Enabled and a model file is installed.
    Ready,
}

/// CPU backend configuration.
#[derive(Clone, PartialEq, Eq)]
pub struct BackendConfig {
    /// Whether the backend was explicitly enabled.
    pub enabled: bool,
    /// Configured model path, if any.
    pub model: Option<PathBuf>,
    /// Resolved status.
    pub status: BackendStatus,
}

impl fmt::Debug for BackendConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The model path is deliberately not printed.
        f.debug_struct("BackendConfig")
            .field("enabled", &self.enabled)
            .field("model_set", &self.model.is_some())
            .field("status", &self.status)
            .finish()
    }
}

impl BackendConfig {
    /// Builds the configuration from raw environment values.
    pub fn from_env_values(enable: Option<&str>, model: Option<&str>) -> BackendConfig {
        let enabled = enable == Some("1");
        let model = model.filter(|m| !m.is_empty()).map(PathBuf::from);
        let status = if !enabled {
            BackendStatus::Off
        } else {
            let usable = model.as_ref().is_some_and(|path| {
                path.is_absolute()
                    && std::fs::symlink_metadata(path)
                        .map(|meta| !meta.file_type().is_symlink() && meta.file_type().is_file())
                        .unwrap_or(false)
            });
            if usable {
                BackendStatus::Ready
            } else {
                BackendStatus::NoModel
            }
        };
        BackendConfig {
            enabled,
            model,
            status,
        }
    }

    /// Reads `OPOS_LINKD_CPU_BACKEND` and `OPOS_LINKD_CPU_MODEL`.
    pub fn from_env() -> BackendConfig {
        let enable = std::env::var(ENV_ENABLE).ok();
        let model = std::env::var(ENV_MODEL).ok();
        Self::from_env_values(enable.as_deref(), model.as_deref())
    }

    /// One-line status; never contains the model path.
    pub fn status_line(&self) -> String {
        match self.status {
            BackendStatus::Off => "cpu backend: off",
            BackendStatus::NoModel => "cpu backend: no model installed",
            BackendStatus::Ready => "cpu backend: ready",
        }
        .to_owned()
    }
}
