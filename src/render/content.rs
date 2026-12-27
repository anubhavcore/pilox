//! Content visuals (UI_SPEC §3): the compact clock label, the tab strip with divider and active
//! dot, the gear that opens the Settings window, and the module views. Text and icons are glyph-outline
//! shapes filled with the shared role brushes, so a theme switch changes nothing here and a DPI
//! change only rescales. `apply` runs in the tick and only writes offsets, scales and opacities.

use windows::core::{Interface, Result};
use windows::UI::Composition::{
    CompositionColorBrush, CompositionEllipseGeometry, CompositionPathGeometry,
    CompositionSpriteShape, Compositor, ContainerVisual, InsetClip, ShapeVisual, SpriteVisual,
};
use windows_numerics::{Matrix3x2, Vector2, Vector3};

use super::agent_progress::{Motion, Ring, RING};
use super::agents_view::AgentsView;
use super::ask_view::AskCard;
use super::button::{Highlight, Spot};
use super::card::{self, Tab, CARD_W, TABS, TAB_COUNT};
use super::compositor::RoleBrushes;
use super::controls_view::ControlsView;
use super::data_view::{ClipView, RemindAlert, RemindView, ShelfView};
use super::deck_view::DeckView;
use super::focus_view::FocusView;
use super::hud_view::HudView;
use super::icons::{Glyph, TabIcon};
use super::island::{Frame, REST_W};
use super::media_view::{self, MediaView};
use super::mochi::{self, Mochi};
use super::notif_view::NotifView;
use super::stream_view::{StreamView, REC_RED};
use super::text::{styles, Style, TextShaper};
use super::web_view::{DrawerHeader, WebView};
use super::widgets_view::WidgetsView;

/// Tile fill plus its 1 DIP edge (layered glass tiles); `edge_thickness` sets the width.
pub(super) fn tile_fill(s: &CompositionSpriteShape, roles: &RoleBrushes) -> Result<()> {
    s.SetFillBrush(&roles.tile)?;
    s.SetStrokeBrush(&roles.tile_edge)
}

/// 1 DIP stroke width, in pixels, on every shape of `v` (startup and DPI change). Shapes
/// without a stroke brush draw no stroke, so the width is harmless on them.
pub(super) fn edge_thickness(v: &ShapeVisual, scale: f32) -> Result<()> {
    for shape in v.Shapes()? {
        shape
            .cast::<CompositionSpriteShape>()?
            .SetStrokeThickness(scale)?;
    }
    Ok(())
}

/// Card content scale while invisible; it grows to 1 as it fades in (UI_SPEC §5), pivoting on
/// the top centre so it appears to unfold from the edge.
const CARD_SCALE_FROM: f32 = 0.96;
/// Tallest the compact label's line box may be centred in, DIP (the Peek height).
const PILL_LINE_DIP: f32 = 40.0;
/// Room around a text's layout box inside its shape visual (which clips), DIP: glyph ink may
/// overhang the layout box slightly.
pub(super) const INK_PAD: f32 = 3.0;
/// The pill's REC / LIVE dot and its gap to the label, DIP.
const REC_DOT: f32 = 8.0;
const REC_GAP: f32 = 6.0;
/// Room either side of the clock when nothing else is in the pill, DIP.
const REST_PAD: f32 = 21.0;
/// The narrowest an alert gets, DIP.
const ALERT_MIN_W: f32 = 120.0;
/// Segoe Fluent Icons' crescent moon (Quiet hours), the Focus tab's glyph in the pill.
const FOCUS_GLYPH: &str = "\u{E708}";

/// Which content holds the Alert shape. Exactly one does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AlertOwner {
    Media,
    Hud,
    Reminder,
    Game,
    Drawer,
    /// An agent's pending permission request (Step 8): held, over everything else.
    Agent,
}

/// The alert level routed to `[media, hud, reminder, game, drawer, agent]`: all of it to the
/// owner, nothing to the rest. Pure.
pub fn alert_split(alert: f32, owner: AlertOwner) -> [f32; 6] {
    let mut out = [0.0; 6];
    out[owner as usize] = alert;
    out
}

fn v2(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

fn v3(x: f32, y: f32) -> Vector3 {
    Vector3 { X: x, Y: y, Z: 0.0 }
}

/// One line of text: a shape visual holding the glyph outlines.
pub(super) struct TextItem {
    visual: ShapeVisual,
    geometry: CompositionPathGeometry,
    shape: CompositionSpriteShape,
    /// Layout box in DIPs.
    size: (f32, f32),
    /// Text wider than this (DIP) ends in an ellipsis; the visual clips there too.
    max_w: f32,
    /// The width the shown text was fitted to.
    fit_w: f32,
    text: String,
    style: Style,
    /// A second shape visual drawing the same glyph geometry with the same brush, kept on top
    /// of this one with the same size and offset (the karaoke-lit copy of a lyric line).
    lit: Option<Lit>,
}

/// The lit copy of a text item and the clip that reveals it from the left.
pub(super) struct Lit {
    pub(super) visual: ShapeVisual,
    shape: CompositionSpriteShape,
    pub(super) clip: InsetClip,
}

impl TextItem {
    pub(super) fn new(
        c: &Compositor,
        parent: &ContainerVisual,
        brush: &CompositionColorBrush,
        style: Style,
    ) -> Result<Self> {
        let geometry = c.CreatePathGeometry()?;
        let shape = c.CreateSpriteShapeWithGeometry(&geometry)?;
        shape.SetFillBrush(brush)?;
        let visual = c.CreateShapeVisual()?;
        visual.Shapes()?.Append(&shape)?;
        parent.Children()?.InsertAtTop(&visual)?;
        Ok(Self {
            visual,
            geometry,
            shape,
            size: (0.0, 0.0),
            max_w: f32::INFINITY,
            fit_w: f32::INFINITY,
            text: String::new(),
            style,
            lit: None,
        })
    }

    /// Adds the lit copy above this item in `parent`: the same geometry and brush (no new
    /// surface), clipped by an inset clip. Once, at build time.
    pub(super) fn add_lit(&mut self, c: &Compositor, parent: &ContainerVisual) -> Result<()> {
        let shape = c.CreateSpriteShapeWithGeometry(&self.geometry)?;
        shape.SetFillBrush(&self.shape.FillBrush()?)?;
        let visual = c.CreateShapeVisual()?;
        visual.Shapes()?.Append(&shape)?;
        let clip = c.CreateInsetClip()?;
        visual.SetClip(&clip)?;
        parent.Children()?.InsertAbove(&visual, &self.visual)?;
        self.lit = Some(Lit {
            visual,
            shape,
            clip,
        });
        Ok(())
    }

    pub(super) fn lit(&self) -> Option<&Lit> {
        self.lit.as_ref()
    }

    pub(super) fn visual(&self) -> &ShapeVisual {
        &self.visual
    }

    /// Writes the offset of the item and of its lit copy.
    fn set_offset(&self, o: Vector3) -> Result<()> {
        if let Some(l) = &self.lit {
            l.visual.SetOffset(o)?;
        }
        self.visual.SetOffset(o)
    }

    /// Shaped width in DIPs, ignoring the clip width.
    pub(super) fn natural_width(&self) -> f32 {
        self.size.0
    }

    /// Visible width in DIPs.
    pub(super) fn width(&self) -> f32 {
        self.size.0.min(self.max_w)
    }

    pub(super) fn set_max_width(&mut self, w: f32) {
        self.max_w = w;
    }

    /// Re-shapes only when the text or its room changed (never from the tick).
    pub(super) fn set(&mut self, shaper: &TextShaper, text: &str, scale: f32) -> Result<()> {
        if self.text != text
            || self.fit_w != self.max_w
            || self.size == (0.0, 0.0) && !text.is_empty()
        {
            let shaped = shaper.fit(text, self.style, self.max_w)?;
            self.fit_w = self.max_w;
            self.geometry.SetPath(&shaped.path)?;
            self.size = shaped.size;
            text.clone_into(&mut self.text);
        }
        self.rescale(scale)
    }

    /// Glyphs are in DIPs; the shape transform scales them to pixels inside a padded visual.
    pub(super) fn rescale(&self, s: f32) -> Result<()> {
        let pad = INK_PAD * s;
        let size = v2(
            (self.width() * s + 2.0 * pad).ceil(),
            (self.size.1 * s + 2.0 * pad).ceil(),
        );
        let m = Matrix3x2 {
            M11: s,
            M12: 0.0,
            M21: 0.0,
            M22: s,
            M31: pad,
            M32: pad,
        };
        if let Some(l) = &self.lit {
            l.visual.SetSize(size)?;
            l.shape.SetTransformMatrix(m)?;
        }
        self.visual.SetSize(size)?;
        self.shape.SetTransformMatrix(m)
    }

    /// Places the layout box's top-left at (x, y) DIP in its parent, on whole pixels.
    pub(super) fn place(&self, x: f32, y: f32, scale: f32) -> Result<()> {
        let pad = INK_PAD * scale;
        self.set_offset(v3((x * scale).round() - pad, (y * scale).round() - pad))
    }

    /// Places the layout box centred on (cx, cy) DIP.
    pub(super) fn center(&self, cx: f32, cy: f32, scale: f32) -> Result<()> {
        self.place(cx - self.width() * 0.5, cy - self.size.1 * 0.5, scale)
    }

    /// Left edge at `x`, vertically centred on `cy`, physical pixels. Tick-safe.
    pub(super) fn left_px(&self, x: f32, cy: f32, scale: f32) -> Result<()> {
        let pad = INK_PAD * scale;
        let h = self.size.1 * scale;
        self.set_offset(v3(x.round() - pad, (cy - h * 0.5).round() - pad))
    }

    /// Fill brush of the glyphs (used where text sits on a light fill).
    pub(super) fn set_brush(&self, brush: &CompositionColorBrush) -> Result<()> {
        self.shape.SetFillBrush(brush)
    }

    /// Centres the layout box on (cx, cy) physical pixels. Tick-safe.
    pub(super) fn center_px(&self, cx: f32, cy: f32, scale: f32) -> Result<()> {
        let pad = INK_PAD * scale;
        let (w, h) = (self.width() * scale, self.size.1 * scale);
        self.set_offset(v3(
            (cx - w * 0.5).round() - pad,
            (cy - h * 0.5).round() - pad,
        ))
    }
}

/// Outer margin of a glyph or label beside Mochi, DIP.
const PET_EDGE: f32 = 14.0;
/// Air between Mochi's body box and what stands beside it, DIP (props float there).
const PET_GAP: f32 = 16.0;

/// Room taken left and right of Mochi with the outer margins, DIP (0: nothing there). `lead`:
/// the glyph with its gap (0: none). `label`: the label's width. The artwork takes the left
/// end, so a glyph then stands with its label. Pure.
fn pet_sides(art: bool, lead: f32, label: Option<f32>) -> (f32, f32) {
    let glyph = if label.is_some() { lead } else { 0.0 };
    match (art, label) {
        (true, Some(l)) => (media_view::THUMB_ROOM, PET_EDGE + glyph + l),
        (true, None) => (media_view::THUMB_ROOM, media_view::BARS_ROOM),
        (false, Some(l)) if glyph > 0.0 => (PET_EDGE + glyph - REC_GAP, PET_EDGE + l),
        (false, Some(l)) => (0.0, PET_EDGE + l),
        (false, None) => (0.0, 0.0),
    }
}

/// Resting pill width around Mochi: always in the middle, so both sides get the wider room.
/// Pure.
fn pet_width((l, r): (f32, f32)) -> f32 {
    let side = l.max(r);
    if side <= 0.0 {
        return REST_W;
    }
    (mochi::SLOT + 2.0 * (side + PET_GAP)).ceil().max(REST_W)
}

/// Opacity of a glyph beside the clock while its room (`glyph` wide with the gap) has sprung
/// open to `open`: 0 while it would still touch the label, 1 once the gap is there. Pure.
fn glyph_room(open: f32, glyph: f32) -> f32 {
    ((open - (glyph - REC_GAP)) / REC_GAP).clamp(0.0, 1.0)
}

/// Opacity of what stands beside Mochi in a body `w` wide: 0 while it would still touch the
/// body, 1 from half the gap on. Pure.
fn pet_room(w: f32, side: f32) -> f32 {
    (((w - mochi::SLOT) * 0.5 - side) / (PET_GAP * 0.5)).clamp(0.0, 1.0)
}

pub struct Content {
    pill: ContainerVisual,
    clock: TextItem,
    card: ContainerVisual,
    icons: Vec<TabIcon>,
    /// The gear right of the divider (opens the Settings window; it has no view).
    gear: TabIcon,
    divider: SpriteVisual,
    dot: ShapeVisual,
    dot_geom: CompositionEllipseGeometry,
    views: [ContainerVisual; TAB_COUNT],
    pub media: MediaView,
    pub notif: NotifView,
    pub controls: ControlsView,
    pub hud: HudView,
    pub clip: ClipView,
    pub shelf: ShelfView,
    pub remind: RemindView,
    pub remind_alert: RemindAlert,
    /// An agent's permission card in the Alert shape (Step 8).
    pub ask: AskCard,
    pub widgets: WidgetsView,
    pub web: WebView,
    pub stream: StreamView,
    pub agents: AgentsView,
    pub deck: DeckView,
    pub focus: FocusView,
    /// The open drawer's header (island Drawer state), in the pill.
    pub drawer: DrawerHeader,
    /// The REC / LIVE dot left of the pill's label (the label itself is the clock item).
    rec_dot: ShapeVisual,
    /// The working agent's progress left of the clock, when nothing else is in the pill (no
    /// media, no REC, no Focus, no alert).
    pub agent_ring: Ring,
    /// Hover and press over the card's buttons, and over an alert's.
    card_light: Highlight,
    pill_light: Highlight,
    /// The loops the ring and the Agents tab's bars share.
    pub agent_motion: Motion,
    /// A permission card owns the Alert shape.
    pub alert_agent: bool,
    /// The companion, while Settings › Island › Mochi Companion is on (None releases it).
    pub mochi: Option<Mochi>,
    /// The scene's unclipped overlay, Mochi's parent.
    overlay: ContainerVisual,
    /// The clock item shows a running time or a badge, not the time of day.
    pub live_label: bool,
    /// OBS records or streams: the clock item shows its line and the dot shows.
    pub rec_on: bool,
    /// The shown output is paused: the dot is dimmed.
    pub rec_dim: bool,
    /// A Focus session (Step 9d): the moon glyph left of the countdown (REC / LIVE win).
    pub focus_on: bool,
    /// The session is paused: the glyph is dimmed.
    pub focus_dim: bool,
    focus_glyph: TextItem,
    /// The Alert-like fade shows the drawer header (Drawer state).
    pub alert_drawer: bool,
    /// The reminder field's container in the Widgets tab (shown instead of the widgets).
    remind_root: ContainerVisual,
    /// The game strip's telemetry line, in the pill.
    game: TextItem,
    /// The Alert-like fade shows the game strip's line (GameStrip).
    pub alert_game: bool,
    /// The Alert shape shows the HUD content (true) or the media title (false).
    pub alert_hud: bool,
    /// A due reminder's alert takes the Alert shape over both.
    pub alert_reminder: bool,
    active: Tab,
    hovered: Option<Tab>,
    gear_hovered: bool,
    /// Magnetic pull of the hovered icon towards the pointer, DIP (ARCHITECTURE §8.4).
    pull: (f32, f32),
    scale: f32,
}

impl Content {
    pub fn new(
        c: &Compositor,
        parent: &ContainerVisual,
        overlay: &ContainerVisual,
        roles: &RoleBrushes,
    ) -> Result<Self> {
        let container = |p: &ContainerVisual| -> Result<ContainerVisual> {
            let v = c.CreateContainerVisual()?;
            p.Children()?.InsertAtTop(&v)?;
            Ok(v)
        };
        let pill = container(parent)?;
        let clock = TextItem::new(c, &pill, &roles.text, styles::PILL)?;
        let card = container(parent)?;
        let mut icons = Vec::with_capacity(TAB_COUNT);
        for _ in TABS {
            icons.push(TabIcon::new(c, &card, &roles.text)?);
        }
        let gear = TabIcon::new(c, &card, &roles.text)?;
        let divider = c.CreateSpriteVisual()?;
        divider.SetBrush(&roles.divider)?;
        card.Children()?.InsertAtTop(&divider)?;
        let dot = c.CreateShapeVisual()?;
        let dot_geom = c.CreateEllipseGeometry()?;
        let dot_shape = c.CreateSpriteShapeWithGeometry(&dot_geom)?;
        dot_shape.SetFillBrush(&roles.accent)?;
        dot.Shapes()?.Append(&dot_shape)?;
        card.Children()?.InsertAtTop(&dot)?;
        let views = [
            container(&card)?,
            container(&card)?,
            container(&card)?,
            container(&card)?,
            container(&card)?,
            container(&card)?,
            container(&card)?,
            container(&card)?,
            container(&card)?,
            container(&card)?,
            container(&card)?,
        ];
        let media = MediaView::new(c, &pill, &views[Tab::Music.index()], roles)?;
        let notif = NotifView::new(c, &views[Tab::Notifications.index()], roles)?;
        let controls = ControlsView::new(c, &views[Tab::Controls.index()], roles)?;
        let hud = HudView::new(c, &pill, roles, &media.track_brush)?;
        let clip = ClipView::new(c, &views[Tab::Clipboard.index()], roles)?;
        let shelf = ShelfView::new(c, &views[Tab::Shelf.index()], roles)?;
        let widgets = WidgetsView::new(c, &views[Tab::Widgets.index()], roles)?;
        let remind_root = container(&views[Tab::Widgets.index()])?;
        remind_root.SetOpacity(0.0)?;
        let remind = RemindView::new(c, &remind_root, roles)?;
        let game = TextItem::new(c, &pill, &roles.text, styles::TIME)?;
        game.visual().SetOpacity(0.0)?;
        let remind_alert = RemindAlert::new(c, &pill, roles)?;
        let ask = AskCard::new(c, &pill, roles)?;
        let web = WebView::new(c, &views[Tab::Web.index()], roles)?;
        let stream = StreamView::new(c, &views[Tab::Stream.index()], roles)?;
        let agents = AgentsView::new(c, &views[Tab::Agents.index()], roles)?;
        let deck = DeckView::new(c, &views[Tab::Deck.index()], roles)?;
        let focus = FocusView::new(c, &views[Tab::Focus.index()], roles)?;
        let drawer = DrawerHeader::new(c, &pill, roles)?;
        let rec_dot = c.CreateShapeVisual()?;
        let rec_geom = c.CreateEllipseGeometry()?;
        rec_geom.SetCenter(v2(REC_DOT * 0.5, REC_DOT * 0.5))?;
        rec_geom.SetRadius(v2(REC_DOT * 0.5, REC_DOT * 0.5))?;
        let rec_shape = c.CreateSpriteShapeWithGeometry(&rec_geom)?;
        let rec_brush = c.CreateColorBrush()?;
        rec_brush.SetColor(super::compositor::color(REC_RED))?;
        rec_shape.SetFillBrush(&rec_brush)?;
        rec_dot.Shapes()?.Append(&rec_shape)?;
        rec_dot.SetOpacity(0.0)?;
        pill.Children()?.InsertAtTop(&rec_dot)?;
        let agent_ring = Ring::new(c, &pill, roles)?;
        let focus_glyph = TextItem::new(c, &pill, &roles.accent, styles::SMALL_ICON)?;
        focus_glyph.visual().SetOpacity(0.0)?;
        let card_light = Highlight::new(c, &card)?;
        let pill_light = Highlight::new(c, &pill)?;
        Ok(Self {
            card_light,
            pill_light,
            pill,
            clock,
            card,
            icons,
            gear,
            divider,
            dot,
            dot_geom,
            views,
            media,
            notif,
            controls,
            hud,
            clip,
            shelf,
            remind,
            remind_alert,
            ask,
            widgets,
            web,
            stream,
            agents,
            deck,
            focus,
            drawer,
            rec_dot,
            agent_ring,
            agent_motion: Motion::new(c)?,
            alert_agent: false,
            mochi: None,
            overlay: overlay.clone(),
            live_label: false,
            rec_on: false,
            rec_dim: false,
            focus_on: false,
            focus_dim: false,
            focus_glyph,
            alert_drawer: false,
            remind_root,
            game,
            alert_game: false,
            alert_hud: false,
            alert_reminder: false,
            active: Tab::Music,
            hovered: None,
            gear_hovered: false,
            pull: (0.0, 0.0),
            scale: 1.0,
        })
    }

    /// Builds the tab icons and lays out everything static at `scale`. Called at startup and on a
    /// DPI change; texts already shown are rescaled, not re-shaped.
    pub fn rebuild(&mut self, shaper: &TextShaper, scale: f32) -> Result<()> {
        self.scale = scale;
        let s = scale;
        for (icon, tab) in self.icons.iter_mut().zip(TABS) {
            icon.rebuild(shaper.factory(), Glyph::Tab(tab), s)?;
        }
        self.gear.rebuild(shaper.factory(), Glyph::Gear, s)?;
        let d = card::divider_rect();
        self.divider
            .SetOffset(v3((d.x * s).round(), (d.y * s).round()))?;
        self.divider
            .SetSize(v2((d.w * s).max(1.0).round(), (d.h * s).round()))?;
        let r = card::DOT * 0.5 * s;
        self.dot.SetSize(v2(2.0 * r + 2.0, 2.0 * r + 2.0))?;
        self.dot_geom.SetCenter(v2(r + 1.0, r + 1.0))?;
        self.dot_geom.SetRadius(v2(r, r))?;
        self.card.SetCenterPoint(v3(CARD_W * 0.5 * s, 0.0))?;
        self.clock.rescale(s)?;
        self.media.rebuild(shaper, s)?;
        self.notif.rebuild(s)?;
        self.controls.init_text(shaper, s)?;
        self.hud.rebuild(shaper, s)?;
        self.clip.rebuild(shaper, s)?;
        self.shelf.rebuild(shaper, s)?;
        self.remind.rebuild(shaper, s)?;
        self.remind_alert.rebuild(shaper, s)?;
        self.ask.rebuild(shaper, s)?;
        self.widgets.rebuild(shaper, s)?;
        self.web.rebuild(shaper, s)?;
        self.stream.rebuild(s)?;
        self.agents.rebuild(s)?;
        self.deck.rebuild(s)?;
        self.focus.rebuild(s)?;
        self.drawer.rebuild(shaper, s)?;
        // The dot's geometry is in DIPs; the visual scales it.
        self.rec_dot.SetSize(v2(REC_DOT * s, REC_DOT * s))?;
        self.rec_dot.SetScale(Vector3 { X: s, Y: s, Z: 1.0 })?;
        self.agent_ring.rebuild(s)?;
        self.focus_glyph.set(shaper, FOCUS_GLYPH, s)?;
        self.game.rescale(s)?;
        if let Some(m) = &self.mochi {
            m.rescale(s)?;
        }
        self.update_icons()
    }

    /// Builds Mochi over the pill (on) or drops it with its surfaces and animations (off).
    /// True when it changed.
    pub fn set_mochi(&mut self, on: bool) -> Result<bool> {
        if on == self.mochi.is_some() {
            return Ok(false);
        }
        self.mochi = if on {
            let c = self.overlay.Compositor()?;
            Some(Mochi::new(&c, &self.overlay, self.scale)?)
        } else {
            None
        };
        Ok(true)
    }

    /// A due reminder's alert content (shown by the next Alert).
    pub fn show_reminder(
        &mut self,
        shaper: &TextShaper,
        r: &crate::store::db::ReminderRow,
    ) -> Result<()> {
        self.alert_reminder = true;
        self.remind_alert.show(shaper, r, self.scale)
    }

    /// The Widgets tab shows the reminder field (true) or the widgets.
    pub fn set_widgets_remind(&self, on: bool) -> Result<()> {
        self.remind_root.SetOpacity(if on { 1.0 } else { 0.0 })?;
        self.widgets.root.SetOpacity(if on { 0.0 } else { 1.0 })
    }

    /// The game strip's telemetry line, re-centred in the resting strip `f`: one offset write
    /// instead of a whole frame (the line changes every second; a full frame per sample was
    /// most of the strip's CPU in Pilox, measured).
    pub fn set_game_text(&mut self, shaper: &TextShaper, text: &str, f: &Frame) -> Result<()> {
        self.game.set(shaper, text, self.scale)?;
        let line = (PILL_LINE_DIP * f.scale).min(f.h);
        self.game.center_px(f.w * 0.5, line * 0.5, f.scale)
    }

    /// Compact clock label.
    pub fn set_clock(&mut self, shaper: &TextShaper, pill: &str) -> Result<()> {
        self.clock.set(shaper, pill, self.scale)
    }

    pub fn set_active(&mut self, tab: Tab) -> Result<()> {
        self.active = tab;
        self.update_icons()
    }

    /// Hovered tab (or the gear) and the pointer position (card-local DIP) for the magnetic
    /// pull.
    pub fn set_hovered(&mut self, tab: Option<Tab>, gear: bool, pointer: (f32, f32)) -> Result<()> {
        let icon = match tab {
            Some(t) => Some(card::icon_rect(t)),
            None => gear.then(card::gear_rect),
        };
        let pull = icon.map_or((0.0, 0.0), |r| card::magnet_pull(pointer, r.center()));
        if tab != self.hovered || gear != self.gear_hovered || pull != self.pull {
            self.hovered = tab;
            self.gear_hovered = gear;
            self.pull = pull;
            self.update_icons()?;
        }
        Ok(())
    }

    fn update_icons(&self) -> Result<()> {
        let s = self.scale;
        for (icon, tab) in self.icons.iter().zip(TABS) {
            icon.visual()
                .SetOpacity(card::icon_opacity(tab, self.active, self.hovered))?;
            let (cx, cy) = card::icon_rect(tab).center();
            let (px, py) = if self.hovered == Some(tab) {
                self.pull
            } else {
                (0.0, 0.0)
            };
            icon.center(cx + px, cy + py, s)?;
        }
        // The gear is never the active view: inactive or hovered opacity only.
        let (opacity, (px, py)) = if self.gear_hovered {
            (0.85, self.pull)
        } else {
            (0.55, (0.0, 0.0))
        };
        self.gear.visual().SetOpacity(opacity)?;
        let (cx, cy) = card::gear_rect().center();
        self.gear.center(cx + px, cy + py, s)
    }

    /// The button under the pointer, in the card or in an alert. Never from the tick.
    pub fn set_highlight(
        &mut self,
        card: Option<Spot>,
        pill: Option<Spot>,
        pressed: bool,
    ) -> Result<()> {
        self.card_light.set(card, pressed, self.scale)?;
        self.pill_light.set(pill, pressed, self.scale)
    }

    /// An agent's permission request (never from the tick).
    pub fn show_ask(&mut self, shaper: &TextShaper, tool: &str, summary: &str) -> Result<()> {
        self.alert_agent = true;
        self.ask.show_all(shaper, tool, summary, self.scale)
    }

    /// A phone that wants to pair, on the same card.
    pub fn show_pair(&mut self, shaper: &TextShaper, phone: &str) -> Result<()> {
        self.alert_agent = true;
        self.ask.show(
            shaper,
            phone,
            "wants to pair",
            ["Deny", "Allow"],
            self.scale,
        )
    }

    /// A calendar event with a meeting to join, on the same card.
    pub fn show_event(&mut self, shaper: &TextShaper, title: &str, when: &str) -> Result<()> {
        self.alert_agent = true;
        self.ask
            .show(shaper, title, when, ["Later", "Join"], self.scale)
    }

    fn alert_owner(&self) -> AlertOwner {
        if self.alert_agent {
            AlertOwner::Agent
        } else if self.alert_drawer {
            AlertOwner::Drawer
        } else if self.alert_game {
            AlertOwner::Game
        } else if self.alert_reminder {
            AlertOwner::Reminder
        } else if self.alert_hud {
            AlertOwner::Hud
        } else {
            AlertOwner::Media
        }
    }

    /// Body height the Alert shape needs for what it shows, DIP.
    pub fn alert_height(&self) -> f32 {
        match self.alert_owner() {
            AlertOwner::Agent => self.ask.height(),
            _ => super::ask_view::LINE,
        }
    }

    /// Room the glyph left of the clock takes with its gap (REC dot, moon or agent ring; they
    /// never share the pill), DIP.
    pub fn lead(&self) -> f32 {
        if self.rec_on {
            REC_DOT + REC_GAP
        } else if self.focus_on {
            self.focus_glyph.width() + REC_GAP
        } else if self.ring_on() {
            RING + REC_GAP
        } else {
            0.0
        }
    }

    /// The ring yields to media, REC and Focus: never in the pill at the same time.
    fn ring_on(&self) -> bool {
        self.agent_ring.on() && !self.rec_on && !self.focus_on && !self.media.compact_on()
    }

    /// A label stands beside Mochi: a running time (REC, LIVE, MIRROR, Focus), or the clock
    /// next to the agent's ring. The plain clock does not: idle, Mochi is alone.
    fn pet_label(&self) -> bool {
        self.live_label || self.ring_on()
    }

    /// Room the content left and right of Mochi takes, DIP.
    fn pet_sides(&self) -> (f32, f32) {
        pet_sides(
            self.media.compact_on(),
            self.lead(),
            self.pet_label().then(|| self.clock.width()),
        )
    }

    /// The bars have a place in the resting pill (beside Mochi, a running time takes it).
    pub fn bars_on(&self) -> bool {
        self.mochi.is_none() || !self.pet_label()
    }

    /// Body width the resting pill needs, DIP.
    pub fn rest_width(&self) -> f32 {
        if self.mochi.is_some() {
            return pet_width(self.pet_sides());
        }
        let side = if self.media.compact_on() {
            media_view::SIDE_ROOM
        } else {
            REST_PAD
        };
        (self.lead() + self.clock.width() + 2.0 * side)
            .ceil()
            .max(REST_W)
    }

    /// Body width the Alert shape needs for what it shows, DIP.
    pub fn alert_width(&self) -> f32 {
        match self.alert_owner() {
            AlertOwner::Media => self.media.alert_width(),
            AlertOwner::Hud => self.hud.width(),
            AlertOwner::Reminder => self.remind_alert.width(),
            AlertOwner::Agent => self.ask.width(),
            // Not in the Alert shape: the strip and the drawer have their own.
            AlertOwner::Game | AlertOwner::Drawer => ALERT_MIN_W,
        }
        .max(ALERT_MIN_W)
    }

    /// The live lyric line (Step 8b): see `MediaView::set_pill_lyric`.
    pub fn set_lyric(&mut self, shaper: &TextShaper, line: Option<&str>) -> Result<Option<f32>> {
        self.media.set_pill_lyric(shaper, line, MediaView::THUMB_X)
    }

    /// Tick path: offsets, scales and opacities only.
    pub fn apply(&self, f: &Frame) -> Result<()> {
        let s = f.scale;
        self.pill.SetOpacity(f.pill_opacity)?;
        let line = (PILL_LINE_DIP * s).min(f.h);
        // A live lyric line takes the clock's place (Step 8b); it yields to REC (app side).
        let rest = (1.0 - f.alert) * (1.0 - f.lyric);
        let w = f.w / s;
        let glyph = self.lead();
        let (label_w, art) = (self.clock.width(), self.media.compact_on());
        // Mochi stands in the middle: a glyph and its label go to the two ends, or together to
        // the right end when the artwork has the left one. They fade in as the body makes room.
        let sides = self.mochi.as_ref().map(|_| self.pet_sides());
        let (left, label_x, clock) = match sides {
            Some(p) => {
                let label_x = w - PET_EDGE - label_w * 0.5;
                let left = if art {
                    label_x - label_w * 0.5 - glyph
                } else {
                    PET_EDGE
                };
                let shown = if self.pet_label() { rest } else { 0.0 };
                (left, label_x, shown * pet_room(w, p.0.max(p.1)))
            }
            // Glyph, gap, label: centred as one group while the glyph's room springs open.
            None => {
                let left = (w - f.lead - label_w) * 0.5;
                (left, (w + f.lead) * 0.5, rest)
            }
        };
        self.clock.visual.SetOpacity(clock)?;
        self.clock.center_px(label_x * s, line * 0.5, s)?;
        let left = left * s;
        let beside = match sides {
            Some(_) => clock,
            None => clock * glyph_room(f.lead, glyph),
        };
        self.rec_dot
            .SetOffset(v3(left.round(), (line * 0.5 - REC_DOT * s * 0.5).round()))?;
        let dim = if self.rec_dim { 0.45 } else { 1.0 };
        self.rec_dot
            .SetOpacity(if self.rec_on { beside * dim } else { 0.0 })?;
        self.focus_glyph
            .center_px(left + self.focus_glyph.width() * 0.5 * s, line * 0.5, s)?;
        let ring = if self.ring_on() { beside } else { 0.0 };
        self.agent_ring
            .apply(left + RING * 0.5 * s, line * 0.5, s, ring)?;
        let moon = match (self.focus_on && !self.rec_on, self.focus_dim) {
            (false, _) => 0.0,
            (true, true) => 0.45,
            (true, false) => 1.0,
        };
        self.focus_glyph.visual.SetOpacity(beside * moon)?;
        let [media_alert, hud_alert, remind_alert, game_alert, drawer_alert, agent_alert] =
            alert_split(f.alert, self.alert_owner());
        if let Some(m) = &self.mochi {
            m.apply(f)?;
        }
        self.drawer.apply(f, drawer_alert)?;
        self.game.visual.SetOpacity(game_alert)?;
        self.game.center_px(f.w * 0.5, line * 0.5, s)?;
        let other = f.alert - media_alert;
        let (other, bars) = match sides {
            Some((l, r)) => (
                other.max(1.0 - pet_room(w, l.max(r))),
                if self.bars_on() { 1.0 } else { media_alert },
            ),
            None => (other, 1.0),
        };
        self.media
            .apply(f, media_alert, other, bars, MediaView::THUMB_X)?;
        self.hud.apply(f, hud_alert)?;
        self.remind_alert.apply(f, remind_alert)?;
        self.ask.apply(f, agent_alert)?;
        self.controls.apply(f)?;
        self.card.SetOpacity(f.card_opacity)?;
        let k = CARD_SCALE_FROM + (1.0 - CARD_SCALE_FROM) * f.card_opacity;
        self.card.SetScale(Vector3 { X: k, Y: k, Z: 1.0 })?;
        self.card
            .SetOffset(v3(((f.w - CARD_W * s) * 0.5).round(), 0.0))?;
        for (v, (o, shift)) in self
            .views
            .iter()
            .zip(f.view_opacity.iter().zip(f.view_shift.iter()))
        {
            v.SetOpacity(*o)?;
            v.SetOffset(v3((shift * s).round(), 0.0))?;
        }
        let (dx, dy) = card::dot_origin(f.dot_x);
        self.dot.SetOffset(v3(dx * s - 1.0, dy * s - 1.0))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::hud_view;

    /// Width the Alert shape rests at (island.rs target), DIP.
    const ALERT_W: f32 = 300.0;
    /// The clock label's box, a generous "12:34", DIP.
    const CLOCK_W: f32 = 44.0;

    /// Every compact-slot element with its opacity, pill-local DIP, for a body at the Alert
    /// width: the same pure pieces `ContentLayer::apply` and the views use.
    fn compact_slots(
        alert: f32,
        owner: AlertOwner,
        media_on: bool,
        mochi_on: bool,
    ) -> Vec<([f32; 4], f32)> {
        let line = PILL_LINE_DIP;
        let [media, hud, ..] = alert_split(alert, owner);
        let other = alert - media;
        let m = media_view::compact_opacity(media_on, other);
        let mut out = Vec::new();
        for r in media_view::compact_rects(ALERT_W, line, MediaView::THUMB_X) {
            out.push((r, m));
        }
        for r in hud_view::rects(ALERT_W, line) {
            out.push((r, hud));
        }
        let centre = ALERT_W * 0.5;
        if mochi_on {
            let x = centre - mochi::SLOT * 0.5;
            out.push(([x, 0.0, mochi::SLOT, mochi::BODY_H], 1.0 - alert));
        } else {
            out.push((
                [centre - CLOCK_W * 0.5, line * 0.5 - 8.0, CLOCK_W, 16.0],
                1.0 - alert,
            ));
        }
        out
    }

    fn visible(slots: &[([f32; 4], f32)]) -> Vec<[f32; 4]> {
        slots
            .iter()
            .filter(|(_, o)| *o > 0.01)
            .map(|(r, _)| *r)
            .collect()
    }

    fn intersects(a: [f32; 4], b: [f32; 4]) -> bool {
        a[0] < b[0] + b[2] && b[0] < a[0] + a[2] && a[1] < b[1] + b[3] && b[1] < a[1] + a[3]
    }

    #[test]
    fn a_glyph_shows_only_once_its_room_is_open() {
        // The moon: 16 DIP and its gap.
        let glyph = 16.0 + REC_GAP;
        assert_eq!(glyph_room(0.0, glyph), 0.0);
        assert_eq!(glyph_room(16.0, glyph), 0.0, "it would touch the label");
        assert_eq!(glyph_room(glyph, glyph), 1.0);
        assert_eq!(
            glyph_room(glyph + 2.0, glyph),
            1.0,
            "the spring's overshoot"
        );
        let mid = glyph_room(16.0 + REC_GAP * 0.5, glyph);
        assert!(mid > 0.0 && mid < 1.0);
        // No glyph: nothing to show, nothing to divide by.
        assert_eq!(glyph_room(0.0, 0.0), 1.0);
    }

    #[test]
    fn alert_goes_to_exactly_one_owner() {
        for owner in [
            AlertOwner::Media,
            AlertOwner::Hud,
            AlertOwner::Reminder,
            AlertOwner::Game,
            AlertOwner::Drawer,
            AlertOwner::Agent,
        ] {
            let s = alert_split(0.7, owner);
            assert_eq!(s[owner as usize], 0.7);
            assert_eq!(s.iter().sum::<f32>(), 0.7);
        }
    }

    #[test]
    fn beside_the_pet_nothing_touches_it() {
        // Idle: alone, in the narrowest pill.
        assert_eq!(pet_width(pet_sides(false, 0.0, None)), REST_W);
        // The clock alone is not a reason to widen the pill; a ring without a label is not drawn.
        assert_eq!(pet_sides(false, RING + REC_GAP, None), (0.0, 0.0));
        let glyph = RING + REC_GAP;
        for (art, lead, label) in [
            (true, 0.0, None),
            (true, REC_DOT + REC_GAP, Some(38.0)),
            (true, 0.0, Some(60.0)),
            (false, glyph, Some(CLOCK_W)),
            (false, 0.0, Some(60.0)),
        ] {
            let sides = pet_sides(art, lead, label);
            let w = pet_width(sides);
            let body = (w * 0.5 - mochi::SLOT * 0.5, w * 0.5 + mochi::SLOT * 0.5);
            assert!(sides.0 + PET_GAP <= body.0, "{sides:?} in {w}");
            assert!(w - sides.1 - PET_GAP >= body.1, "{sides:?} in {w}");
            let side = sides.0.max(sides.1);
            assert_eq!(pet_room(w, side), 1.0, "shown at rest");
            assert_eq!(pet_room(REST_W, side), 0.0, "hidden until there is room");
        }
    }

    #[test]
    fn hud_over_active_media_has_no_overlap() {
        for mochi_on in [false, true] {
            let v = visible(&compact_slots(1.0, AlertOwner::Hud, true, mochi_on));
            assert!(!v.is_empty());
            for (i, a) in v.iter().enumerate() {
                for b in &v[i + 1..] {
                    assert!(
                        !intersects(*a, *b),
                        "mochi {mochi_on}: {a:?} overlaps {b:?}"
                    );
                }
            }
        }
        // Without the fade the thumb sits under the HUD glyph: the test sees the old bug.
        let [thumb, _] = media_view::compact_rects(ALERT_W, PILL_LINE_DIP, MediaView::THUMB_X);
        assert!(intersects(
            thumb,
            hud_view::rects(ALERT_W, PILL_LINE_DIP)[0]
        ));
    }

    #[test]
    fn the_permission_card_hides_every_compact_slot() {
        for mochi_on in [false, true] {
            let v = visible(&compact_slots(1.0, AlertOwner::Agent, true, mochi_on));
            assert!(
                v.is_empty(),
                "mochi {mochi_on}: {v:?} bleed behind the card"
            );
        }
    }

    /// Step 8b: the live lyric pill's line, thumb and bars over a HUD or a permission card.
    #[test]
    fn alerts_hide_the_lyric_pill_and_it_returns_after() {
        for owner in [AlertOwner::Hud, AlertOwner::Agent, AlertOwner::Media] {
            let [media, ..] = alert_split(1.0, owner);
            assert_eq!(
                media_view::lyric_opacity(1.0, 1.0),
                0.0,
                "{owner:?}: line hidden"
            );
            if owner != AlertOwner::Media {
                assert_eq!(media_view::compact_opacity(true, 1.0 - media), 0.0);
            }
        }
        assert_eq!(
            media_view::lyric_opacity(1.0, 0.0),
            1.0,
            "back after the alert"
        );
        // The line never overlaps the thumb or bars, at any width up to the cap.
        for w in [200.0, 320.0, media_view::LYRIC_MAX_W] {
            let (x, sw) = media_view::lyric_slot(w, MediaView::THUMB_X);
            let [thumb, bars] =
                media_view::compact_rects_at(w, PILL_LINE_DIP, MediaView::THUMB_X, 1.0);
            assert!(x >= thumb[0] + thumb[2] && x + sw <= bars[0], "w {w}");
        }
        // Width formula: balanced gaps, capped.
        let w = media_view::lyric_pill_width(200.0, MediaView::THUMB_X);
        let (x, sw) = media_view::lyric_slot(w, MediaView::THUMB_X);
        assert!((sw - 200.0).abs() < 1.0, "slot fits the line");
        let [thumb, bars] = media_view::compact_rects_at(w, PILL_LINE_DIP, MediaView::THUMB_X, 1.0);
        assert!(((x - thumb[0] - thumb[2]) - (bars[0] - x - sw)).abs() < 1.0);
        assert_eq!(
            media_view::lyric_pill_width(2000.0, MediaView::THUMB_X),
            media_view::LYRIC_MAX_W
        );
    }

    #[test]
    fn media_slots_return_when_the_hud_lets_go() {
        let v = visible(&compact_slots(0.0, AlertOwner::Hud, true, false));
        let [thumb, bars] = media_view::compact_rects(ALERT_W, PILL_LINE_DIP, MediaView::THUMB_X);
        assert!(v.contains(&thumb) && v.contains(&bars));
        // A track-change alert keeps its thumb and bars.
        let v = visible(&compact_slots(1.0, AlertOwner::Media, true, false));
        assert!(v.contains(&thumb) && v.contains(&bars));
    }
}
