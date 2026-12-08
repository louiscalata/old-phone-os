// SPDX-License-Identifier: GPL-3.0-or-later
// Written by Qwen4-35B-A3B; review fixes by Codex gpt-6.2-sol

//! Stable layout postures for the OPOS kiosk shell.
//! Sensor classification lives in `crate::posture_spec`.

/// Which half of the device is currently driving input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Half {
    /// The left half is active.
    Left,
    /// The right half is active.
    Right,
}

/// The posture a foldable device is assumed to be in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Posture {
    /// Opened flat, or close to it.
    Spanned,
    /// Opened with only the left half in use.
    SingleLeft,
    /// Opened with only the right half in use.
    SingleRight,
    /// Opened past the spanned range, like a tent.
    Tent,
    /// Folded back on the left side.
    FoldedBackLeft,
    /// Folded back on the right side.
    FoldedBackRight,
    /// Folded shut.
    Closed,
    /// Not enough information to tell.
    Unknown,
}

impl Posture {
    /// Returns the kebab-case name of this posture.
    pub fn name(&self) -> &'static str {
        match self {
            Posture::Spanned => "spanned",
            Posture::SingleLeft => "single-left",
            Posture::SingleRight => "single-right",
            Posture::Tent => "tent",
            Posture::FoldedBackLeft => "folded-back-left",
            Posture::FoldedBackRight => "folded-back-right",
            Posture::Closed => "closed",
            Posture::Unknown => "unknown",
        }
    }

    /// Parses a kebab-case posture name, returning `None` if it is unknown.
    pub fn from_name(name: &str) -> Option<Posture> {
        match name {
            "spanned" => Some(Posture::Spanned),
            "single-left" => Some(Posture::SingleLeft),
            "single-right" => Some(Posture::SingleRight),
            "tent" => Some(Posture::Tent),
            "folded-back-left" => Some(Posture::FoldedBackLeft),
            "folded-back-right" => Some(Posture::FoldedBackRight),
            "closed" => Some(Posture::Closed),
            "unknown" => Some(Posture::Unknown),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Posture;

    #[test]
    fn name_round_trips() {
        let all = [
            Posture::Spanned,
            Posture::SingleLeft,
            Posture::SingleRight,
            Posture::Tent,
            Posture::FoldedBackLeft,
            Posture::FoldedBackRight,
            Posture::Closed,
            Posture::Unknown,
        ];
        for posture in all {
            assert_eq!(Posture::from_name(posture.name()), Some(posture));
        }
    }

    #[test]
    fn unknown_name_is_none() {
        assert_eq!(Posture::from_name("nope"), None);
    }
}
