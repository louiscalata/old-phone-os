// SPDX-License-Identifier: GPL-3.0-or-later
// Written by Qwen4-35B-A3B; review fixes by Codex gpt-6.2-sol

//! Provisional hinge-posture classification for the OPOS kiosk shell.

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

/// Raw hinge readings used to classify a posture.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PostureInput {
    /// Hinge angle in degrees, or `None` when unavailable.
    pub hinge_deg: Option<f32>,
    /// Half currently active, or `None` when unknown.
    pub active: Option<Half>,
}

/// Hinge angles below this are considered closed.
pub const CLOSED_BELOW_DEG: f32 = 10.0;
/// Largest hinge angle still considered spanned.
pub const SPANNED_MAX_DEG: f32 = 200.0;
/// Largest hinge angle still considered a tent.
pub const TENT_MAX_DEG: f32 = 330.0;

/// Classifies a hinge reading into a posture.
pub fn classify(input: &PostureInput) -> Posture {
    let Some(hinge_deg) = input.hinge_deg else {
        return Posture::Unknown;
    };
    if !(0.0..=360.0).contains(&hinge_deg) {
        return Posture::Unknown;
    }
    if hinge_deg < CLOSED_BELOW_DEG {
        return Posture::Closed;
    }
    if hinge_deg <= SPANNED_MAX_DEG {
        return Posture::Spanned;
    }
    if hinge_deg <= TENT_MAX_DEG {
        return Posture::Tent;
    }
    if input.active == Some(Half::Right) {
        Posture::FoldedBackRight
    } else {
        Posture::FoldedBackLeft
    }
}

#[cfg(test)]
mod tests {
    use super::{classify, Half, Posture, PostureInput};

    fn input(hinge_deg: Option<f32>, active: Option<Half>) -> PostureInput {
        PostureInput { hinge_deg, active }
    }

    #[test]
    fn zero_is_closed() {
        assert_eq!(classify(&input(Some(0.0), None)), Posture::Closed);
    }

    #[test]
    fn just_below_closed_threshold_is_closed() {
        assert_eq!(classify(&input(Some(9.99), None)), Posture::Closed);
    }

    #[test]
    fn closed_threshold_is_spanned() {
        assert_eq!(classify(&input(Some(10.0), None)), Posture::Spanned);
    }

    #[test]
    fn spanned_max_is_spanned() {
        assert_eq!(classify(&input(Some(200.0), None)), Posture::Spanned);
    }

    #[test]
    fn just_past_spanned_max_is_tent() {
        assert_eq!(classify(&input(Some(200.1), None)), Posture::Tent);
    }

    #[test]
    fn tent_max_is_tent() {
        assert_eq!(classify(&input(Some(330.0), None)), Posture::Tent);
    }

    #[test]
    fn past_tent_max_with_right_active_is_folded_back_right() {
        assert_eq!(
            classify(&input(Some(330.1), Some(Half::Right))),
            Posture::FoldedBackRight
        );
    }

    #[test]
    fn past_tent_max_with_left_active_is_folded_back_left() {
        assert_eq!(
            classify(&input(Some(330.1), Some(Half::Left))),
            Posture::FoldedBackLeft
        );
    }

    #[test]
    fn past_tent_max_without_active_is_folded_back_left() {
        assert_eq!(classify(&input(Some(330.1), None)), Posture::FoldedBackLeft);
    }

    #[test]
    fn full_rotation_is_folded_back_and_larger_angles_are_unknown() {
        let active = Some(Half::Right);
        assert_eq!(
            classify(&input(Some(359.9), active)),
            Posture::FoldedBackRight
        );
        assert_eq!(
            classify(&input(Some(360.0), active)),
            Posture::FoldedBackRight
        );
        assert_eq!(classify(&input(Some(360.1), active)), Posture::Unknown);
    }

    #[test]
    fn missing_hinge_is_unknown() {
        assert_eq!(classify(&input(None, Some(Half::Left))), Posture::Unknown);
    }

    #[test]
    fn nan_hinge_is_unknown() {
        assert_eq!(classify(&input(Some(f32::NAN), None)), Posture::Unknown);
    }

    #[test]
    fn infinite_hinge_is_unknown() {
        assert_eq!(
            classify(&input(Some(f32::INFINITY), None)),
            Posture::Unknown
        );
        assert_eq!(
            classify(&input(Some(f32::NEG_INFINITY), None)),
            Posture::Unknown
        );
    }

    #[test]
    fn negative_hinge_is_unknown() {
        assert_eq!(classify(&input(Some(-1.0), None)), Posture::Unknown);
    }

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
