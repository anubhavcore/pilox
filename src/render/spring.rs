//! Analytic damped harmonic oscillator (ARCHITECTURE §7).
//!
//! Each step solves the spring in closed form from the current `(value, velocity)`, so the motion
//! is exact for any `dt` and identical at every refresh rate. Pure math: no OS calls, no
//! allocation, safe to call from the tick.

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpringParams {
    pub stiffness: f32,
    pub damping: f32,
    pub mass: f32,
}

/// Growing shapes: slight overshoot (zeta ~0.73).
pub const EXPAND: SpringParams = SpringParams {
    stiffness: 320.0,
    damping: 26.0,
    mass: 1.0,
};
/// Shrinking shapes: no overshoot (zeta ~1.0).
pub const COLLAPSE: SpringParams = SpringParams {
    stiffness: 380.0,
    damping: 39.0,
    mass: 1.0,
};
/// Content opacity: fades slightly ahead of the shape.
pub const CONTENT: SpringParams = SpringParams {
    stiffness: 600.0,
    damping: 49.0,
    mass: 1.0,
};

/// Auto-hide reveal: critically damped (zeta 1.0), so the slide lands without an overshoot to
/// clamp; within 1 % of rest after ~277 ms (omega 24, (1 + wt) e^-wt = 0.01 at wt 6.64).
pub const REVEAL: SpringParams = SpringParams {
    stiffness: 576.0,
    damping: 48.0,
    mass: 1.0,
};

/// Tab indicator: snappy, small overshoot (zeta 0.80).
pub const MAGNET: SpringParams = SpringParams {
    stiffness: 500.0,
    damping: 36.0,
    mass: 1.0,
};

impl SpringParams {
    /// UI_SPEC §5: with the system "animation effects" setting off, every spring becomes
    /// critically damped with four times the stiffness (near-instant, no overshoot).
    pub fn reduced(self, reduce_motion: bool) -> SpringParams {
        if !reduce_motion {
            return self;
        }
        let k = self.stiffness * 4.0;
        SpringParams {
            stiffness: k,
            damping: 2.0 * (k * self.mass).sqrt(),
            mass: self.mass,
        }
    }
}

/// Rest threshold for geometry springs, in DIPs.
pub const REST_DIP: f32 = 0.05;
/// Rest threshold for opacity springs.
pub const REST_OPACITY: f32 = 0.002;
/// Velocity below which a spring may rest, in units per second.
const REST_VELOCITY: f32 = 0.5;
/// |zeta - 1| below this uses the critically damped solution.
const CRITICAL_BAND: f64 = 1e-4;

#[derive(Clone, Copy, Debug)]
pub struct Spring {
    pub value: f32,
    pub velocity: f32,
    pub target: f32,
    pub params: SpringParams,
    /// Displacement threshold of the rest rule; differs between DIP and opacity springs.
    pub rest_delta: f32,
}

impl Spring {
    /// A spring resting at `value`.
    pub const fn at_rest(value: f32, params: SpringParams, rest_delta: f32) -> Self {
        Self {
            value,
            velocity: 0.0,
            target: value,
            params,
            rest_delta,
        }
    }

    /// Retarget. `value` and `velocity` are left untouched: this is the velocity preservation
    /// that keeps an interrupted hover continuous (C1) instead of restarting from rest.
    pub fn set_target(&mut self, target: f32, params: SpringParams) {
        self.target = target;
        self.params = params;
    }

    pub fn is_at_rest(&self) -> bool {
        self.value == self.target && self.velocity == 0.0
    }

    /// Advance by `dt` seconds (caller clamps dt to 1/30). Returns true while still moving.
    pub fn step(&mut self, dt: f32) -> bool {
        if self.is_at_rest() {
            return false;
        }
        if dt > 0.0 && dt.is_finite() {
            let (y, v) = solve(
                f64::from(self.value - self.target),
                f64::from(self.velocity),
                self.params,
                f64::from(dt),
            );
            if y.is_finite() && v.is_finite() {
                self.value = self.target + y as f32;
                self.velocity = v as f32;
            } else {
                // Degenerate parameters must never leak NaN into visuals; land on the target.
                self.value = self.target;
                self.velocity = 0.0;
            }
        }
        let y = self.value - self.target;
        if y.abs() < self.rest_delta && self.velocity.abs() < REST_VELOCITY {
            self.value = self.target;
            self.velocity = 0.0;
            return false;
        }
        true
    }
}

/// Closed-form displacement and velocity after `t` seconds, starting from `(y0, v0)` relative
/// to the target. Computed in f64 so long chains of small steps do not drift.
fn solve(y0: f64, v0: f64, p: SpringParams, t: f64) -> (f64, f64) {
    let k = f64::from(p.stiffness);
    let c = f64::from(p.damping);
    let m = f64::from(p.mass);
    let w0 = (k / m).sqrt();
    let zeta = c / (2.0 * (k * m).sqrt());

    if (zeta - 1.0).abs() < CRITICAL_BAND {
        let e = (-w0 * t).exp();
        let b = v0 + w0 * y0;
        (e * (y0 + b * t), e * (v0 - w0 * b * t))
    } else if zeta < 1.0 {
        let a = zeta * w0;
        let wd = w0 * (1.0 - zeta * zeta).sqrt();
        let e = (-a * t).exp();
        let (s, co) = (wd * t).sin_cos();
        let y = e * (y0 * co + ((v0 + a * y0) / wd) * s);
        let v = e * (v0 * co - ((a * v0 + w0 * w0 * y0) / wd) * s);
        (y, v)
    } else {
        let s = w0 * (zeta * zeta - 1.0).sqrt();
        let r1 = -zeta * w0 + s;
        let r2 = -zeta * w0 - s;
        let c1 = (v0 - r2 * y0) / (r1 - r2);
        let c2 = y0 - c1;
        let e1 = (r1 * t).exp();
        let e2 = (r2 * t).exp();
        (c1 * e1 + c2 * e2, c1 * r1 * e1 + c2 * r2 * e2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UNDER: SpringParams = SpringParams {
        stiffness: 200.0,
        damping: 10.0,
        mass: 1.0,
    };
    // zeta = 20 / (2 * sqrt(100)) = 1 exactly.
    const CRITICAL: SpringParams = SpringParams {
        stiffness: 100.0,
        damping: 20.0,
        mass: 1.0,
    };
    const OVER: SpringParams = SpringParams {
        stiffness: 100.0,
        damping: 60.0,
        mass: 1.0,
    };

    fn run(mut s: Spring, dt: f32, seconds: f32) -> Spring {
        let steps = (seconds / dt).round() as usize;
        for _ in 0..steps {
            s.step(dt);
        }
        s
    }

    fn moving_from(start: f32, target: f32, p: SpringParams) -> Spring {
        let mut s = Spring::at_rest(start, p, REST_DIP);
        s.set_target(target, p);
        s
    }

    #[test]
    fn converges_in_all_three_regimes() {
        for p in [UNDER, CRITICAL, OVER, EXPAND, COLLAPSE, CONTENT, REVEAL] {
            let s = run(moving_from(0.0, 240.0, p), 1.0 / 144.0, 5.0);
            assert!(s.is_at_rest(), "{p:?} did not rest: {s:?}");
            assert_eq!(s.value, 240.0);
            assert_eq!(s.velocity, 0.0);
        }
    }

    #[test]
    fn frame_rate_independent() {
        for p in [UNDER, CRITICAL, OVER, EXPAND, COLLAPSE] {
            // Large rest threshold disabled so both runs are compared mid-motion too.
            let mut a = moving_from(0.0, 1.0, p);
            let mut b = moving_from(0.0, 1.0, p);
            a.rest_delta = 0.0;
            b.rest_delta = 0.0;
            for seconds in [0.1_f32, 0.25, 1.0] {
                let ra = run(a, 1.0 / 60.0, seconds);
                let rb = run(b, 1.0 / 120.0, seconds);
                assert!(
                    (ra.value - rb.value).abs() < 1e-3,
                    "{p:?} at {seconds}s: {} vs {}",
                    ra.value,
                    rb.value
                );
            }
            a = run(a, 1.0 / 60.0, 1.0);
            b = run(b, 1.0 / 120.0, 1.0);
            assert!((a.value - b.value).abs() < 1e-3);
        }
    }

    #[test]
    fn retarget_mid_flight_preserves_state() {
        let mut s = moving_from(200.0, 440.0, EXPAND);
        for _ in 0..10 {
            s.step(1.0 / 144.0);
        }
        let (v, x) = (s.velocity, s.value);
        assert!(v != 0.0);
        s.set_target(200.0, COLLAPSE);
        assert_eq!(s.velocity, v);
        assert_eq!(s.value, x);
        assert_eq!(s.target, 200.0);
        assert_eq!(s.params, COLLAPSE);
    }

    /// Seconds until a 0 -> 1 run stays within 1 % of the target.
    fn settle_1pct(p: SpringParams) -> f32 {
        let mut s = Spring::at_rest(0.0, p, REST_OPACITY);
        s.set_target(1.0, p);
        let dt = 1.0 / 240.0;
        let mut t = 0.0;
        while (s.value - 1.0).abs() > 0.01 {
            s.step(dt);
            t += dt;
        }
        t
    }

    #[test]
    fn reveal_settles_in_its_window() {
        // The tuck is a tween now (render::tuck); its reversal tests live there.
        let r = settle_1pct(REVEAL);
        assert!((0.26..=0.30).contains(&r), "reveal {r}");
    }

    #[test]
    fn zero_dt_is_a_noop() {
        let mut s = moving_from(0.0, 100.0, EXPAND);
        s.step(1.0 / 60.0);
        let before = s;
        assert!(s.step(0.0));
        assert_eq!(s.value, before.value);
        assert_eq!(s.velocity, before.velocity);
        assert!(s.value.is_finite() && s.velocity.is_finite());
        for p in [UNDER, CRITICAL, OVER] {
            let mut t = moving_from(5.0, 6.0, p);
            t.step(0.0);
            assert!(t.value.is_finite() && t.velocity.is_finite());
            assert_eq!(t.value, 5.0);
        }
    }

    #[test]
    fn critically_damped_never_crosses_target() {
        for p in [COLLAPSE, CONTENT, CRITICAL, REVEAL] {
            for (start, target) in [(440.0_f32, 200.0_f32), (36.0, 200.0), (1.0, 0.0)] {
                let mut s = moving_from(start, target, p);
                let sign = (start - target).signum();
                for _ in 0..2000 {
                    s.step(1.0 / 144.0);
                    assert!((s.value - target) * sign >= 0.0, "{p:?} crossed: {s:?}");
                }
            }
        }
    }

    #[test]
    fn spring_at_rest_reports_rest() {
        let mut s = Spring::at_rest(36.0, COLLAPSE, REST_DIP);
        assert!(s.is_at_rest());
        assert!(!s.step(1.0 / 144.0));
        assert_eq!(s.value, 36.0);
        s.set_target(36.0, EXPAND);
        assert!(!s.step(1.0 / 144.0));
    }

    #[test]
    fn reduced_motion_is_critically_damped_and_faster() {
        for p in [EXPAND, COLLAPSE, CONTENT, MAGNET] {
            assert_eq!(p.reduced(false), p);
            let r = p.reduced(true);
            assert_eq!(r.stiffness, p.stiffness * 4.0);
            let zeta = r.damping / (2.0 * (r.stiffness * r.mass).sqrt());
            assert!((zeta - 1.0).abs() < 1e-4);
            // Never overshoots, and rests sooner than the original.
            let mut a = moving_from(0.0, 100.0, p);
            let mut b = moving_from(0.0, 100.0, r);
            let (mut fa, mut fb) = (0, 0);
            while a.step(1.0 / 144.0) {
                fa += 1;
            }
            while b.step(1.0 / 144.0) {
                fb += 1;
                assert!(b.value <= 100.0);
            }
            assert!(fb < fa, "{p:?}: {fb} vs {fa}");
        }
    }

    #[test]
    fn magnet_overshoots_slightly() {
        let mut s = moving_from(0.0, 25.0, MAGNET);
        let mut peak: f32 = 0.0;
        while s.step(1.0 / 144.0) {
            peak = peak.max(s.value);
        }
        assert!(peak > 25.0 && peak < 25.0 * 1.05, "peak {peak}");
    }

    #[test]
    fn opacity_uses_finer_threshold() {
        let mut s = Spring::at_rest(0.0, CONTENT, REST_OPACITY);
        s.set_target(1.0, CONTENT);
        let mut frames = 0;
        while s.step(1.0 / 144.0) {
            frames += 1;
            assert!(frames < 1000);
        }
        assert_eq!(s.value, 1.0);
    }
}
