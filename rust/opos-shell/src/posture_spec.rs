// SPDX-License-Identifier: GPL-3.0-or-later
// Written by Codex (GPT-6).
//! Spec-01 classification of typed sensor samples, without device or JSON code.

use crate::posture::{Half, Posture};

/// Sensor posture; wire names are provided by `name`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpecPosture {
    Unknown,
    Closed,
    FoldedBack,
    Peek,
    Book,
    Flat,
    Tent,
}

impl SpecPosture {
    pub fn name(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Closed => "closed",
            Self::FoldedBack => "folded-back",
            Self::Peek => "peek",
            Self::Book => "book",
            Self::Flat => "flat",
            Self::Tent => "tent",
        }
    }

    fn holds(self, angle: f64) -> bool {
        match self {
            Self::Peek => (5.0..65.0).contains(&angle),
            Self::Book => (55.0..180.0).contains(&angle),
            Self::Flat => (170.0..205.0).contains(&angle),
            Self::Tent => (195.0..=360.0).contains(&angle),
            _ => false,
        }
    }
}

/// Times are signed integer milliseconds. Use t_ms as sample_t_ms when the
/// acquisition timestamp is absent, as specified by the host oracle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sample {
    pub angle: Option<f64>,
    pub hall_closed: Option<bool>,
    pub hall_folded: Option<bool>,
    pub t_ms: i64,
    pub sample_t_ms: i64,
}

/// Stateless classifier; invalid readings take priority over posture memory.
pub fn classify(sample: &Sample, previous: Option<SpecPosture>) -> SpecPosture {
    use SpecPosture::*;
    // Widen before subtracting so even opposite i64 extremes cannot overflow.
    let age = i128::from(sample.t_ms) - i128::from(sample.sample_t_ms);
    if !(0..=500).contains(&age) {
        return Unknown;
    }
    let angle = match sample.angle {
        Some(angle) if angle.is_finite() && (0.0..=360.0).contains(&angle) => angle,
        _ => return Unknown,
    };
    match (sample.hall_closed, sample.hall_folded) {
        (Some(true), Some(false)) if angle < 15.0 => Closed,
        (Some(false), Some(true)) if angle >= 195.0 => FoldedBack,
        (Some(false), Some(false)) => {
            if let Some(previous) = previous {
                if previous.holds(angle) {
                    return previous;
                }
            }
            if angle < 60.0 {
                Peek
            } else if angle < 175.0 {
                Book
            } else if angle < 200.0 {
                Flat
            } else {
                Tent
            }
        }
        _ => Unknown,
    }
}

/// This entire mapping is PROVISIONAL pending Louis, not an approved decision.
/// In particular, spec 02 leaves peek layout unspecified; peek and book
/// provisionally share Spanned. Flat is Spanned and tent uses Tent.
pub fn to_layout(posture: SpecPosture, active: Option<Half>) -> Posture {
    match posture {
        SpecPosture::Unknown => Posture::Unknown,
        SpecPosture::Closed => Posture::Closed,
        SpecPosture::Peek | SpecPosture::Book | SpecPosture::Flat => Posture::Spanned,
        SpecPosture::Tent => Posture::Tent,
        SpecPosture::FoldedBack if active == Some(Half::Right) => Posture::FoldedBackRight,
        SpecPosture::FoldedBack => Posture::FoldedBackLeft,
    }
}

#[derive(Debug, Default)]
pub struct PostureTracker {
    previous: Option<SpecPosture>,
}

impl PostureTracker {
    pub fn current(&self) -> SpecPosture {
        self.previous.unwrap_or(SpecPosture::Unknown)
    }

    pub fn update(&mut self, sample: &Sample) -> SpecPosture {
        let posture = classify(sample, self.previous);
        self.previous = (posture != SpecPosture::Unknown).then_some(posture);
        posture
    }

    pub fn reset(&mut self) -> SpecPosture {
        self.previous = None;
        self.current()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use SpecPosture::*;

    fn sample(angle: f64) -> Sample {
        Sample {
            angle: Some(angle),
            hall_closed: Some(false),
            hall_folded: Some(false),
            t_ms: 0,
            sample_t_ms: 0,
        }
    }

    #[test]
    fn boundaries_and_invalid_angles() {
        for (angle, expected) in [
            (0.0, Peek),
            (9.99, Peek),
            (10.0, Peek),
            (59.99, Peek),
            (60.0, Book),
            (174.99, Book),
            (175.0, Flat),
            (199.99, Flat),
            (200.0, Tent),
            (360.0, Tent),
            (360.0000000001, Unknown),
            (-0.01, Unknown),
            (f64::NAN, Unknown),
            (f64::INFINITY, Unknown),
            (f64::NEG_INFINITY, Unknown),
        ] {
            assert_eq!(classify(&sample(angle), None), expected, "{angle}");
        }
        assert_eq!(
            classify(
                &Sample {
                    angle: None,
                    ..sample(0.0)
                },
                Some(Peek)
            ),
            Unknown
        );
    }

    #[test]
    fn hall_priority_and_missing_flags() {
        for previous in [None, Some(Peek), Some(Book), Some(Flat), Some(Tent)] {
            for (angle, closed, folded, expected) in [
                (14.99, Some(true), Some(false), Closed),
                (15.0, Some(true), Some(false), Unknown),
                (194.99, Some(false), Some(true), Unknown),
                (195.0, Some(false), Some(true), FoldedBack),
                (360.0, Some(false), Some(true), FoldedBack),
                (0.0, Some(true), Some(true), Unknown),
                (90.0, None, Some(false), Unknown),
                (90.0, Some(false), None, Unknown),
                (90.0, None, None, Unknown),
            ] {
                let input = Sample {
                    hall_closed: closed,
                    hall_folded: folded,
                    ..sample(angle)
                };
                assert_eq!(classify(&input, previous), expected);
            }
        }
    }

    #[test]
    fn freshness_and_integer_extremes() {
        for (now, acquired, expected) in [
            (500, 0, Book),
            (501, 0, Unknown),
            (0, 1, Unknown),
            (-1, -501, Book),
            (i64::MAX, i64::MIN, Unknown),
            (i64::MIN, i64::MAX, Unknown),
            (i64::MAX, i64::MAX, Book),
            (i64::MIN, i64::MIN, Book),
        ] {
            assert_eq!(
                classify(
                    &Sample {
                        t_ms: now,
                        sample_t_ms: acquired,
                        ..sample(90.0)
                    },
                    Some(Book)
                ),
                expected
            );
        }
    }

    #[test]
    fn hysteresis_edges_and_reset() {
        for (previous, angle, expected) in [
            (Flat, 202.0, Flat),
            (Tent, 199.0, Tent),
            (Peek, 4.0, Peek),
            (Peek, 64.99, Peek),
            (Peek, 65.0, Book),
            (Book, 55.0, Book),
            (Book, 54.99, Peek),
            (Book, 179.99, Book),
            (Book, 180.0, Flat),
            (Flat, 170.0, Flat),
            (Flat, 169.99, Book),
            (Flat, 204.99, Flat),
            (Flat, 205.0, Tent),
            (Tent, 195.0, Tent),
            (Tent, 194.99, Flat),
            (Closed, 10.0, Peek),
            (FoldedBack, 350.0, Tent),
        ] {
            assert_eq!(classify(&sample(angle), Some(previous)), expected);
        }
        let mut tracker = PostureTracker::default();
        assert_eq!(tracker.current(), Unknown);
        assert_eq!(tracker.update(&sample(90.0)), Book);
        assert_eq!(tracker.reset(), Unknown);
        assert_eq!(tracker.current(), Unknown);
        assert_eq!(tracker.update(&sample(57.0)), Peek);
        tracker.update(&sample(90.0));
        assert_eq!(tracker.update(&sample(f64::NAN)), Unknown);
        assert_eq!(tracker.current(), Unknown);
        assert_eq!(tracker.update(&sample(57.0)), Peek);
    }

    #[test]
    fn provisional_layout_mapping() {
        for active in [None, Some(Half::Left), Some(Half::Right)] {
            for (spec, layout) in [
                (Unknown, Posture::Unknown),
                (Closed, Posture::Closed),
                (Peek, Posture::Spanned),
                (Book, Posture::Spanned),
                (Flat, Posture::Spanned),
                (Tent, Posture::Tent),
                (
                    FoldedBack,
                    if active == Some(Half::Right) {
                        Posture::FoldedBackRight
                    } else {
                        Posture::FoldedBackLeft
                    },
                ),
            ] {
                assert_eq!(to_layout(spec, active), layout);
            }
        }
    }

    fn assert_trace(samples: &[Sample], expected: &[(i64, &str)]) {
        let mut tracker = PostureTracker::default();
        let mut transitions = Vec::new();
        for sample in samples {
            let name = tracker.update(sample).name();
            if transitions.last().map(|&(_, previous)| previous) != Some(name) {
                transitions.push((sample.t_ms, name));
            }
        }
        assert_eq!(transitions, expected);
    }

    // Synthetic spec-01 fixture: closed-to-flat.json
    #[test]
    fn fixture_closed_to_flat() {
        assert_trace(
            &[
                Sample {
                    angle: Some(0.0),
                    hall_closed: Some(true),
                    hall_folded: Some(false),
                    t_ms: 0,
                    sample_t_ms: 0,
                },
                Sample {
                    angle: Some(5.0),
                    hall_closed: Some(true),
                    hall_folded: Some(false),
                    t_ms: 100,
                    sample_t_ms: 100,
                },
                Sample {
                    angle: Some(10.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 200,
                    sample_t_ms: 200,
                },
                Sample {
                    angle: Some(15.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 300,
                    sample_t_ms: 300,
                },
                Sample {
                    angle: Some(30.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 400,
                    sample_t_ms: 400,
                },
                Sample {
                    angle: Some(60.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 500,
                    sample_t_ms: 500,
                },
                Sample {
                    angle: Some(65.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 600,
                    sample_t_ms: 600,
                },
                Sample {
                    angle: Some(120.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 700,
                    sample_t_ms: 700,
                },
                Sample {
                    angle: Some(175.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 800,
                    sample_t_ms: 800,
                },
                Sample {
                    angle: Some(180.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 900,
                    sample_t_ms: 900,
                },
            ],
            &[(0, "closed"), (200, "peek"), (600, "book"), (900, "flat")],
        );
    }

    // Synthetic spec-01 fixture: flat-to-folded-back.json
    #[test]
    fn fixture_flat_to_folded_back() {
        assert_trace(
            &[
                Sample {
                    angle: Some(180.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 0,
                    sample_t_ms: 0,
                },
                Sample {
                    angle: Some(190.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 100,
                    sample_t_ms: 100,
                },
                Sample {
                    angle: Some(200.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 200,
                    sample_t_ms: 200,
                },
                Sample {
                    angle: Some(210.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 300,
                    sample_t_ms: 300,
                },
                Sample {
                    angle: Some(250.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 400,
                    sample_t_ms: 400,
                },
                Sample {
                    angle: Some(300.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 500,
                    sample_t_ms: 500,
                },
                Sample {
                    angle: Some(340.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 600,
                    sample_t_ms: 600,
                },
                Sample {
                    angle: Some(350.0),
                    hall_closed: Some(false),
                    hall_folded: Some(true),
                    t_ms: 700,
                    sample_t_ms: 700,
                },
                Sample {
                    angle: Some(355.0),
                    hall_closed: Some(false),
                    hall_folded: Some(true),
                    t_ms: 800,
                    sample_t_ms: 800,
                },
            ],
            &[(0, "flat"), (300, "tent"), (700, "folded-back")],
        );
    }

    // Synthetic spec-01 fixture: flat-to-tent.json
    #[test]
    fn fixture_flat_to_tent() {
        assert_trace(
            &[
                Sample {
                    angle: Some(180.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 0,
                    sample_t_ms: 0,
                },
                Sample {
                    angle: Some(190.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 100,
                    sample_t_ms: 100,
                },
                Sample {
                    angle: Some(200.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 200,
                    sample_t_ms: 200,
                },
                Sample {
                    angle: Some(210.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 300,
                    sample_t_ms: 300,
                },
                Sample {
                    angle: Some(230.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 400,
                    sample_t_ms: 400,
                },
                Sample {
                    angle: Some(260.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 500,
                    sample_t_ms: 500,
                },
            ],
            &[(0, "flat"), (300, "tent")],
        );
    }

    // Synthetic spec-01 fixture: jitter-book-flat.json
    #[test]
    fn fixture_jitter_book_flat() {
        assert_trace(
            &[
                Sample {
                    angle: Some(172.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 0,
                    sample_t_ms: 0,
                },
                Sample {
                    angle: Some(178.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 100,
                    sample_t_ms: 100,
                },
                Sample {
                    angle: Some(172.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 200,
                    sample_t_ms: 200,
                },
                Sample {
                    angle: Some(178.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 300,
                    sample_t_ms: 300,
                },
                Sample {
                    angle: Some(172.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 400,
                    sample_t_ms: 400,
                },
                Sample {
                    angle: Some(178.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 500,
                    sample_t_ms: 500,
                },
                Sample {
                    angle: Some(172.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 600,
                    sample_t_ms: 600,
                },
                Sample {
                    angle: Some(178.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 700,
                    sample_t_ms: 700,
                },
                Sample {
                    angle: Some(172.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 800,
                    sample_t_ms: 800,
                },
                Sample {
                    angle: Some(178.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 900,
                    sample_t_ms: 900,
                },
                Sample {
                    angle: Some(172.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 1000,
                    sample_t_ms: 1000,
                },
                Sample {
                    angle: Some(178.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 1100,
                    sample_t_ms: 1100,
                },
            ],
            &[(0, "book")],
        );
    }

    // Synthetic spec-01 fixture: jitter-closed-hall.json
    #[test]
    fn fixture_jitter_closed_hall() {
        assert_trace(
            &[
                Sample {
                    angle: Some(7.0),
                    hall_closed: Some(true),
                    hall_folded: Some(false),
                    t_ms: 0,
                    sample_t_ms: 0,
                },
                Sample {
                    angle: Some(13.0),
                    hall_closed: Some(true),
                    hall_folded: Some(false),
                    t_ms: 100,
                    sample_t_ms: 100,
                },
                Sample {
                    angle: Some(7.0),
                    hall_closed: Some(true),
                    hall_folded: Some(false),
                    t_ms: 200,
                    sample_t_ms: 200,
                },
                Sample {
                    angle: Some(13.0),
                    hall_closed: Some(true),
                    hall_folded: Some(false),
                    t_ms: 300,
                    sample_t_ms: 300,
                },
            ],
            &[(0, "closed")],
        );
    }

    // Synthetic spec-01 fixture: jitter-closed-peek.json
    #[test]
    fn fixture_jitter_closed_peek() {
        assert_trace(
            &[
                Sample {
                    angle: Some(13.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 0,
                    sample_t_ms: 0,
                },
                Sample {
                    angle: Some(7.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 100,
                    sample_t_ms: 100,
                },
                Sample {
                    angle: Some(13.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 200,
                    sample_t_ms: 200,
                },
                Sample {
                    angle: Some(7.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 300,
                    sample_t_ms: 300,
                },
                Sample {
                    angle: Some(13.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 400,
                    sample_t_ms: 400,
                },
                Sample {
                    angle: Some(7.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 500,
                    sample_t_ms: 500,
                },
                Sample {
                    angle: Some(13.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 600,
                    sample_t_ms: 600,
                },
                Sample {
                    angle: Some(7.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 700,
                    sample_t_ms: 700,
                },
                Sample {
                    angle: Some(13.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 800,
                    sample_t_ms: 800,
                },
                Sample {
                    angle: Some(7.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 900,
                    sample_t_ms: 900,
                },
                Sample {
                    angle: Some(13.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 1000,
                    sample_t_ms: 1000,
                },
                Sample {
                    angle: Some(7.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 1100,
                    sample_t_ms: 1100,
                },
            ],
            &[(0, "peek")],
        );
    }

    // Synthetic spec-01 fixture: jitter-flat-tent.json
    #[test]
    fn fixture_jitter_flat_tent() {
        assert_trace(
            &[
                Sample {
                    angle: Some(197.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 0,
                    sample_t_ms: 0,
                },
                Sample {
                    angle: Some(203.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 100,
                    sample_t_ms: 100,
                },
                Sample {
                    angle: Some(197.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 200,
                    sample_t_ms: 200,
                },
                Sample {
                    angle: Some(203.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 300,
                    sample_t_ms: 300,
                },
                Sample {
                    angle: Some(197.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 400,
                    sample_t_ms: 400,
                },
                Sample {
                    angle: Some(203.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 500,
                    sample_t_ms: 500,
                },
                Sample {
                    angle: Some(197.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 600,
                    sample_t_ms: 600,
                },
                Sample {
                    angle: Some(203.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 700,
                    sample_t_ms: 700,
                },
                Sample {
                    angle: Some(197.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 800,
                    sample_t_ms: 800,
                },
                Sample {
                    angle: Some(203.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 900,
                    sample_t_ms: 900,
                },
                Sample {
                    angle: Some(197.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 1000,
                    sample_t_ms: 1000,
                },
                Sample {
                    angle: Some(203.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 1100,
                    sample_t_ms: 1100,
                },
            ],
            &[(0, "flat")],
        );
    }

    // Synthetic spec-01 fixture: jitter-folded-hall.json
    #[test]
    fn fixture_jitter_folded_hall() {
        assert_trace(
            &[
                Sample {
                    angle: Some(197.0),
                    hall_closed: Some(false),
                    hall_folded: Some(true),
                    t_ms: 0,
                    sample_t_ms: 0,
                },
                Sample {
                    angle: Some(203.0),
                    hall_closed: Some(false),
                    hall_folded: Some(true),
                    t_ms: 100,
                    sample_t_ms: 100,
                },
                Sample {
                    angle: Some(197.0),
                    hall_closed: Some(false),
                    hall_folded: Some(true),
                    t_ms: 200,
                    sample_t_ms: 200,
                },
                Sample {
                    angle: Some(203.0),
                    hall_closed: Some(false),
                    hall_folded: Some(true),
                    t_ms: 300,
                    sample_t_ms: 300,
                },
            ],
            &[(0, "folded-back")],
        );
    }

    // Synthetic spec-01 fixture: jitter-peek-book.json
    #[test]
    fn fixture_jitter_peek_book() {
        assert_trace(
            &[
                Sample {
                    angle: Some(63.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 0,
                    sample_t_ms: 0,
                },
                Sample {
                    angle: Some(57.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 100,
                    sample_t_ms: 100,
                },
                Sample {
                    angle: Some(63.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 200,
                    sample_t_ms: 200,
                },
                Sample {
                    angle: Some(57.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 300,
                    sample_t_ms: 300,
                },
                Sample {
                    angle: Some(63.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 400,
                    sample_t_ms: 400,
                },
                Sample {
                    angle: Some(57.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 500,
                    sample_t_ms: 500,
                },
            ],
            &[(0, "book")],
        );
    }

    // Synthetic spec-01 fixture: reset-after-unknown.json
    #[test]
    fn fixture_reset_after_unknown() {
        assert_trace(
            &[
                Sample {
                    angle: Some(90.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 0,
                    sample_t_ms: 0,
                },
                Sample {
                    angle: Some(90.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 600,
                    sample_t_ms: 99,
                },
                Sample {
                    angle: Some(57.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 700,
                    sample_t_ms: 700,
                },
            ],
            &[(0, "book"), (600, "unknown"), (700, "peek")],
        );
    }

    // Synthetic spec-01 fixture: stale-and-missing.json
    #[test]
    fn fixture_stale_and_missing() {
        assert_trace(
            &[
                Sample {
                    angle: Some(90.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 0,
                    sample_t_ms: 0,
                },
                Sample {
                    angle: Some(90.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 100,
                    sample_t_ms: -401,
                },
                Sample {
                    angle: Some(90.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 200,
                    sample_t_ms: -300,
                },
                Sample {
                    angle: Some(90.0),
                    hall_closed: None,
                    hall_folded: Some(false),
                    t_ms: 300,
                    sample_t_ms: 300,
                },
                Sample {
                    angle: Some(90.0),
                    hall_closed: Some(false),
                    hall_folded: None,
                    t_ms: 400,
                    sample_t_ms: 400,
                },
                Sample {
                    angle: None,
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 500,
                    sample_t_ms: 500,
                },
                Sample {
                    angle: Some(90.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 600,
                    sample_t_ms: 600,
                },
            ],
            &[
                (0, "book"),
                (100, "unknown"),
                (200, "book"),
                (300, "unknown"),
                (600, "book"),
            ],
        );
    }

    // Synthetic spec-01 fixture: tent-retention.json
    #[test]
    fn fixture_tent_retention() {
        assert_trace(
            &[
                Sample {
                    angle: Some(180.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 0,
                    sample_t_ms: 0,
                },
                Sample {
                    angle: Some(210.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 100,
                    sample_t_ms: 100,
                },
                Sample {
                    angle: Some(197.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 200,
                    sample_t_ms: 200,
                },
                Sample {
                    angle: Some(194.0),
                    hall_closed: Some(false),
                    hall_folded: Some(false),
                    t_ms: 300,
                    sample_t_ms: 300,
                },
            ],
            &[(0, "flat"), (100, "tent"), (300, "flat")],
        );
    }
}
