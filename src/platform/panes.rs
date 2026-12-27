//! The Clear widgets' Liquid Glass (ARCHITECTURE §8.1): one lens with a pane per widget. It is
//! built from the island's parts (`platform/lens.rs`), with one difference: it looks at the
//! shell's desktop window (wallpaper and icons) and not at the monitor. So it never sees the
//! widgets themselves, which therefore stay in screenshots, nor the windows in front of them,
//! and a still desktop costs nothing: no frame arrives until the desktop changes.
//!
//! Only when the owner keeps the widgets above other windows does it look at the monitor, since
//! those windows are then what lies behind the glass. The layer is left out of captures
//! meanwhile and each capture is compared with the last one, as for the island.
//!
//! A widget's glass is there all day, and the graphics driver keeps about 35 MB for it. So the
//! chip only draws while something moves. Once the desktop has kept still for some seconds the
//! picture is made again by the CPU's own device (`Kind::Still`), which stays to watch the
//! desktop (`feed::Watch`), and the chip's goes. Moving glass on the CPU would take several cores: anything
//! that moves brings the chip back (`Rest` decides).
//!
//! Warm tier: thread, device, capture and swap chains exist while a Clear widget can be seen
//! with the real glass on (`app/glass.rs`).

use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::core::Result;
use windows::Foundation::TypedEventHandler;
use windows::Win32::Foundation::{E_ABORT, E_POINTER};
use windows::Win32::Graphics::Direct3D11::ID3D11Query;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8_UNORM;
use windows::Win32::Graphics::Dxgi::{IDXGISwapChain1, DXGI_ERROR_DEVICE_REMOVED};

use super::feed::{Box4, Changes, Shot, Tap, Watch};
use super::lens::{
    copy_part, layer, Chain, Core, Frost, Kind, Layer, Lease, Look, BGRA, GLOW_RATE,
};
use super::mirror::CaptureItem;
use super::pace::Pace;
use super::{wait_any, ComMta, Event, WaitAny};
use crate::event::{post_event, AppEvent};
use crate::log;

/// Desktop around a pane that its edge and its blur read, px.
const REACH: i32 = 96;
/// How long a widget glides to its place, and along which curve (render/widget_layer.rs moves
/// the widget itself, so both must agree).
pub const GLIDE_MS: f32 = 280.0;
pub const GLIDE_CURVE: [f32; 4] = [0.2, 0.8, 0.2, 1.0];
/// A new pane's lens swells up like a drop and settles after this long, s.
const SWELL_S: f32 = 0.9;
/// The pointer lights panes this near, px.
const LIGHT_REACH: f32 = 140.0;
/// The chip's device goes when nothing has moved for this long; twice as long each time it was
/// needed again soon, up to `MAX_DOUBLED` times. Some drivers (Intel's) leave a few handles
/// behind with every device, and making one takes them up to 0.1 s.
const HOLD: Duration = Duration::from_secs(5);
const MAX_DOUBLED: u32 = 6;
/// At least this long while the pointer rests on a widget: it is about to move again.
const HOLD_LIT: Duration = Duration::from_secs(60);
/// A rest this long was worth it: the doubling starts over.
const GOOD_REST: Duration = Duration::from_secs(600);
/// So many changes behind the glass in this time (an animation, a desktop clock with seconds):
/// the chip draws them for less.
const BUSY: u32 = 5;
const BUSY_IN: Duration = Duration::from_secs(10);
/// While resting the desktop is looked at this often at most.
const REST_EVERY: Duration = Duration::from_millis(100);
/// T0 shows the new pictures by then and DWM has let go of the old ones; closed earlier, a
/// device left shared sections behind.
const LEAVE: Duration = Duration::from_millis(400);

/// One widget's glass.
#[derive(Clone, Debug, PartialEq)]
pub struct Pane {
    /// Which widget it belongs to.
    pub key: u32,
    /// Its shape and material; the body starts at (0, 0) and fills the pane.
    pub look: Look,
    /// Its left top on the widget layer, px.
    pub at: (i32, i32),
    /// A new place is reached the way the widget gets there, and a new pane swells up.
    pub animate: bool,
}

#[derive(Debug)]
pub enum PanesEvent {
    /// The first frame of a pane's (new) swap chain is in it: lens id, pane key.
    Ready(u32, u32, Chain),
    /// Lens `id` cannot go on: the widgets stay plain.
    Failed(u32),
}

enum Cmd {
    /// Every pane there is now.
    Panes(Vec<Pane>),
    /// The pointer on the layer, px, or nowhere near.
    Light(Option<(f32, f32)>),
}

/// What the panes look at.
#[derive(Debug)]
pub struct Scene {
    pub item: CaptureItem,
    /// The widget layer's left top inside the captured picture, px, and its size.
    pub at: (i32, i32),
    pub size: (u32, u32),
    /// The capture may show the panes' own window.
    pub mirror: bool,
}

/// The running glass of the widgets.
pub struct Panes {
    pub id: u32,
    to: Sender<Cmd>,
    dirty: Arc<Event>,
    stop: Arc<Event>,
    thread: Option<JoinHandle<()>>,
}

impl Panes {
    pub fn start(id: u32, scene: Scene, panes: Vec<Pane>) -> Result<Self> {
        let (to, from) = mpsc::channel();
        let dirty = Arc::new(Event::new(false)?);
        let stop = Arc::new(Event::new(true)?);
        let (d, s) = (Arc::clone(&dirty), Arc::clone(&stop));
        let thread = std::thread::Builder::new()
            .name("panes".into())
            .spawn(move || {
                let com = ComMta::init();
                if let Err(e) = run(id, &scene, panes, &from, &d, &s) {
                    log!("panes: stopped {:?}", e.code());
                    post_event(AppEvent::Panes(PanesEvent::Failed(id)));
                }
                drop(scene);
                super::free_unused_libraries();
                drop(com);
            })
            .map_err(|_| windows::core::Error::from(E_POINTER))?;
        Ok(Self {
            id,
            to,
            dirty,
            stop,
            thread: Some(thread),
        })
    }

    pub fn set(&self, panes: Vec<Pane>) {
        self.send(Cmd::Panes(panes));
    }

    pub fn light(&self, p: Option<(f32, f32)>) {
        self.send(Cmd::Light(p));
    }

    fn send(&self, c: Cmd) {
        // A thread that ended by itself has already said so.
        let _ = self.to.send(c);
        self.dirty.set();
    }

    /// Tells the thread to end and hands it over (T2 waits for the device to close).
    pub fn stop(mut self) -> Option<JoinHandle<()>> {
        self.stop.set();
        self.thread.take()
    }
}

impl Drop for Panes {
    fn drop(&mut self) {
        self.stop.set();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// A cubic Bézier easing at time `x`, 0..=1. Pure.
fn ease([x1, y1, x2, y2]: [f32; 4], x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    let at = |a: f32, b: f32, t: f32| {
        let u = 1.0 - t;
        3.0 * u * u * t * a + 3.0 * u * t * t * b + t * t * t
    };
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..18 {
        let mid = (lo + hi) * 0.5;
        if at(x1, x2, mid) < x {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    at(y1, y2, (lo + hi) * 0.5)
}

/// The lens's strength `t` seconds after its pane appeared: it swells past its shape and
/// settles. Pure.
fn swell(t: f32) -> f32 {
    if t >= SWELL_S {
        return 1.0;
    }
    1.0 - (-6.5 * t).exp() * (10.0 * t).cos()
}

fn contains(a: Box4, b: Box4) -> bool {
    a[0] <= b[0] && a[1] <= b[1] && a[2] >= b[2] && a[3] >= b[3]
}

/// What the panes can show of a scene `size` px large: around all of them. Pure.
fn around(panes: impl Iterator<Item = Box4>, size: (u32, u32)) -> Box4 {
    let all = panes.fold([i32::MAX, i32::MAX, i32::MIN, i32::MIN], |a, b| {
        [
            a[0].min(b[0]),
            a[1].min(b[1]),
            a[2].max(b[2]),
            a[3].max(b[3]),
        ]
    });
    if all[0] >= all[2] {
        return [0; 4];
    }
    let edge = |v: i32, max: u32| v.clamp(0, max as i32);
    [
        edge(all[0].saturating_sub(REACH), size.0),
        edge(all[1].saturating_sub(REACH), size.1),
        edge(all[2].saturating_add(REACH), size.0),
        edge(all[3].saturating_add(REACH), size.1),
    ]
}

/// A pane with its swap chain.
struct Live {
    pane: Pane,
    chain: IDXGISwapChain1,
    size: (u32, u32),
    /// The chain has not been handed to T0 yet.
    fresh: bool,
    from: (f32, f32),
    moved: Option<Instant>,
    born: Option<Instant>,
    glow: f32,
    dirty: bool,
}

impl Live {
    fn new(core: &Core, pane: Pane, now: Instant) -> Result<Self> {
        let size = px_size(&pane.look);
        Ok(Self {
            chain: core.chain(size)?,
            size,
            fresh: true,
            from: (pane.at.0 as f32, pane.at.1 as f32),
            moved: None,
            born: pane.animate.then_some(now),
            glow: 0.0,
            dirty: true,
            pane,
        })
    }

    /// Where the widget is right now, layer px.
    fn at(&self, now: Instant) -> (f32, f32) {
        let to = (self.pane.at.0 as f32, self.pane.at.1 as f32);
        let Some(t) = self.moved else {
            return to;
        };
        let k = ease(
            GLIDE_CURVE,
            now.duration_since(t).as_secs_f32() * 1000.0 / GLIDE_MS,
        );
        (
            self.from.0 + (to.0 - self.from.0) * k,
            self.from.1 + (to.1 - self.from.1) * k,
        )
    }

    fn near(&self, light: Option<(f32, f32)>) -> Option<(f32, f32)> {
        let (x, y) = (self.pane.at.0 as f32, self.pane.at.1 as f32);
        light.filter(|p| {
            p.0 > x - LIGHT_REACH
                && p.1 > y - LIGHT_REACH
                && p.0 < x + self.size.0 as f32 + LIGHT_REACH
                && p.1 < y + self.size.1 as f32 + LIGHT_REACH
        })
    }

    /// The pane is on its way somewhere, or its light is.
    fn moves(&self, light: Option<(f32, f32)>) -> bool {
        let (x, y) = (self.pane.at.0 as f32, self.pane.at.1 as f32);
        let lit = match self.near(light) {
            Some(p) => self.glow != 1.0 || self.pane.look.pointer != [p.0 - x, p.1 - y],
            None => self.glow != 0.0,
        };
        lit || self.moved.is_some() || self.born.is_some()
    }

    fn take(&mut self, core: &Core, pane: Pane, now: Instant) -> Result<()> {
        if pane == self.pane {
            return Ok(());
        }
        if pane.at != self.pane.at {
            self.from = self.at(now);
            self.moved = pane.animate.then_some(now);
        }
        let size = px_size(&pane.look);
        if size != self.size {
            self.chain = core.chain(size)?;
            self.size = size;
            self.fresh = true;
        }
        self.pane = pane;
        self.dirty = true;
        Ok(())
    }

    /// The box the widget covers now and, while it glides, will cover.
    fn covers(&self) -> Box4 {
        let (w, h) = (self.size.0 as i32, self.size.1 as i32);
        let (x, y) = self.pane.at;
        let (fx, fy) = match self.moved {
            Some(_) => (self.from.0 as i32, self.from.1 as i32),
            None => (x, y),
        };
        [x.min(fx), y.min(fy), x.max(fx) + w, y.max(fy) + h]
    }

    /// The part of the captured picture it shows, that picture's px.
    fn reads(&self, scene: &Scene) -> Box4 {
        let b = around(std::iter::once(self.covers()), scene.size);
        let (x, y) = scene.at;
        [b[0] + x, b[1] + y, b[2] + x, b[3] + y]
    }

    /// Steps the pointer's light; true while something still moves.
    fn step(&mut self, now: Instant, light: Option<(f32, f32)>, rate: f32) -> bool {
        let since = |t: Instant| now.duration_since(t).as_secs_f32();
        if self.moved.is_some_and(|t| since(t) * 1000.0 >= GLIDE_MS) {
            self.moved = None;
            self.dirty = true;
        }
        if self.born.is_some_and(|t| since(t) >= SWELL_S) {
            self.born = None;
            self.dirty = true;
        }
        let (x, y) = (self.pane.at.0 as f32, self.pane.at.1 as f32);
        let near = self.near(light);
        if let Some(p) = near {
            let p = [p.0 - x, p.1 - y];
            self.dirty |= p != self.pane.look.pointer;
            self.pane.look.pointer = p;
        }
        let want = if near.is_some() { 1.0 } else { 0.0 };
        let easing = (want - self.glow).abs() > 0.004;
        if easing {
            self.glow += (want - self.glow) * rate;
        } else if self.glow != want {
            self.glow = want;
            self.dirty = true;
        }
        easing || self.moved.is_some() || self.born.is_some()
    }
}

/// A widget's lens: a thicker drop than the island's, so the wallpaper visibly bends. The
/// bezel's width and the strength, px. Pure.
fn optics(l: &Look) -> (f32, f32) {
    let bezel = (l.w.min(l.h) * 0.40).min(42.0 * l.scale);
    (bezel, bezel * 1.9)
}

fn px_size(l: &Look) -> (u32, u32) {
    let px = |v: f32| (v.round().max(1.0)) as u32;
    (px(l.w), px(l.h))
}

/// The part of the layer kept, on a coarse grid so that a dragged widget rarely needs a new
/// one. Pure.
fn grid(need: Box4, size: (u32, u32)) -> Box4 {
    const G: i32 = 256;
    let up = |v: i32| (v.div_euclid(G) + i32::from(v.rem_euclid(G) > 0)) * G;
    [
        need[0].div_euclid(G) * G,
        need[1].div_euclid(G) * G,
        up(need[2]).min(size.0 as i32),
        up(need[3]).min(size.1 as i32),
    ]
}

fn area(b: Box4) -> i64 {
    i64::from(b[2] - b[0]) * i64::from(b[3] - b[1])
}

/// The desktop as the panes see it: only the part of the layer they are on.
struct Desk {
    /// Layer px.
    part: Box4,
    now: Layer,
    /// Only when the capture may show the panes: the picture to compare with, and where the
    /// comparison draws.
    spare: Option<(Layer, Layer, ID3D11Query)>,
    frost: Frost,
}

impl Desk {
    fn new(core: &Core, part: Box4, mirror: bool) -> Result<Self> {
        let d = &core.device;
        let size = (
            (part[2] - part[0]).max(1) as u32,
            (part[3] - part[1]).max(1) as u32,
        );
        Ok(Self {
            part,
            now: layer(d, size, BGRA)?,
            spare: if mirror {
                Some((
                    layer(d, size, BGRA)?,
                    layer(d, size, DXGI_FORMAT_R8_UNORM)?,
                    core.query()?,
                ))
            } else {
                None
            },
            frost: Frost::new(core, size)?,
        })
    }

    /// Whether it serves panes that read `need`, without keeping far too much. Pure.
    fn fits(&self, need: Box4, size: (u32, u32)) -> bool {
        contains(self.part, need) && area(self.part) <= 3 * area(grid(need, size))
    }

    /// A box on the layer in this desktop's own px.
    fn own(&self, b: Box4) -> Box4 {
        let (x, y) = (self.part[0], self.part[1]);
        [b[0] - x, b[1] - y, b[2] - x, b[3] - y]
    }

    /// Copies this part out of a picture whose layer starts at `at`. Where the capture may show
    /// the panes, `hits` (layer px) keeps only what really changed: their own presents are
    /// reported as changes too. `first`: there is nothing to compare with. False when none of it
    /// is in the picture.
    fn take(
        &mut self,
        core: &Core,
        shot: &Shot,
        at: (i32, i32),
        hits: &mut [(Box4, bool)],
        first: bool,
    ) -> Result<bool> {
        let p = self.part;
        let from = [p[0] + at.0, p[1] + at.1, p[2] + at.0, p[3] + at.1];
        let to = self.spare.as_ref().map_or(&self.now, |s| &s.0);
        if !copy_part(core, shot, from, to)? {
            return Ok(false);
        }
        if !first {
            if let Some((spare, marks, differs)) = &self.spare {
                for (part, hit) in hits.iter_mut().filter(|h| h.1) {
                    *hit = core.differ([&self.now, spare], (marks, differs), self.own(*part))?;
                }
            }
        }
        if let Some((spare, ..)) = &mut self.spare {
            std::mem::swap(&mut self.now, spare);
        }
        Ok(true)
    }
}

/// When the chip's device may go, and when it has to come back.
struct Rest {
    /// Last time something moved.
    active: Instant,
    /// Resting since.
    since: Option<Instant>,
    /// Times it was needed again soon.
    again: u32,
    /// Changes of the desktop while resting, and since when they are counted.
    changes: (u32, Instant),
}

impl Rest {
    fn new(now: Instant) -> Self {
        Self {
            active: now,
            since: None,
            again: 0,
            changes: (0, now),
        }
    }

    /// How long until the chip may go.
    fn left(&self, now: Instant, lit: bool) -> Duration {
        let hold = HOLD * (1 << self.again.min(MAX_DOUBLED));
        let hold = if lit { hold.max(HOLD_LIT) } else { hold };
        (self.active + hold).saturating_duration_since(now)
    }

    fn begin(&mut self, now: Instant) {
        self.since = Some(now);
        self.changes = (0, now);
    }

    fn end(&mut self, now: Instant) {
        if let Some(t) = self.since.take() {
            let good = now.duration_since(t) >= GOOD_REST;
            self.again = if good { 0 } else { self.again + 1 };
        }
        self.active = now;
    }

    /// The desktop changed.
    fn changed(&mut self, now: Instant) {
        self.active = now;
        let (n, from) = &mut self.changes;
        if now.duration_since(*from) > BUSY_IN {
            (*n, *from) = (0, now);
        }
        *n += 1;
    }

    fn busy(&self) -> bool {
        self.changes.0 >= BUSY
    }
}

/// A device with its recording and the desktop taken from it.
struct Stage {
    kind: Kind,
    desk: Option<Desk>,
    /// The part of the layer the blur was made for.
    soft: Option<Box4>,
    /// The recording; at rest there is one only while a picture is made.
    tap: Option<Tap>,
    /// At rest: hears of every change.
    watch: Option<Watch>,
    pace: Pace,
    /// Last: it lets go of what the others leave bound.
    core: Lease,
}

impl Stage {
    fn new(kind: Kind, scene: &Scene) -> Result<Self> {
        let core = Core::lease(kind)?;
        let pace = Pace::new(&core.device, false);
        // The watch first: what changes while the picture is made is not missed.
        let watch = match kind {
            Kind::Chip => None,
            Kind::Still => Some(Watch::start(&core, &scene.item, REST_EVERY)?),
        };
        Ok(Self {
            kind,
            desk: None,
            soft: None,
            tap: Some(Tap::join(&core, &scene.item, pace.every())?),
            watch,
            pace,
            core,
        })
    }

    fn looked(&self) -> bool {
        self.tap.as_ref().is_some_and(Tap::looked)
    }

    fn waiting(&self) -> bool {
        self.tap.as_ref().is_some_and(Tap::waiting)
    }

    /// At rest: marks the panes behind which the desktop changed. True when there are any.
    fn heard(&mut self, scene: &Scene, live: &mut [Live]) -> bool {
        let Some(c) = self.watch.as_mut().and_then(Watch::changed) else {
            return false;
        };
        let mut any = false;
        for l in live {
            if c.touch(l.reads(scene)) {
                (l.dirty, any) = (true, true);
            }
        }
        any
    }

    /// Moves the panes over to a device of `kind`; what they had until now is to be kept until
    /// their new pictures are on the screen.
    fn change(&mut self, kind: Kind, scene: &Scene, live: &mut [Live]) -> Result<Leaving> {
        let new = Self::new(kind, scene)?;
        let chains = live
            .iter()
            .map(|l| new.core.chain(l.size))
            .collect::<Result<Vec<_>>>()?;
        let old = std::mem::replace(self, new);
        let chains = live
            .iter_mut()
            .zip(chains)
            .map(|(l, c)| {
                (l.fresh, l.dirty) = (true, true);
                std::mem::replace(&mut l.chain, c)
            })
            .collect();
        Ok(Leaving {
            _chains: chains,
            _core: old.core,
            since: Instant::now(),
        })
    }

    /// Takes the newest picture in. `look`: something on the desktop changed; otherwise a pane
    /// needs more of it, or none is kept.
    fn see(&mut self, scene: &Scene, live: &mut [Live], look: bool) -> Result<()> {
        let seen = match &mut self.tap {
            Some(t) if look => t.look(),
            Some(t) => t.latest().map(|s| (s, Changes::default())),
            None => None,
        };
        let Some((shot, changes)) = seen else {
            return Ok(());
        };
        if self.kind == Kind::Still {
            // The CPU's memory: only what is drawn now, and only while it is.
            let need = around(
                live.iter().filter(|l| l.dirty).map(Live::covers),
                scene.size,
            );
            if need[0] < need[2] {
                let mut d = Desk::new(&self.core, grid(need, scene.size), false)?;
                if d.take(&self.core, &shot, scene.at, &mut [], true)? {
                    self.desk = Some(d);
                }
            }
        } else {
            let need = around(live.iter().map(Live::covers), scene.size);
            let fits = self.desk.as_ref().is_some_and(|d| d.fits(need, scene.size));
            let mut hits: Vec<(Box4, bool)> = live
                .iter()
                .map(|l| {
                    let b = around(std::iter::once(l.covers()), scene.size);
                    (b, !fits || changes.touch(l.reads(scene)))
                })
                .collect();
            if !fits {
                // The old one goes first: the two are never in memory together.
                self.desk = None;
            }
            let mut d = match self.desk.take() {
                Some(d) => d,
                None => Desk::new(&self.core, grid(need, scene.size), scene.mirror)?,
            };
            if d.take(&self.core, &shot, scene.at, &mut hits, !fits)? {
                self.desk = Some(d);
                for (l, (_, hit)) in live.iter_mut().zip(hits) {
                    l.dirty |= hit;
                }
            }
        }
        self.soft = None;
        Ok(())
    }
}

/// What the panes were drawn with before, until T0 shows the new pictures.
struct Leaving {
    _chains: Vec<IDXGISwapChain1>,
    _core: Lease,
    since: Instant,
}

fn run(
    id: u32,
    scene: &Scene,
    panes: Vec<Pane>,
    from: &Receiver<Cmd>,
    dirty: &Event,
    stop: &Event,
) -> Result<()> {
    let gone = Arc::new(Event::new(true)?);
    let flag = Arc::clone(&gone);
    // The desktop's window goes with explorer (a WinRT thread: it only sets the event).
    let item = scene.item.item().clone();
    let token = item.Closed(&TypedEventHandler::new(move |_, _| {
        flag.set();
        Ok(())
    }))?;
    let r = show(id, scene, panes, from, [stop, &gone, dirty]);
    let _ = item.RemoveClosed(token);
    r
}

fn show(
    id: u32,
    scene: &Scene,
    panes: Vec<Pane>,
    from: &Receiver<Cmd>,
    [stop, gone, dirty]: [&Event; 3],
) -> Result<()> {
    let t0 = Instant::now();
    let mut stage = Stage::new(Kind::Chip, scene)?;
    let mut leaving: Option<Leaving> = None;
    let mut live = panes
        .into_iter()
        .map(|p| Live::new(&stage.core, p, t0))
        .collect::<Result<Vec<Live>>>()?;
    let mut light = None;
    let mut rest = Rest::new(t0);
    // Above other windows the glass looks at the whole monitor, which never keeps still.
    let mut may_rest = !scene.mirror;
    let (mut moving, mut told) = (false, false);
    let (mut frames, mut draws) = (0u32, 0u32);
    loop {
        let now = Instant::now();
        let lit = live.iter().any(|l| l.near(light).is_some());
        let timeout = if moving {
            Some(0)
        } else {
            let look = if stage.waiting() {
                Some(stage.pace.wait().unwrap_or_default())
            } else {
                stage.tap.as_ref().and_then(Tap::patience)
            };
            let going = (may_rest && stage.kind == Kind::Chip).then(|| rest.left(now, lit));
            let left = leaving
                .as_ref()
                .map(|l| (l.since + LEAVE).saturating_duration_since(now));
            let next = [look, going, left].into_iter().flatten().min();
            next.map(|d| {
                if d.is_zero() {
                    0
                } else {
                    d.as_millis() as u32 + 1
                }
            })
        };
        // The last ones are there only sometimes: a picture came, the desktop changed.
        let mut waits = [stop.raw(); 6];
        let mut n = 4;
        waits[1] = gone.raw();
        waits[2] = stage.core.lost.raw();
        waits[3] = dirty.raw();
        let tap = stage.tap.as_ref().map(|t| t.arrived.raw());
        let watch = stage.watch.as_ref().map(|w| w.rang.raw());
        for h in [tap, watch].into_iter().flatten() {
            waits[n] = h;
            n += 1;
        }
        match wait_any(&waits[..n], timeout) {
            WaitAny::Signaled(0) | WaitAny::Failed => break,
            WaitAny::Signaled(1) => return Err(E_ABORT.into()),
            WaitAny::Signaled(2) => return Err(DXGI_ERROR_DEVICE_REMOVED.into()),
            WaitAny::Signaled(3) => {
                let now = Instant::now();
                while let Ok(c) = from.try_recv() {
                    match c {
                        Cmd::Light(p) => light = p,
                        Cmd::Panes(list) => {
                            live.retain(|l| list.iter().any(|p| p.key == l.pane.key));
                            for p in list {
                                match live.iter_mut().find(|l| l.pane.key == p.key) {
                                    Some(l) => l.take(&stage.core, p, now)?,
                                    None => live.push(Live::new(&stage.core, p, now)?),
                                }
                            }
                        }
                    }
                }
            }
            WaitAny::Signaled(_) | WaitAny::Timeout => {}
        }
        let now = Instant::now();
        if leaving.as_ref().is_some_and(|l| now >= l.since + LEAVE) {
            leaving = None;
            super::free_unused_libraries();
        }
        let look = stage.waiting() && stage.pace.wait().is_none();
        let changed = match stage.kind {
            Kind::Chip => look && stage.looked(),
            Kind::Still => stage.heard(scene, &mut live),
        };
        if changed {
            rest.changed(now);
        }
        match stage.kind {
            Kind::Still if rest.busy() || live.iter().any(|l| l.moves(light)) => {
                rest.end(now);
                log!("panes: awake after {} s", now.duration_since(t0).as_secs());
                leaving = Some(stage.change(Kind::Chip, scene, &mut live)?);
                continue;
            }
            Kind::Chip
                if may_rest
                    && !moving
                    && leaving.is_none()
                    && stage.looked()
                    && rest.left(now, lit).is_zero()
                    && !live.iter().any(|l| l.moves(light)) =>
            {
                match stage.change(Kind::Still, scene, &mut live) {
                    Ok(l) => {
                        leaving = Some(l);
                        rest.begin(now);
                        log!(
                            "panes: at rest after {} s",
                            now.duration_since(t0).as_secs()
                        );
                    }
                    Err(e) => {
                        may_rest = false;
                        log!("panes: no rest {:?}", e.code());
                    }
                }
                continue;
            }
            _ => {}
        }
        let need = around(live.iter().map(Live::covers), scene.size);
        // The panes grew out of the part that is kept, or need far less of it; at rest nothing
        // is kept.
        let short = match (stage.kind, &stage.desk) {
            (Kind::Still, _) => live.iter().any(|l| l.dirty),
            (Kind::Chip, d) => !d.as_ref().is_some_and(|d| d.fits(need, scene.size)),
        };
        if short && stage.tap.is_none() {
            stage.tap = Some(Tap::join(&stage.core, &scene.item, stage.pace.every())?);
        }
        if look || (short && stage.looked()) {
            stage.see(scene, &mut live, look)?;
            if look {
                frames += 1;
                if stage.pace.looked(now) {
                    log!("panes: looks {}", stage.pace);
                    if let Some(t) = &stage.tap {
                        t.pace(stage.pace.every());
                    }
                }
            }
        }
        let Some(desk) = &mut stage.desk else {
            moving = false;
            continue;
        };
        let now = Instant::now();
        moving = false;
        for l in &mut live {
            if l.fresh && l.born.is_some() {
                // The device took a moment: the drop swells up when it can be seen.
                l.born = Some(now);
            }
            if l.step(now, light, stage.pace.glow(GLOW_RATE)) {
                l.dirty = true;
                moving = true;
            }
        }
        if let Some(last) = live.iter().rposition(|l| l.dirty) {
            rest.active = now;
            let need = around(
                live.iter()
                    .filter(|l| l.dirty || stage.kind == Kind::Chip)
                    .map(Live::covers),
                scene.size,
            );
            if !stage.soft.is_some_and(|s| contains(s, need)) {
                let sigma = live.first().map_or(1.0, |l| l.pane.look.sigma);
                let part = desk.own(need);
                desk.frost.make(&stage.core, &desk.now, part, sigma)?;
                stage.soft = Some(need);
            }
            for (i, l) in live.iter_mut().enumerate().filter(|(_, l)| l.dirty) {
                l.dirty = false;
                let k = l
                    .born
                    .map_or(1.0, |t| swell(now.duration_since(t).as_secs_f32()));
                let (bezel, strength) = optics(&l.pane.look);
                let at = l.at(now);
                // The last one waits for the display, which paces whatever is moving.
                stage.core.show(
                    (&l.chain, l.size),
                    [&desk.now, desk.frost.layer()],
                    &l.pane.look,
                    (at.0 - desk.part[0] as f32, at.1 - desk.part[1] as f32),
                    (l.glow, bezel, strength * k),
                    moving && i == last,
                )?;
                draws += 1;
                if std::mem::take(&mut l.fresh) {
                    let chain = Chain(l.chain.clone());
                    post_event(AppEvent::Panes(PanesEvent::Ready(id, l.pane.key, chain)));
                }
            }
            if !told {
                told = true;
                log!(
                    "panes: {} drawn after {} ms",
                    live.len(),
                    t0.elapsed().as_millis()
                );
            }
        }
        if stage.kind == Kind::Still {
            (stage.tap, stage.desk, stage.soft) = (None, None, None);
            stage.core.trim();
        }
    }
    log!(
        "panes: off after {} s, desktop frames {frames}, drawn {draws}",
        t0.elapsed().as_secs()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_glide_matches_its_curve() {
        assert!(ease(GLIDE_CURVE, 0.0).abs() < 1e-3);
        assert!((ease(GLIDE_CURVE, 1.0) - 1.0).abs() < 1e-3);
        let mut last = 0.0;
        for i in 1..=20 {
            let v = ease(GLIDE_CURVE, i as f32 / 20.0);
            assert!(v >= last, "never backwards");
            last = v;
        }
        // Fast out, slow in: most of the way after a third of the time.
        assert!(ease(GLIDE_CURVE, 0.35) > 0.7);
        // A straight line stays one.
        assert!((ease([0.33, 0.33, 0.67, 0.67], 0.4) - 0.4).abs() < 0.01);
    }

    #[test]
    fn a_new_pane_swells_and_settles() {
        assert!(swell(0.0).abs() < 1e-6);
        let top = (0..90).map(|i| swell(i as f32 / 100.0)).fold(0.0, f32::max);
        assert!(top > 1.05 && top < 1.3, "{top}");
        assert!(
            (swell(SWELL_S - 0.001) - 1.0).abs() < 0.01,
            "no jump at the end"
        );
        assert_eq!(swell(5.0), 1.0);
    }

    #[test]
    fn the_chip_goes_when_all_is_still_and_comes_back_for_motion() {
        let t = Instant::now();
        let at = |s: u64| t + Duration::from_secs(s);
        let mut r = Rest::new(t);
        assert_eq!(r.left(at(2), false), HOLD - Duration::from_secs(2));
        assert!(r.left(at(5), false).is_zero() && !r.left(at(5), true).is_zero());
        // Needed again soon: it stays longer each time, but not for ever longer.
        let mut now = 5;
        for i in 0..20 {
            r.begin(at(now));
            r.end(at(now + 10));
            now += 10;
            let hold = r.left(at(now), false).as_secs();
            assert_eq!(hold, 5 << (i + 1).min(MAX_DOUBLED));
        }
        // A long rest was worth it.
        r.begin(at(now));
        r.end(at(now) + GOOD_REST);
        assert_eq!(r.left(at(now) + GOOD_REST, false), HOLD);
    }

    #[test]
    fn a_change_now_and_then_is_no_animation() {
        let t = Instant::now();
        let mut r = Rest::new(t);
        r.begin(t);
        for i in 0..20 {
            r.changed(t + Duration::from_secs(i * 4));
            assert!(!r.busy(), "now and then");
        }
        // A clock with seconds.
        let t = t + Duration::from_secs(100);
        for i in 0..u64::from(BUSY) {
            assert!(!r.busy());
            r.changed(t + Duration::from_secs(i));
        }
        assert!(r.busy());
        r.begin(t);
        assert!(!r.busy());
    }

    #[test]
    fn only_the_desktop_around_the_panes_is_blurred() {
        let b = around(
            [[300, 300, 500, 500], [900, 40, 1000, 140]].into_iter(),
            (1920, 1040),
        );
        assert_eq!(b, [204, 0, 1096, 596]);
        assert!(contains(b, [204, 0, 1096, 596]) && !contains(b, [203, 0, 300, 300]));
        assert_eq!(around(std::iter::empty(), (1920, 1040)), [0; 4]);
        // Kept on a grid, inside the layer.
        assert_eq!(grid(b, (1920, 1040)), [0, 0, 1280, 768]);
        assert_eq!(
            grid([1700, 900, 1920, 1040], (1920, 1040)),
            [1536, 768, 1920, 1040]
        );
    }
}
