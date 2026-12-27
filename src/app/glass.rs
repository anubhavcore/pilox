//! The real Liquid Glass's wiring (ARCHITECTURE §8.1): when the lens runs (`platform/lens.rs`),
//! what it is told, and the swap between it and the plain material. T0 only stores a few numbers
//! per frame; the capture and the shader live on the lens's own thread.

use crate::intent::IslandState;
use crate::log;
use crate::modules::game::classify::Fullscreen;
use crate::platform::lens::{self, Lens, LensEvent, Look, Place};
use crate::platform::mirror::{self, CachedItem, CaptureItem};
use crate::platform::window;
use crate::render::compositor::tuck_offset;
use crate::render::island::Frame;
use crate::render::shape::Mode;
use crate::render::theme::{Recipe, Theme, THEMES};

use crate::worker::Job;

use super::App;

/// The lens outlives a tucked island this long, so a quick look again finds it running.
pub(super) const TIMER_LENS: usize = 44;
const LENS_GRACE_MS: u32 = 2500;
/// A lens that failed is tried again after this long at the earliest.
const LENS_RETRY_MS: u64 = 10_000;

/// The flat glass's blur as a share of the theme's: the lens shows the desktop itself, so a
/// little frost is enough to read on.
const FROST: f32 = 0.15;
/// How much thicker the tint gets over a white desktop, up to this alpha.
const TINT_MORE: f32 = 0.42;
const TINT_MAX: f32 = 0.84;
/// Superellipse power of the card's squircle corners, and of a circle.
const SQUIRCLE: f32 = 2.5;
const CIRCLE: f32 = 2.0;
/// The Settings window: DWM's corner radius, its frost (blur, DIP) and its tint over a dark and
/// over a white desktop.
const WINDOW_CORNER: f32 = 8.0;
const WINDOW_FROST: f32 = 7.0;
const WINDOW_TINT: [f32; 2] = [0.46, 0.80];
/// The dock's frost (blur, DIP).
const DOCK_FROST: f32 = 4.0;
/// Capture items kept, one per monitor.
const MAX_ITEMS: usize = 4;

pub(super) struct LensState {
    lens: Lens,
    /// The glass is on screen (its first frame came).
    ready: bool,
    layout: crate::platform::monitor::Layout,
    /// Two monitors of one size give the same layout.
    monitor: isize,
}

/// The shader's numbers for a theme on a body. The pastel themes tint light, so over white they
/// thicken towards their own dark shade, never towards more white. Pure.
pub fn look(t: &Theme, f: &Frame, pointer: Option<(f32, f32)>) -> Look {
    let light = u32::from(t.tint.r) + u32::from(t.tint.g) + u32::from(t.tint.b) > 384;
    let c = if light { t.fallback } else { t.tint };
    let a = f32::from(t.tint.a) / 255.0;
    // A pale tint at a low alpha becomes its dark shade at a comparable strength.
    let a = if light { a.max(0.22) } else { a };
    let unit = |v: u8| f32::from(v) / 255.0;
    Look {
        x: f.x0,
        y: f.y0,
        w: f.w,
        h: f.h,
        top: f.corners.top,
        bottom: f.corners.bottom_radius(),
        ear: match f.mode {
            Mode::Notch => f.ear,
            Mode::Floating => -1.0,
        },
        power: if f.corners.squircle { SQUIRCLE } else { CIRCLE },
        scale: f.scale,
        tint: [unit(c.r), unit(c.g), unit(c.b)],
        alpha: [a, (a + TINT_MORE).min(TINT_MAX).max(a)],
        saturation: t.saturation.min(1.35),
        gain: 1.04,
        sigma: t.blur * FROST * f.scale,
        softness: 1.0,
        sheen: t.highlight * 0.35,
        rim: 0.80,
        pointer: pointer.map_or([f.x0 + f.w * 0.5, f.y0], |p| [p.0, p.1]),
        glow: if pointer.is_some() { 1.0 } else { 0.0 },
        slide: tuck_offset(f),
    }
}

/// The Settings window's glass: one big slab with text all over it, so it is frosted more and
/// tinted more than the island. Pure.
fn window_look(t: &Theme, (w, h): (f32, f32), scale: f32) -> Look {
    let light = u32::from(t.tint.r) + u32::from(t.tint.g) + u32::from(t.tint.b) > 384;
    let c = if light { t.fallback } else { t.tint };
    let unit = |v: u8| f32::from(v) / 255.0;
    let r = WINDOW_CORNER * scale;
    Look {
        w,
        h,
        top: r,
        bottom: r,
        ear: -1.0,
        power: CIRCLE,
        scale,
        tint: [unit(c.r), unit(c.g), unit(c.b)],
        alpha: WINDOW_TINT,
        saturation: t.saturation.min(1.35),
        gain: 1.0,
        sigma: WINDOW_FROST * scale,
        softness: 1.0,
        sheen: t.highlight * 0.25,
        rim: 0.70,
        pointer: [w * 0.5, 0.0],
        ..Default::default()
    }
}

/// The Settings window's own lens (it lives with the window, app/settings_win.rs).
pub(super) struct WindowLens {
    lens: Lens,
    monitor: isize,
    /// `--lens-still`: the kept frame is taken, captures may see the window.
    still: bool,
}

/// The dock's glass: the island's tint with a little more frost, since icons and small text
/// stand on it. `body`: window px. Pure.
fn dock_look(t: &Theme, body: [i32; 4], scale: f32, pointer: Option<(f32, f32)>) -> Look {
    let light = u32::from(t.tint.r) + u32::from(t.tint.g) + u32::from(t.tint.b) > 384;
    let c = if light { t.fallback } else { t.tint };
    let a = f32::from(t.tint.a) / 255.0;
    let a = if light { a.max(0.22) } else { a };
    let unit = |v: u8| f32::from(v) / 255.0;
    let [l, top, r, b] = body.map(|v| v as f32);
    let radius = crate::render::taskbar_view::RADIUS * scale;
    Look {
        x: l,
        y: top,
        w: r - l,
        h: b - top,
        top: radius,
        bottom: radius,
        ear: -1.0,
        power: CIRCLE,
        scale,
        tint: [unit(c.r), unit(c.g), unit(c.b)],
        alpha: [a, (a + TINT_MORE).min(TINT_MAX).max(a)],
        saturation: t.saturation.min(1.35),
        gain: 1.04,
        sigma: DOCK_FROST * scale,
        softness: 1.0,
        sheen: t.highlight * 0.35,
        rim: 0.80,
        pointer: pointer.map_or([(l + r) * 0.5, top], |p| [p.0, p.1]),
        glow: if pointer.is_some() { 1.0 } else { 0.0 },
        ..Default::default()
    }
}

/// The dock's own lens (it lives with the dock, app/taskbar.rs).
pub(super) struct DockLens {
    lens: Lens,
    monitor: isize,
    /// The window's rectangle it was made for.
    at: [i32; 4],
    /// `--lens-still`: the kept frame is taken, captures may see the window.
    still: bool,
}

impl App {
    /// Starts or stops the dock's lens to match it. Never from the tick.
    fn dock_lens_sync(&mut self) {
        let Some(d) = &self.dock else {
            return;
        };
        let wanted = self.lens_allowed() && d.shows() && !d.hide.dark && d.at[2] > 0;
        let monitor = crate::platform::wgc::monitor_of(d.window.hwnd().0 as isize).map(|m| m.0);
        let same = |l: &DockLens| Some(l.monitor) == monitor && l.at == d.at;
        if d.lens.as_ref().is_some_and(|l| !wanted || !same(l)) {
            self.dock_lens_stop();
        }
        if !wanted || self.dock.as_ref().is_none_or(|d| d.lens.is_some()) {
            return;
        }
        let now = self.now_ms();
        if self.lens_failed.is_some_and(|t| now < t + LENS_RETRY_MS) {
            return;
        }
        let Some((m, r)) = monitor.and_then(mirror::monitor_rect) else {
            return;
        };
        let Some(item) = self.lens_item(m) else {
            self.lens_failed = Some(now);
            return;
        };
        self.lens_id = self.lens_id.wrapping_add(1);
        let (id, still, theme) = (self.lens_id, self.opts.lens_still, self.theme);
        let Some(d) = &mut self.dock else {
            return;
        };
        let place = Place {
            item,
            at: (d.at[0] - r.left, d.at[1] - r.top),
            size: (d.at[2] as u32, d.at[3] as u32),
        };
        match Lens::start(
            id,
            place,
            &dock_look(&THEMES[theme], d.body, d.scale, None),
            still,
        ) {
            Ok(lens) => {
                d.lens = Some(DockLens {
                    lens,
                    monitor: m,
                    at: d.at,
                    still: false,
                });
                self.apply_capture_exclusion();
            }
            Err(e) => {
                self.lens_failed = Some(now);
                log!("lens: dock not started {:?}", e.code());
            }
        }
    }

    /// The plain material comes back and the thread goes.
    pub(super) fn dock_lens_stop(&mut self) {
        let Some(d) = &mut self.dock else {
            return;
        };
        let Some(l) = d.lens.take() else {
            return;
        };
        if let Err(e) = d.view.set_lens(None, false) {
            log!("lens: dock {:?}", e.code());
        }
        if let Some(t) = l.lens.stop() {
            self.worker.send(Job::Join(t));
        }
        self.apply_capture_exclusion();
    }

    /// The dock has to stay out of captures: its lens would look at itself.
    pub(super) fn dock_excluded(&self) -> bool {
        self.dock
            .as_ref()
            .and_then(|d| d.lens.as_ref())
            .is_some_and(|l| !l.still)
    }

    /// The body or the theme changed.
    pub(super) fn dock_lens_look(&self) {
        self.dock_light(None);
    }

    /// The pointer lights the dock's glass around it (window px).
    pub(super) fn dock_light(&self, p: Option<(f32, f32)>) {
        let p = p.filter(|_| self.motion_on());
        if let Some((d, l)) = self.dock.as_ref().and_then(|d| Some((d, d.lens.as_ref()?))) {
            l.lens
                .show(&dock_look(&THEMES[self.theme], d.body, d.scale, p));
        }
    }

    fn on_dock_lens(&mut self, ev: LensEvent) {
        let fade = self.motion_on();
        let still = self.opts.lens_still;
        let Some(d) = &mut self.dock else {
            return;
        };
        let shown = match &ev {
            LensEvent::Ready(_, chain) => d.view.set_lens(Some(&chain.0), fade).is_ok(),
            LensEvent::Failed(_) => false,
        };
        if !shown {
            self.dock_lens_stop();
            self.lens_failed = Some(self.now_ms());
        } else if still {
            if let Some(l) = &mut d.lens {
                l.still = true;
            }
            self.apply_capture_exclusion();
        }
    }

    /// The capture item of `monitor`, made once and kept (`CachedItem` says why).
    fn lens_item(&mut self, monitor: isize) -> Option<CaptureItem> {
        if let Some(c) = self.lens_items.iter().find(|c| c.serves(monitor)) {
            return Some(c.item());
        }
        self.lens_items.truncate(MAX_ITEMS - 1);
        let c = CachedItem::new(monitor)?;
        let item = c.item();
        self.lens_items.insert(0, c);
        Some(item)
    }

    /// Starts or stops the Settings window's lens to match it. Never from the tick.
    fn window_lens_sync(&mut self) {
        let Some(sw) = &self.settings_win else {
            return;
        };
        let (at, icon) = window::client_origin(&sw.window);
        // Behind a full-screen app it would look at that app all the time.
        let covered = self.game.fs.is_some_and(|f| f != Fullscreen::None);
        let wanted = self.lens_allowed() && !icon && !covered;
        let monitor = crate::platform::wgc::monitor_of(sw.window.hwnd().0 as isize).map(|m| m.0);
        let moved = sw.lens.as_ref().map(|l| Some(l.monitor)) != Some(monitor);
        if sw.lens.is_some() && (!wanted || moved) {
            self.window_lens_stop();
        }
        if !wanted || self.settings_win.as_ref().is_none_or(|s| s.lens.is_some()) {
            return;
        }
        let now = self.now_ms();
        if self.lens_failed.is_some_and(|t| now < t + LENS_RETRY_MS) {
            return;
        }
        let Some((m, r)) = monitor.and_then(mirror::monitor_rect) else {
            return;
        };
        let Some(item) = self.lens_item(m) else {
            self.lens_failed = Some(now);
            return;
        };
        self.lens_id = self.lens_id.wrapping_add(1);
        let (id, still, theme) = (self.lens_id, self.opts.lens_still, self.theme);
        let Some(sw) = &mut self.settings_win else {
            return;
        };
        let size = sw.view.size_px();
        let place = Place {
            item,
            at: (at.0 - r.left, at.1 - r.top),
            size: (size.0 as u32, size.1 as u32),
        };
        match Lens::start(
            id,
            place,
            &window_look(&THEMES[theme], size, sw.scale),
            still,
        ) {
            Ok(lens) => {
                sw.lens = Some(WindowLens {
                    lens,
                    monitor: m,
                    still: false,
                });
                self.apply_capture_exclusion();
            }
            Err(e) => {
                self.lens_failed = Some(now);
                log!("lens: window not started {:?}", e.code());
            }
        }
    }

    /// The plain material comes back and the thread goes.
    fn window_lens_stop(&mut self) {
        let Some(sw) = &mut self.settings_win else {
            return;
        };
        let Some(l) = sw.lens.take() else {
            return;
        };
        if let Err(e) = sw.view.clear_lens() {
            log!("lens: window {:?}", e.code());
        }
        self.window_lens_drop(l);
        self.apply_capture_exclusion();
    }

    /// Ends a window lens whose window may be gone already.
    pub(super) fn window_lens_drop(&mut self, l: WindowLens) {
        if let Some(t) = l.lens.stop() {
            self.worker.send(Job::Join(t));
        }
    }

    /// The Settings window has to stay out of captures: its lens would look at itself.
    pub(super) fn settings_excluded(&self) -> bool {
        self.settings_win
            .as_ref()
            .and_then(|s| s.lens.as_ref())
            .is_some_and(|l| !l.still)
    }

    /// The Settings window was dragged, minimised or restored.
    pub(super) fn window_lens_moved(&mut self) {
        self.window_lens_sync();
        let Some(sw) = &self.settings_win else {
            return;
        };
        if let Some(l) = &sw.lens {
            let (at, _) = window::client_origin(&sw.window);
            if let Some((_, r)) = mirror::monitor_rect(l.monitor) {
                l.lens.move_to((at.0 - r.left, at.1 - r.top));
            }
        }
    }

    /// The theme changed: the open window's glass takes its colours.
    pub(super) fn window_lens_retheme(&self) {
        if let Some((sw, l)) = self
            .settings_win
            .as_ref()
            .and_then(|s| Some((s, s.lens.as_ref()?)))
        {
            l.lens.show(&window_look(
                &THEMES[self.theme],
                sw.view.size_px(),
                sw.scale,
            ));
        }
    }

    fn on_window_lens(&mut self, ev: LensEvent) {
        let fade = self.motion_on();
        let still = self.opts.lens_still;
        let Some(sw) = &mut self.settings_win else {
            return;
        };
        let shown = match &ev {
            LensEvent::Ready(_, chain) => sw.view.set_lens(&chain.0, fade).is_ok(),
            LensEvent::Failed(_) => false,
        };
        if !shown {
            self.window_lens_stop();
            self.lens_failed = Some(self.now_ms());
        } else if still {
            if let Some(l) = &mut sw.lens {
                l.still = true;
            }
            self.apply_capture_exclusion();
        }
    }

    /// The lens should run: a glass theme, allowed by Windows and Settings, with the island
    /// somewhere on screen.
    fn lens_wanted(&self) -> bool {
        self.lens_allowed()
            && self.shown
            && !self.island.tuck_settled()
            // Over a game the plain material stays: a capture would cost it frames.
            && !matches!(self.state, IslandState::Hidden | IslandState::GameStrip)
    }

    fn lens_allowed(&self) -> bool {
        self.settings.real_glass
            && self.glass_on()
            && !self.sys.high_contrast
            && THEMES[self.theme].recipe == Recipe::LiquidGlass
            && !lens::refused()
    }

    /// The island's window has to stay out of captures: the owner's setting, one of Pilox's own
    /// grabs, or a running lens, which would otherwise look at itself.
    pub(super) fn surface_excluded(&self) -> bool {
        self.settings.exclude_from_capture
            || self.modules.capture.excluding()
            || (self.lens.is_some() && !self.lens_still)
    }

    /// Starts, keeps or stops the lens to match the island. Called after every event and state
    /// change; does nothing when nothing changed. Never from the tick.
    pub(super) fn lens_sync(&mut self) {
        self.window_lens_sync();
        self.dock_lens_sync();
        self.panes_sync();
        let moved = self
            .lens
            .as_ref()
            .is_some_and(|l| l.layout != self.layout || Some(l.monitor) != self.island_monitor());
        if self.lens.is_some() && (moved || !self.lens_allowed()) {
            self.lens_stop();
        }
        match (self.lens_wanted(), self.lens.is_some()) {
            (true, false) => self.lens_start(),
            (true, true) if self.lens_leaving => {
                self.lens_leaving = false;
                window::kill_timer(&self.proxy, TIMER_LENS);
            }
            (false, true) if !self.lens_leaving => {
                self.lens_leaving = window::set_timer(&self.proxy, TIMER_LENS, LENS_GRACE_MS);
            }
            _ => {}
        }
    }

    pub(super) fn on_lens_timer(&mut self) {
        window::kill_timer(&self.proxy, TIMER_LENS);
        self.lens_leaving = false;
        if !self.lens_wanted() {
            self.lens_stop();
        }
    }

    fn island_monitor(&self) -> Option<isize> {
        crate::platform::wgc::monitor_of(self.surface.hwnd().0 as isize).map(|m| m.0)
    }

    fn lens_start(&mut self) {
        let now = self.now_ms();
        if self.lens_failed.is_some_and(|t| now < t + LENS_RETRY_MS) {
            return;
        }
        let Some((monitor, r)) = self.island_monitor().and_then(mirror::monitor_rect) else {
            return;
        };
        let Some(item) = self.lens_item(monitor) else {
            self.lens_failed = Some(now);
            return;
        };
        self.lens_id = self.lens_id.wrapping_add(1);
        let place = Place {
            item,
            at: (self.layout.x - r.left, self.layout.y - r.top),
            size: (
                self.layout.width.max(1) as u32,
                self.layout.height.max(1) as u32,
            ),
        };
        let f = self.island.frame(self.mode, &self.layout);
        let l = look(&THEMES[self.theme], &f, self.lens_pointer);
        self.lens_still = false;
        match Lens::start(self.lens_id, place, &l, self.opts.lens_still) {
            Ok(lens) => {
                self.lens = Some(LensState {
                    lens,
                    ready: false,
                    layout: self.layout,
                    monitor,
                });
                // Before the first frame is taken (the device takes longer than this call).
                self.apply_capture_exclusion();
            }
            Err(e) => {
                self.lens_failed = Some(now);
                log!("lens: not started {:?}", e.code());
            }
        }
    }

    /// The plain material comes back, then the thread, the device and the capture go.
    pub(super) fn lens_stop(&mut self) {
        let Some(l) = self.lens.take() else {
            return;
        };
        window::kill_timer(&self.proxy, TIMER_LENS);
        self.lens_leaving = false;
        let plain = self.scene.clear_lens().and_then(|()| {
            // The rim bands come back with the theme.
            self.scene.set_theme(self.theme, self.glass_on(), false)
        });
        if let Err(e) = plain {
            log!("lens: {:?}", e.code());
        }
        if let Some(t) = l.lens.stop() {
            self.worker.send(Job::Join(t));
        }
        self.apply_capture_exclusion();
    }

    pub(super) fn on_lens(&mut self, ev: LensEvent) {
        self.lens_event(ev);
        // The device runs now: the widgets' glass can join it.
        self.panes_sync();
    }

    fn lens_event(&mut self, ev: LensEvent) {
        let id = match &ev {
            LensEvent::Ready(id, _) | LensEvent::Failed(id) => *id,
        };
        let window = self.settings_win.as_ref().and_then(|s| s.lens.as_ref());
        if window.map(|l| l.lens.id) == Some(id) {
            self.on_window_lens(ev);
            return;
        }
        let dock = self.dock.as_ref().and_then(|d| d.lens.as_ref());
        if dock.map(|l| l.lens.id) == Some(id) {
            self.on_dock_lens(ev);
            return;
        }
        if self.lens.as_ref().map(|l| l.lens.id) != Some(id) {
            return;
        }
        match ev {
            LensEvent::Ready(_, chain) => {
                let size = (self.layout.width as f32, self.layout.height as f32);
                let fade = self.motion_on() && !self.island.tuck_settled();
                match self.scene.set_lens(&chain.0, size, fade) {
                    Ok(()) => {
                        if let Some(l) = &mut self.lens {
                            l.ready = true;
                        }
                        if self.opts.lens_still {
                            // The kept frame has no island in it: captures may see it again.
                            self.lens_still = true;
                            self.apply_capture_exclusion();
                        }
                        self.render_frame();
                    }
                    Err(e) => {
                        log!("lens: surface refused {:?}", e.code());
                        self.lens_stop();
                        self.lens_failed = Some(self.now_ms());
                    }
                }
            }
            LensEvent::Failed(_) => {
                self.lens_stop();
                self.lens_failed = Some(self.now_ms());
            }
        }
    }

    /// The glass follows the body. Tick path: a few atomic stores and one event.
    pub(super) fn lens_frame(&self, f: &Frame) {
        if let Some(l) = &self.lens {
            l.lens
                .show(&look(&THEMES[self.theme], f, self.lens_pointer));
        }
    }

    /// The pointer lights the glass around it (window px), or no longer does.
    pub(super) fn lens_point(&mut self, p: Option<(f32, f32)>) {
        let p = p.filter(|_| self.motion_on());
        if p == self.lens_pointer {
            return;
        }
        self.lens_pointer = p;
        if self.lens.as_ref().is_some_and(|l| l.ready) {
            let f = self.island.frame(self.mode, &self.layout);
            self.lens_frame(&f);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::card::Tab;
    use crate::render::island::Island;

    fn frame(mode: Mode) -> Frame {
        let layout = crate::platform::monitor::Layout {
            x: 0,
            y: 0,
            width: 780,
            height: 540,
            scale: 1.5,
        };
        Island::new(IslandState::Compact, Tab::Music).frame(mode, &layout)
    }

    #[test]
    fn every_glass_theme_keeps_white_text_readable() {
        for t in THEMES.iter().filter(|t| t.recipe == Recipe::LiquidGlass) {
            let l = look(t, &frame(Mode::Notch), None);
            assert!(l.alpha[1] >= l.alpha[0], "{}", t.id);
            // Over a white page: the tint in front of white, as sRGB, darkens it.
            let a = l.alpha[1];
            let lum: f32 = l
                .tint
                .iter()
                .zip([0.2126, 0.7152, 0.0722])
                .map(|(c, w)| (c * a + (1.0 - a)).powf(2.2) * w)
                .sum();
            let contrast = 1.05 / (lum + 0.05);
            // Its soft shadow carries the rest (theme.rs holds the plain material to the same).
            assert!(contrast >= 1.9, "{}: {contrast}", t.id);
        }
    }

    #[test]
    fn the_settings_glass_is_a_whole_window() {
        for t in THEMES.iter().filter(|t| t.recipe == Recipe::LiquidGlass) {
            let l = window_look(t, (900.0, 660.0), 1.5);
            assert_eq!((l.x, l.y, l.w, l.h, l.ear), (0.0, 0.0, 900.0, 660.0, -1.0));
            // White text over a white page behind the window.
            let a = l.alpha[1];
            let lum: f32 = l
                .tint
                .iter()
                .zip([0.2126, 0.7152, 0.0722])
                .map(|(c, w)| (c * a + (1.0 - a)).powf(2.2) * w)
                .sum();
            assert!(1.05 / (lum + 0.05) >= 4.5, "{}", t.id);
        }
    }

    #[test]
    fn the_glass_knows_its_mode_and_the_pointer() {
        let t = &THEMES[0];
        let n = look(t, &frame(Mode::Notch), None);
        assert!(n.ear > 0.0 && n.glow == 0.0);
        let f = look(t, &frame(Mode::Floating), Some((40.0, 9.0)));
        assert_eq!((f.ear, f.glow, f.pointer), (-1.0, 1.0, [40.0, 9.0]));
        assert_eq!(f.power, CIRCLE);
    }
}
