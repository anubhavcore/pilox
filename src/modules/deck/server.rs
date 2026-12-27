//! The Deck's sockets and threads (ARCHITECTURE §9.4). Started and dropped on T2; nothing here
//! runs on T0. One request per connection (`Connection: close`), except the WebSocket, which
//! stays open for the trackpad and the remote. Logs carry counts and status codes only: never
//! the token, the PIN, a file name, a path or a command's target.
//!
//! The accept thread waits on two events (Step 9a): the listener's FD_ACCEPT and the stop
//! event, so it uses no CPU while idle and stops without a wake-up connection, even when the
//! adapter it was bound to has gone. Stopping shuts every open connection down before joining
//! its thread, so an idle phone WebSocket never holds the stop for its read timeout.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HANDLE;

use super::apps::{AppsCmd, AppsIndex, MacroRun};
use super::audio;
use super::http::{self, HttpError, Method, Pair, Patience, PinGate};
use super::mirror::{self, Control, Next, Pacer, PxRect, Quality, Touch};
use super::multipart::{self, Event, Multipart};
use super::pairing::{self, PairAnswer, PairAsk};
use super::proto::{self, Bye, ClientMsg, Tab};
use super::remote::{self, Guarded, Parsed, PowerGuard};
use super::system;
use super::trackpad::{self, Coalescer, Held, KeyCmd};
use super::transfer::TransferCmd;
use super::{DeckConfig, DeckEvent, SharedFile, MAX_SHARED};
use crate::event::{post_event, AppEvent};
use crate::log;
use crate::platform::loopback::{Loopback, MuteGuard};
use crate::platform::{self, net, Event as KEvent, WaitAny};
use crate::store::deck_key::{self, DeckKey};

/// Requests served at once (pages, art, icons, uploads, downloads); one more takes the place of
/// the oldest that has not shown the token, or gets 503. Sockets have their own slots, so an
/// open socket never starves a request. Six is a browser's own limit per host: the Remote
/// shell's page, manifest and icons load together.
pub const MAX_CONNS: usize = 6;
/// Open Pilox Remote sockets (Remote Phase 1); a fifth gets 503.
pub const MAX_REMOTE: usize = 4;
/// A Remote socket wakes at least this often; the phone pings every 20 s while its page is
/// visible, so this long without a message means it went away without closing.
const REMOTE_QUIET: Duration = Duration::from_secs(60);
/// Open trackpad WebSockets.
pub const MAX_WS: usize = 2;
/// Phones mirroring the screen at once (Step 9c); a second viewer gets 409.
pub const MAX_MIRROR: usize = 1;
/// Messages queued per Remote socket; a phone that falls this far behind is cut off (it
/// reconnects and gets a fresh state), so T0's publish never waits.
const SUB_QUEUE: usize = 8;
/// A request's head must arrive within this long, and so must a pairing body and every
/// `MOVE_BYTES` of an upload; a quiet WebSocket is pinged after it.
const READ_TIMEOUT: Duration = Duration::from_secs(15);
/// What has to arrive for a transfer to count as moving.
const MOVE_BYTES: usize = 64 * 1024;
/// The wait for a client that is still sending when it has its answer.
const LINGER: Duration = Duration::from_secs(2);
/// When the server stops, its sockets have this long in all to tell their phones and close.
const BYE_WAIT: Duration = Duration::from_millis(300);
/// How long a phone's Pull waits for T0 to read the clipboard (503 after).
const PULL_WAIT: Duration = Duration::from_millis(1500);
/// Pilox Remote, the phone app (Remote Phase 1): its page, manifest, service worker and
/// icons, embedded and served from memory (nothing is written to disk).
const ASSETS: [Asset; 5] = [
    Asset::new(
        "/",
        "text/html; charset=utf-8",
        include_bytes!("../../../assets/remote/index.html"),
    ),
    Asset::new(
        "/manifest.webmanifest",
        "application/manifest+json",
        include_bytes!("../../../assets/remote/manifest.webmanifest"),
    ),
    Asset::new(
        "/sw.js",
        "text/javascript; charset=utf-8",
        include_bytes!("../../../assets/remote/sw.js"),
    ),
    Asset::new(
        "/icon-192.png",
        "image/png",
        include_bytes!("../../../assets/remote/icon-192.png"),
    ),
    Asset::new(
        "/icon-512.png",
        "image/png",
        include_bytes!("../../../assets/remote/icon-512.png"),
    ),
];
/// The PIN page served at "/" (Step 9a): no token, nothing but the pairing form.
const PAIR_PAGE: &[u8] = include_bytes!("../../../assets/remote/pair.html");
/// Activity reaches T0 at most this often.
const ACTIVITY_MS: u64 = 30_000;
/// WebSocket messages larger than this are refused (frames are 5 bytes, commands a few dozen).
const MAX_WS_MESSAGE: usize = 4 * 1024;
/// A pairing body is six digits; more is refused.
const MAX_PAIR_BODY: u64 = 64;

/// One embedded Remote file: its path after the token, type, bytes and validator. The page
/// and manifest are revalidated on every load (`no-cache` + ETag, a 304 costs no body); the
/// ETag is a hash of the bytes made at compile time, so a new build is fetched at once.
struct Asset {
    path: &'static str,
    mime: &'static str,
    body: &'static [u8],
    hash: u64,
}

impl Asset {
    const fn new(path: &'static str, mime: &'static str, body: &'static [u8]) -> Asset {
        Asset {
            path,
            mime,
            body,
            hash: fnv1a(body),
        }
    }

    fn etag(&self) -> String {
        format!("\"{:016x}\"", self.hash)
    }
}

/// FNV-1a over `b`, usable in a constant. Pure.
const fn fnv1a(b: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut i = 0;
    while i < b.len() {
        h ^= b[i] as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
        i += 1;
    }
    h
}

/// Where a connection stands, which decides who gives way when every slot is taken.
/// It has shown neither the token nor the right PIN: anybody on the network can hold one.
const STAGE_NEW: u8 = 0;
/// A paired phone's request.
const STAGE_KNOWN: u8 = 1;
/// It became a WebSocket: it no longer counts against `MAX_CONNS`.
const STAGE_SOCKET: u8 = 2;
/// Cut off to make room; its thread is about to end.
const STAGE_OUT: u8 = 3;

struct Conn {
    /// A clone of the socket, to shut it down.
    sock: TcpStream,
    thread: JoinHandle<()>,
    stage: Arc<AtomicU8>,
}

impl Conn {
    fn stage(&self) -> u8 {
        self.stage.load(Ordering::SeqCst)
    }
}

/// The open connections, oldest first. At most 2 * MAX_CONNS (those cut off included) +
/// MAX_REMOTE + MAX_WS + MAX_MIRROR + audio::MAX_AUDIO entries.
type Conns = Arc<Mutex<Vec<Conn>>>;

/// The current artwork for `/<token>/art`: its generation and the encoded bytes.
pub type Art = Option<(u64, Arc<[u8]>)>;

/// One Pilox Remote socket, as T0 sees it: its queue, the event that wakes its thread, and the
/// tab it has open (`proto::NO_TAB` before its first `sub`; the connection thread stores it).
pub struct Sub {
    tx: mpsc::SyncSender<Arc<str>>,
    wake: Arc<KEvent>,
    tab: Arc<AtomicU8>,
}

impl Sub {
    /// Lets the socket go. Its thread is woken after this side of the queue is gone: woken
    /// before, it could find the queue only empty and sleep on, and its phone would not hear
    /// that it is no longer paired.
    fn end(self) {
        let wake = Arc::clone(&self.wake);
        drop(self);
        wake.set();
    }
}

/// A Remote socket's tab after its thread ended: T0 drops the listener.
const TAB_GONE: u8 = u8::MAX - 1;

impl Sub {
    fn on(&self, tab: Tab) -> bool {
        self.tab.load(Ordering::SeqCst) == tab as u8
    }
}

/// The token and PIN in force and the PIN check's state. T0 sends a replacement key through
/// `rx` (Regenerate), drained before every check; T0 never takes this lock.
struct Auth {
    key: DeckKey,
    gate: PinGate,
    rx: mpsc::Receiver<DeckKey>,
}

struct Shared {
    /// "address:port" of the listener: the only Host a request may name.
    host: String,
    /// This PC's name for the Remote's status pill (never logged).
    pc: String,
    cfg: DeckConfig,
    stop: AtomicBool,
    started: Instant,
    last_activity: AtomicU64,
    auth: Mutex<Auth>,
    /// Pairing is open until then, ms after `started` (T0 moves it on).
    pair_until: AtomicU64,
    /// A phone waits for the owner's answer: one at a time.
    pair_asking: AtomicUsize,
    /// The files offered to the phone; T0 sends replacements through `files_rx`, which the
    /// connection threads drain before reading the list (T0 never takes this lock).
    files: Mutex<(Vec<SharedFile>, mpsc::Receiver<Vec<SharedFile>>)>,
    /// The artwork, replaced through `art_rx` like the files (T0 never takes this lock).
    art: Mutex<(Art, mpsc::Receiver<Art>)>,
    /// What the Apps tab last showed (keys a command may name, the icons served), replaced
    /// through `apps_rx` like the artwork.
    apps: Mutex<(Arc<AppsIndex>, mpsc::Receiver<Arc<AppsIndex>>)>,
    /// Lock, Display off and Sleep need a second tap.
    power: Mutex<PowerGuard>,
    /// A new Remote socket hands T0 its queue here.
    sub_reg: mpsc::Sender<Sub>,
    remote_open: AtomicUsize,
    ws_open: AtomicUsize,
    /// Drop's stop event: sockets wait on it.
    stop_event: Arc<KEvent>,
    /// Settings › Remote "Allow screen mirroring" (T0 stores it; refused with 403 when off).
    allow_mirror: AtomicBool,
    /// The island's monitor (HMONITOR as isize), the one a phone mirrors (T0 stores it).
    mirror_monitor: AtomicIsize,
    mirror_open: AtomicUsize,
    /// Set by T0 (the island's Stop mirror, the setting turned off): the session ends at once.
    mirror_stop: KEvent,
    /// Every Stop T0 sends, counted: an audio session ends when it moves (`audio_loop` says
    /// why the event alone is not enough).
    mirror_stops: AtomicU64,
    audio_open: AtomicUsize,
}

pub struct Server {
    addr: SocketAddr,
    shared: Arc<Shared>,
    /// Signalled by Drop; the accept thread waits on it beside the listener's event.
    stop_event: Arc<KEvent>,
    accept: Option<JoinHandle<()>>,
    conns: Conns,
    files_tx: mpsc::Sender<Vec<SharedFile>>,
    art_tx: mpsc::Sender<Art>,
    apps_tx: mpsc::Sender<Arc<AppsIndex>>,
    key_tx: mpsc::Sender<DeckKey>,
    /// New Remote sockets, then the open ones (at most MAX_REMOTE: the server's slots). T0
    /// only.
    sub_rx: mpsc::Receiver<Sub>,
    subs: Vec<Sub>,
    /// T0's copy of the key in force (the QR code and the PIN shown).
    key: DeckKey,
    /// Network changes while it runs (the owner's start only).
    _watch: Option<net::AddressWatch>,
}

impl std::fmt::Debug for Server {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never the token.
        f.debug_struct("Server")
            .field("port", &self.addr.port())
            .finish_non_exhaustive()
    }
}

/// The saved port first: a phone's home-screen app keeps its address. Another program on it
/// (or a port Windows reserved since) must not keep the remote off, so that start takes a
/// port the OS picks; the QR code carries whichever was bound.
fn bind(addr: Ipv4Addr, port: u16) -> std::io::Result<TcpListener> {
    if port != 0 {
        match TcpListener::bind((addr, port)) {
            Ok(l) => return Ok(l),
            Err(e) => log!(
                "deck: saved port not available (os error {}), using another",
                e.raw_os_error().unwrap_or(0)
            ),
        }
    }
    TcpListener::bind((addr, 0))
}

fn on_address_change() {
    post_event(AppEvent::Deck(DeckEvent::NetChanged));
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    match m.lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    }
}

impl Server {
    /// Binds `cfg.addr` on `cfg.port` (or, when that fails, a port the OS picks) and starts
    /// the accept thread. T2 only.
    pub fn start(cfg: DeckConfig) -> std::io::Result<Server> {
        let listener = bind(cfg.addr, cfg.port)?;
        let addr = listener.local_addr()?;
        let to_io = |e: windows::core::Error| std::io::Error::from_raw_os_error(e.code().0);
        let accept_event = KEvent::new(false).map_err(to_io)?;
        let stop_event = Arc::new(KEvent::new(true).map_err(to_io)?);
        let mirror_stop = KEvent::new(true).map_err(to_io)?;
        net::signal_on_accept(&listener, &accept_event)?;
        let (files_tx, files_rx) = mpsc::channel();
        let (key_tx, key_rx) = mpsc::channel();
        let (art_tx, art_rx) = mpsc::channel();
        let (apps_tx, apps_rx) = mpsc::channel();
        let (sub_tx, sub_rx) = mpsc::channel();
        let mut files = cfg.shared.clone();
        files.truncate(MAX_SHARED);
        let key = cfg.key.clone();
        let (allow_mirror, monitor) = (cfg.allow_mirror, cfg.monitor);
        let watch = if cfg.watch {
            net::AddressWatch::new(on_address_change)
        } else {
            None
        };
        let shared = Arc::new(Shared {
            host: addr.to_string(),
            pc: net::computer_name(),
            auth: Mutex::new(Auth {
                key: key.clone(),
                gate: PinGate::default(),
                rx: key_rx,
            }),
            // Turning the remote on is asking to pair.
            pair_until: AtomicU64::new(pairing::OPEN_MS),
            pair_asking: AtomicUsize::new(0),
            cfg,
            stop: AtomicBool::new(false),
            started: Instant::now(),
            last_activity: AtomicU64::new(0),
            files: Mutex::new((files, files_rx)),
            art: Mutex::new((None, art_rx)),
            apps: Mutex::new((Arc::default(), apps_rx)),
            power: Mutex::new(PowerGuard::default()),
            sub_reg: sub_tx,
            remote_open: AtomicUsize::new(0),
            ws_open: AtomicUsize::new(0),
            stop_event: stop_event.clone(),
            allow_mirror: AtomicBool::new(allow_mirror),
            mirror_monitor: AtomicIsize::new(monitor),
            mirror_open: AtomicUsize::new(0),
            mirror_stop,
            mirror_stops: AtomicU64::new(0),
            audio_open: AtomicUsize::new(0),
        });
        let conns: Conns = Arc::default();
        let (s2, c2, e2) = (shared.clone(), conns.clone(), stop_event.clone());
        let accept = std::thread::Builder::new()
            .name("pilox-deck".into())
            .stack_size(64 * 1024)
            .spawn(move || accept_loop(&listener, &accept_event, &e2, &s2, &c2))?;
        log!("deck: listening port={}", addr.port());
        Ok(Server {
            addr,
            shared,
            stop_event,
            accept: Some(accept),
            conns,
            files_tx,
            art_tx,
            apps_tx,
            key_tx,
            sub_rx,
            subs: Vec::new(),
            key,
            _watch: watch,
        })
    }

    pub fn addr(&self) -> Ipv4Addr {
        match self.addr {
            SocketAddr::V4(a) => *a.ip(),
            SocketAddr::V6(_) => Ipv4Addr::UNSPECIFIED,
        }
    }

    pub fn port(&self) -> u16 {
        self.addr.port()
    }

    pub fn token(&self) -> &str {
        &self.key.token
    }

    pub fn key(&self) -> &DeckKey {
        &self.key
    }

    /// Replaces the offered files (T0: a channel send, no lock).
    pub fn set_shared(&self, files: Vec<SharedFile>) {
        let _ = self.files_tx.send(files);
    }

    /// A new token and PIN take effect with the next request (T0: a channel send, no lock):
    /// the old token answers 404 from then on.
    pub fn set_key(&mut self, key: DeckKey) {
        let _ = self.key_tx.send(key.clone());
        let unpaired = key.token != self.key.token;
        self.key = key;
        if unpaired {
            // New code: the owner is about to pair their phones again.
            self.open_pairing();
        }
        // Phones paired with the old token end now: a Remote socket is told `bye unpaired`. A
        // new PIN alone (after a pairing lockout) keeps them: their token still works.
        if unpaired {
            self.take_subs();
            for s in self.subs.drain(..) {
                s.end();
            }
        }
    }

    /// Opens pairing for `pairing::OPEN_MS` from now: the owner has the code in front of them
    /// (T0: an atomic store).
    pub fn open_pairing(&self) {
        let now = self.shared.started.elapsed().as_millis() as u64;
        self.shared
            .pair_until
            .store(now + pairing::OPEN_MS, Ordering::SeqCst);
    }

    /// Moves sockets that joined since the last call into `subs`, and drops the ones
    /// that ended (their thread marks them `TAB_GONE`), so a tab nobody has open costs nothing
    /// even when nothing was published to it since.
    fn take_subs(&mut self) {
        while let Ok(s) = self.sub_rx.try_recv() {
            self.subs.push(s);
        }
        self.subs
            .retain(|s| s.tab.load(Ordering::SeqCst) != TAB_GONE);
    }

    /// Whether a Remote socket has `tab` open (T0 builds that tab's state only then).
    pub fn has_tab(&mut self, tab: Tab) -> bool {
        self.take_subs();
        self.subs.iter().any(|s| s.on(tab))
    }

    /// Sends a Remote message to every socket with `tab` open without waiting: a full queue (a
    /// stalled phone) ends that socket instead. T0: channel sends and event sets only, no lock.
    pub fn publish_tab(&mut self, tab: Tab, msg: Arc<str>) {
        self.send_where(&msg, |s| s.on(tab));
    }

    /// Sends a Remote message to every Remote socket, whatever tab it has open (`offer`).
    pub fn publish_remote(&mut self, msg: Arc<str>) {
        self.send_where(&msg, |_| true);
    }

    fn send_where(&mut self, msg: &Arc<str>, to: impl Fn(&Sub) -> bool) {
        self.take_subs();
        let mut i = 0;
        while let Some(s) = self.subs.get(i) {
            if to(s) && s.tx.try_send(msg.clone()).is_err() {
                // Cut off for falling behind, not unpaired: its thread ends without a `bye`.
                s.tab.store(TAB_GONE, Ordering::SeqCst);
                self.subs.remove(i).end();
                continue;
            }
            if to(s) {
                s.wake.set();
            }
            i += 1;
        }
    }

    /// The artwork the phone fetches from `/<token>/art?v=<gen>` (T0: a channel send).
    pub fn set_art(&self, art: Art) {
        let _ = self.art_tx.send(art);
    }

    /// What the Apps tab shows now (T0: a channel send).
    pub fn set_apps(&self, index: Arc<AppsIndex>) {
        let _ = self.apps_tx.send(index);
    }

    /// "Allow screen mirroring" changed (T0: an atomic store); off ends a running mirror.
    pub fn set_mirror_allowed(&self, allow: bool) {
        self.shared.allow_mirror.store(allow, Ordering::SeqCst);
        if !allow {
            self.stop_mirror();
        }
    }

    /// The monitor the next mirror captures (the island's; T0: an atomic store).
    pub fn set_mirror_monitor(&self, monitor: isize) {
        self.shared.mirror_monitor.store(monitor, Ordering::SeqCst);
    }

    /// Ends a running mirror at once (T0: an event set; the phone may ask again).
    pub fn stop_mirror(&self) {
        self.shared.mirror_stops.fetch_add(1, Ordering::SeqCst);
        self.shared.mirror_stop.set();
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        self.stop_event.set();
        if let Some(t) = self.accept.take() {
            let _ = t.join();
        }
        let conns = std::mem::take(&mut *lock(&self.conns));
        let socket = |c: &&Conn| c.stage() == STAGE_SOCKET;
        for c in conns.iter().filter(|c| !socket(c)) {
            net::abort_connection(&c.sock);
        }
        // Cut off at once, a socket's thread may not have sent its `bye off` yet: the phone
        // would take it for a lost connection and keep trying.
        let until = Instant::now() + BYE_WAIT;
        for c in conns.iter().filter(socket) {
            let left = until.saturating_duration_since(Instant::now());
            let thread = HANDLE(c.thread.as_raw_handle());
            let _ = platform::wait_any(&[thread], Some(left.as_millis() as u32));
        }
        for c in &conns {
            net::abort_connection(&c.sock);
        }
        for c in conns {
            let _ = c.thread.join();
        }
        log!("deck: stopped");
    }
}

fn accept_loop(
    listener: &TcpListener,
    accept_event: &KEvent,
    stop_event: &KEvent,
    shared: &Arc<Shared>,
    conns: &Conns,
) {
    loop {
        match platform::wait_any(&[accept_event.raw(), stop_event.raw()], None) {
            WaitAny::Signaled(0) => {}
            _ => return,
        }
        if shared.stop.load(Ordering::SeqCst) {
            return;
        }
        // Every pending connection; WouldBlock re-arms FD_ACCEPT. Any other error (the
        // adapter went away) waits for the next event instead of spinning.
        while let Ok((s, _)) = listener.accept() {
            admit(s, shared, conns);
        }
    }
}

fn admit(mut s: TcpStream, shared: &Arc<Shared>, conns: &Conns) {
    if net::plain_blocking(&s).is_err() {
        return;
    }
    let mut list = lock(conns);
    // Finished connections leave the list (their threads are joined here).
    let mut i = 0;
    while i < list.len() {
        if list[i].thread.is_finished() {
            let _ = list.remove(i).thread.join();
        } else {
            i += 1;
        }
    }
    let busy = |c: &&Conn| matches!(c.stage(), STAGE_NEW | STAGE_KNOWN);
    if list.iter().filter(busy).count() >= MAX_CONNS && !make_room(&list) {
        let _ = s.write_all(response_head(503, "text/plain", 0, &[]).as_bytes());
        return;
    }
    let _ = s.set_nodelay(true);
    let Ok(sock) = s.try_clone() else { return };
    let sh = shared.clone();
    let stage = Arc::new(AtomicU8::new(STAGE_NEW));
    let st = stage.clone();
    let t = std::thread::Builder::new()
        .name("pilox-deck-c".into())
        .stack_size(128 * 1024)
        .spawn(move || serve(s, &sh, &st));
    if let Ok(thread) = t {
        list.push(Conn {
            sock,
            thread,
            stage,
        });
    }
}

/// Every slot is taken: the oldest connection without the token gives way, so that a stranger
/// on the Wi-Fi who holds connections open does not keep the owner's phone out. A phone's own
/// request shows the token within milliseconds. False: nobody can go, or too many still are.
fn make_room(list: &[Conn]) -> bool {
    if list.iter().filter(|c| c.stage() == STAGE_OUT).count() >= MAX_CONNS {
        return false;
    }
    let out = list.iter().find(|c| {
        c.stage
            .compare_exchange(STAGE_NEW, STAGE_OUT, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    });
    if let Some(c) = out {
        net::abort_connection(&c.sock);
    }
    out.is_some()
}

/// The connection showed the token (or the right PIN): it no longer gives way.
fn known(stage: &AtomicU8) {
    let _ = stage.compare_exchange(STAGE_NEW, STAGE_KNOWN, Ordering::SeqCst, Ordering::SeqCst);
}

/// One read within `p`. None: the client closed, the socket failed or the time is up.
fn read_in(s: &mut TcpStream, buf: &mut [u8], p: &mut Patience) -> Option<usize> {
    s.set_read_timeout(Some(p.left(Instant::now())?)).ok()?;
    let n = s.read(buf).ok().filter(|&n| n > 0)?;
    p.note(n, Instant::now());
    Some(n)
}

/// The key in force, after any replacement T0 sent.
fn current_key(a: &mut Auth) -> &DeckKey {
    while let Ok(k) = a.rx.try_recv() {
        // Regenerate (a new token) reopens pairing; the PIN T0 hands back after a lockout
        // (same token) must not.
        if k.token != a.key.token {
            a.gate = PinGate::default();
        }
        a.key = k;
    }
    &a.key
}

/// A fresh PIN in force, saved, and shown by T0; the token stays.
fn replace_pin(shared: &Shared, a: &mut Auth) {
    let Some(pin) = deck_key::fresh_pin() else {
        return;
    };
    a.key.pin = pin;
    if let Some(dir) = &shared.cfg.key_dir {
        if let Err(e) = deck_key::save(dir, &a.key) {
            log!("deck: key not saved: {}", e.kind());
        }
    }
    post_event(AppEvent::Deck(DeckEvent::Key(a.key.clone())));
}

/// Asks the owner about a phone with the right PIN and waits on this phone's own thread; the
/// server's stop ends the wait. A second phone meanwhile is told to come back.
fn ask_owner(shared: &Shared, phone: &'static str) -> PairAnswer {
    let Some(_slot) = Slot::take(&shared.pair_asking, 1) else {
        return PairAnswer::Later;
    };
    let Some(ask) = PairAsk::new(phone).map(Arc::new) else {
        return PairAnswer::Later;
    };
    (shared.cfg.ask)(ask.clone());
    let _ = platform::wait_any(
        &[ask.done().raw(), shared.stop_event.raw()],
        Some(pairing::WAIT_MS),
    );
    ask.answered().unwrap_or_else(|| {
        post_event(AppEvent::Deck(DeckEvent::PairOver(ask)));
        PairAnswer::Later
    })
}

/// POST /pair: 403 while pairing is closed; then the PIN gate, whose fifth wrong PIN locks it for
/// a minute and replaces the PIN; then the owner's answer, 409 when it is not yes.
fn pair(
    s: &mut TcpStream,
    shared: &Shared,
    head: &http::Head<'_>,
    first: &[u8],
    stage: &AtomicU8,
) -> (u16, bool) {
    let body = match read_body(s, head, first, MAX_PAIR_BODY) {
        Ok(b) => b,
        Err(status) => return (status, false),
    };
    let now = shared.started.elapsed().as_millis() as u64;
    if now >= shared.pair_until.load(Ordering::SeqCst) {
        return (403, false);
    }
    let result = {
        let mut a = lock(&shared.auth);
        let pin = current_key(&mut a).pin.clone();
        let r = a.gate.check(&body, pin.as_bytes(), now);
        if r == (Pair::Locked { rotate: true }) {
            log!("deck: pairing locked, new PIN");
            replace_pin(shared, &mut a);
        }
        r
    };
    if result != Pair::Ok {
        return (result.status(), false);
    }
    known(stage);
    let answer = ask_owner(shared, pairing::phone_name(head.header("user-agent")));
    log!("deck: pairing answered {answer:?}");
    let token = {
        let mut a = lock(&shared.auth);
        let token = current_key(&mut a).token.clone();
        if answer == PairAnswer::Deny {
            replace_pin(shared, &mut a);
        }
        token
    };
    if answer != PairAnswer::Allow {
        return (409, false);
    }
    // Only a phone that belongs here keeps "Turn off when idle" from its work.
    activity(shared);
    let body = format!("{{\"url\":\"/{token}/\"}}");
    let h = response_head(200, "application/json", body.len() as u64, &[]);
    let _ = s.write_all(h.as_bytes());
    let _ = s.write_all(body.as_bytes());
    (200, true)
}

/// A small request body (at most `max` bytes, Content-Length required).
fn read_body(
    s: &mut TcpStream,
    head: &http::Head<'_>,
    first: &[u8],
    max: u64,
) -> Result<Vec<u8>, u16> {
    let len = head.content_length().ok_or(411u16)?;
    if len > max {
        return Err(413);
    }
    let mut body = first[..first.len().min(len as usize)].to_vec();
    let mut patience = Patience::whole(READ_TIMEOUT, Instant::now());
    while (body.len() as u64) < len {
        let mut b = [0u8; 64];
        let want = (len as usize - body.len()).min(b.len());
        let n = read_in(s, &mut b[..want], &mut patience).ok_or(400u16)?;
        body.extend_from_slice(&b[..n]);
    }
    Ok(body)
}

/// Takes one of `cap` slots; the guard gives it back.
struct Slot<'a>(&'a AtomicUsize);

impl<'a> Slot<'a> {
    fn take(n: &'a AtomicUsize, cap: usize) -> Option<Self> {
        n.try_update(Ordering::SeqCst, Ordering::SeqCst, |v| {
            (v < cap).then_some(v + 1)
        })
        .ok()
        .map(|_| Slot(n))
    }
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// A shared action from a Remote `cmd`: 200 when it was handed to the app, 202 for a power
/// action's first tap (the guard waits for a second), 4xx for anything that does not parse.
fn run_action(shared: &Shared, op: &str, body: &[u8]) -> u16 {
    match remote::parse_action(op, body) {
        Ok(Parsed::Run(a)) => {
            post_event(AppEvent::Deck(DeckEvent::Remote(a)));
            200
        }
        Ok(Parsed::Power(p)) => power_tap(shared, p),
        Err(status) => status,
    }
}

/// A power action's tap: 202 for the first (the guard waits for a second), 200 when this
/// one confirms it and the app runs it, 425 for a Restart or Shutdown confirmed too soon.
fn power_tap(shared: &Shared, p: remote::PowerAction) -> u16 {
    let now = shared.started.elapsed().as_millis() as u64;
    match lock(&shared.power).press(p, now) {
        Guarded::Armed => 202,
        Guarded::TooSoon => 425,
        Guarded::Confirmed => {
            post_event(AppEvent::Deck(DeckEvent::Remote(
                remote::RemoteAction::Power(p),
            )));
            200
        }
    }
}

/// A Remote `cmd`: Pilox Remote's own commands first, then the shared actions through
/// `run_action`. Keys are injected here, on the phone's own connection
/// thread (T0 never waits on them); a scripted run acknowledges and logs them by name only,
/// never the typed text.
fn remote_cmd(shared: &Shared, op: &str, arg: &str) -> u16 {
    if let Some(k) = proto::key_cmd(op, arg) {
        return match k {
            Ok(k) => inject(shared, &k),
            Err(code) => code,
        };
    }
    if let Some(c) = proto::apps_cmd(op, arg) {
        return match c {
            Ok(c) => apps_cmd(shared, c),
            Err(code) => code,
        };
    }
    if let Some(c) = system::system_cmd(op, arg, unix_now_ms()) {
        return match c {
            Ok(c) => {
                post_event(AppEvent::Deck(DeckEvent::System(c)));
                200
            }
            Err(code) => code,
        };
    }
    match proto::remote_cmd(op, arg) {
        Some(Ok(a)) => {
            post_event(AppEvent::Deck(DeckEvent::Remote(a)));
            200
        }
        Some(Err(code)) => code,
        None => run_action(shared, op, arg.as_bytes()),
    }
}

/// The PC's clock, Unix ms (a reminder's due time is checked against it).
fn unix_now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// A `cmd`'s answer: the Transfer tab's commands first (a Pull's text rides on its `ack`; Send
/// and Open URL go to T0, which in a scripted run never touches the clipboard or a browser),
/// then everything else through `remote_cmd`.
fn remote_reply(shared: &Shared, id: u32, op: &str, arg: &str) -> String {
    let code = match proto::transfer_cmd(op, arg) {
        Some(Ok(TransferCmd::ClipPull)) => {
            return match clip_pull() {
                Ok(text) => proto::ack_text(id, 200, &text),
                Err(code) => proto::ack(id, code),
            }
        }
        Some(Ok(c)) => {
            post_event(AppEvent::Deck(DeckEvent::Transfer(c)));
            200
        }
        Some(Err(code)) => code,
        None => remote_cmd(shared, op, arg),
    };
    proto::ack(id, code)
}

/// Asks T0 for the clipboard's text and waits on this phone's own thread (T0 never waits): 503
/// when T0 does not answer in `PULL_WAIT`.
fn clip_pull() -> Result<String, u16> {
    let (tx, rx) = mpsc::sync_channel(1);
    post_event(AppEvent::Deck(DeckEvent::ClipPull(tx)));
    rx.recv_timeout(PULL_WAIT).unwrap_or(Err(503))
}

/// One key command through the one injection gate: 200 sent (or acknowledged and logged by
/// name in a scripted run, never the typed text), 503 when Windows took fewer events.
fn inject(shared: &Shared, k: &KeyCmd) -> u16 {
    activity(shared);
    match platform::input::keys(k) {
        platform::input::Injected::Sent => 200,
        platform::input::Injected::NotRun => {
            match k {
                KeyCmd::Press(c) => {
                    log!("deck: remote key {} (scripted run: not injected)", c.name())
                }
                KeyCmd::Back(n) => {
                    log!("deck: remote backspace x{n} (scripted run: not injected)")
                }
                KeyCmd::Type(t) => log!(
                    "deck: remote typed {} chars (scripted run: not injected)",
                    t.chars().count()
                ),
            }
            200
        }
        platform::input::Injected::Refused => 503,
    }
}

/// The Apps index in force (drains T0's replacements first).
fn apps_index(shared: &Shared) -> Arc<AppsIndex> {
    let mut g = lock(&shared.apps);
    while let Ok(i) = g.1.try_recv() {
        g.0 = i;
    }
    g.0.clone()
}

/// An Apps tab command: refused unless it names what the PC last showed this tab (404, or
/// 409 for a pin that cannot be added); macros run by who owns them (keys here through the
/// injection gate, power through the two-tap guard, the rest on T0).
fn apps_cmd(shared: &Shared, c: AppsCmd) -> u16 {
    let code = apps_index(shared).check(&c);
    if code != 200 {
        return code;
    }
    if let AppsCmd::Run(m) = &c {
        match m.run() {
            MacroRun::Key(combo) => return inject(shared, &KeyCmd::Press(combo)),
            MacroRun::Power(p) => return power_tap(shared, p),
            MacroRun::Remote(a) => {
                post_event(AppEvent::Deck(DeckEvent::Remote(a)));
                return 200;
            }
            MacroRun::App => {}
        }
    }
    post_event(AppEvent::Deck(DeckEvent::Apps(c)));
    200
}

/// GET /<token>/icon/<key>: an Apps tab icon, cached for good under its key; 404 when the PC
/// has none (the phone shows the app's letter).
fn icon(s: &mut TcpStream, shared: &Shared, key: &str) -> (u16, bool) {
    let png = apps_index(shared).icons.get(key).cloned();
    match png {
        Some(bytes) => {
            let h = response_head_cache(
                200,
                "image/png",
                bytes.len() as u64,
                "private, max-age=31536000, immutable",
                &[],
            );
            let _ = s.write_all(h.as_bytes());
            let _ = s.write_all(&bytes);
            (200, true)
        }
        None => (404, false),
    }
}

/// GET /<token>/art?v=<gen>: the current cover, cached for good under its generation; 404
/// (not cached) when there is none or the generation moved on.
fn art(s: &mut TcpStream, shared: &Shared, query: &str) -> (u16, bool) {
    let want: Option<u64> = query.strip_prefix("v=").and_then(|g| g.parse().ok());
    let cur = {
        let mut g = lock(&shared.art);
        while let Ok(a) = g.1.try_recv() {
            g.0 = a;
        }
        g.0.clone()
    };
    match cur {
        Some((gen, bytes)) if Some(gen) == want => {
            let h = response_head_cache(
                200,
                "image/bmp",
                bytes.len() as u64,
                "private, max-age=31536000, immutable",
                &[],
            );
            let _ = s.write_all(h.as_bytes());
            let _ = s.write_all(&bytes);
            (200, true)
        }
        _ => (404, false),
    }
}

fn pair_page(s: &mut TcpStream) -> (u16, bool) {
    let h = response_head(
        200,
        "text/html; charset=utf-8",
        PAIR_PAGE.len() as u64,
        &[
            (
                "Content-Security-Policy",
                "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; connect-src 'self'; form-action 'none'; frame-ancestors 'none'",
            ),
            ("X-Frame-Options", "DENY"),
        ],
    );
    let _ = s.write_all(h.as_bytes());
    let _ = s.write_all(PAIR_PAGE);
    (200, true)
}

/// An HTTP response head. Pure.
pub fn response_head(status: u16, content_type: &str, len: u64, extra: &[(&str, &str)]) -> String {
    response_head_cache(status, content_type, len, "no-store", extra)
}

/// `response_head` with its own Cache-Control (the artwork is cached; nothing else is). Pure.
pub fn response_head_cache(
    status: u16,
    content_type: &str,
    len: u64,
    cache: &str,
    extra: &[(&str, &str)],
) -> String {
    let reason = match status {
        200 => "OK",
        304 => "Not Modified",
        202 => "Accepted",
        101 => "Switching Protocols",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        411 => "Length Required",
        413 => "Content Too Large",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        501 => "Not Implemented",
        503 => "Service Unavailable",
        505 => "HTTP Version Not Supported",
        _ => "Error",
    };
    let mut h = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {len}\r\nConnection: close\r\nCache-Control: {cache}\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\n"
    );
    for (k, v) in extra {
        h.push_str(k);
        h.push_str(": ");
        h.push_str(v);
        h.push_str("\r\n");
    }
    h.push_str("\r\n");
    h
}

/// `Content-Disposition` for a shared file: an ASCII fallback plus the UTF-8 name (RFC 6266 /
/// 5987). Pure.
pub fn content_disposition(name: &str) -> String {
    let ascii: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_graphic() && c != '"' && c != '\\' || c == ' ' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let mut enc = String::new();
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || b"!#$&+-.^_`|~".contains(&b) {
            enc.push(b as char);
        } else {
            enc.push_str(&format!("%{b:02X}"));
        }
    }
    format!("attachment; filename=\"{ascii}\"; filename*=UTF-8''{enc}")
}

fn status_of(e: HttpError) -> u16 {
    e.status()
}

fn reply(s: &mut TcpStream, status: u16) {
    let body = format!("{status}\n");
    let _ = s.write_all(
        response_head(status, "text/plain; charset=utf-8", body.len() as u64, &[]).as_bytes(),
    );
    let _ = s.write_all(body.as_bytes());
}

fn activity(shared: &Shared) {
    let now = shared.started.elapsed().as_millis() as u64;
    let last = shared.last_activity.load(Ordering::Relaxed);
    if last == 0 || now.saturating_sub(last) >= ACTIVITY_MS {
        shared.last_activity.store(now.max(1), Ordering::Relaxed);
        post_event(AppEvent::Deck(DeckEvent::Activity));
    }
}

fn serve(mut s: TcpStream, shared: &Shared, stage: &AtomicU8) {
    let mut buf = vec![0u8; http::MAX_HEAD_BYTES];
    let mut have = 0;
    let mut patience = Patience::whole(READ_TIMEOUT, Instant::now());
    let (status, done) = loop {
        let Some(n) = read_in(&mut s, &mut buf[have..], &mut patience) else {
            return;
        };
        have += n;
        match http::parse_head(&buf[..have]) {
            Ok(None) => continue,
            Ok(Some((head, body_at))) => {
                break route(&mut s, shared, &head, &buf[body_at..have], stage)
            }
            Err(e) => break (status_of(e), false),
        }
    };
    if !done {
        reply(&mut s, status);
    }
    log!("deck: request status={status}");
    linger(&mut s);
}

/// Ends a connection so the client reads the answer even when the request was refused before
/// its body was read: stop writing, then read and drop what is still coming (bounded in
/// bytes and time), then close. A plain close with unread data would reset the connection.
fn linger(s: &mut TcpStream) {
    let _ = s.shutdown(Shutdown::Write);
    let mut patience = Patience::moving(LINGER, MOVE_BYTES, Instant::now());
    let mut sink = [0u8; 16 * 1024];
    let mut left: usize = 8 * 1024 * 1024;
    while left > 0 {
        let Some(n) = read_in(s, &mut sink, &mut patience) else {
            break;
        };
        left = left.saturating_sub(n);
    }
}

/// Serves one parsed request. Returns (status, the response was already written).
fn route(
    s: &mut TcpStream,
    shared: &Shared,
    head: &http::Head<'_>,
    body: &[u8],
    stage: &AtomicU8,
) -> (u16, bool) {
    // A website cannot reach the remote through the owner's own browser under its own name.
    if !pairing::host_ok(head.header("host"), &shared.host) {
        return (400, false);
    }
    // Without the token only the PIN page and the pairing call exist.
    match (head.method, head.path) {
        (Method::Get, "/") if head.query.is_empty() => return pair_page(s),
        (Method::Post, "/pair") if head.query.is_empty() => {
            return pair(s, shared, head, body, stage)
        }
        _ => {}
    }
    // A wrong or missing token looks exactly like a missing page.
    let Some((token, tail)) = http::split_token(head.path) else {
        return (404, false);
    };
    let ok = {
        let mut a = lock(&shared.auth);
        http::token_eq(token.as_bytes(), current_key(&mut a).token.as_bytes())
    };
    if !ok {
        return (404, false);
    }
    known(stage);
    activity(shared);
    // The page sends a query string only for the artwork's generation and the speaker's
    // `mute=1`; refusing every other leaves nothing to interpret.
    if let (Method::Get, Some(k)) = (head.method, tail.strip_prefix("/icon/")) {
        return if head.query.is_empty() && super::apps::key_ok(k) {
            icon(s, shared, k)
        } else {
            (400, false)
        };
    }
    if (head.method, tail) == (Method::Get, "/art") {
        return if remote::art_query_ok(head.query) {
            art(s, shared, head.query)
        } else {
            (400, false)
        };
    }
    if (head.method, tail) == (Method::Get, "/ws/audio") {
        return match audio::parse_query(head.query) {
            Some(mute) => audio_session(s, shared, head, stage, mute),
            None => (400, false),
        };
    }
    if !head.query.is_empty() {
        return (400, false);
    }
    if head.method == Method::Get {
        if let Some(a) = ASSETS.iter().find(|a| a.path == tail) {
            return asset(s, shared, head, a);
        }
    }
    match (head.method, tail) {
        (Method::Get, "/ws/remote") => remote_session(s, shared, head, stage),
        (Method::Get, "/ws/mirror") => mirror_session(s, shared, head, stage),
        (Method::Get, "/ws") => match Slot::take(&shared.ws_open, MAX_WS) {
            Some(_slot) => {
                stage.store(STAGE_SOCKET, Ordering::SeqCst);
                websocket(s, shared, head)
            }
            None => (503, false),
        },
        (Method::Post, "/upload") => upload(s, shared, head, body),
        (Method::Get, t) if t.starts_with("/file/") => download(s, shared, &t[6..]),
        _ => (404, false),
    }
}

/// One embedded Remote file, or 304 when the phone's copy is current. The page's policy lets
/// it talk only to this server (its origin and WebSocket) and load its own manifest and
/// service worker.
fn asset(s: &mut TcpStream, shared: &Shared, head: &http::Head<'_>, a: &Asset) -> (u16, bool) {
    let etag = a.etag();
    let fresh = head.header("if-none-match").is_some_and(|v| {
        v.split(',')
            .any(|t| t.trim().trim_start_matches("W/") == etag)
    });
    let csp;
    let mut extra = vec![("ETag", etag.as_str())];
    if a.path == "/" {
        csp = format!(
            "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; connect-src 'self' ws://{}; img-src 'self' data: blob:; manifest-src 'self'; worker-src 'self'; form-action 'none'; frame-ancestors 'none'; base-uri 'none'",
            shared.host
        );
        extra.push(("Content-Security-Policy", &csp));
        extra.push(("X-Frame-Options", "DENY"));
    }
    let status = if fresh { 304 } else { 200 };
    let h = response_head_cache(status, a.mime, a.body.len() as u64, "no-cache", &extra);
    let _ = s.write_all(h.as_bytes());
    if !fresh {
        let _ = s.write_all(a.body);
    }
    (status, true)
}

fn with_files<T>(shared: &Shared, f: impl FnOnce(&[SharedFile]) -> T) -> T {
    let mut g = match shared.files.lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    };
    while let Ok(mut v) = g.1.try_recv() {
        v.truncate(MAX_SHARED);
        g.0 = v;
    }
    f(&g.0)
}

/// An offered file by its id: an id never offered, withdrawn (Clear) or whose file is gone is
/// 404.
fn download(s: &mut TcpStream, shared: &Shared, id: &str) -> (u16, bool) {
    let Some(id) = file_id(id) else {
        return (404, false);
    };
    let Some(file) = with_files(shared, |f| f.iter().find(|f| f.id == id).cloned()) else {
        return (404, false);
    };
    let Ok(mut f) = std::fs::File::open(&file.path) else {
        return (404, false);
    };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let cd = content_disposition(&file.name);
    let h = response_head(
        200,
        "application/octet-stream",
        len,
        &[("Content-Disposition", &cd)],
    );
    if s.write_all(h.as_bytes()).is_ok() {
        let _ = std::io::copy(&mut (&mut f).take(len), s);
    }
    (200, true)
}

/// `/file/<id>`'s id: 1 to 10 ASCII digits, a u32 above 0. Pure.
fn file_id(s: &str) -> Option<u32> {
    if s.is_empty() || s.len() > 10 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<u32>().ok().filter(|&n| n > 0)
}

/// Streams a multipart upload to the upload folder: every part with a filename becomes a file
/// there, marked as from the web; nothing is held in memory beyond one read buffer. A request
/// that fails leaves none of its files behind, so the phone can simply send it again. The
/// answer names the saved files (a name taken already gets " (2)").
fn upload(s: &mut TcpStream, shared: &Shared, head: &http::Head<'_>, first: &[u8]) -> (u16, bool) {
    let Some(len) = head.content_length() else {
        return (411, false);
    };
    let cap = shared.cfg.upload_cap;
    // The multipart framing adds a little to the files themselves.
    if len > cap.saturating_add(64 * 1024) {
        return (413, false);
    }
    let Some(boundary) = head.header("content-type").and_then(multipart::boundary) else {
        return (400, false);
    };
    let dir = &shared.cfg.upload_dir;
    if std::fs::create_dir_all(dir).is_err() {
        return (503, false);
    }
    let mut parser = Multipart::new(boundary);
    let mut up = Upload {
        dir,
        cap,
        written: 0,
        file: None,
        saved: Vec::new(),
        error: None,
    };
    let mut remaining = len;
    let mut feed = |chunk: &[u8], up: &mut Upload<'_>| -> bool {
        let r = parser.feed(chunk, &mut |e| up.on(e));
        if r.is_err() {
            up.fail(400);
        }
        up.error.is_none()
    };
    let take = (first.len() as u64).min(remaining) as usize;
    remaining -= take as u64;
    let mut ok = feed(&first[..take], &mut up);
    let mut buf = vec![0u8; 64 * 1024];
    let mut patience = Patience::moving(READ_TIMEOUT, MOVE_BYTES, Instant::now());
    while ok && remaining > 0 {
        let want = (remaining as usize).min(buf.len());
        match read_in(s, &mut buf[..want], &mut patience) {
            None => {
                up.fail(400);
                ok = false;
            }
            Some(n) => {
                remaining -= n as u64;
                ok = feed(&buf[..n], &mut up);
            }
        }
    }
    if ok && parser.finish().is_err() {
        up.fail(400);
    }
    if let Some(status) = up.error {
        up.abandon();
        post_event(AppEvent::Deck(DeckEvent::UploadFailed));
        log!("deck: upload refused status={status}");
        return (status, false);
    }
    let count = up.saved.len();
    let files: Vec<serde_json::Value> = up
        .saved
        .iter()
        .map(|(_, name, bytes)| serde_json::json!({ "name": name, "bytes": bytes }))
        .collect();
    let body = serde_json::json!({ "saved": count, "files": files }).to_string();
    for (_, name, bytes) in up.saved.drain(..) {
        post_event(AppEvent::Deck(DeckEvent::Uploaded { name, bytes }));
    }
    log!("deck: upload files={count} bytes={}", up.written);
    let h = response_head(200, "application/json", body.len() as u64, &[]);
    let _ = s.write_all(h.as_bytes());
    let _ = s.write_all(body.as_bytes());
    (200, true)
}

struct Upload<'a> {
    dir: &'a Path,
    cap: u64,
    written: u64,
    /// The part being written: its path, name, size and file.
    file: Option<(PathBuf, String, u64, std::fs::File)>,
    /// The parts written completely: path, name, size.
    saved: Vec<(PathBuf, String, u64)>,
    error: Option<u16>,
}

impl Upload<'_> {
    fn on(&mut self, e: Event<'_>) {
        if self.error.is_some() {
            return;
        }
        match e {
            Event::Start { filename: None } => {}
            Event::Start {
                filename: Some(raw),
            } => {
                let Some(name) = http::sanitise_filename(&raw) else {
                    self.fail(400);
                    return;
                };
                match create_unique(self.dir, &name) {
                    Some((path, name, f)) => self.file = Some((path, name, 0, f)),
                    None => self.fail(503),
                }
            }
            Event::Data(d) => {
                self.written += d.len() as u64;
                if self.written > self.cap {
                    self.fail(413);
                    return;
                }
                if let Some((_, _, n, f)) = &mut self.file {
                    *n += d.len() as u64;
                    if f.write_all(d).is_err() {
                        self.fail(503);
                    }
                }
            }
            Event::End => {
                if let Some((path, name, n, f)) = self.file.take() {
                    drop(f);
                    mark_from_web(&path);
                    self.saved.push((path, name, n));
                }
            }
        }
    }

    fn fail(&mut self, status: u16) {
        if self.error.is_none() {
            self.error = Some(status);
        }
    }

    /// A refused upload leaves nothing behind: the open part and the parts already written
    /// are deleted.
    fn abandon(&mut self) {
        if let Some((path, _, _, f)) = self.file.take() {
            drop(f);
            let _ = std::fs::remove_file(path);
        }
        for (path, _, _) in self.saved.drain(..) {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// The mark browsers give downloads (Zone 3, the Internet): SmartScreen and Office's Protected
/// View then warn before a received program or document runs. A volume without alternate
/// streams (FAT, exFAT) leaves the file unmarked.
fn mark_from_web(path: &Path) {
    let mut zone = path.as_os_str().to_owned();
    zone.push(":Zone.Identifier");
    let _ = std::fs::write(zone, "[ZoneTransfer]\r\nZoneId=3\r\n");
}

/// Creates `name` in `dir`, or "name (2)" and so on when it exists; never overwrites.
fn create_unique(dir: &Path, name: &str) -> Option<(PathBuf, String, std::fs::File)> {
    for n in 1..1000u32 {
        let candidate = if n == 1 {
            name.to_string()
        } else {
            http::with_suffix(name, n)
        };
        let path = dir.join(&candidate);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(f) => return Some((path, candidate, f)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return None,
        }
    }
    None
}

/// The WebSocket upgrade (RFC 6455 §4.2), answered from the head our strict parser accepted;
/// tungstenite then reads and writes the frames (inbound messages at most `max_in` bytes).
/// Err(status) when the request is not a valid upgrade from this page; Err(0) when the answer
/// was already written but the socket broke.
fn upgrade(
    s: &mut TcpStream,
    head: &http::Head<'_>,
    max_in: usize,
) -> Result<tungstenite::WebSocket<TcpStream>, u16> {
    let upgrade = head
        .header("upgrade")
        .is_some_and(|v| v.eq_ignore_ascii_case("websocket"));
    let connection = head.header("connection").is_some_and(|v| {
        v.split(',')
            .any(|t| t.trim().eq_ignore_ascii_case("upgrade"))
    });
    let version = head.header("sec-websocket-version") == Some("13");
    let key = head.header("sec-websocket-key").filter(|k| k.len() == 24);
    // A page on another site cannot know the token; the Origin check is a second fence.
    let origin_ok = match (head.header("origin"), head.header("host")) {
        (Some(o), Some(h)) => o.strip_prefix("http://") == Some(h),
        (None, _) => true,
        _ => false,
    };
    let (true, true, true, Some(key), true) = (upgrade, connection, version, key, origin_ok) else {
        return Err(400);
    };
    let accept = tungstenite::handshake::derive_accept_key(key.as_bytes());
    let h = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
    );
    if s.write_all(h.as_bytes()).is_err() {
        return Err(0);
    }
    let Ok(stream) = s.try_clone() else {
        return Err(0);
    };
    let config = tungstenite::protocol::WebSocketConfig::default()
        // A Remote socket may take one long Send; its read buffer stays small all the same.
        .read_buffer_size(max_in.clamp(256, 4096))
        .write_buffer_size(0)
        .max_message_size(Some(max_in))
        .max_frame_size(Some(max_in));
    Ok(tungstenite::WebSocket::from_raw_socket(
        stream,
        tungstenite::protocol::Role::Server,
        Some(config),
    ))
}

/// The trackpad and remote WebSocket.
fn websocket(s: &mut TcpStream, shared: &Shared, head: &http::Head<'_>) -> (u16, bool) {
    let mut ws = match upgrade(s, head, MAX_WS_MESSAGE) {
        Ok(ws) => ws,
        Err(0) => return (101, true),
        Err(status) => return (status, false),
    };
    post_event(AppEvent::Deck(DeckEvent::Client(true)));
    log!("deck: phone connected");
    ws_loop(&mut ws, shared);
    let _ = ws.close(None);
    let _ = ws.flush();
    post_event(AppEvent::Deck(DeckEvent::Client(false)));
    log!("deck: phone disconnected");
    (101, true)
}

/// The trackpad socket's session; when it ends, any button the phone still held is released
/// and a scripted run logs how many frames it did not inject.
fn ws_loop(ws: &mut tungstenite::WebSocket<TcpStream>, shared: &Shared) {
    let mut held = Held::default();
    let mut frames = 0u32;
    pad_loop(ws, shared, &mut held, &mut frames);
    if let Some(up) = held.release() {
        crate::platform::input::send(&up);
    }
    if frames > 0 && crate::platform::input::scripted() {
        log!("deck: pad frames={frames} (scripted run: not injected)");
    }
}

fn pad_loop(
    ws: &mut tungstenite::WebSocket<TcpStream>,
    shared: &Shared,
    held: &mut Held,
    frames: &mut u32,
) {
    use tungstenite::Message;
    let mut pad = Coalescer::default();
    let ms = |shared: &Shared| shared.started.elapsed().as_millis() as u64;
    let mut quiet_since = Instant::now();
    loop {
        if shared.stop.load(Ordering::SeqCst) {
            return;
        }
        // Wait for the next frame, or until a pending batch is due.
        let timeout = pad
            .due_in(ms(shared))
            .map_or(READ_TIMEOUT, |d| Duration::from_millis(d.max(1)));
        let _ = ws.get_ref().set_read_timeout(Some(timeout));
        match ws.read() {
            Ok(Message::Binary(b)) => {
                quiet_since = Instant::now();
                if let Some(p) = trackpad::decode(&b) {
                    *frames = frames.saturating_add(1);
                    held.note(p);
                    if let Some(batch) = pad.push(p, ms(shared)) {
                        crate::platform::input::send(&batch);
                    }
                }
            }
            Ok(Message::Close(_)) => return,
            Ok(_) => {}
            Err(tungstenite::Error::Io(e))
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                if quiet_since.elapsed() >= READ_TIMEOUT && pad.due_in(ms(shared)).is_none() {
                    // A phone that went away without closing: a ping finds out.
                    if ws.send(Message::Ping(Vec::new().into())).is_err() {
                        return;
                    }
                    quiet_since = Instant::now();
                }
            }
            Err(_) => return,
        }
        if pad.due_in(ms(shared)) == Some(0) {
            if let Some(batch) = pad.take() {
                crate::platform::input::send(&batch);
            }
        }
    }
}

/// How a Remote socket ended; the first three tell the phone why (`bye`) before the close.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum End {
    Off,
    Unpaired,
    Version,
    /// The phone closed it.
    Closed,
    /// Nothing heard for `REMOTE_QUIET`: the phone went away without closing.
    Quiet,
    /// The phone stopped taking messages; T0 cut it off (it reconnects).
    Behind,
    /// A protocol break or a socket error.
    Broken,
}

impl End {
    fn bye(self) -> Option<Bye> {
        match self {
            End::Off => Some(Bye::Off),
            End::Unpaired => Some(Bye::Unpaired),
            End::Version => Some(Bye::Version),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            End::Off => "off",
            End::Unpaired => "unpaired",
            End::Version => "version",
            End::Closed => "closed",
            End::Quiet => "quiet",
            End::Behind => "behind",
            End::Broken => "broken",
        }
    }
}

fn ws_would_block(e: &tungstenite::Error) -> bool {
    matches!(e, tungstenite::Error::Io(io) if io.kind() == std::io::ErrorKind::WouldBlock)
}

/// GET /<token>/ws/remote (Remote Phase 1): Pilox Remote's socket, on this connection's own
/// thread. It waits on the socket (a message, the phone leaving, room to write again), its
/// wake event (T0 queued a message for the tab the phone has open, or dropped it) and the
/// server's stop, with a timeout that ends a phone gone quiet. T0 builds a tab's state only
/// while a socket has that tab open; the page closes its socket while it is hidden.
fn remote_session(
    s: &mut TcpStream,
    shared: &Shared,
    head: &http::Head<'_>,
    stage: &AtomicU8,
) -> (u16, bool) {
    let Some(_slot) = Slot::take(&shared.remote_open, MAX_REMOTE) else {
        return (503, false);
    };
    let (Ok(sock_ev), Ok(wake)) = (KEvent::new(false), KEvent::new(false)) else {
        return (503, false);
    };
    stage.store(STAGE_SOCKET, Ordering::SeqCst);
    let mut ws = match upgrade(s, head, proto::MAX_FRAME) {
        Ok(ws) => ws,
        Err(0) => return (101, true),
        Err(status) => return (status, false),
    };
    if net::signal_on_rw(ws.get_ref(), &sock_ev).is_err() {
        return (101, true);
    }
    let wake = Arc::new(wake);
    let tab = Arc::new(AtomicU8::new(proto::NO_TAB));
    let (tx, rx) = mpsc::sync_channel::<Arc<str>>(SUB_QUEUE);
    let sub = Sub {
        tx,
        wake: wake.clone(),
        tab: tab.clone(),
    };
    if shared.sub_reg.send(sub).is_err() {
        return (101, true);
    }
    post_event(AppEvent::Deck(DeckEvent::Client(true)));
    log!("deck: remote connected");
    let end = remote_loop(&mut ws, shared, [&sock_ev, &wake], &rx, &tab);
    tab.store(TAB_GONE, Ordering::SeqCst);
    if let Some(b) = end.bye() {
        let _ = ws.send(tungstenite::Message::Text(proto::bye(b).into()));
    }
    let _ = ws.close(None);
    let _ = ws.flush();
    post_event(AppEvent::Deck(DeckEvent::Client(false)));
    log!("deck: remote disconnected ({})", end.name());
    (101, true)
}

fn remote_loop(
    ws: &mut tungstenite::WebSocket<TcpStream>,
    shared: &Shared,
    events: [&KEvent; 2],
    rx: &mpsc::Receiver<Arc<str>>,
    tab: &AtomicU8,
) -> End {
    use tungstenite::Message;
    let handles = [events[0].raw(), events[1].raw(), shared.stop_event.raw()];
    let mut heard = Instant::now();
    let mut hello = false;
    // Messages the socket has not taken yet (a send that would block stays in tungstenite's
    // buffer until FD_WRITE); a phone that lets them pile up is cut off.
    let mut pending = 0usize;
    let send = |ws: &mut tungstenite::WebSocket<TcpStream>, pending: &mut usize, m: &str| match ws
        .send(Message::Text(m.into()))
    {
        Ok(()) => {
            *pending = 0;
            Ok(())
        }
        Err(e) if ws_would_block(&e) && *pending < SUB_QUEUE => {
            *pending += 1;
            Ok(())
        }
        Err(e) if ws_would_block(&e) => Err(End::Behind),
        Err(_) => Err(End::Broken),
    };
    loop {
        if shared.stop.load(Ordering::SeqCst) {
            return End::Off;
        }
        let wait = REMOTE_QUIET.saturating_sub(heard.elapsed()).as_millis() as u32;
        match platform::wait_any(&handles, Some(wait.max(1))) {
            WaitAny::Signaled(0) => {
                match ws.flush() {
                    Ok(()) => pending = 0,
                    Err(e) if ws_would_block(&e) => {}
                    Err(_) => return End::Broken,
                }
                loop {
                    let text = match ws.read() {
                        Ok(Message::Text(t)) => t,
                        Ok(Message::Close(_)) => return End::Closed,
                        // The Remote speaks text only.
                        Ok(Message::Binary(_)) => return End::Broken,
                        // Pings (tungstenite queues the pong) and pongs.
                        Ok(_) => {
                            heard = Instant::now();
                            continue;
                        }
                        Err(e) if ws_would_block(&e) => break,
                        Err(_) => return End::Closed,
                    };
                    heard = Instant::now();
                    activity(shared);
                    let reply = match proto::parse(text.as_str()) {
                        Some(ClientMsg::Hello { v }) if v != proto::VERSION => return End::Version,
                        Some(ClientMsg::Hello { .. }) => {
                            hello = true;
                            Some(proto::welcome(&shared.pc))
                        }
                        Some(_) if !hello => return End::Broken,
                        Some(ClientMsg::Sub(t)) => {
                            tab.store(t as u8, Ordering::SeqCst);
                            post_event(AppEvent::Deck(DeckEvent::RemoteTab(t)));
                            None
                        }
                        Some(ClientMsg::Ping) => Some(proto::PONG.to_owned()),
                        Some(ClientMsg::Cmd { id, op, arg }) => {
                            Some(remote_reply(shared, id, &op, &arg))
                        }
                        None => {
                            log!("deck: remote message refused");
                            None
                        }
                    };
                    if let Some(r) = reply {
                        if let Err(end) = send(ws, &mut pending, &r) {
                            return end;
                        }
                    }
                }
            }
            WaitAny::Signaled(1) => loop {
                match rx.try_recv() {
                    Ok(m) => {
                        if let Err(end) = send(ws, &mut pending, &m) {
                            return end;
                        }
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    // T0 let go: a new token (Regenerate), or this phone fell behind.
                    Err(mpsc::TryRecvError::Disconnected) => {
                        return if tab.load(Ordering::SeqCst) == TAB_GONE {
                            End::Behind
                        } else {
                            End::Unpaired
                        };
                    }
                }
            },
            WaitAny::Signaled(_) => return End::Off,
            WaitAny::Timeout => {
                if heard.elapsed() >= REMOTE_QUIET {
                    return End::Quiet;
                }
            }
            WaitAny::Failed => return End::Broken,
        }
    }
}

/// GET /<token>/ws/mirror (Step 9c): live screen mirroring on this connection's own thread.
/// 403 while "Allow screen mirroring" is off, 409 while another phone watches. The capture
/// and the encoder exist only inside the session; everything is released before the thread
/// returns.
fn mirror_session(
    s: &mut TcpStream,
    shared: &Shared,
    head: &http::Head<'_>,
    stage: &AtomicU8,
) -> (u16, bool) {
    if !shared.allow_mirror.load(Ordering::SeqCst) {
        return (403, false);
    }
    let Some(_slot) = Slot::take(&shared.mirror_open, MAX_MIRROR) else {
        return (409, false);
    };
    stage.store(STAGE_SOCKET, Ordering::SeqCst);
    let mut ws = match upgrade(s, head, mirror::MAX_CONTROL) {
        Ok(ws) => ws,
        Err(0) => return (101, true),
        Err(status) => return (status, false),
    };
    // A stop pressed while nobody watched does not end this session.
    shared.mirror_stop.reset();
    post_event(AppEvent::Deck(DeckEvent::Mirror(true)));
    let com = platform::ComMta::init();
    let reason = mirror_loop(&mut ws, shared);
    platform::free_unused_libraries();
    drop(com);
    let _ = ws.close(None);
    let _ = ws.flush();
    post_event(AppEvent::Deck(DeckEvent::Mirror(false)));
    log!("deck: mirror ended ({reason})");
    (101, true)
}

/// GET /<token>/ws/audio (Step 9c-audio): the PC's sound for the phone's speaker, on this
/// connection's own thread. Same fences as the mirror (403 while "Allow screen mirroring" is
/// off, 409 for a second listener). The loopback, the mute guard and COM exist only inside
/// the session and are released before the thread returns. `mute` (`?mute=1`) mutes the PC's
/// speakers from the first packet; plain `/ws/audio` never touches them.
fn audio_session(
    s: &mut TcpStream,
    shared: &Shared,
    head: &http::Head<'_>,
    stage: &AtomicU8,
    mute: bool,
) -> (u16, bool) {
    if !shared.allow_mirror.load(Ordering::SeqCst) {
        return (403, false);
    }
    let Some(_slot) = Slot::take(&shared.audio_open, audio::MAX_AUDIO) else {
        return (409, false);
    };
    stage.store(STAGE_SOCKET, Ordering::SeqCst);
    let mut ws = match upgrade(s, head, audio::MAX_CONTROL) {
        Ok(ws) => ws,
        Err(0) => return (101, true),
        Err(status) => return (status, false),
    };
    post_event(AppEvent::Deck(DeckEvent::Audio(true)));
    let com = platform::ComMta::init();
    let (reason, failed) = audio_loop(&mut ws, shared, mute);
    platform::free_unused_libraries();
    drop(com);
    let frame = failed.then(|| tungstenite::protocol::CloseFrame {
        code: tungstenite::protocol::frame::coding::CloseCode::Error,
        reason: "".into(),
    });
    let _ = ws.close(frame);
    let _ = ws.flush();
    post_event(AppEvent::Deck(DeckEvent::Audio(false)));
    log!("deck: audio ended ({reason})");
    (101, true)
}

/// How long a session waits before reopening the loopback after the device went away.
const AUDIO_REOPEN_MS: u32 = 500;
/// The drain period while a session lives (loopback is polled; nothing wakes at idle).
const AUDIO_POLL_MS: u32 = 10;

/// The session: waits on the socket (mute controls, close, room to write) and the stops with
/// a 10 ms timeout, drains the loopback, converts and sends whole 20 ms packets. Nothing is
/// queued: while tungstenite still holds a packet the socket could not take, new packets are
/// dropped, so a slow phone hears a gap instead of growing latency. Returns the reason and
/// whether it ended on an error (close code 1011).
fn audio_loop(
    ws: &mut tungstenite::WebSocket<TcpStream>,
    shared: &Shared,
    mut want_mute: bool,
) -> (&'static str, bool) {
    use tungstenite::{Error as WsError, Message};
    let would_block =
        |e: &WsError| matches!(e, WsError::Io(io) if io.kind() == std::io::ErrorKind::WouldBlock);
    let Ok(sock_ev) = KEvent::new(false) else {
        return ("no event", true);
    };
    if net::signal_on_rw(ws.get_ref(), &sock_ev).is_err() {
        return ("socket", true);
    }
    // The island's Stop (and leaving the setting) ends the audio with the mirror. The mirror
    // owns `mirror_stop`'s reset (at its own start), so the event may still be set from a
    // Stop pressed before this session began; that stale Stop must not end it. Every Stop
    // also bumps `mirror_stops`: the session ends when the count moves past the value it
    // started with (checked on every wake, at most 10 ms apart), and waits on the event
    // itself only while it is clear (a set manual-reset event in the wait would spin).
    let stops = shared.mirror_stops.load(Ordering::SeqCst);
    let stop_clear = !matches!(shared.mirror_stop.wait(Some(0)), platform::Wait::Signaled);
    let handles = [
        sock_ev.raw(),
        shared.stop_event.raw(),
        shared.mirror_stop.raw(),
    ];
    let n = if stop_clear { 3 } else { 2 };
    let stopped = || {
        shared.stop.load(Ordering::SeqCst)
            || !shared.allow_mirror.load(Ordering::SeqCst)
            || shared.mirror_stops.load(Ordering::SeqCst) != stops
    };
    // On this thread, so every way the session ends puts the PC's mute back.
    let mut mute = MuteGuard::default();
    let engage = |mute: &mut MuteGuard| {
        if let Err(e) = mute.engage() {
            log!("deck: audio mute failed {:?}", e.code());
        }
    };
    let (mut lb, mut fmt) = match Loopback::open_native() {
        Ok((l, f)) => (Some(l), f),
        Err(e) => {
            log!("deck: audio open failed {:?}", e.code());
            return ("open", true);
        }
    };
    // Muted before the header, so the PC is silent by the time the phone starts playing.
    if want_mute {
        engage(&mut mute);
    }
    log!(
        "deck: audio started rate={} ch={} {:?} muted={}",
        fmt.rate,
        fmt.channels,
        fmt.sample,
        mute.engaged()
    );
    let mut framer = audio::Framer::new(fmt.rate);
    // A packet tungstenite could not write in full yet (FD_WRITE resumes it).
    let header = audio::header_json(fmt.rate, mute.engaged());
    let mut flushing = match ws.send(Message::Text(header.into())) {
        Ok(()) => false,
        Err(e) if would_block(&e) => true,
        Err(_) => return ("send", false),
    };
    // The loopback was reopened and has not delivered audio since.
    let mut reopened = false;
    let (mut sent, mut dropped) = (0u64, 0u64);
    let reason = 'session: loop {
        if stopped() {
            break ("stopped", false);
        }
        match platform::wait_any(&handles[..n], Some(AUDIO_POLL_MS)) {
            WaitAny::Signaled(0) => {
                if flushing {
                    match ws.flush() {
                        Ok(()) => flushing = false,
                        Err(e) if would_block(&e) => {}
                        Err(_) => break ("send", false),
                    }
                }
                loop {
                    let c = match ws.read() {
                        Ok(Message::Text(t)) => audio::parse_text(t.as_str()),
                        Ok(Message::Close(_)) => break 'session ("closed", false),
                        Ok(_) => None,
                        Err(e) if would_block(&e) => break,
                        Err(_) => break 'session ("closed", false),
                    };
                    let Some(audio::Control::Mute(on)) = c else {
                        continue;
                    };
                    want_mute = on;
                    if on {
                        engage(&mut mute);
                    } else {
                        mute.release();
                    }
                    // A reply the socket cannot take now is dropped: the next header (or
                    // toggle) carries the state again.
                    if !flushing {
                        let reply = audio::mute_json(mute.engaged());
                        match ws.send(Message::Text(reply.into())) {
                            Ok(()) => {}
                            Err(e) if would_block(&e) => flushing = true,
                            Err(_) => break 'session ("send", false),
                        }
                    }
                }
            }
            WaitAny::Signaled(_) => break ("stopped", false),
            WaitAny::Timeout => {}
            WaitAny::Failed => break ("wait", true),
        }
        let Some(l) = lb.as_mut() else {
            break ("no loopback", true);
        };
        let mut got = false;
        let drained = l.drain(|p| match p.data {
            // Silence sends nothing; a partial packet from before it is stale.
            None => framer.reset(),
            Some(d) => {
                got = true;
                audio::to_s16_stereo(d, &fmt, framer.input());
            }
        });
        if let Err(e) = drained {
            // The device went away or changed format: restore the old device's mute first,
            // release the stream, then try once more on the new default.
            log!("deck: audio device lost {:?}", e.code());
            if reopened {
                break ("device", true);
            }
            mute.release();
            lb = None;
            if !matches!(
                platform::wait_any(&handles[1..n], Some(AUDIO_REOPEN_MS)),
                WaitAny::Timeout
            ) || stopped()
            {
                break ("stopped", false);
            }
            match Loopback::open_native() {
                Ok((l, f)) => {
                    lb = Some(l);
                    fmt = f;
                    framer = audio::Framer::new(fmt.rate);
                    reopened = true;
                    log!("deck: audio reopened rate={} ch={}", fmt.rate, fmt.channels);
                }
                Err(e) => {
                    log!("deck: audio reopen failed {:?}", e.code());
                    break ("device", true);
                }
            }
            if want_mute {
                engage(&mut mute);
            }
            if !flushing {
                let header = audio::header_json(fmt.rate, mute.engaged());
                match ws.send(Message::Text(header.into())) {
                    Ok(()) => {}
                    Err(e) if would_block(&e) => flushing = true,
                    Err(_) => break ("send", false),
                }
            }
            continue;
        }
        if got {
            reopened = false;
        }
        let mut failed = false;
        framer.take(|p| {
            if flushing || failed {
                dropped += 1;
                return;
            }
            match ws.send(Message::Binary(p.to_vec().into())) {
                Ok(()) => sent += 1,
                Err(e) if would_block(&e) => flushing = true,
                Err(_) => failed = true,
            }
        });
        if failed {
            break ("send", false);
        }
    };
    log!("deck: audio packets sent={sent} dropped={dropped}");
    drop(mute);
    drop(lb);
    reason
}

/// How long a mirror session waits for T0 to hand over the capture item.
const ITEM_WAIT_MS: u64 = 3000;

/// What one session sent, for the log line at its end.
#[derive(Default)]
struct MirrorStats {
    frames: u32,
    bytes: u64,
    /// Scale + JPEG time, microseconds.
    encode_us: u64,
    encode_max_us: u64,
    /// The last frame's size.
    out: (u32, u32),
}

/// The session: waits on the socket (acks, controls, close, room to write), the capture's
/// frame event, the server's stop and the mirror stop. Frames go out under `Pacer`'s rules
/// only; a still desktop sends nothing and the thread sleeps in the wait.
fn mirror_loop(ws: &mut tungstenite::WebSocket<TcpStream>, shared: &Shared) -> &'static str {
    use tungstenite::{Error as WsError, Message};
    let would_block =
        |e: &WsError| matches!(e, WsError::Io(io) if io.kind() == std::io::ErrorKind::WouldBlock);
    let (Ok(sock_ev), Ok(arrived)) = (KEvent::new(false), KEvent::new(false)) else {
        return "no event";
    };
    let arrived = Arc::new(arrived);
    if net::signal_on_rw(ws.get_ref(), &sock_ev).is_err() {
        return "socket";
    }
    let Some((monitor, r)) =
        platform::mirror::monitor_rect(shared.mirror_monitor.load(Ordering::SeqCst))
    else {
        return "no monitor";
    };
    // The capture item comes from T0, which keeps it for the Remote's lifetime
    // (platform::mirror::CachedItem says why).
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    post_event(AppEvent::Deck(DeckEvent::MirrorItem(monitor, tx)));
    let item = match rx.recv_timeout(std::time::Duration::from_millis(ITEM_WAIT_MS)) {
        Ok(Some(item)) => item,
        _ => return "no capture item",
    };
    let mut src = match platform::mirror::MirrorSource::start(item, &arrived) {
        Ok(src) => src,
        Err(e) => {
            post_event(AppEvent::Deck(DeckEvent::MirrorItemBad));
            log!("deck: mirror capture refused {:?}", e.code());
            return "capture refused";
        }
    };
    let mon = PxRect {
        left: r.left,
        top: r.top,
        right: r.right,
        bottom: r.bottom,
    };
    log!(
        "deck: mirror started {}x{} device={} scaler={}",
        mon.right - mon.left,
        mon.bottom - mon.top,
        src.device_kind(),
        src.scaler_kind()
    );
    let t0 = Instant::now();
    let ms = || t0.elapsed().as_millis() as u64;
    let mut pacer = Pacer::new(0);
    let mut quality = Quality::default();
    // The left button a drag pressed; released if the session ends mid-drag.
    let mut dragging = false;
    // A frame tungstenite could not write in full yet (FD_WRITE resumes it).
    let mut flushing = false;
    let mut st = MirrorStats::default();
    let handles = [
        sock_ev.raw(),
        arrived.raw(),
        shared.stop_event.raw(),
        shared.mirror_stop.raw(),
    ];
    let reason = 'session: loop {
        if shared.stop.load(Ordering::SeqCst) || !shared.allow_mirror.load(Ordering::SeqCst) {
            break "stopped";
        }
        let next = pacer.next(ms());
        if next == Next::TimedOut {
            break "no ack";
        }
        if next == Next::Send && !flushing {
            let (w, h) = src.frame_size();
            let (ow, oh) = mirror::out_size(w, h, quality);
            let t = Instant::now();
            let jpeg = match src.encode(ow, oh, mirror::JPEG_QUALITY) {
                Ok(j) => j,
                Err(e) => {
                    log!("deck: mirror encode failed {:?}", e.code());
                    break "encode";
                }
            };
            let took = t.elapsed().as_micros() as u64;
            st.frames += 1;
            st.bytes += jpeg.len() as u64;
            st.encode_us += took;
            st.encode_max_us = st.encode_max_us.max(took);
            st.out = (ow, oh);
            pacer.sent(ms());
            match ws.send(Message::Binary(jpeg.into())) {
                Ok(()) => {}
                Err(e) if would_block(&e) => flushing = true,
                Err(_) => break "send",
            }
            continue;
        }
        let timeout = match next {
            Next::Wait(w) if !flushing => w,
            // Waiting for room to write (the ack clock still bounds a stalled phone).
            _ => 1000,
        };
        match platform::wait_any(&handles, Some(timeout.min(60_000) as u32)) {
            WaitAny::Signaled(0) => {
                if flushing {
                    match ws.flush() {
                        Ok(()) => flushing = false,
                        Err(e) if would_block(&e) => {}
                        Err(_) => break "send",
                    }
                }
                loop {
                    let c = match ws.read() {
                        Ok(Message::Binary(b)) => mirror::parse_binary(&b),
                        Ok(Message::Text(t)) => mirror::parse_text(t.as_str()),
                        Ok(Message::Close(_)) => break 'session "closed",
                        Ok(_) => None,
                        Err(e) if would_block(&e) => break,
                        Err(_) => break 'session "closed",
                    };
                    match c {
                        Some(Control::Ready) => pacer.ack(ms()),
                        Some(Control::Quality(q)) => {
                            quality = q;
                            // The last frame again, in the new size, without waiting for
                            // the desktop to change.
                            if src.frame_size().0 > 0 {
                                pacer.frame();
                            }
                            activity(shared);
                        }
                        Some(Control::Touch(t)) => {
                            touch(t, mon, &mut dragging);
                            activity(shared);
                        }
                        None => {}
                    }
                }
            }
            WaitAny::Signaled(1) => match src.pull() {
                Ok(true) => pacer.frame(),
                Ok(false) => {}
                Err(e) => {
                    log!("deck: mirror frame failed {:?}", e.code());
                    break "capture";
                }
            },
            WaitAny::Signaled(_) => break "stopped",
            WaitAny::Timeout => {
                if pacer.ping_due(ms()) {
                    match ws.send(Message::Ping(Vec::new().into())) {
                        Ok(()) => {}
                        Err(e) if would_block(&e) => flushing = true,
                        Err(_) => break "send",
                    }
                    pacer.pinged(ms());
                }
            }
            WaitAny::Failed => break "wait",
        }
    };
    if dragging {
        platform::input::release_left();
    }
    let avg = st.encode_us.checked_div(u64::from(st.frames)).unwrap_or(0);
    let kb = st.bytes.checked_div(u64::from(st.frames)).unwrap_or(0) / 1024;
    log!(
        "deck: mirror frames={} out={}x{} scaler={} avg_kb={kb} encode_avg_ms={}.{} encode_max_ms={}.{} secs={}",
        st.frames,
        st.out.0,
        st.out.1,
        src.scaler_kind(),
        avg / 1000,
        avg % 1000 / 100,
        st.encode_max_us / 1000,
        st.encode_max_us % 1000 / 100,
        t0.elapsed().as_secs()
    );
    drop(src);
    reason
}

/// A phone touch on the mirrored image, as pointer input on the mirrored monitor.
fn touch(t: Touch, mon: PxRect, dragging: &mut bool) {
    use platform::input::{pointer_at, virtual_screen, Pointer};
    let at = |nx: f32, ny: f32| {
        let (px, py) = mirror::touch_pixel(mon, nx, ny);
        mirror::absolute(px, py, virtual_screen())
    };
    let (point, p) = match t {
        Touch::Tap(x, y) => {
            let (ax, ay) = at(x, y);
            pointer_at(ax, ay, Pointer::LeftDown);
            ((ax, ay), Pointer::LeftUp)
        }
        Touch::Long(x, y) => {
            let (ax, ay) = at(x, y);
            pointer_at(ax, ay, Pointer::RightDown);
            ((ax, ay), Pointer::RightUp)
        }
        Touch::Down(x, y) => {
            let (ax, ay) = at(x, y);
            *dragging = pointer_at(ax, ay, Pointer::LeftDown);
            return;
        }
        Touch::Move(x, y) => (at(x, y), Pointer::Move),
        Touch::Up(x, y) => {
            if !*dragging {
                return;
            }
            *dragging = false;
            (at(x, y), Pointer::LeftUp)
        }
        Touch::Scroll(dy) => ((0, 0), Pointer::Wheel(dy)),
    };
    pointer_at(point.0, point.1, p);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn response_heads() {
        let h = response_head(404, "text/plain", 4, &[]);
        assert!(h.starts_with("HTTP/1.1 404 Not Found\r\n"));
        assert!(h.contains("Content-Length: 4\r\n"));
        assert!(h.contains("Connection: close\r\n"));
        assert!(h.ends_with("\r\n\r\n"));
        let h = response_head(200, "a/b", 0, &[("X-A", "1")]);
        assert!(h.contains("X-A: 1\r\n"));
    }

    fn cfg(key_dir: Option<PathBuf>) -> DeckConfig {
        DeckConfig {
            addr: Ipv4Addr::LOCALHOST,
            port: 0,
            auto_lan: false,
            adapter: String::new(),
            upload_dir: std::env::temp_dir().join("pilox-deck-test-uploads"),
            upload_cap: 1024,
            shared: Vec::new(),
            key: DeckKey {
                token: "00112233445566778899aabbccddeeff".into(),
                pin: "246810".into(),
            },
            key_dir,
            watch: false,
            allow_mirror: true,
            monitor: 0,
            ask: |a| a.answer(PairAnswer::Allow),
        }
    }

    fn status(port: u16, req: &str) -> u16 {
        let mut c = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        c.write_all(req.as_bytes()).unwrap();
        let mut b = [0u8; 12];
        c.read_exact(&mut b).unwrap();
        std::str::from_utf8(&b[9..12]).unwrap().parse().unwrap()
    }

    #[test]
    fn saved_port_first_then_one_the_os_picks() {
        // A free port is kept: the phone's saved address stays the same.
        let free = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let want = free.local_addr().unwrap().port();
        drop(free);
        let s = Server::start(DeckConfig {
            port: want,
            ..cfg(None)
        })
        .unwrap();
        assert_eq!(s.port(), want);
        // Taken (by that server now): the next start still comes up, on another port.
        let other = Server::start(DeckConfig {
            port: want,
            ..cfg(None)
        })
        .unwrap();
        assert_ne!(other.port(), want);
        assert_ne!(other.port(), 0);
        let page = format!("GET /{}/ HTTP/1.1\r\n\r\n", other.token());
        assert_eq!(status(other.port(), &page), 200, "the fallback serves");
    }

    #[test]
    fn stops_promptly_with_an_idle_client() {
        let s = Server::start(cfg(None)).unwrap();
        let port = s.port();
        // A client that never sends a request: its thread sits in a 15 s read.
        let idle = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(lock(&s.conns).len(), 1, "accepted through the event wait");
        let t = Instant::now();
        drop(s);
        assert!(
            t.elapsed() < Duration::from_secs(1),
            "stop took {:?}",
            t.elapsed()
        );
        assert!(
            TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_err(),
            "listener closed"
        );
        drop(idle);
    }

    #[test]
    fn a_trickle_does_not_outlast_the_wait() {
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut c = TcpStream::connect(l.local_addr().unwrap()).unwrap();
        let (mut s, _) = l.accept().unwrap();
        // A byte every 20 ms: a read timeout on its own would never end this.
        let sender = std::thread::spawn(move || {
            while c.write_all(b"x").is_ok() {
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        let t = Instant::now();
        let mut p = Patience::whole(Duration::from_millis(300), t);
        let mut got = 0;
        while let Some(n) = read_in(&mut s, &mut [0u8; 8], &mut p) {
            got += n;
        }
        let took = t.elapsed();
        assert!(got > 1, "it did send");
        assert!(
            took >= Duration::from_millis(280) && took < Duration::from_secs(3),
            "{took:?}"
        );
        drop(s);
        sender.join().unwrap();
    }

    #[test]
    fn only_strangers_give_way() {
        let s = Server::start(cfg(None)).unwrap();
        let p = s.port();
        // Paired phones in the middle of an upload hold every slot.
        let busy: Vec<_> = (0..MAX_CONNS)
            .map(|_| {
                let mut c = TcpStream::connect((Ipv4Addr::LOCALHOST, p)).unwrap();
                let head = format!(
                    "POST /{TOKEN}/upload HTTP/1.1\r\nContent-Type: multipart/form-data; boundary=b\r\nContent-Length: 500\r\n\r\n--b"
                );
                c.write_all(head.as_bytes()).unwrap();
                c
            })
            .collect();
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(status(p, "GET / HTTP/1.1\r\n\r\n"), 503);
        for mut c in busy {
            c.set_read_timeout(Some(Duration::from_millis(50))).unwrap();
            let e = c
                .read(&mut [0u8; 1])
                .expect_err("still open, no answer yet");
            assert!(matches!(
                e.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ));
        }
    }

    #[test]
    fn silent_strangers_do_not_keep_a_phone_out() {
        let s = Server::start(cfg(None)).unwrap();
        let p = s.port();
        let page = format!("GET /{TOKEN}/manifest.webmanifest HTTP/1.1\r\n\r\n");
        // More connections than there are slots, none of which ever finishes a request.
        let idle: Vec<_> = (0..MAX_CONNS + 2)
            .map(|_| {
                let mut c = TcpStream::connect((Ipv4Addr::LOCALHOST, p)).unwrap();
                let _ = c.write_all(b"GET / HT");
                c
            })
            .collect();
        std::thread::sleep(Duration::from_millis(150));
        for _ in 0..3 {
            assert_eq!(status(p, &page), 200);
        }
        assert!(lock(&s.conns).len() <= 2 * MAX_CONNS, "their threads end");
        drop(idle);
    }

    #[test]
    fn pairing_and_token_rotation() {
        let dir = std::env::temp_dir().join(format!("pilox-deck-pair-{}", std::process::id()));
        let mut s = Server::start(cfg(Some(dir.clone()))).unwrap();
        let p = s.port();
        let post = |body: &str| {
            format!(
                "POST /pair HTTP/1.1\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
        };
        assert_eq!(status(p, "GET / HTTP/1.1\r\n\r\n"), 200);
        assert_eq!(status(p, "GET /manifest.webmanifest HTTP/1.1\r\n\r\n"), 404);
        assert_eq!(status(p, &post("246810")), 200);
        let old = "GET /00112233445566778899aabbccddeeff/manifest.webmanifest HTTP/1.1\r\n\r\n";
        assert_eq!(status(p, old), 200);
        for _ in 0..4 {
            assert_eq!(status(p, &post("000000")), 401);
        }
        assert_eq!(status(p, &post("000000")), 429);
        assert_eq!(
            status(p, &post("246810")),
            429,
            "locked, and the PIN changed"
        );
        let saved = deck_key::load_or_create(&dir).unwrap();
        assert_ne!(saved.pin, "246810");
        assert_eq!(saved.token, "00112233445566778899aabbccddeeff");
        // T0 hands the new PIN back (DeckEvent::Key): the lockout holds.
        s.set_key(saved.clone());
        assert_eq!(
            status(p, &post(&saved.pin)),
            429,
            "still locked after the hand-back"
        );
        s.set_key(DeckKey {
            token: "ffeeddccbbaa99887766554433221100".into(),
            pin: "135790".into(),
        });
        assert_eq!(status(p, old), 404, "the old token is gone at once");
        assert_eq!(
            status(
                p,
                "GET /ffeeddccbbaa99887766554433221100/manifest.webmanifest HTTP/1.1\r\n\r\n"
            ),
            200
        );
        assert_eq!(
            status(p, &post("135790")),
            200,
            "a new key resets the lockout"
        );
        drop(s);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The right PIN is not enough: pairing has to be open and the owner has to say yes.
    #[test]
    fn a_phone_needs_the_owners_yes() {
        let pair = "POST /pair HTTP/1.1\r\nContent-Length: 6\r\n\r\n246810";
        // Closed: the PIN is not even looked at, so it cannot be guessed.
        let s = Server::start(cfg(None)).unwrap();
        s.shared.pair_until.store(0, Ordering::SeqCst);
        for _ in 0..8 {
            assert_eq!(status(s.port(), &pair.replace("246810", "000000")), 403);
        }
        assert_eq!(status(s.port(), pair), 403);
        s.open_pairing();
        assert_eq!(status(s.port(), pair), 200, "no wrong PIN was counted");

        let asked = |answer: fn(Arc<PairAsk>)| {
            Server::start(DeckConfig {
                ask: answer,
                ..cfg(None)
            })
            .unwrap()
        };
        // No: whoever it was knows the PIN, so there is a new one.
        let s = asked(|a| a.answer(PairAnswer::Deny));
        assert_eq!(status(s.port(), pair), 409);
        assert_eq!(status(s.port(), pair), 401, "the old PIN is gone");
        // The card was closed: the same phone may ask again.
        let s = asked(|a| a.answer(PairAnswer::Later));
        for _ in 0..2 {
            assert_eq!(status(s.port(), pair), 409);
        }
    }

    #[test]
    fn stopping_does_not_wait_for_the_owner() {
        let s = Server::start(DeckConfig {
            ask: |_| {},
            ..cfg(None)
        })
        .unwrap();
        let mut c = TcpStream::connect((Ipv4Addr::LOCALHOST, s.port())).unwrap();
        c.write_all(b"POST /pair HTTP/1.1\r\nContent-Length: 6\r\n\r\n246810")
            .unwrap();
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(s.shared.pair_asking.load(Ordering::SeqCst), 1);
        // A second phone does not queue behind it.
        assert_eq!(
            status(
                s.port(),
                "POST /pair HTTP/1.1\r\nContent-Length: 6\r\n\r\n246810"
            ),
            409
        );
        let t = Instant::now();
        drop(s);
        assert!(t.elapsed() < Duration::from_secs(1), "{:?}", t.elapsed());
    }

    #[test]
    fn another_name_for_this_pc_is_refused() {
        let s = Server::start(cfg(None)).unwrap();
        let p = s.port();
        let get = |path: &str, host: &str| {
            status(p, &format!("GET {path} HTTP/1.1\r\nHost: {host}\r\n\r\n"))
        };
        let own = format!("127.0.0.1:{p}");
        let page = format!("/{TOKEN}/");
        assert_eq!((get("/", &own), get(&page, &own)), (200, 200));
        let evil = format!("evil.example:{p}");
        assert_eq!((get("/", &evil), get(&page, &evil)), (400, 400));
    }

    const TOKEN: &str = "00112233445566778899aabbccddeeff";

    fn post(port: u16, path: &str, body: &str) -> u16 {
        status(
            port,
            &format!(
                "POST /{TOKEN}{path} HTTP/1.1\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            ),
        )
    }

    /// The classic Deck's page, event stream, info and POST controls went with Remote Phase 5:
    /// each answers like a missing page, behind the token or not.
    #[test]
    fn retired_routes_are_gone() {
        let s = Server::start(cfg(None)).unwrap();
        let p = s.port();
        for path in ["/classic", "/events", "/info"] {
            let req = format!("GET /{TOKEN}{path} HTTP/1.1\r\n\r\n");
            assert_eq!(status(p, &req), 404, "{path}");
        }
        for (path, body) in [
            ("/api/media/next", ""),
            ("/api/volume", "50"),
            ("/api/focus/start", "25"),
            ("/api/power/lock", ""),
            ("/api/launch", "0"),
        ] {
            assert_eq!(post(p, path, body), 404, "{path}");
        }
        // What stays: the shell and its files.
        let req = format!("GET /{TOKEN}/manifest.webmanifest HTTP/1.1\r\n\r\n");
        assert_eq!(status(p, &req), 200);
    }

    /// A valid mirror upgrade request from the page's origin.
    fn mirror_request(port: u16, token: &str) -> String {
        format!(
            "GET /{token}/ws/mirror HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n"
        )
    }

    #[test]
    fn mirror_is_refused_when_disabled_or_taken() {
        // Neither case reaches the capture: the checks come before the upgrade.
        let mut c = cfg(None);
        c.allow_mirror = false;
        let s = Server::start(c).unwrap();
        let p = s.port();
        assert_eq!(
            status(p, &mirror_request(p, TOKEN)),
            403,
            "disabled in Settings"
        );
        assert_eq!(
            status(p, &mirror_request(p, "ffeeddccbbaa99887766554433221100")),
            404,
            "a wrong token learns nothing"
        );
        s.set_mirror_allowed(true);
        // Another phone watches: its slot is taken.
        s.shared.mirror_open.store(MAX_MIRROR, Ordering::SeqCst);
        assert_eq!(status(p, &mirror_request(p, TOKEN)), 409, "a second viewer");
        s.shared.mirror_open.store(0, Ordering::SeqCst);
        s.set_mirror_allowed(false);
        assert_eq!(
            status(p, &mirror_request(p, TOKEN)),
            403,
            "turned off while on"
        );
        // The other routes are untouched.
        assert_eq!(
            status(
                p,
                &format!("GET /{TOKEN}/manifest.webmanifest HTTP/1.1\r\n\r\n")
            ),
            200
        );
    }

    #[test]
    fn audio_is_refused_when_disabled_or_taken() {
        // Neither case opens the loopback: the checks come before the upgrade.
        let audio_request =
            |p: u16, token: &str| mirror_request(p, token).replace("/ws/mirror", "/ws/audio");
        let mut c = cfg(None);
        c.allow_mirror = false;
        let s = Server::start(c).unwrap();
        let p = s.port();
        assert_eq!(
            status(p, &audio_request(p, TOKEN)),
            403,
            "disabled in Settings"
        );
        assert_eq!(
            status(p, &audio_request(p, "ffeeddccbbaa99887766554433221100")),
            404,
            "a wrong token learns nothing"
        );
        s.set_mirror_allowed(true);
        // Another phone listens: its slot is taken (a mirror viewer does not take it).
        s.shared
            .audio_open
            .store(audio::MAX_AUDIO, Ordering::SeqCst);
        assert_eq!(
            status(p, &audio_request(p, TOKEN)),
            409,
            "a second listener"
        );
        // `?mute=1` reaches the same fences; any other query is refused before them.
        let muted = |p: u16, q: &str| audio_request(p, TOKEN).replace("/ws/audio", q);
        assert_eq!(
            status(p, &muted(p, "/ws/audio?mute=1")),
            409,
            "muted listener"
        );
        assert_eq!(
            status(p, &muted(p, "/ws/audio?mute=0")),
            400,
            "unknown query"
        );
        s.shared.audio_open.store(0, Ordering::SeqCst);
        s.set_mirror_allowed(false);
        assert_eq!(
            status(p, &audio_request(p, TOKEN)),
            403,
            "turned off while on"
        );
    }

    #[test]
    fn island_stop_is_counted() {
        let s = Server::start(cfg(None)).unwrap();
        assert_eq!(s.shared.mirror_stops.load(Ordering::SeqCst), 0);
        s.stop_mirror();
        s.stop_mirror();
        assert_eq!(s.shared.mirror_stops.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn art_caches_under_its_generation() {
        let s = Server::start(cfg(None)).unwrap();
        let p = s.port();
        // Art: 404 (not cached) without a cover; the cover under its generation, cached.
        let art = |q: &str| {
            let mut c = TcpStream::connect((Ipv4Addr::LOCALHOST, p)).unwrap();
            c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            c.write_all(format!("GET /{TOKEN}/art?{q} HTTP/1.1\r\n\r\n").as_bytes())
                .unwrap();
            let mut v = Vec::new();
            let _ = c.read_to_end(&mut v);
            String::from_utf8_lossy(&v).into_owned()
        };
        let none = art("v=1");
        assert!(none.starts_with("HTTP/1.1 404") && none.contains("Cache-Control: no-store"));
        let bmp = remote::art_bmp(&[9u8; 4 * 4 * 4], 4).unwrap();
        s.set_art(Some((3, Arc::from(bmp))));
        let got = art("v=3");
        assert!(got.starts_with("HTTP/1.1 200"), "{got:.40}");
        assert!(got.contains("Cache-Control: private, max-age=31536000, immutable\r\n"));
        assert!(got.contains("Content-Type: image/bmp\r\n"));
        assert!(art("v=2").starts_with("HTTP/1.1 404"), "an old generation");
        assert!(art("x=3").starts_with("HTTP/1.1 400"));
    }

    #[test]
    fn dispositions_quote_safely() {
        assert_eq!(
            content_disposition("report.pdf"),
            "attachment; filename=\"report.pdf\"; filename*=UTF-8''report.pdf"
        );
        let d = content_disposition("a\"b\\c é.txt");
        assert!(
            d.starts_with("attachment; filename=\"a_b_c _.txt\";"),
            "{d}"
        );
        assert!(
            d.ends_with("filename*=UTF-8''a%22b%5Cc%20%C3%A9.txt"),
            "{d}"
        );
        assert!(!content_disposition("x\r\nSet-Cookie: y").contains('\r'));
    }

    #[test]
    fn file_ids_are_plain_positive_numbers() {
        assert_eq!(file_id("1"), Some(1));
        assert_eq!(file_id("4294967295"), Some(u32::MAX));
        for bad in [
            "",
            "0",
            "00",
            "-1",
            "+1",
            "1a",
            " 1",
            "4294967296",
            "12345678901",
            "１",
        ] {
            assert_eq!(file_id(bad), None, "{bad:?}");
        }
    }

    /// A multipart body of `(filename, content)` parts, closed only when `close`.
    fn multipart(parts: &[(&str, &str)], close: bool) -> String {
        let mut b = String::new();
        for (name, data) in parts {
            b.push_str(&format!(
                "--B\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\nContent-Type: text/plain\r\n\r\n{data}\r\n"
            ));
        }
        if close {
            b.push_str("--B--\r\n");
        }
        b
    }

    fn upload_request(port: u16, body: &str, length: usize) -> TcpStream {
        let mut c = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        c.write_all(
            format!(
                "POST /00112233445566778899aabbccddeeff/upload HTTP/1.1\r\nContent-Type: multipart/form-data; boundary=B\r\nContent-Length: {length}\r\n\r\n{body}"
            )
            .as_bytes(),
        )
        .unwrap();
        c
    }

    #[test]
    fn uploads_name_their_files_mark_them_and_fail_whole() {
        let dir = std::env::temp_dir().join(format!("pilox-upload-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut c = cfg(None);
        c.upload_dir = dir.clone();
        let s = Server::start(c).unwrap();
        let p = s.port();
        let body = multipart(&[("a.txt", "hello"), ("a.txt", "world")], true);
        let mut conn = upload_request(p, &body, body.len());
        let mut answer = String::new();
        let _ = conn.read_to_string(&mut answer);
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
        let json = answer.split("\r\n\r\n").nth(1).unwrap();
        let v: serde_json::Value = serde_json::from_str(json).unwrap();
        assert_eq!(v["saved"], 2);
        assert_eq!(v["files"][0]["name"], "a.txt");
        assert_eq!(v["files"][1]["name"], "a (2).txt");
        assert_eq!(v["files"][1]["bytes"], 5);
        assert_eq!(
            std::fs::read_to_string(dir.join("a (2).txt")).unwrap(),
            "world"
        );
        // Each received file carries the Internet zone, like a browser download.
        let zone = std::fs::read_to_string(dir.join("a.txt:Zone.Identifier")).unwrap();
        assert!(zone.contains("ZoneId=3"), "{zone}");
        // A request that breaks off leaves none of its files, the finished part included.
        let partial = multipart(&[("b.txt", "done"), ("c.txt", "half")], false);
        let conn = upload_request(p, &partial, partial.len() + 100);
        conn.shutdown(Shutdown::Write).unwrap();
        let count = || std::fs::read_dir(&dir).unwrap().count();
        let mut rest = String::new();
        let _ = (&conn).read_to_string(&mut rest);
        assert!(rest.starts_with("HTTP/1.1 400"), "{rest}");
        assert_eq!(count(), 2, "only the first request's files stay");
        // A name with a path is refused and writes nothing.
        for bad in ["../x.txt", "C:\\x.txt", "\\\\host\\share\\x.txt", "CON.txt"] {
            let b = multipart(&[(bad, "x")], true);
            let mut conn = upload_request(p, &b, b.len());
            let mut r = String::new();
            let _ = conn.read_to_string(&mut r);
            assert!(r.starts_with("HTTP/1.1 400"), "{bad}: {r}");
        }
        assert_eq!(count(), 2);
        drop(s);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod remote_tests {
    use super::*;
    use tungstenite::Message;

    const TOKEN: &str = "00112233445566778899aabbccddeeff";

    fn start() -> Server {
        Server::start(DeckConfig {
            addr: Ipv4Addr::LOCALHOST,
            port: 0,
            auto_lan: false,
            adapter: String::new(),
            upload_dir: std::env::temp_dir().join("pilox-remote-test-uploads"),
            upload_cap: 1024,
            shared: Vec::new(),
            key: DeckKey {
                token: TOKEN.into(),
                pin: "246810".into(),
            },
            key_dir: None,
            watch: false,
            allow_mirror: false,
            monitor: 0,
            ask: |a| a.answer(PairAnswer::Allow),
        })
        .unwrap()
    }

    /// The whole response head, read byte by byte so nothing after it is consumed.
    fn head_of(c: &mut TcpStream) -> String {
        let mut head = Vec::new();
        let mut b = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            c.read_exact(&mut b).unwrap();
            head.push(b[0]);
        }
        String::from_utf8(head).unwrap()
    }

    fn get(port: u16, path: &str, extra: &str) -> (String, Vec<u8>) {
        let mut c = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        c.write_all(format!("GET {path} HTTP/1.1\r\n{extra}\r\n").as_bytes())
            .unwrap();
        let head = head_of(&mut c);
        let mut body = Vec::new();
        let _ = c.read_to_end(&mut body);
        (head, body)
    }

    fn client(port: u16, token: &str) -> tungstenite::WebSocket<TcpStream> {
        let mut c = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        c.write_all(
            format!(
                "GET /{token}/ws/remote HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n"
            )
            .as_bytes(),
        )
        .unwrap();
        let head = head_of(&mut c);
        assert!(head.starts_with("HTTP/1.1 101"), "{head}");
        tungstenite::WebSocket::from_raw_socket(c, tungstenite::protocol::Role::Client, None)
    }

    fn say(ws: &mut tungstenite::WebSocket<TcpStream>, m: &str) {
        ws.send(Message::Text(m.into())).unwrap();
    }

    /// The next text message, or None once the PC closed.
    fn next(ws: &mut tungstenite::WebSocket<TcpStream>) -> Option<String> {
        loop {
            match ws.read() {
                Ok(Message::Text(t)) => return Some(t.to_string()),
                Ok(Message::Close(_)) | Err(_) => return None,
                Ok(_) => {}
            }
        }
    }

    fn eventually(mut f: impl FnMut() -> bool) -> bool {
        (0..200).any(|_| {
            let ok = f();
            if !ok {
                std::thread::sleep(Duration::from_millis(10));
            }
            ok
        })
    }

    #[test]
    fn serves_the_shell_behind_the_token() {
        let s = start();
        let p = s.port();
        let (head, body) = get(p, &format!("/{TOKEN}/"), "");
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert!(head.contains("Content-Type: text/html"));
        assert!(head.contains("manifest-src 'self'"));
        assert!(head.contains(&format!("connect-src 'self' ws://127.0.0.1:{p}")));
        assert_eq!(body, ASSETS[0].body);
        for a in &ASSETS {
            let (head, body) = get(p, &format!("/{TOKEN}{}", a.path), "");
            assert!(head.starts_with("HTTP/1.1 200"), "{} {head}", a.path);
            assert!(head.contains(&format!("Content-Type: {}", a.mime)));
            assert!(head.contains("Cache-Control: no-cache"));
            assert_eq!(body, a.body, "{}", a.path);
            // The phone's copy is current: 304 and no body.
            let tag = format!("If-None-Match: {}\r\n", a.etag());
            let (head, body) = get(p, &format!("/{TOKEN}{}", a.path), &tag);
            assert!(head.starts_with("HTTP/1.1 304"), "{} {head}", a.path);
            assert!(body.is_empty());
            // A stale copy gets the file again.
            let (head, _) = get(
                p,
                &format!("/{TOKEN}{}", a.path),
                "If-None-Match: \"0\"\r\n",
            );
            assert!(head.starts_with("HTTP/1.1 200"));
            // Without the token nothing of it exists.
            let (head, _) = get(p, a.path, "");
            let want = if a.path == "/" {
                "HTTP/1.1 200"
            } else {
                "HTTP/1.1 404"
            };
            assert!(head.starts_with(want), "{} {head}", a.path);
        }
        let wrong = "/ffeeddccbbaa99887766554433221100/manifest.webmanifest";
        assert!(get(p, wrong, "").0.starts_with("HTTP/1.1 404"));
        let (head, _) = get(p, &format!("/{TOKEN}/sw.js?x=1"), "");
        assert!(head.starts_with("HTTP/1.1 400"), "no query strings");
        // Distinct files have distinct validators.
        let tags: std::collections::HashSet<_> = ASSETS.iter().map(|a| a.hash).collect();
        assert_eq!(tags.len(), ASSETS.len());
    }

    #[test]
    fn tab_scoped_state_commands_and_goodbyes() {
        let mut s = start();
        let p = s.port();
        let mut ws = client(p, TOKEN);
        say(
            &mut ws,
            &format!(r#"{{"t":"hello","v":{}}}"#, proto::VERSION),
        );
        let w: serde_json::Value = serde_json::from_str(&next(&mut ws).unwrap()).unwrap();
        assert_eq!(
            (w["t"].as_str(), w["v"].as_u64()),
            (Some("welcome"), Some(u64::from(proto::VERSION)))
        );
        assert!(w["pc"].is_string());
        // No tab open: nothing is built for any tab.
        assert!(eventually(|| s.subs.len() == 1 || s.has_tab(Tab::Home)));
        assert!(Tab::ALL.iter().all(|t| !s.has_tab(*t)));
        say(&mut ws, r#"{"t":"sub","tab":"system"}"#);
        assert!(eventually(|| s.has_tab(Tab::System)));
        assert!(!s.has_tab(Tab::Home));
        // Only the open tab's messages reach the phone.
        s.publish_tab(Tab::Home, Arc::from(proto::state(Tab::Home, "1")));
        s.publish_tab(Tab::System, Arc::from(proto::state(Tab::System, "null")));
        assert_eq!(
            next(&mut ws).as_deref(),
            Some(r#"{"t":"state","tab":"system","data":null}"#)
        );
        say(&mut ws, r#"{"t":"sub","tab":"home"}"#);
        assert!(eventually(
            || s.has_tab(Tab::Home) && !s.has_tab(Tab::System)
        ));
        say(&mut ws, r#"{"t":"ping"}"#);
        assert_eq!(next(&mut ws).as_deref(), Some(proto::PONG));
        // Shared actions go through the action parser and the power guard.
        say(&mut ws, r#"{"t":"cmd","id":5,"op":"no/such"}"#);
        assert_eq!(next(&mut ws), Some(proto::ack(5, 404)));
        say(&mut ws, r#"{"t":"cmd","id":6,"op":"volume","arg":"101"}"#);
        assert_eq!(next(&mut ws), Some(proto::ack(6, 400)));
        say(&mut ws, r#"{"t":"cmd","id":7,"op":"power/lock"}"#);
        assert_eq!(next(&mut ws), Some(proto::ack(7, 202)), "first tap arms");
        // Home's own commands: validated here.
        say(
            &mut ws,
            r#"{"t":"cmd","id":8,"op":"island/hide","arg":"1"}"#,
        );
        assert_eq!(next(&mut ws), Some(proto::ack(8, 200)));
        say(
            &mut ws,
            r#"{"t":"cmd","id":9,"op":"island/theme","arg":"99"}"#,
        );
        assert_eq!(next(&mut ws), Some(proto::ack(9, 400)));
        // Control's keys (Remote Phase 3): acked on the socket's own thread; a test injects
        // nothing (`platform::input`), so an allowlisted key is a 200 that never typed.
        for (id, op, arg, code) in [
            (10, "key/press", "esc", 200),
            (11, "key/type", "hi", 200),
            (12, "key/back", "2", 200),
            (13, "key/press", "win-r", 400),
            (14, "key/back", "65", 400),
        ] {
            say(
                &mut ws,
                &format!(r#"{{"t":"cmd","id":{id},"op":"{op}","arg":"{arg}"}}"#),
            );
            assert_eq!(next(&mut ws), Some(proto::ack(id, code)), "{op} {arg}");
        }
        let post = format!("POST /{TOKEN}/api/island/hide HTTP/1.1\r\nContent-Length: 1\r\n\r\n1");
        let mut c = TcpStream::connect((Ipv4Addr::LOCALHOST, p)).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        c.write_all(post.as_bytes()).unwrap();
        let mut head = [0u8; 12];
        c.read_exact(&mut head).unwrap();
        assert_eq!(&head, b"HTTP/1.1 404", "no POST route for any command");
        // Garbage is ignored, not answered; the socket stays up.
        say(&mut ws, "not json");
        say(&mut ws, r#"{"t":"ping"}"#);
        assert_eq!(next(&mut ws).as_deref(), Some(proto::PONG));
        // Regenerate: the phone is told it is no longer paired, then closed.
        s.set_key(DeckKey {
            token: "ffeeddccbbaa99887766554433221100".into(),
            pin: "135790".into(),
        });
        assert_eq!(next(&mut ws), Some(proto::bye(Bye::Unpaired)));
        assert_eq!(next(&mut ws), None);
        assert!(
            eventually(|| !s.has_tab(Tab::Home)),
            "an ended socket costs nothing"
        );
        assert!(eventually(
            || s.shared.remote_open.load(Ordering::SeqCst) == 0
        ));
        // The old token is gone for new sockets too.
        let mut c = TcpStream::connect((Ipv4Addr::LOCALHOST, p)).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        c.write_all(format!("GET /{TOKEN}/ws/remote HTTP/1.1\r\n\r\n").as_bytes())
            .unwrap();
        assert!(head_of(&mut c).starts_with("HTTP/1.1 404"));
    }

    #[test]
    fn a_new_pin_alone_keeps_paired_phones() {
        let mut s = start();
        let p = s.port();
        let mut ws = client(p, TOKEN);
        say(
            &mut ws,
            &format!(r#"{{"t":"hello","v":{}}}"#, proto::VERSION),
        );
        assert!(next(&mut ws).is_some());
        s.set_key(DeckKey {
            token: TOKEN.into(),
            pin: "135790".into(),
        });
        say(&mut ws, r#"{"t":"ping"}"#);
        assert_eq!(next(&mut ws).as_deref(), Some(proto::PONG));
    }

    #[test]
    fn version_hello_first_and_turning_off() {
        let s = start();
        let p = s.port();
        let mut old = client(p, TOKEN);
        say(&mut old, r#"{"t":"hello","v":1}"#);
        assert_eq!(next(&mut old), Some(proto::bye(Bye::Version)));
        let mut rude = client(p, TOKEN);
        say(&mut rude, r#"{"t":"sub","tab":"home"}"#);
        assert_eq!(next(&mut rude), None, "hello comes first");
        let mut ws = client(p, TOKEN);
        say(
            &mut ws,
            &format!(r#"{{"t":"hello","v":{}}}"#, proto::VERSION),
        );
        assert!(next(&mut ws).is_some());
        let busy: Vec<_> = (1..MAX_REMOTE).map(|_| client(p, TOKEN)).collect();
        let mut c = TcpStream::connect((Ipv4Addr::LOCALHOST, p)).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        c.write_all(
            format!(
                "GET /{TOKEN}/ws/remote HTTP/1.1\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n"
            )
            .as_bytes(),
        )
        .unwrap();
        assert!(
            head_of(&mut c).starts_with("HTTP/1.1 503"),
            "slots are capped"
        );
        let t = Instant::now();
        drop(s);
        assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
        assert_eq!(next(&mut ws), Some(proto::bye(Bye::Off)));
        drop(busy);
    }

    #[test]
    fn transfer_commands_answer_on_the_socket() {
        let mut s = start();
        let p = s.port();
        let mut ws = client(p, TOKEN);
        say(
            &mut ws,
            &format!(r#"{{"t":"hello","v":{}}}"#, proto::VERSION),
        );
        assert!(next(&mut ws).is_some());
        say(&mut ws, r#"{"t":"sub","tab":"transfer"}"#);
        assert!(eventually(|| s.has_tab(Tab::Transfer)));
        let cmd = |id: u32, op: &str, arg: &str| {
            serde_json::json!({ "t": "cmd", "id": id, "op": op, "arg": arg }).to_string()
        };
        // A Send longer than any other message is read and handed to the app.
        let max = crate::modules::deck::transfer::MAX_CLIP_BYTES;
        say(&mut ws, &cmd(1, "clip/send", &"x".repeat(max)));
        assert_eq!(next(&mut ws), Some(proto::ack(1, 200)));
        say(&mut ws, &cmd(2, "clip/send", &"x".repeat(max + 1)));
        assert_eq!(next(&mut ws), Some(proto::ack(2, 413)));
        say(&mut ws, &cmd(3, "clip/send", "a\u{0}b"));
        assert_eq!(next(&mut ws), Some(proto::ack(3, 400)));
        for (id, bad) in [
            (4, "file:///C:/Windows/System32/calc.exe"),
            (5, "javascript:alert(1)"),
            (6, "ms-settings:privacy"),
            (7, "https://bank.example@evil.example/"),
        ] {
            say(&mut ws, &cmd(id, "url/open", bad));
            assert_eq!(next(&mut ws), Some(proto::ack(id, 400)), "{bad}");
        }
        say(&mut ws, &cmd(8, "url/open", "https://example.com/a?b=1"));
        assert_eq!(next(&mut ws), Some(proto::ack(8, 200)));
        // No app reads the clipboard here: the Pull gives up with 503 instead of hanging.
        say(&mut ws, &cmd(9, "clip/pull", ""));
        assert_eq!(next(&mut ws), Some(proto::ack(9, 503)));
        // A long message for any other command is dropped; the socket stays.
        say(&mut ws, &cmd(10, "key/type", &"x".repeat(2000)));
        say(&mut ws, r#"{"t":"ping"}"#);
        assert_eq!(next(&mut ws).as_deref(), Some(proto::PONG));
        // Past the frame cap the socket closes.
        // (The PC may close before the whole frame is written: the send may fail.)
        let _ = ws.send(Message::Text(
            cmd(11, "clip/send", &"x".repeat(proto::MAX_FRAME)).into(),
        ));
        assert_eq!(next(&mut ws), None);
    }

    /// The page's script is one scope, so a top-level name declared twice silently replaces
    /// the first (Phase 4B's drop zone `var drop` hid Home's `drop()` helper, and every Home
    /// tap that used it threw before sending).
    #[test]
    fn the_page_script_declares_each_top_level_name_once() {
        let page = include_str!("../../../assets/remote/index.html");
        let script = &page[page.find("\"use strict\";").expect("the page script")..];
        let ident = |s: &str| -> String {
            s.chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '$')
                .collect()
        };
        let mut seen = std::collections::HashSet::new();
        let mut twice = Vec::new();
        for line in script.lines() {
            let mut names = Vec::new();
            if let Some(rest) = line.strip_prefix("  function ") {
                names.push(ident(rest));
            } else if let Some(rest) = line.strip_prefix("  var ") {
                names.push(ident(rest));
                for (i, _) in rest.match_indices(", ") {
                    let n = ident(&rest[i + 2..]);
                    if rest[i + 2 + n.len()..].starts_with(" =") {
                        names.push(n);
                    }
                }
            }
            for n in names.into_iter().filter(|n| !n.is_empty()) {
                if !seen.insert(n.clone()) {
                    twice.push(n);
                }
            }
        }
        assert!(
            seen.len() > 200,
            "the scan reached the script ({})",
            seen.len()
        );
        assert!(
            twice.is_empty(),
            "declared twice at the top level: {twice:?}"
        );
    }
}
