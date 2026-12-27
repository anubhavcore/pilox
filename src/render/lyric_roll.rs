//! The live lyric line's motion (Step 8b-anim), all of it run by DWM: a line change rolls the
//! old line up and out and the new one up and in, and a karaoke sweep lights the showing line
//! from left to right over its time. Every animation object is created once and restarted from
//! T0 on a lyric event (line change, play state, seek, alert or tuck); the tick only sizes and
//! centres the two slots, so nothing runs on the CPU between lines.

use std::time::Instant;

use windows::core::{Interface, Result, HSTRING};
use windows::Foundation::TimeSpan;
use windows::UI::Composition::{
    CompositionEasingFunction, Compositor, ContainerVisual, ScalarKeyFrameAnimation,
    Vector3KeyFrameAnimation,
};
use windows_numerics::{Vector2, Vector3};

use super::content::{TextItem, INK_PAD};
use super::text::styles;
use crate::modules::media::lrc::Sweep;

/// Opacity of a line's unlit glyphs; the lit copy on top is fully opaque.
const BASE_OPACITY: f32 = 0.45;

/// One roll: how far the lines travel, how much they shrink, and for how long.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct RollParams {
    /// Vertical travel, DIP: out goes up by this much, in comes from this far below.
    pub travel: f32,
    pub out_scale: f32,
    pub in_scale: f32,
    pub out_ms: u32,
    pub in_ms: u32,
}

/// The roll's parameters; Reduce Motion keeps only the crossfade (no travel, no scale). Pure.
pub fn roll_params(reduce_motion: bool) -> RollParams {
    if reduce_motion {
        RollParams {
            travel: 0.0,
            out_scale: 1.0,
            in_scale: 1.0,
            out_ms: 260,
            in_ms: 300,
        }
    } else {
        RollParams {
            travel: 10.0,
            out_scale: 0.97,
            in_scale: 0.98,
            out_ms: 260,
            in_ms: 300,
        }
    }
}

/// Which slot rolls out and which rolls in when a new line lands while `cur` shows. A first
/// engage (nothing showing) brings the line in where it is, with nothing going out. Pure.
pub fn roll_slots(showing: bool, cur: u8) -> (Option<u8>, u8) {
    if showing {
        (Some(cur), 1 - cur.min(1))
    } else {
        (None, cur.min(1))
    }
}

/// Right inset of a lit copy `text_px` wide (ink pad `pad_px` either side) at sweep `fraction`:
/// the clip edge runs from the first glyph to the last, not across the padding. Pure.
pub fn sweep_inset_px(fraction: f32, text_px: f32, pad_px: f32) -> f32 {
    pad_px + (1.0 - fraction.clamp(0.0, 1.0)) * text_px.max(0.0)
}

/// The fraction lit `elapsed_ms` into a sweep that started at `from` with `remaining_ms` to go.
/// Pure.
pub fn sweep_fraction_at(from: f32, remaining_ms: u32, elapsed_ms: u64) -> f32 {
    if remaining_ms == 0 {
        return 1.0;
    }
    let t = (elapsed_ms as f32 / remaining_ms as f32).min(1.0);
    from + (1.0 - from) * t
}

fn ms(v: u32) -> TimeSpan {
    TimeSpan {
        Duration: i64::from(v.max(1)) * 10_000,
    }
}

/// A running sweep: when it started, from where, over how long.
#[derive(Clone, Copy)]
struct Run {
    at: Instant,
    from: f32,
    remaining_ms: u32,
}

pub(super) struct LyricRoll {
    /// One wrapper per slot inside the pill's lyric clip; the roll animates these.
    wraps: [ContainerVisual; 2],
    pub(super) items: [TextItem; 2],
    out_y: ScalarKeyFrameAnimation,
    out_opacity: ScalarKeyFrameAnimation,
    out_scale: Vector3KeyFrameAnimation,
    in_y: ScalarKeyFrameAnimation,
    in_opacity: ScalarKeyFrameAnimation,
    in_scale: Vector3KeyFrameAnimation,
    sweep: ScalarKeyFrameAnimation,
    /// The line change waiting for the next `sync` (set by the shaping call, same message).
    pending: Option<(Option<u8>, u8)>,
    /// The slot whose sweep runs, if one does.
    run: Option<(u8, Run)>,
    /// The last roll's slots and parameters (`--demo` holds it mid-way for a screenshot).
    rolled: Option<(Option<u8>, u8, RollParams)>,
}

const OFFSET_Y: &str = "Offset.Y";
const OPACITY: &str = "Opacity";
const SCALE: &str = "Scale";
const RIGHT_INSET: &str = "RightInset";

impl LyricRoll {
    pub(super) fn new(
        c: &Compositor,
        clip: &ContainerVisual,
        brush: &windows::UI::Composition::CompositionColorBrush,
    ) -> Result<Self> {
        let wrap = || -> Result<ContainerVisual> {
            let w = c.CreateContainerVisual()?;
            w.SetOpacity(0.0)?;
            clip.Children()?.InsertAtTop(&w)?;
            Ok(w)
        };
        let wraps = [wrap()?, wrap()?];
        let item = |w: &ContainerVisual| -> Result<TextItem> {
            let mut t = TextItem::new(c, w, brush, styles::LYRIC)?;
            t.visual().SetOpacity(BASE_OPACITY)?;
            t.add_lit(c, w)?;
            Ok(t)
        };
        let items = [item(&wraps[0])?, item(&wraps[1])?];
        let ease: CompositionEasingFunction = c
            .CreateCubicBezierEasingFunction(Vector2::new(0.2, 0.8), Vector2::new(0.2, 1.0))?
            .cast()?;
        let linear: CompositionEasingFunction = c.CreateLinearEasingFunction()?.cast()?;
        let starting = HSTRING::from("this.StartingValue");
        // Travel and scale come in as parameters ("d" pixels, "k" scale), set per roll, so a
        // DPI or Reduce Motion change never re-inserts key frames.
        let scalar = |k0: &str, k1: &str, e: &CompositionEasingFunction| -> Result<_> {
            let a = c.CreateScalarKeyFrameAnimation()?;
            a.InsertExpressionKeyFrame(0.0, &HSTRING::from(k0))?;
            a.InsertExpressionKeyFrameWithEasingFunction(1.0, &HSTRING::from(k1), e)?;
            a.SetScalarParameter(&HSTRING::from("d"), 0.0)?;
            Ok(a)
        };
        let vector = |k0: &str, k1: &str| -> Result<Vector3KeyFrameAnimation> {
            let a = c.CreateVector3KeyFrameAnimation()?;
            a.InsertExpressionKeyFrame(0.0, &HSTRING::from(k0))?;
            a.InsertExpressionKeyFrameWithEasingFunction(1.0, &HSTRING::from(k1), &ease)?;
            a.SetScalarParameter(&HSTRING::from("k"), 1.0)?;
            Ok(a)
        };
        let out_y = scalar("this.StartingValue", "-d", &ease)?;
        let out_opacity = scalar("this.StartingValue", "0", &ease)?;
        let out_scale = vector("this.StartingValue", "Vector3(k, k, 1)")?;
        let in_y = scalar("d", "0", &ease)?;
        let in_opacity = scalar("0", "1", &ease)?;
        let in_scale = vector("Vector3(k, k, 1)", "Vector3(1, 1, 1)")?;
        let sweep = c.CreateScalarKeyFrameAnimation()?;
        sweep.InsertExpressionKeyFrame(0.0, &starting)?;
        sweep.InsertExpressionKeyFrameWithEasingFunction(1.0, &HSTRING::from("e"), &linear)?;
        sweep.SetScalarParameter(&HSTRING::from("e"), 0.0)?;
        Ok(Self {
            wraps,
            items,
            out_y,
            out_opacity,
            out_scale,
            in_y,
            in_opacity,
            in_scale,
            sweep,
            pending: None,
            run: None,
            rolled: None,
        })
    }

    /// A new line was shaped into slot `inc` (`out` was showing). Started by the next `sync`.
    pub(super) fn line_changed(&mut self, out: Option<u8>, inc: u8) {
        self.pending = Some((out, inc));
    }

    /// Tick path: each wrapper covers the clip (`w` × `h` px) and scales about its centre;
    /// the line is centred in it. Animations own the wrappers' offset, opacity and scale.
    pub(super) fn layout(&self, w: f32, h: f32, mid: f32, s: f32) -> Result<()> {
        for (wrap, item) in self.wraps.iter().zip(&self.items) {
            wrap.SetSize(Vector2::new(w, h))?;
            wrap.SetCenterPoint(Vector3 {
                X: w * 0.5,
                Y: h * 0.5,
                Z: 0.0,
            })?;
            item.center_px(w * 0.5, mid, s)?;
        }
        Ok(())
    }

    /// Brings the motion in line with the pill. `active`: the line is on screen (engaged, pill
    /// compact or peek, not tucked, no alert over it). `sweep`: where the showing line's sweep
    /// stands, when known. Never from the tick.
    pub(super) fn sync(
        &mut self,
        active: bool,
        cur: u8,
        sweep: Option<Sweep>,
        reduce_motion: bool,
        s: f32,
    ) -> Result<()> {
        let cur = usize::from(cur.min(1));
        if !active {
            // Nothing moves off screen: the showing line rests (its clip fades with the
            // engage and alert springs), the other is gone, the sweep freezes where it is.
            self.pending = None;
            self.freeze(sweep.map(|w| w.fraction), s)?;
            for (i, wrap) in self.wraps.iter().enumerate() {
                for p in [OFFSET_Y, OPACITY, SCALE] {
                    wrap.StopAnimation(&HSTRING::from(p))?;
                }
                rest(wrap, if i == cur { 1.0 } else { 0.0 })?;
            }
            return Ok(());
        }
        if let Some((out, inc)) = self.pending.take() {
            self.roll(out, inc, reduce_motion, s)?;
        }
        match sweep {
            Some(w) if !reduce_motion && w.remaining_ms > 0 => self.start_sweep(cur, w, s),
            _ => {
                // Reduce Motion, or the line's time is up: fully lit, no animation.
                self.stop_sweep()?;
                self.set_inset(cur, 0.0)
            }
        }
    }

    fn roll(&mut self, out: Option<u8>, inc: u8, reduce_motion: bool, s: f32) -> Result<()> {
        let p = roll_params(reduce_motion);
        self.rolled = Some((out, inc, p));
        let d = HSTRING::from("d");
        let k = HSTRING::from("k");
        if let Some(o) = out {
            let o = usize::from(o.min(1));
            if self.run.is_some_and(|(i, _)| usize::from(i) == o) {
                self.stop_sweep()?;
            }
            // The outgoing line leaves fully lit.
            self.set_inset(o, 0.0)?;
            let wrap = &self.wraps[o];
            self.out_y.SetScalarParameter(&d, p.travel * s)?;
            self.out_scale.SetScalarParameter(&k, p.out_scale)?;
            for a in [&self.out_y, &self.out_opacity] {
                a.SetDuration(ms(p.out_ms))?;
            }
            self.out_scale.SetDuration(ms(p.out_ms))?;
            wrap.StartAnimation(&HSTRING::from(OFFSET_Y), &self.out_y)?;
            wrap.StartAnimation(&HSTRING::from(OPACITY), &self.out_opacity)?;
            wrap.StartAnimation(&HSTRING::from(SCALE), &self.out_scale)?;
        }
        let i = usize::from(inc.min(1));
        if self.run.is_some_and(|(r, _)| usize::from(r) == i) {
            self.stop_sweep()?;
        }
        let wrap = &self.wraps[i];
        self.in_y.SetScalarParameter(&d, p.travel * s)?;
        self.in_scale.SetScalarParameter(&k, p.in_scale)?;
        for a in [&self.in_y, &self.in_opacity] {
            a.SetDuration(ms(p.in_ms))?;
        }
        self.in_scale.SetDuration(ms(p.in_ms))?;
        wrap.StartAnimation(&HSTRING::from(OFFSET_Y), &self.in_y)?;
        wrap.StartAnimation(&HSTRING::from(OPACITY), &self.in_opacity)?;
        wrap.StartAnimation(&HSTRING::from(SCALE), &self.in_scale)
    }

    /// `--demo --scenario lyrics`: holds the last roll `at_ms` into it, both lines on screen,
    /// for a screenshot (`Some`), or lets it run to its end (`None`). An ended roll has no
    /// animation left to hold.
    pub(super) fn demo_hold(&self, at_ms: Option<u32>) -> Result<()> {
        let Some((out, inc, p)) = self.rolled else {
            return Ok(());
        };
        let slots = [(out, p.out_ms), (Some(inc), p.in_ms)];
        for (slot, dur) in slots {
            let Some(i) = slot else { continue };
            let wrap = &self.wraps[usize::from(i.min(1))];
            for prop in [OFFSET_Y, OPACITY, SCALE] {
                let Ok(ctl) = wrap.TryGetAnimationController(&HSTRING::from(prop)) else {
                    continue;
                };
                if let Some(at) = at_ms {
                    ctl.Pause()?;
                    ctl.SetProgress((at as f32 / dur as f32).min(1.0))?;
                } else {
                    ctl.Resume()?;
                }
            }
        }
        Ok(())
    }

    fn pad(&self, s: f32) -> f32 {
        INK_PAD * s
    }

    fn text_px(&self, i: usize, s: f32) -> f32 {
        self.items[i].width() * s
    }

    fn set_inset(&self, i: usize, px: f32) -> Result<()> {
        if let Some(l) = self.items[i].lit() {
            l.clip.SetRightInset(px)?;
        }
        Ok(())
    }

    /// Lights slot `i` from `w.fraction` to the last glyph over `w.remaining_ms`, linearly.
    fn start_sweep(&mut self, i: usize, w: Sweep, s: f32) -> Result<()> {
        self.stop_sweep()?;
        let pad = self.pad(s);
        let Some(l) = self.items[i].lit() else {
            return Ok(());
        };
        l.clip
            .SetRightInset(sweep_inset_px(w.fraction, self.text_px(i, s), pad))?;
        self.sweep.SetScalarParameter(&HSTRING::from("e"), pad)?;
        self.sweep.SetDuration(ms(w.remaining_ms))?;
        l.clip
            .StartAnimation(&HSTRING::from(RIGHT_INSET), &self.sweep)?;
        self.run = Some((
            i as u8,
            Run {
                at: Instant::now(),
                from: w.fraction,
                remaining_ms: w.remaining_ms,
            },
        ));
        Ok(())
    }

    fn stop_sweep(&mut self) -> Result<()> {
        if let Some((i, _)) = self.run.take() {
            if let Some(l) = self.items[usize::from(i)].lit() {
                l.clip.StopAnimation(&HSTRING::from(RIGHT_INSET))?;
            }
        }
        Ok(())
    }

    /// Stops a running sweep and holds its clip at `fraction` (the paused position) or, when
    /// that is unknown, where the sweep has got to by now. Never snaps to unlit or fully lit.
    fn freeze(&mut self, fraction: Option<f32>, s: f32) -> Result<()> {
        let Some((i, run)) = self.run else {
            return Ok(());
        };
        let f = fraction.unwrap_or_else(|| {
            let elapsed = u64::try_from(run.at.elapsed().as_millis()).unwrap_or(u64::MAX);
            sweep_fraction_at(run.from, run.remaining_ms, elapsed)
        });
        self.stop_sweep()?;
        let i = usize::from(i);
        self.set_inset(i, sweep_inset_px(f, self.text_px(i, s), self.pad(s)))
    }
}

/// A wrapper at rest: in place, full size, at `opacity`.
fn rest(wrap: &ContainerVisual, opacity: f32) -> Result<()> {
    wrap.SetOffset(Vector3::default())?;
    wrap.SetScale(Vector3 {
        X: 1.0,
        Y: 1.0,
        Z: 1.0,
    })?;
    wrap.SetOpacity(opacity)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slots_ping_pong_on_consecutive_lines() {
        assert_eq!(
            roll_slots(false, 0),
            (None, 0),
            "first engage: incoming only"
        );
        assert_eq!(roll_slots(true, 0), (Some(0), 1));
        assert_eq!(roll_slots(true, 1), (Some(1), 0));
        // Three lines in a row alternate.
        let mut cur = 0;
        let mut ins = Vec::new();
        for showing in [false, true, true, true] {
            let (_, i) = roll_slots(showing, cur);
            ins.push(i);
            cur = i;
        }
        assert_eq!(ins, [0, 1, 0, 1]);
    }

    #[test]
    fn reduce_motion_rolls_by_fading_only() {
        let r = roll_params(true);
        assert_eq!((r.travel, r.out_scale, r.in_scale), (0.0, 1.0, 1.0));
        let n = roll_params(false);
        assert_eq!((n.travel, n.out_scale, n.in_scale), (10.0, 0.97, 0.98));
        assert_eq!((n.out_ms, n.in_ms), (260, 300));
    }

    #[test]
    fn sweep_clip_runs_from_first_glyph_to_last() {
        // 200 px of text, 3 px pads: unlit hides the text exactly, fully lit leaves the pad.
        assert_eq!(sweep_inset_px(0.0, 200.0, 3.0), 203.0);
        assert_eq!(sweep_inset_px(0.5, 200.0, 3.0), 103.0);
        assert_eq!(sweep_inset_px(1.0, 200.0, 3.0), 3.0);
        assert_eq!(sweep_inset_px(2.0, 200.0, 3.0), 3.0, "clamped");
    }

    #[test]
    fn paused_sweep_freezes_where_it_got_to() {
        // From 20 %, 1 s of 2 s gone: 60 %, and its inset in pixels.
        let f = sweep_fraction_at(0.2, 2000, 1000);
        assert!((f - 0.6).abs() < 1e-6);
        assert!((sweep_inset_px(f, 100.0, 2.0) - 42.0).abs() < 1e-4);
        assert_eq!(
            sweep_fraction_at(0.2, 2000, 9000),
            1.0,
            "past the end: fully lit"
        );
        assert_eq!(sweep_fraction_at(0.5, 0, 0), 1.0);
    }
}
