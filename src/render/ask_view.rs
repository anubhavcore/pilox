//! The permission card (Step 8): an agent's pending PermissionRequest shown in the Alert shape.
//! A small amber dot, the tool's name (primary, semibold) and what it wants to do (secondary), a
//! neutral Deny pill, the filled accent Allow pill (the primary action, on the right) and a quiet
//! close glyph that dismisses the card unanswered. A command too long for the line stands in rows
//! under it, always whole: Allow runs all of it. Built once; `show` reshapes the texts, `apply`
//! (tick path) only writes offsets and opacities.

use windows::core::Result;
use windows::UI::Composition::{
    CompositionEllipseGeometry, CompositionRoundedRectangleGeometry, CompositionSpriteShape,
    Compositor, ContainerVisual, ShapeVisual,
};
use windows_numerics::Vector2;

use super::button;
use super::card::Rect;
use super::compositor::{color, RoleBrushes};
use super::content::{edge_thickness, TextItem};
use super::island::Frame;
use super::text::{styles, Face, Style, TextShaper};
use super::theme::Rgba;

/// Widest the card gets, DIP.
pub const ASK_W: f32 = 360.0;
/// The Alert shape's height (island.rs), DIP; the card's when its text fits beside the buttons.
pub const LINE: f32 = 44.0;
/// Rows of a longer command under that line.
pub const MAX_ROWS: usize = 6;
const ROW_H: f32 = 17.0;
/// Under the last row, DIP.
const ROWS_FOOT: f32 = 13.0;
/// Right of the rows, DIP.
const ROWS_END: f32 = 18.0;
const DOT_X: f32 = 17.0;
const DOT_R: f32 = 3.5;
const TEXT_X: f32 = 30.0;
/// Between the tool's name and the summary, DIP.
const TEXT_GAP: f32 = 6.0;
/// A long name leaves the summary this much, DIP: without it the card would not say that there
/// is more to know.
const SUMMARY_MIN: f32 = 48.0;
const PILL_H: f32 = button::SMALL;
const ALLOW_W: f32 = 60.0;
const DENY_W: f32 = 56.0;
const PILL_GAP: f32 = 6.0;
const CLOSE: f32 = button::SMALL;
const CLOSE_GAP: f32 = 4.0;
const EDGE: f32 = 9.0;
/// The summary stops this far before the Deny pill, DIP.
const TEXT_END_GAP: f32 = 10.0;
const AMBER: Rgba = Rgba::hex(0xF5A524, 1.0);
const CLOSE_GLYPH: char = '\u{E711}';
const PILL_LABEL: Style = Style {
    face: Face::Text,
    size: 12.0,
    semibold: true,
    tabular: false,
};

/// What a click on the card does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AskTarget {
    Allow,
    Deny,
    Dismiss,
    /// Anywhere else on the card: the agent's window comes forward, the card stays.
    Focus,
}

/// The card's pieces in a body `w` DIP wide, `[deny, allow, close]`: laid out for a card
/// `card` DIP wide and centred, so a body still growing towards it clips the edges instead of
/// crowding them. Pure.
pub fn ask_rects(w: f32, card: f32) -> [Rect; 3] {
    let off = (w - card) * 0.5;
    let close = Rect {
        x: off + card - EDGE - CLOSE,
        y: (LINE - CLOSE) * 0.5,
        w: CLOSE,
        h: CLOSE,
    };
    let py = (LINE - PILL_H) * 0.5;
    let allow = Rect {
        x: close.x - CLOSE_GAP - ALLOW_W,
        y: py,
        w: ALLOW_W,
        h: PILL_H,
    };
    let deny = Rect {
        x: allow.x - PILL_GAP - DENY_W,
        y: py,
        w: DENY_W,
        h: PILL_H,
    };
    [deny, allow, close]
}

/// Room for the tool's name, the gap and the summary in the widest card, DIP.
pub fn text_room() -> f32 {
    ask_rects(ASK_W, ASK_W)[0].x - TEXT_END_GAP - TEXT_X
}

/// Room for the tool's name before a summary `summary` DIP wide (0: none). Pure.
fn tool_room(summary: f32) -> f32 {
    if summary <= 0.0 {
        return text_room();
    }
    text_room() - TEXT_GAP - summary.min(SUMMARY_MIN)
}

/// Width of a card whose texts take `text` DIP. Pure.
pub fn card_width(text: f32) -> f32 {
    (ASK_W - text_room() + text).ceil().min(ASK_W)
}

/// Height of a card with `rows` rows under its line, DIP. Pure.
pub fn card_height(rows: usize) -> f32 {
    if rows == 0 {
        LINE
    } else {
        LINE + rows as f32 * ROW_H + ROWS_FOOT
    }
}

/// `text` in rows at most `max_w` wide, broken at blanks, inside a word only when it is wider
/// than a row; its own lines stay apart. None when it needs more than `max` rows. Pure.
pub fn wrap_rows(
    text: &str,
    max_w: f32,
    max: usize,
    measure: impl Fn(&str) -> f32,
) -> Option<Vec<String>> {
    let mut rows: Vec<String> = Vec::new();
    for line in text.lines() {
        let mut row = String::new();
        for word in line.split(' ') {
            let longer = if row.is_empty() {
                word.to_owned()
            } else {
                format!("{row} {word}")
            };
            if measure(&longer) <= max_w {
                row = longer;
                continue;
            }
            if !row.is_empty() {
                rows.push(std::mem::take(&mut row));
            }
            for ch in word.chars() {
                row.push(ch);
                if measure(&row) > max_w && row.chars().count() > 1 {
                    row.pop();
                    rows.push(std::mem::take(&mut row));
                    row.push(ch);
                }
            }
            if rows.len() > max {
                return None;
            }
        }
        rows.push(row);
    }
    (rows.len() <= max).then_some(rows)
}

/// The target under `p` (pill-local DIP) in a body of `body` DIP (width, height) that shows a
/// card `card` DIP wide; None off the card. The pills' targets reach half-way into the gaps and
/// over the line's full height; the rows under it belong to the card. Pure.
pub fn ask_hit(p: (f32, f32), body: (f32, f32), card: f32) -> Option<AskTarget> {
    let (w, h) = body;
    if p.0 < 0.0 || p.0 >= w || p.1 < 0.0 || p.1 >= h {
        return None;
    }
    if p.1 >= LINE {
        return Some(AskTarget::Focus);
    }
    let [deny, allow, close] = ask_rects(w, card);
    let within = |r: &Rect, pad_l: f32, pad_r: f32| p.0 >= r.x - pad_l && p.0 < r.x + r.w + pad_r;
    Some(if within(&close, CLOSE_GAP * 0.5, EDGE) {
        AskTarget::Dismiss
    } else if within(&allow, PILL_GAP * 0.5, CLOSE_GAP * 0.5) {
        AskTarget::Allow
    } else if within(&deny, PILL_GAP * 0.5, PILL_GAP * 0.5) {
        AskTarget::Deny
    } else {
        AskTarget::Focus
    })
}

/// What stands in the rows: `summary`, and before it the tool's name when that is wider than its
/// place beside the buttons, where it is cut. Pure.
fn rows_text(tool: &str, name: f32, summary: &str) -> String {
    if name <= text_room() {
        return summary.to_owned();
    }
    format!("{tool}\n{summary}").trim_end().to_owned()
}

/// `text` cut at the end with an ellipsis so `measure` of it is at most `max_w`. Pure.
pub fn fit_end(text: &str, max_w: f32, measure: impl Fn(&str) -> f32) -> String {
    if measure(text) <= max_w {
        return text.to_owned();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut n = chars.len();
    while n > 0 {
        n -= 1;
        let mut s: String = chars[..n].iter().collect::<String>().trim_end().to_owned();
        s.push('\u{2026}');
        if measure(&s) <= max_w {
            return s;
        }
    }
    String::new()
}

fn v2(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

struct Pill {
    geom: CompositionRoundedRectangleGeometry,
    label: TextItem,
}

pub struct AskCard {
    root: ContainerVisual,
    shapes: ShapeVisual,
    dot: CompositionEllipseGeometry,
    deny: Pill,
    allow: Pill,
    tool: TextItem,
    summary: TextItem,
    close: TextItem,
    /// A longer command, under the line.
    rows: Vec<TextItem>,
    /// Rows in use.
    used: usize,
    /// Everything asked about is on the card.
    whole: bool,
    /// Width of the card around its texts, DIP.
    width: f32,
}

impl AskCard {
    pub fn new(c: &Compositor, pill: &ContainerVisual, roles: &RoleBrushes) -> Result<Self> {
        let root = c.CreateContainerVisual()?;
        root.SetOpacity(0.0)?;
        pill.Children()?.InsertAtTop(&root)?;
        let shapes = c.CreateShapeVisual()?;
        root.Children()?.InsertAtTop(&shapes)?;
        let dot = c.CreateEllipseGeometry()?;
        let dot_shape = c.CreateSpriteShapeWithGeometry(&dot)?;
        dot_shape.SetFillBrush(&c.CreateColorBrushWithColor(color(AMBER))?)?;
        shapes.Shapes()?.Append(&dot_shape)?;
        let round = |fill: Option<&windows::UI::Composition::CompositionColorBrush>| -> Result<
            (CompositionRoundedRectangleGeometry, CompositionSpriteShape),
        > {
            let g = c.CreateRoundedRectangleGeometry()?;
            let s = c.CreateSpriteShapeWithGeometry(&g)?;
            match fill {
                Some(f) => s.SetFillBrush(f)?,
                None => s.SetFillBrush(&roles.button)?,
            }
            shapes.Shapes()?.Append(&s)?;
            Ok((g, s))
        };
        let (deny_g, _) = round(None)?;
        let (allow_g, _) = round(Some(&roles.accent))?;
        // Text on the accent fill: near-black, as the widgets' accent chips use.
        let on_accent = c.CreateColorBrushWithColor(windows::UI::Color {
            A: 235,
            R: 16,
            G: 16,
            B: 16,
        })?;
        let deny = Pill {
            geom: deny_g,
            label: TextItem::new(c, &root, &roles.text, PILL_LABEL)?,
        };
        let allow = Pill {
            geom: allow_g,
            label: TextItem::new(c, &root, &on_accent, PILL_LABEL)?,
        };
        let tool = TextItem::new(c, &root, &roles.text, styles::TITLE)?;
        let summary = TextItem::new(c, &root, &roles.text_secondary, styles::SECONDARY)?;
        let close = TextItem::new(c, &root, &roles.text_secondary, styles::SMALL_ICON)?;
        let rows = (0..MAX_ROWS)
            .map(|_| TextItem::new(c, &root, &roles.text_secondary, styles::SECONDARY))
            .collect::<Result<Vec<_>>>()?;
        Ok(Self {
            root,
            shapes,
            dot,
            deny,
            allow,
            tool,
            summary,
            close,
            rows,
            used: 0,
            whole: false,
            width: ASK_W,
        })
    }

    pub fn rebuild(&mut self, shaper: &TextShaper, scale: f32) -> Result<()> {
        self.deny.label.rescale(scale)?;
        self.allow.label.rescale(scale)?;
        self.close.set(shaper, &CLOSE_GLYPH.to_string(), scale)?;
        self.tool.rescale(scale)?;
        self.summary.rescale(scale)?;
        for r in &self.rows {
            r.rescale(scale)?;
        }
        self.dot.SetRadius(v2(DOT_R * scale, DOT_R * scale))?;
        edge_thickness(&self.shapes, scale)
    }

    /// Body width the card needs, DIP.
    pub fn width(&self) -> f32 {
        self.width
    }

    /// Body height the card needs, DIP.
    pub fn height(&self) -> f32 {
        card_height(self.used)
    }

    /// Whether the last `show_all` found room for all of its text.
    pub fn whole(&self) -> bool {
        self.whole
    }

    /// An agent's request: `summary` beside the tool's name when it fits there, else in rows
    /// under it. `whole` is false when even they are too few.
    pub fn show_all(
        &mut self,
        shaper: &TextShaper,
        tool: &str,
        summary: &str,
        scale: f32,
    ) -> Result<()> {
        // Until all of it stands there: a card that failed half-way must not be answered.
        self.whole = false;
        let measure = |s: &str| shaper.measure(s, styles::SECONDARY).unwrap_or(f32::MAX);
        let name = shaper.measure(tool, styles::TITLE)?;
        let summary = &rows_text(tool, name, summary);
        let one_line = !summary.contains('\n') && name + TEXT_GAP + measure(summary) <= text_room();
        if one_line || summary.is_empty() {
            self.show(shaper, tool, summary, ["Deny", "Allow"], scale)?;
            self.whole = true;
            return Ok(());
        }
        let rows = wrap_rows(summary, ASK_W - TEXT_X - ROWS_END, MAX_ROWS, measure);
        self.show(shaper, tool, "", ["Deny", "Allow"], scale)?;
        let Some(rows) = rows else {
            return Ok(());
        };
        self.used = rows.len();
        for (item, text) in self.rows.iter_mut().zip(&rows) {
            item.set(shaper, text, scale)?;
        }
        self.width = ASK_W;
        self.whole = true;
        Ok(())
    }

    /// The card's texts and its two buttons, the quiet one first (never from the tick), on one
    /// line. A calendar event borrows the card: Later and Join.
    pub fn show(
        &mut self,
        shaper: &TextShaper,
        tool: &str,
        summary: &str,
        labels: [&str; 2],
        scale: f32,
    ) -> Result<()> {
        self.used = 0;
        for r in &mut self.rows {
            r.set(shaper, "", scale)?;
        }
        self.deny.label.set(shaper, labels[0], scale)?;
        self.allow.label.set(shaper, labels[1], scale)?;
        let measure = |s: &str| shaper.measure(s, styles::SECONDARY).unwrap_or(f32::MAX);
        let wide = if summary.is_empty() {
            0.0
        } else {
            measure(summary)
        };
        self.tool.set_max_width(tool_room(wide));
        self.tool.set(shaper, tool, scale)?;
        let left = text_room() - self.tool.width() - TEXT_GAP;
        let fitted = fit_end(summary, left, measure);
        self.summary.set_max_width(left.max(0.0));
        self.summary.set(shaper, &fitted, scale)?;
        let mut text = self.tool.width();
        if !fitted.is_empty() {
            text += TEXT_GAP + self.summary.width();
        }
        self.width = card_width(text);
        Ok(())
    }

    /// Tick path: positions inside the current body.
    pub fn apply(&self, f: &Frame, opacity: f32) -> Result<()> {
        self.root.SetOpacity(opacity)?;
        if opacity <= 0.0 {
            return Ok(());
        }
        let s = f.scale;
        let w = f.w / s;
        let line = (LINE * s).min(f.h);
        self.shapes.SetSize(v2(f.w, line))?;
        let mid = (line * 0.5).round();
        let off = (w - self.width) * 0.5;
        self.dot.SetCenter(v2(((off + DOT_X) * s).round(), mid))?;
        let x = (off + TEXT_X) * s;
        self.tool.left_px(x, mid, s)?;
        self.summary
            .left_px(x + (self.tool.width() + TEXT_GAP) * s, mid, s)?;
        for (i, r) in self.rows[..self.used].iter().enumerate() {
            let cy = line + ((i as f32 + 0.5) * ROW_H * s).round();
            r.left_px(x, cy, s)?;
        }
        let [deny, allow, close] = ask_rects(w, self.width);
        for (p, r) in [(&self.deny, deny), (&self.allow, allow)] {
            p.geom.SetOffset(v2((r.x * s).round(), (r.y * s).round()))?;
            p.geom.SetSize(v2((r.w * s).round(), (r.h * s).round()))?;
            let k = (r.h * 0.5 * s).round();
            p.geom.SetCornerRadius(v2(k, k))?;
            let (cx, _) = r.center();
            p.label.center_px(cx * s, mid, s)?;
        }
        let (cx, _) = close.center();
        self.close.center_px(cx * s, mid, s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pills_fit_and_keep_their_gaps() {
        let [deny, allow, close] = ask_rects(ASK_W, ASK_W);
        assert!(close.x + close.w <= ASK_W - EDGE + 0.01);
        assert!((allow.x + allow.w + CLOSE_GAP - close.x).abs() < 0.01);
        assert!((deny.x + deny.w + PILL_GAP - allow.x).abs() < 0.01);
        assert_eq!(allow.h, deny.h, "even pills");
        assert!(
            allow.h >= 24.0 && close.w >= 20.0,
            "desktop pointer targets"
        );
        assert!(text_room() >= 140.0, "room for a tool and a summary");
        // A short text takes a short card, its gaps unchanged.
        let w = card_width(40.0);
        assert!(w < ASK_W - 80.0);
        let [deny, _, _] = ask_rects(w, w);
        assert!((deny.x - (TEXT_X + 40.0 + TEXT_END_GAP)).abs() < 1.0);
        assert_eq!(card_width(900.0), ASK_W);
        assert!(
            (allow.y + allow.h * 0.5 - LINE * 0.5).abs() < 0.01,
            "centred"
        );
    }

    #[test]
    fn a_long_name_leaves_room_to_say_there_is_more() {
        assert_eq!(tool_room(0.0), text_room(), "no summary: all of it");
        // A name that is cut beside the buttons stands whole in the rows.
        let (fits, wide) = (text_room(), text_room() + 0.5);
        assert_eq!(rows_text("list", fits, "via db"), "via db");
        assert_eq!(rows_text("list", fits, ""), "");
        assert_eq!(rows_text("long", wide, "via db"), "long\nvia db");
        assert_eq!(rows_text("long", wide, ""), "long");
        for summary in [9.0, 40.0, 300.0] {
            let left = text_room() - tool_room(summary) - TEXT_GAP;
            assert!(left >= summary.min(SUMMARY_MIN) - 0.01, "{left}");
        }
        assert!(tool_room(300.0) >= 90.0, "the name stays readable");
    }

    #[test]
    fn hits_map_to_actions() {
        let w = ASK_W;
        let [deny, allow, close] = ask_rects(w, w);
        assert_eq!(
            ask_hit(allow.center(), (w, LINE), w),
            Some(AskTarget::Allow)
        );
        assert_eq!(ask_hit(deny.center(), (w, LINE), w), Some(AskTarget::Deny));
        assert_eq!(
            ask_hit(close.center(), (w, LINE), w),
            Some(AskTarget::Dismiss)
        );
        assert_eq!(
            ask_hit((w - 1.0, 2.0), (w, LINE), w),
            Some(AskTarget::Dismiss)
        );
        assert_eq!(
            ask_hit((TEXT_X + 10.0, 22.0), (w, LINE), w),
            Some(AskTarget::Focus)
        );
        assert_eq!(ask_hit((4.0, 40.0), (w, LINE), w), Some(AskTarget::Focus));
        // The pill targets cover the full card height.
        assert_eq!(
            ask_hit((allow.center().0, 1.0), (w, LINE), w),
            Some(AskTarget::Allow)
        );
        // Half-way into a gap belongs to the nearer pill.
        let g = deny.x + deny.w + PILL_GAP * 0.25;
        assert_eq!(ask_hit((g, 22.0), (w, LINE), w), Some(AskTarget::Deny));
        let g = deny.x + deny.w + PILL_GAP * 0.75;
        assert_eq!(ask_hit((g, 22.0), (w, LINE), w), Some(AskTarget::Allow));
        assert_eq!(ask_hit((-1.0, 22.0), (w, LINE), w), None);
        assert_eq!(ask_hit((10.0, LINE), (w, LINE), w), None);
        // A body still growing: the same pieces, centred.
        let [_, a2, _] = ask_rects(300.0, ASK_W);
        assert!((a2.x - (allow.x - 30.0)).abs() < 0.01);
        assert_eq!(
            ask_hit(a2.center(), (300.0, LINE), ASK_W),
            Some(AskTarget::Allow)
        );
        // The rows of a long command are the card's, not a button's.
        let tall = (w, card_height(3));
        assert_eq!(
            ask_hit((allow.center().0, LINE + 5.0), tall, w),
            Some(AskTarget::Focus)
        );
        assert_eq!(ask_hit((10.0, card_height(3)), tall, w), None);
    }

    #[test]
    fn a_long_command_is_wrapped_and_never_cut() {
        let m = |s: &str| s.chars().count() as f32 * 6.0;
        let rows = |t: &str| wrap_rows(t, 60.0, 4, m);
        let of = |v: &[&str]| Some(v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>());
        assert_eq!(rows("cargo test"), of(&["cargo test"]));
        assert_eq!(
            rows("cargo test --all && rm -rf x"),
            of(&["cargo test", "--all &&", "rm -rf x"])
        );
        assert_eq!(rows("a\nb c"), of(&["a", "b c"]), "its own lines");
        assert_eq!(
            rows("x 0123456789abcde y"),
            of(&["x", "0123456789", "abcde y"]),
            "a word wider than a row"
        );
        assert_eq!(rows("a\nb\nc\nd\ne"), None, "too many lines");
        assert_eq!(rows(&"0123456789 ".repeat(5)), None);
        assert_eq!(rows(&"x".repeat(41)), None);
        assert_eq!(card_height(0), LINE);
        assert!(card_height(MAX_ROWS) < 170.0);
    }

    #[test]
    fn long_text_is_cut_with_an_ellipsis() {
        let m = |s: &str| s.chars().count() as f32 * 6.0;
        assert_eq!(fit_end("cargo test", 100.0, m), "cargo test");
        let f = fit_end("cargo test --workspace --all", 60.0, m);
        assert!(f.ends_with('\u{2026}') && m(&f) <= 60.0, "{f}");
        assert_eq!(f, "cargo tes\u{2026}");
        assert_eq!(fit_end("abc", 1.0, m), "");
    }
}
