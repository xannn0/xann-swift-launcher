//! How much motion and decoration the launcher window uses.
//!
//! Lite is for slow computers: only short feedback animations, no glow, a smaller hero image.
//! Everything here is pure so it can be tested without a window.

use crate::performance::{GraphicsClass, HardwareTier};
use std::time::Duration;

/// The player's choice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UiMode {
    /// Lite on entry-level hardware, Smooth otherwise.
    #[default]
    Auto,
    Smooth,
    Lite,
}

impl UiMode {
    pub const ALL: [UiMode; 3] = [Self::Auto, Self::Smooth, Self::Lite];

    pub fn key(self) -> &'static str {
        match self { Self::Auto => "auto", Self::Smooth => "smooth", Self::Lite => "lite" }
    }
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.key() == key)
    }
    pub fn label(self) -> &'static str {
        match self { Self::Auto => "Auto", Self::Smooth => "Smooth", Self::Lite => "Lite" }
    }
}

/// What is actually used after Auto has been decided.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Look {
    #[default]
    Smooth,
    Lite,
}

pub fn resolve(mode: UiMode, tier: HardwareTier, graphics: GraphicsClass) -> Look {
    match mode {
        UiMode::Smooth => Look::Smooth,
        UiMode::Lite => Look::Lite,
        UiMode::Auto if tier == HardwareTier::Low || graphics == GraphicsClass::Light => Look::Lite,
        UiMode::Auto => Look::Smooth,
    }
}

/// Longest animation Lite allows (hover and press feedback only).
pub const LITE_MAX_SECONDS: f32 = 0.10;

impl Look {
    /// The length of an animation that normally takes `normal` seconds.
    pub fn seconds(self, normal: f32) -> f32 {
        match self {
            Look::Smooth => normal,
            Look::Lite => normal.min(LITE_MAX_SECONDS),
        }
    }

    /// Halo rings drawn around the main button while hovered.
    pub fn glow_rings(self) -> usize {
        match self { Look::Smooth => 3, Look::Lite => 0 }
    }

    /// The hero artwork is drawn at this fraction of its size per side.
    pub fn hero_scale(self) -> f32 {
        match self { Look::Smooth => 1.0, Look::Lite => 0.5 }
    }
}

/// Frame-time statistics for `SWIFT_UI_STATS=1`: gaps between frames while the UI animates.
#[derive(Debug, Default)]
pub struct FrameStats {
    frames: u32,
    total: f64,
    worst: f64,
    last: Option<f64>,
    window_start: f64,
}

impl FrameStats {
    /// Records a frame at `now` seconds. Returns a summary about every two seconds.
    pub fn record(&mut self, now: f64) -> Option<String> {
        let gap = self.last.replace(now).map(|last| now - last);
        // A long gap means the window was idle, not that a frame was slow.
        if let Some(gap) = gap.filter(|g| *g < 0.1) {
            self.frames += 1;
            self.total += gap;
            self.worst = self.worst.max(gap);
        }
        if self.window_start == 0.0 {
            self.window_start = now;
        }
        if now - self.window_start < 2.0 {
            return None;
        }
        let summary = (self.frames > 0).then(|| {
            let average = self.total / self.frames as f64;
            format!("UI frames: {} in {:.1}s, average {:.1} ms ({:.0} fps), worst {:.1} ms",
                self.frames, self.total, average * 1000.0, 1.0 / average, self.worst * 1000.0)
        });
        *self = FrameStats { last: Some(now), window_start: now, ..Default::default() };
        summary
    }
}

/// How long an idle window may sleep before it must redraw: never in a hurry.
pub const IDLE_WAKE: Duration = Duration::from_millis(250);

#[cfg(test)]
mod tests {
    use super::*;
    use GraphicsClass as G;
    use HardwareTier as T;

    #[test]
    fn auto_picks_lite_only_for_weak_hardware() {
        assert_eq!(resolve(UiMode::Auto, T::Low, G::Standard), Look::Lite);
        assert_eq!(resolve(UiMode::Auto, T::Mid, G::Light), Look::Lite);
        assert_eq!(resolve(UiMode::Auto, T::Mid, G::Standard), Look::Smooth);
        assert_eq!(resolve(UiMode::Auto, T::High, G::Heavy), Look::Smooth);
        // An explicit choice wins on any hardware.
        assert_eq!(resolve(UiMode::Smooth, T::Low, G::Light), Look::Smooth);
        assert_eq!(resolve(UiMode::Lite, T::High, G::Heavy), Look::Lite);
    }

    #[test]
    fn lite_keeps_only_short_feedback() {
        assert_eq!(Look::Smooth.seconds(0.22), 0.22);
        assert_eq!(Look::Lite.seconds(0.22), LITE_MAX_SECONDS);
        assert_eq!(Look::Lite.seconds(0.05), 0.05);
        assert_eq!(Look::Lite.glow_rings(), 0);
        assert_eq!(Look::Smooth.glow_rings(), 3);
        assert!(Look::Lite.hero_scale() < Look::Smooth.hero_scale());
    }

    #[test]
    fn keys_round_trip() {
        for m in UiMode::ALL {
            assert_eq!(UiMode::from_key(m.key()), Some(m));
        }
        assert_eq!(UiMode::from_key("fast"), None);
    }

    #[test]
    fn frame_stats_ignore_idle_gaps_and_report_periodically() {
        let mut stats = FrameStats::default();
        let mut reports = Vec::new();
        // A burst of 60 fps frames, a long idle pause, then another burst.
        let times = (0..130).map(|i| 1.0 + i as f64 / 60.0).chain((0..130).map(|i| 30.0 + i as f64 / 60.0));
        for now in times {
            reports.extend(stats.record(now));
        }
        // Two full windows, plus the short tail of the first burst that is flushed after the pause.
        assert_eq!(reports.len(), 3, "{:?}", reports);
        assert!(reports[0].contains("120 in 2.0s") && reports[1].contains("9 in 0.1s"));
        assert!(reports.iter().all(|r| r.contains("60 fps") && r.contains("worst 16.7 ms")), "{:?}", reports);
    }
}
