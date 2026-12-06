// SPDX-License-Identifier: GPL-3.0-or-later
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetworkError {
    PermissionRefused,
    Unavailable,
    InvalidInput,
}
impl NetworkError {
    pub fn copy(&self) -> &'static str {
        match self {
            Self::PermissionRefused => {
                "Permission denied. Ask the owner to allow this network change."
            }
            Self::Unavailable => "NetworkManager is unavailable.",
            Self::InvalidInput => "Network input is invalid.",
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WifiState {
    On,
    Off,
    Unavailable,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WifiNetwork {
    pub ssid: String,
    pub signal: u8,
    pub security: String,
    pub active: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scan {
    Networks(Vec<WifiNetwork>),
    Empty,
    Error(NetworkError),
}
pub const EMPTY_SCAN: &str = "No networks found.";
// Password bytes intentionally have no Debug implementation and live only in stdin.
pub struct CommandPlan {
    pub args: Vec<String>,
    pub stdin: Vec<u8>,
}
pub trait NetworkBackend {
    fn wifi_state(&mut self) -> WifiState;
    fn scan(&mut self) -> Scan;
    fn join(&mut self, ssid: &str, password: &str) -> Result<CommandPlan, NetworkError>;
    fn forget(&mut self, name: &str) -> Result<CommandPlan, NetworkError>;
    fn set_radio(&mut self, enabled: bool) -> Result<CommandPlan, NetworkError>;
}
