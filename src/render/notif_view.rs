//! Notifications view (UI_SPEC §4): the newest mirrored toasts as 44 DIP tile rows, or, when
//! the listener cannot be used, one calm title line, one short line and a Settings button
//! (Phase 9.1: no HRESULT or file name on screen; the probe result is in pilox.log).

use windows::core::Result;
use windows::UI::Composition::{
    CompositionRoundedRectangleGeometry, Compositor, ContainerVisual, ShapeVisual,
};
use windows_numerics::Vector2;

use super::card::{Rect, CARD_W, PAD, TILE_GAP, TILE_RADIUS, VIEW_TOP};
use super::compositor::{color, RoleBrushes};
use super::content::TextItem;
use super::text::{styles, TextShaper};
use super::theme::Rgba;
use crate::modules::notifications::{Availability, Toast};

/// Card height of the Notifications view (UI_SPEC §4).
pub const NOTIF_H: f32 = 212.0;
const ROW_H: f32 = 44.0;
/// Rows shown (the newest first); the archive itself keeps 200.
pub const ROWS: usize = 3;

const _: () =
    assert!(VIEW_TOP + ROWS as f32 * ROW_H + (ROWS as f32 - 1.0) * TILE_GAP + PAD <= NOTIF_H);

pub fn row_rect(i: usize) -> Rect {
    Rect {
        x: PAD,
        y: VIEW_TOP + i as f32 * (ROW_H + TILE_GAP),
        w: CARD_W - 2.0 * PAD,
        h: ROW_H,
    }
}

/// The pill button of the unavailable state (white, like the system's own call to action).
const BUTTON_W: f32 = 236.0;
const BUTTON_H: f32 = super::button::LARGE;
const BUTTON_Y: f32 = 138.0;
const _: () = assert!(BUTTON_Y + BUTTON_H + PAD <= NOTIF_H);

pub fn button_rect() -> Rect {
    Rect {
        x: (CARD_W - BUTTON_W) * 0.5,
        y: BUTTON_Y,
        w: BUTTON_W,
        h: BUTTON_H,
    }
}

/// What the view shows when there is no toast to list: a title, at most one short line, and
/// the Settings page its button opens (None: no button). Pure.
pub fn empty_state(a: &Availability) -> (&'static str, &'static str, Option<&'static str>) {
    match a {
        // Without a package identity the tab is hidden (card.rs), so Windows refused here.
        Availability::Unavailable { .. } => (
            "Notifications can\u{2019}t be read",
            "Windows did not let Pilox read them.",
            Some(crate::modules::hud::plan::SETTINGS_NOTIFICATIONS),
        ),
        Availability::Denied(_) => (
            "Notification access is off",
            "Allow Pilox to read notifications in Settings.",
            Some("ms-settings:privacy-notifications"),
        ),
        Availability::Probing => ("Checking notification access\u{2026}", "", None),
        Availability::Allowed => ("No notifications yet", "", None),
    }
}

/// A click on the Notifications view hits the Settings button (only while it shows). Pure.
pub fn notif_hit(p: (f32, f32), button: bool) -> bool {
    button && button_rect().contains(p)
}

pub struct NotifView {
    rows: ShapeVisual,
    geoms: Vec<CompositionRoundedRectangleGeometry>,
    titles: Vec<TextItem>,
    sources: Vec<TextItem>,
    lines: Vec<TextItem>,
    button: ShapeVisual,
    button_geom: CompositionRoundedRectangleGeometry,
    button_glyph: TextItem,
    button_text: TextItem,
    /// The Settings page the button opens while it shows.
    button_uri: Option<&'static str>,
    scale: f32,
}

impl NotifView {
    pub fn new(c: &Compositor, view: &ContainerVisual, roles: &RoleBrushes) -> Result<Self> {
        let rows = c.CreateShapeVisual()?;
        view.Children()?.InsertAtTop(&rows)?;
        let mut geoms = Vec::with_capacity(ROWS);
        let mut titles = Vec::with_capacity(ROWS);
        let mut sources = Vec::with_capacity(ROWS);
        for _ in 0..ROWS {
            let g = c.CreateRoundedRectangleGeometry()?;
            let s = c.CreateSpriteShapeWithGeometry(&g)?;
            s.SetFillBrush(&roles.tile)?;
            rows.Shapes()?.Append(&s)?;
            geoms.push(g);
            titles.push(TextItem::new(c, view, &roles.text, styles::TITLE)?);
            sources.push(TextItem::new(
                c,
                view,
                &roles.text_secondary,
                styles::SECONDARY,
            )?);
        }
        let lines = vec![
            TextItem::new(c, view, &roles.text, styles::TITLE)?,
            TextItem::new(c, view, &roles.text_secondary, styles::SECONDARY)?,
        ];
        rows.SetOpacity(0.0)?;
        let button = c.CreateShapeVisual()?;
        view.Children()?.InsertAtTop(&button)?;
        let button_geom = c.CreateRoundedRectangleGeometry()?;
        let fill = c.CreateColorBrush()?;
        fill.SetColor(color(Rgba::hex(0xFFFFFF, 0.94)))?;
        let shape = c.CreateSpriteShapeWithGeometry(&button_geom)?;
        shape.SetFillBrush(&fill)?;
        button.Shapes()?.Append(&shape)?;
        let ink = c.CreateColorBrush()?;
        ink.SetColor(color(Rgba::hex(0x101014, 0.9)))?;
        let button_glyph = TextItem::new(c, view, &ink, styles::SMALL_ICON)?;
        let button_text = TextItem::new(c, view, &ink, styles::SECONDARY)?;
        button.SetOpacity(0.0)?;
        Ok(Self {
            rows,
            geoms,
            titles,
            sources,
            lines,
            button,
            button_geom,
            button_glyph,
            button_text,
            button_uri: None,
            scale: 1.0,
        })
    }

    pub fn rebuild(&mut self, scale: f32) -> Result<()> {
        self.scale = scale;
        let s = scale;
        self.rows.SetSize(Vector2 {
            X: CARD_W * s,
            Y: NOTIF_H * s,
        })?;
        for (i, g) in self.geoms.iter().enumerate() {
            let r = row_rect(i);
            g.SetOffset(Vector2 {
                X: r.x * s,
                Y: r.y * s,
            })?;
            g.SetSize(Vector2 {
                X: r.w * s,
                Y: r.h * s,
            })?;
            g.SetCornerRadius(Vector2 {
                X: TILE_RADIUS * s,
                Y: TILE_RADIUS * s,
            })?;
        }
        for t in self.titles.iter_mut().chain(self.sources.iter_mut()) {
            t.set_max_width(CARD_W - 2.0 * PAD - 24.0);
        }
        for l in &mut self.lines {
            l.set_max_width(CARD_W - 2.0 * PAD);
        }
        self.button.SetSize(Vector2 {
            X: CARD_W * s,
            Y: NOTIF_H * s,
        })?;
        let r = button_rect();
        self.button_geom.SetOffset(Vector2 {
            X: r.x * s,
            Y: r.y * s,
        })?;
        self.button_geom.SetSize(Vector2 {
            X: r.w * s,
            Y: r.h * s,
        })?;
        self.button_geom.SetCornerRadius(Vector2 {
            X: r.h * 0.5 * s,
            Y: r.h * 0.5 * s,
        })?;
        self.layout()
    }

    fn layout(&self) -> Result<()> {
        let s = self.scale;
        for (i, (t, src)) in self.titles.iter().zip(&self.sources).enumerate() {
            let r = row_rect(i);
            t.rescale(s)?;
            src.rescale(s)?;
            t.place(r.x + 12.0, r.y + 5.0, s)?;
            src.place(r.x + 12.0, r.y + 24.0, s)?;
        }
        for (l, y) in self.lines.iter().zip([88.0, 112.0]) {
            l.rescale(s)?;
            l.center(CARD_W * 0.5, y, s)?;
        }
        // Glyph and label centred together in the pill.
        let r = button_rect();
        self.button_glyph.rescale(s)?;
        self.button_text.rescale(s)?;
        let (gw, tw) = (self.button_glyph.width(), self.button_text.width());
        let x0 = r.x + (r.w - gw - 8.0 - tw) * 0.5;
        let cy = r.y + r.h * 0.5;
        self.button_glyph.center(x0 + gw * 0.5, cy, s)?;
        self.button_text.center(x0 + gw + 8.0 + tw * 0.5, cy, s)?;
        Ok(())
    }

    /// Shows the newest toasts, or the setup state when the archive is empty.
    pub fn set(
        &mut self,
        shaper: &TextShaper,
        availability: &Availability,
        newest_first: &[&Toast],
    ) -> Result<()> {
        let s = self.scale;
        let show_rows = *availability == Availability::Allowed && !newest_first.is_empty();
        self.rows.SetOpacity(if show_rows { 1.0 } else { 0.0 })?;
        for i in 0..ROWS {
            let (title, app) = match newest_first.get(i).filter(|_| show_rows) {
                Some(t) => (t.title.as_str(), t.app.as_str()),
                None => ("", ""),
            };
            self.titles[i].set(shaper, title, s)?;
            self.sources[i].set(shaper, app, s)?;
        }
        let (title, line, uri) = if show_rows {
            ("", "", None)
        } else {
            empty_state(availability)
        };
        self.lines[0].set(shaper, title, s)?;
        self.lines[1].set(shaper, line, s)?;
        self.button_uri = uri;
        self.button_glyph
            .set(shaper, if uri.is_some() { "\u{E713}" } else { "" }, s)?;
        self.button_text.set(
            shaper,
            if uri.is_some() {
                "Open notification settings"
            } else {
                ""
            },
            s,
        )?;
        self.button
            .SetOpacity(if uri.is_some() { 1.0 } else { 0.0 })?;
        self.layout()
    }

    /// The Settings page the button opens, while it shows.
    pub fn button_uri(&self) -> Option<&'static str> {
        self.button_uri
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unavailable_state_is_calm() {
        let (title, line, uri) = empty_state(&Availability::Unavailable {
            code: 0x80070490u32 as i32,
            message: "access Allowed, read ok, NotificationChanged error: Element not found."
                .into(),
        });
        for text in [title, line] {
            assert!(!text.contains("0x"), "no HRESULT on screen: {text}");
            assert!(
                !text.contains(".md") && !text.contains('\\'),
                "no file name: {text}"
            );
        }
        assert!(line.len() <= 60, "one short line");
        assert_eq!(uri, Some("ms-settings:notifications"));
        assert_eq!(
            empty_state(&Availability::Allowed),
            ("No notifications yet", "", None)
        );
        let (_, _, denied) = empty_state(&Availability::Denied("Denied".into()));
        assert_eq!(denied, Some("ms-settings:privacy-notifications"));
    }

    #[test]
    fn the_button_is_hit_only_while_it_shows() {
        let r = button_rect();
        let mid = (r.x + r.w * 0.5, r.y + r.h * 0.5);
        assert!(notif_hit(mid, true));
        assert!(!notif_hit(mid, false));
        assert!(!notif_hit((r.x - 2.0, mid.1), true));
    }

    #[test]
    fn rows_fit() {
        let r = row_rect(ROWS - 1);
        assert!(r.y + r.h + PAD <= NOTIF_H);
    }
}
