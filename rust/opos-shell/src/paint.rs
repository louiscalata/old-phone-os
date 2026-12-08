// SPDX-License-Identifier: GPL-3.0-or-later
// Written by claude-mythos-5-2

//! Pure software painting for the kiosk panels.
//!
//! Everything here draws into an in-memory ARGB canvas; nothing touches
//! Wayland. All drawing is clipped and uses 64-bit intermediate math so
//! arbitrary coordinates never overflow or panic.

use crate::geometry::Rect;

/// Background colour of both panels (0xAARRGGBB).
pub const PAPER: u32 = 0xFF0F_1512;
/// Card and button fill colour.
pub const SURFACE: u32 = 0xFF17_201B;
/// Raised element fill colour.
pub const RAISED: u32 = 0xFF1F_2A24;
/// Primary text and emphasis colour.
pub const INK: u32 = 0xFFF2_F1EC;
/// Secondary text colour.
pub const LABEL: u32 = 0xFFA9_B3AC;
/// Card outline colour.
pub const STROKE: u32 = 0xFF6C_7A71;
/// Thin divider colour.
pub const HAIRLINE: u32 = 0xFF2A_3630;

/// Glyph cell width in font pixels.
const GLYPH_W: i64 = 5;
/// Glyph cell height in font pixels.
const GLYPH_H: i64 = 7;
/// Horizontal advance per character in font pixels (cell plus one gap).
const ADVANCE: i64 = 6;

/// An in-memory ARGB8888 image, row-major, one `u32` per pixel.
pub struct Canvas {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Pixels as 0xAARRGGBB, `width * height` entries, row-major.
    pub pixels: Vec<u32>,
}

fn clamp_i32(value: i64) -> i32 {
    value.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

impl Canvas {
    /// Creates a canvas filled with `color`.
    pub fn new(width: u32, height: u32, color: u32) -> Canvas {
        let len = (width as usize).saturating_mul(height as usize);
        Canvas {
            width,
            height,
            pixels: vec![color; len],
        }
    }

    /// Returns the pixel at `(x, y)`, or `None` when it is off the canvas.
    pub fn pixel(&self, x: i32, y: i32) -> Option<u32> {
        if x < 0 || y < 0 {
            return None;
        }
        let (x, y) = (x as u32, y as u32);
        if x >= self.width || y >= self.height {
            return None;
        }
        let index = (y as usize)
            .checked_mul(self.width as usize)?
            .checked_add(x as usize)?;
        self.pixels.get(index).copied()
    }

    fn fill_i64(&mut self, x: i64, y: i64, w: i64, h: i64, color: u32) {
        if w <= 0 || h <= 0 {
            return;
        }
        let x0 = x.max(0);
        let y0 = y.max(0);
        let x1 = x.saturating_add(w).min(i64::from(self.width));
        let y1 = y.saturating_add(h).min(i64::from(self.height));
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let stride = self.width as usize;
        let (x0, x1) = (x0 as usize, x1 as usize);
        for row in (y0 as usize)..(y1 as usize) {
            let start = row.saturating_mul(stride).saturating_add(x0);
            let end = start.saturating_add(x1 - x0);
            if let Some(span) = self.pixels.get_mut(start..end) {
                span.fill(color);
            }
        }
    }

    /// Fills a rectangle, clipped to the canvas; non-positive sizes draw nothing.
    pub fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, color: u32) {
        self.fill_i64(
            i64::from(x),
            i64::from(y),
            i64::from(w),
            i64::from(h),
            color,
        );
    }

    /// Draws a rectangular outline of `thickness` pixels inside the rectangle.
    pub fn stroke_rect(&mut self, x: i32, y: i32, w: i32, h: i32, thickness: i32, color: u32) {
        if w <= 0 || h <= 0 || thickness <= 0 {
            return;
        }
        let (x, y) = (i64::from(x), i64::from(y));
        let (w, h) = (i64::from(w), i64::from(h));
        let t = i64::from(thickness).min(w).min(h);
        self.fill_i64(x, y, w, t, color);
        self.fill_i64(x, y + h - t, w, t, color);
        self.fill_i64(x, y, t, h, color);
        self.fill_i64(x + w - t, y, t, h, color);
    }

    /// Draws `text` with the built-in 5x7 font and returns its advance width.
    ///
    /// Each font pixel becomes a `scale` x `scale` block. Characters without
    /// a glyph are left blank but still advance. Non-positive scales draw
    /// nothing and return 0.
    pub fn draw_text(&mut self, x: i32, y: i32, scale: i32, color: u32, text: &str) -> i32 {
        if scale <= 0 {
            return 0;
        }
        let s = i64::from(scale);
        let (x, y) = (i64::from(x), i64::from(y));
        for (i, ch) in text.chars().enumerate() {
            let Some(rows) = glyph(ch) else {
                continue;
            };
            let cx = x.saturating_add((i as i64).saturating_mul(ADVANCE).saturating_mul(s));
            for (row, bits) in rows.iter().enumerate() {
                let py = y.saturating_add((row as i64).saturating_mul(s));
                for col in 0..GLYPH_W {
                    if bits & (0x10u8 >> col) != 0 {
                        let px = cx.saturating_add(col.saturating_mul(s));
                        self.fill_i64(px, py, s, s, color);
                    }
                }
            }
        }
        Canvas::text_width(text, scale)
    }

    /// Returns the width of `text` at `scale`: `chars * 6 * scale - scale`.
    pub fn text_width(text: &str, scale: i32) -> i32 {
        let count = text.chars().count() as i64;
        if count == 0 || scale <= 0 {
            return 0;
        }
        let s = i64::from(scale);
        clamp_i32(count.saturating_mul(ADVANCE).saturating_mul(s) - s)
    }

    /// Returns the pixels as little-endian ARGB8888 bytes (`wl_shm` ARGB8888).
    pub fn to_argb_bytes(&self) -> Vec<u8> {
        self.pixels.iter().flat_map(|p| p.to_le_bytes()).collect()
    }
}

/// Returns the 5x7 glyph rows for `c`; bit 4 of each row is the leftmost pixel.
fn glyph(c: char) -> Option<[u8; 7]> {
    let rows = match c.to_ascii_uppercase() {
        'A' => [
            0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001,
        ],
        'B' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110,
        ],
        'C' => [
            0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110,
        ],
        'D' => [
            0b11110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b11110,
        ],
        'E' => [
            0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111,
        ],
        'F' => [
            0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000,
        ],
        'G' => [
            0b01110, 0b10001, 0b10000, 0b10111, 0b10001, 0b10001, 0b01111,
        ],
        'H' => [
            0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001,
        ],
        'I' => [
            0b01110, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        'J' => [
            0b00111, 0b00010, 0b00010, 0b00010, 0b00010, 0b10010, 0b01100,
        ],
        'K' => [
            0b10001, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010, 0b10001,
        ],
        'L' => [
            0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111,
        ],
        'M' => [
            0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001,
        ],
        'N' => [
            0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001, 0b10001,
        ],
        'O' => [
            0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110,
        ],
        'P' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000,
        ],
        'Q' => [
            0b01110, 0b10001, 0b10001, 0b10001, 0b10101, 0b10010, 0b01101,
        ],
        'R' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001,
        ],
        'S' => [
            0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110,
        ],
        'T' => [
            0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100,
        ],
        'U' => [
            0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110,
        ],
        'V' => [
            0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100,
        ],
        'W' => [
            0b10001, 0b10001, 0b10001, 0b10101, 0b10101, 0b11011, 0b10001,
        ],
        'X' => [
            0b10001, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001, 0b10001,
        ],
        'Y' => [
            0b10001, 0b10001, 0b01010, 0b00100, 0b00100, 0b00100, 0b00100,
        ],
        'Z' => [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b11111,
        ],
        '0' => [
            0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110,
        ],
        '1' => [
            0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        '2' => [
            0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0b01000, 0b11111,
        ],
        '3' => [
            0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110,
        ],
        '4' => [
            0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010,
        ],
        '5' => [
            0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110,
        ],
        '6' => [
            0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110,
        ],
        '7' => [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000,
        ],
        '8' => [
            0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110,
        ],
        '9' => [
            0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100,
        ],
        ' ' => [0, 0, 0, 0, 0, 0, 0],
        '-' => [0, 0, 0, 0b11111, 0, 0, 0],
        '.' => [0, 0, 0, 0, 0, 0b01100, 0b01100],
        ':' => [0, 0b00100, 0b00100, 0, 0b00100, 0b00100, 0],
        _ => return None,
    };
    Some(rows)
}

fn dimension(value: u32) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

/// Paints the left panel: the GPU Link status card and the kiosk footer.
pub fn paint_left(width: u32, height: u32) -> Canvas {
    let mut canvas = Canvas::new(width, height, PAPER);
    let w = dimension(width);
    let h = dimension(height);

    let card_w = w.saturating_sub(80);
    canvas.fill_rect(40, 40, card_w, 520, SURFACE);
    canvas.stroke_rect(40, 40, card_w, 520, 2, STROKE);
    canvas.draw_text(80, 90, 8, INK, "GPU LINK");
    canvas.draw_text(80, 90 + 8 * 7 + 40, 5, LABEL, "NOT CONNECTED");
    canvas.draw_text(40, h.saturating_sub(40 + 28), 4, LABEL, "OPOS KIOSK");
    canvas
}

/// Paints the right panel; `settings` is the Settings button in surface-local
/// coordinates, or `None` when the button is not on this surface.
pub fn paint_right(width: u32, height: u32, settings: Option<Rect>) -> Canvas {
    let mut canvas = Canvas::new(width, height, PAPER);
    let w = dimension(width);

    if let Some(r) = settings {
        canvas.fill_rect(r.x, r.y, r.w, r.h, SURFACE);
        canvas.stroke_rect(r.x, r.y, r.w, r.h, 2, INK);

        let (rx, ry) = (i64::from(r.x), i64::from(r.y));
        let (rw, rh) = (i64::from(r.w), i64::from(r.h));
        let scale = ((rw - 8) / GLYPH_W).min((rh - 8) / GLYPH_H).max(1);
        let gx = rx + (rw - GLYPH_W * scale) / 2;
        let gy = ry + (rh - GLYPH_H * scale) / 2;
        canvas.draw_text(clamp_i32(gx), clamp_i32(gy), clamp_i32(scale), INK, "S");

        let label = "SETTINGS";
        let label_w = i64::from(Canvas::text_width(label, 4));
        let lx = rx + rw - label_w;
        let ly = ry + rh + 16;
        canvas.draw_text(clamp_i32(lx), clamp_i32(ly), 4, INK, label);
    }

    canvas.fill_rect(40, 300, w.saturating_sub(80), 1, HAIRLINE);
    canvas.draw_text(40, 340, 8, INK, "OPOS");
    canvas.draw_text(40, 340 + 56 + 32, 5, LABEL, "READY");
    canvas
}

#[cfg(test)]
mod tests {
    use super::*;

    fn any_pixel(canvas: &Canvas, x0: i32, y0: i32, x1: i32, y1: i32, color: u32) -> bool {
        (y0..y1).any(|y| (x0..x1).any(|x| canvas.pixel(x, y) == Some(color)))
    }

    #[test]
    fn new_canvas_is_filled() {
        let canvas = Canvas::new(8, 4, PAPER);
        assert_eq!(canvas.pixels.len(), 32);
        assert!(canvas.pixels.iter().all(|&p| p == PAPER));
        assert_eq!(canvas.pixel(7, 3), Some(PAPER));
        assert_eq!(canvas.pixel(8, 3), None);
        assert_eq!(canvas.pixel(0, 4), None);
        assert_eq!(canvas.pixel(-1, 0), None);
    }

    #[test]
    fn fill_rect_clips_and_ignores_bad_sizes() {
        let mut canvas = Canvas::new(10, 10, PAPER);
        canvas.fill_rect(-5, -5, 8, 8, INK);
        assert_eq!(canvas.pixel(0, 0), Some(INK));
        assert_eq!(canvas.pixel(2, 2), Some(INK));
        assert_eq!(canvas.pixel(3, 3), Some(PAPER));

        canvas.fill_rect(2, 2, -4, 4, STROKE);
        canvas.fill_rect(2, 2, 4, -4, STROKE);
        canvas.fill_rect(100, 100, 5, 5, STROKE);
        canvas.fill_rect(i32::MAX, i32::MAX, i32::MAX, i32::MAX, STROKE);
        canvas.fill_rect(i32::MIN, i32::MIN, 5, 5, STROKE);
        assert!(!any_pixel(&canvas, 0, 0, 10, 10, STROKE));

        canvas.fill_rect(i32::MIN, i32::MIN, i32::MAX, i32::MAX, STROKE);
        assert!(!any_pixel(&canvas, 0, 0, 10, 10, STROKE));
        canvas.fill_rect(-1, -1, i32::MAX, i32::MAX, LABEL);
        assert!(canvas.pixels.iter().all(|&p| p == LABEL));
    }

    #[test]
    fn stroke_rect_draws_only_the_border_and_never_panics() {
        let mut canvas = Canvas::new(10, 10, PAPER);
        canvas.stroke_rect(1, 1, 8, 8, 2, INK);
        assert_eq!(canvas.pixel(1, 1), Some(INK));
        assert_eq!(canvas.pixel(2, 5), Some(INK));
        assert_eq!(canvas.pixel(8, 8), Some(INK));
        assert_eq!(canvas.pixel(7, 5), Some(INK));
        assert_eq!(canvas.pixel(4, 4), Some(PAPER));
        assert_eq!(canvas.pixel(0, 0), Some(PAPER));
        assert_eq!(canvas.pixel(9, 9), Some(PAPER));

        canvas.stroke_rect(i32::MIN, i32::MIN, i32::MAX, i32::MAX, i32::MAX, STROKE);
        canvas.stroke_rect(i32::MAX, i32::MAX, i32::MAX, i32::MAX, 3, STROKE);
        canvas.stroke_rect(-3, -3, i32::MAX, i32::MAX, 1, STROKE);
        canvas.stroke_rect(2, 2, -1, 5, 1, STROKE);
        canvas.stroke_rect(2, 2, 5, 5, -1, STROKE);
        assert!(!any_pixel(&canvas, 0, 0, 10, 10, STROKE));
    }

    #[test]
    fn text_metrics_and_drawing() {
        assert_eq!(Canvas::text_width("AB", 2), 22);
        assert_eq!(Canvas::text_width("", 4), 0);
        assert_eq!(Canvas::text_width("A", 0), 0);
        assert_eq!(Canvas::text_width("ABCDEFGH", i32::MAX), i32::MAX);

        let mut canvas = Canvas::new(40, 20, PAPER);
        assert_eq!(canvas.draw_text(1, 1, 2, INK, "ab"), 22);
        // 'A' has its top-left corner clear and the pixel next to it set.
        assert_eq!(canvas.pixel(1, 1), Some(PAPER));
        assert_eq!(canvas.pixel(3, 1), Some(INK));
        // 'B' starts one advance (12 px) later with its corner set.
        assert_eq!(canvas.pixel(13, 1), Some(INK));

        assert_eq!(canvas.draw_text(0, 0, 0, INK, "A"), 0);
        canvas.draw_text(i32::MAX, i32::MAX, i32::MAX, INK, "HUGE TEXT 0-9.:");
        canvas.draw_text(i32::MIN, i32::MIN, 3, INK, "~unknown~");
    }

    #[test]
    fn every_documented_character_has_a_glyph() {
        for c in "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789 -.:abcxyz".chars() {
            let rows = glyph(c).unwrap();
            assert!(rows.iter().all(|row| row & !0x1F == 0));
        }
        assert!(glyph('~').is_none());
        assert_eq!(glyph('a'), glyph('A'));
    }

    #[test]
    fn left_panel_has_card_and_title() {
        let canvas = paint_left(1350, 1800);
        assert_eq!(canvas.pixel(5, 5), Some(PAPER));
        assert_eq!(canvas.pixel(60, 500), Some(SURFACE));
        assert_eq!(canvas.pixel(40, 300), Some(STROKE));
        let title_w = Canvas::text_width("GPU LINK", 8);
        assert!(any_pixel(&canvas, 80, 90, 80 + title_w, 90 + 56, INK));
        assert!(any_pixel(&canvas, 80, 186, 80 + 400, 186 + 35, LABEL));
        assert!(any_pixel(&canvas, 40, 1732, 300, 1760, LABEL));
    }

    #[test]
    fn right_panel_with_settings_button() {
        let canvas = paint_right(1350, 1800, Some(Rect::new(1254, 0, 96, 96)));
        assert_eq!(canvas.pixel(1254, 50), Some(INK));
        assert_eq!(canvas.pixel(5, 5), Some(PAPER));
        assert_eq!(canvas.pixel(1258, 4), Some(SURFACE));
        assert!(any_pixel(&canvas, 1258, 4, 1346, 92, INK));
        assert!(any_pixel(&canvas, 1162, 112, 1350, 140, INK));
        assert_eq!(canvas.pixel(100, 300), Some(HAIRLINE));
        assert!(any_pixel(&canvas, 40, 340, 300, 396, INK));
    }

    #[test]
    fn right_panel_without_settings_button() {
        let canvas = paint_right(1350, 1800, None);
        assert!(!any_pixel(&canvas, 1254, 0, 1350, 96, INK));
        assert!(!any_pixel(&canvas, 1162, 112, 1350, 140, INK));
        assert_eq!(canvas.pixel(100, 300), Some(HAIRLINE));
    }

    #[test]
    fn painting_tiny_or_odd_surfaces_does_not_panic() {
        let _ = paint_left(0, 0);
        let _ = paint_left(1, 1);
        let _ = paint_right(0, 0, Some(Rect::new(0, 0, 0, 0)));
        let _ = paint_right(
            16,
            16,
            Some(Rect::new(i32::MAX, i32::MIN, i32::MIN, i32::MAX)),
        );
        let _ = paint_right(16, 16, Some(Rect::new(-4, -4, 3, 3)));
    }

    #[test]
    fn argb_bytes_are_little_endian() {
        let canvas = Canvas::new(1, 1, 0xFF10_2030);
        assert_eq!(canvas.to_argb_bytes(), vec![0x30, 0x20, 0x10, 0xFF]);
    }
}
