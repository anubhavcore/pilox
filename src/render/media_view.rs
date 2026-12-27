//! Media visuals (UI_SPEC §4 Music, ARCHITECTURE §8.4): the compact artwork thumb and waveform
//! inside the pill, and the Music view of the card. Layout and hit-testing are pure functions
//! over card-local DIPs; the visuals are built once and only rewritten when the media state
//! changes. Waveform bars ease between band updates in DWM: every bar's scale is an expression
//! over one shared progress value, so a band update writes the bars' start and end levels into
//! a property set and restarts a single key-frame animation (not one animation per bar).

use windows::core::{Result, HSTRING};
use windows::Foundation::TimeSpan;
use windows::UI::Composition::{
    AnimationIterationBehavior, CompositionColorBrush, CompositionDrawingSurface,
    CompositionPropertySet, CompositionRoundedRectangleGeometry, CompositionStretch,
    CompositionSurfaceBrush, Compositor, ContainerVisual, ExpressionAnimation,
    ScalarKeyFrameAnimation, SpriteVisual, Vector3KeyFrameAnimation,
};
use windows_numerics::{Vector2, Vector3};

use super::card::{Rect, CARD_W, MIN_TARGET, PAD};
use super::compositor::{color, RoleBrushes};
use super::content::TextItem;
use super::island::Frame;
use super::lyric_roll::{roll_slots, LyricRoll};
use super::text::{styles, TextShaper};
use super::theme::Rgba;
use crate::modules::media::lrc::Sweep;
use crate::modules::media::timeline::{self, Timeline};
use crate::modules::media::{Control, Track};
use crate::platform::audio::BANDS;

/// Card height of the Music view (UI_SPEC §4).
pub const MUSIC_H: f32 = 150.0;
pub const ART: Rect = Rect {
    x: PAD,
    y: 38.0,
    w: 64.0,
    h: 64.0,
};
const ART_RADIUS: f32 = 12.0;
const TEXT_X: f32 = 88.0;
const TITLE_Y: f32 = 44.0;
const ARTIST_Y: f32 = 66.0;
/// Title and artist are clipped at this width (left of the transport).
const TEXT_MAX: f32 = 200.0;
const TRANSPORT_Y: f32 = 70.0;
const PREV_X: f32 = 318.0;
const PLAY_X: f32 = 352.0;
const NEXT_X: f32 = 386.0;
const PLAY_TARGET: f32 = 36.0;
pub const TRACK: Rect = Rect {
    x: PAD,
    y: 112.0,
    w: CARD_W - 2.0 * PAD,
    h: 3.0,
};
const KNOB_W: f32 = 4.0;
const KNOB_H: f32 = 14.0;
/// Scrubber pointer target: taller than the 3 DIP track.
const SCRUB_TARGET_H: f32 = 20.0;
const TIME_Y: f32 = 121.0;
/// Source-app badge on the artwork's bottom-right corner (UI_SPEC §4: 20 DIP).
pub const BADGE: Rect = Rect {
    x: ART.x + ART.w - 17.0,
    y: ART.y + ART.h - 17.0,
    w: 20.0,
    h: 20.0,
};
const BADGE_RADIUS: f32 = 5.0;
/// Volume glyph and the 90 DIP bar, centred as a group between the time labels (UI_SPEC §4).
const VOL_GLYPH: f32 = 12.0;
const VOL_GAP: f32 = 6.0;
pub const VOL: Rect = Rect {
    x: CARD_W * 0.5 - (VOL_GLYPH + VOL_GAP + 90.0) * 0.5 + VOL_GLYPH + VOL_GAP,
    y: TIME_Y + 7.0,
    w: 90.0,
    h: 3.0,
};
/// Volume pointer target: the bar plus a little room, below the scrubber's target.
const VOL_TARGET: Rect = Rect {
    x: VOL.x - 4.0,
    y: TIME_Y + 1.0,
    w: VOL.w + 8.0,
    h: 18.0,
};

/// Compact pill: 24 DIP thumb 6 DIP from the left edge, six bars 12 DIP from the right.
const THUMB: f32 = 24.0;
const THUMB_X: f32 = 6.0;
const THUMB_RADIUS: f32 = 6.0;
const BAR_W: f32 = 3.0;
const BAR_GAP: f32 = 2.0;
const BAR_H: f32 = 16.0;
const BARS_RIGHT: f32 = 12.0;
/// Live lyric pill (Step 8b): the bars move this close to the
/// right edge so the bars' outer margin optically matches the thumb's on the left.
const LYRIC_BARS_RIGHT: f32 = 8.0;
/// Space between the thumb and the line, and between the line and the bars, DIP.
const LYRIC_GAP: f32 = 12.0;
/// Widest lyric pill, DIP; longer lines end in an ellipsis inside the slot.
pub const LYRIC_MAX_W: f32 = 520.0;
/// Bar height while paused or silent (fraction of BAR_H).
const BAR_REST: f32 = 0.18;
/// Bar smoothing (implicit animation), 100 ns units: about one analysis block.
const BAR_EASE: i64 = 700_000;
const BAR_EASE_S: f32 = BAR_EASE as f32 / 10_000_000.0;
/// Bars 0-2 and 3-5 in the property set: start levels ("fa", "fb"), end levels ("ta", "tb").
const BAR_KEYS: [(&str, &str, char); BANDS] = [
    ("fa", "ta", 'X'),
    ("fa", "ta", 'Y'),
    ("fa", "ta", 'Z'),
    ("fb", "tb", 'X'),
    ("fb", "tb", 'Y'),
    ("fb", "tb", 'Z'),
];

/// The ease the bar expressions apply to the linear progress `t` (smoothstep). The CPU uses
/// the same function to know where an interrupted ease stands. Pure.
pub fn bar_ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}
/// Smallest bar change that restarts the ease (fraction of BAR_H, about 1 DIP): each restart
/// costs a composition commit, and the 700 ms ease hides finer steps.
const BAR_STEP: f32 = 0.06;
/// Tallest line box the compact items centre in (the Peek height).
const PILL_LINE: f32 = 40.0;

/// Filled Segoe Fluent transport glyphs of one family (BackSolidBold, ForwardSolidBold,
/// PlaySolid, PauseBold); play/pause is set one step larger (styles::PLAY vs TRANSPORT).
const GLYPH_PREV: char = '\u{F8AC}';
const GLYPH_NEXT: char = '\u{F8AD}';
const GLYPH_PLAY: char = '\u{F5B0}';
const GLYPH_PAUSE: char = '\u{F8AE}';
const GLYPH_VOLUME: char = '\u{E767}';
const GLYPH_MUTE: char = '\u{E74F}';

fn centred(cx: f32, cy: f32, s: f32) -> Rect {
    Rect {
        x: cx - s * 0.5,
        y: cy - s * 0.5,
        w: s,
        h: s,
    }
}

// The Music layout fits its card (checked at compile time): artwork above the scrubber, time
// labels inside the 150 DIP card, transport inside the padding, text clear of the transport.
const _: () = {
    assert!(ART.y + ART.h < TRACK.y - KNOB_H * 0.5);
    assert!(TIME_Y + 16.0 + PAD <= MUSIC_H + 1e-3);
    assert!(NEXT_X + MIN_TARGET * 0.5 <= CARD_W - PAD + 1e-3);
    assert!(TEXT_X + TEXT_MAX <= PREV_X - MIN_TARGET * 0.5);
    assert!(BADGE.x + BADGE.w < TEXT_X);
    assert!(BADGE.y + BADGE.h < TRACK.y - KNOB_H * 0.5 + 1.0);
    assert!(VOL_TARGET.y + VOL_TARGET.h <= MUSIC_H);
    assert!(VOL.x - VOL_GAP - VOL_GLYPH > TRACK.x + 40.0);
    assert!(VOL.x + VOL.w < TRACK.x + TRACK.w - 48.0);
};

/// The button of a transport control, as wide as its pointer target. Pure.
pub fn button_rect(c: Control) -> Option<Rect> {
    Some(match c {
        Control::PlayPause => centred(PLAY_X, TRANSPORT_Y, PLAY_TARGET),
        Control::Previous => centred(PREV_X, TRANSPORT_Y, MIN_TARGET),
        Control::Next => centred(NEXT_X, TRANSPORT_Y, MIN_TARGET),
        _ => return None,
    })
}

/// The Music-view control under a card-local point. Pure.
pub fn hit_test(p: (f32, f32)) -> Option<Control> {
    if centred(PLAY_X, TRANSPORT_Y, PLAY_TARGET).contains(p) {
        return Some(Control::PlayPause);
    }
    if centred(PREV_X, TRANSPORT_Y, MIN_TARGET).contains(p) {
        return Some(Control::Previous);
    }
    if centred(NEXT_X, TRANSPORT_Y, MIN_TARGET).contains(p) {
        return Some(Control::Next);
    }
    let scrub = Rect {
        x: TRACK.x - KNOB_W,
        y: TRACK.y + TRACK.h * 0.5 - SCRUB_TARGET_H * 0.5,
        w: TRACK.w + 2.0 * KNOB_W,
        h: SCRUB_TARGET_H,
    };
    if scrub.contains(p) {
        return Some(Control::Scrub(scrub_fraction(p.0)));
    }
    if VOL_TARGET.contains(p) {
        return Some(Control::Volume(volume_fraction(p.0)));
    }
    None
}

/// Volume bar level for a card-local x. Pure.
pub fn volume_fraction(x: f32) -> f32 {
    let f = (x - VOL.x) / VOL.w;
    if f.is_nan() {
        0.0
    } else {
        f.clamp(0.0, 1.0)
    }
}

/// Scrubber fraction for a card-local x. Pure.
pub fn scrub_fraction(x: f32) -> f32 {
    let f = (x - TRACK.x) / TRACK.w;
    if f.is_nan() {
        0.0
    } else {
        f.clamp(0.0, 1.0)
    }
}

/// Seeded pattern for the procedural bars: `KEYS` levels per bar.
const KEYS: usize = 6;
fn pattern() -> [[f32; KEYS]; BANDS] {
    let mut seed = 0x2545_F491_u32;
    let mut out = [[0.0; KEYS]; BANDS];
    for bar in out.iter_mut() {
        for k in bar.iter_mut() {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            *k = 0.3 + 0.7 * (seed % 1000) as f32 / 1000.0;
        }
    }
    out
}

fn v2(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

fn v3(x: f32, y: f32) -> Vector3 {
    Vector3 { X: x, Y: y, Z: 0.0 }
}

fn scale_y(y: f32) -> Vector3 {
    Vector3 {
        X: 1.0,
        Y: y,
        Z: 1.0,
    }
}

/// A sprite clipped to a rounded rectangle, filled by a surface brush with no surface yet.
fn rounded_art(
    c: &Compositor,
    parent: &ContainerVisual,
) -> Result<(
    SpriteVisual,
    CompositionSurfaceBrush,
    CompositionRoundedRectangleGeometry,
)> {
    let brush = c.CreateSurfaceBrush()?;
    brush.SetStretch(CompositionStretch::UniformToFill)?;
    let v = c.CreateSpriteVisual()?;
    v.SetBrush(&brush)?;
    let geom = c.CreateRoundedRectangleGeometry()?;
    v.SetClip(&c.CreateGeometricClipWithGeometry(&geom)?)?;
    parent.Children()?.InsertAtTop(&v)?;
    Ok((v, brush, geom))
}

pub struct MediaView {
    // Compact pill.
    compact: ContainerVisual,
    thumb: SpriteVisual,
    thumb_brush: CompositionSurfaceBrush,
    thumb_geom: CompositionRoundedRectangleGeometry,
    wave: ContainerVisual,
    bars: [SpriteVisual; BANDS],
    procedural: Option<[Vector3KeyFrameAnimation; BANDS]>,
    /// Bar ease: start and end levels plus the progress "t" that one animation drives.
    bar_props: CompositionPropertySet,
    bar_exprs: [ExpressionAnimation; BANDS],
    bar_run: ScalarKeyFrameAnimation,
    /// Levels the last ease started from and goes to, and when it started.
    bar_from: [f32; BANDS],
    shown: [f32; BANDS],
    bar_started: Option<std::time::Instant>,
    alert_title: TextItem,
    /// Live lyric line: a clip box over the text slot holding two slots that roll.
    lyric_clip: ContainerVisual,
    lyric_roll: LyricRoll,
    /// The slot that holds the showing line.
    lyric_cur: u8,
    /// The raw line showing (empty: disengaged) and the pill width it asked for, DIP.
    lyric_line: String,
    lyric_pill_w: f32,
    // Music view.
    session: ContainerVisual,
    art: SpriteVisual,
    art_brush: CompositionSurfaceBrush,
    art_geom: CompositionRoundedRectangleGeometry,
    badge: SpriteVisual,
    badge_brush: CompositionSurfaceBrush,
    badge_geom: CompositionRoundedRectangleGeometry,
    title: TextItem,
    artist: TextItem,
    prev: TextItem,
    play: TextItem,
    next: TextItem,
    track: SpriteVisual,
    fill: SpriteVisual,
    knob: SpriteVisual,
    elapsed: TextItem,
    remaining: TextItem,
    volume: ContainerVisual,
    vol_icon: TextItem,
    mute_icon: TextItem,
    vol_track: SpriteVisual,
    vol_fill: SpriteVisual,
    empty: TextItem,
    // Brushes this view owns.
    pub album: CompositionColorBrush,
    pub track_brush: CompositionColorBrush,
    compositor: Compositor,
    scale: f32,
    fraction: f32,
    has_session: bool,
    /// A paused session's artwork rests: the pill shows the clock alone.
    resting: bool,
    /// The game strip shows: no thumb or bars.
    in_strip: bool,
    playing: bool,
    /// The alert level of whatever else owns the Alert shape (HUD, reminder, game, drawer), as
    /// of the last tick: the thumb and bars step aside for it. Read when the compact toggles.
    other_alert: std::cell::Cell<f32>,
}

/// The compact thumb and waveform as `[x, y, w, h]` in pill-local DIP, for a body `w` wide whose
/// pill line is `line` tall and a thumb starting at `thumb_x`. Pure.
#[cfg(test)]
pub fn compact_rects(w: f32, line: f32, thumb_x: f32) -> [[f32; 4]; 2] {
    compact_rects_at(w, line, thumb_x, 0.0)
}

const BARS_W: f32 = BANDS as f32 * BAR_W + (BANDS - 1) as f32 * BAR_GAP;

/// `compact_rects` with the live lyric level `lyric` (0..=1) easing the bars to their lyric
/// margin. Pure.
pub fn compact_rects_at(w: f32, line: f32, thumb_x: f32, lyric: f32) -> [[f32; 4]; 2] {
    let mid = line * 0.5;
    let right = BARS_RIGHT + (LYRIC_BARS_RIGHT - BARS_RIGHT) * lyric.clamp(0.0, 1.0);
    [
        [thumb_x, mid - THUMB * 0.5, THUMB, THUMB],
        [w - right - BARS_W, mid - BAR_H * 0.5, BARS_W, BAR_H],
    ]
}

/// Room the thumb and the bars take at their ends of the pill, margins included, DIP.
pub const THUMB_ROOM: f32 = THUMB_X + THUMB;
pub const BARS_ROOM: f32 = BARS_RIGHT + BARS_W;

/// Room either side of a text centred between the thumb and the bars, DIP.
pub const SIDE_ROOM: f32 = {
    let (left, right) = (THUMB_ROOM, BARS_ROOM);
    LYRIC_GAP + if left > right { left } else { right }
};

/// Room the thumb, bars, gaps and margins take in the lyric pill, DIP.
fn lyric_chrome(thumb_x: f32) -> f32 {
    thumb_x + THUMB + LYRIC_GAP + LYRIC_GAP + BARS_W + LYRIC_BARS_RIGHT
}

/// Widest line (notes included) the lyric pill fits before it ellipsizes, DIP. Pure.
pub fn lyric_text_max(thumb_x: f32) -> f32 {
    LYRIC_MAX_W - lyric_chrome(thumb_x)
}

/// Pill width for a shaped line `text_w` DIP wide: left margin + thumb + gap + line + gap +
/// bars + right margin, at most LYRIC_MAX_W (island.rs keeps it at least the compact width).
/// Pure.
pub fn lyric_pill_width(text_w: f32, thumb_x: f32) -> f32 {
    (lyric_chrome(thumb_x) + text_w.max(0.0))
        .min(LYRIC_MAX_W)
        .ceil()
}

/// The text slot `(x, w)` between the thumb and the bars of a body `w` DIP wide. Pure.
pub fn lyric_slot(w: f32, thumb_x: f32) -> (f32, f32) {
    let x = thumb_x + THUMB + LYRIC_GAP;
    (x, (w - x - LYRIC_GAP - BARS_W - LYRIC_BARS_RIGHT).max(0.0))
}

/// Opacity of the lyric line: its engage level, gone under any alert (track title, HUD,
/// reminder, game, drawer, permission card). Pure.
pub fn lyric_opacity(lyric: f32, alert: f32) -> f32 {
    (lyric * (1.0 - alert)).clamp(0.0, 1.0)
}

/// The pill text for a lyric line: notes either side, as in the reference.
fn lyric_text(line: &str, ellipsis: bool) -> String {
    if ellipsis {
        format!("\u{266C} {}\u{2026} \u{266A}", line.trim_end())
    } else {
        format!("\u{266C} {line} \u{266A}")
    }
}

/// Opacity of the compact thumb and bars: shown at all (`on`), times what the non-media alert
/// leaves of the pill. Artwork presence is a separate factor on the thumb itself. Pure.
pub fn compact_opacity(on: bool, other_alert: f32) -> f32 {
    if on {
        (1.0 - other_alert).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

impl MediaView {
    pub fn new(
        c: &Compositor,
        pill: &ContainerVisual,
        view: &ContainerVisual,
        roles: &RoleBrushes,
    ) -> Result<Self> {
        let container = |p: &ContainerVisual| -> Result<ContainerVisual> {
            let v = c.CreateContainerVisual()?;
            p.Children()?.InsertAtTop(&v)?;
            Ok(v)
        };
        let album = c.CreateColorBrush()?;
        let track_brush = c.CreateColorBrush()?;

        let compact = container(pill)?;
        compact.SetOpacity(0.0)?;
        let (thumb, thumb_brush, thumb_geom) = rounded_art(c, &compact)?;
        let wave = container(&compact)?;
        let bar_props = c.CreatePropertySet()?;
        let rest = Vector3 {
            X: BAR_REST,
            Y: BAR_REST,
            Z: BAR_REST,
        };
        for k in ["fa", "fb", "ta", "tb"] {
            bar_props.InsertVector3(&HSTRING::from(k), rest)?;
        }
        bar_props.InsertScalar(&HSTRING::from("t"), 1.0)?;
        let linear = c.CreateLinearEasingFunction()?;
        let bar_run = c.CreateScalarKeyFrameAnimation()?;
        bar_run.InsertKeyFrameWithEasingFunction(0.0, 0.0, &linear)?;
        bar_run.InsertKeyFrameWithEasingFunction(1.0, 1.0, &linear)?;
        bar_run.SetDuration(TimeSpan { Duration: BAR_EASE })?;
        let expr = |i: usize| -> Result<ExpressionAnimation> {
            let (from, to, axis) = BAR_KEYS[i];
            let e = c.CreateExpressionAnimationWithExpression(&HSTRING::from(format!(
                "Vector3(1, Lerp(p.{from}.{axis}, p.{to}.{axis}, p.t * p.t * (3 - 2 * p.t)), 1)"
            )))?;
            e.SetReferenceParameter(&HSTRING::from("p"), &bar_props)?;
            Ok(e)
        };
        let bar_exprs = [expr(0)?, expr(1)?, expr(2)?, expr(3)?, expr(4)?, expr(5)?];
        let bar = |i: usize| -> Result<SpriteVisual> {
            let b = c.CreateSpriteVisual()?;
            b.SetBrush(&album)?;
            b.StartAnimation(&HSTRING::from("Scale"), &bar_exprs[i])?;
            wave.Children()?.InsertAtTop(&b)?;
            Ok(b)
        };
        let bars = [bar(0)?, bar(1)?, bar(2)?, bar(3)?, bar(4)?, bar(5)?];
        let alert_title = TextItem::new(c, pill, &roles.text, styles::TITLE)?;
        alert_title.visual().SetOpacity(0.0)?;
        let lyric_clip = container(&compact)?;
        lyric_clip.SetOpacity(0.0)?;
        lyric_clip.SetClip(&c.CreateInsetClip()?)?;
        let lyric_roll = LyricRoll::new(c, &lyric_clip, &roles.text)?;

        let session = container(view)?;
        let (art, art_brush, art_geom) = rounded_art(c, &session)?;
        let (badge, badge_brush, badge_geom) = rounded_art(c, &session)?;
        badge.SetOpacity(0.0)?;
        let title = TextItem::new(c, &session, &roles.text, styles::MEDIA_TITLE)?;
        let artist = TextItem::new(c, &session, &roles.text_secondary, styles::SECONDARY)?;
        let prev = TextItem::new(c, &session, &roles.text, styles::TRANSPORT)?;
        let play = TextItem::new(c, &session, &roles.text, styles::PLAY)?;
        let next = TextItem::new(c, &session, &roles.text, styles::TRANSPORT)?;
        let sprite = |b: &CompositionColorBrush| -> Result<SpriteVisual> {
            let v = c.CreateSpriteVisual()?;
            v.SetBrush(b)?;
            session.Children()?.InsertAtTop(&v)?;
            Ok(v)
        };
        let track = sprite(&track_brush)?;
        let fill = sprite(&album)?;
        let knob = sprite(&roles.text)?;
        let elapsed = TextItem::new(c, &session, &roles.text_secondary, styles::TIME)?;
        let remaining = TextItem::new(c, &session, &roles.text_secondary, styles::TIME)?;
        let volume = container(&session)?;
        volume.SetOpacity(0.0)?;
        let vol_icon = TextItem::new(c, &volume, &roles.text_secondary, styles::SMALL_ICON)?;
        let mute_icon = TextItem::new(c, &volume, &roles.text_secondary, styles::SMALL_ICON)?;
        mute_icon.visual().SetOpacity(0.0)?;
        let vol_sprite = |b: &CompositionColorBrush| -> Result<SpriteVisual> {
            let v = c.CreateSpriteVisual()?;
            v.SetBrush(b)?;
            volume.Children()?.InsertAtTop(&v)?;
            Ok(v)
        };
        let vol_track = vol_sprite(&track_brush)?;
        let vol_fill = vol_sprite(&roles.text)?;
        let empty = TextItem::new(c, view, &roles.text_secondary, styles::BODY)?;
        session.SetOpacity(0.0)?;
        Ok(Self {
            compact,
            thumb,
            thumb_brush,
            thumb_geom,
            wave,
            bars,
            procedural: None,
            bar_props,
            bar_exprs,
            bar_run,
            bar_from: [BAR_REST; BANDS],
            shown: [BAR_REST; BANDS],
            bar_started: None,
            alert_title,
            lyric_clip,
            lyric_roll,
            lyric_cur: 0,
            lyric_line: String::new(),
            lyric_pill_w: 0.0,
            session,
            art,
            art_brush,
            art_geom,
            badge,
            badge_brush,
            badge_geom,
            title,
            artist,
            prev,
            play,
            next,
            track,
            fill,
            knob,
            elapsed,
            remaining,
            volume,
            vol_icon,
            mute_icon,
            vol_track,
            vol_fill,
            empty,
            album,
            track_brush,
            compositor: c.clone(),
            scale: 1.0,
            fraction: 0.0,
            has_session: false,
            resting: false,
            in_strip: false,
            playing: false,
            other_alert: std::cell::Cell::new(0.0),
        })
    }

    /// Static layout at `scale` (startup and DPI change); shaped texts are rescaled.
    pub fn rebuild(&mut self, shaper: &TextShaper, scale: f32) -> Result<()> {
        self.scale = scale;
        let s = scale;
        let px = |v: f32| (v * s).round();
        self.title.set_max_width(TEXT_MAX);
        self.artist.set_max_width(TEXT_MAX);
        self.alert_title.set_max_width(240.0);
        self.prev.set(shaper, &GLYPH_PREV.to_string(), s)?;
        self.next.set(shaper, &GLYPH_NEXT.to_string(), s)?;
        let glyph = if self.playing {
            GLYPH_PAUSE
        } else {
            GLYPH_PLAY
        };
        self.play.set(shaper, &glyph.to_string(), s)?;
        self.vol_icon.set(shaper, &GLYPH_VOLUME.to_string(), s)?;
        self.mute_icon.set(shaper, &GLYPH_MUTE.to_string(), s)?;
        let gx = VOL.x - VOL_GAP - VOL_GLYPH * 0.5;
        let gy = VOL.y + VOL.h * 0.5;
        self.vol_icon.center(gx, gy, s)?;
        self.mute_icon.center(gx, gy, s)?;
        self.vol_track.SetOffset(v3(px(VOL.x), px(VOL.y)))?;
        self.vol_track.SetSize(v2(px(VOL.w), px(VOL.h).max(1.0)))?;
        self.vol_fill.SetOffset(v3(px(VOL.x), px(VOL.y)))?;
        self.badge.SetOffset(v3(px(BADGE.x), px(BADGE.y)))?;
        self.badge.SetSize(v2(px(BADGE.w), px(BADGE.h)))?;
        self.badge_geom.SetSize(v2(px(BADGE.w), px(BADGE.h)))?;
        self.badge_geom
            .SetCornerRadius(v2(BADGE_RADIUS * s, BADGE_RADIUS * s))?;
        self.empty.set(shaper, "Nothing playing", s)?;
        for t in [
            &self.title,
            &self.artist,
            &self.elapsed,
            &self.remaining,
            &self.alert_title,
            &self.lyric_roll.items[0],
            &self.lyric_roll.items[1],
        ] {
            t.rescale(s)?;
        }
        self.prev.center(PREV_X, TRANSPORT_Y, s)?;
        self.play.center(PLAY_X, TRANSPORT_Y, s)?;
        self.next.center(NEXT_X, TRANSPORT_Y, s)?;
        self.empty.center(CARD_W * 0.5, 72.0, s)?;
        self.title.place(TEXT_X, TITLE_Y, s)?;
        self.art.SetOffset(v3(px(ART.x), px(ART.y)))?;
        self.art.SetSize(v2(px(ART.w), px(ART.h)))?;
        self.art_geom.SetSize(v2(px(ART.w), px(ART.h)))?;
        self.art_geom
            .SetCornerRadius(v2(ART_RADIUS * s, ART_RADIUS * s))?;
        self.track.SetOffset(v3(px(TRACK.x), px(TRACK.y)))?;
        self.track.SetSize(v2(px(TRACK.w), px(TRACK.h).max(1.0)))?;
        self.fill.SetOffset(v3(px(TRACK.x), px(TRACK.y)))?;
        self.thumb.SetSize(v2(px(THUMB), px(THUMB)))?;
        self.thumb_geom.SetSize(v2(px(THUMB), px(THUMB)))?;
        self.thumb_geom
            .SetCornerRadius(v2(THUMB_RADIUS * s, THUMB_RADIUS * s))?;
        for (i, b) in self.bars.iter().enumerate() {
            b.SetSize(v2(px(BAR_W), px(BAR_H)))?;
            b.SetOffset(v3(px(i as f32 * (BAR_W + BAR_GAP)), 0.0))?;
            b.SetCenterPoint(Vector3 {
                X: 0.0,
                Y: px(BAR_H) * 0.5,
                Z: 0.0,
            })?;
        }
        self.layout_progress()
    }

    /// Track text, or the empty state when `track` is None.
    pub fn set_track(&mut self, shaper: &TextShaper, track: Option<&Track>) -> Result<()> {
        let s = self.scale;
        self.has_session = track.is_some();
        self.session
            .SetOpacity(if self.has_session { 1.0 } else { 0.0 })?;
        self.empty
            .visual()
            .SetOpacity(if self.has_session { 0.0 } else { 1.0 })?;
        self.show_compact()?;
        let t = track.cloned().unwrap_or_default();
        self.title.set(shaper, &t.title, s)?;
        self.artist.set(shaper, &t.artist, s)?;
        self.artist.place(TEXT_X, ARTIST_Y, s)?;
        self.alert_title.set(shaper, &t.title, s)
    }

    /// Body width a track alert needs around its title, DIP.
    pub fn alert_width(&self) -> f32 {
        (self.alert_title.width() + 2.0 * SIDE_ROOM).ceil()
    }

    pub(super) fn compact_on(&self) -> bool {
        self.has_session && !self.resting && !self.in_strip
    }

    fn show_compact(&self) -> Result<()> {
        self.compact
            .SetOpacity(compact_opacity(self.compact_on(), self.other_alert.get()))
    }

    /// The game strip shows its telemetry line instead of the thumb and bars.
    pub fn set_in_strip(&mut self, on: bool) -> Result<()> {
        self.in_strip = on;
        self.show_compact()
    }

    /// Resting session: the pill's thumb and bars step aside for the clock alone.
    pub fn set_resting(&mut self, resting: bool) -> Result<()> {
        self.resting = resting;
        self.show_compact()
    }

    /// Replaces the artist line with a lyric line (None restores the artist).
    pub fn set_lyric(
        &mut self,
        shaper: &TextShaper,
        line: Option<&str>,
        track: &Track,
    ) -> Result<()> {
        self.artist
            .set(shaper, line.unwrap_or(&track.artist), self.scale)?;
        self.artist.place(TEXT_X, ARTIST_Y, self.scale)
    }

    /// The live lyric line of the pill (Step 8b). `None` or a blank line disengages it. A new
    /// line is shaped into the slot not showing, which the next `sync_lyric` rolls in; lines
    /// wider than the slot's cap end in an ellipsis. Returns the pill width (DIP), or None when
    /// disengaged. Never from the tick.
    pub fn set_pill_lyric(
        &mut self,
        shaper: &TextShaper,
        line: Option<&str>,
        thumb_x: f32,
    ) -> Result<Option<f32>> {
        let Some(line) = line.map(str::trim).filter(|l| !l.is_empty()) else {
            self.lyric_line.clear();
            return Ok(None);
        };
        if self.lyric_line == line {
            return Ok(Some(self.lyric_pill_w));
        }
        let s = self.scale;
        let (out, next) = roll_slots(!self.lyric_line.is_empty(), self.lyric_cur);
        let max = lyric_text_max(thumb_x);
        let item = &mut self.lyric_roll.items[usize::from(next)];
        item.set_max_width(f32::INFINITY);
        item.set(shaper, &lyric_text(line, false), s)?;
        if item.natural_width() > max {
            // Longest prefix (whole chars) that fits with the ellipsis: ~7 shapes per line.
            let ends: Vec<usize> = line.char_indices().map(|(i, _)| i).skip(1).collect();
            let (mut lo, mut hi) = (0usize, ends.len());
            while lo < hi {
                let mid = (lo + hi).div_ceil(2);
                let w = shaper
                    .shape(&lyric_text(&line[..ends[mid - 1]], true), styles::LYRIC)?
                    .size
                    .0;
                if w <= max {
                    lo = mid;
                } else {
                    hi = mid - 1;
                }
            }
            let cut = if lo == 0 { 0 } else { ends[lo - 1] };
            item.set(shaper, &lyric_text(&line[..cut], true), s)?;
            // Clip safety: never wider than the slot's cap.
            item.set_max_width(max);
            item.rescale(s)?;
        }
        self.lyric_pill_w = lyric_pill_width(item.width(), thumb_x);
        self.lyric_roll.line_changed(out, next);
        self.lyric_cur = next;
        line.clone_into(&mut self.lyric_line);
        Ok(Some(self.lyric_pill_w))
    }

    /// Starts, resyncs or stops the lyric roll and karaoke sweep (see `LyricRoll::sync`).
    /// Called right after `set_pill_lyric`, from the same event. Never from the tick.
    pub fn sync_lyric(
        &mut self,
        active: bool,
        sweep: Option<Sweep>,
        reduce_motion: bool,
    ) -> Result<()> {
        self.lyric_roll
            .sync(active, self.lyric_cur, sweep, reduce_motion, self.scale)
    }

    /// `--demo --scenario lyrics`: see `LyricRoll::demo_hold`.
    pub fn demo_hold_lyric(&self, at_ms: Option<u32>) -> Result<()> {
        self.lyric_roll.demo_hold(at_ms)
    }

    pub fn set_playing(&mut self, shaper: &TextShaper, playing: bool) -> Result<()> {
        self.playing = playing;
        let glyph = if playing { GLYPH_PAUSE } else { GLYPH_PLAY };
        self.play.set(shaper, &glyph.to_string(), self.scale)?;
        self.play.center(PLAY_X, TRANSPORT_Y, self.scale)?;
        if !playing {
            self.stop_procedural()?;
            self.rest_bars()?;
        }
        Ok(())
    }

    /// Elapsed and remaining labels and the scrubber position.
    pub fn set_progress(
        &mut self,
        shaper: &TextShaper,
        tl: &Timeline,
        position: i64,
    ) -> Result<()> {
        let s = self.scale;
        let known = tl.has_duration();
        self.fraction = tl.fraction(position);
        self.elapsed
            .set(shaper, &timeline::format(position - tl.start, false), s)?;
        let rest = if known {
            timeline::format(tl.end - position, true)
        } else {
            String::new()
        };
        self.remaining.set(shaper, &rest, s)?;
        self.layout_progress()
    }

    /// Scrubber position only (drag preview); the labels keep the last real position.
    pub fn preview_fraction(&mut self, fraction: f32) -> Result<()> {
        self.fraction = fraction.clamp(0.0, 1.0);
        self.layout_progress()
    }

    fn layout_progress(&self) -> Result<()> {
        let s = self.scale;
        let px = |v: f32| (v * s).round();
        let fw = TRACK.w * self.fraction;
        self.fill.SetSize(v2(px(fw), px(TRACK.h).max(1.0)))?;
        self.knob.SetSize(v2(px(KNOB_W), px(KNOB_H)))?;
        self.knob.SetOffset(v3(
            px(TRACK.x + fw - KNOB_W * 0.5),
            px(TRACK.y + TRACK.h * 0.5 - KNOB_H * 0.5),
        ))?;
        self.elapsed.place(TRACK.x, TIME_Y, s)?;
        self.remaining
            .place(TRACK.x + TRACK.w - self.remaining.width(), TIME_Y, s)
    }

    pub fn set_artwork(&self, surface: Option<&CompositionDrawingSurface>) -> Result<()> {
        for b in [&self.thumb_brush, &self.art_brush] {
            match surface {
                Some(sf) => b.SetSurface(sf)?,
                None => b.SetSurface(None::<&windows::UI::Composition::ICompositionSurface>)?,
            }
        }
        let o = if surface.is_some() { 1.0 } else { 0.0 };
        self.thumb.SetOpacity(o)?;
        self.art.SetOpacity(o)
    }

    /// The source app's icon on the artwork corner (None hides the badge).
    pub fn set_badge(&self, surface: Option<&CompositionDrawingSurface>) -> Result<()> {
        match surface {
            Some(sf) => self.badge_brush.SetSurface(sf)?,
            None => self
                .badge_brush
                .SetSurface(None::<&windows::UI::Composition::ICompositionSurface>)?,
        }
        self.badge
            .SetOpacity(if surface.is_some() { 1.0 } else { 0.0 })
    }

    /// Volume row: hidden without a render endpoint; the mute glyph replaces the speaker while
    /// muted. The bar level itself is written by `apply` from the volume slider.
    pub fn set_volume_state(&self, available: bool, muted: bool) -> Result<()> {
        self.volume.SetOpacity(if available { 1.0 } else { 0.0 })?;
        self.vol_icon
            .visual()
            .SetOpacity(if muted { 0.0 } else { 1.0 })?;
        self.mute_icon
            .visual()
            .SetOpacity(if muted { 1.0 } else { 0.0 })
    }

    pub fn set_colours(&self, album: Rgba, track: Rgba) -> Result<()> {
        self.album.SetColor(color(album))?;
        self.track_brush.SetColor(color(track))
    }

    /// Loopback levels. When any bar moved by at least `BAR_STEP`, every bar eases from where
    /// it stands now to its new level: two start and two end vectors are written and the one
    /// progress animation restarts. DWM evaluates the eases.
    pub fn set_bands(&mut self, levels: &[f32; BANDS]) -> Result<()> {
        let mut to = [0.0f32; BANDS];
        for (t, l) in to.iter_mut().zip(levels) {
            *t = BAR_REST + (1.0 - BAR_REST) * l.clamp(0.0, 1.0);
        }
        if !to
            .iter()
            .zip(&self.shown)
            .any(|(a, b)| (a - b).abs() >= BAR_STEP)
        {
            return Ok(());
        }
        let k = self
            .bar_started
            .map_or(1.0, |t| bar_ease(t.elapsed().as_secs_f32() / BAR_EASE_S));
        let mut from = [0.0f32; BANDS];
        for (i, f) in from.iter_mut().enumerate() {
            *f = self.bar_from[i] + (self.shown[i] - self.bar_from[i]) * k;
        }
        let v = |a: &[f32]| Vector3 {
            X: a[0],
            Y: a[1],
            Z: a[2],
        };
        let p = &self.bar_props;
        p.InsertVector3(&HSTRING::from("fa"), v(&from[..3]))?;
        p.InsertVector3(&HSTRING::from("fb"), v(&from[3..]))?;
        p.InsertVector3(&HSTRING::from("ta"), v(&to[..3]))?;
        p.InsertVector3(&HSTRING::from("tb"), v(&to[3..]))?;
        p.StartAnimation(&HSTRING::from("t"), &self.bar_run)?;
        self.bar_from = from;
        self.shown = to;
        self.bar_started = Some(std::time::Instant::now());
        Ok(())
    }

    pub fn rest_bars(&mut self) -> Result<()> {
        self.set_bands(&[0.0; BANDS])
    }

    /// Loopback unavailable: a seeded looping pattern, evaluated by DWM.
    pub fn start_procedural(&mut self) -> Result<()> {
        if self.procedural.is_none() {
            let c = &self.compositor;
            let p = pattern();
            let mut anims = Vec::with_capacity(BANDS);
            for (i, levels) in p.iter().enumerate() {
                let a = c.CreateVector3KeyFrameAnimation()?;
                for (k, l) in levels.iter().enumerate() {
                    a.InsertKeyFrame(k as f32 / KEYS as f32, scale_y(*l))?;
                }
                a.InsertKeyFrame(1.0, scale_y(levels[0]))?;
                a.SetDuration(TimeSpan {
                    Duration: 9_000_000 + i as i64 * 1_300_000,
                })?;
                a.SetIterationBehavior(AnimationIterationBehavior::Forever)?;
                anims.push(a);
            }
            self.procedural = Some(anims.try_into().map_err(|_| {
                windows::core::Error::from(windows::Win32::Foundation::E_UNEXPECTED)
            })?);
        }
        if let Some(anims) = &self.procedural {
            for (b, a) in self.bars.iter().zip(anims) {
                b.StartAnimation(&HSTRING::from("Scale"), a)?;
            }
        }
        Ok(())
    }

    /// Back to the loopback-driven bars (their expressions replace the looping pattern).
    pub fn stop_procedural(&self) -> Result<()> {
        if self.procedural.is_some() {
            for (b, e) in self.bars.iter().zip(&self.bar_exprs) {
                b.StopAnimation(&HSTRING::from("Scale"))?;
                b.StartAnimation(&HSTRING::from("Scale"), e)?;
            }
        }
        Ok(())
    }

    /// The compact thumb's left edge, DIP.
    pub const THUMB_X: f32 = THUMB_X;

    /// Tick path: positions of the compact items for the current body, and the alert fade
    /// (`alert` is 0 while the Alert shape shows HUD content instead).
    /// `other_alert`: the HUD, reminder, game or drawer alert, which takes the pill's slots.
    /// `bars`: opacity of the bars alone (beside Mochi, a running time can have their place).
    pub fn apply(
        &self,
        f: &Frame,
        alert: f32,
        other_alert: f32,
        bars: f32,
        thumb_x: f32,
    ) -> Result<()> {
        let s = f.scale;
        let line = (PILL_LINE * s).min(f.h);
        let mid = (line * 0.5).round();
        self.other_alert.set(other_alert);
        self.compact
            .SetOpacity(compact_opacity(self.compact_on(), other_alert))?;
        self.wave.SetOpacity(bars)?;
        let [thumb, wave] = compact_rects_at(f.w / s, line / s, thumb_x, f.lyric);
        let t = (THUMB * s).round();
        self.thumb
            .SetOffset(v3((thumb[0] * s).round(), mid - (t * 0.5).round()))?;
        self.wave
            .SetOffset(v3((wave[0] * s).round(), mid - (BAR_H * s * 0.5).round()))?;
        // Live lyric: the slot follows the animating body, the line is centred in it.
        let (slot_x, slot_w) = lyric_slot(f.w / s, thumb_x);
        self.lyric_clip
            .SetOpacity(lyric_opacity(f.lyric, f.alert))?;
        self.lyric_clip.SetOffset(v3((slot_x * s).round(), 0.0))?;
        self.lyric_clip.SetSize(v2((slot_w * s).round(), line))?;
        self.lyric_roll.layout((slot_w * s).round(), line, mid, s)?;
        self.alert_title.visual().SetOpacity(alert)?;
        self.alert_title.center_px(f.w * 0.5, mid, s)?;
        let level = f.sliders[super::island::SLIDER_VOLUME];
        self.vol_fill.SetSize(v2(
            (VOL.w * level * s).round(),
            (VOL.h * s).round().max(1.0),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controls_are_found_where_they_are_drawn() {
        assert_eq!(hit_test((PLAY_X, TRANSPORT_Y)), Some(Control::PlayPause));
        assert_eq!(hit_test((PREV_X, TRANSPORT_Y)), Some(Control::Previous));
        assert_eq!(hit_test((NEXT_X, TRANSPORT_Y)), Some(Control::Next));
        // The strip row's top right is no control (the theme button is gone).
        assert_eq!(hit_test((CARD_W - PAD - 14.0, 16.0)), None);
        assert_eq!(hit_test((ART.x + 10.0, ART.y + 10.0)), None);
        assert_eq!(hit_test((5.0, 5.0)), None);
        // Targets are at least 28 DIP (UI_SPEC §6).
        assert_eq!(
            hit_test((PREV_X - 13.5, TRANSPORT_Y + 13.5)),
            Some(Control::Previous)
        );
    }

    #[test]
    fn scrubber_maps_x_to_a_clamped_fraction() {
        let y = TRACK.y + 1.0;
        assert_eq!(hit_test((TRACK.x, y)), Some(Control::Scrub(0.0)));
        assert_eq!(
            hit_test((TRACK.x + TRACK.w * 0.5, y + 8.0)),
            Some(Control::Scrub(0.5))
        );
        assert_eq!(hit_test((TRACK.x - 3.0, y)), Some(Control::Scrub(0.0)));
        assert_eq!(
            hit_test((TRACK.x + TRACK.w + 3.0, y)),
            Some(Control::Scrub(1.0))
        );
        assert_eq!(hit_test((TRACK.x + 20.0, y + 15.0)), None);
        assert_eq!(scrub_fraction(f32::NAN), 0.0);
    }

    #[test]
    fn volume_bar_maps_x_to_a_clamped_level() {
        let y = VOL.y + 1.0;
        assert_eq!(hit_test((VOL.x, y)), Some(Control::Volume(0.0)));
        assert_eq!(
            hit_test((VOL.x + VOL.w * 0.25, y)),
            Some(Control::Volume(0.25))
        );
        assert_eq!(
            hit_test((VOL.x + VOL.w + 3.0, y)),
            Some(Control::Volume(1.0))
        );
        assert_eq!(hit_test((VOL.x - 30.0, y)), None, "time label area");
        assert_eq!(volume_fraction(f32::NAN), 0.0);
        // The group is centred on the card.
        let left = VOL.x - VOL_GAP - VOL_GLYPH;
        assert!(((left + VOL.x + VOL.w) * 0.5 - CARD_W * 0.5).abs() < 1e-3);
    }

    #[test]
    fn bar_ease_matches_the_expression() {
        assert_eq!(bar_ease(0.0), 0.0);
        assert_eq!(bar_ease(1.0), 1.0);
        assert!((bar_ease(0.5) - 0.5).abs() < 1e-6);
        assert!(bar_ease(0.25) < 0.25 && bar_ease(0.75) > 0.75);
        assert_eq!(bar_ease(-3.0), 0.0);
        assert_eq!(bar_ease(9.0), 1.0);
    }

    #[test]
    fn procedural_pattern_is_deterministic_and_in_range() {
        let a = pattern();
        assert_eq!(a, pattern());
        assert!(a.iter().flatten().all(|v| (0.3..=1.0).contains(v)));
    }
}
