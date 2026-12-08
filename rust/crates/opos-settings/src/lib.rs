// SPDX-License-Identifier: GPL-3.0-or-later
#![forbid(unsafe_code)]

pub mod tokens;
mod ui;
use opos_settings_core::{
    battery::aggregate,
    history::{history_lines, HistoryState},
    network::{NetworkBackend, Scan, WifiState, EMPTY_SCAN},
    Availability, Screen, ViewModel, ENTRY_RULE_CONFIRMED, UPDATES_UNAVAILABLE,
};
use opos_sysfs::{backlights, brightness_plan, gauges, modem_off_plan, WritePlan};
use std::path::Path;
pub use ui::{ClearConfirmed, FlagTextUi, TextUi, Ui};

/// View model for the GPU Link history section from an already-read state.
pub fn history_view_model(state: &HistoryState) -> ViewModel {
    ViewModel {
        screen: Screen::History,
        lines: history_lines(state),
    }
}
fn plans(lines: &mut Vec<String>, root: &Path, plan: WritePlan) {
    if plan.is_empty() {
        lines.push("No writable plan nodes found.".into());
    }
    for entry in plan {
        lines.push(format!(
            "would write {} = {}",
            entry
                .path
                .strip_prefix(root)
                .unwrap_or(&entry.path)
                .display(),
            entry.contents.trim()
        ));
    }
}
fn display_network_field(field: &str) -> String {
    field
        .chars()
        .map(|c| if c.is_control() { '\u{fffd}' } else { c })
        .collect()
}

pub fn view_model(root: &Path, screen: Screen, network: &mut impl NetworkBackend) -> ViewModel {
    let mut lines = Vec::new();
    match screen {
        Screen::Network => {
            lines.push("Network".into());
            lines.push(format!(
                "Wi-Fi: {}",
                match network.wifi_state() {
                    WifiState::On => "on",
                    WifiState::Off => "off",
                    WifiState::Unavailable => "unavailable",
                }
            ));
            match network.scan() {
                Scan::Empty => lines.push(EMPTY_SCAN.into()),
                Scan::Error(e) => lines.push(e.copy().into()),
                Scan::Networks(rows) => {
                    for row in rows {
                        lines.push(format!(
                            "{} | {}% | {}{}",
                            display_network_field(&row.ssid),
                            row.signal,
                            display_network_field(&row.security),
                            if row.active { " | connected" } else { "" }
                        ));
                    }
                }
            }
        }
        Screen::Display => {
            lines.push("Display".into());
            for panel in backlights(root) {
                lines.push(format!(
                    "{}: raw {} / {}",
                    panel.name,
                    panel
                        .raw
                        .map_or_else(|| "unavailable".into(), |v| v.to_string()),
                    panel
                        .maximum
                        .map_or_else(|| "unavailable".into(), |v| v.to_string())
                ));
            }
            lines
                .push("Preview brightness level 128 (both panels; device behavior NOT_RUN)".into());
            plans(&mut lines, root, brightness_plan(root, 128));
        }
        Screen::Power => {
            lines.push("Power".into());
            let gauges = gauges(root);
            match aggregate(&gauges) {
                Ok(b) => lines.push(format!(
                    "Battery: {}% | {:?} | {}",
                    b.level,
                    b.status,
                    if b.degraded { "degraded" } else { "readable" }
                )),
                Err(_) => {
                    lines.push("Battery unavailable: no valid charge_now/charge_full pairs.".into())
                }
            }
            for g in gauges {
                lines.push(format!(
                    "{}: {} | {:?} | temperature {} deci-degrees C | health {}",
                    g.name,
                    g.level()
                        .map_or_else(|| "unavailable".into(), |l| format!("{l}%")),
                    g.status,
                    g.temperature
                        .map_or_else(|| "unavailable".into(), |t| t.to_string()),
                    g.health.as_deref().unwrap_or("unavailable")
                ));
            }
            lines.push("Optional modem power-down preview (device behavior NOT_RUN)".into());
            plans(&mut lines, root, modem_off_plan(root));
        }
        Screen::Status => {
            lines.extend([
                "Status".into(),
                "Posture: unavailable (not observed).".into(),
                "Layout geometry: unavailable (not observed).".into(),
                format!("Entry rule: assumed; confirmed = {ENTRY_RULE_CONFIRMED}."),
                "Entry placement unavailable: active screen unknown.".into(),
                "Device behavior NOT_RUN.".into(),
            ]);
        }
        Screen::About => {
            lines.push("About".into());
            match opos_image::read_about(root) {
                Availability::Unavailable(reason) => lines.push(reason),
                Availability::Available(a) => lines.extend([
                    format!("Name: {}", a.name),
                    format!("Version: {}", a.version),
                    format!("Build: {}", a.build_id),
                    format!("Revision: {}", a.revision),
                    format!("Source date epoch: {}", a.source_date_epoch),
                    format!("Repository: {}", a.repository_url),
                    format!("Image drift: {}", a.drift),
                ]),
            }
        }
        Screen::Updates => {
            lines.push("Updates & backup".into());
            lines.push(UPDATES_UNAVAILABLE.into());
        }
        // This entry point has no shim to ask; the binary reads the real
        // state and uses `history_view_model`.
        Screen::History => return history_view_model(&HistoryState::NotAvailable),
    }
    ViewModel { screen, lines }
}
