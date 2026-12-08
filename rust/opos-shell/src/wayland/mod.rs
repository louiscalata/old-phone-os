// SPDX-License-Identifier: GPL-3.0-or-later
// Written by claude-mythos-5-2

//! Minimal Wayland client pieces for the kiosk (std only).

/// Wayland wire format encoding and decoding.
pub mod wire;

/// File descriptor passing over Unix sockets (the crate's only unsafe code).
#[cfg(target_os = "linux")]
pub mod fdpass;

/// The kiosk Wayland client that draws the two panels.
pub mod kiosk;
