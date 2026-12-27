//! Auto-hide motion (Step 7e-tuck): the root's slide (`x`, 0 revealed, 1 tucked) and its
//! opacity. The tuck is a timed smoothstep tween: a critically damped spring from rest peaks in
//! velocity after ~36 ms, so it "wiped" the pill out in a handful of frames. The reveal stays on
//! the REVEAL spring. Pure math, `Copy`, no allocation: stepped from the tick.

use super::shape::smoothstep;
use super::spring::{Spring, SpringParams, REST_OPACITY, REVEAL};

/// Full tuck (x 0 -> 1), seconds.
pub const TUCK_S: f32 = 0.32;
/// A tuck that starts part-way up runs for at least this share of `TUCK_S`, so the remaining
/// travel never becomes a snap.
const MIN_SHARE: f32 = 0.35;
/// Below this tuck the root is fully opaque on a plain reveal: the fade-in completes slightly
/// ahead of the slide.
const FADE_LEAD: f32 = 0.15;
/// Reversal positions below this need no held opacity (the pill is effectively still opaque).
const HOLD_MIN_X: f32 = 1e-4;

/// Root opacity of a plain reveal at tuck `x`: eased (smoothstep), 1 up to `FADE_LEAD`, exactly
/// 0 at 1, zero slope at both ends. Pure.
pub fn tuck_opacity(x: f32) -> f32 {
    1.0 - smoothstep(FADE_LEAD, 1.0, x)
}

/// Tuck position on the tween: `x0 + (1 - x0) * s(p)`, s = 3p^2 - 2p^3. Pure.
pub fn tween_x(x0: f32, p: f32) -> f32 {
    let p = p.clamp(0.0, 1.0);
    x0 + (1.0 - x0) * p * p * (3.0 - 2.0 * p)
}

/// Root opacity on the tween: `o0 * (1 - p^2)`, exactly 0 at p = 1. Pure.
pub fn tween_alpha(o0: f32, p: f32) -> f32 {
    let p = p.clamp(0.0, 1.0);
    o0 * (1.0 - p * p)
}

/// Root opacity while revealing after a reversal held at (`x_rev`, `o_rev`): rises linearly in
/// travel from `o_rev` to 1 at x = 0 and holds while the reveal spring is still carried upwards
/// past `x_rev`, so it never dips and never jumps. Pure.
pub fn held_alpha(x: f32, x_rev: f32, o_rev: f32) -> f32 {
    let travelled = (1.0 - x / x_rev).clamp(0.0, 1.0);
    (o_rev + (1.0 - o_rev) * travelled).clamp(0.0, 1.0)
}

#[derive(Clone, Copy, Debug)]
struct Tween {
    x0: f32,
    o0: f32,
    elapsed: f32,
    duration: f32,
}

impl Tween {
    fn p(&self) -> f32 {
        (self.elapsed / self.duration).clamp(0.0, 1.0)
    }

    fn x(&self) -> f32 {
        tween_x(self.x0, self.p())
    }

    fn alpha(&self) -> f32 {
        tween_alpha(self.o0, self.p())
    }

    /// dx/dt of the curve, per second.
    fn velocity(&self) -> f32 {
        let p = self.p();
        (1.0 - self.x0) * 6.0 * p * (1.0 - p) / self.duration
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Tuck {
    /// Revealing and at rest: the slide. While tucking it is unused until a reversal.
    spring: Spring,
    /// Some while a tuck is in flight.
    tween: Option<Tween>,
    /// (x_rev, o_rev) of a tuck reversed mid-flight; cleared when the reveal settles.
    held: Option<(f32, f32)>,
    tucked: bool,
    /// `--tuck-freeze` (demo screenshots only): the tween stops at this progress.
    freeze: Option<f32>,
}

impl Tuck {
    pub const fn rest(tucked: bool) -> Self {
        let x = if tucked { 1.0 } else { 0.0 };
        Self {
            spring: Spring::at_rest(x, REVEAL, REST_OPACITY),
            tween: None,
            held: None,
            tucked,
            freeze: None,
        }
    }

    /// Jumps to rest (start-up, motion off); keeps the demo freeze.
    pub fn snap(&mut self, tucked: bool) {
        let freeze = self.freeze;
        *self = Self::rest(tucked);
        self.freeze = freeze;
    }

    pub fn set_freeze(&mut self, p: Option<f32>) {
        self.freeze = p.filter(|p| p.is_finite()).map(|p| p.clamp(0.0, 1.0));
    }

    /// Starts a tuck from wherever the island is, or reverses into the reveal spring with the
    /// curve's position and velocity. `reveal` is REVEAL (possibly reduced); `reduce_motion`
    /// halves the tween. Returns false when the direction did not change.
    pub fn set(&mut self, tucked: bool, reveal: SpringParams, reduce_motion: bool) -> bool {
        if tucked == self.tucked {
            return false;
        }
        let (x, alpha) = (self.x(), self.alpha());
        self.tucked = tucked;
        if tucked {
            let base = if reduce_motion { TUCK_S * 0.5 } else { TUCK_S };
            self.tween = Some(Tween {
                x0: x,
                o0: alpha,
                elapsed: 0.0,
                duration: base * (1.0 - x).max(MIN_SHARE),
            });
            self.held = None;
        } else {
            let v = match self.tween.take() {
                Some(t) => {
                    // A reversal mid-flight holds the opacity it had reached.
                    self.held = (x > HOLD_MIN_X).then_some((x, alpha));
                    t.velocity()
                }
                None => self.spring.velocity,
            };
            self.spring = Spring {
                value: x,
                velocity: v,
                target: 0.0,
                params: reveal,
                rest_delta: REST_OPACITY,
            };
        }
        true
    }

    /// Advances by `dt` seconds; true while moving.
    pub fn step(&mut self, dt: f32) -> bool {
        if let Some(t) = self.tween.as_mut() {
            if dt > 0.0 && dt.is_finite() {
                t.elapsed += dt;
            }
            if let Some(f) = self.freeze {
                if t.p() >= f {
                    t.elapsed = f * t.duration;
                    return false;
                }
            }
            if t.elapsed < t.duration {
                return true;
            }
            self.tween = None;
            self.spring = Spring::at_rest(1.0, REVEAL, REST_OPACITY);
            return false;
        }
        let moving = self.spring.step(dt);
        if !moving {
            self.held = None;
        }
        moving
    }

    /// 0 revealed, 1 tucked.
    pub fn x(&self) -> f32 {
        match self.tween {
            Some(t) => t.x(),
            None => self.spring.value.clamp(0.0, 1.0),
        }
    }

    /// The root opacity.
    pub fn alpha(&self) -> f32 {
        if let Some(t) = self.tween {
            return t.alpha();
        }
        let x = self.x();
        match self.held {
            Some((x_rev, o_rev)) => held_alpha(x, x_rev, o_rev),
            None => tuck_opacity(x),
        }
    }

    /// Tucked and the slide has finished.
    pub fn settled(&self) -> bool {
        self.tucked && self.tween.is_none() && self.spring.is_at_rest()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: f32 = 0.001;

    fn tucking() -> Tuck {
        let mut t = Tuck::rest(false);
        assert!(t.set(true, REVEAL, false));
        t
    }

    #[test]
    fn five_sample_points() {
        let want = [
            (0.0, 0.0, 1.0),
            (0.25, 0.15625, 0.9375),
            (0.5, 0.5, 0.75),
            (0.75, 0.84375, 0.4375),
            (1.0, 1.0, 0.0),
        ];
        for (p, x, o) in want {
            assert!((tween_x(0.0, p) - x).abs() < 1e-4, "x at {p}");
            assert!((tween_alpha(1.0, p) - o).abs() < 1e-4, "alpha at {p}");
            let mut t = tucking();
            t.step(p * TUCK_S);
            assert!((t.x() - x).abs() < 1e-4, "stepped x at {p}: {}", t.x());
            assert!((t.alpha() - o).abs() < 1e-4, "stepped alpha at {p}");
        }
    }

    #[test]
    fn opacity_curves_are_monotonic_and_end_exactly() {
        assert_eq!(tuck_opacity(FADE_LEAD), 1.0);
        assert_eq!(tuck_opacity(0.0), 1.0);
        assert_eq!(tuck_opacity(1.0), 0.0);
        assert_eq!(tween_alpha(1.0, 1.0), 0.0);
        let (mut a, mut b) = (1.0, 1.0);
        for i in 0..=100 {
            let x = i as f32 / 100.0;
            let (oa, ob) = (tuck_opacity(x), tween_alpha(1.0, x));
            assert!(oa <= a + 1e-6 && ob <= b + 1e-6);
            (a, b) = (oa, ob);
        }
    }

    /// Steps a tuck to `p`, reverses, and checks the handover and the whole reveal.
    fn reverse_at(p: f32) {
        let mut t = tucking();
        let steps = (p * TUCK_S / MS).round() as usize;
        for _ in 0..steps {
            t.step(MS);
        }
        let (x, o) = (t.x(), t.alpha());
        let v = t.tween.map(|w| w.velocity()).unwrap_or(0.0);
        assert!(v > 0.0);
        assert!(t.set(false, REVEAL, false));
        assert_eq!((t.x(), t.alpha()), (x, o), "handover moved at p {p}");
        assert_eq!(t.spring.velocity, v, "velocity handed over at p {p}");
        t.step(MS);
        assert!((t.x() - x).abs() < 0.01 && (t.alpha() - o).abs() < 0.01);
        // Still carried upwards for a moment: same sign, nearly the same speed.
        assert!(t.spring.velocity > 0.0 && (t.spring.velocity - v).abs() < 0.05 * v + 0.5);
        let mut last = t.alpha();
        let mut frames = 0;
        while t.step(MS) {
            let a = t.alpha();
            assert!(a + 1e-6 >= last, "opacity dipped at p {p}: {last} -> {a}");
            assert!((0.0..=1.0).contains(&t.x()));
            last = a;
            frames += 1;
            assert!(frames < 5000);
        }
        assert_eq!(t.x(), 0.0);
        assert_eq!(t.alpha(), 1.0);
        assert!(t.held.is_none() && !t.settled());
    }

    #[test]
    fn reversal_mid_tuck_is_continuous() {
        reverse_at(0.5);
        reverse_at(0.75);
        reverse_at(0.05);
    }

    #[test]
    fn plain_reveal_matches_the_eased_mapping() {
        let mut t = Tuck::rest(true);
        assert!(t.set(false, REVEAL, false));
        while t.step(1.0 / 144.0) {
            assert_eq!(t.alpha(), tuck_opacity(t.x()));
        }
        assert_eq!((t.x(), t.alpha()), (0.0, 1.0));
    }

    #[test]
    fn tuck_started_mid_reveal_starts_where_it_is() {
        let mut t = Tuck::rest(true);
        t.set(false, REVEAL, false);
        for _ in 0..12 {
            t.step(1.0 / 144.0);
        }
        let (x, o) = (t.x(), t.alpha());
        assert!(x > 0.05 && x < 0.95 && o > 0.0 && o < 1.0);
        assert!(t.set(true, REVEAL, false));
        assert_eq!((t.x(), t.alpha()), (x, o));
        t.step(MS);
        assert!(t.x() >= x && (t.x() - x).abs() < 0.01 && (t.alpha() - o).abs() < 0.01);
        while t.step(1.0 / 144.0) {}
        assert!(t.settled());
        assert_eq!((t.x(), t.alpha()), (1.0, 0.0));
    }

    #[test]
    fn settles_after_the_duration_plus_one_frame() {
        let mut t = tucking();
        let dt = 1.0 / 60.0;
        let mut elapsed = 0.0;
        while t.step(dt) {
            elapsed += dt;
            assert!(!t.settled());
        }
        assert!(elapsed <= TUCK_S + dt, "{elapsed}");
        assert!(t.settled());
        assert!(!t.step(dt), "nothing animates once tucked");
        assert_eq!((t.x(), t.alpha()), (1.0, 0.0));
        // Repeating the direction is a no-op; snaps rest at once.
        assert!(!t.set(true, REVEAL, false));
        t.snap(false);
        assert!(!t.step(dt) && t.x() == 0.0 && t.alpha() == 1.0);
        t.snap(true);
        assert!(t.settled());
    }

    #[test]
    fn reduced_motion_halves_the_tuck() {
        let mut t = Tuck::rest(false);
        t.set(true, REVEAL.reduced(true), true);
        t.step(TUCK_S * 0.5);
        assert!(t.settled());
    }

    #[test]
    fn freeze_parks_mid_tuck() {
        let mut t = Tuck::rest(false);
        t.set_freeze(Some(0.5));
        t.set(true, REVEAL, false);
        while t.step(1.0 / 60.0) {}
        assert!((t.x() - 0.5).abs() < 1e-4 && (t.alpha() - 0.75).abs() < 1e-4);
        assert!(!t.settled());
    }
}
