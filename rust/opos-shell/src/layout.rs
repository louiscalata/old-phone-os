// SPDX-License-Identifier: GPL-3.0-or-later
// Written by Qwen4-35B-A3B; review fixes by Codex gpt-6.2-sol

//! Surface placement for the OPOS kiosk shell, derived from the hinge posture.

use crate::config::Config;
use crate::geometry::{Output, Rect};
use crate::posture::Posture;

/// Smallest settings hotspot the shell will honour, in pixels.
pub const HOTSPOT_MIN_PX: i32 = 24;
/// Largest settings hotspot the shell will honour, in pixels.
pub const HOTSPOT_MAX_PX: i32 = 256;

/// Where the GPU Link surface is drawn, and which areas stay dark.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    /// Posture this layout was planned for.
    pub posture: Posture,
    /// Rectangle of the GPU Link surface.
    pub gpu_link: Rect,
    /// Rectangle of the settings hotspot, if the posture has one.
    pub settings_hotspot: Option<Rect>,
    /// Regions to paint dark over any GPU Link content.
    pub dark: Vec<Rect>,
    /// True when the layout spans the hinge.
    pub span_hinge: bool,
}

/// Plans a layout for the geometry returned by `Output::surface_duo()`, clamping the hotspot size.
pub fn plan(posture: Posture, out: &Output, hotspot_px: i32) -> Layout {
    let size = hotspot_px.clamp(HOTSPOT_MIN_PX, HOTSPOT_MAX_PX);
    let (gpu_link, dark, span_hinge) = match posture {
        Posture::Spanned | Posture::Unknown => (out.full(), vec![out.hinge], true),
        Posture::SingleLeft | Posture::FoldedBackLeft | Posture::Tent => {
            (out.left_panel(), vec![out.hinge, out.right_panel()], false)
        }
        Posture::SingleRight | Posture::FoldedBackRight => {
            (out.right_panel(), vec![out.left_panel(), out.hinge], false)
        }
        Posture::Closed => (Rect::new(0, 0, 0, 0), vec![out.full()], false),
    };
    let settings_hotspot = if gpu_link.w < size || gpu_link.h < size {
        None
    } else {
        Some(Rect::new(gpu_link.right() - size, gpu_link.y, size, size))
    };
    Layout {
        posture,
        gpu_link,
        settings_hotspot,
        dark,
        span_hinge,
    }
}

/// Returns true when the point lies inside the settings hotspot.
pub fn hit_settings(layout: &Layout, px: i32, py: i32) -> bool {
    match layout.settings_hotspot {
        Some(rect) => rect.contains(px, py),
        None => false,
    }
}

/// Returns the configured Settings argv for a hotspot hit, without executing it.
pub fn settings_launch<'a>(
    layout: &Layout,
    px: i32,
    py: i32,
    config: &'a Config,
) -> Option<&'a [String]> {
    if layout.posture != Posture::Closed && hit_settings(layout, px, py) {
        Some(&config.settings_cmd)
    } else {
        None
    }
}

impl Layout {
    /// Renders this layout as five newline-terminated lines.
    pub fn describe(&self) -> String {
        let dark = self
            .dark
            .iter()
            .map(|r| format!("{},{},{},{}", r.x, r.y, r.w, r.h))
            .collect::<Vec<String>>()
            .join(";");
        let hotspot = match self.settings_hotspot {
            Some(r) => format!("{},{},{},{}", r.x, r.y, r.w, r.h),
            None => "none".to_string(),
        };
        format!(
            "posture={}\ngpu_link={},{},{},{}\nsettings_hotspot={}\ndark={}\nspan_hinge={}\n",
            self.posture.name(),
            self.gpu_link.x,
            self.gpu_link.y,
            self.gpu_link.w,
            self.gpu_link.h,
            hotspot,
            dark,
            self.span_hinge
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_uses_configured_argv_only_inside_open_hotspots() {
        let config = Config {
            settings_cmd: vec![
                "custom-settings".into(),
                "--screen".into(),
                "display".into(),
            ],
            ..Config::default()
        };
        for posture in [
            Posture::Spanned,
            Posture::SingleLeft,
            Posture::SingleRight,
            Posture::FoldedBackLeft,
            Posture::FoldedBackRight,
            Posture::Tent,
            Posture::Unknown,
        ] {
            let layout = plan(posture, &duo(), config.hotspot_px);
            let spot = layout.settings_hotspot.unwrap();
            for (x, y) in [(spot.x, spot.y), (spot.right() - 1, spot.bottom() - 1)] {
                assert_eq!(
                    settings_launch(&layout, x, y, &config),
                    Some(config.settings_cmd.as_slice())
                );
            }
            for (x, y) in [
                (spot.x - 1, spot.y),
                (spot.right(), spot.y),
                (spot.x, spot.y - 1),
                (spot.x, spot.bottom()),
            ] {
                assert_eq!(settings_launch(&layout, x, y, &config), None);
            }
        }
        let mut closed = plan(Posture::Closed, &duo(), config.hotspot_px);
        assert_eq!(settings_launch(&closed, 2783, 0, &config), None);
        closed.settings_hotspot = Some(Rect::new(0, 0, 96, 96));
        assert_eq!(settings_launch(&closed, 0, 0, &config), None);
        let mut no_hotspot = plan(Posture::Spanned, &duo(), config.hotspot_px);
        no_hotspot.settings_hotspot = None;
        assert_eq!(settings_launch(&no_hotspot, 2783, 0, &config), None);
    }

    fn duo() -> Output {
        Output::surface_duo()
    }

    #[test]
    fn spanned_spans_the_hinge() {
        let l = plan(Posture::Spanned, &duo(), 96);
        assert_eq!(l.gpu_link, Rect::new(0, 0, 2784, 1800));
        assert_eq!(l.dark, vec![Rect::new(1350, 0, 84, 1800)]);
        assert!(l.span_hinge);
    }

    #[test]
    fn spanned_with_minimum_width_has_no_hotspot() {
        let out = Output {
            width: i32::MIN,
            ..duo()
        };
        assert_eq!(plan(Posture::Spanned, &out, 96).settings_hotspot, None);
    }

    #[test]
    fn unknown_spans_the_hinge() {
        let l = plan(Posture::Unknown, &duo(), 96);
        assert_eq!(l.gpu_link, Rect::new(0, 0, 2784, 1800));
        assert_eq!(l.dark, vec![Rect::new(1350, 0, 84, 1800)]);
        assert!(l.span_hinge);
    }

    #[test]
    fn single_left_uses_left_panel() {
        let l = plan(Posture::SingleLeft, &duo(), 96);
        assert_eq!(l.gpu_link, Rect::new(0, 0, 1350, 1800));
        assert_eq!(
            l.dark,
            vec![Rect::new(1350, 0, 84, 1800), Rect::new(1434, 0, 1350, 1800)]
        );
        assert!(!l.span_hinge);
    }

    #[test]
    fn folded_back_left_uses_left_panel() {
        let l = plan(Posture::FoldedBackLeft, &duo(), 96);
        assert_eq!(l.gpu_link, Rect::new(0, 0, 1350, 1800));
        assert_eq!(
            l.dark,
            vec![Rect::new(1350, 0, 84, 1800), Rect::new(1434, 0, 1350, 1800)]
        );
        assert!(!l.span_hinge);
    }

    #[test]
    fn tent_uses_left_panel() {
        let l = plan(Posture::Tent, &duo(), 96);
        assert_eq!(l.gpu_link, Rect::new(0, 0, 1350, 1800));
        assert_eq!(
            l.dark,
            vec![Rect::new(1350, 0, 84, 1800), Rect::new(1434, 0, 1350, 1800)]
        );
        assert!(!l.span_hinge);
    }

    #[test]
    fn single_right_uses_right_panel() {
        let l = plan(Posture::SingleRight, &duo(), 96);
        assert_eq!(l.gpu_link, Rect::new(1434, 0, 1350, 1800));
        assert_eq!(
            l.dark,
            vec![Rect::new(0, 0, 1350, 1800), Rect::new(1350, 0, 84, 1800)]
        );
        assert!(!l.span_hinge);
    }

    #[test]
    fn folded_back_right_uses_right_panel() {
        let l = plan(Posture::FoldedBackRight, &duo(), 96);
        assert_eq!(l.gpu_link, Rect::new(1434, 0, 1350, 1800));
        assert_eq!(
            l.dark,
            vec![Rect::new(0, 0, 1350, 1800), Rect::new(1350, 0, 84, 1800)]
        );
        assert!(!l.span_hinge);
    }

    #[test]
    fn closed_has_no_surface_and_no_hotspot() {
        let l = plan(Posture::Closed, &duo(), 96);
        assert_eq!(l.gpu_link, Rect::new(0, 0, 0, 0));
        assert_eq!(l.settings_hotspot, None);
        assert_eq!(l.dark, vec![Rect::new(0, 0, 2784, 1800)]);
        assert!(!l.span_hinge);
    }

    #[test]
    fn hotspot_sits_in_top_right_corner_of_gpu_link() {
        let out = duo();
        let postures = [
            Posture::Spanned,
            Posture::SingleLeft,
            Posture::SingleRight,
            Posture::Tent,
            Posture::FoldedBackLeft,
            Posture::FoldedBackRight,
            Posture::Unknown,
        ];
        for posture in postures {
            let l = plan(posture, &out, 96);
            let gpu = l.gpu_link;
            let spot = l.settings_hotspot.expect("hotspot for open postures");
            assert_eq!(spot, Rect::new(gpu.right() - 96, gpu.y, 96, 96));
            assert!(gpu.contains(spot.x, spot.y));
            assert!(gpu.contains(spot.right() - 1, spot.bottom() - 1));
            assert_eq!(spot.right(), gpu.right());
            assert_eq!(spot.y, gpu.y);
        }
    }

    #[test]
    fn closed_never_hits() {
        let l = plan(Posture::Closed, &duo(), 96);
        assert_eq!(l.settings_hotspot, None);
        for px in [-10, 0, 100, 1392, 2783, 5000] {
            for py in [-10, 0, 900, 1799, 5000] {
                assert!(!hit_settings(&l, px, py));
            }
        }
    }

    #[test]
    fn hotspot_size_is_clamped() {
        let out = duo();
        let small = plan(Posture::Spanned, &out, 10);
        assert_eq!(
            small.settings_hotspot,
            Some(Rect::new(
                2784 - HOTSPOT_MIN_PX,
                0,
                HOTSPOT_MIN_PX,
                HOTSPOT_MIN_PX
            ))
        );
        assert_eq!(small.settings_hotspot.as_ref().unwrap().w, 24);
        let big = plan(Posture::Spanned, &out, 1000);
        assert_eq!(
            big.settings_hotspot,
            Some(Rect::new(
                2784 - HOTSPOT_MAX_PX,
                0,
                HOTSPOT_MAX_PX,
                HOTSPOT_MAX_PX
            ))
        );
        assert_eq!(big.settings_hotspot.as_ref().unwrap().w, 256);
        let mid = plan(Posture::Spanned, &out, 96);
        assert_eq!(mid.settings_hotspot.as_ref().unwrap().w, 96);
        assert_eq!(mid.settings_hotspot.as_ref().unwrap().h, 96);
    }

    #[test]
    fn hit_settings_is_inside_only() {
        let l = plan(Posture::Spanned, &duo(), 96);
        let spot = l.settings_hotspot.unwrap();
        assert!(hit_settings(&l, spot.x, spot.y));
        assert!(hit_settings(&l, spot.right() - 1, spot.bottom() - 1));
        assert!(!hit_settings(&l, spot.x - 1, spot.y));
        assert!(!hit_settings(&l, spot.x, spot.bottom()));
        assert!(!hit_settings(&l, spot.right(), spot.y));
    }

    #[test]
    fn describe_spanned() {
        let l = plan(Posture::Spanned, &duo(), 96);
        assert_eq!(
            l.describe(),
            "posture=spanned\n\
             gpu_link=0,0,2784,1800\n\
             settings_hotspot=2688,0,96,96\n\
             dark=1350,0,84,1800\n\
             span_hinge=true\n"
        );
    }

    #[test]
    fn describe_closed() {
        let l = plan(Posture::Closed, &duo(), 96);
        assert_eq!(
            l.describe(),
            "posture=closed\n\
             gpu_link=0,0,0,0\n\
             settings_hotspot=none\n\
             dark=0,0,2784,1800\n\
             span_hinge=false\n"
        );
    }
}
