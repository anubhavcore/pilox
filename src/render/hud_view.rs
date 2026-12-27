//! HUD alert content inside the pill (ARCHITECTURE §9.8): a glyph, then either a level bar with
//! its number (volume, brightness) or a line of text (microphone, tool results). Built once; an
//! alert switches pre-shaped glyphs by opacity and re-shapes only the short label. The bar fill
//! follows the island slider springs in the tick.

use windows::core::Result;
use windows::UI::Composition::{CompositionColorBrush, Compositor, ContainerVisual, SpriteVisual};
use windows_numerics::{Vector2, Vector3};

use super::compositor::RoleBrushes;
use super::content::TextItem;
use super::island::{Frame, SLIDER_BRIGHTNESS, SLIDER_VOLUME};
use super::text::{styles, TextShaper};
use crate::modules::hud::{HudAlert, Note};

/// Tallest line box the alert content centres in (the Alert height, UI_SPEC §2).
const LINE: f32 = 44.0;
const GLYPH_X: f32 = 24.0;
const TEXT_X: f32 = 44.0;
/// A longer text ends in an ellipsis.
pub const TEXT_MAX: f32 = 220.0;
const BAR_H: f32 = 4.0;
const NUMBER_RIGHT: f32 = 18.0;
const NUMBER_W: f32 = 30.0;
/// The glyph's box (Segoe Fluent Icons at the HUD size), centred on `GLYPH_X`.
const GLYPH_BOX: f32 = 20.0;

/// The HUD's glyph, level bar and number as `[x, y, w, h]` in pill-local DIP for a body `w`
/// wide whose line box is `line` tall. Pure.
pub fn rects(w: f32, line: f32) -> [[f32; 4]; 3] {
    let mid = line * 0.5;
    let x1 = w - (NUMBER_RIGHT + NUMBER_W);
    [
        [
            GLYPH_X - GLYPH_BOX * 0.5,
            mid - GLYPH_BOX * 0.5,
            GLYPH_BOX,
            GLYPH_BOX,
        ],
        [TEXT_X, mid - BAR_H * 0.5, (x1 - TEXT_X).max(0.0), BAR_H],
        [x1, mid - GLYPH_BOX * 0.5, NUMBER_W, GLYPH_BOX],
    ]
}

/// The level bar's length, DIP.
const TRACK_W: f32 = 132.0;

/// Body width an alert needs: the glyph, then its label (`label_w` DIP wide) or its level bar
/// and number. Pure.
pub fn width_for(bar: bool, label_w: f32) -> f32 {
    let rest = if bar { TRACK_W + NUMBER_W } else { label_w };
    (TEXT_X + rest + NUMBER_RIGHT).ceil()
}

const GLYPHS: [char; 16] = [
    '\u{E767}', // volume
    '\u{E74F}', // mute
    '\u{E706}', // brightness
    '\u{E720}', // microphone
    '\u{EC54}', // microphone off
    '\u{E73E}', // check mark
    '\u{E9CE}', // question mark in a circle
    '\u{EA8F}', // bell
    '\u{E8C8}', // copy
    '\u{E722}', // camera
    '\u{E8EA}', // phone
    '\u{E946}', // info
    '\u{E7BA}', // warning
    '\u{E7F6}', // headphones
    '\u{E945}', // lightning
    '\u{E787}', // calendar
];

/// Glyph index and bar slider for an alert. Pure.
pub fn layout_for(a: &HudAlert) -> (usize, Option<usize>) {
    match a {
        HudAlert::Volume { muted: true, .. } => (1, Some(SLIDER_VOLUME)),
        HudAlert::Volume { .. } => (0, Some(SLIDER_VOLUME)),
        HudAlert::Brightness(_) => (2, Some(SLIDER_BRIGHTNESS)),
        HudAlert::Mic { muted: false } => (3, None),
        HudAlert::Mic { muted: true } => (4, None),
        HudAlert::Text(n, _) => (
            match n {
                Note::Done => 5,
                Note::Ask => 6,
                Note::Bell => 7,
                Note::Copy => 8,
                Note::Camera => 9,
                Note::Phone => 10,
                Note::Info => 11,
                Note::Warn => 12,
                Note::Headphones => 13,
                Note::Charging => 14,
                Note::Calendar => 15,
            },
            None,
        ),
    }
}

/// The label an alert shows. Pure.
pub fn label_for(a: &HudAlert) -> String {
    match a {
        HudAlert::Volume { level, .. } => format!("{}", (level * 100.0).round() as i32),
        HudAlert::Brightness(b) => format!("{b}"),
        HudAlert::Mic { muted: true } => "Microphone off".to_owned(),
        HudAlert::Mic { muted: false } => "Microphone on".to_owned(),
        HudAlert::Text(_, t) => t.clone(),
    }
}

fn v2(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

fn v3(x: f32, y: f32) -> Vector3 {
    Vector3 { X: x, Y: y, Z: 0.0 }
}

pub struct HudView {
    root: ContainerVisual,
    glyphs: Vec<TextItem>,
    label: TextItem,
    track: SpriteVisual,
    fill: SpriteVisual,
    bar: Option<usize>,
}

impl HudView {
    pub fn new(
        c: &Compositor,
        pill: &ContainerVisual,
        roles: &RoleBrushes,
        track_brush: &CompositionColorBrush,
    ) -> Result<Self> {
        let root = c.CreateContainerVisual()?;
        root.SetOpacity(0.0)?;
        pill.Children()?.InsertAtTop(&root)?;
        let mut glyphs = Vec::with_capacity(GLYPHS.len());
        for _ in GLYPHS {
            let g = TextItem::new(c, &root, &roles.text, styles::ICON)?;
            g.visual().SetOpacity(0.0)?;
            glyphs.push(g);
        }
        let label = TextItem::new(c, &root, &roles.text, styles::TITLE)?;
        let sprite = |b: &CompositionColorBrush| -> Result<SpriteVisual> {
            let v = c.CreateSpriteVisual()?;
            v.SetBrush(b)?;
            root.Children()?.InsertAtTop(&v)?;
            Ok(v)
        };
        let track = sprite(track_brush)?;
        let fill = sprite(&roles.text)?;
        Ok(Self {
            root,
            glyphs,
            label,
            track,
            fill,
            bar: None,
        })
    }

    pub fn rebuild(&mut self, shaper: &TextShaper, scale: f32) -> Result<()> {
        for (g, ch) in self.glyphs.iter_mut().zip(GLYPHS) {
            g.set(shaper, &ch.to_string(), scale)?;
        }
        self.label.set_max_width(TEXT_MAX);
        self.label.rescale(scale)
    }

    /// Body width the current alert needs, DIP.
    pub fn width(&self) -> f32 {
        width_for(self.bar.is_some(), self.label.width())
    }

    /// Switches the content to `alert` (not called from the tick).
    pub fn show(&mut self, shaper: &TextShaper, alert: &HudAlert, scale: f32) -> Result<()> {
        let (glyph, bar) = layout_for(alert);
        for (i, g) in self.glyphs.iter().enumerate() {
            g.visual().SetOpacity(if i == glyph { 1.0 } else { 0.0 })?;
        }
        self.bar = bar;
        let o = if bar.is_some() { 1.0 } else { 0.0 };
        self.track.SetOpacity(o)?;
        self.fill.SetOpacity(o)?;
        self.label.set(shaper, &label_for(alert), scale)
    }

    /// Tick path: positions inside the current pill body and the bar fill.
    pub fn apply(&self, f: &Frame, opacity: f32) -> Result<()> {
        self.root.SetOpacity(opacity)?;
        if opacity <= 0.0 {
            return Ok(());
        }
        let s = f.scale;
        let line = (LINE * s).min(f.h);
        let mid = (line * 0.5).round();
        let [glyph, track, number] = rects(f.w / s, line / s);
        for g in &self.glyphs {
            g.center_px((glyph[0] + glyph[2] * 0.5) * s, mid, s)?;
        }
        match self.bar {
            Some(idx) => {
                let x0 = (track[0] * s).round();
                let w = track[2] * s;
                let y = mid - (BAR_H * s * 0.5).round();
                self.track.SetOffset(v3(x0, y))?;
                self.track.SetSize(v2(w.round(), (BAR_H * s).round()))?;
                self.fill.SetOffset(v3(x0, y))?;
                self.fill
                    .SetSize(v2((w * f.sliders[idx]).round(), (BAR_H * s).round()))?;
                self.label
                    .center_px((number[0] + number[2] * 0.5) * s, mid, s)
            }
            None => self.label.left_px(TEXT_X * s, mid, s),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_alert_is_as_wide_as_its_text() {
        assert_eq!(width_for(false, 60.0), TEXT_X + 60.0 + NUMBER_RIGHT);
        let w = width_for(true, 15.0);
        let [_, track, number] = rects(w, LINE);
        assert_eq!(track[2], TRACK_W);
        assert!(number[0] + number[2] <= w - NUMBER_RIGHT + 0.01);
    }

    #[test]
    fn alerts_pick_their_glyph_bar_and_label() {
        let v = HudAlert::Volume {
            level: 0.42,
            muted: false,
        };
        assert_eq!(layout_for(&v), (0, Some(SLIDER_VOLUME)));
        assert_eq!(label_for(&v), "42");
        assert_eq!(
            layout_for(&HudAlert::Volume {
                level: 0.4,
                muted: true
            })
            .0,
            1
        );
        assert_eq!(
            layout_for(&HudAlert::Brightness(70)),
            (2, Some(SLIDER_BRIGHTNESS))
        );
        assert_eq!(label_for(&HudAlert::Mic { muted: true }), "Microphone off");
        assert_eq!(
            layout_for(&HudAlert::Text(Note::Done, "x".into())),
            (5, None)
        );
    }
}
