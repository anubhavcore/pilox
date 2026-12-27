//! Agents view (UI_SPEC §3 tab 4, §4 "Notifications / Agents"): three compact agent rows at the
//! top (name, hook status, a Connect / Disconnect pill; Antigravity has no hook, so no pill),
//! always shown, and below them the newest agent sessions as 48 DIP tile rows with a state chip
//! (Thinking, Running `<tool>`, Needs approval, Needs input, Done, Idle; "needs" states in the
//! accent) over the agent's progress bar.

use windows::core::Result;
use windows::UI::Composition::{
    CompositionColorBrush, CompositionRoundedRectangleGeometry, CompositionSpriteShape, Compositor,
    ContainerVisual, ShapeVisual,
};
use windows_numerics::Vector2;

use super::agent_progress::{Bar, Motion, BAR_H};
use super::button;
use super::card::{Rect, CARD_W, MIN_TARGET, PAD, TILE_GAP, TILE_RADIUS, VIEW_TOP};
use super::compositor::{color, RoleBrushes};
use super::content::{edge_thickness, tile_fill, TextItem};
use super::text::{styles, TextShaper};
use super::theme::Rgba;
use crate::modules::agents::Progress;

/// Agent rows: Claude Code, Codex, Antigravity.
pub const AGENT_ROWS: usize = 3;
/// Agents with a Connect pill (the first two rows).
pub const BUTTONS: usize = 2;
/// Pitch of an agent row: the pill's pointer target is the row's full height.
const AGENT_ROW_H: f32 = MIN_TARGET;
const ROW_H: f32 = 48.0;
/// The bar's middle in a row, and its inset from the row's sides.
const BAR_Y: f32 = ROW_H - 6.5;
const BAR_X: f32 = 12.0;
/// Session rows shown, newest first (the module keeps 32 sessions).
pub const ROWS: usize = 3;
const LIST_TOP: f32 = VIEW_TOP + AGENT_ROWS as f32 * AGENT_ROW_H + 6.0;
/// Card height of the Agents view (UI_SPEC §4, up to 300).
pub const AGENTS_H: f32 = LIST_TOP + ROWS as f32 * ROW_H + (ROWS as f32 - 1.0) * TILE_GAP + PAD;
const CHIP_H: f32 = 24.0;
const NAME_X: f32 = PAD + 12.0;
const STATUS_X: f32 = NAME_X + 92.0;
const PILL_W: f32 = 96.0;
const PILL_H: f32 = button::SMALL;
const PILL_X: f32 = CARD_W - PAD - 10.0 - PILL_W;

/// The limit's meter under its text: how far the text moves up, the bar's top below the row's
/// middle, its size; and the share at which it turns red.
const METER_LIFT: f32 = 4.0;
const METER_Y: f32 = 7.0;
const METER_H: f32 = 3.0;
const METER_W: f32 = 158.0;
const METER_HOT: f32 = 0.9;

const _: () = assert!(STATUS_X + METER_W < PILL_X);
const _: () = assert!(AGENTS_H <= 300.0);
const _: () = assert!(STATUS_X + 120.0 < PILL_X);

pub fn row_rect(i: usize) -> Rect {
    Rect {
        x: PAD,
        y: LIST_TOP + i as f32 * (ROW_H + TILE_GAP),
        w: CARD_W - 2.0 * PAD,
        h: ROW_H,
    }
}

fn agent_cy(i: usize) -> f32 {
    VIEW_TOP + (i as f32 + 0.5) * AGENT_ROW_H
}

/// The pill's pointer target: its column, the agent row's full height.
fn pill_hit_rect(i: usize) -> Rect {
    Rect {
        x: PILL_X,
        y: VIEW_TOP + i as f32 * AGENT_ROW_H,
        w: PILL_W,
        h: AGENT_ROW_H,
    }
}

/// The Connect / Disconnect pill as drawn.
pub fn pill_rect(i: usize) -> Rect {
    Rect {
        x: PILL_X,
        y: agent_cy(i) - PILL_H * 0.5,
        w: PILL_W,
        h: PILL_H,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentsTarget {
    /// A session row: focus its window.
    Row(usize),
    /// An agent's Connect / Disconnect pill (0 Claude Code, 1 Codex).
    Setup(usize),
}

/// The target under a card-local point; `buttons` says which pills are shown. Pure.
pub fn agents_hit(p: (f32, f32), rows: usize, buttons: [bool; BUTTONS]) -> Option<AgentsTarget> {
    if let Some(i) = (0..BUTTONS).find(|&i| buttons[i] && pill_hit_rect(i).contains(p)) {
        return Some(AgentsTarget::Setup(i));
    }
    (0..rows.min(ROWS))
        .find(|i| row_rect(*i).contains(p))
        .map(AgentsTarget::Row)
}

/// One session row's texts.
pub struct RowState {
    pub title: String,
    pub source: String,
    pub chip: String,
    pub needs: bool,
    pub progress: Option<Progress>,
}

/// One agent row's texts; `button` is the pill's label (None: no pill).
pub struct AgentRow {
    pub name: &'static str,
    pub status: &'static str,
    pub button: Option<&'static str>,
    /// The tightest usage limit in words and how much of it is spent (0..=1): it takes the
    /// status's place while the agent is connected.
    pub usage: Option<(String, f32)>,
}

struct Chip {
    shape: CompositionSpriteShape,
    geom: CompositionRoundedRectangleGeometry,
    text: TextItem,
}

pub struct AgentsView {
    rows: ShapeVisual,
    geoms: Vec<CompositionRoundedRectangleGeometry>,
    titles: Vec<TextItem>,
    sources: Vec<TextItem>,
    chips: Vec<Chip>,
    bar_visual: ShapeVisual,
    bars: Vec<Bar>,
    pills: ShapeVisual,
    pill_geoms: Vec<CompositionRoundedRectangleGeometry>,
    pill_texts: Vec<TextItem>,
    names: Vec<TextItem>,
    statuses: Vec<TextItem>,
    /// Spent share of the limit under each agent's text: the track, then its fill.
    meters: Vec<[CompositionRoundedRectangleGeometry; 2]>,
    meter_fill: Vec<CompositionSpriteShape>,
    spent: [Option<f32>; AGENT_ROWS],
    plain: CompositionColorBrush,
    hot: CompositionColorBrush,
    empty: TextItem,
    tile: CompositionColorBrush,
    needs_fill: CompositionColorBrush,
    /// Session rows in use; the others are drawn at zero size.
    count: usize,
    /// Pills shown.
    buttons: [bool; BUTTONS],
    scale: f32,
}

fn v2(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

impl AgentsView {
    pub fn new(c: &Compositor, view: &ContainerVisual, roles: &RoleBrushes) -> Result<Self> {
        let rows = c.CreateShapeVisual()?;
        view.Children()?.InsertAtTop(&rows)?;
        let mut geoms = Vec::with_capacity(ROWS);
        let mut titles = Vec::with_capacity(ROWS);
        let mut sources = Vec::with_capacity(ROWS);
        let mut chips = Vec::with_capacity(ROWS);
        for _ in 0..ROWS {
            let g = c.CreateRoundedRectangleGeometry()?;
            let s = c.CreateSpriteShapeWithGeometry(&g)?;
            tile_fill(&s, roles)?;
            rows.Shapes()?.Append(&s)?;
            geoms.push(g);
            let cg = c.CreateRoundedRectangleGeometry()?;
            let cs = c.CreateSpriteShapeWithGeometry(&cg)?;
            tile_fill(&cs, roles)?;
            rows.Shapes()?.Append(&cs)?;
            titles.push(TextItem::new(c, view, &roles.text, styles::TITLE)?);
            sources.push(TextItem::new(
                c,
                view,
                &roles.text_secondary,
                styles::SECONDARY,
            )?);
            chips.push(Chip {
                shape: cs,
                geom: cg,
                text: TextItem::new(c, view, &roles.text, styles::SECONDARY)?,
            });
        }
        let bar_visual = c.CreateShapeVisual()?;
        view.Children()?.InsertAtTop(&bar_visual)?;
        let bars = (0..ROWS)
            .map(|_| Bar::new(c, &bar_visual, roles))
            .collect::<Result<Vec<_>>>()?;
        let pills = c.CreateShapeVisual()?;
        view.Children()?.InsertAtTop(&pills)?;
        let mut pill_geoms = Vec::with_capacity(BUTTONS);
        let mut pill_texts = Vec::with_capacity(BUTTONS);
        for _ in 0..BUTTONS {
            let g = c.CreateRoundedRectangleGeometry()?;
            let s = c.CreateSpriteShapeWithGeometry(&g)?;
            s.SetFillBrush(&roles.button)?;
            pills.Shapes()?.Append(&s)?;
            pill_geoms.push(g);
            pill_texts.push(TextItem::new(c, view, &roles.text, styles::SECONDARY)?);
        }
        let mut meters = Vec::with_capacity(AGENT_ROWS);
        let mut meter_fill = Vec::with_capacity(AGENT_ROWS);
        for _ in 0..AGENT_ROWS {
            let track = c.CreateRoundedRectangleGeometry()?;
            let s = c.CreateSpriteShapeWithGeometry(&track)?;
            s.SetFillBrush(&roles.button)?;
            pills.Shapes()?.Append(&s)?;
            let fill = c.CreateRoundedRectangleGeometry()?;
            let s = c.CreateSpriteShapeWithGeometry(&fill)?;
            s.SetFillBrush(&roles.text)?;
            pills.Shapes()?.Append(&s)?;
            meters.push([track, fill]);
            meter_fill.push(s);
        }
        let hot = c.CreateColorBrushWithColor(color(super::stream_view::REC_RED))?;
        let mut names = Vec::with_capacity(AGENT_ROWS);
        let mut statuses = Vec::with_capacity(AGENT_ROWS);
        for _ in 0..AGENT_ROWS {
            names.push(TextItem::new(c, view, &roles.text, styles::TITLE)?);
            statuses.push(TextItem::new(
                c,
                view,
                &roles.text_secondary,
                styles::SECONDARY,
            )?);
        }
        let empty = TextItem::new(c, view, &roles.text_secondary, styles::SECONDARY)?;
        let needs_fill = c.CreateColorBrush()?;
        Ok(Self {
            rows,
            geoms,
            titles,
            sources,
            chips,
            bar_visual,
            bars,
            pills,
            pill_geoms,
            pill_texts,
            names,
            statuses,
            meters,
            meter_fill,
            spent: [None; AGENT_ROWS],
            plain: roles.text.clone(),
            hot,
            empty,
            tile: roles.tile.clone(),
            needs_fill,
            count: 0,
            buttons: [false; BUTTONS],
            scale: 1.0,
        })
    }

    pub fn set_accent(&self, accent: Rgba) -> Result<()> {
        self.needs_fill.SetColor(color(accent.with_alpha(0.3)))
    }

    /// Pills shown (for the hit test).
    pub fn buttons(&self) -> [bool; BUTTONS] {
        self.buttons
    }

    pub fn rebuild(&mut self, scale: f32) -> Result<()> {
        self.scale = scale;
        let s = scale;
        for v in [&self.rows, &self.pills] {
            v.SetSize(v2(CARD_W * s, AGENTS_H * s))?;
            edge_thickness(v, s)?;
        }
        self.bar_visual.SetSize(v2(CARD_W * s, AGENTS_H * s))?;
        for t in self.titles.iter_mut().chain(self.sources.iter_mut()) {
            t.set_max_width(CARD_W - 2.0 * PAD - 24.0 - 140.0);
        }
        for n in &mut self.names {
            n.set_max_width(STATUS_X - NAME_X - 8.0);
        }
        for t in &mut self.pill_texts {
            t.set_max_width(PILL_W - 12.0);
        }
        self.empty.set_max_width(CARD_W - 2.0 * PAD);
        self.layout()
    }

    fn layout(&self) -> Result<()> {
        let s = self.scale;
        for (i, g) in self.geoms.iter().enumerate() {
            let r = row_rect(i);
            let on = if i < self.count { 1.0 } else { 0.0 };
            g.SetOffset(v2(r.x * s, r.y * s))?;
            g.SetSize(v2(r.w * s * on, r.h * s * on))?;
            g.SetCornerRadius(v2(TILE_RADIUS * s, TILE_RADIUS * s))?;
        }
        for (i, (t, src)) in self.titles.iter().zip(&self.sources).enumerate() {
            let r = row_rect(i);
            t.rescale(s)?;
            src.rescale(s)?;
            t.place(r.x + 12.0, r.y + 3.0, s)?;
            src.place(r.x + 12.0, r.y + 21.0, s)?;
            self.bars[i].place(r.x + BAR_X, r.y + BAR_Y, r.w - 2.0 * BAR_X, s)?;
            let chip = &self.chips[i];
            chip.text.rescale(s)?;
            let w = if i < self.count {
                chip.text.width() + 20.0
            } else {
                0.0
            };
            let (cx, cy) = (
                r.x + r.w - 10.0 - w,
                r.y + (BAR_Y - BAR_H * 0.5 - CHIP_H) * 0.5,
            );
            chip.geom.SetOffset(v2(cx * s, cy * s))?;
            chip.geom.SetSize(v2(w * s, CHIP_H * s))?;
            chip.geom
                .SetCornerRadius(v2(CHIP_H * 0.5 * s, CHIP_H * 0.5 * s))?;
            chip.text.center(cx + w * 0.5, cy + CHIP_H * 0.5, s)?;
        }
        for (i, (n, st)) in self.names.iter().zip(&self.statuses).enumerate() {
            let cy = agent_cy(i);
            n.rescale(s)?;
            st.rescale(s)?;
            n.center(NAME_X + n.width() * 0.5, cy, s)?;
            let spent = self.spent[i];
            let lift = if spent.is_some() { METER_LIFT } else { 0.0 };
            st.center(STATUS_X + st.width() * 0.5, cy - lift, s)?;
            let share = spent.unwrap_or(0.0).clamp(0.0, 1.0);
            let h = if spent.is_some() { METER_H } else { 0.0 };
            for (g, w) in self.meters[i].iter().zip([METER_W, METER_W * share]) {
                g.SetOffset(v2(STATUS_X * s, (cy + METER_Y) * s))?;
                g.SetSize(v2(w * s, h * s))?;
                g.SetCornerRadius(v2(h * 0.5 * s, h * 0.5 * s))?;
            }
        }
        for (i, (g, t)) in self.pill_geoms.iter().zip(&self.pill_texts).enumerate() {
            let cy = agent_cy(i);
            let on = if self.buttons[i] { 1.0 } else { 0.0 };
            g.SetOffset(v2(PILL_X * s, (cy - PILL_H * 0.5) * s))?;
            g.SetSize(v2(PILL_W * s * on, PILL_H * s * on))?;
            g.SetCornerRadius(v2(PILL_H * 0.5 * s, PILL_H * 0.5 * s))?;
            t.rescale(s)?;
            t.center(PILL_X + PILL_W * 0.5, cy, s)?;
        }
        self.empty.rescale(s)?;
        self.empty.center(
            CARD_W * 0.5,
            LIST_TOP + (ROW_H * 3.0 + TILE_GAP * 2.0) * 0.5,
            s,
        )?;
        Ok(())
    }

    /// The agent rows and the session rows ("No agent sessions yet" when there is none).
    /// Re-shapes only the texts that changed; called on a state change, never from the tick.
    pub fn set(
        &mut self,
        shaper: &TextShaper,
        rows: &[RowState],
        agents: &[AgentRow; AGENT_ROWS],
        loops: (&Motion, bool),
    ) -> Result<()> {
        let s = self.scale;
        for (i, b) in self.bars.iter_mut().enumerate() {
            b.set(loops.0, rows.get(i).and_then(|r| r.progress), loops.1)?;
        }
        self.count = rows.len().min(ROWS);
        for i in 0..ROWS {
            let r = rows.get(i);
            self.titles[i].set(shaper, r.map_or("", |r| &r.title), s)?;
            self.sources[i].set(shaper, r.map_or("", |r| &r.source), s)?;
            self.chips[i]
                .text
                .set(shaper, r.map_or("", |r| &r.chip), s)?;
            let fill = if r.is_some_and(|r| r.needs) {
                &self.needs_fill
            } else {
                &self.tile
            };
            self.chips[i].shape.SetFillBrush(fill)?;
            self.chips[i]
                .text
                .visual()
                .SetOpacity(if r.is_some() { 1.0 } else { 0.0 })?;
        }
        // "Disconnect" is the button of a connected agent.
        let connected = agents.iter().any(|a| a.button == Some("Disconnect"));
        let empty = match (rows.is_empty(), connected) {
            (true, true) => "No agent sessions yet",
            (true, false) => "Connect an agent to see its work here",
            (false, _) => "",
        };
        self.empty.set(shaper, empty, s)?;
        for (i, a) in agents.iter().enumerate() {
            let pill = i < BUTTONS && a.button.is_some();
            if i < BUTTONS {
                self.buttons[i] = pill;
                self.pill_texts[i].set(shaper, a.button.unwrap_or(""), s)?;
            }
            // A long status (an error) takes the pill's room when there is no pill.
            let max = if pill {
                PILL_X - 8.0
            } else {
                CARD_W - PAD - 10.0
            } - STATUS_X;
            self.statuses[i].set_max_width(max);
            self.names[i].set(shaper, a.name, s)?;
            // Limits say more than "Connected" (the app gives them to a connected agent only).
            let usage = a.usage.as_ref();
            self.spent[i] = usage.map(|(_, share)| *share);
            let hot = usage.is_some_and(|(_, share)| *share >= METER_HOT);
            self.meter_fill[i].SetFillBrush(if hot { &self.hot } else { &self.plain })?;
            self.statuses[i].set(shaper, usage.map_or(a.status, |(t, _)| t), s)?;
        }
        self.layout()
    }

    /// The tab is not on screen: no bar keeps moving.
    pub fn rest(&mut self, m: &Motion) -> Result<()> {
        self.bars.iter_mut().try_for_each(|b| b.set(m, None, false))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_and_pills_hit() {
        let both = [true, true];
        assert_eq!(
            agents_hit(row_rect(0).center(), 3, both),
            Some(AgentsTarget::Row(0))
        );
        assert_eq!(
            agents_hit(row_rect(2).center(), 3, both),
            Some(AgentsTarget::Row(2))
        );
        assert_eq!(
            agents_hit(row_rect(2).center(), 2, both),
            None,
            "no third session"
        );
        assert_eq!(
            agents_hit(pill_hit_rect(0).center(), 0, both),
            Some(AgentsTarget::Setup(0))
        );
        assert_eq!(
            agents_hit(pill_hit_rect(1).center(), 2, both),
            Some(AgentsTarget::Setup(1)),
            "pills stay with sessions shown"
        );
        assert_eq!(
            agents_hit(pill_hit_rect(1).center(), 0, [true, false]),
            None,
            "no pill, no target"
        );
        assert_eq!(
            agents_hit(pill_hit_rect(2).center(), 0, both),
            None,
            "Antigravity has no pill"
        );
        assert_eq!(
            agents_hit((STATUS_X + 10.0, agent_cy(0)), 0, both),
            None,
            "the status text is not a target"
        );
    }

    #[test]
    fn layout_fits() {
        let p = pill_hit_rect(1);
        assert!(p.x + p.w <= CARD_W - PAD);
        assert!(p.h >= MIN_TARGET);
        assert!(p.y + p.h <= LIST_TOP, "pills above the session list");
        assert!(pill_hit_rect(2).y + AGENT_ROW_H + 6.0 <= row_rect(0).y);
        let last = row_rect(ROWS - 1);
        assert!(last.y + last.h + PAD <= AGENTS_H);
        assert!(
            ROWS as f32 * ROW_H > AGENT_ROWS as f32 * AGENT_ROW_H,
            "sessions keep most height"
        );
    }
}
