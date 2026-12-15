//! Smooth, honest progress for the install bar.
//!
//! The installer reports coarse milestones (and none at all while Minecraft itself downloads), so
//! the bar must (1) never move backwards, (2) ease between milestones instead of jumping, and
//! (3) say so when it is waiting rather than pretend: a stalled bar gets a moving highlight.

/// How quickly the shown value follows the real one (per second; about 90% in 0.3 s).
const FOLLOW_RATE: f32 = 8.0;
/// No milestone for this long means "working, no numbers available".
pub const STALL_SECONDS: f32 = 1.5;
/// Seconds for the highlight to sweep the bar once.
const SWEEP_SECONDS: f32 = 1.6;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Smooth {
    target: f32,
    shown: f32,
    /// Seconds since the target last moved (real time, not frame time).
    idle: f32,
    last_time: Option<f64>,
}

impl Smooth {
    pub fn reset(&mut self) {
        *self = Smooth::default();
    }

    /// The real progress. Lower values (and NaN) are ignored, so the bar never goes backwards.
    pub fn set_target(&mut self, value: f32) {
        let value = if value.is_finite() { value.clamp(0.0, 1.0) } else { return };
        if value > self.target {
            self.target = value;
            self.idle = 0.0;
        }
    }

    pub fn target(&self) -> f32 {
        self.target
    }

    pub fn shown(&self) -> f32 {
        self.shown
    }

    /// Advances to time `now` (seconds, from any steady clock). `instant` jumps straight to the
    /// target (animations paused). Returns true while another frame is needed to finish the motion.
    pub fn step(&mut self, now: f64, instant: bool) -> bool {
        let elapsed = match self.last_time {
            Some(last) if now.is_finite() && now >= last => (now - last) as f32,
            _ => 0.0,
        };
        if now.is_finite() {
            self.last_time = Some(now);
        }
        self.idle += elapsed;
        // Easing is capped so one long gap between frames cannot overshoot or skip the motion.
        let dt = elapsed.min(0.25);
        let gap = self.target - self.shown;
        if instant || gap.abs() < 0.001 {
            self.shown = self.target;
            return false;
        }
        self.shown += gap * (1.0 - (-FOLLOW_RATE * dt).exp());
        true
    }

    /// True when the bar is waiting on something that reports no progress.
    pub fn stalled(&self) -> bool {
        self.idle >= STALL_SECONDS && self.target < 1.0
    }
}

/// Where the highlight is at time `t` seconds: 0.0 (left edge) to 1.0 (right edge).
pub fn sweep(t: f64) -> f32 {
    let phase = (t / SWEEP_SECONDS as f64).rem_euclid(1.0) as f32;
    // Ease in and out so the highlight does not look mechanical.
    phase * phase * (3.0 - 2.0 * phase)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_never_goes_backwards() {
        let mut bar = Smooth::default();
        bar.set_target(0.4);
        bar.set_target(0.2);
        bar.set_target(f32::NAN);
        assert_eq!(bar.target(), 0.4);
        bar.set_target(7.0);
        assert_eq!(bar.target(), 1.0);
        bar.reset();
        assert_eq!((bar.target(), bar.shown()), (0.0, 0.0));
    }

    #[test]
    fn shown_value_eases_to_the_target_and_stops() {
        let mut bar = Smooth::default();
        bar.set_target(0.5);
        let mut last = 0.0;
        let mut frames = 0;
        let mut now = 0.0;
        bar.step(now, false);
        while { now += 1.0 / 60.0; bar.step(now, false) } {
            assert!(bar.shown() > last && bar.shown() <= 0.5, "monotonic and never overshoots");
            last = bar.shown();
            frames += 1;
            assert!(frames < 600, "must settle");
        }
        assert_eq!(bar.shown(), 0.5);
        assert!(!bar.step(now + 1.0 / 60.0, false), "idle means no more frames requested");
    }

    #[test]
    fn paused_animation_jumps_to_the_target() {
        let mut bar = Smooth::default();
        bar.set_target(0.8);
        assert!(!bar.step(0.016, true));
        assert_eq!(bar.shown(), 0.8);
    }

    #[test]
    fn a_silent_installer_is_reported_as_stalled() {
        let mut bar = Smooth::default();
        bar.set_target(0.3);
        bar.step(0.0, false);
        // Sparse frames (as when egui only wakes every 250 ms) must still count real time.
        bar.step(1.0, false);
        assert!(!bar.stalled());
        bar.step(2.0, false);
        assert!(bar.stalled());
        bar.set_target(0.35);
        assert!(!bar.stalled());
        bar.set_target(1.0);
        bar.step(10.0, false);
        bar.step(20.0, false);
        assert!(!bar.stalled(), "a finished bar is never 'waiting'");
    }

    #[test]
    fn sweep_stays_on_the_bar_and_repeats() {
        for i in 0..400 {
            let s = sweep(i as f64 * 0.013);
            assert!((0.0..=1.0).contains(&s));
        }
        assert!((sweep(0.4) - sweep(0.4 + SWEEP_SECONDS as f64)).abs() < 1e-5);
    }
}
