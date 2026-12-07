// SPDX-License-Identifier: GPL-3.0-or-later
#![forbid(unsafe_code)]

use opos_settings_core::network::*;
use std::collections::VecDeque;
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunnerError {
    MissingOrFailed,
}
pub trait CommandRunner {
    fn run(&mut self, args: &[&str]) -> Result<String, RunnerError>;
}
/// Only read commands are supported by the runner. Plans have no executor here.
pub struct NmcliBackend<R: CommandRunner> {
    pub runner: R,
}
impl<R: CommandRunner> NmcliBackend<R> {
    pub fn new(runner: R) -> Self {
        Self { runner }
    }
    fn permission(&mut self, required: &[&str]) -> Result<(), NetworkError> {
        let output = self
            .runner
            .run(&["-t", "-f", "PERMISSION,VALUE", "general", "permissions"])
            .map_err(|_| NetworkError::Unavailable)?;
        let rows: Vec<_> = output.lines().map(fields).collect();
        for permission in required {
            let name = format!("org.freedesktop.NetworkManager.{permission}");
            if !rows
                .iter()
                .any(|r| r.len() == 2 && r[0] == name && r[1] == "yes")
            {
                return Err(NetworkError::PermissionRefused);
            }
        }
        Ok(())
    }
}
/// Split nmcli terse escaping; BSSID is never requested or retained by scan parsing.
pub fn fields(line: &str) -> Vec<String> {
    let mut result = vec![String::new()];
    let mut escaped = false;
    for c in line.chars() {
        if escaped {
            result.last_mut().unwrap().push(c);
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == ':' {
            result.push(String::new());
        } else {
            result.last_mut().unwrap().push(c);
        }
    }
    if escaped {
        result.last_mut().unwrap().push('\\');
    }
    result
}
/// A BSSID column, if present in a fixture or supplied header, is discarded.
pub fn parse_scan(output: &str, columns: &[&str]) -> Result<Scan, NetworkError> {
    let index = |key: &str| {
        columns
            .iter()
            .position(|c| *c == key)
            .ok_or(NetworkError::Unavailable)
    };
    let (ssid, signal, security, active) = (
        index("SSID")?,
        index("SIGNAL")?,
        index("SECURITY")?,
        index("IN-USE")?,
    );
    let mut networks = Vec::new();
    for line in output.lines().filter(|l| !l.is_empty()) {
        let row = fields(line);
        if row.len() != columns.len() {
            return Err(NetworkError::Unavailable);
        }
        let strength: u8 = row[signal].parse().map_err(|_| NetworkError::Unavailable)?;
        if strength > 100 {
            return Err(NetworkError::Unavailable);
        }
        networks.push(WifiNetwork {
            ssid: row[ssid].clone(),
            signal: strength,
            security: row[security].clone(),
            active: row[active] == "*",
        });
    }
    Ok(if networks.is_empty() {
        Scan::Empty
    } else {
        Scan::Networks(networks)
    })
}
fn valid(value: &str) -> bool {
    !value.is_empty() && !value.contains(['\n', '\r', '\0'])
}
fn plan(args: &[&str]) -> CommandPlan {
    CommandPlan {
        args: args.iter().map(|s| (*s).into()).collect(),
        stdin: Vec::new(),
    }
}
impl<R: CommandRunner> NetworkBackend for NmcliBackend<R> {
    fn wifi_state(&mut self) -> WifiState {
        match self
            .runner
            .run(&["-t", "-f", "WIFI", "radio"])
            .as_deref()
            .map(str::trim)
        {
            Ok("enabled") => WifiState::On,
            Ok("disabled") => WifiState::Off,
            _ => WifiState::Unavailable,
        }
    }
    fn scan(&mut self) -> Scan {
        if let Err(e) = self.permission(&["wifi.scan"]) {
            return Scan::Error(e);
        }
        match self.runner.run(&[
            "-t",
            "-f",
            "SSID,SIGNAL,SECURITY,IN-USE",
            "device",
            "wifi",
            "list",
            "--rescan",
            "no",
        ]) {
            Ok(output) => parse_scan(&output, &["SSID", "SIGNAL", "SECURITY", "IN-USE"])
                .unwrap_or_else(Scan::Error),
            Err(_) => Scan::Error(NetworkError::Unavailable),
        }
    }
    fn join(&mut self, ssid: &str, password: &str) -> Result<CommandPlan, NetworkError> {
        if !valid(ssid) || password.contains(['\n', '\r', '\0']) {
            return Err(NetworkError::InvalidInput);
        }
        self.permission(&["network-control", "settings.modify.system"])?;
        // --ask reads the missing Wi-Fi secret from stdin. No executor is provided.
        // Do not log stdin or a future runner's interactive transcript.
        let mut p = plan(&["--ask", "--wait", "30", "device", "wifi", "connect", ssid]);
        if !password.is_empty() {
            p.stdin = format!("{password}\n").into_bytes();
        }
        Ok(p)
    }
    fn forget(&mut self, name: &str) -> Result<CommandPlan, NetworkError> {
        if !valid(name) {
            return Err(NetworkError::InvalidInput);
        }
        self.permission(&["settings.modify.system"])?;
        Ok(plan(&["connection", "delete", "id", name]))
    }
    fn set_radio(&mut self, enabled: bool) -> Result<CommandPlan, NetworkError> {
        self.permission(&["enable-disable-wifi"])?;
        Ok(plan(&["radio", "wifi", if enabled { "on" } else { "off" }]))
    }
}
#[derive(Default)]
pub struct FakeRunner {
    pub replies: VecDeque<Result<String, RunnerError>>,
    pub calls: Vec<Vec<String>>,
}
impl FakeRunner {
    pub fn with(replies: Vec<Result<String, RunnerError>>) -> Self {
        Self {
            replies: replies.into(),
            calls: Vec::new(),
        }
    }
}
impl CommandRunner for FakeRunner {
    fn run(&mut self, args: &[&str]) -> Result<String, RunnerError> {
        self.calls.push(args.iter().map(|s| (*s).into()).collect());
        self.replies
            .pop_front()
            .unwrap_or(Err(RunnerError::MissingOrFailed))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn permissions(value: &str) -> String {
        [
            "wifi.scan",
            "network-control",
            "settings.modify.system",
            "enable-disable-wifi",
        ]
        .iter()
        .map(|p| format!("org.freedesktop.NetworkManager.{p}:{value}\n"))
        .collect()
    }
    fn backend(replies: Vec<Result<String, RunnerError>>) -> NmcliBackend<FakeRunner> {
        NmcliBackend::new(FakeRunner::with(replies))
    }
    #[test]
    fn escaped_scan_and_discarded_column() {
        let scan = parse_scan(
            "Example\\:Net:81:WPA2:*:discarded",
            &["SSID", "SIGNAL", "SECURITY", "IN-USE", "BSSID"],
        )
        .unwrap();
        assert_eq!(
            scan,
            Scan::Networks(vec![WifiNetwork {
                ssid: "Example:Net".into(),
                signal: 81,
                security: "WPA2".into(),
                active: true
            }])
        );
        assert_eq!(fields("Example\\\\Net:yes"), vec!["Example\\Net", "yes"]);
        assert_eq!(
            backend(vec![Ok(permissions("yes")), Ok(String::new())]).scan(),
            Scan::Empty
        );
        assert_eq!(EMPTY_SCAN, "No networks found.");
        assert!(matches!(
            parse_scan("broken", &["SSID", "SIGNAL", "SECURITY", "IN-USE"]),
            Err(NetworkError::Unavailable)
        ));
    }
    #[test]
    fn permissions_refuse_all_changes() {
        for value in ["no", "auth", ""] {
            let mut b = backend(vec![Ok(permissions(value)); 4]);
            assert!(matches!(
                b.join("ExampleNet", "example-password"),
                Err(NetworkError::PermissionRefused)
            ));
            assert!(matches!(
                b.forget("ExampleNet"),
                Err(NetworkError::PermissionRefused)
            ));
            assert!(matches!(
                b.set_radio(false),
                Err(NetworkError::PermissionRefused)
            ));
            assert_eq!(b.scan(), Scan::Error(NetworkError::PermissionRefused));
            assert_eq!(b.runner.calls.len(), 4);
        }
    }
    #[test]
    fn password_only_on_stdin_and_plans() {
        let mut b = backend(vec![Ok(permissions("yes")); 3]);
        let p = b.join("ExampleNet", "example-password").unwrap();
        assert!(!p.args.iter().any(|arg| arg.contains("example-password")));
        assert_eq!(p.stdin, b"example-password\n");
        assert_eq!(
            p.args,
            vec![
                "--ask",
                "--wait",
                "30",
                "device",
                "wifi",
                "connect",
                "ExampleNet"
            ]
        );
        assert_eq!(
            b.forget("ExampleNet").unwrap().args,
            vec!["connection", "delete", "id", "ExampleNet"]
        );
        assert_eq!(
            b.set_radio(false).unwrap().args,
            vec!["radio", "wifi", "off"]
        );
        assert!(matches!(
            b.join("ExampleNet", "bad\nvalue"),
            Err(NetworkError::InvalidInput)
        ));
    }
    #[test]
    fn radio_and_unavailable() {
        let mut b = backend(vec![
            Ok("enabled\n".into()),
            Ok("disabled".into()),
            Err(RunnerError::MissingOrFailed),
        ]);
        assert_eq!(b.wifi_state(), WifiState::On);
        assert_eq!(b.wifi_state(), WifiState::Off);
        assert_eq!(b.wifi_state(), WifiState::Unavailable);
        assert_eq!(
            backend(vec![]).scan(),
            Scan::Error(NetworkError::Unavailable)
        );
        assert!(matches!(
            backend(vec![]).join("ExampleNet", "example-password"),
            Err(NetworkError::Unavailable)
        ));
    }
}
