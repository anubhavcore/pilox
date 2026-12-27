//! The Bento grid (Step 10a, docs/UI_SPEC.md "Bento cards"): card slot sizes and the stack a
//! fresh set of widgets is laid out in. Pure: no OS, no drawing.
//!
//! A slot is 1x1 (a square), 2x1 (two squares and the gap between them) or Wide Slim 2x0.5
//! (the Audio Visualizer: 2x1 wide, half a row tall, so two would fill one row exactly). The
//! stack fills a column two squares wide from the top: a 2x1 or 2x0.5 card takes a row; 1x1
//! cards pair up, and a lone square starts its row on the left.

use super::cells::Kind;
use super::textclock::{Anchor, Rect, Size};

/// Edge of a 1x1 card, DIP (the iOS small widget).
pub const UNIT: f32 = 158.0;
/// The uniform gap between cards, DIP.
pub const GAP: f32 = 12.0;
/// Card corner radius, DIP: the one Matte Bento radius (render/matte.rs).
pub const RADIUS: f32 = 26.0;
/// The standard content margin inside a card, DIP.
pub const PAD: f32 = 16.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    /// 1x1.
    Square,
    /// 2x1, the full width of the stack.
    Wide,
    /// 2x0.5 (Stitch's Wide Slim): the full width, `SLIM_H` tall.
    Slim,
    /// 2x1.5 (Stitch's Calendar): the full width, `TALL_H` tall.
    Tall,
}

/// A Wide Slim card's height, DIP: half a row less half the gap, so two stacked with the gap
/// between them are exactly one square tall.
pub const SLIM_H: f32 = (UNIT - GAP) * 0.5;
/// A 2x1.5 card's height, DIP: a row and a half, so a Wide Slim card fits flush under it and
/// the two end on a whole row.
pub const TALL_H: f32 = UNIT + GAP + SLIM_H;

impl Slot {
    pub fn size(self) -> Size {
        match self {
            Slot::Square => Size { w: UNIT, h: UNIT },
            Slot::Wide => Size {
                w: 2.0 * UNIT + GAP,
                h: UNIT,
            },
            Slot::Slim => Size {
                w: 2.0 * UNIT + GAP,
                h: SLIM_H,
            },
            Slot::Tall => Size {
                w: 2.0 * UNIT + GAP,
                h: TALL_H,
            },
        }
    }
}

/// The slot a kind takes.
pub fn slot_of(kind: Kind) -> Slot {
    match kind {
        Kind::Visualizer => Slot::Slim,
        Kind::Calendar => Slot::Tall,
        Kind::Stats | Kind::Weather => Slot::Wide,
        Kind::Clock
        | Kind::World
        | Kind::Photo
        | Kind::Battery
        | Kind::Timer
        | Kind::Reminders
        | Kind::NowPlaying => Slot::Square,
    }
}

/// Rectangles of `slots` stacked from `(x, y)`, DIP, in order. Pure.
pub fn stack(slots: &[Slot], x: f32, y: f32) -> Vec<Rect> {
    let step = UNIT + GAP;
    let mut out = Vec::with_capacity(slots.len());
    let mut row = y;
    // A square waiting for its pair on the current row.
    let mut half = false;
    for s in slots {
        match s {
            Slot::Wide | Slot::Slim | Slot::Tall => {
                if half {
                    row += step;
                    half = false;
                }
                let size = s.size();
                out.push(Rect {
                    x,
                    y: row,
                    w: size.w,
                    h: size.h,
                });
                row += if *s == Slot::Tall { step * 1.5 } else { step };
            }
            Slot::Square => {
                let cx = if half { x + step } else { x };
                out.push(Rect {
                    x: cx,
                    y: row,
                    w: UNIT,
                    h: UNIT,
                });
                if half {
                    row += step;
                }
                half = !half;
            }
        }
    }
    out
}

/// The order of the home stack (the reference: clock and timer, then Now Playing and
/// Reminders), the squares in pairs, the wide cards, the Calendar (a row and a half) with the
/// Wide Slim Audio Visualizer flush under it, and the seventh square (the Photo) alone last, so
/// no card leaves a hole beside it.
pub const HOME_ORDER: [Kind; 11] = [
    Kind::Clock,
    Kind::Timer,
    Kind::NowPlaying,
    Kind::Reminders,
    Kind::Battery,
    Kind::World,
    Kind::Weather,
    Kind::Stats,
    Kind::Calendar,
    Kind::Visualizer,
    Kind::Photo,
];

/// The work area the home anchors are computed for (a 1080p desktop above the taskbar).
const HOME_WORK: Size = Size {
    w: 1920.0,
    h: 1032.0,
};
/// The stack's top-left in that area, DIP.
const HOME_AT: (f32, f32) = (32.0, 24.0);

/// Where a fresh card of `kind` sits: its place in the home stack, as an anchor (a fraction of
/// the work area, centre of the card). The stack runs on into further columns when it would
/// pass the bottom. Pure.
pub fn home_anchor(kind: Kind) -> Anchor {
    home_anchor_in(kind, HOME_WORK)
}

/// `home_anchor` for a work area of `work` DIP (the app passes the real one when a card is
/// first pinned, so the stack is tight on any display). Pure.
pub fn home_anchor_in(kind: Kind, work: Size) -> Anchor {
    let work = Size {
        w: work.w.max(2.0 * UNIT + 2.0 * GAP),
        h: work.h.max(UNIT + 2.0 * HOME_AT.1),
    };
    let slots: Vec<Slot> = HOME_ORDER.iter().map(|k| slot_of(*k)).collect();
    let rects = stack(&slots, HOME_AT.0, HOME_AT.1);
    let Some(i) = HOME_ORDER.iter().position(|k| *k == kind) else {
        return Anchor { fx: 0.5, fy: 0.5 };
    };
    // A column holds the cards that end above the bottom margin; a card that would pass it
    // starts a new column at the top, and the cards after it follow it there (a paired
    // square goes with its partner, and a row-and-a-half card never splits; nor does it part
    // from the Wide Slim card flush under it).
    let bottom = work.h - HOME_AT.1;
    let (mut shift, mut column) = (0.0, 0.0);
    for (j, c) in rects[..=i].iter().enumerate() {
        let under_tall = j > 0 && slots[j - 1] == Slot::Tall && slots[j] == Slot::Slim;
        let end = match (slots[j], slots.get(j + 1)) {
            (Slot::Tall, Some(Slot::Slim)) => rects[j + 1].y + rects[j + 1].h,
            _ => c.y + c.h,
        };
        if !under_tall && c.y - shift > HOME_AT.1 + 0.5 && end - shift > bottom {
            column += 1.0;
            shift = c.y - HOME_AT.1;
        }
    }
    let mut r = rects[i];
    r.y -= shift;
    // The column gutter is the same GAP as between rows and paired squares.
    r.x += column * (2.0 * UNIT + 2.0 * GAP);
    Anchor {
        fx: (r.x + r.w * 0.5) / work.w,
        fy: (r.y + r.h * 0.5) / work.h,
    }
}

/// The Bento lattice: a card's top-left moves to the nearest grid line (the home stack's
/// origin plus whole steps of UNIT + GAP), at most the last one that keeps the stack's margin
/// on the far side, so cards dropped anywhere share rows and columns and sit flush. A Wide
/// Slim card also takes the half-row lines, so it can sit flush with either edge of a row.
/// `work` is the layer's area, DIP. Pure.
pub fn snap_to_lattice(at: (f32, f32), size: Size, work: Size) -> (f32, f32) {
    let step = UNIT + GAP;
    let axis = |v: f32, o: f32, len: f32, extent: f32, step: f32| {
        let last = ((extent - 2.0 * o - len) / step).floor().max(0.0);
        o + ((v - o) / step).round().clamp(0.0, last) * step
    };
    // A Wide Slim and a 2x1.5 card snap to half rows, so they sit flush with each other.
    let row_step = if (size.h - UNIT).abs() > 0.5 {
        step * 0.5
    } else {
        step
    };
    (
        axis(at.0, HOME_AT.0, size.w, work.w, step),
        axis(at.1, HOME_AT.1, size.h, work.h, row_step),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cards_snap_flush_to_the_lattice() {
        let work = Size {
            w: 1920.0,
            h: 1032.0,
        };
        let (wide, square) = (Slot::Wide.size(), Slot::Square.size());
        let step = UNIT + GAP;
        // A wide card and a square dropped a few DIP apart share the left edge.
        let a = snap_to_lattice((26.0, 400.0), wide, work);
        let b = snap_to_lattice((22.0, 600.0), wide, work);
        let c = snap_to_lattice((40.0, 30.0), square, work);
        assert_eq!((a.0, b.0, c.0), (HOME_AT.0, HOME_AT.0, HOME_AT.0));
        // Rows are whole steps apart, so the vertical gap is exactly GAP.
        assert_eq!(b.1 - a.1, step);
        assert_eq!(c, HOME_AT);
        // The right edge of a wide card meets the right edge of the square beside its pair.
        let d = snap_to_lattice((HOME_AT.0 + step + 5.0, 30.0), square, work);
        assert_eq!(a.0 + wide.w, d.0 + square.w);
        // Never past the far margin, never before the origin.
        let far = snap_to_lattice((5000.0, 5000.0), wide, work);
        assert!(far.0 + wide.w <= work.w - HOME_AT.0 && far.1 + wide.h <= work.h - HOME_AT.1);
        assert_eq!(snap_to_lattice((-50.0, -50.0), square, work), HOME_AT);
    }

    #[test]
    fn squares_pair_and_wide_cards_take_a_row() {
        let r = stack(
            &[
                Slot::Square,
                Slot::Square,
                Slot::Wide,
                Slot::Square,
                Slot::Wide,
            ],
            0.0,
            0.0,
        );
        let step = UNIT + GAP;
        assert_eq!((r[0].x, r[0].y), (0.0, 0.0));
        assert_eq!((r[1].x, r[1].y), (step, 0.0));
        assert_eq!((r[2].x, r[2].y, r[2].w), (0.0, step, 2.0 * UNIT + GAP));
        // A lone square, then a wide card on the next row.
        assert_eq!((r[3].x, r[3].y), (0.0, 2.0 * step));
        assert_eq!((r[4].x, r[4].y), (0.0, 3.0 * step));
        // The wide card spans exactly the pair: same right edge, uniform gap.
        assert_eq!(r[2].x + r[2].w, r[1].x + r[1].w);
        assert_eq!(r[1].x - (r[0].x + r[0].w), GAP);
        assert_eq!(r[2].y - (r[0].y + r[0].h), GAP);
    }

    #[test]
    fn every_card_kind_has_a_distinct_home_inside_the_area() {
        let mut seen: Vec<Anchor> = Vec::new();
        for k in HOME_ORDER {
            let a = home_anchor(k);
            assert!(
                a.fx > 0.0 && a.fx < 1.0 && a.fy > 0.0 && a.fy < 1.0,
                "{k:?} {a:?}"
            );
            assert!(!seen.contains(&a), "{k:?} shares a home");
            seen.push(a);
        }
        // Clock and Timer pair on the first row; Now Playing is under them.
        let (c, t, n) = (
            home_anchor(Kind::Clock),
            home_anchor(Kind::Timer),
            home_anchor(Kind::NowPlaying),
        );
        assert_eq!(c.fy, t.fy);
        assert!(c.fx < t.fx && n.fy > c.fy);
        assert_eq!(slot_of(Kind::Visualizer), Slot::Slim);
        // On a smaller area the same stack keeps its pixel spacing (no overlap).
        let small = Size {
            w: 1280.0,
            h: 688.0,
        };
        let (a, b) = (
            home_anchor_in(Kind::Clock, small),
            home_anchor_in(Kind::Timer, small),
        );
        assert!(((b.fx - a.fx) * small.w - (UNIT + GAP)).abs() < 1e-3);
        // Now Playing (1x1) pairs with Reminders under them.
        let r = home_anchor_in(Kind::Reminders, small);
        let n = home_anchor_in(Kind::NowPlaying, small);
        assert_eq!(slot_of(Kind::NowPlaying), Slot::Square);
        assert!((r.fy - n.fy).abs() < 1e-6 && r.fx > n.fx);
        assert!(((n.fy - a.fy) * small.h - (UNIT + GAP)).abs() < 1e-3);
        // Weather (2x1), the first card that wraps, sits one GAP right of the first column
        // (the column gutter equals the row gap), its top on the stack's top row.
        let weather = home_anchor_in(Kind::Weather, small);
        let wide = Slot::Wide.size();
        let left_edge = weather.fx * small.w - wide.w * 0.5;
        let first_right = HOME_AT.0 + 2.0 * UNIT + GAP;
        assert!((left_edge - first_right - GAP).abs() < 1e-3, "{left_edge}");
        assert!((weather.fy * small.h - wide.h * 0.5 - HOME_AT.1).abs() < 1e-3);
        // Battery pairs with World under them.
        let bat = home_anchor_in(Kind::Battery, small);
        let world = home_anchor_in(Kind::World, small);
        assert_eq!(slot_of(Kind::Reminders), Slot::Square);
        assert!((bat.fy - world.fy).abs() < 1e-6 && world.fx > bat.fx && bat.fy > r.fy);
        // On a 720p area the Calendar and the Audio Visualizer flush under it run into a
        // third column together, the Photo alone under them; every card stays inside.
        let vis = home_anchor_in(Kind::Visualizer, small);
        let bottom = vis.fy * small.h + SLIM_H * 0.5;
        assert!(bottom <= small.h - HOME_AT.1 + 1e-3, "{bottom}");
        let cal = home_anchor_in(Kind::Calendar, small);
        assert!(
            cal.fx * small.w > left_edge + wide.w + GAP,
            "a third column"
        );
        let cal_bottom = cal.fy * small.h + TALL_H * 0.5;
        let vis_top = vis.fy * small.h - SLIM_H * 0.5;
        assert!(
            (vis_top - cal_bottom - GAP).abs() < 1e-3,
            "flush under the Calendar"
        );
        let photo = home_anchor_in(Kind::Photo, small);
        assert!(photo.fy * small.h + UNIT * 0.5 <= small.h - HOME_AT.1 + 1e-3);
        // On the 1080p home area the Photo ends the second column with nothing beside it.
        let p = home_anchor(Kind::Photo);
        assert!(HOME_ORDER
            .iter()
            .filter(|&&k| k != Kind::Photo)
            .all(|&k| (home_anchor(k).fy - p.fy).abs() > 1e-6));
        for k in crate::modules::widgets::cells::KINDS {
            assert!(HOME_ORDER.contains(&k), "{k:?} has no home");
        }
    }

    #[test]
    fn a_wide_slim_card_is_half_a_row_and_snaps_to_either_half() {
        let slim = Slot::Slim.size();
        assert_eq!(slim.w, Slot::Wide.size().w);
        assert_eq!(2.0 * slim.h + GAP, UNIT, "two slims fill one row");
        let work = Size {
            w: 1920.0,
            h: 1032.0,
        };
        let step = UNIT + GAP;
        // Dropped near the middle of a row: the lower half, flush with a square's bottom.
        let (_, y) = snap_to_lattice((HOME_AT.0, HOME_AT.1 + step + 80.0), slim, work);
        assert_eq!(y + slim.h, HOME_AT.1 + step + UNIT);
        let (_, y) = snap_to_lattice((HOME_AT.0, HOME_AT.1 + step + 10.0), slim, work);
        assert_eq!(y, HOME_AT.1 + step);
        // A square still takes whole rows only.
        let square = Slot::Square.size();
        let (_, y) = snap_to_lattice((HOME_AT.0, HOME_AT.1 + step + 80.0), square, work);
        assert_eq!(y, HOME_AT.1 + step);
        // In the stack it takes a row of its own, its top on the row line.
        let r = stack(&[Slot::Square, Slot::Slim, Slot::Square], 0.0, 0.0);
        assert_eq!((r[1].x, r[1].y, r[1].h), (0.0, step, SLIM_H));
        assert_eq!(r[2].y, 2.0 * step);
    }

    #[test]
    fn the_calendar_is_a_row_and_a_half_with_the_slim_card_flush_under_it() {
        let tall = Slot::Tall.size();
        let step = UNIT + GAP;
        assert_eq!(slot_of(Kind::Calendar), Slot::Tall);
        assert_eq!(tall.w, Slot::Wide.size().w);
        assert_eq!(tall.h + GAP, 1.5 * step);
        // Calendar then Visualizer end on a whole row: the square after them is on row 2.
        let r = stack(&[Slot::Tall, Slot::Slim, Slot::Square], 0.0, 0.0);
        assert_eq!((r[1].y, r[1].y + SLIM_H + GAP), (1.5 * step, 2.0 * step));
        assert_eq!(r[2].y, 2.5 * step);
        let r = stack(&[Slot::Square, Slot::Tall], 0.0, 0.0);
        assert_eq!((r[1].x, r[1].y, r[1].h), (0.0, step, TALL_H));
        // It snaps to half rows, like the Wide Slim card.
        let work = Size {
            w: 1920.0,
            h: 1032.0,
        };
        let (_, y) = snap_to_lattice((HOME_AT.0, HOME_AT.1 + step * 0.5 + 4.0), tall, work);
        assert_eq!(y, HOME_AT.1 + step * 0.5);
        // In the home stack the Visualizer sits right under it.
        let (cal, viz) = (home_anchor(Kind::Calendar), home_anchor(Kind::Visualizer));
        let gap = (viz.fy - cal.fy) * HOME_WORK.h - (TALL_H + SLIM_H) * 0.5;
        assert!(
            (gap - GAP).abs() < 1e-3 && (viz.fx - cal.fx).abs() < 1e-6,
            "{gap}"
        );
    }
}
