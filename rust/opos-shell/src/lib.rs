// SPDX-License-Identifier: GPL-3.0-or-later
// Written by Qwen4-35B-A3B; review fixes by Codex gpt-6.2-sol

//! Layout planning, posture classification and configuration for the OPOS kiosk.

/// Configuration parsing and loading.
pub mod config;
/// Logical output and rectangle geometry.
pub mod geometry;
/// Kiosk layout and Settings hit testing.
pub mod layout;
/// Hinge posture classification.
pub mod posture;

/// Spec-01 sensor classification, memory and provisional layout mapping.
pub mod posture_spec;

/// Software painting of the kiosk panels.
pub mod paint;
/// Minimal Wayland client pieces.
pub mod wayland;
