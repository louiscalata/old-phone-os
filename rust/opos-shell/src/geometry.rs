// SPDX-License-Identifier: GPL-3.0-or-later
// Written by Qwen4-35B-A3B; review fixes by Codex gpt-6.2-sol

/// An axis-aligned rectangle in output pixel coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    /// Left edge, in pixels.
    pub x: i32,
    /// Top edge, in pixels.
    pub y: i32,
    /// Width, in pixels.
    pub w: i32,
    /// Height, in pixels.
    pub h: i32,
}

impl Rect {
    /// Builds a rectangle from its origin and size.
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Rect {
        Rect { x, y, w, h }
    }

    /// Returns the exclusive right edge, saturated to the i32 range.
    pub const fn right(&self) -> i32 {
        self.x.saturating_add(self.w)
    }

    /// Returns the exclusive bottom edge, saturated to the i32 range.
    pub const fn bottom(&self) -> i32 {
        self.y.saturating_add(self.h)
    }

    /// Returns true when the point lies inside the half-open rectangle.
    pub fn contains(&self, px: i32, py: i32) -> bool {
        let dx = i64::from(px) - i64::from(self.x);
        let dy = i64::from(py) - i64::from(self.y);
        0 <= dx && dx < i64::from(self.w) && 0 <= dy && dy < i64::from(self.h)
    }

    /// Returns true when the rectangle has no area.
    pub const fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }
}

/// A single logical output surface, possibly spanning several panels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Output {
    /// Width of the whole output, in pixels.
    pub width: i32,
    /// Height of the whole output, in pixels.
    pub height: i32,
    /// The hinge column that separates the panels.
    pub hinge: Rect,
}

impl Output {
    /// Returns the Surface Duo gen 1 output: two 1350x1800 panels.
    pub const fn surface_duo() -> Output {
        Output {
            width: 2784,
            height: 1800,
            hinge: Rect::new(1350, 0, 84, 1800),
        }
    }

    /// Returns the fixed Surface Duo left panel region.
    pub const fn left_panel(&self) -> Rect {
        Rect::new(0, 0, 1350, 1800)
    }

    /// Returns the fixed Surface Duo right panel region.
    pub const fn right_panel(&self) -> Rect {
        Rect::new(1434, 0, 1350, 1800)
    }

    /// Returns the rectangle covering the whole output.
    pub const fn full(&self) -> Rect {
        Rect::new(0, 0, self.width, self.height)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_right_bottom() {
        let r = Rect::new(10, 20, 30, 40);
        assert_eq!(
            r,
            Rect {
                x: 10,
                y: 20,
                w: 30,
                h: 40
            }
        );
        assert_eq!(r.right(), 40);
        assert_eq!(r.bottom(), 60);
    }

    #[test]
    fn maximum_corner_has_saturated_edges_and_contains_its_origin() {
        let rect = Rect::new(i32::MAX, i32::MAX, 1, 1);
        assert!(rect.contains(i32::MAX, i32::MAX));
        assert_eq!(rect.right(), i32::MAX);
        assert_eq!(rect.bottom(), i32::MAX);
    }

    #[test]
    fn contains_edges_are_half_open() {
        let r = Rect::new(10, 20, 30, 40);
        assert!(r.contains(10, 20));
        assert!(r.contains(39, 59));
        assert!(!r.contains(40, 20));
        assert!(!r.contains(10, 60));
        assert!(!r.contains(9, 20));
        assert!(!r.contains(10, 19));
    }

    #[test]
    fn is_empty_for_zero_and_negative_sizes() {
        assert!(Rect::new(0, 0, 0, 10).is_empty());
        assert!(Rect::new(0, 0, 10, 0).is_empty());
        assert!(Rect::new(0, 0, -1, 10).is_empty());
        assert!(Rect::new(0, 0, 10, -1).is_empty());
        assert!(!Rect::new(0, 0, 1, 1).is_empty());
    }

    #[test]
    fn contains_is_false_for_empty_rect() {
        let r = Rect::new(10, 20, 0, 40);
        assert!(!r.contains(10, 20));
        assert!(!r.contains(10, 40));
        let r2 = Rect::new(10, 20, 30, 0);
        assert!(!r2.contains(10, 20));
    }

    #[test]
    fn panels_and_hinge_tile_the_output() {
        let out = Output::surface_duo();
        let full = out.full();
        let left = out.left_panel();
        let hinge = out.hinge;
        let right = out.right_panel();

        assert_eq!(left.right(), hinge.x);
        assert_eq!(hinge.right(), right.x);
        assert_eq!(left.x, full.x);
        assert_eq!(right.right(), full.right());
        assert_eq!(left.w + hinge.w + right.w, full.w);
        assert_eq!(left.h, full.h);
        assert_eq!(hinge.h, full.h);
        assert_eq!(right.h, full.h);

        for py in [0, 1, 899, 1799] {
            assert!(left.contains(1349, py));
            assert!(!left.contains(1350, py));
            assert!(hinge.contains(1350, py));
            assert!(hinge.contains(1433, py));
            assert!(!hinge.contains(1434, py));
            assert!(right.contains(1434, py));
            assert!(right.contains(2783, py));
            assert!(!right.contains(2784, py));
        }
    }

    #[test]
    fn full_matches_output_size() {
        let out = Output::surface_duo();
        let full = out.full();
        assert_eq!(full, Rect::new(0, 0, 2784, 1800));
        assert_eq!(full.w, out.width);
        assert_eq!(full.h, out.height);
        assert_eq!(full.right(), 2784);
        assert_eq!(full.bottom(), 1800);
    }
}
