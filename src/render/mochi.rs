//! Mochi, the companion in the compact pill: a rig of layers (Round 2; whole pictures that
//! cross-faded before). `scripts/mochi_rig.py` cuts the owner's sheet into ears, a body without
//! a face, eyes, lids, brows, mouths and draws the arms and props; they are embedded in the exe,
//! decoded on T2 straight to display size and uploaded into one drawing surface each.
//!
//! A mood is a `Pose`: where every part goes. Parts travel there on composition springs, which
//! start from wherever the part is, so moods flow into each other however fast they change.
//! Loops (breathing, blinks, typing, waving, floating notes) are key-frame animations. DWM runs
//! all of it: nothing here wakes the frame clock; the tick only writes the root's offset and
//! opacity (`apply`). A hidden pill and Reduce motion stop every loop.
//!
//! While Mochi is on, the resting pill is Mochi's alone: a narrow body with Mochi centred in it
//! and nothing beside it (`content.rs`). It sits in the scene's overlay (above the island,
//! outside its clip) so its feet can hang below the pill.

use windows::core::{h, Interface, Result, HSTRING};
use windows::Foundation::{IReference, PropertyValue, TimeSpan};
use windows::UI::Composition::{
    AnimationIterationBehavior, CompositionDrawingSurface, CompositionEasingFunction,
    CompositionStretch, CompositionSurfaceBrush, Compositor, ContainerVisual,
    ScalarKeyFrameAnimation, SpringScalarNaturalMotionAnimation, SpriteVisual,
    Vector3KeyFrameAnimation, Visual,
};
use windows_numerics::{Vector2, Vector3};

use super::island::Frame;

/// Name, left, top and edge (DIP in the sprite square) and picture of every layer.
type LayerRow = (&'static str, f32, f32, f32, &'static [u8]);
pub const LAYERS: [LayerRow; COUNT] = include!("../../assets/mochi/rig/layers.rs");
pub const COUNT: usize = 33;

/// Index of a layer in `LAYERS`; a wrong name does not compile (the callers are constants).
const fn at(name: &str) -> usize {
    let mut i = 0;
    while i < COUNT {
        let (a, b) = (LAYERS[i].0.as_bytes(), name.as_bytes());
        if a.len() == b.len() {
            let mut k = 0;
            while k < a.len() && a[k] == b[k] {
                k += 1;
            }
            if k == a.len() {
                return i;
            }
        }
        i += 1;
    }
    panic!("no such layer")
}

/// Edge of the sprite square, DIP. The body is 44 DIP tall in it: from the pill top to 8 DIP
/// below a Compact pill (36 DIP) and 4 DIP below a Peek pill (40 DIP).
pub const SPRITE: f32 = 54.0;
pub const BODY_H: f32 = 44.0;
/// The feet line inside the sprite, DIP (0.7 px of 128 above the bottom edge).
const FEET: f32 = SPRITE * (1.0 - 0.7 / 128.0);
/// Mochi's body box is this wide, centred in the pill; props float beside it.
pub const SLOT: f32 = 40.0;
/// Sprite top in pill-local DIP: body top on the pill top.
const SPRITE_Y: f32 = BODY_H - FEET;

/// Sprite edge in physical pixels for a DPI scale.
pub fn sprite_px(scale: f32) -> u32 {
    (SPRITE * scale).round().clamp(16.0, 256.0) as u32
}

/// Edge layer `i` is decoded at when the sprite is `px` wide. Pure.
pub fn layer_px(i: usize, px: u32) -> u32 {
    (LAYERS[i].3 / SPRITE * px as f32).ceil().max(4.0) as u32
}

/// Mochi's body box in window client pixels (`[left, top, right, bottom]`) for the proxy's
/// hit region: the part below the pill is added to the pill outline while Mochi takes the
/// pointer. Pure.
pub fn hit_rect(f: &Frame) -> [i32; 4] {
    let s = f.scale;
    [
        (f.x0 + f.w * 0.5 - SLOT * 0.5 * s).floor() as i32,
        f.y0.floor() as i32,
        (f.x0 + f.w * 0.5 + SLOT * 0.5 * s).ceil() as i32,
        (f.y0 + BODY_H * s).ceil() as i32,
    ]
}

/// Something that just happened, for a few seconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Moment {
    /// Something failed.
    Oops,
    /// The charger was plugged in.
    Plugged,
    /// A file landed on the shelf.
    Yay,
    /// Headphones connected.
    Listening,
}

/// What the real state asks of Mochi, highest priority first in `mood`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Signals {
    /// A file is dragged over the island.
    pub dragging: bool,
    pub moment: Option<Moment>,
    /// An agent session waits for approval or input.
    pub agent_needs: bool,
    /// An agent finished and the owner has not looked at the pill since.
    pub agent_done: bool,
    /// An agent session runs a tool.
    pub agent_types: bool,
    /// An agent session is thinking or running a command.
    pub agent_busy: bool,
    pub in_call: bool,
    /// Pilox records the screen, or OBS records or streams.
    pub recording: bool,
    /// The focus sprint (right click on Mochi) runs.
    pub sprint_running: bool,
    /// The focus sprint ended and the owner has not looked at the pill since.
    pub sprint_done: bool,
    /// Battery below 20 % and not charging.
    pub battery_low: bool,
    pub media_playing: bool,
    /// Nobody touched the PC for a while.
    pub away: bool,
    /// Late at night.
    pub late: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mood {
    /// Nothing active: breathing, blinks, a look around, an ear twitch.
    Calm,
    /// Headphones on, moving to the music.
    Vibing,
    /// Low battery.
    Drained,
    /// Late at night: heavy lids.
    Drowsy,
    Asleep,
    /// A focus session or a recording.
    Focused,
    Thinking,
    /// An agent works: Mochi types along.
    Typing,
    InCall,
    /// Something waits for the owner.
    Waiting,
    /// Something finished.
    Excited,
    Plugged,
    Sad,
    /// A file hangs over the island: arms and mouth open.
    Catching,
}

impl Mood {
    pub const ALL: [Mood; 14] = [
        Mood::Calm,
        Mood::Vibing,
        Mood::Drained,
        Mood::Drowsy,
        Mood::Asleep,
        Mood::Focused,
        Mood::Thinking,
        Mood::Typing,
        Mood::InCall,
        Mood::Waiting,
        Mood::Excited,
        Mood::Plugged,
        Mood::Sad,
        Mood::Catching,
    ];

    /// The mood called `name`, in any case (`--mochi`). Pure.
    pub fn named(name: &str) -> Option<Mood> {
        Self::ALL
            .into_iter()
            .find(|m| format!("{m:?}").eq_ignore_ascii_case(name))
    }
}

/// What matters most to the owner wins. Pure.
pub fn mood(s: Signals) -> Mood {
    if s.dragging {
        return Mood::Catching;
    }
    if s.agent_needs {
        return Mood::Waiting;
    }
    match s.moment {
        Some(Moment::Oops) => return Mood::Sad,
        Some(Moment::Plugged) => return Mood::Plugged,
        Some(Moment::Yay) => return Mood::Excited,
        Some(Moment::Listening) => return Mood::Vibing,
        None => {}
    }
    if s.agent_done || s.sprint_done {
        Mood::Excited
    } else if s.in_call {
        Mood::InCall
    } else if s.agent_types {
        Mood::Typing
    } else if s.agent_busy {
        Mood::Thinking
    } else if s.recording || s.sprint_running {
        Mood::Focused
    } else if s.battery_low {
        Mood::Drained
    } else if s.media_playing {
        Mood::Vibing
    } else if s.away {
        Mood::Asleep
    } else if s.late {
        Mood::Drowsy
    } else {
        Mood::Calm
    }
}

/// Battery below 20 % and not on the charger (`(level, charging)`). Pure.
pub fn battery_low(battery: Option<(u8, bool)>) -> bool {
    matches!(battery, Some((level, false)) if level < 20)
}

/// Untouched this long, Mochi sleeps.
const AWAY_MS: u32 = 5 * 60_000;

/// Nobody touched the PC for a while. Pure.
pub fn away(idle_ms: u32) -> bool {
    idle_ms >= AWAY_MS
}

/// The hours Mochi gets drowsy. Pure.
pub fn late(hour: u16) -> bool {
    !(5..23).contains(&hour)
}

// ---- poses -------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Eyes {
    Open,
    Star,
    /// Squeezed shut with joy.
    Arc,
    /// Asleep: the same line, hanging down.
    Shut,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mouth {
    Cat = 0,
    Open = 1,
    Small = 2,
    Oh = 3,
}

const MOUTHS: [usize; 4] = [
    at("mouth_cat"),
    at("mouth_open"),
    at("mouth_small"),
    at("mouth_o"),
];

/// An arm: turned up and outwards by `deg` (negative: inwards), moved towards the middle by `x`
/// and down by `y`, DIP.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Arm {
    deg: f32,
    x: f32,
    y: f32,
}

const fn arm(deg: f32, x: f32, y: f32) -> Arm {
    Arm { deg, x, y }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Body {
    Breathe,
    Slow,
    Bob,
    Hop,
    Tap,
    Still,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Arms {
    Rest,
    Type,
    Wave,
    Dance,
    Cheer,
}

/// How a prop shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Prop {
    /// Two copies rise beside the head and fade.
    Rise(usize),
    /// One stands beside the head and sways.
    Hold(usize),
    /// Runs down the cheek.
    Drip(usize),
}

/// Where every part of Mochi goes, and what keeps moving there.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Pose {
    /// How far each ear hangs outwards, degrees (negative: perked up).
    ears: f32,
    arms: [Arm; 2],
    eyes: Eyes,
    /// Height of each open eye (1: round).
    squint: [f32; 2],
    /// How far the lids are down, 0..=1.
    lid: f32,
    /// The brows' turn from the stern rest position, degrees (None: no brows).
    brow: Option<f32>,
    mouth: Mouth,
    blush: f32,
    /// Tilt of the whole body, degrees.
    lean: f32,
    squash: (f32, f32),
    /// Where the eyes look by themselves, -1..=1.
    gaze: (f32, f32),
    phones: bool,
    laptop: bool,
    prop: Option<Prop>,
    body: Body,
    swing: Arms,
    blinks: bool,
    /// The eyes wander now and then.
    wanders: bool,
    /// The mouth moves as if talking.
    talks: bool,
}

const REST: Pose = Pose {
    ears: 0.0,
    arms: [arm(0.0, 0.0, 0.0); 2],
    eyes: Eyes::Open,
    squint: [1.0; 2],
    lid: 0.0,
    brow: None,
    mouth: Mouth::Cat,
    blush: 0.85,
    lean: 0.0,
    squash: (1.0, 1.0),
    gaze: (0.0, 0.0),
    phones: false,
    laptop: false,
    prop: None,
    body: Body::Breathe,
    swing: Arms::Rest,
    blinks: true,
    wanders: false,
    talks: false,
};

/// Brows turned this far from their stern slant look worried.
const WORRIED: f32 = 30.0;

/// Joy at being touched, whatever else goes on.
const LOVED: Pose = Pose {
    ears: -6.0,
    arms: [arm(-128.0, 1.0, 0.5); 2],
    eyes: Eyes::Arc,
    mouth: Mouth::Open,
    blush: 1.0,
    prop: Some(Prop::Rise(at("heart"))),
    blinks: false,
    ..REST
};

/// The mood's pose, or the loved one while the pointer is on Mochi. Pure.
fn pose(m: Mood, hover: bool) -> Pose {
    if hover {
        return LOVED;
    }
    match m {
        Mood::Calm => Pose {
            wanders: true,
            ..REST
        },
        Mood::Vibing => Pose {
            arms: [arm(24.0, 0.0, 0.0); 2],
            eyes: Eyes::Arc,
            blush: 1.0,
            phones: true,
            prop: Some(Prop::Rise(at("note"))),
            body: Body::Bob,
            swing: Arms::Dance,
            blinks: false,
            ..REST
        },
        Mood::Drained => Pose {
            ears: 20.0,
            lid: 1.0,
            mouth: Mouth::Oh,
            blush: 0.35,
            lean: 4.0,
            squash: (1.04, 0.95),
            gaze: (0.0, 0.5),
            body: Body::Slow,
            blinks: false,
            ..REST
        },
        Mood::Drowsy => Pose {
            ears: 8.0,
            lid: 0.92,
            squash: (1.02, 0.98),
            gaze: (0.0, 0.35),
            body: Body::Slow,
            blinks: false,
            ..REST
        },
        Mood::Asleep => Pose {
            ears: 16.0,
            arms: [arm(-14.0, 1.0, 1.0); 2],
            eyes: Eyes::Shut,
            mouth: Mouth::Oh,
            blush: 0.9,
            squash: (1.08, 0.88),
            prop: Some(Prop::Rise(at("zed"))),
            body: Body::Slow,
            blinks: false,
            ..REST
        },
        Mood::Focused => Pose {
            ears: -4.0,
            brow: Some(0.0),
            mouth: Mouth::Small,
            blush: 0.6,
            ..REST
        },
        Mood::Thinking => Pose {
            ears: -3.0,
            arms: [arm(0.0, 0.0, 0.0), arm(-118.0, 8.0, 1.5)],
            squint: [1.0, 0.72],
            mouth: Mouth::Small,
            lean: -4.0,
            gaze: (0.8, -0.9),
            prop: Some(Prop::Hold(at("ask"))),
            ..REST
        },
        Mood::Typing => Pose {
            arms: [arm(-52.0, 4.5, 1.5); 2],
            gaze: (0.0, 0.9),
            laptop: true,
            body: Body::Tap,
            swing: Arms::Type,
            ..REST
        },
        Mood::InCall => Pose {
            ears: -4.0,
            phones: true,
            mouth: Mouth::Open,
            talks: true,
            ..REST
        },
        Mood::Waiting => Pose {
            ears: 6.0,
            arms: [arm(0.0, 0.0, 0.0), arm(138.0, 0.0, -1.0)],
            brow: Some(WORRIED),
            mouth: Mouth::Oh,
            gaze: (0.0, 0.3),
            prop: Some(Prop::Hold(at("bang"))),
            swing: Arms::Wave,
            ..REST
        },
        Mood::Excited => Pose {
            ears: -8.0,
            arms: [arm(142.0, 0.0, -1.0); 2],
            eyes: Eyes::Star,
            mouth: Mouth::Open,
            blush: 1.0,
            prop: Some(Prop::Rise(at("spark"))),
            body: Body::Hop,
            swing: Arms::Cheer,
            blinks: false,
            ..REST
        },
        Mood::Plugged => Pose {
            ears: -8.0,
            arms: [arm(60.0, 0.0, 0.0); 2],
            eyes: Eyes::Arc,
            mouth: Mouth::Open,
            blush: 1.0,
            prop: Some(Prop::Hold(at("bolt"))),
            body: Body::Bob,
            blinks: false,
            ..REST
        },
        Mood::Sad => Pose {
            ears: 26.0,
            arms: [arm(-10.0, 1.0, 1.0); 2],
            brow: Some(WORRIED),
            mouth: Mouth::Small,
            blush: 0.5,
            squash: (1.03, 0.96),
            gaze: (0.0, 0.8),
            prop: Some(Prop::Drip(at("tear"))),
            body: Body::Slow,
            ..REST
        },
        Mood::Catching => Pose {
            ears: -10.0,
            arms: [arm(112.0, 0.0, 0.0); 2],
            mouth: Mouth::Open,
            blush: 1.0,
            squash: (0.98, 1.03),
            gaze: (0.0, -0.6),
            body: Body::Still,
            ..REST
        },
    }
}

/// Mood loops run only while the pill shows Mochi and motion is on. Pure.
pub fn loops_on(shown: bool, motion: bool) -> bool {
    shown && motion
}

/// Where the eyes go for a pointer `(dx, dy)` DIP from Mochi's face, -1..=1 each. Pure.
pub fn look_at(dx: f32, dy: f32) -> (f32, f32) {
    let k = 1.0 / (18.0 + dx.hypot(dy));
    (
        (dx * k * 1.25).clamp(-1.0, 1.0),
        (dy * k * 1.25).clamp(-1.0, 1.0),
    )
}

/// How far the irises travel inside the whites, DIP.
const GAZE: (f32, f32) = (0.72, 0.62);
/// The whole face follows a little, which turns the head.
const FACE_TURN: (f32, f32) = (0.9, 0.5);

const POP_S: f32 = 0.34;
const POKE_S: f32 = 0.6;
/// A poke shows the loved pose this long.
pub const POKE_MS: u32 = 1400;
const PERK_SCALE: f32 = 1.06;
const PERK_LIFT: f32 = -2.0;
/// Two blinks in a 10.4 s cycle (4.4 s and 9.9 s in), 160 ms each.
const LIFE_S: f32 = 10.4;
const BLINKS_AT_S: [f32; 2] = [4.4, 9.9];
const BLINK_S: f32 = 0.16;
/// Beats of the music loops, seconds.
const BEAT_S: f32 = 0.55;

fn seconds(s: f32) -> TimeSpan {
    TimeSpan {
        Duration: (s * 10_000_000.0) as i64,
    }
}

fn v2(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

fn v3(x: f32, y: f32) -> Vector3 {
    Vector3 { X: x, Y: y, Z: 1.0 }
}

fn off(x: f32, y: f32) -> Vector3 {
    Vector3 { X: x, Y: y, Z: 0.0 }
}

/// The blink: open, shut for a moment, open. `(time 0..=1, height)`. Pure.
fn blink_keys() -> Vec<(f32, f32)> {
    let mut k = vec![(0.0, 1.0)];
    for at in BLINKS_AT_S {
        let p = |t: f32| (t / LIFE_S).clamp(0.0, 1.0);
        k.push((p(at), 1.0));
        k.push((p(at + BLINK_S * 0.4), 0.06));
        k.push((p(at + BLINK_S * 0.6), 0.06));
        k.push((p(at + BLINK_S), 1.0));
    }
    k.push((1.0, 1.0));
    k
}

/// A key-frame loop from `(time, value)` keys.
struct Keys {
    c: Compositor,
    ease: CompositionEasingFunction,
}

impl Keys {
    fn v3(
        &self,
        keys: &[(f32, Vector3)],
        dur: f32,
        forever: bool,
    ) -> Result<Vector3KeyFrameAnimation> {
        let a = self.c.CreateVector3KeyFrameAnimation()?;
        for &(t, v) in keys {
            a.InsertKeyFrameWithEasingFunction(t, v, &self.ease)?;
        }
        a.SetDuration(seconds(dur))?;
        if forever {
            a.SetIterationBehavior(AnimationIterationBehavior::Forever)?;
        }
        Ok(a)
    }

    fn f(&self, keys: &[(f32, f32)], dur: f32) -> Result<ScalarKeyFrameAnimation> {
        let a = self.c.CreateScalarKeyFrameAnimation()?;
        for &(t, v) in keys {
            a.InsertKeyFrameWithEasingFunction(t, v, &self.ease)?;
        }
        a.SetDuration(seconds(dur))?;
        a.SetIterationBehavior(AnimationIterationBehavior::Forever)?;
        Ok(a)
    }
}

/// The spring every part travels on: each start copies the target it is given.
struct Springs(SpringScalarNaturalMotionAnimation);

impl Springs {
    fn new(c: &Compositor) -> Result<Self> {
        let f = c.CreateSpringScalarAnimation()?;
        f.SetDampingRatio(0.56)?;
        f.SetPeriod(seconds(0.058))?;
        Ok(Self(f))
    }

    /// `what` of `v` springs to `to` from wherever it is.
    fn go(&self, v: &Visual, what: &HSTRING, to: f32) -> Result<()> {
        let boxed: IReference<f32> = PropertyValue::CreateSingle(to)?.cast()?;
        self.0.SetFinalValue(&boxed)?;
        v.StartAnimation(what, &self.0)
    }

    fn scale(&self, v: &Visual, to: Vector3, go: bool) -> Result<()> {
        if go {
            self.go(v, h!("Scale.X"), to.X)?;
            return self.go(v, h!("Scale.Y"), to.Y);
        }
        v.StopAnimation(h!("Scale.X"))?;
        v.StopAnimation(h!("Scale.Y"))?;
        v.SetScale(to)
    }

    fn offset(&self, v: &Visual, to: Vector3, go: bool) -> Result<()> {
        if go {
            self.go(v, h!("Offset.X"), to.X)?;
            return self.go(v, h!("Offset.Y"), to.Y);
        }
        v.StopAnimation(h!("Offset.X"))?;
        v.StopAnimation(h!("Offset.Y"))?;
        v.SetOffset(to)
    }

    fn turn(&self, v: &Visual, deg: f32, go: bool) -> Result<()> {
        if go {
            return self.go(v, h!("RotationAngleInDegrees"), deg);
        }
        v.StopAnimation(h!("RotationAngleInDegrees"))?;
        v.SetRotationAngleInDegrees(deg)
    }
}

/// One of `n` alternatives grows in while the others shrink away.
fn swap(sp: &Springs, v: &Visual, on: bool, flip: bool, go: bool) -> Result<()> {
    let k = if on { 1.0 } else { 0.0 };
    sp.scale(v, v3(k, if flip { -k } else { k }), go)
}

struct Eye {
    /// Squint (scale about the eye's middle).
    root: ContainerVisual,
    /// White, iris and lid together: grows in and out against the arc.
    open: ContainerVisual,
    /// The blink loop.
    blink: ContainerVisual,
    /// The pointer (or the pose) moves the iris; `wander` is its loop.
    gaze: ContainerVisual,
    wander: ContainerVisual,
    iris: SpriteVisual,
    star: SpriteVisual,
    lid: SpriteVisual,
    arc: SpriteVisual,
}

struct ArmRig {
    joint: ContainerVisual,
    swing: ContainerVisual,
    /// 1 the left arm, -1 the right one: outwards is the other way round.
    side: f32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Look {
    mood: Mood,
    hover: bool,
    shown: bool,
    motion: bool,
}

pub struct Mochi {
    /// Placement (offset, fade) and the DPI scale; in the scene's overlay.
    root: ContainerVisual,
    /// Vertical motion of the loops (bob, hop).
    bob: ContainerVisual,
    /// The hover perk (scale and lift about the feet).
    perk: ContainerVisual,
    /// Squash and stretch of the loops.
    breathe: ContainerVisual,
    /// One-shot squash of a mood change or a poke.
    pop: ContainerVisual,
    /// The pose's tilt and squash.
    lean: ContainerVisual,
    ears: [ContainerVisual; 2],
    twitch: ContainerVisual,
    cheeks: SpriteVisual,
    face: ContainerVisual,
    eyes: [Eye; 2],
    brows: [SpriteVisual; 2],
    mouths: [SpriteVisual; 4],
    /// Holds the mouths; the talk loop.
    talk: ContainerVisual,
    phones: SpriteVisual,
    laptop: SpriteVisual,
    arms: [ArmRig; 2],
    /// Beside the head: the prop on show, twice (Rise shows both).
    props: [SpriteVisual; 2],
    brushes: Vec<CompositionSurfaceBrush>,
    /// The layers' surfaces while uploaded (`COUNT`); the brushes point at them.
    surfaces: Vec<CompositionDrawingSurface>,
    springs: Springs,
    keys: Keys,
    fade: ScalarKeyFrameAnimation,
    pop_anim: Vector3KeyFrameAnimation,
    poke_anim: Vector3KeyFrameAnimation,
    look: Option<Look>,
    pose: Pose,
    /// The pose whose loops run.
    looping: Option<Pose>,
    /// Where the pointer draws the eyes (None: the pose decides).
    pointer: Option<(f32, f32)>,
}

fn unexpected() -> windows::core::Error {
    windows::Win32::Foundation::E_UNEXPECTED.into()
}

fn pair<T>(mut f: impl FnMut(usize) -> Result<T>) -> Result<[T; 2]> {
    Ok([f(0)?, f(1)?])
}

/// The middle of layer `i`, DIP in the sprite.
const fn middle(i: usize) -> (f32, f32) {
    let l = &LAYERS[i];
    (l.1 + l.3 * 0.5, l.2 + l.3 * 0.5)
}

impl Mochi {
    /// Builds Mochi's visuals on top of `parent` (the scene overlay) at rest, no surfaces yet
    /// (`attach` brings them), nothing running.
    pub fn new(c: &Compositor, parent: &ContainerVisual, scale: f32) -> Result<Self> {
        let feet = (SPRITE * 0.5, FEET);
        let group = |p: &ContainerVisual, pivot: (f32, f32)| -> Result<ContainerVisual> {
            let v = c.CreateContainerVisual()?;
            v.SetSize(v2(SPRITE, SPRITE))?;
            v.SetCenterPoint(off(pivot.0, pivot.1))?;
            p.Children()?.InsertAtTop(&v)?;
            Ok(v)
        };
        let mut brushes = Vec::with_capacity(COUNT);
        for _ in 0..COUNT {
            let b = c.CreateSurfaceBrush()?;
            b.SetStretch(CompositionStretch::Fill)?;
            brushes.push(b);
        }
        // A layer where it sits in the sprite, turning and scaling about `pivot` (sprite DIP).
        let part = |p: &ContainerVisual, i: usize, pivot: (f32, f32)| -> Result<SpriteVisual> {
            let (_, x, y, e, _) = LAYERS[i];
            let v = c.CreateSpriteVisual()?;
            v.SetSize(v2(e, e))?;
            v.SetOffset(off(x, y))?;
            v.SetCenterPoint(off(pivot.0 - x, pivot.1 - y))?;
            v.SetBrush(&brushes[i])?;
            p.Children()?.InsertAtTop(&v)?;
            Ok(v)
        };
        let still = |p: &ContainerVisual, i: usize| part(p, i, middle(i));

        let root = group(parent, (0.0, 0.0))?;
        let bob = group(&root, feet)?;
        let perk = group(&bob, feet)?;
        let breathe = group(&perk, feet)?;
        let pop = group(&breathe, feet)?;
        let lean = group(&pop, feet)?;
        let ear_at = [(16.5, 20.0), (SPRITE - 16.5, 20.0)];
        let ear_l = group(&lean, ear_at[0])?;
        let ear_r = group(&lean, ear_at[1])?;
        still(&ear_l, at("ear_l"))?;
        let twitch = group(&ear_r, ear_at[1])?;
        still(&twitch, at("ear_r"))?;
        still(&lean, at("body"))?;
        let cheeks = still(&lean, at("cheeks"))?;
        let face = group(&lean, (SPRITE * 0.5, 30.0))?;
        let eyes = pair(|i| {
            let l = [
                [
                    at("white_l"),
                    at("iris_l"),
                    at("star_l"),
                    at("lid_l"),
                    at("arc_l"),
                ],
                [
                    at("white_r"),
                    at("iris_r"),
                    at("star_r"),
                    at("lid_r"),
                    at("arc_r"),
                ],
            ][i];
            let mid = middle(l[0]);
            let root = group(&face, mid)?;
            let open = group(&root, mid)?;
            let blink = group(&open, mid)?;
            still(&blink, l[0])?;
            let gaze = group(&blink, mid)?;
            let wander = group(&gaze, mid)?;
            let iris = still(&wander, l[1])?;
            let star = still(&wander, l[2])?;
            star.SetScale(v3(0.0, 0.0))?;
            // The lid comes down from the top of the eye.
            let lid = part(&blink, l[3], (mid.0, LAYERS[l[0]].2))?;
            lid.SetScale(v3(1.0, 0.0))?;
            let arc = still(&root, l[4])?;
            arc.SetScale(v3(0.0, 0.0))?;
            Ok(Eye {
                root,
                open,
                blink,
                gaze,
                wander,
                iris,
                star,
                lid,
                arc,
            })
        })?;
        let brows = pair(|i| {
            let v = still(&face, [at("brow_l"), at("brow_r")][i])?;
            v.SetScale(v3(0.0, 0.0))?;
            Ok(v)
        })?;
        still(&face, at("nose"))?;
        let mouth_top = (SPRITE * 0.5, 31.5);
        let talk = group(&face, mouth_top)?;
        let mut mouths = Vec::with_capacity(MOUTHS.len());
        for (i, m) in MOUTHS.into_iter().enumerate() {
            let v = part(&talk, m, mouth_top)?;
            if i > 0 {
                v.SetScale(v3(0.0, 0.0))?;
            }
            mouths.push(v);
        }
        let mouths: [SpriteVisual; 4] = mouths.try_into().map_err(|_| unexpected())?;
        let phones = part(&lean, at("phones"), (SPRITE * 0.5, 30.0))?;
        phones.SetOpacity(0.0)?;
        let laptop = part(&lean, at("laptop"), (SPRITE * 0.5, 52.0))?;
        laptop.SetScale(v3(0.0, 0.0))?;
        let arms = pair(|i| {
            let shoulder = [(12.4, 35.4), (SPRITE - 12.4, 35.4)][i];
            let joint = group(&lean, shoulder)?;
            let swing = group(&joint, shoulder)?;
            still(&swing, [at("arm_l"), at("arm_r")][i])?;
            Ok(ArmRig {
                joint,
                swing,
                side: [1.0, -1.0][i],
            })
        })?;
        // Over everything, and not squashed with the body.
        let props = pair(|_| {
            let v = still(&bob, at("heart"))?;
            v.SetOpacity(0.0)?;
            Ok(v)
        })?;

        let ease: CompositionEasingFunction = c
            .CreateCubicBezierEasingFunction(v2(0.45, 0.0), v2(0.55, 1.0))?
            .cast()?;
        let keys = Keys {
            c: c.clone(),
            ease: ease.clone(),
        };
        let fade = c.CreateScalarKeyFrameAnimation()?;
        fade.InsertExpressionKeyFrame(0.0, h!("this.StartingValue"))?;
        fade.InsertKeyFrameWithEasingFunction(1.0, 0.0, &ease)?;
        fade.SetDuration(seconds(0.2))?;
        let one = v3(1.0, 1.0);
        let pop_anim = keys.v3(
            &[
                (0.0, one),
                (0.3, v3(1.05, 0.95)),
                (0.65, v3(0.98, 1.02)),
                (1.0, one),
            ],
            POP_S,
            false,
        )?;
        let poke_anim = keys.v3(
            &[
                (0.0, one),
                (0.15, v3(1.16, 0.84)),
                (0.38, v3(0.92, 1.1)),
                (0.62, v3(1.04, 0.96)),
                (0.82, v3(0.99, 1.01)),
                (1.0, one),
            ],
            POKE_S,
            false,
        )?;
        let m = Self {
            root,
            bob,
            perk,
            breathe,
            pop,
            lean,
            ears: [ear_l, ear_r],
            twitch,
            cheeks,
            face,
            eyes,
            brows,
            mouths,
            talk,
            phones,
            laptop,
            arms,
            props,
            brushes,
            surfaces: Vec::new(),
            springs: Springs::new(c)?,
            keys,
            fade,
            pop_anim,
            poke_anim,
            look: None,
            pose: REST,
            looping: None,
            pointer: None,
        };
        m.cheeks.SetOpacity(REST.blush)?;
        m.rescale(scale)?;
        Ok(m)
    }

    /// The decoded layers, one surface each in `LAYERS` order (start-up and after a DPI change;
    /// the previous surfaces go).
    pub fn attach(&mut self, surfaces: Vec<CompositionDrawingSurface>) -> Result<()> {
        if surfaces.len() != COUNT {
            return Err(windows::Win32::Foundation::E_INVALIDARG.into());
        }
        for (b, s) in self.brushes.iter().zip(&surfaces) {
            b.SetSurface(s)?;
        }
        self.surfaces = surfaces;
        Ok(())
    }

    /// DIP to physical pixels (start-up and DPI change). The surfaces stretch until the layers
    /// decoded at the new size arrive.
    pub fn rescale(&self, scale: f32) -> Result<()> {
        self.root.SetScale(v3(scale, scale))
    }

    /// Mood, hover (or a poke), whether the pill shows Mochi (Compact or Peek) and whether
    /// motion is on. Sends every part that differs to its new place and swaps the loops; a
    /// no-op when nothing changed. Never from the tick.
    pub fn set(&mut self, mood: Mood, hover: bool, shown: bool, motion: bool) -> Result<()> {
        let look = Look {
            mood,
            hover,
            shown,
            motion,
        };
        let prev = self.look.replace(look);
        if prev == Some(look) {
            return Ok(());
        }
        let go = motion && shown;
        let to = pose(mood, hover);
        if to != self.pose {
            let from = std::mem::replace(&mut self.pose, to);
            self.move_to(&from, &to, go)?;
            if go && prev.is_some() {
                self.pop.StartAnimation(h!("Scale"), &self.pop_anim)?;
            }
        }
        let perk = hover && shown;
        if prev.map(|p| p.hover && p.shown) != Some(perk) {
            let (k, y) = if perk {
                (PERK_SCALE, PERK_LIFT)
            } else {
                (1.0, 0.0)
            };
            self.springs.scale(&self.perk.cast()?, v3(k, k), go)?;
            self.springs.offset(&self.perk.cast()?, off(0.0, y), go)?;
        }
        let want = loops_on(shown, motion).then_some(to);
        if want != self.looping {
            self.stop_loops()?;
            if let Some(p) = &want {
                self.start_loops(p)?;
            }
            self.looping = want;
        }
        Ok(())
    }

    fn fade_to(&self, v: &SpriteVisual, o: f32, go: bool) -> Result<()> {
        if go {
            self.fade.InsertKeyFrame(1.0, o)?;
            return v.StartAnimation(h!("Opacity"), &self.fade);
        }
        v.StopAnimation(h!("Opacity"))?;
        v.SetOpacity(o)
    }

    fn move_to(&self, a: &Pose, b: &Pose, go: bool) -> Result<()> {
        let sp = &self.springs;
        if a.ears != b.ears {
            sp.turn(&self.ears[0].cast()?, -b.ears, go)?;
            sp.turn(&self.ears[1].cast()?, b.ears, go)?;
        }
        for ((rig, from), to) in self.arms.iter().zip(a.arms).zip(b.arms) {
            if from != to {
                let v: Visual = rig.joint.cast()?;
                sp.turn(&v, to.deg * rig.side, go)?;
                sp.offset(&v, off(to.x * rig.side, to.y), go)?;
            }
        }
        for (i, e) in self.eyes.iter().enumerate() {
            if a.eyes != b.eyes {
                let open = matches!(b.eyes, Eyes::Open | Eyes::Star);
                swap(sp, &e.open.cast()?, open, false, go)?;
                swap(sp, &e.arc.cast()?, !open, b.eyes == Eyes::Shut, go)?;
                swap(sp, &e.star.cast()?, b.eyes == Eyes::Star, false, go)?;
                swap(sp, &e.iris.cast()?, b.eyes != Eyes::Star, false, go)?;
            }
            if a.squint[i] != b.squint[i] {
                sp.scale(&e.root.cast()?, v3(1.0, b.squint[i]), go)?;
            }
            if a.lid != b.lid {
                sp.scale(&e.lid.cast()?, v3(1.0, b.lid), go)?;
            }
        }
        if a.brow != b.brow {
            for (v, side) in self.brows.iter().zip([-1.0, 1.0]) {
                let v: Visual = v.cast()?;
                swap(sp, &v, b.brow.is_some(), false, go)?;
                sp.turn(&v, b.brow.unwrap_or(0.0) * side, go)?;
            }
        }
        if a.mouth != b.mouth {
            for (i, v) in self.mouths.iter().enumerate() {
                swap(sp, &v.cast()?, i == b.mouth as usize, false, go)?;
            }
        }
        if a.blush != b.blush {
            self.fade_to(&self.cheeks, b.blush, go)?;
        }
        if a.lean != b.lean {
            sp.turn(&self.lean.cast()?, b.lean, go)?;
        }
        if a.squash != b.squash {
            sp.scale(&self.lean.cast()?, v3(b.squash.0, b.squash.1), go)?;
        }
        if a.phones != b.phones {
            let (_, x, y, ..) = LAYERS[at("phones")];
            let up = if b.phones { 0.0 } else { -7.0 };
            sp.offset(&self.phones.cast()?, off(x, y + up), go)?;
            self.fade_to(&self.phones, if b.phones { 1.0 } else { 0.0 }, go)?;
        }
        if a.laptop != b.laptop {
            swap(sp, &self.laptop.cast()?, b.laptop, false, go)?;
        }
        if a.gaze != b.gaze {
            self.gaze(go)?;
        }
        Ok(())
    }

    /// The eyes (and a little of the face) turn to the pointer, or where the pose looks.
    fn gaze(&self, go: bool) -> Result<()> {
        let (x, y) = self.pointer.unwrap_or(self.pose.gaze);
        for e in &self.eyes {
            let to = off(x * GAZE.0, y * GAZE.1);
            self.springs.offset(&e.gaze.cast()?, to, go)?;
        }
        let to = off(x * FACE_TURN.0, y * FACE_TURN.1);
        self.springs.offset(&self.face.cast()?, to, go)
    }

    /// The pointer is `(dx, dy)` DIP from the middle of Mochi's face, or gone.
    pub fn look(&mut self, d: Option<(f32, f32)>) -> Result<()> {
        // A quarter of a DIP on screen is the finest step worth a spring.
        let to = d.map(|(x, y)| {
            let (x, y) = look_at(x, y);
            ((x * 8.0).round() / 8.0, (y * 8.0).round() / 8.0)
        });
        if to == self.pointer {
            return Ok(());
        }
        self.pointer = to;
        let go = self.look.is_some_and(|l| l.motion && l.shown);
        self.gaze(go)
    }

    fn start_loops(&self, p: &Pose) -> Result<()> {
        let k = &self.keys;
        let one = v3(1.0, 1.0);
        let up = |y: f32| off(0.0, y);
        let scale = |a: &Vector3KeyFrameAnimation| self.breathe.StartAnimation(h!("Scale"), a);
        let bob = |a: &Vector3KeyFrameAnimation| self.bob.StartAnimation(h!("Offset"), a);
        match p.body {
            Body::Breathe => scale(&k.v3(
                &[(0.0, one), (0.5, v3(1.025, 0.975)), (1.0, one)],
                3.6,
                true,
            )?)?,
            Body::Slow => {
                scale(&k.v3(&[(0.0, one), (0.5, v3(1.04, 0.96)), (1.0, one)], 5.2, true)?)?
            }
            Body::Tap => scale(&k.v3(
                &[(0.0, one), (0.5, v3(1.012, 0.988)), (1.0, one)],
                0.36,
                true,
            )?)?,
            Body::Bob => {
                bob(&k.v3(
                    &[(0.0, up(0.0)), (0.5, up(-1.3)), (1.0, up(0.0))],
                    BEAT_S,
                    true,
                )?)?;
                let (low, high) = (v3(1.03, 0.97), v3(0.99, 1.01));
                scale(&k.v3(&[(0.0, low), (0.5, high), (1.0, low)], BEAT_S, true)?)?;
            }
            Body::Hop => {
                let hop = [
                    (0.0, up(0.0)),
                    (0.35, up(-3.0)),
                    (0.7, up(0.0)),
                    (1.0, up(0.0)),
                ];
                bob(&k.v3(&hop, 0.9, true)?)?;
                let low = v3(1.06, 0.94);
                let s = [
                    (0.0, low),
                    (0.12, v3(0.95, 1.05)),
                    (0.6, one),
                    (0.72, low),
                    (1.0, low),
                ];
                scale(&k.v3(&s, 0.9, true)?)?;
            }
            Body::Still => {}
        }
        for (i, a) in self.arms.iter().enumerate() {
            let side = a.side;
            let turn = |keys: &[(f32, f32)], dur: f32| -> Result<()> {
                let keys: Vec<_> = keys.iter().map(|(t, d)| (*t, d * side)).collect();
                a.swing
                    .StartAnimation(h!("RotationAngleInDegrees"), &k.f(&keys, dur)?)
            };
            match p.swing {
                Arms::Rest => turn(&[(0.0, 0.0), (0.5, 5.0), (1.0, 0.0)], 3.6)?,
                // One paw, then the other.
                Arms::Type => {
                    let (down, rest) = (off(0.0, 1.3), off(0.0, 0.0));
                    let keys = if i == 0 {
                        [(0.0, rest), (0.25, down), (0.5, rest), (1.0, rest)]
                    } else {
                        [(0.0, rest), (0.5, rest), (0.75, down), (1.0, rest)]
                    };
                    a.swing
                        .StartAnimation(h!("Offset"), &k.v3(&keys, 0.36, true)?)?;
                }
                Arms::Wave if i == 1 => turn(&[(0.0, -16.0), (0.5, 16.0), (1.0, -16.0)], 0.62)?,
                Arms::Wave => {}
                Arms::Dance => {
                    let d = if i == 0 { 14.0 } else { -14.0 };
                    turn(&[(0.0, -d), (0.5, d), (1.0, -d)], 2.0 * BEAT_S)?;
                }
                Arms::Cheer => turn(&[(0.0, -12.0), (0.5, 12.0), (1.0, -12.0)], 0.45)?,
            }
        }
        // An ear twitches now and then, in every mood that is awake.
        if p.eyes != Eyes::Shut {
            let t = |s: f32| s / LIFE_S;
            let keys = [
                (0.0, 0.0),
                (t(6.6), 0.0),
                (t(6.7), 11.0),
                (t(6.82), -3.0),
                (t(6.94), 8.0),
                (t(7.1), 0.0),
                (1.0, 0.0),
            ];
            self.twitch
                .StartAnimation(h!("RotationAngleInDegrees"), &k.f(&keys, LIFE_S)?)?;
        }
        for e in &self.eyes {
            if p.blinks {
                let keys: Vec<_> = blink_keys()
                    .iter()
                    .map(|(t, h)| (*t, v3(1.0, *h)))
                    .collect();
                e.blink
                    .StartAnimation(h!("Scale"), &k.v3(&keys, LIFE_S, true)?)?;
            }
            if p.wanders {
                let t = |s: f32| s / (LIFE_S * 1.5);
                let (l, r) = (off(-GAZE.0 * 0.8, 0.0), off(GAZE.0 * 0.8, -GAZE.1 * 0.3));
                let keys = [
                    (0.0, off(0.0, 0.0)),
                    (t(2.6), off(0.0, 0.0)),
                    (t(2.8), l),
                    (t(4.0), l),
                    (t(4.2), r),
                    (t(5.6), r),
                    (t(5.8), off(0.0, 0.0)),
                    (1.0, off(0.0, 0.0)),
                ];
                e.wander
                    .StartAnimation(h!("Offset"), &k.v3(&keys, LIFE_S * 1.5, true)?)?;
            }
        }
        if p.talks {
            let keys = [0.0, 0.14, 0.3, 0.44, 0.6, 0.72, 0.86, 1.0]
                .into_iter()
                .zip([0.35, 1.0, 0.5, 0.9, 0.3, 0.8, 0.45, 0.35])
                .map(|(t, h)| (t, v3(1.0, h)))
                .collect::<Vec<_>>();
            self.talk
                .StartAnimation(h!("Scale"), &k.v3(&keys, 1.5, true)?)?;
        }
        match p.prop {
            Some(prop) => self.start_prop(prop),
            None => Ok(()),
        }
    }

    fn start_prop(&self, prop: Prop) -> Result<()> {
        let (Prop::Rise(i) | Prop::Hold(i) | Prop::Drip(i)) = prop;
        let k = &self.keys;
        let e = LAYERS[i].3;
        // Top-left for a prop whose middle is at (x, y).
        let at = |x: f32, y: f32| off(x - e * 0.5, y - e * 0.5);
        for (n, v) in self.props.iter().enumerate() {
            v.SetBrush(&self.brushes[i])?;
            v.SetSize(v2(e, e))?;
            v.SetCenterPoint(off(e * 0.5, e * 0.5))?;
            v.SetRotationAngleInDegrees(0.0)?;
            match prop {
                // The left one starts half a cycle later and is smaller.
                Prop::Rise(_) => {
                    let (x, s, tilt) = [(55.5, 0.78, 10.0), (-1.5, 0.6, -12.0)][n];
                    let dur = 2.6;
                    let half = 0.5 * n as f32;
                    let shift = |t: f32| (t + half).rem_euclid(1.0);
                    let y = |t: f32| 36.0 - 19.0 * t;
                    let o = |t: f32| (t / 0.18).min((1.0 - t) / 0.35).clamp(0.0, 1.0);
                    // Keys of the second copy wrap around; both ends get the wrapped value.
                    let mut ts: Vec<f32> = (0..=10).map(|j| j as f32 / 10.0).collect();
                    ts.push(half);
                    ts.sort_by(f32::total_cmp);
                    ts.dedup();
                    let line = k.c.CreateLinearEasingFunction()?;
                    let place = k.c.CreateVector3KeyFrameAnimation()?;
                    let glow = k.c.CreateScalarKeyFrameAnimation()?;
                    for t in ts {
                        let u = shift(t);
                        let sway = (u * std::f32::consts::TAU).sin() * 1.4;
                        // Where the copy wraps it is invisible, so the jump does not show.
                        place.InsertKeyFrameWithEasingFunction(t, at(x + sway, y(u)), &line)?;
                        glow.InsertKeyFrameWithEasingFunction(t, o(u), &line)?;
                    }
                    place.SetDuration(seconds(dur))?;
                    place.SetIterationBehavior(AnimationIterationBehavior::Forever)?;
                    glow.SetDuration(seconds(dur))?;
                    glow.SetIterationBehavior(AnimationIterationBehavior::Forever)?;
                    v.SetScale(v3(s, s))?;
                    v.SetRotationAngleInDegrees(tilt)?;
                    v.StartAnimation(h!("Offset"), &place)?;
                    v.StartAnimation(h!("Opacity"), &glow)?;
                }
                Prop::Hold(_) if n == 0 => {
                    v.SetOffset(at(55.0, 24.0))?;
                    v.SetScale(v3(0.2, 0.2))?;
                    self.springs.scale(&v.cast()?, v3(1.0, 1.0), true)?;
                    self.fade_to(v, 1.0, true)?;
                    let sway = k.f(&[(0.0, -7.0), (0.5, 9.0), (1.0, -7.0)], 1.5)?;
                    v.StartAnimation(h!("RotationAngleInDegrees"), &sway)?;
                }
                Prop::Drip(_) if n == 0 => {
                    v.SetScale(v3(0.5, 0.5))?;
                    let fall = [
                        (0.0, at(17.5, 31.5)),
                        (0.35, at(17.0, 32.5)),
                        (0.8, at(16.0, 42.0)),
                        (1.0, at(16.0, 43.0)),
                    ];
                    v.StartAnimation(h!("Offset"), &k.v3(&fall, 1.9, true)?)?;
                    let show = k.f(
                        &[(0.0, 0.0), (0.2, 1.0), (0.65, 1.0), (0.85, 0.0), (1.0, 0.0)],
                        1.9,
                    )?;
                    v.StartAnimation(h!("Opacity"), &show)?;
                }
                _ => v.SetOpacity(0.0)?,
            }
        }
        Ok(())
    }

    /// Stops every loop and puts what it moved back to rest.
    fn stop_loops(&self) -> Result<()> {
        let one = v3(1.0, 1.0);
        let zero = off(0.0, 0.0);
        self.bob.StopAnimation(h!("Offset"))?;
        self.bob.SetOffset(zero)?;
        for v in [&self.breathe, &self.talk] {
            v.StopAnimation(h!("Scale"))?;
            v.SetScale(one)?;
        }
        self.twitch.StopAnimation(h!("RotationAngleInDegrees"))?;
        self.twitch.SetRotationAngleInDegrees(0.0)?;
        for a in &self.arms {
            a.swing.StopAnimation(h!("RotationAngleInDegrees"))?;
            a.swing.StopAnimation(h!("Offset"))?;
            a.swing.SetRotationAngleInDegrees(0.0)?;
            a.swing.SetOffset(zero)?;
        }
        for e in &self.eyes {
            e.blink.StopAnimation(h!("Scale"))?;
            e.blink.SetScale(one)?;
            e.wander.StopAnimation(h!("Offset"))?;
            e.wander.SetOffset(zero)?;
        }
        for v in &self.props {
            for p in ANIMATED {
                v.StopAnimation(p)?;
            }
            v.SetOpacity(0.0)?;
        }
        Ok(())
    }

    /// The squish of a poke (the app shows the loved pose for `POKE_MS` with it). It ends on
    /// the rest value, so nothing has to be cleaned up afterwards.
    pub fn poke(&self) -> Result<()> {
        self.pop.StartAnimation(h!("Scale"), &self.poke_anim)
    }

    /// Tick path: the sprite's offset on the body and the fade (the card, the alert, the game
    /// strip and the drawer header take the whole pill). Two property writes.
    pub fn apply(&self, f: &Frame) -> Result<()> {
        let s = f.scale;
        self.root.SetOffset(off(
            (f.w * 0.5 - SPRITE * 0.5 * s).round(),
            (SPRITE_Y * s).round(),
        ))?;
        self.root.SetOpacity(f.pill_opacity * (1.0 - f.alert))
    }
}

/// Every property an animation of ours runs on.
const ANIMATED: [&HSTRING; 8] = [
    h!("Offset"),
    h!("Offset.X"),
    h!("Offset.Y"),
    h!("Scale"),
    h!("Scale.X"),
    h!("Scale.Y"),
    h!("RotationAngleInDegrees"),
    h!("Opacity"),
];

/// Stops everything DWM animates on `v` and below it.
fn silence(v: &Visual) {
    for n in ANIMATED {
        let _ = v.StopAnimation(n);
    }
    if let Ok(children) = v.cast::<ContainerVisual>().and_then(|c| c.Children()) {
        for c in &children {
            silence(&c);
        }
        let _ = children.RemoveAll();
    }
}

impl Drop for Mochi {
    fn drop(&mut self) {
        // Stop what DWM runs for us, let go of the surfaces, then detach the tree so DWM drops
        // its references and the animations go with this struct.
        if let Ok(v) = self.root.cast() {
            silence(&v);
        }
        for b in &self.brushes {
            let _ = b.SetSurface(None::<&windows::UI::Composition::ICompositionSurface>);
        }
        self.surfaces.clear();
        if let Ok(parent) = self.root.Parent() {
            let _ = parent.Children().and_then(|c| c.Remove(&self.root));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mood_priority_follows_the_real_state() {
        let s = Signals::default();
        assert_eq!(mood(s), Mood::Calm);
        // Each signal added on top of all the weaker ones takes over.
        type Step = (fn(&mut Signals), Mood);
        let steps: [Step; 13] = [
            (|s| s.late = true, Mood::Drowsy),
            (|s| s.away = true, Mood::Asleep),
            (|s| s.media_playing = true, Mood::Vibing),
            (|s| s.battery_low = true, Mood::Drained),
            (|s| s.recording = true, Mood::Focused),
            (|s| s.agent_busy = true, Mood::Thinking),
            (|s| s.agent_types = true, Mood::Typing),
            (|s| s.in_call = true, Mood::InCall),
            (|s| s.agent_done = true, Mood::Excited),
            (|s| s.moment = Some(Moment::Plugged), Mood::Plugged),
            (|s| s.moment = Some(Moment::Oops), Mood::Sad),
            (|s| s.agent_needs = true, Mood::Waiting),
            (|s| s.dragging = true, Mood::Catching),
        ];
        let mut all = s;
        for (set, want) in steps {
            set(&mut all);
            assert_eq!(mood(all), want);
        }
        let sprint = Signals {
            sprint_running: true,
            ..s
        };
        assert_eq!(mood(sprint), Mood::Focused);
        let done = Signals {
            sprint_done: true,
            ..s
        };
        assert_eq!(mood(done), Mood::Excited);
    }

    #[test]
    fn the_quiet_signals() {
        assert!(battery_low(Some((19, false))));
        assert!(!battery_low(Some((19, true))));
        assert!(!battery_low(Some((20, false))));
        assert!(!battery_low(None));
        assert!(away(AWAY_MS) && !away(AWAY_MS - 1));
        assert!(late(23) && late(0) && late(4) && !late(5) && !late(22));
    }

    #[test]
    fn every_mood_has_a_pose_of_its_own_and_a_touch_wins() {
        for (i, a) in Mood::ALL.into_iter().enumerate() {
            assert_eq!(pose(a, true), LOVED);
            assert_eq!(Mood::named(&format!("{a:?}").to_lowercase()), Some(a));
            for b in &Mood::ALL[i + 1..] {
                assert_ne!(pose(a, false), pose(*b, false), "{a:?} looks like {b:?}");
            }
        }
        assert_eq!(Mood::named("nope"), None);
        // Shut, squeezed and starry eyes do not blink.
        for m in Mood::ALL {
            let p = pose(m, false);
            assert!(!p.blinks || p.eyes == Eyes::Open, "{m:?}");
        }
    }

    #[test]
    fn loops_run_only_shown_with_motion() {
        assert!(loops_on(true, true));
        assert!(!loops_on(false, true));
        assert!(!loops_on(true, false));
    }

    #[test]
    fn blink_keys_rise_and_fit_the_cycle() {
        let k = blink_keys();
        assert!(k.windows(2).all(|w| w[0].0 < w[1].0), "{k:?}");
        assert_eq!((k[0], k[k.len() - 1]), ((0.0, 1.0), (1.0, 1.0)));
    }

    #[test]
    fn the_eyes_follow_the_pointer_and_stay_in_the_whites() {
        let (x, y) = look_at(30.0, 0.0);
        assert!(x > 0.6 && y == 0.0);
        assert!(look_at(-30.0, 10.0).0 < 0.0);
        for (dx, dy) in [(500.0, -300.0), (-1.0, 1.0), (0.0, 0.0)] {
            let (x, y) = look_at(dx, dy);
            assert!(x.abs() <= 1.0 && y.abs() <= 1.0);
        }
        // White and iris radii, less their soft edges.
        let slack = (LAYERS[at("white_l")].3 - LAYERS[at("iris_l")].3) * 0.5;
        assert!(GAZE.0 <= slack + 0.1, "{slack}");
    }

    #[test]
    fn layers_are_decoded_at_their_own_size() {
        let px = sprite_px(1.5);
        for (i, l) in LAYERS.iter().enumerate() {
            assert!(l.3 > 1.0 && l.3 < SPRITE, "{}", l.0);
            let e = layer_px(i, px);
            assert!(e as f32 >= l.3 * 1.5 && (e as f32) < l.3 * 1.5 + 1.1);
        }
    }

    #[test]
    fn mochi_hangs_below_a_pill_that_fits_it() {
        // The body is 92.6 px wide in 128 (the sheet, before the rig).
        const BODY_W: f32 = SPRITE * 92.6 / 128.0;
        // Body top on the pill top, feet 4 to 8 DIP below the Peek and Compact pill.
        let body_top = SPRITE_Y + FEET - SPRITE * 104.5 / 128.0;
        assert!(body_top.abs() < 0.5, "{body_top}");
        const { assert!((BODY_H - 40.0 >= 4.0) && (BODY_H - 36.0 <= 8.0)) };
        const { assert!(BODY_W <= SLOT) };
        const { assert!(crate::render::island::REST_W >= SPRITE + 12.0) };
        assert_eq!(sprite_px(1.0), 54);
        assert_eq!(sprite_px(1.5), 81);
    }

    #[test]
    fn hit_rect_covers_the_body_in_window_pixels() {
        use crate::intent::IslandState;
        use crate::render::card::Tab;
        use crate::render::shape::Mode;
        let layout = crate::platform::monitor::Layout {
            x: 0,
            y: 0,
            width: 780,
            height: 540,
            scale: 1.5,
        };
        let mut f = crate::render::island::Island::new(IslandState::Compact, Tab::Music)
            .frame(Mode::Floating, &layout);
        f.x0 = 300.0;
        f.y0 = 12.0;
        // Centred on the 114 px (76 DIP) pill: 60 px wide.
        let r = hit_rect(&f);
        assert_eq!(r, [327, 12, 387, 78]);
        // 66 px tall against a 54 px Compact pill: the feet hang below it.
        assert!(r[3] as f32 > f.y0 + f.h);
    }
}
