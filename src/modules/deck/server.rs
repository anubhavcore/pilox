//! The Deck's sockets and threads (ARCHITECTURE §9.4). Started and dropped on T2; nothing here
//! runs on T0. Plain HTTP serves the phone's page and nothing else: it holds no secret, so anybody on
//! the network may read it. Everything a phone says or gets goes through `/ws`, sealed
//! (`seal.rs`), and each connection says what it is for (`Open`). Logs carry counts and status codes
//! only: never the PIN, a phone's key, a file name, a path or a command's target.
//!
//! The accept thread waits on two events (Step 9a): the listener's FD_ACCEPT and the stop
//! event, so it uses no CPU while idle and stops without a wake-up connection, even when the
//! adapter it was bound to has gone. Stopping shuts every open connection down before joining
//! its thread, so an idle phone WebSocket never holds the stop for its read timeout.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::os::windows::io::AsRawHandle;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HANDLE;

use super::apps::{AppsCmd, AppsIndex, MacroRun};
use super::audio;
use super::files;
use super::http::{self, Pair, Patience, PinGate};
use super::mirror::{self, Control, Next, Pacer, PxRect, Quality, Touch};
use super::pairing::{self, PairAnswer, PairAsk};
use super::proto::{self, Bye, ClientMsg, Tab};
use super::remote::{self, Guarded, Parsed, PowerGuard};
use super::seal::{self, Open, Sealed};
use super::system;
use super::trackpad::{self, Coalescer, Held, KeyCmd};
use super::transfer::TransferCmd;
use super::{DeckConfig, DeckEvent, SharedFile, MAX_SHARED};
use crate::event::{post_event, AppEvent};
use crate::log;
use crate::platform::loopback::{Loopback, MuteGuard};
use crate::platform::{self, net, Event as KEvent, WaitAny};
use crate::store::deck_key::{self, DeckKey};

/// Requests served at once (the page's files, uploads, downloads, connections still being
/// opened); one more takes the place of the oldest that is not a paired phone's, or gets 503.
/// Open sockets have their own slots, so they never starve a request. Six is a browser's own
/// limit per host: the Remote shell's page, script, manifest and icons load together.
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
/// A request's head must arrive within this long, and so must each message that opens a
/// connection; a quiet trackpad is pinged after it.
const READ_TIMEOUT: Duration = Duration::from_secs(15);
/// What has to arrive for a transfer to count as moving.
const MOVE_BYTES: usize = 64 * 1024;
/// The wait for a client that is still sending when it has its answer.
const LINGER: Duration = Duration::from_secs(2);
/// When the server stops, its sockets have this long in all to tell their phones and close.
const BYE_WAIT: Duration = Duration::from_millis(300);
/// How long a phone's Pull waits for T0 to read the clipboard (503 after).
const PULL_WAIT: Duration = Duration::from_millis(1500);
/// The phone app's files (Remote Phase 1), embedded and served from memory (nothing is written
/// to disk). None of them holds a secret.
const ASSETS: [Asset; 7] = [
    Asset::new(
        "/",
        "text/html; charset=utf-8",
        include_bytes!("../../../assets/remote/index.html"),
    ),
    Asset::new(
        "/pair",
        "text/html; charset=utf-8",
        include_bytes!("../../../assets/remote/pair.html"),
    ),
    Asset::new(
        "/seal.js",
        "text/javascript; charset=utf-8",
        include_bytes!("../../../assets/remote/seal.js"),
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
/// Activity reaches T0 at most this often.
const ACTIVITY_MS: u64 = 30_000;
/// The largest trackpad message (frames are 5 bytes).
const MAX_PAD: usize = 256;
/// One embedded Remote file: its path, type, bytes and validator. The page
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
/// It has shown neither a phone's key nor the right PIN: anybody on the network can hold one.
const STAGE_NEW: u8 = 0;
/// A paired phone's request.
const STAGE_KNOWN: u8 = 1;
/// It became a WebSocket: it no longer counts against `MAX_CONNS`.
const STAGE_SOCKET: u8 = 2;
/// Cut off to make room; its thread is about to end.
const STAGE_OUT: u8 = 3;

/// What the accept thread knows of a connection; its own thread keeps it up to date.
#[derive(Default)]
struct Info {
    stage: AtomicU8,
    /// The phone it is, or says it is (`seal::NOBODY`: none).
    phone: AtomicU64,
    /// A Remote socket: T0 ends it with a word (`Sub::end`).
    remote: AtomicBool,
}

struct Conn {
    /// A clone of the socket, to shut it down.
    sock: TcpStream,
    thread: JoinHandle<()>,
    info: Arc<Info>,
}

impl Conn {
    fn stage(&self) -> u8 {
        self.info.stage.load(Ordering::SeqCst)
    }
}

/// The open connections, oldest first. At most 2 * MAX_CONNS (those cut off included) +
/// MAX_REMOTE + MAX_WS + MAX_MIRROR + audio::MAX_AUDIO entries.
type Conns = Arc<Mutex<Vec<Conn>>>;

/// The current artwork a phone may ask for: its generation and the encoded bytes.
pub type Art = Option<(u64, Arc<[u8]>)>;

/// One Pilox Remote socket, as T0 sees it: its queue, the event that wakes its thread, and the
/// tab it has open (`proto::NO_TAB` before its first `sub`; the connection thread stores it).
pub struct Sub {
    phone: u64,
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

/// The PIN and the paired phones in force and the PIN check's state. T0 sends a newer key
/// through `rx`, drained before every look; T0 never takes this lock.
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
    /// The owner made a new code: the PIN check starts over.
    new_code: AtomicBool,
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
    /// Phones were removed: the accept thread cuts their connections off.
    removed_event: Arc<KEvent>,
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
    /// T0's copy of the key in force (the QR code, the PIN and the phones shown).
    key: DeckKey,
    /// Phones removed while this server runs: one that was just connecting is let go too.
    removed: Vec<u64>,
    /// Network changes while it runs (the owner's start only).
    _watch: Option<net::AddressWatch>,
}

impl std::fmt::Debug for Server {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never the key.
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
        let removed_event = Arc::new(KEvent::new(false).map_err(to_io)?);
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
            new_code: AtomicBool::new(false),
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
        let (s2, c2) = (shared.clone(), conns.clone());
        let (e2, r2) = (stop_event.clone(), removed_event.clone());
        let accept = std::thread::Builder::new()
            .name("pilox-deck".into())
            .stack_size(64 * 1024)
            .spawn(move || accept_loop(&listener, [&accept_event, &e2, &r2], &s2, &c2))?;
        log!("deck: listening port={}", addr.port());
        Ok(Server {
            addr,
            shared,
            stop_event,
            removed_event,
            accept: Some(accept),
            conns,
            files_tx,
            art_tx,
            apps_tx,
            key_tx,
            sub_rx,
            subs: Vec::new(),
            key,
            removed: Vec::new(),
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

    pub fn key(&self) -> &DeckKey {
        &self.key
    }

    /// Replaces the offered files (T0: a channel send, no lock).
    pub fn set_shared(&self, files: Vec<SharedFile>) {
        let _ = self.files_tx.send(files);
    }

    /// A newer key takes effect with the next connection (T0: a channel send, no lock). A phone
    /// that is no longer in it ends now: its Remote socket is told `bye unpaired`, its other
    /// connections are cut off by the accept thread. The others stay.
    pub fn set_key(&mut self, key: DeckKey) {
        // Two threads may have changed it one after the other and reported in the other order.
        if key.rev <= self.key.rev {
            return;
        }
        let _ = self.key_tx.send(key.clone());
        let gone = self.key.phones.iter().map(|p| p.number());
        let gone: Vec<u64> = gone.filter(|&id| key.phone(id).is_none()).collect();
        self.key = key;
        if !gone.is_empty() {
            self.removed.extend(gone);
            self.removed_event.set();
            self.take_subs();
        }
    }

    /// New code: its PIN is checked from the first try on, and pairing is open.
    pub fn new_code(&self) {
        self.shared.new_code.store(true, Ordering::SeqCst);
        self.open_pairing();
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
        for s in self
            .subs
            .extract_if(.., |s| self.removed.contains(&s.phone))
        {
            s.end();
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

    /// The artwork a phone asks for by its generation (T0: a channel send).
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

/// `events`: a connection waits, the server stops, a phone was removed.
fn accept_loop(listener: &TcpListener, events: [&KEvent; 3], shared: &Arc<Shared>, conns: &Conns) {
    let handles = events.map(KEvent::raw);
    loop {
        match platform::wait_any(&handles, None) {
            WaitAny::Signaled(0) => {}
            WaitAny::Signaled(2) => {
                cut_off_removed(shared, conns);
                continue;
            }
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

/// Ends what a removed phone still has open; its Remote socket hears it from T0. A connection
/// notes its phone before it looks the key up, so one that got through just before is seen here.
fn cut_off_removed(shared: &Shared, conns: &Conns) {
    let list = lock(conns);
    let mut a = lock(&shared.auth);
    let key = current_key(&mut a);
    for c in list.iter() {
        let id = c.info.phone.load(Ordering::SeqCst);
        let told = c.info.remote.load(Ordering::SeqCst);
        if id != seal::NOBODY && !told && key.phone(id).is_none() {
            net::abort_connection(&c.sock);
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
    let info = Arc::new(Info::default());
    let theirs = info.clone();
    let t = std::thread::Builder::new()
        .name("pilox-deck-c".into())
        .stack_size(128 * 1024)
        .spawn(move || serve(s, &sh, &theirs));
    if let Ok(thread) = t {
        list.push(Conn { sock, thread, info });
    }
}

/// Every slot is taken: the oldest connection that is not a paired phone's gives way, so that a
/// stranger on the Wi-Fi who holds connections open does not keep the owner's phone out. A phone
/// shows its key within milliseconds. False: nobody can go, or too many still are.
fn make_room(list: &[Conn]) -> bool {
    if list.iter().filter(|c| c.stage() == STAGE_OUT).count() >= MAX_CONNS {
        return false;
    }
    let out = list.iter().find(|c| {
        c.info
            .stage
            .compare_exchange(STAGE_NEW, STAGE_OUT, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    });
    if let Some(c) = out {
        net::abort_connection(&c.sock);
    }
    out.is_some()
}

/// The connection showed a phone's key (or the right PIN): it no longer gives way.
fn known(info: &Info) {
    let _ = info
        .stage
        .compare_exchange(STAGE_NEW, STAGE_KNOWN, Ordering::SeqCst, Ordering::SeqCst);
}

/// One read within `p`. None: the client closed, the socket failed or the time is up.
fn read_in(s: &mut TcpStream, buf: &mut [u8], p: &mut Patience) -> Option<usize> {
    s.set_read_timeout(Some(p.left(Instant::now())?)).ok()?;
    let n = s.read(buf).ok().filter(|&n| n > 0)?;
    p.note(n, Instant::now());
    Some(n)
}

/// The key in force, after any newer one T0 sent.
fn current_key(a: &mut Auth) -> &DeckKey {
    while let Ok(k) = a.rx.try_recv() {
        if k.rev > a.key.rev {
            a.key = k;
        }
    }
    &a.key
}

/// Changes the key in force and the saved one; T0 hears of it and shows it.
fn change_key(shared: &Shared, a: &mut Auth, change: impl FnOnce(&mut DeckKey)) {
    a.key = deck_key::update(shared.cfg.key_dir.as_deref(), current_key(a), change);
    post_event(AppEvent::Deck(DeckEvent::Key(a.key.clone())));
}

/// A fresh PIN in force; the paired phones stay.
fn replace_pin(shared: &Shared, a: &mut Auth) {
    if let Some(pin) = deck_key::fresh_pin() {
        change_key(shared, a, |k| k.pin = pin);
    }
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

/// `Open::Pair`: 403 while pairing is closed; then the PIN gate, whose fifth wrong PIN locks it
/// for a minute and replaces the PIN; then the owner's answer, 409 when it is not yes; then a key
/// of its own for this phone, 423 when there are `MAX_PHONES` already.
fn pair(
    ws: &mut Sealed,
    shared: &Shared,
    info: &Info,
    name: &'static str,
    pin: &str,
    old: Option<&str>,
) -> u16 {
    let now = shared.started.elapsed().as_millis() as u64;
    if now >= shared.pair_until.load(Ordering::SeqCst) {
        return 403;
    }
    let result = {
        let mut a = lock(&shared.auth);
        if shared.new_code.swap(false, Ordering::SeqCst) {
            a.gate = PinGate::default();
        }
        let right = current_key(&mut a).pin.clone();
        let r = a.gate.check(pin.as_bytes(), right.as_bytes(), now);
        if r == (Pair::Locked { rotate: true }) {
            log!("deck: pairing locked, new PIN");
            replace_pin(shared, &mut a);
        }
        r
    };
    if result != Pair::Ok {
        return result.status();
    }
    known(info);
    let answer = ask_owner(shared, name);
    log!("deck: pairing answered {answer:?}");
    let mut a = lock(&shared.auth);
    match answer {
        PairAnswer::Allow => {}
        PairAnswer::Deny => {
            replace_pin(shared, &mut a);
            return 409;
        }
        PairAnswer::Later => return 409,
    }
    let mut phone = None;
    change_key(shared, &mut a, |k| {
        phone = k.pair(name, old, unix_now_ms() / 1000);
    });
    drop(a);
    let Some(p) = phone else {
        return 423;
    };
    activity(shared);
    let first = serde_json::json!({ "code": 200, "id": p.id, "key": p.key }).to_string();
    let _ = ws.send(tungstenite::Message::Text(first.into()));
    200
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

/// A picture a phone asked for on its Remote socket: the current cover by its generation, or
/// an Apps tab icon by its key. Empty when there is none (any more).
fn picture(shared: &Shared, p: &proto::Pic) -> Arc<[u8]> {
    let none = || Arc::from(&[][..]);
    match p {
        proto::Pic::Icon(key) => apps_index(shared)
            .icons
            .get(key)
            .map_or_else(none, |b| Arc::from(&b[..])),
        proto::Pic::Art(want) => {
            let mut g = lock(&shared.art);
            while let Ok(a) = g.1.try_recv() {
                g.0 = a;
            }
            match &g.0 {
                Some((gen, bytes)) if gen == want => bytes.clone(),
                _ => none(),
            }
        }
    }
}

/// An HTTP response head. Pure.
fn response_head(status: u16, content_type: &str, len: u64, extra: &[(&str, &str)]) -> String {
    response_head_cache(status, content_type, len, "no-store", extra)
}

/// `response_head` with its own Cache-Control (the page's files are revalidated). Pure.
fn response_head_cache(
    status: u16,
    content_type: &str,
    len: u64,
    cache: &str,
    extra: &[(&str, &str)],
) -> String {
    let reason = match status {
        200 => "OK",
        304 => "Not Modified",
        400 => "Bad Request",
        404 => "Not Found",
        405 => "Method Not Allowed",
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

fn serve(mut s: TcpStream, shared: &Shared, info: &Info) {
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
            Ok(Some((head, _))) => break route(&mut s, shared, &head, info),
            Err(e) => break (e.status(), false),
        }
    };
    if !done {
        reply(&mut s, status);
    }
    log!("deck: request status={status}");
    linger(&mut s);
}

/// Ends a connection so the client reads the answer even when it is still sending: stop writing, then read and drop what is still coming (bounded in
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

/// Serves one parsed request: a file of the page, or a connection. Returns (status, the
/// response was already written).
fn route(s: &mut TcpStream, shared: &Shared, head: &http::Head<'_>, info: &Info) -> (u16, bool) {
    // A website cannot reach the remote through the owner's own browser under its own name.
    if !pairing::host_ok(head.header("host"), &shared.host) || !head.query.is_empty() {
        return (400, false);
    }
    if head.path == "/ws" {
        return socket(s, shared, head, info);
    }
    match ASSETS.iter().find(|a| a.path == head.path) {
        Some(a) => asset(s, shared, head, a),
        None => (404, false),
    }
}

/// GET /ws: opens the sealed connection and serves what the phone says it is for. Until it has
/// shown a paired phone's key (or, to pair, the right PIN) it is a stranger's.
fn socket(s: &mut TcpStream, shared: &Shared, head: &http::Head<'_>, info: &Info) -> (u16, bool) {
    let ws = match upgrade(s, head) {
        Ok(ws) => ws,
        Err(0) => return (101, true),
        Err(status) => return (status, false),
    };
    let _ = s.set_read_timeout(Some(READ_TIMEOUT));
    let Some(hello) = seal::greet(ws) else {
        return (101, true);
    };
    let phone = hello.phone;
    info.phone.store(phone, Ordering::SeqCst);
    let key = if phone == seal::NOBODY {
        Some([0; 32])
    } else {
        let mut a = lock(&shared.auth);
        current_key(&mut a).phone(phone).and_then(|p| p.secret())
    };
    let Some((mut ws, open)) = hello.finish(key) else {
        log!("deck: connection refused");
        return (101, true);
    };
    let code = match (phone, open) {
        (seal::NOBODY, Open::Pair { pin, old }) => {
            let name = pairing::phone_name(head.header("user-agent"));
            pair(&mut ws, shared, info, name, &pin, old.as_deref())
        }
        (seal::NOBODY, _) | (_, Open::Pair { .. }) => 400,
        (_, open) => {
            known(info);
            activity(shared);
            match open {
                Open::Remote {} => remote_session(&mut ws, shared, info, phone),
                Open::Pad {} => pad_session(&mut ws, shared, info),
                Open::Mirror {} => mirror_session(&mut ws, shared, info),
                Open::Audio { mute } => audio_session(&mut ws, shared, info, mute),
                Open::Upload { name, size } => upload(&mut ws, shared, &name, size),
                Open::File { id } => download(&mut ws, shared, id),
                Open::Pair { .. } => 400,
            }
        }
    };
    if code != 200 {
        let _ = ws.code(code);
    }
    let _ = ws.close(None);
    let _ = ws.flush();
    log!("deck: connection ended code={code}");
    (101, true)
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
    if a.mime.starts_with("text/html") {
        csp = format!(
            "default-src 'none'; script-src 'self' 'unsafe-inline'; style-src 'unsafe-inline'; connect-src 'self' ws://{}; img-src 'self' data: blob:; manifest-src 'self'; worker-src 'self'; form-action 'none'; frame-ancestors 'none'; base-uri 'none'",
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

/// `Open::File`: an offered file by its id; one never offered, withdrawn (Clear) or gone is 404.
fn download(ws: &mut Sealed, shared: &Shared, id: u32) -> u16 {
    match with_files(shared, |f| f.iter().find(|f| f.id == id).cloned()) {
        Some(file) => {
            let code = files::send(ws, &file);
            log!("deck: file sent code={code}");
            // The answer went first; a file that broke off just ends.
            200
        }
        None => 404,
    }
}

/// `Open::Upload`: one file into the upload folder, marked as from the web. The last message
/// names the saved file; one that fails leaves nothing behind, so the phone can send it again.
fn upload(ws: &mut Sealed, shared: &Shared, name: &str, size: u64) -> u16 {
    let cfg = &shared.cfg;
    match files::receive(ws, &cfg.upload_dir, name, size, cfg.upload_cap) {
        Ok(name) => {
            log!("deck: upload bytes={size}");
            let done = serde_json::json!({ "code": 200, "name": name }).to_string();
            let _ = ws.send(tungstenite::Message::Text(done.into()));
            post_event(AppEvent::Deck(DeckEvent::Uploaded { name, bytes: size }));
            200
        }
        Err(code) => {
            post_event(AppEvent::Deck(DeckEvent::UploadFailed));
            log!("deck: upload refused status={code}");
            code
        }
    }
}

/// The WebSocket upgrade (RFC 6455 §4.2), answered from the head our strict parser accepted;
/// tungstenite then reads and writes the frames (inbound messages at most `seal::MAX_OPEN` bytes
/// until the phone has shown its key).
/// Err(status) when the request is not a valid upgrade from this page; Err(0) when the answer
/// was already written but the socket broke.
fn upgrade(
    s: &mut TcpStream,
    head: &http::Head<'_>,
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
    // A page on another site has no phone's key; the Origin check is a second fence.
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
        .read_buffer_size(4096)
        .write_buffer_size(0)
        .max_message_size(Some(seal::MAX_OPEN))
        .max_frame_size(Some(seal::MAX_OPEN));
    Ok(tungstenite::WebSocket::from_raw_socket(
        stream,
        tungstenite::protocol::Role::Server,
        Some(config),
    ))
}

/// `Open::Pad`: the trackpad.
fn pad_session(ws: &mut Sealed, shared: &Shared, info: &Info) -> u16 {
    let Some(_slot) = Slot::take(&shared.ws_open, MAX_WS) else {
        return 503;
    };
    info.stage.store(STAGE_SOCKET, Ordering::SeqCst);
    ws.set_max(MAX_PAD);
    if ws.code(200).is_err() {
        return 200;
    }
    post_event(AppEvent::Deck(DeckEvent::Client(true)));
    log!("deck: phone connected");
    ws_loop(ws, shared);
    post_event(AppEvent::Deck(DeckEvent::Client(false)));
    log!("deck: phone disconnected");
    200
}

/// The trackpad socket's session; when it ends, any button the phone still held is released
/// and a scripted run logs how many frames it did not inject.
fn ws_loop(ws: &mut Sealed, shared: &Shared) {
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

fn pad_loop(ws: &mut Sealed, shared: &Shared, held: &mut Held, frames: &mut u32) {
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

/// `Open::Remote` (Remote Phase 1): Pilox Remote's socket, on this connection's own thread. It
/// waits on the socket (a message, the phone leaving, room to write again), its wake event (T0
/// queued a message for the tab the phone has open, or dropped it) and the server's stop, with a
/// timeout that ends a phone gone quiet. T0 builds a tab's state only while a socket has that
/// tab open; the page closes its socket while it is hidden.
fn remote_session(ws: &mut Sealed, shared: &Shared, info: &Info, phone: u64) -> u16 {
    let Some(_slot) = Slot::take(&shared.remote_open, MAX_REMOTE) else {
        return 503;
    };
    let (Ok(sock_ev), Ok(wake)) = (KEvent::new(false), KEvent::new(false)) else {
        return 503;
    };
    info.stage.store(STAGE_SOCKET, Ordering::SeqCst);
    ws.set_max(proto::MAX_FRAME);
    let wake = Arc::new(wake);
    let tab = Arc::new(AtomicU8::new(proto::NO_TAB));
    let (tx, rx) = mpsc::sync_channel::<Arc<str>>(SUB_QUEUE);
    let sub = Sub {
        phone,
        tx,
        wake: wake.clone(),
        tab: tab.clone(),
    };
    info.remote.store(true, Ordering::SeqCst);
    if net::signal_on_rw(ws.get_ref(), &sock_ev).is_err()
        || shared.sub_reg.send(sub).is_err()
        || ws.code(200).is_err()
    {
        return 200;
    }
    note_seen(shared, phone);
    post_event(AppEvent::Deck(DeckEvent::Client(true)));
    log!("deck: remote connected");
    let end = remote_loop(ws, shared, [&sock_ev, &wake], &rx, &tab);
    tab.store(TAB_GONE, Ordering::SeqCst);
    if let Some(b) = end.bye() {
        let _ = ws.send(tungstenite::Message::Text(proto::bye(b).into()));
    }
    post_event(AppEvent::Deck(DeckEvent::Client(false)));
    log!("deck: remote disconnected ({})", end.name());
    200
}

/// Settings › Remote says when each phone was last here: written once a day at most.
fn note_seen(shared: &Shared, phone: u64) {
    const DAY: i64 = 24 * 60 * 60;
    let now = unix_now_ms() / 1000;
    let mut a = lock(&shared.auth);
    if current_key(&mut a)
        .phone(phone)
        .is_some_and(|p| now / DAY != p.seen / DAY)
    {
        change_key(shared, &mut a, |k| {
            for p in k.phones.iter_mut().filter(|p| p.number() == phone) {
                p.seen = now;
            }
        });
    }
}

fn remote_loop(
    ws: &mut Sealed,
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
    let send = |ws: &mut Sealed, pending: &mut usize, m: Message| match ws.send(m) {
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
                        Some(ClientMsg::Pic { id, pic }) => {
                            let m = [&id.to_le_bytes()[..], &picture(shared, &pic)].concat();
                            if let Err(end) = send(ws, &mut pending, Message::Binary(m.into())) {
                                return end;
                            }
                            None
                        }
                        None => {
                            log!("deck: remote message refused");
                            None
                        }
                    };
                    if let Some(r) = reply {
                        if let Err(end) = send(ws, &mut pending, Message::Text(r.into())) {
                            return end;
                        }
                    }
                }
            }
            WaitAny::Signaled(1) => loop {
                match rx.try_recv() {
                    Ok(m) => {
                        if let Err(end) = send(ws, &mut pending, Message::Text((&*m).into())) {
                            return end;
                        }
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    // T0 let go: this phone was removed, or it fell behind.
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

/// `Open::Mirror` (Step 9c): live screen mirroring on this connection's own thread. 403 while
/// "Allow screen mirroring" is off, 409 while another phone watches. The capture and the encoder
/// exist only inside the session; everything is released before the thread returns.
fn mirror_session(ws: &mut Sealed, shared: &Shared, info: &Info) -> u16 {
    if !shared.allow_mirror.load(Ordering::SeqCst) {
        return 403;
    }
    let Some(_slot) = Slot::take(&shared.mirror_open, MAX_MIRROR) else {
        return 409;
    };
    info.stage.store(STAGE_SOCKET, Ordering::SeqCst);
    ws.set_max(mirror::MAX_CONTROL);
    // A stop pressed while nobody watched does not end this session.
    shared.mirror_stop.reset();
    if ws.code(200).is_err() {
        return 200;
    }
    post_event(AppEvent::Deck(DeckEvent::Mirror(true)));
    let com = platform::ComMta::init();
    let reason = mirror_loop(ws, shared);
    platform::free_unused_libraries();
    drop(com);
    post_event(AppEvent::Deck(DeckEvent::Mirror(false)));
    log!("deck: mirror ended ({reason})");
    200
}

/// `Open::Audio` (Step 9c-audio): the PC's sound for the phone's speaker, on this connection's
/// own thread. Same fences as the mirror (403 while "Allow screen mirroring" is off, 409 for a
/// second listener). The loopback, the mute guard and COM exist only inside the session and are
/// released before the thread returns. `mute` mutes the PC's speakers from the first packet;
/// without it they are never touched.
fn audio_session(ws: &mut Sealed, shared: &Shared, info: &Info, mute: bool) -> u16 {
    if !shared.allow_mirror.load(Ordering::SeqCst) {
        return 403;
    }
    let Some(_slot) = Slot::take(&shared.audio_open, audio::MAX_AUDIO) else {
        return 409;
    };
    info.stage.store(STAGE_SOCKET, Ordering::SeqCst);
    ws.set_max(audio::MAX_CONTROL);
    if ws.code(200).is_err() {
        return 200;
    }
    post_event(AppEvent::Deck(DeckEvent::Audio(true)));
    let com = platform::ComMta::init();
    let (reason, failed) = audio_loop(ws, shared, mute);
    platform::free_unused_libraries();
    drop(com);
    if failed {
        let _ = ws.close(Some(tungstenite::protocol::CloseFrame {
            code: tungstenite::protocol::frame::coding::CloseCode::Error,
            reason: "".into(),
        }));
    }
    post_event(AppEvent::Deck(DeckEvent::Audio(false)));
    log!("deck: audio ended ({reason})");
    200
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
fn audio_loop(ws: &mut Sealed, shared: &Shared, mut want_mute: bool) -> (&'static str, bool) {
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
fn mirror_loop(ws: &mut Sealed, shared: &Shared) -> &'static str {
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
    use crate::store::deck_key::Phone;
    use seal::client::{connect, Refused};
    use std::path::PathBuf;
    use tungstenite::Message;

    /// The phone every test server knows.
    const PHONE: u64 = 0x0011_2233_4455_6677;
    const KEY: seal::PhoneKey = [7; 32];
    const REMOTE: &str = r#"{"open":"remote"}"#;
    const PAIR: &str = r#"{"open":"pair","pin":"246810"}"#;

    fn phone(id: u64) -> Phone {
        Phone {
            id: format!("{id:016x}"),
            key: "07".repeat(32),
            name: "iPhone".into(),
            paired: 1,
            seen: unix_now_ms() / 1000,
        }
    }

    fn cfg(key_dir: Option<PathBuf>) -> DeckConfig {
        DeckConfig {
            addr: Ipv4Addr::LOCALHOST,
            port: 0,
            auto_lan: false,
            adapter: String::new(),
            upload_dir: std::env::temp_dir().join("pilox-deck-test-uploads"),
            upload_cap: 200_000,
            shared: Vec::new(),
            key: DeckKey {
                pin: "246810".into(),
                phones: vec![phone(PHONE)],
                rev: 1,
            },
            key_dir,
            watch: false,
            allow_mirror: true,
            monitor: 0,
            ask: |a| a.answer(PairAnswer::Allow),
        }
    }

    fn start() -> Server {
        Server::start(cfg(None)).unwrap()
    }

    fn folder(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("pilox-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    /// One plain request: the head and the body of the answer.
    fn get(port: u16, req: &str) -> (String, Vec<u8>) {
        let mut c = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        c.write_all(req.as_bytes()).unwrap();
        let mut all = Vec::new();
        let _ = c.read_to_end(&mut all);
        let at = all.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
        let body = all.split_off(at);
        (String::from_utf8(all).unwrap(), body)
    }

    fn status(port: u16, req: &str) -> u16 {
        get(port, req).0[9..12].parse().unwrap()
    }

    fn path(p: &str) -> String {
        format!("GET {p} HTTP/1.1\r\n\r\n")
    }

    fn open(s: &Server, what: &str) -> Result<Sealed, Refused> {
        connect(s.port(), PHONE, &KEY, what).map(|(c, _)| c)
    }

    /// Why the PC did not open it.
    fn refused(s: &Server, what: &str) -> Refused {
        open(s, what).map(|_| ()).expect_err(what)
    }

    fn pair_with(s: &Server, what: &str) -> Result<serde_json::Value, u16> {
        match connect(s.port(), seal::NOBODY, &[0; 32], what) {
            Ok((_, first)) => Ok(first),
            Err(Refused::Code(c)) => Err(c),
            Err(e) => panic!("{e:?}"),
        }
    }

    fn say(ws: &mut Sealed, m: &str) {
        ws.send(Message::Text(m.into())).unwrap();
    }

    /// The next text message, or None once the PC closed.
    fn next(ws: &mut Sealed) -> Option<String> {
        loop {
            match ws.read() {
                Ok(Message::Text(t)) => return Some(t.to_string()),
                Ok(Message::Close(_)) | Err(_) => return None,
                Ok(_) => {}
            }
        }
    }

    /// A Remote socket that has said hello.
    fn remote(s: &Server) -> Sealed {
        let mut ws = open(s, REMOTE).unwrap();
        say(
            &mut ws,
            &format!(r#"{{"t":"hello","v":{}}}"#, proto::VERSION),
        );
        assert!(next(&mut ws).unwrap().contains("welcome"));
        ws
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
    fn response_heads() {
        let h = response_head(404, "text/plain", 4, &[]);
        assert!(h.starts_with("HTTP/1.1 404 Not Found\r\n"));
        assert!(h.contains("Content-Length: 4\r\n"));
        assert!(h.contains("Connection: close\r\n"));
        assert!(h.ends_with("\r\n\r\n"));
        let h = response_head(200, "a/b", 0, &[("X-A", "1")]);
        assert!(h.contains("X-A: 1\r\n"));
    }

    #[test]
    fn saved_port_first_then_one_the_os_picks() {
        // A free port is kept: the phone's saved address stays the same.
        let free = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = free.local_addr().unwrap().port();
        drop(free);
        let s = Server::start(DeckConfig { port, ..cfg(None) }).unwrap();
        assert_eq!(s.port(), port);
        // Taken (by that server now): the next start still comes up, on another port.
        let other = Server::start(DeckConfig { port, ..cfg(None) }).unwrap();
        assert_ne!(other.port(), port);
        assert_ne!(other.port(), 0);
        assert_eq!(status(other.port(), &path("/")), 200, "the fallback serves");
    }

    #[test]
    fn stops_promptly_with_an_idle_client() {
        let s = start();
        let port = s.port();
        // A client that never sends a request: its thread sits in a 15 s read.
        let idle = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        // Another opened the WebSocket and then says nothing.
        let quiet = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        let quiet = tungstenite::client(format!("ws://127.0.0.1:{port}/ws"), quiet).unwrap();
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(lock(&s.conns).len(), 2, "accepted through the event wait");
        let t = Instant::now();
        drop(s);
        assert!(t.elapsed() < Duration::from_secs(1), "{:?}", t.elapsed());
        assert!(
            TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_err(),
            "listener closed"
        );
        drop((idle, quiet));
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
        let s = start();
        // Paired phones in the middle of an upload hold every slot.
        let dir = &s.shared.cfg.upload_dir;
        let busy: Vec<_> = (0..MAX_CONNS)
            .map(|_| open(&s, r#"{"open":"upload","name":"slot.bin","size":500}"#).unwrap())
            .collect();
        // Refused at the door: 503, or a reset when the request was still on its way to it.
        let mut c = TcpStream::connect((Ipv4Addr::LOCALHOST, s.port())).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let _ = c.write_all(path("/").as_bytes());
        let mut answer = Vec::new();
        let _ = c.read_to_end(&mut answer);
        assert!(answer.is_empty() || answer.starts_with(b"HTTP/1.1 503"));
        for mut c in busy {
            let piece = Message::Binary(vec![1; 500].into());
            c.send(piece).unwrap();
            assert!(next(&mut c).unwrap().contains("200"), "none was cut off");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn silent_strangers_do_not_keep_a_phone_out() {
        let s = start();
        let p = s.port();
        // More connections than there are slots, none of which ever finishes: half a request,
        // or a WebSocket that never says who it is.
        let idle: Vec<_> = (0..MAX_CONNS + 2)
            .map(|i| {
                let mut c = TcpStream::connect((Ipv4Addr::LOCALHOST, p)).unwrap();
                if i % 2 == 0 {
                    let _ = c.write_all(b"GET / HT");
                    (Some(c), None)
                } else {
                    (
                        None,
                        tungstenite::client(format!("ws://127.0.0.1:{p}/ws"), c).ok(),
                    )
                }
            })
            .collect();
        std::thread::sleep(Duration::from_millis(150));
        for _ in 0..3 {
            assert_eq!(status(p, &path("/")), 200);
            drop(remote(&s));
        }
        assert!(
            eventually(|| lock(&s.conns).len() <= 2 * MAX_CONNS + 3),
            "their threads end"
        );
        drop(idle);
    }

    /// Anybody may read the page; nothing else is there, and nothing is taken.
    #[test]
    fn plain_http_serves_the_page_and_nothing_else() {
        let s = start();
        let p = s.port();
        for a in &ASSETS {
            let (head, body) = get(p, &path(a.path));
            assert!(head.starts_with("HTTP/1.1 200"), "{} {head}", a.path);
            assert!(head.contains(&format!("Content-Type: {}", a.mime)));
            assert!(head.contains("Cache-Control: no-cache"));
            assert_eq!(body, a.body, "{}", a.path);
            let html = a.mime.starts_with("text/html");
            assert_eq!(head.contains("Content-Security-Policy"), html);
            if html {
                assert!(head.contains(&format!("connect-src 'self' ws://127.0.0.1:{p}")));
                assert!(head.contains("X-Frame-Options: DENY"));
            }
            // The phone's copy is current: 304 and no body. A stale one gets the file again.
            let ask = |tag: &str| {
                let line = format!("HTTP/1.1\r\nIf-None-Match: {tag}\r\n");
                get(p, &path(a.path).replace("HTTP/1.1\r\n", &line))
            };
            let (head, body) = ask(&a.etag());
            assert!(
                head.starts_with("HTTP/1.1 304") && body.is_empty(),
                "{head}"
            );
            assert!(ask("\"0\"").0.starts_with("HTTP/1.1 200"));
        }
        let tags: std::collections::HashSet<_> = ASSETS.iter().map(|a| a.hash).collect();
        assert_eq!(tags.len(), ASSETS.len());
        for gone in [
            "/00112233445566778899aabbccddeeff/",
            "/art",
            "/upload",
            "/file/1",
            "/ws/remote",
            "/api/media/next",
            "/index.html",
        ] {
            assert_eq!(status(p, &path(gone)), 404, "{gone}");
        }
        assert_eq!(status(p, &path("/sw.js?x=1")), 400, "no query strings");
        let post = "POST /pair HTTP/1.1\r\nContent-Length: 6\r\n\r\n246810";
        assert_eq!(status(p, post), 405);
        assert_eq!(status(p, &path("/ws")), 400, "not a WebSocket");
    }

    #[test]
    fn another_name_for_this_pc_is_refused() {
        let s = start();
        let p = s.port();
        let get = |path: &str, host: &str, more: &str| {
            status(
                p,
                &format!("GET {path} HTTP/1.1\r\nHost: {host}\r\n{more}\r\n"),
            )
        };
        let own = format!("127.0.0.1:{p}");
        let evil = format!("evil.example:{p}");
        assert_eq!((get("/", &own, ""), get("/", &evil, "")), (200, 400));
        // Another site's page cannot open a connection either.
        let ws = "Upgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n";
        let from = |o: &str| get("/ws", &own, &format!("Origin: http://{o}\r\n{ws}"));
        assert_eq!(from(&evil), 400);
        assert_eq!(from("127.0.0.1:1"), 400);
    }

    #[test]
    fn only_a_paired_phones_own_key_opens_a_connection() {
        let s = start();
        drop(remote(&s));
        let p = s.port();
        let all = [
            REMOTE,
            r#"{"open":"pad"}"#,
            r#"{"open":"mirror"}"#,
            r#"{"open":"audio"}"#,
            r#"{"open":"upload","name":"a","size":1}"#,
            r#"{"open":"file","id":1}"#,
        ];
        for what in all {
            // Another phone's id, this one's id with another key: told apart by nothing.
            let e = connect(p, PHONE + 1, &KEY, what).map(|_| ()).unwrap_err();
            assert_eq!(e, Refused::Closed(true), "{what}");
            let e = connect(p, PHONE, &[8; 32], what).map(|_| ()).unwrap_err();
            assert_eq!(e, Refused::Closed(true), "{what}");
            // Somebody who only says that they want to pair gets nothing but that.
            assert_eq!(pair_with(&s, what), Err(400), "{what}");
        }
        assert_eq!(refused(&s, PAIR), Refused::Code(400), "it is paired");
        assert_eq!(refused(&s, r#"{"open":"shell"}"#), Refused::Closed(false));
    }

    /// Records everything between a phone and the PC, as somebody on the Wi-Fi would: nothing
    /// that was said, sent or typed can be read, and playing it back does nothing.
    #[test]
    fn what_is_recorded_on_the_wifi_says_nothing() {
        let dir = folder("sniffed");
        let s = Server::start(DeckConfig {
            upload_dir: dir.clone(),
            ..cfg(None)
        })
        .unwrap();
        let pc = s.port();
        let tap = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = tap.local_addr().unwrap().port();
        // One recording per connection and direction.
        type Tape = Arc<Mutex<Vec<u8>>>;
        let heard: Arc<Mutex<Vec<[Tape; 2]>>> = Arc::default();
        let rec = heard.clone();
        std::thread::spawn(move || {
            while let Ok((mut phone, _)) = tap.accept() {
                let mut to = TcpStream::connect((Ipv4Addr::LOCALHOST, pc)).unwrap();
                // The Host the PC expects is its own.
                let mut head = [0u8; 2048];
                let n = phone.read(&mut head).unwrap();
                let text = String::from_utf8_lossy(&head[..n]).into_owned();
                let text = text.replace(&format!(":{port}"), &format!(":{pc}"));
                to.write_all(text.as_bytes()).unwrap();
                let tapes: [Tape; 2] = Default::default();
                lock(&rec).push(tapes.clone());
                for (mut a, mut b, i) in [
                    (phone.try_clone().unwrap(), to.try_clone().unwrap(), 0),
                    (to, phone, 1),
                ] {
                    let tape = tapes[i].clone();
                    std::thread::spawn(move || {
                        let mut buf = [0u8; 4096];
                        while let Ok(n @ 1..) = a.read(&mut buf) {
                            lock(&tape).extend_from_slice(&buf[..n]);
                            if b.write_all(&buf[..n]).is_err() {
                                break;
                            }
                        }
                        let _ = b.shutdown(Shutdown::Both);
                    });
                }
            }
        });
        let (_, paired) = connect(port, seal::NOBODY, &[0; 32], PAIR).unwrap();
        let id = paired["id"].as_str().unwrap().to_owned();
        let key = paired["key"].as_str().unwrap().to_owned();
        let secret = Phone {
            key: key.clone(),
            ..phone(1)
        }
        .secret()
        .unwrap();
        let n = u64::from_str_radix(&id, 16).unwrap();
        let (mut ws, _) = connect(port, n, &secret, REMOTE).unwrap();
        say(
            &mut ws,
            &format!(r#"{{"t":"hello","v":{}}}"#, proto::VERSION),
        );
        assert!(next(&mut ws).unwrap().contains("welcome"));
        say(
            &mut ws,
            r#"{"t":"cmd","id":1,"op":"key/type","arg":"my password"}"#,
        );
        assert_eq!(next(&mut ws), Some(proto::ack(1, 200)));
        let up = r#"{"open":"upload","name":"letter.txt","size":11}"#;
        let (mut f, _) = connect(port, n, &secret, up).unwrap();
        f.send(Message::Binary(b"dear friend".to_vec().into()))
            .unwrap();
        assert!(next(&mut f).unwrap().contains("letter.txt"));
        assert_eq!(
            std::fs::read(dir.join("letter.txt")).unwrap(),
            b"dear friend"
        );

        // A phone's frames are masked with a mask that is sent along: taken off, as anybody can.
        let unmask = |b: &[u8]| {
            let (mut out, mut at) = (Vec::new(), 0);
            while at + 6 <= b.len() {
                let (n, head) = match b[at + 1] & 127 {
                    126 => (usize::from(b[at + 2]) << 8 | usize::from(b[at + 3]), 4),
                    n => (usize::from(n), 2),
                };
                let (mask, data) = b[at + head..].split_at(4);
                let data = data.iter().take(n).enumerate();
                out.extend(data.map(|(i, x)| x ^ mask[i % 4]));
                at += head + 4 + n;
            }
            out
        };
        let tapes: Vec<_> = lock(&heard)
            .iter()
            .map(|[a, b]| (lock(a).clone(), lock(b).clone()))
            .collect();
        assert_eq!(tapes.len(), 3);
        let from_phone = tapes[2].0.clone();
        let mut said: Vec<Vec<u8>> = Vec::new();
        for (a, b) in tapes {
            said.extend([unmask(&a), a, b]);
        }
        let has = |word: &[u8]| {
            said.iter()
                .any(|h| h.windows(word.len()).any(|w| w == word))
        };
        assert!(has(&n.to_be_bytes()), "the phone's id is said in the open");
        for word in [
            "246810",
            &key,
            "my password",
            "key/type",
            "letter.txt",
            "dear friend",
            "welcome",
            "remote\"",
            "\"code\"",
            "ack",
        ] {
            assert!(!has(word.as_bytes()), "{word} can be read");
        }
        assert!(!has(&secret), "the phone's key");
        // The upload's own bytes again, from the first to the last: the PC takes none of them.
        let phones = || lock(&s.shared.auth).key.phones.len();
        let before = phones();
        let again = TcpStream::connect((Ipv4Addr::LOCALHOST, pc)).unwrap();
        again
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let url = format!("ws://127.0.0.1:{pc}/ws");
        let (mut again, _) = tungstenite::client(url, again).unwrap();
        let again = again.get_mut();
        let _ = again.write_all(&from_phone);
        let mut out = Vec::new();
        let _ = again.read_to_end(&mut out);
        assert_eq!(phones(), before);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        drop(s);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pairing_gives_each_phone_a_key_and_locks_after_five() {
        let dir = folder("deck-pair");
        // The first start of a fresh folder: no phones, the saved PIN is made here.
        let mut c = cfg(Some(dir.clone()));
        c.key = deck_key::load_or_create(&dir).unwrap();
        let pin = c.key.pin.clone();
        let mut s = Server::start(c).unwrap();
        let with = |pin: &str| format!(r#"{{"open":"pair","pin":"{pin}"}}"#);
        let enter = |v: &serde_json::Value| {
            let id = u64::from_str_radix(v["id"].as_str().unwrap(), 16).unwrap();
            let k = deck_key::load_or_create(&dir).unwrap();
            connect(
                s.port(),
                id,
                &k.phone(id).unwrap().secret().unwrap(),
                REMOTE,
            )
            .map(|_| id)
        };
        let a = pair_with(&s, &with(&pin)).unwrap();
        let b = pair_with(&s, &with(&pin)).unwrap();
        assert!(a["key"] != b["key"] && a["id"] != b["id"]);
        let (ida, idb) = (enter(&a).unwrap(), enter(&b).unwrap());
        let saved = deck_key::load_or_create(&dir).unwrap();
        assert_eq!(saved.phones.len(), 2);
        // The same phone again takes its own place.
        let again = format!(
            r#"{{"open":"pair","pin":"{pin}","old":"{}"}}"#,
            b["id"].as_str().unwrap()
        );
        let b2 = pair_with(&s, &again).unwrap();
        let idb2 = enter(&b2).unwrap();
        assert_ne!(idb, idb2);
        let saved = deck_key::load_or_create(&dir).unwrap();
        assert!(saved.phones.len() == 2 && saved.phone(idb).is_none());

        let bad = if pin == "000000" { "111111" } else { "000000" };
        for wrong in [bad, "12345", "", "x"] {
            assert_eq!(pair_with(&s, &with(wrong)), Err(401));
        }
        assert_eq!(pair_with(&s, &with(bad)), Err(429));
        assert_eq!(
            pair_with(&s, &with(&pin)),
            Err(429),
            "locked, and another PIN"
        );
        let saved = deck_key::load_or_create(&dir).unwrap();
        assert_ne!(saved.pin, pin);
        assert_eq!(saved.phones.len(), 2, "the paired ones stay");
        assert!(enter(&a).is_ok());
        // T0 hands the new PIN back (DeckEvent::Key): the lockout holds.
        s.set_key(saved.clone());
        assert_eq!(pair_with(&s, &with(&saved.pin)), Err(429), "still locked");
        // The owner's New code starts over; an older key that arrives late changes nothing.
        let k = deck_key::update(Some(&dir), &saved, |k| k.pin = "135790".into());
        s.set_key(k);
        s.new_code();
        s.set_key(saved);
        assert!(pair_with(&s, &with("135790")).is_ok());
        assert!(s.key().phone(ida).is_some());
        drop(s);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The right PIN is not enough: pairing has to be open and the owner has to say yes.
    #[test]
    fn a_phone_needs_the_owners_yes() {
        // Closed: the PIN is not even looked at, so it cannot be guessed.
        let s = start();
        s.shared.pair_until.store(0, Ordering::SeqCst);
        for _ in 0..8 {
            assert_eq!(pair_with(&s, &PAIR.replace("246810", "000000")), Err(403));
        }
        assert_eq!(pair_with(&s, PAIR), Err(403));
        s.open_pairing();
        assert!(pair_with(&s, PAIR).is_ok(), "no wrong PIN was counted");

        let asked = |answer: fn(Arc<PairAsk>)| {
            Server::start(DeckConfig {
                ask: answer,
                ..cfg(None)
            })
            .unwrap()
        };
        // No: whoever it was knows the PIN, so there is a new one.
        let s = asked(|a| a.answer(PairAnswer::Deny));
        assert_eq!(pair_with(&s, PAIR), Err(409));
        assert_eq!(pair_with(&s, PAIR), Err(401), "the old PIN is gone");
        // The card was closed: the same phone may ask again.
        let s = asked(|a| a.answer(PairAnswer::Later));
        for _ in 0..2 {
            assert_eq!(pair_with(&s, PAIR), Err(409));
        }
        assert_eq!(lock(&s.shared.auth).key.phones.len(), 1, "no key was made");
        // A full list.
        let mut c = cfg(None);
        c.key.phones = (1..=deck_key::MAX_PHONES as u64).map(phone).collect();
        let s = Server::start(c).unwrap();
        assert_eq!(pair_with(&s, PAIR), Err(423));
    }

    #[test]
    fn stopping_does_not_wait_for_the_owner() {
        let s = Server::start(DeckConfig {
            ask: |_| {},
            ..cfg(None)
        })
        .unwrap();
        let p = s.port();
        let first = std::thread::spawn(move || {
            connect(p, seal::NOBODY, &[0; 32], PAIR)
                .map(|_| ())
                .unwrap_err()
        });
        assert!(eventually(
            || s.shared.pair_asking.load(Ordering::SeqCst) == 1
        ));
        // A second phone does not queue behind it.
        assert_eq!(pair_with(&s, PAIR), Err(409));
        let t = Instant::now();
        drop(s);
        assert!(t.elapsed() < Duration::from_secs(1), "{:?}", t.elapsed());
        let _ = first.join().unwrap();
    }

    #[test]
    fn a_removed_phone_is_out_at_once_and_the_others_stay() {
        const OTHER: u64 = 42;
        let mut c = cfg(None);
        c.key.phones.push(phone(OTHER));
        c.upload_dir = folder("removed");
        let dir = c.upload_dir.clone();
        let mut s = Server::start(c).unwrap();
        let mut ws = remote(&s);
        let up = r#"{"open":"upload","name":"half.bin","size":9}"#;
        let (mut half, mut pad) = (
            open(&s, up).unwrap(),
            open(&s, r#"{"open":"pad"}"#).unwrap(),
        );
        let (mut stays, _) = connect(s.port(), OTHER, &KEY, r#"{"open":"pad"}"#).unwrap();
        assert!(eventually(|| s.has_tab(Tab::Home) || s.subs.len() == 1));
        let mut k = s.key().clone();
        k.remove(PHONE);
        k.rev += 1;
        s.set_key(k);
        assert_eq!(next(&mut ws), Some(proto::bye(Bye::Unpaired)));
        assert_eq!(next(&mut ws), None);
        // What else it had open is cut off, a file it was sending leaves nothing.
        assert_eq!((next(&mut pad), next(&mut half)), (None, None));
        assert!(eventually(|| std::fs::read_dir(&dir).unwrap().count() == 0));
        assert_eq!(refused(&s, REMOTE), Refused::Closed(true));
        // The other phone notices nothing.
        stays.send(Message::Ping(vec![1].into())).unwrap();
        assert!(matches!(stays.read(), Ok(Message::Pong(_))));
        assert!(connect(s.port(), OTHER, &KEY, REMOTE).is_ok());
        assert!(eventually(
            || s.shared.remote_open.load(Ordering::SeqCst) == 0
        ));
        drop(s);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_phones_last_visit_is_noted_once_a_day() {
        let mut c = cfg(None);
        c.key.phones[0].seen = 5;
        let s = Server::start(c).unwrap();
        let seen = || {
            let a = lock(&s.shared.auth);
            (a.key.phones[0].seen, a.key.rev)
        };
        drop(remote(&s));
        let first = seen();
        assert!(first.0 > 5 && first.1 == 2);
        drop(remote(&s));
        assert_eq!(seen(), first);
    }

    #[test]
    fn mirror_and_sound_are_refused_when_disabled_or_taken() {
        // No case opens a capture or the loopback: the checks come first.
        let mut c = cfg(None);
        c.allow_mirror = false;
        let s = Server::start(c).unwrap();
        let (mirror, sound) = (r#"{"open":"mirror"}"#, r#"{"open":"audio","mute":true}"#);
        assert_eq!(refused(&s, mirror), Refused::Code(403), "off in Settings");
        assert_eq!(refused(&s, sound), Refused::Code(403));
        s.set_mirror_allowed(true);
        // Another phone watches or listens: its slot is taken, the other one is not.
        s.shared.mirror_open.store(MAX_MIRROR, Ordering::SeqCst);
        assert_eq!(refused(&s, mirror), Refused::Code(409), "a second viewer");
        s.shared.mirror_open.store(0, Ordering::SeqCst);
        s.shared
            .audio_open
            .store(audio::MAX_AUDIO, Ordering::SeqCst);
        assert_eq!(refused(&s, sound), Refused::Code(409), "a second listener");
        s.shared.audio_open.store(0, Ordering::SeqCst);
        s.set_mirror_allowed(false);
        assert_eq!(refused(&s, mirror), Refused::Code(403), "turned off again");
    }

    #[test]
    fn island_stop_is_counted() {
        let s = start();
        assert_eq!(s.shared.mirror_stops.load(Ordering::SeqCst), 0);
        s.stop_mirror();
        s.stop_mirror();
        assert_eq!(s.shared.mirror_stops.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn pictures_come_on_the_remote_socket() {
        let s = start();
        let mut ws = remote(&s);
        let mut ask = |id: u32, op: &str, arg: &str| {
            say(
                &mut ws,
                &format!(r#"{{"t":"pic","id":{id},"op":"{op}","arg":"{arg}"}}"#),
            );
            match ws.read() {
                Ok(Message::Binary(b)) => {
                    assert_eq!(b[..4], id.to_le_bytes());
                    b[4..].to_vec()
                }
                other => panic!("{other:?}"),
            }
        };
        assert!(ask(1, "art", "1").is_empty(), "no cover yet");
        let bmp = remote::art_bmp(&[9u8; 4 * 4 * 4], 4).unwrap();
        s.set_art(Some((3, Arc::from(bmp.clone()))));
        assert_eq!(ask(2, "art", "3"), bmp);
        assert!(ask(3, "art", "2").is_empty(), "an old generation");
        assert!(ask(4, "icon", "0011aabb").is_empty(), "no such app");
    }

    #[test]
    fn uploads_name_their_files_mark_them_and_fail_whole() {
        let dir = folder("upload-test");
        let mut c = cfg(None);
        c.upload_dir = dir.clone();
        let s = Server::start(c).unwrap();
        let what = |name: &str, size: usize| {
            serde_json::json!({ "open": "upload", "name": name, "size": size }).to_string()
        };
        let put = |name: &str, data: &[u8]| {
            let mut ws = open(&s, &what(name, data.len())).unwrap();
            for piece in data.chunks(files::PIECE) {
                ws.send(Message::Binary(piece.to_vec().into())).unwrap();
            }
            let v: serde_json::Value = serde_json::from_str(&next(&mut ws).unwrap()).unwrap();
            assert_eq!(v["code"], 200);
            v["name"].as_str().unwrap().to_owned()
        };
        let big: Vec<u8> = (0..150_000u32).map(|i| (i * 7) as u8).collect();
        assert_eq!(put("a.txt", b"hello"), "a.txt");
        assert_eq!(put("a.txt", &big), "a (2).txt");
        assert_eq!(put("empty.txt", b""), "empty.txt");
        assert_eq!(std::fs::read(dir.join("a (2).txt")).unwrap(), big);
        // Each received file carries the Internet zone, like a browser download.
        let zone = std::fs::read_to_string(dir.join("a.txt:Zone.Identifier")).unwrap();
        assert!(zone.contains("ZoneId=3"), "{zone}");
        let count = || std::fs::read_dir(&dir).unwrap().count();
        assert_eq!(count(), 3);
        // One that breaks off, or sends more than it said, leaves nothing.
        let mut ws = open(&s, &what("b.txt", 10)).unwrap();
        ws.send(Message::Binary(vec![1; 5].into())).unwrap();
        drop(ws);
        assert!(eventually(|| count() == 3));
        let mut ws = open(&s, &what("c.txt", 10)).unwrap();
        ws.send(Message::Binary(vec![1; 11].into())).unwrap();
        assert_eq!(next(&mut ws).as_deref(), Some(r#"{"code":400}"#));
        // Refused before a byte of it: too large, or a name that is a path.
        assert_eq!(refused(&s, &what("d.txt", 200_001)), Refused::Code(413));
        for bad in [
            "../x.txt",
            "C:\\x.txt",
            "\\\\host\\share\\x.txt",
            "CON.txt",
            "",
        ] {
            assert_eq!(refused(&s, &what(bad, 1)), Refused::Code(400), "{bad}");
        }
        assert_eq!(count(), 3);
        drop(s);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn offered_files_reach_the_phone_whole() {
        let dir = folder("offer-test");
        std::fs::create_dir_all(&dir).unwrap();
        let big: Vec<u8> = (0..200_000u32).map(|i| (i * 13) as u8).collect();
        let offer = |id: u32, name: &str, data: &[u8]| {
            let path = dir.join(name);
            std::fs::write(&path, data).unwrap();
            SharedFile {
                id,
                name: name.into(),
                path,
                bytes: data.len() as u64,
            }
        };
        let s = start();
        s.set_shared(vec![
            offer(1, "r\u{e9}sum\u{e9}.pdf", &big),
            offer(2, "none.txt", b""),
        ]);
        for (id, name, data) in [(1, "r\u{e9}sum\u{e9}.pdf", &big[..]), (2, "none.txt", b"")] {
            let what = format!(r#"{{"open":"file","id":{id}}}"#);
            let (mut ws, first) = connect(s.port(), PHONE, &KEY, &what).unwrap();
            assert_eq!(first["name"], name);
            assert_eq!(first["bytes"], data.len());
            let mut got = Vec::new();
            while let Ok(Message::Binary(b)) = ws.read() {
                got.extend_from_slice(&b);
            }
            assert!(got == data, "{name}: {} bytes", got.len());
        }
        std::fs::remove_file(dir.join("none.txt")).unwrap();
        for id in [2, 3, 0] {
            let what = format!(r#"{{"open":"file","id":{id}}}"#);
            assert_eq!(
                refused(&s, &what),
                Refused::Code(404),
                "gone or never offered"
            );
        }
        s.set_shared(Vec::new());
        assert_eq!(refused(&s, r#"{"open":"file","id":1}"#), Refused::Code(404));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tab_scoped_state_commands_and_goodbyes() {
        let mut s = start();
        let mut ws = open(&s, REMOTE).unwrap();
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
        // Garbage is ignored, not answered; the socket stays up.
        say(&mut ws, "not json");
        say(&mut ws, r#"{"t":"ping"}"#);
        assert_eq!(next(&mut ws).as_deref(), Some(proto::PONG));
        drop(ws);
        assert!(
            eventually(|| !s.has_tab(Tab::Home)),
            "an ended socket costs nothing"
        );
    }

    #[test]
    fn version_hello_first_and_turning_off() {
        let s = start();
        let mut old = open(&s, REMOTE).unwrap();
        say(&mut old, r#"{"t":"hello","v":9}"#);
        assert_eq!(next(&mut old), Some(proto::bye(Bye::Version)));
        let mut rude = open(&s, REMOTE).unwrap();
        say(&mut rude, r#"{"t":"sub","tab":"home"}"#);
        assert_eq!(next(&mut rude), None, "hello comes first");
        assert!(eventually(
            || s.shared.remote_open.load(Ordering::SeqCst) == 0
        ));
        let mut ws = remote(&s);
        let busy: Vec<_> = (1..MAX_REMOTE).map(|_| remote(&s)).collect();
        assert_eq!(refused(&s, REMOTE), Refused::Code(503), "slots are capped");
        let t = Instant::now();
        drop(s);
        assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
        assert_eq!(next(&mut ws), Some(proto::bye(Bye::Off)));
        drop(busy);
    }

    #[test]
    fn transfer_commands_answer_on_the_socket() {
        let mut s = start();
        let mut ws = remote(&s);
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
