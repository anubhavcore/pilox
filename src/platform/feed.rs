//! One recording of the screen for every lens that looks at it (`platform/lens.rs`,
//! `platform/panes.rs`). The island, the dock and the Settings window used to record the same
//! monitor each for itself: three sets of full-size buffers and three times DWM's work.
//!
//! A `Feed` lives while a lens taps it. The lenses' threads drain it between them (there is no
//! thread of its own); the newest picture is kept, so a lens that moved can look again at once
//! although nothing changed on the screen.

use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

use windows::core::{Interface, Result};
use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Graphics::Capture::{
    Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::E_NOTIMPL;
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::Win32::System::WinRT::Direct3D11::IDirect3DDxgiInterfaceAccess;

use super::lens::Lease;
use super::mirror::CaptureItem;
use super::wgc::{configure_session, rt_device};
use super::Event;
use crate::log;

/// `[left, top, right, bottom]`, px.
pub(super) type Box4 = [i32; 4];

/// The newest picture stays with the feed, the other buffer takes the next one.
const BUFFERS: i32 = 2;
/// Changed parts remembered between two looks of a lens; more count as "everything".
const MAX_PARTS: usize = 48;
/// A lens that joins waits this long for a picture taken after it joined: the last one may
/// still show the lens's own window. On a still screen it then takes what there is.
const JOIN_WAIT: Duration = Duration::from_millis(80);

/// Windows now and then leaves out the picture a recording begins with (1 of 57 starts right after
/// a full-screen window closed), and a still screen sends no other. After this long without one
/// it is started again, each time after twice as long, `TRIES` times: with the display off none
/// comes at all.
const FIRST_WAIT: Duration = Duration::from_millis(250);
const TRIES: u32 = 4;

/// How long to wait before a recording without a picture is started again. Pure.
fn first_wait(tries: u32, since: Duration) -> Option<Duration> {
    (tries < TRIES).then(|| (FIRST_WAIT * (1 << tries)).saturating_sub(since))
}

pub(super) fn meets(a: Box4, b: Box4) -> bool {
    a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
}

/// What changed on the screen since a lens last looked.
#[derive(Debug, Default)]
pub(super) struct Changes {
    all: bool,
    parts: Vec<Box4>,
}

impl Changes {
    fn everything() -> Self {
        Self {
            all: true,
            parts: Vec::new(),
        }
    }

    /// None: the build does not say what changed.
    fn add(&mut self, parts: Option<&[Box4]>) {
        match parts {
            _ if self.all => {}
            Some(p) if self.parts.len() + p.len() <= MAX_PARTS => self.parts.extend_from_slice(p),
            _ => *self = Self::everything(),
        }
    }

    pub(super) fn touch(&self, area: Box4) -> bool {
        self.all || self.parts.iter().any(|p| meets(*p, area))
    }
}

/// A picture of the screen, given back to the recording when the last lens is done with it.
pub(super) struct Shot(Direct3D11CaptureFrame);

impl Shot {
    pub(super) fn texture(&self) -> Result<ID3D11Texture2D> {
        let access: IDirect3DDxgiInterfaceAccess = self.0.Surface()?.cast()?;
        // SAFETY: the surface is a live D3D11 texture owned by the frame while it is open.
        unsafe { access.GetInterface() }
    }
}

impl Drop for Shot {
    fn drop(&mut self) {
        let _ = self.0.Close();
    }
}

fn parts_of(f: &Direct3D11CaptureFrame) -> Option<Vec<Box4>> {
    let r = f.DirtyRegions().ok()?;
    let n = r.Size().ok()?;
    if n == 0 {
        return None;
    }
    (0..n.min(MAX_PARTS as u32 + 1))
        .map(|i| {
            let r = r.GetAt(i).ok()?;
            Some([r.X, r.Y, r.X + r.Width, r.Y + r.Height])
        })
        .collect()
}

struct Seat {
    id: u32,
    /// A picture came since the last look, and what changed meanwhile.
    fresh: bool,
    changes: Changes,
    /// How often this lens looks.
    every: Duration,
}

struct State {
    latest: Option<Arc<Shot>>,
    seats: Vec<Seat>,
    next: u32,
    /// None: a new one was refused.
    rec: Option<Recording>,
    /// When it was started, and how often again because no picture came.
    begun: (Instant, u32),
}

impl State {
    /// Time left for the first picture; None: there is one, or it is no longer waited for.
    fn first(&self) -> Option<Duration> {
        let (at, tries) = self.begun;
        self.latest
            .is_none()
            .then(|| first_wait(tries, at.elapsed()))
            .flatten()
    }
}

/// The events of the lenses that tap the feed.
type Bells = Arc<Mutex<Vec<(u32, Arc<Event>)>>>;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A running capture session. Drop ends it.
struct Recording {
    session: GraphicsCaptureSession,
    pool: Direct3D11CaptureFramePool,
    token: i64,
    /// The whole picture's size, whatever its buffers hold.
    size: SizeInt32,
    /// How often it records.
    every: Duration,
}

impl Recording {
    /// `buffers`: the size of what is kept of each picture, from its left top.
    fn start(
        device: &ID3D11Device,
        item: &CaptureItem,
        (size, buffers): (SizeInt32, SizeInt32),
        every: Duration,
        bells: &Bells,
    ) -> Result<Self> {
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &rt_device(device)?,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            BUFFERS,
            buffers,
        )?;
        let ring = Arc::clone(bells);
        // The handler runs on a capture thread: it only sets events (docs/RULES.md §3).
        let token = pool.FrameArrived(&TypedEventHandler::new(move |_, _| {
            lock(&ring).iter().for_each(|(_, e)| e.set());
            Ok(())
        }))?;
        let session = match pool.CreateCaptureSession(item.item()) {
            Ok(s) => s,
            Err(e) => {
                let _ = pool.RemoveFrameArrived(token);
                let _ = pool.Close();
                return Err(e);
            }
        };
        let mut me = Self {
            session,
            pool,
            token,
            size,
            every: Duration::MAX,
        };
        // Windows 10 draws a yellow frame around whatever is recorded. The glass is there all
        // the time, and so would the frame be.
        if !configure_session(&me.session, false) {
            super::lens::refuse();
            return Err(E_NOTIMPL.into());
        }
        // Before the start: set again right after it, the first picture could stay away until
        // something moved.
        me.pace(every);
        me.session.StartCapture()?;
        Ok(me)
    }

    fn pace(&mut self, every: Duration) {
        if self.every == every {
            return;
        }
        self.every = every;
        // Windows 11 24H2 and later; older builds deliver every change, and the lenses keep
        // their own pace over them.
        let _ = self.session.SetMinUpdateInterval(TimeSpan {
            Duration: (every.as_nanos() / 100) as i64,
        });
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.RemoveFrameArrived(self.token);
        let _ = self.pool.Close();
    }
}

pub(super) struct Feed {
    state: Mutex<State>,
    bells: Bells,
    device: ID3D11Device,
    item: CaptureItem,
    /// Which item and device it records with.
    of: (usize, usize),
}

static FEEDS: Mutex<Vec<Weak<Feed>>> = Mutex::new(Vec::new());

impl Feed {
    fn start(
        core: &Lease,
        item: &CaptureItem,
        every: Duration,
        of: (usize, usize),
    ) -> Result<Self> {
        let device = core.device.clone();
        let bells = Bells::default();
        let rec = Recording::start(&device, item, (item.size(), item.size()), every, &bells)?;
        Ok(Self {
            state: Mutex::new(State {
                latest: None,
                seats: Vec::new(),
                next: 0,
                rec: Some(rec),
                begun: (Instant::now(), 0),
            }),
            bells,
            device,
            item: item.clone(),
            of,
        })
    }

    /// Records as often as the lens that looks most often.
    fn pace(s: &mut State) {
        let every = s.seats.iter().map(|x| x.every).min();
        let (Some(every), Some(rec)) = (every, &mut s.rec) else {
            return;
        };
        rec.pace(every);
    }

    /// Takes in what the recording has: whichever lens woke first does it for all.
    fn drain(&self, s: &mut State) {
        while let Some(f) = s.rec.as_ref().and_then(|r| r.pool.TryGetNextFrame().ok()) {
            let now = f.ContentSize().unwrap_or_default();
            let was = s.rec.as_ref().map_or(now, |r| r.size);
            if now != was && now.Width > 0 && now.Height > 0 {
                // The resolution changed or the monitor was turned. A new recording, not new
                // buffers for this one: it begins with a picture even when nothing moves.
                let _ = f.Close();
                self.renew(s, now);
                continue;
            }
            let parts = parts_of(&f);
            for seat in &mut s.seats {
                seat.fresh = true;
                seat.changes.add(parts.as_deref());
            }
            s.latest = Some(Arc::new(Shot(f)));
        }
        if s.first().is_some_and(|d| d.is_zero()) {
            let tries = s.begun.1 + 1;
            log!("feed: no first picture, started again");
            self.renew(s, self.item.size());
            s.begun.1 = tries;
        }
    }

    /// Records anew, a picture `size` px large.
    fn renew(&self, s: &mut State, size: SizeInt32) {
        s.latest = None;
        s.rec = None;
        let every = s.seats.iter().map(|x| x.every).min().unwrap_or_default();
        match Recording::start(&self.device, &self.item, (size, size), every, &self.bells) {
            Ok(r) => s.rec = Some(r),
            Err(e) => log!("feed: not restarted {:?}", e.code()),
        }
        s.begun = (Instant::now(), 0);
        for seat in &mut s.seats {
            seat.fresh = false;
            seat.changes = Changes::everything();
        }
    }
}

/// A recording that keeps one pixel: Windows still says what changes anywhere in the picture.
/// For glass at rest, which would otherwise hold a full picture (33 MB of a 4K desktop) only to
/// hear of the next change.
pub(super) struct Watch {
    rec: Recording,
    /// Every recording begins with a picture; that one is no change. It may stay away
    /// (`FIRST_WAIT`): what comes later than that is one.
    began: bool,
    since: Instant,
    /// Set when something changed.
    pub(super) rang: Arc<Event>,
}

impl Watch {
    pub(super) fn start(core: &Lease, item: &CaptureItem, every: Duration) -> Result<Self> {
        let rang = Arc::new(Event::new(false)?);
        let bells = Bells::default();
        lock(&bells).push((0, Arc::clone(&rang)));
        let one = SizeInt32 {
            Width: 1,
            Height: 1,
        };
        let rec = Recording::start(&core.device, item, (item.size(), one), every, &bells)?;
        Ok(Self {
            rec,
            began: false,
            since: Instant::now(),
            rang,
        })
    }

    /// What changed since the last call; None: nothing.
    pub(super) fn changed(&mut self) -> Option<Changes> {
        let mut c: Option<Changes> = None;
        while let Ok(f) = self.rec.pool.TryGetNextFrame() {
            let size = f.ContentSize().unwrap_or(self.rec.size);
            let parts = parts_of(&f);
            let _ = f.Close();
            if size != self.rec.size {
                self.rec.size = size;
                c = Some(Changes::everything());
            } else if self.began || self.since.elapsed() > FIRST_WAIT {
                c.get_or_insert_default().add(parts.as_deref());
            }
            self.began = true;
        }
        c
    }
}

/// A lens's place at a feed.
pub(super) struct Tap {
    feed: Arc<Feed>,
    id: u32,
    joined: Instant,
    looked: bool,
    /// Set when a picture came.
    pub(super) arrived: Arc<Event>,
}

impl Tap {
    /// Joins the recording of `item` on this device, or starts it.
    pub(super) fn join(core: &Lease, item: &CaptureItem, every: Duration) -> Result<Self> {
        let of = (
            Interface::as_raw(item.item()) as usize,
            Interface::as_raw(&core.device) as usize,
        );
        let arrived = Arc::new(Event::new(false)?);
        let mut feeds = lock(&FEEDS);
        feeds.retain(|f| f.strong_count() > 0);
        let running = feeds.iter().filter_map(Weak::upgrade).find(|f| f.of == of);
        let feed = match running {
            Some(f) => f,
            None => {
                let f = Arc::new(Feed::start(core, item, every, of)?);
                feeds.push(Arc::downgrade(&f));
                f
            }
        };
        let id = {
            let mut s = lock(&feed.state);
            let id = s.next;
            s.next = id.wrapping_add(1);
            s.seats.push(Seat {
                id,
                fresh: false,
                changes: Changes::everything(),
                every,
            });
            Feed::pace(&mut s);
            id
        };
        // A picture that came before this is still in the pool: `waiting` finds it.
        lock(&feed.bells).push((id, Arc::clone(&arrived)));
        Ok(Self {
            feed,
            id,
            joined: Instant::now(),
            looked: false,
            arrived,
        })
    }

    /// This lens has seen a picture.
    pub(super) fn looked(&self) -> bool {
        self.looked
    }

    /// How long to wait at most before looking anyway (None: until `arrived`).
    pub(super) fn patience(&self) -> Option<Duration> {
        if self.looked {
            return None;
        }
        let s = lock(&self.feed.state);
        let least = Duration::from_millis(4);
        if s.latest.is_none() {
            return s.first().map(|d| d.max(least));
        }
        Some(JOIN_WAIT.saturating_sub(self.joined.elapsed()).max(least))
    }

    /// Whether there is something new for this lens.
    pub(super) fn waiting(&self) -> bool {
        let mut s = lock(&self.feed.state);
        self.feed.drain(&mut s);
        let late = !self.looked && self.joined.elapsed() >= JOIN_WAIT;
        s.latest.is_some() && s.seats.iter().any(|x| x.id == self.id && (x.fresh || late))
    }

    /// The newest picture and what changed since this lens's last look.
    pub(super) fn look(&mut self) -> Option<(Arc<Shot>, Changes)> {
        let mut s = lock(&self.feed.state);
        self.feed.drain(&mut s);
        let shot = s.latest.clone()?;
        let seat = s.seats.iter_mut().find(|x| x.id == self.id)?;
        seat.fresh = false;
        self.looked = true;
        Some((shot, std::mem::take(&mut seat.changes)))
    }

    /// The newest picture again, for a lens that moved.
    pub(super) fn latest(&self) -> Option<Arc<Shot>> {
        lock(&self.feed.state).latest.clone()
    }

    pub(super) fn pace(&self, every: Duration) {
        let mut s = lock(&self.feed.state);
        if let Some(x) = s.seats.iter_mut().find(|x| x.id == self.id) {
            x.every = every;
        }
        Feed::pace(&mut s);
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        lock(&self.feed.bells).retain(|b| b.0 != self.id);
        let mut s = lock(&self.feed.state);
        s.seats.retain(|s| s.id != self.id);
        Feed::pace(&mut s);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_first_picture_that_stays_away_is_asked_for_again_a_few_times() {
        let ms = Duration::from_millis;
        assert_eq!(first_wait(0, ms(100)), Some(ms(150)));
        assert_eq!(first_wait(0, ms(300)), Some(ms(0)));
        assert_eq!(first_wait(TRIES - 1, ms(0)), Some(FIRST_WAIT * 8));
        // The display is off: nobody polls for the rest of the night.
        assert_eq!(first_wait(TRIES, ms(0)), None);
    }

    #[test]
    fn changes_add_up_between_two_looks() {
        let mut c = Changes::default();
        assert!(!c.touch([0, 0, 1000, 1000]));
        c.add(Some(&[[10, 10, 20, 20]]));
        c.add(Some(&[[500, 500, 510, 510]]));
        assert!(c.touch([0, 0, 15, 15]) && c.touch([505, 505, 900, 900]));
        assert!(!c.touch([20, 20, 500, 500]), "edges do not overlap");
        // Too many parts, or a build that does not say: everything may have changed.
        c.add(Some(&[[0, 0, 1, 1]; MAX_PARTS]));
        assert!(c.touch([700, 700, 701, 701]));
        let mut c = Changes::default();
        c.add(None);
        assert!(c.touch([700, 700, 701, 701]));
    }
}
