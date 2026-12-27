//! The Clear widgets' Liquid Glass, app side (ARCHITECTURE §8.1): when it runs, which widgets
//! have a pane and where. The desktop, the capture and the shader live on the glass's own
//! thread (`platform/panes.rs`); without it a Clear widget is what it always was, its face
//! alone on the wallpaper.

use crate::log;
use crate::modules::widgets::textclock::{self, Plate};
use crate::platform::lens::{self, Look};
use crate::platform::mirror::{self, CachedItem};
use crate::platform::panes::{Pane, Panes, PanesEvent, Scene};
use crate::platform::window;
use crate::render::widget_layer::GlassSlot;
use crate::worker::Job;

use super::App;

/// Glass that faded out is released.
pub(super) const TIMER_PANES: usize = 51;
/// DWM drops what a removed visual showed within this time, ms.
const RELEASE_MS: u32 = 250;
/// Glass that failed (explorer restarted, the device was lost) is tried again after this long.
const RETRY_MS: u64 = 5_000;

/// The Clear glass: nearly no tint over a dark wallpaper, enough smoke over a bright one for
/// white text, and only a breath of frost, so the wallpaper itself bends at the edges.
const TINT: [f32; 3] = [0.045, 0.045, 0.06];
const TINT_ALPHA: [f32; 2] = [0.05, 0.50];
const FROST: f32 = 1.5;

pub(super) struct PanesState {
    glass: Panes,
    /// What it was told last.
    sent: Vec<Pane>,
    /// What it looks at: the captured window or monitor, the layer's place and size.
    of: Source,
    /// The pointer lights a pane.
    lit: bool,
}

/// What the glass looks at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Source {
    /// The desktop's window, or the monitor when `mirror`.
    handle: isize,
    mirror: bool,
    at: (i32, i32),
    size: (u32, u32),
}

/// The shader's numbers for a widget `w` x `h` px with corners `r` px. Pure.
fn pane_look((w, h): (f32, f32), r: f32, scale: f32) -> Look {
    Look {
        w,
        h,
        top: r,
        bottom: r,
        ear: -1.0,
        power: 2.0,
        scale,
        tint: TINT,
        alpha: TINT_ALPHA,
        saturation: 1.18,
        gain: 1.05,
        sigma: FROST * scale,
        softness: 0.85,
        sheen: 0.05,
        rim: 0.95,
        pointer: [w * 0.5, 0.0],
        ..Default::default()
    }
}

fn pane(s: &GlassSlot, scale: f32, animate: bool) -> Pane {
    Pane {
        key: s.key,
        look: pane_look((s.size.0 as f32, s.size.1 as f32), s.radius, scale),
        at: s.at,
        animate,
    }
}

impl App {
    /// Real glass allowed, and a Clear widget to see.
    fn panes_wanted(&self) -> bool {
        self.settings.real_glass
            && self.glass_on()
            && !self.sys.high_contrast
            && !lens::refused()
            && !self.widgets_covered()
            && self.widgets.as_ref().is_some_and(|l| l.has_glass())
    }

    fn panes_source(&self) -> Option<Source> {
        let a = &self.widget_area;
        // Kept above other windows, those are what lies behind the glass.
        let mirror = self.settings.clocks_on_top;
        let (handle, r) = if mirror {
            crate::platform::wgc::monitor_of(self.widget_win.raw())
                .and_then(|(m, _)| mirror::monitor_rect(m))?
        } else {
            window::desktop_window()?
        };
        Some(Source {
            handle,
            mirror,
            at: (a.x - r.left, a.y - r.top),
            size: (a.width.max(1) as u32, a.height.max(1) as u32),
        })
    }

    /// Starts, keeps, tells or stops the widgets' glass to match them. Never from the tick;
    /// does nothing when nothing changed.
    pub(super) fn panes_sync(&mut self) {
        if !self.panes_wanted() {
            self.panes_stop();
            return;
        }
        let Some(source) = self.panes_source() else {
            self.panes_stop();
            return;
        };
        let animate = self.motion_on() && self.widget_drag.is_none();
        let scale = self.widget_area.scale;
        let list: Vec<Pane> = self
            .widgets
            .iter()
            .flat_map(|l| l.glass_slots())
            .map(|s| pane(&s, scale, animate))
            .collect();
        if self.panes.as_ref().is_some_and(|p| p.of != source) {
            self.panes_stop();
        }
        if let Some(p) = &mut self.panes {
            if p.sent != list {
                p.glass.set(list.clone());
                p.sent = list;
            }
            return;
        }
        self.panes_start(source, list);
    }

    fn panes_start(&mut self, of: Source, list: Vec<Pane>) {
        // Making a device takes the graphics driver tens of milliseconds, which cost the island's
        // entrance a frame: it waits for the island's lens, which makes it (`on_lens` asks
        // again), or until the island rests (`on_settled`).
        if !self.shown || (self.animating && !lens::warm()) {
            return;
        }
        let now = self.now_ms();
        if self.panes_failed.is_some_and(|t| now < t + RETRY_MS) {
            return;
        }
        // Made once and kept: every new item leaves a handle behind (`CachedItem` says why).
        if !self
            .panes_item
            .as_ref()
            .is_some_and(|i| i.serves(of.handle))
        {
            self.panes_item = if of.mirror {
                CachedItem::new(of.handle)
            } else {
                CachedItem::of_window(of.handle)
            };
        }
        let Some(item) = self.panes_item.as_ref().map(CachedItem::item) else {
            self.panes_failed = Some(now);
            return;
        };
        self.lens_id = self.lens_id.wrapping_add(1);
        let scene = Scene {
            item,
            at: of.at,
            size: of.size,
            mirror: of.mirror,
        };
        match Panes::start(self.lens_id, scene, list.clone()) {
            Ok(glass) => {
                self.panes = Some(PanesState {
                    glass,
                    sent: list,
                    of,
                    lit: false,
                });
                if of.mirror {
                    self.apply_capture_exclusion();
                }
            }
            Err(e) => {
                self.panes_failed = Some(now);
                log!("panes: not started {:?}", e.code());
            }
        }
    }

    /// The widgets are plain again. The thread goes once the glass has faded out: its device
    /// has to outlive the pictures on the screen.
    pub(super) fn panes_stop(&mut self) {
        let Some(p) = self.panes.take() else {
            return;
        };
        let fade = self.motion_on();
        if let Some(l) = self.widgets.as_mut() {
            if let Err(e) = l.clear_glass(fade) {
                log!("panes: {:?}", e.code());
            }
        }
        window::set_timer(&self.proxy, TIMER_PANES, textclock::GLASS_OUT_MS);
        let mirror = p.of.mirror;
        if let Some(old) = self.panes_out.replace(p.glass) {
            self.panes_end(old);
        }
        if mirror {
            self.apply_capture_exclusion();
        }
    }

    fn panes_end(&self, glass: Panes) {
        if let Some(t) = glass.stop() {
            self.worker.send(Job::Join(t));
        }
    }

    /// The layer has to stay out of captures: its glass would look at itself.
    pub(super) fn panes_excluded(&self) -> bool {
        self.panes.as_ref().is_some_and(|p| p.of.mirror)
    }

    pub(super) fn on_panes(&mut self, ev: PanesEvent) {
        let id = match &ev {
            PanesEvent::Ready(id, ..) | PanesEvent::Failed(id) => *id,
        };
        if self.panes.as_ref().map(|p| p.glass.id) != Some(id) {
            return;
        }
        match ev {
            PanesEvent::Ready(_, key, chain) => {
                let fade = self.motion_on();
                if let Some(Err(e)) = self
                    .widgets
                    .as_mut()
                    .map(|l| l.set_glass(key, &chain.0, fade))
                {
                    log!("panes: surface refused {:?}", e.code());
                }
            }
            PanesEvent::Failed(_) => {
                self.panes_failed = Some(self.now_ms());
                self.panes_item = None;
                self.panes_stop();
            }
        }
    }

    /// First the faded glass goes, then, once DWM has let go of its pictures too, the device:
    /// closed at the same moment it left two shared sections behind.
    pub(super) fn on_panes_timer(&mut self) {
        let dropped = match self.widgets.as_mut().map(|l| l.drop_old_glass()) {
            Some(Ok(any)) => any,
            Some(Err(e)) => {
                log!("panes: {:?}", e.code());
                false
            }
            None => false,
        };
        if dropped {
            window::set_timer(&self.proxy, TIMER_PANES, RELEASE_MS);
        } else if let Some(old) = self.panes_out.take() {
            self.panes_end(old);
        }
    }

    /// `--demo --scenario widgetglass`: every widget to `plate`, as Settings does it.
    pub(super) fn demo_plate(&mut self, plate: Plate) {
        for w in &mut self.settings.widgets {
            w.look.plate = plate;
        }
        self.sync_widgets();
    }

    /// `--demo`: the first widget dragged and dropped, as the pointer would.
    pub(super) fn demo_glass_drag(&mut self) {
        let Some(id) = self.widgets.as_ref().and_then(|l| l.ids().next()) else {
            return;
        };
        let Some((from, _)) = self.widgets.as_ref().and_then(|l| l.block(id)) else {
            return;
        };
        for i in 1..=8u8 {
            let k = f32::from(i) * 12.0;
            self.widget_drag_by(id, from, (k, k * 0.5));
        }
        self.sync_widgets();
    }

    /// The pointer is over the widgets (layer px), or left them.
    pub(super) fn panes_light(&mut self, p: Option<(f32, f32)>) {
        let p = p.filter(|_| self.motion_on());
        let Some(s) = &mut self.panes else {
            return;
        };
        if p.is_none() && !s.lit {
            return;
        }
        if p.is_some() && !s.lit {
            if let Some(w) = &self.widget_hit_win {
                window::track_mouse_leave(w.hwnd());
            }
        }
        s.lit = p.is_some();
        s.glass.light(p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn white_text_stays_readable_on_clear_glass() {
        let l = pane_look((300.0, 300.0), 39.0, 1.5);
        assert_eq!((l.x, l.y, l.ear), (0.0, 0.0, -1.0));
        assert!(l.alpha[0] < 0.1, "over a dark wallpaper it is clear");
        // Over a white one the smoke carries the text (its shadow helps).
        let a = l.alpha[1];
        let lum: f32 = l
            .tint
            .iter()
            .zip([0.2126, 0.7152, 0.0722])
            .map(|(c, w)| (c * a + (1.0 - a)).powf(2.2) * w)
            .sum();
        assert!(1.05 / (lum + 0.05) >= 3.0);
    }
}
