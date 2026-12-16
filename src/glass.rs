//! Frosted-glass look for windows that open over the main screen.
//!
//! The blur itself is drawn with OpenGL in the GUI crate. Everything that can be decided or
//! calculated without a window lives here so it can be tested.

use crate::uimode::Look;

/// How a layered window is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Glass {
    /// The screen behind the window is blurred and tinted.
    Blur,
    /// No blur: the screen is dimmed and the window is a solid tinted panel. Always available.
    Scrim,
}

/// Everything that decides between blur and scrim.
#[derive(Clone, Copy, Debug)]
pub struct Conditions {
    pub look: Look,
    pub minimized: bool,
    pub game_running: bool,
    /// `SWIFT_GLASS=off`.
    pub disabled_by_env: bool,
    /// A shader failed to build, or the GL calls reported an error. Stays set for the session.
    pub gl_failed: bool,
}

pub fn choose(c: Conditions) -> Glass {
    // Lite and "game running" no longer force the plain dim: the blur is one small image, drawn
    // only while a dialog is open, so even weak PCs can afford it. A real GL failure, a minimised
    // window or SWIFT_GLASS=off still fall back to the dim.
    let _ = (c.look, c.game_running);
    let blocked = c.minimized || c.disabled_by_env || c.gl_failed;
    if blocked { Glass::Scrim } else { Glass::Blur }
}

pub fn disabled_by_env(value: Option<&str>) -> bool {
    matches!(value.map(|v| v.trim().to_ascii_lowercase()).as_deref(), Some("off" | "0" | "false" | "no"))
}

/// Seconds for the window to fade in.
pub const FADE_SECONDS: f32 = 0.16;
/// The blur runs on an image this many times smaller than the window.
pub const DOWNSAMPLE: i32 = 4;
/// Half-width of the blur kernel, in texels of the small image.
pub const KERNEL_RADIUS: usize = 4;

/// Normalised Gaussian weights for offsets `0..=radius` (the centre weight comes first).
/// The kernel is symmetric, so a weight at offset `i` is used for both `+i` and `-i`.
pub fn gaussian_half_kernel(radius: usize) -> Vec<f32> {
    let sigma = (radius.max(1) as f32) / 2.0;
    let raw: Vec<f32> = (0..=radius).map(|i| (-((i * i) as f32) / (2.0 * sigma * sigma)).exp()).collect();
    let total: f32 = raw[0] + 2.0 * raw[1..].iter().sum::<f32>();
    raw.into_iter().map(|w| w / total).collect()
}

/// A rectangle in whole pixels, with `y` counted from the bottom edge (OpenGL's convention).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PixelRect {
    pub x: i32,
    pub y_from_bottom: i32,
    pub w: i32,
    pub h: i32,
}

/// Converts a rectangle in points (top-left origin) to pixels, clamped to the screen.
/// Returns `None` when nothing of it is on screen.
pub fn rect_to_pixels(min: (f32, f32), max: (f32, f32), pixels_per_point: f32, screen_px: (i32, i32)) -> Option<PixelRect> {
    let x0 = (min.0 * pixels_per_point).floor().max(0.0) as i32;
    let y0 = (min.1 * pixels_per_point).floor().max(0.0) as i32;
    let x1 = ((max.0 * pixels_per_point).ceil() as i32).min(screen_px.0);
    let y1 = ((max.1 * pixels_per_point).ceil() as i32).min(screen_px.1);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    Some(PixelRect { x: x0, y_from_bottom: screen_px.1 - y1, w: x1 - x0, h: y1 - y0 })
}

/// Size of the small image the blur works on.
pub fn small_size(w: i32, h: i32) -> (i32, i32) {
    ((w / DOWNSAMPLE).max(1), (h / DOWNSAMPLE).max(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Conditions {
        Conditions { look: Look::Smooth, minimized: false, game_running: false, disabled_by_env: false, gl_failed: false }
    }

    #[test]
    fn kernel_sums_to_one_and_falls_off() {
        for radius in [1, 2, KERNEL_RADIUS, 8] {
            let k = gaussian_half_kernel(radius);
            let total: f32 = k[0] + 2.0 * k[1..].iter().sum::<f32>();
            assert!((total - 1.0).abs() < 1e-5, "radius {radius}: {total}");
            assert!(k.windows(2).all(|w| w[0] > w[1]), "weights must shrink away from the centre");
        }
    }

    #[test]
    fn blur_only_when_nothing_blocks_it() {
        assert_eq!(choose(base()), Glass::Blur);
        assert_eq!(choose(Conditions { look: Look::Lite, ..base() }), Glass::Blur);
        assert_eq!(choose(Conditions { game_running: true, ..base() }), Glass::Blur);
        assert_eq!(choose(Conditions { minimized: true, ..base() }), Glass::Scrim);
        assert_eq!(choose(Conditions { disabled_by_env: true, ..base() }), Glass::Scrim);
        assert_eq!(choose(Conditions { gl_failed: true, ..base() }), Glass::Scrim);
    }

    #[test]
    fn env_switch() {
        assert!(disabled_by_env(Some("off")) && disabled_by_env(Some(" OFF ")) && disabled_by_env(Some("0")));
        assert!(!disabled_by_env(None) && !disabled_by_env(Some("on")) && !disabled_by_env(Some("")));
    }

    #[test]
    fn rect_conversion_handles_hidpi_and_flips_y() {
        // 800x600 points at 2x = 1600x1200 pixels; a 100x50 window at (10, 20).
        let r = rect_to_pixels((10.0, 20.0), (110.0, 70.0), 2.0, (1600, 1200)).unwrap();
        assert_eq!(r, PixelRect { x: 20, y_from_bottom: 1200 - 140, w: 200, h: 100 });
        // fractional scale rounds outwards so the whole window is covered
        let r = rect_to_pixels((0.4, 0.4), (10.2, 10.2), 1.25, (100, 100)).unwrap();
        assert_eq!((r.x, r.w), (0, 13));
    }

    #[test]
    fn rect_conversion_clamps_and_rejects_offscreen() {
        let r = rect_to_pixels((-50.0, -50.0), (2000.0, 2000.0), 1.0, (800, 600)).unwrap();
        assert_eq!(r, PixelRect { x: 0, y_from_bottom: 0, w: 800, h: 600 });
        assert_eq!(rect_to_pixels((900.0, 10.0), (950.0, 40.0), 1.0, (800, 600)), None);
        assert_eq!(rect_to_pixels((10.0, 10.0), (10.0, 40.0), 1.0, (800, 600)), None);
    }

    #[test]
    fn small_image_is_never_empty() {
        assert_eq!(small_size(400, 200), (100, 50));
        assert_eq!(small_size(2, 3), (1, 1));
    }
}
