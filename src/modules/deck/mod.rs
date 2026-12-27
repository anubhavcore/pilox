//! PC Deck, the phone remote (ARCHITECTURE §9.4, Phase 8, Step 9a): Pilox Remote, a phone app
//! served from Pilox over plain HTTP on this PC's LAN address (or a typed one; loopback for
//! scripted runs). Only the page itself is plain; all it says and gets is sealed (`seal.rs`) with a
//! key that each paired phone has for itself.
//!
//! Step 9a: the LAN address comes from the best ranked adapter (`platform::net::rank_adapters`,
//! virtual adapters never win) or the one the owner picked; a 6-digit PIN and the paired phones
//! live in deck.key (`store::deck_key`); "/pair" trades the PIN, and the owner's yes on the
//! island, for the phone's key. The Settings › Remote card and the island's Deck tab show the
//! same QR code, PIN and status from this module.
//!
//! Cold tier: nothing exists while it is off (the default, every start). On: T2 starts the
//! server (`server.rs`: an accept thread and up to `server::MAX_CONNS` connection threads); it
//! stays on until the owner turns it off, or, with "Turn off when idle", after 10 minutes
//! without a request while no phone is connected: T2 drops it (listener closed, threads
//! joined). The security-critical parsing is pure (`http.rs`, `seal.rs`, `proto.rs`,
//! `trackpad.rs`, `mirror.rs`) and unit tested.
//!
//! Step 9c: screen mirroring (`Open::Mirror`; one viewer, only while "Allow screen
//! mirroring" is on). The capture and the JPEG encoder exist only while a phone watches, on
//! that connection's thread; nothing of it runs or stays resident otherwise.

pub mod apps;
pub mod audio;
pub mod files;
pub mod http;
pub mod mirror;
pub mod mixer;
pub mod pairing;
pub mod proto;
pub mod qr;
pub mod remote;
pub mod seal;
pub mod server;
pub mod system;
pub mod trackpad;
pub mod transfer;

use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::Arc;

use windows::core::Result;

use crate::event::AppEvent;
use crate::platform::firewall::{AllowOutcome, FwStatus};
use crate::platform::net::{Adapter, Category};
use crate::store::deck_key::DeckKey;

use pairing::PairAsk;

use super::{Ctx, Module, ModuleId};

/// With "Turn off when idle": off after this long without a request while no phone is
/// connected.
pub const IDLE_MS: u32 = 10 * 60 * 1000;
/// Default upload cap (settings.json `deck.upload_cap_mb`).
pub const DEFAULT_UPLOAD_CAP_MB: u32 = 512;
/// Files offered to the phone at once (picked in Settings › Remote or shared from the shelf):
/// capped.
pub const MAX_SHARED: usize = 64;
/// settings.json `deck.port` by default (Pilox Remote Phase 1): below the dynamic range
/// (49152+), where outgoing connections and Hyper-V's reservations land, so it is rarely
/// taken.
pub const PREFERRED_PORT: u16 = 47820;

/// A file the owner offers to the phone: its id (`/file/<id>`, never reused in a run), its name
/// and size (what the phone sees) and its path (never sent, never logged).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SharedFile {
    pub id: u32,
    pub name: String,
    pub path: PathBuf,
    pub bytes: u64,
}

/// What T2 needs to start the server.
#[derive(Clone, Debug)]
pub struct DeckConfig {
    pub addr: Ipv4Addr,
    /// The port to try first (settings.json `deck.port`); when it cannot be bound, a port the
    /// OS picks. 0: the OS picks (scripted runs, so a test never depends on a free port).
    pub port: u16,
    /// The owner's own start (not a test): T2 binds the chosen adapter's LAN address when its
    /// network is not Public (`choose_adapter`). `addr` is then ignored.
    pub auto_lan: bool,
    /// settings.json `deck.adapter`: "auto" or a saved adapter.
    pub adapter: String,
    pub upload_dir: PathBuf,
    pub upload_cap: u64,
    /// Capped at MAX_SHARED.
    pub shared: Vec<SharedFile>,
    /// Filled by T2 from deck.key before the start.
    pub key: DeckKey,
    /// Where deck.key lives (the PIN is rotated there after a pairing lockout).
    pub key_dir: Option<PathBuf>,
    /// Report address changes while it runs (the owner's start).
    pub watch: bool,
    /// Settings › Remote "Allow screen mirroring" (Step 9c).
    pub allow_mirror: bool,
    /// The island's monitor (HMONITOR as isize; 0 for the primary): what a phone mirrors.
    pub monitor: isize,
    /// Asks the owner about a phone with the right PIN: `ask_on_island`, or a test's own answer.
    pub ask: fn(Arc<PairAsk>),
}

/// The owner is asked on the island's card (T0 answers).
pub fn ask_on_island(a: Arc<PairAsk>) {
    crate::event::post_event(AppEvent::Deck(DeckEvent::PairAsk(a)));
}

/// The adapters, the one in use and the firewall, as Settings › Remote shows them (T2 reads).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RemoteStatus {
    /// Ranked, at most `platform::net::MAX_ADAPTERS`.
    pub adapters: Vec<Adapter>,
    pub chosen: Option<usize>,
    pub firewall: Option<FwStatus>,
}

impl RemoteStatus {
    pub fn adapter(&self) -> Option<&Adapter> {
        self.chosen.and_then(|i| self.adapters.get(i))
    }
}

#[derive(Debug)]
pub enum DeckEvent {
    /// T2 started the server (owned by T0 until it is handed back to T2 to stop).
    Started(Box<server::Server>),
    /// Binding failed (the OS error code).
    Failed(i32),
    /// T2 did not start it: the network is Public, or there is none.
    Network(NetChoice),
    /// A phone's WebSocket opened (true) or closed.
    Client(bool),
    /// A request was served (throttled to one per 30 s).
    Activity,
    /// An upload finished: the saved file's name (shown, never logged) and size.
    Uploaded { name: String, bytes: u64 },
    /// An upload was refused or broke off.
    UploadFailed,
    /// A newer key is in force: a phone was paired, removed or seen again, or the PIN was
    /// replaced after a pairing lockout.
    Key(DeckKey),
    /// The owner's New code (T2).
    NewCode(DeckKey),
    /// This Windows has no ChaCha20-Poly1305: the remote does not start without it.
    NoCipher,
    /// The key file as it is (T2, for the card while the remote is off).
    KeyRead(DeckKey),
    /// A phone gave the right PIN: its connection thread waits for the owner's answer.
    PairAsk(Arc<PairAsk>),
    /// That phone waits no longer (the time was up, or the remote stopped).
    PairOver(Arc<PairAsk>),
    /// An IPv4 address appeared or went away (system callback thread).
    NetChanged,
    /// T2 read the adapters and the firewall.
    Status(RemoteStatus),
    /// The Allow in Firewall command finished.
    FirewallAllow(AllowOutcome),
    /// The mirror's connection thread asks T0 for the monitor's capture item (the cached one,
    /// `platform::mirror::CachedItem`); T0 answers on the channel.
    MirrorItem(
        isize,
        std::sync::mpsc::SyncSender<Option<crate::platform::mirror::CaptureItem>>,
    ),
    /// A capture with the cached item failed: T0 makes a new one next time.
    MirrorItemBad,
    /// A phone control (Step 9b), parsed and validated by the connection thread.
    Remote(remote::RemoteAction),
    /// A Pilox Remote socket opened this tab: T0 sends that tab's state at once.
    RemoteTab(proto::Tab),
    /// An Apps tab command the connection thread checked against the published index.
    Apps(apps::AppsCmd),
    /// The per-app mixer (T2).
    Mixer(mixer::MixerEvent),
    /// The Add sheet's apps (T2).
    Catalog(Vec<crate::store::settings::LaunchItem>),
    /// Which pinned apps run (their keys), new icons (key, PNG) and the open windows, from T2.
    AppsInfo {
        running: Vec<String>,
        icons: Vec<(String, std::sync::Arc<[u8]>)>,
        windows: Vec<apps::AppWindow>,
    },
    /// T2 found these common apps installed (the Launcher apps quick-add chips).
    LauncherApps(Vec<crate::store::settings::LaunchItem>),
    /// The Add App picker closed: the chosen file (name, path), or None (cancelled).
    LauncherPicked(Option<crate::store::settings::LaunchItem>),
    /// Send to phone's picker closed: the chosen files (none: cancelled).
    OfferPicked(Vec<PathBuf>),
    /// T2 read these files to offer: the ones that exist, with their sizes (never logged).
    Offered(Vec<(PathBuf, u64)>),
    /// T2 checked the offered files when a phone opened Transfer: each id's size now, or None
    /// when the file is gone.
    OfferChecked(Vec<(u32, Option<u64>)>),
    /// A Transfer tab command (Remote Phase 4B) the connection thread parsed: clipboard text
    /// for T0 to set, or a checked link for T2 to open.
    Transfer(transfer::TransferCmd),
    /// A System tab command (Remote Phase 5B) the connection thread parsed.
    System(system::SystemCmd),
    /// T2 read what the System tab names once a run: the GPU's short name and dedicated
    /// memory, and the installed RAM.
    SystemInfo {
        gpu: Option<(String, u64)>,
        ram_total: Option<u64>,
    },
    /// A phone's Pull: T0 reads the clipboard's text and answers on the channel (its
    /// connection thread waits a short while; T0 never waits).
    ClipPull(std::sync::mpsc::SyncSender<std::result::Result<String, u16>>),
    /// A phone started (true) or stopped mirroring the screen (Step 9c; its connection thread).
    Mirror(bool),
    /// A phone started (true) or stopped listening to the PC's sound (Step 9c-audio).
    Audio(bool),
}

/// The Deck as the tab shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Link {
    Off,
    Starting,
    On {
        addr: Ipv4Addr,
        port: u16,
    },
    /// The address could not be bound (not this PC's, or in use).
    Failed,
    /// Not started: the network is Public (a phone deck controls this PC).
    Public,
    /// Not started: this PC is on no network a phone could share.
    NoNetwork,
    /// Not started: this Windows cannot encrypt the connection (Windows 10).
    OldWindows,
}

/// What the owner's start binds. Pure over the adapters Windows reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetChoice {
    Bind(Ipv4Addr),
    Public,
    NoNetwork,
}

/// The adapter the phone shares with this PC (`platform::net::pick_adapter` over the ranked
/// list): bound unless its network is Public. Pure.
pub fn choose_adapter(ranked: &[Adapter], saved: &str) -> (NetChoice, Option<usize>) {
    let i = crate::platform::net::pick_adapter(ranked, saved);
    let choice = match i.map(|i| &ranked[i]) {
        Some(a) if a.category == Some(Category::Public) => NetChoice::Public,
        Some(a) => a.ipv4.map_or(NetChoice::NoNetwork, NetChoice::Bind),
        None => NetChoice::NoNetwork,
    };
    (choice, i)
}

/// The adapter after `current` in the ranked list, as settings.json saves it (the card's
/// switcher). Pure.
pub fn next_adapter(ranked: &[Adapter], current: Option<usize>) -> String {
    match current {
        _ if ranked.len() < 2 => "auto".to_owned(),
        Some(i) => ranked[(i + 1) % ranked.len()].id.clone(),
        None => ranked[0].id.clone(),
    }
}

/// The address a start binds and whether T2 must pick the LAN address: scripted runs bind the
/// settings address (loopback by default, so no test ever raises the firewall prompt); the
/// owner's start binds an address they typed, or else the chosen adapter's. None for a typed
/// address that is not usable. Pure.
pub fn bind_plan(setting: &str, scripted: bool) -> Option<(Ipv4Addr, bool)> {
    let typed = parse_bind_address(setting);
    match (scripted, typed) {
        (true, t) => t.map(|a| (a, false)),
        (false, Some(a)) if !a.is_loopback() => Some((a, false)),
        (false, _) => Some((Ipv4Addr::LOCALHOST, true)),
    }
}

/// The settings address -> the address to bind; None for anything that is not a unicast
/// IPv4 address of a single interface (never 0.0.0.0, broadcast or multicast). Pure.
pub fn parse_bind_address(s: &str) -> Option<Ipv4Addr> {
    let a: Ipv4Addr = s.trim().parse().ok()?;
    let usable =
        !a.is_unspecified() && !a.is_broadcast() && !a.is_multicast() && a.octets()[0] != 0;
    usable.then_some(a)
}

/// The page's address, the same for every phone: it holds no secret. Pure.
pub fn page_url(addr: Ipv4Addr, port: u16) -> String {
    format!("http://{addr}:{port}/")
}

/// The address the QR code carries: the PIN page, with the PIN in the part a browser keeps to
/// itself. A scanned phone pairs like one that types the PIN, so the owner is asked about it
/// too, and a photo of the code does not open the remote. Pure.
pub fn pair_url(addr: Ipv4Addr, port: u16, pin: &str) -> String {
    format!("http://{addr}:{port}/pair#{pin}")
}

/// What a running remote does when the networks changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetMove {
    Stay,
    /// The adapter has another address now: start again there.
    Restart,
    /// The network counts as public: a remote must not run there.
    Public,
}

/// `on`: the address it listens on; `adapter`: the chosen one as it is now. Without an address
/// (Wi-Fi dropped) it stays and waits. Pure.
pub fn net_move(on: Ipv4Addr, adapter: Option<&Adapter>) -> NetMove {
    let Some((a, now)) = adapter.and_then(|a| Some((a, a.ipv4?))) else {
        return NetMove::Stay;
    };
    if a.category == Some(Category::Public) {
        NetMove::Public
    } else if now != on {
        NetMove::Restart
    } else {
        NetMove::Stay
    }
}

/// Whether the idle timer turns the Deck off: only with "Turn off when idle" on and no phone
/// connected. Pure.
pub fn idle_off(auto_off: bool, clients: u32) -> bool {
    auto_off && clients == 0
}

pub struct DeckModule {
    pub link: Link,
    /// The running server, between T2's start and the hand-back for stopping.
    pub server: Option<Box<server::Server>>,
    pub clients: u32,
    /// The last upload's name and size (the tab's Files tile).
    pub last_upload: Option<(String, u64)>,
    pub uploads: u32,
    /// Files offered to the phone (Send to phone, the shelf's Share): in memory only, kept
    /// while the remote is off, gone when Pilox exits; capped at MAX_SHARED.
    pub offers: transfer::Offers,
    /// Send to phone's picker is open.
    pub offer_picking: bool,
    /// Files received while the remote is on (Transfer's list), newest first; capped at
    /// `transfer::MAX_RECEIVED`, emptied when the remote turns off.
    pub received: Vec<(String, u64)>,
    /// A scripted run's stand-in for the clipboard: Send stores here and Pull reads it, so a
    /// test never touches the owner's clipboard.
    pub test_clip: Option<String>,
    /// The QR code of the page address (None while off).
    pub qr: Option<qr::Qr>,
    /// The key the card shows (the PIN and the paired phones); read from deck.key.
    pub key: Option<DeckKey>,
    /// Adapters and firewall, refreshed on start, on network changes and on the card's open.
    pub status: RemoteStatus,
    /// The running remote's network counted as public at the last look; it is looked at once
    /// more before the remote turns off (Windows calls a network it just joined public until it
    /// knows it).
    pub public_seen: bool,
    /// The Allow in Firewall command is running (its button waits).
    pub allowing: bool,
    /// The last Allow ended with the owner's "No" at the UAC prompt.
    pub allow_cancelled: bool,
    /// The artwork's generation, by which a phone asks for it (moves with every new cover).
    pub art_gen: u64,
    /// The last state published to the phones, without the moving parts (position, timer
    /// remaining): a new one is sent only when this changes.
    pub last_state: String,
    /// The last lyrics sent to phones on Home (song generation, status, offset, line count):
    /// the lines are built and sent again only when this changes.
    pub last_lyrics: Option<(u64, &'static str, i32, usize)>,
    /// Common apps found installed (Launcher apps quick-add), at most
    /// `platform::launcher::COMMON.len()`.
    pub quick: Vec<crate::store::settings::LaunchItem>,
    /// The Add App picker is open.
    pub picking: bool,
    /// A phone mirrors the screen (the pill's MIRROR badge, the card's Stop mirror).
    pub mirroring: bool,
    /// The mirror's capture item, from the first mirror session until the Remote turns off.
    pub mirror_item: Option<crate::platform::mirror::CachedItem>,
    /// Pilox Remote's Apps tab (empty while no phone has it open).
    pub apps: apps::AppsTab,
    /// A mixer Solo in force: kept across visits to the tab (the mutes it made stay in Windows
    /// until Undo), dropped when the remote turns off.
    pub solo: Option<apps::Solo>,
    /// Pilox Remote's System tab (Remote Phase 5B): who shows it, its readings, the scripted
    /// stand-ins.
    pub system: system::SystemTab,
    /// Keep Awake's power request: held from a phone's tap until it is turned off, the remote
    /// turns off or Pilox exits.
    pub awake: Option<crate::platform::power::KeepAwake>,
    /// Today's screen time, counted from display and lock events whether or not the remote is
    /// on (None until the proxy window registers for them).
    pub screen: Option<system::ScreenTime>,
}

impl DeckModule {
    pub fn new() -> Self {
        Self {
            link: Link::Off,
            server: None,
            clients: 0,
            last_upload: None,
            uploads: 0,
            offers: transfer::Offers::default(),
            offer_picking: false,
            received: Vec::new(),
            test_clip: None,
            qr: None,
            key: None,
            status: RemoteStatus::default(),
            public_seen: false,
            allowing: false,
            allow_cancelled: false,
            art_gen: 0,
            last_state: String::new(),
            last_lyrics: None,
            quick: Vec::new(),
            picking: false,
            mirroring: false,
            mirror_item: None,
            apps: apps::AppsTab::default(),
            solo: None,
            system: system::SystemTab::default(),
            awake: None,
            screen: None,
        }
    }

    /// The tab shows the network notice instead of the tiles.
    pub fn notice(&self) -> bool {
        matches!(self.link, Link::Public | Link::NoNetwork)
    }

    pub fn is_on(&self) -> bool {
        matches!(self.link, Link::Starting | Link::On { .. })
    }

    fn rebuild_qr(&mut self) {
        self.qr = self
            .server
            .as_ref()
            .and_then(|s| qr::encode(pair_url(s.addr(), s.port(), &s.key().pin).as_bytes()));
    }

    /// The server T2 started: keeps it and builds the QR code.
    pub fn started(&mut self, s: Box<server::Server>) {
        let (addr, port) = (s.addr(), s.port());
        self.key = Some(s.key().clone());
        self.link = Link::On { addr, port };
        self.clients = 0;
        self.server = Some(s);
        self.rebuild_qr();
    }

    /// A newer key: the running server switches at once and the QR code follows the PIN.
    pub fn set_key(&mut self, k: DeckKey) {
        if self.key.as_ref().is_some_and(|now| k.rev <= now.rev) {
            return;
        }
        if let Some(s) = self.server.as_mut() {
            s.set_key(k.clone());
        }
        self.key = Some(k);
        self.rebuild_qr();
    }

    /// Off: returns the server for T2 to drop (joining its threads off T0).
    pub fn take_server(&mut self) -> Option<Box<server::Server>> {
        self.link = Link::Off;
        self.clients = 0;
        self.public_seen = false;
        self.mirroring = false;
        self.mirror_item = None;
        self.qr = None;
        // The offers stay: they end with Clear or when Pilox exits, not with the remote.
        self.received.clear();
        self.test_clip = None;
        self.last_state.clear();
        self.last_lyrics = None;
        self.server.take()
    }
}

impl Module for DeckModule {
    fn id(&self) -> ModuleId {
        ModuleId::Deck
    }

    /// Nothing at start: the Deck is off on every start.
    fn start(&mut self, _ctx: &Ctx) -> Result<()> {
        Ok(())
    }

    fn on_event(&mut self, ev: &AppEvent, _ctx: &Ctx) {
        if let AppEvent::Trim = ev {
            // The last upload's label and the adapter list are panel-only.
            if !self.is_on() {
                self.last_upload = None;
                self.status = RemoteStatus::default();
            }
        }
    }

    fn stop(&mut self, _ctx: &Ctx) {
        // Dropping the server here joins its threads; at exit that is the right place.
        self.take_server();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ad(id: &str, category: Option<Category>, ip: Option<[u8; 4]>) -> Adapter {
        Adapter {
            id: id.to_owned(),
            name: id.to_owned(),
            description: String::new(),
            if_type: 71,
            gateway: true,
            ipv4: ip.map(Ipv4Addr::from),
            category,
        }
    }

    #[test]
    fn offers_outlive_the_remote() {
        let mut d = DeckModule::new();
        d.offers.add(vec![(PathBuf::from(r"C:\a\one.txt"), 3)]);
        d.received.push(("r.jpg".into(), 1));
        assert!(d.take_server().is_none());
        assert_eq!(d.offers.len(), 1, "kept while the remote is off");
        assert!(d.received.is_empty(), "received is per session");
    }

    #[test]
    fn the_chosen_adapter_decides() {
        let wifi = [192, 168, 1, 20];
        assert_eq!(
            choose_adapter(&[ad("w", Some(Category::Private), Some(wifi))], "auto"),
            (NetChoice::Bind(Ipv4Addr::from(wifi)), Some(0))
        );
        assert_eq!(
            choose_adapter(&[ad("w", Some(Category::Public), Some(wifi))], "auto").0,
            NetChoice::Public
        );
        let two = [
            ad("a", Some(Category::Public), Some(wifi)),
            ad("b", Some(Category::Domain), Some([10, 0, 0, 5])),
        ];
        assert_eq!(
            choose_adapter(&two, "b"),
            (NetChoice::Bind(Ipv4Addr::new(10, 0, 0, 5)), Some(1)),
            "the owner's pick"
        );
        assert_eq!(
            choose_adapter(&two, "gone").0,
            NetChoice::Public,
            "auto again"
        );
        // Windows lists no network for it (no category): still bound.
        assert_eq!(
            choose_adapter(&[ad("x", None, Some(wifi))], "auto").0,
            NetChoice::Bind(Ipv4Addr::from(wifi))
        );
        assert_eq!(choose_adapter(&[], "auto"), (NetChoice::NoNetwork, None));
    }

    #[test]
    fn the_switcher_cycles() {
        let list = [
            ad("a", None, None),
            ad("b", None, None),
            ad("c", None, None),
        ];
        assert_eq!(next_adapter(&list, Some(0)), "b");
        assert_eq!(next_adapter(&list, Some(2)), "a");
        assert_eq!(next_adapter(&list, None), "a");
        assert_eq!(next_adapter(&list[..1], Some(0)), "auto");
        assert_eq!(next_adapter(&[], None), "auto");
    }

    #[test]
    fn scripted_runs_stay_on_loopback() {
        assert_eq!(
            bind_plan("127.0.0.1", true),
            Some((Ipv4Addr::LOCALHOST, false))
        );
        assert_eq!(
            bind_plan("127.0.0.1", false),
            Some((Ipv4Addr::LOCALHOST, true)),
            "the owner's start picks the LAN address"
        );
        assert_eq!(
            bind_plan("192.168.1.7", false),
            Some((Ipv4Addr::new(192, 168, 1, 7), false)),
            "an address the owner typed"
        );
        assert_eq!(bind_plan("nonsense", true), None);
    }

    #[test]
    fn bind_addresses() {
        assert_eq!(parse_bind_address("127.0.0.1"), Some(Ipv4Addr::LOCALHOST));
        assert_eq!(
            parse_bind_address(" 192.168.1.20 "),
            Some(Ipv4Addr::new(192, 168, 1, 20))
        );
        for bad in [
            "0.0.0.0",
            "255.255.255.255",
            "224.0.0.1",
            "0.1.2.3",
            "",
            "localhost",
            "::1",
            "192.168.1",
            "192.168.1.256",
            "1.2.3.4:80",
        ] {
            assert_eq!(parse_bind_address(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn url_and_idle() {
        assert_eq!(
            page_url(Ipv4Addr::LOCALHOST, 50123),
            "http://127.0.0.1:50123/"
        );
        assert_eq!(
            pair_url(Ipv4Addr::new(192, 168, 1, 5), 47820, "012345"),
            "http://192.168.1.5:47820/pair#012345"
        );
        assert!(idle_off(true, 0));
        assert!(!idle_off(true, 1));
        assert!(!idle_off(false, 0), "stays on until turned off");
    }
}
