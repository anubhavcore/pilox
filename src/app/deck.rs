//! The app's Deck routing (Phase 8, Step 9a, ARCHITECTURE §9.4): on and off (T2 starts and
//! drops the server), the optional 10-minute idle one-shot, the phone's commands (media
//! through module 1, island, Focus and power), shelf sharing, the Deck tab,
//! and the Settings › Remote card's actions (Regenerate, Allow in Firewall, network settings,
//! the adapter switcher, Turn off when idle). Every OS query runs on T2; address changes
//! arrive from a system callback and are settled for a moment before one re-read.

use std::sync::Arc;

use crate::intent::{Intent, IslandState};
use crate::log;
use crate::modules::deck::proto::{self, Tab as PhoneTab};
use crate::modules::deck::remote::{self, MediaKey, RemoteAction};
use crate::modules::deck::transfer::{self, TransferCmd};
use crate::modules::deck::{self, DeckEvent, Link, NetMove};
use crate::modules::game::GameSetting;
use crate::modules::hud::{HudAlert, Note};
use crate::modules::media::Command;
use crate::modules::reminders::ReminderJob;
use crate::modules::Ctx;
use crate::platform;
use crate::platform::firewall::{AllowOutcome, FwStatus};
use crate::platform::net::{AdapterKind, Category as NetCategory};
use crate::platform::window;
use crate::render::card::Tab;
use crate::render::deck_view::{DeckNotice, DeckTarget, DeckTile, DeckTileState};
use crate::render::settings_view::{Category, FwTone, RemoteData};
use crate::render::theme::THEMES;
use crate::store::deck_key::DeckKey;
use crate::worker::{Job, P8Job};

use super::focus::FocusCmd;

use super::App;

pub(super) const TIMER_DECK_IDLE: usize = 21;
/// Address changes come in bursts (an adapter going down drops several): one re-read after
/// they settle.
pub(super) const TIMER_DECK_NET: usize = 28;
const NET_SETTLE_MS: u32 = 1500;
/// Then a network that counts as public is given this long to turn out to be the owner's own.
const NET_PUBLIC_MS: u32 = 5000;
/// The most lyric lines a phone is sent (songs have far fewer; it bounds the message).
const PHONE_LYRIC_LINES: usize = 300;
/// Player ids (lowercase pieces of an AppUserModelID or executable name) the Now Playing chip
/// names in words.
const PLAYERS: [(&str, &str); 10] = [
    ("spotify", "Spotify"),
    ("zunemusic", "Media Player"),
    ("zunevideo", "Films & TV"),
    ("msedge", "Edge"),
    ("chrome", "Chrome"),
    ("firefox", "Firefox"),
    ("applemusic", "Apple Music"),
    ("vlc", "VLC"),
    ("tidal", "TIDAL"),
    ("foobar2000", "foobar2000"),
];
/// The longest player name sent to the phone, characters.
const MAX_PLAYER_CHARS: usize = 24;

/// Phone actions a scripted run does not carry out (they would move the owner's media, sound,
/// screen, apps or session); it logs them instead. Pure.
pub fn scripted_skip(a: &RemoteAction) -> bool {
    !matches!(
        a,
        RemoteAction::FocusStart(_)
            | RemoteAction::FocusPause
            | RemoteAction::FocusResume
            | RemoteAction::FocusEnd
            | RemoteAction::IslandTheme(_)
            | RemoteAction::GameGate(_)
            | RemoteAction::HideIsland(_)
    )
}

/// The Now Playing chip's player name from the id Windows reports for the session (an
/// AppUserModelID such as `SpotifyAB.SpotifyMusic_x!Spotify`, or an executable name). Pure.
pub fn player_label(id: &str) -> String {
    let id = id.trim();
    let low = id.to_ascii_lowercase();
    if let Some((_, name)) = PLAYERS.iter().find(|(key, _)| low.contains(key)) {
        return (*name).to_owned();
    }
    let tail = id.rsplit('!').next().unwrap_or(id);
    let tail = tail.rsplit(['\\', '/']).next().unwrap_or(tail);
    let tail = match tail.len().checked_sub(4) {
        Some(n)
            if tail
                .get(n..)
                .is_some_and(|e| e.eq_ignore_ascii_case(".exe")) =>
        {
            &tail[..n]
        }
        _ => tail,
    };
    let word = tail.rsplit('.').next().unwrap_or(tail);
    let mut chars = word.chars();
    chars.next().map_or_else(String::new, |first| {
        first
            .to_uppercase()
            .chain(chars)
            .take(MAX_PLAYER_CHARS)
            .collect()
    })
}

/// FILETIME ticks (100 ns since 1601, UTC) to Unix milliseconds, the phone's clock. Pure.
pub fn unix_ms(filetime: i64) -> i64 {
    (filetime - 116_444_736_000_000_000) / 10_000
}

/// The Deck tab's hint line. Pure.
pub fn deck_hint(link: &Link, pin: Option<&str>) -> String {
    match link {
        Link::Off => "Click Remote to start \u{00B7} more in Settings \u{203A} Remote".to_owned(),
        Link::Starting => "Starting\u{2026}".to_owned(),
        Link::On { addr, .. } if addr.is_loopback() => {
            "Only this PC can reach it, a phone cannot".to_owned()
        }
        Link::On { .. } => match pin {
            Some(p) => format!("Scan with the phone, or open the address and enter PIN {p}"),
            None => "Scan with the phone \u{00B7} same Wi-Fi".to_owned(),
        },
        Link::Failed => "That address is not this PC\u{2019}s (or is in use)".to_owned(),
        Link::OldWindows => "The remote needs Windows 11 to encrypt its connection".to_owned(),
        Link::Public | Link::NoNetwork => String::new(),
    }
}

/// The notice shown instead of the tiles when the Deck cannot start here. Pure.
pub fn deck_notice(link: &Link) -> Option<DeckNotice> {
    match link {
        Link::Public => Some(DeckNotice {
            title: "This network is public",
            line: "The remote stays off on public networks.",
        }),
        Link::NoNetwork => Some(DeckNotice {
            title: "No network to share",
            line: "Join your Wi-Fi, then try again.",
        }),
        _ => None,
    }
}

/// The firewall line of the Remote card: wording and tone. Pure.
pub fn firewall_line(fw: Option<FwStatus>, allowing: bool, cancelled: bool) -> (String, FwTone) {
    if allowing {
        return ("Waiting for Windows\u{2026}".to_owned(), FwTone::Neutral);
    }
    let (text, tone) = match fw {
        None => ("Checking\u{2026}", FwTone::Neutral),
        Some(FwStatus::Allowed) => ("Allowed on private networks", FwTone::Good),
        Some(FwStatus::Off) => ("Windows Firewall is off", FwTone::Good),
        Some(FwStatus::Blocked) => ("Windows Firewall blocks your phone", FwTone::Bad),
        Some(FwStatus::NoRule) => ("Windows Firewall may block your phone", FwTone::Warn),
        Some(FwStatus::Unknown) => ("Could not be read", FwTone::Warn),
    };
    if cancelled && tone != FwTone::Good {
        return (format!("{text} (cancelled)"), tone);
    }
    (text.to_owned(), tone)
}

/// The network line: profile wording and tone. Pure.
pub fn profile_line(c: Option<NetCategory>) -> (&'static str, FwTone) {
    match c {
        Some(NetCategory::Private) => ("Private network", FwTone::Good),
        Some(NetCategory::Domain) => ("Domain network", FwTone::Good),
        Some(NetCategory::Public) => ("Public: set it to Private to use the remote", FwTone::Bad),
        None => ("Network profile unknown", FwTone::Neutral),
    }
}

/// The Settings page an adapter's Network settings button opens. Pure.
pub fn network_settings_uri(kind: Option<AdapterKind>) -> &'static str {
    match kind {
        Some(AdapterKind::WiFi) => "ms-settings:network-wifi",
        Some(AdapterKind::Ethernet) => "ms-settings:network-ethernet",
        _ => crate::modules::hud::plan::SETTINGS_NETWORK,
    }
}

impl App {
    pub(super) fn deck_toggle(&mut self) {
        if !self.modules.deck.is_on() {
            self.deck_start();
        } else {
            self.deck_off("off");
        }
    }

    fn deck_start(&mut self) {
        // Scripted runs bind loopback (the settings default); the owner's start binds the
        // chosen adapter's LAN address (T2 decides; a Public network keeps it off).
        let scripted = self.opts.demo.is_some();
        let Some((addr, auto_lan)) = deck::bind_plan(&self.settings.deck.address, scripted) else {
            self.modules.deck.link = Link::Failed;
            self.draw_deck();
            return;
        };
        let cfg = deck::DeckConfig {
            addr,
            port: if scripted { 0 } else { self.settings.deck.port },
            auto_lan,
            adapter: self.settings.deck.adapter.clone(),
            upload_dir: std::path::PathBuf::new(),
            upload_cap: u64::from(self.settings.deck.upload_cap_mb) * 1024 * 1024,
            shared: self.modules.deck.offers.files().to_vec(),
            // T2 reads deck.key.
            key: DeckKey {
                pin: String::new(),
                phones: Vec::new(),
                rev: 0,
            },
            key_dir: None,
            watch: !scripted,
            allow_mirror: self.settings.deck.allow_mirror,
            monitor: self.mirror_monitor(),
            ask: deck::ask_on_island,
        };
        self.modules.deck.link = Link::Starting;
        self.worker.send(Job::P8(P8Job::DeckStart {
            cfg: Box::new(cfg),
            test_dir: self.opts.data_dir.clone(),
        }));
        log!("deck: starting auto_lan={auto_lan}");
        self.draw_deck();
        self.settings_refresh();
    }

    /// The island's monitor, the one a phone mirrors (0: the primary).
    fn mirror_monitor(&self) -> isize {
        crate::platform::wgc::monitor_of(self.surface.raw()).map_or(0, |(m, _)| m)
    }

    pub(super) fn deck_off(&mut self, why: &str) {
        let was_on = self.modules.deck.is_on();
        let was_mirroring = self.modules.deck.mirroring;
        if let Some(s) = self.modules.deck.take_server() {
            self.worker
                .send(Job::P8(P8Job::DeckStop(s, self.opts.data_dir.clone())));
        }
        window::kill_timer(&self.proxy, TIMER_DECK_IDLE);
        window::kill_timer(&self.proxy, TIMER_DECK_NET);
        self.deck_apps_sync();
        self.deck_system_off();
        // Its mutes stay in Windows; Undo is gone with the remote.
        self.modules.deck.solo = None;
        if was_on {
            log!("deck: off ({why})");
        }
        if was_mirroring {
            self.refresh_rec();
        }
        self.draw_deck();
        self.settings_refresh();
    }

    /// Settings › Remote "Allow screen mirroring": off ends a running mirror at once.
    pub(super) fn deck_toggle_mirror(&mut self, persist: bool) {
        self.settings.deck.allow_mirror = !self.settings.deck.allow_mirror;
        log!("deck: allow mirror={}", self.settings.deck.allow_mirror);
        if persist {
            self.worker.send(Job::SaveSettings(self.settings.to_json()));
        }
        if let Some(s) = &self.modules.deck.server {
            s.set_mirror_allowed(self.settings.deck.allow_mirror);
        }
    }

    /// The island card's Stop mirror (the phone may ask again; Settings turns it off for good).
    pub(super) fn deck_stop_mirror(&mut self) {
        if let Some(s) = &self.modules.deck.server {
            log!("deck: stop mirror");
            s.stop_mirror();
        }
    }

    /// The idle one-shot runs only with "Turn off when idle" on.
    fn deck_arm_idle(&self) {
        if self.settings.deck.auto_off && self.modules.deck.is_on() {
            window::set_timer(&self.proxy, TIMER_DECK_IDLE, deck::IDLE_MS);
        } else {
            window::kill_timer(&self.proxy, TIMER_DECK_IDLE);
        }
    }

    /// Re-reads the adapters and the firewall on T2.
    pub(super) fn deck_refresh_status(&mut self) {
        self.worker.send(Job::P8(P8Job::DeckStatus {
            adapter: self.settings.deck.adapter.clone(),
        }));
    }

    pub(super) fn on_deck(&mut self, ev: DeckEvent) {
        match ev {
            DeckEvent::Started(s) => {
                if self.modules.deck.link != Link::Starting {
                    // Turned off while T2 was starting it.
                    self.worker
                        .send(Job::P8(P8Job::DeckStop(s, self.opts.data_dir.clone())));
                    return;
                }
                s.set_mirror_monitor(self.mirror_monitor());
                self.modules.deck.started(s);
                self.content.deck.forget_code();
                self.deck_arm_idle();
                self.deck_art();
                log!("deck: on");
            }
            DeckEvent::Failed(code) => {
                log!("deck: not started (os error {code})");
                self.modules.deck.link = Link::Failed;
            }
            DeckEvent::Network(choice) => {
                if self.modules.deck.link == Link::Starting {
                    self.modules.deck.link = match choice {
                        deck::NetChoice::Public => Link::Public,
                        _ => Link::NoNetwork,
                    };
                }
            }
            DeckEvent::Client(up) => {
                let d = &mut self.modules.deck;
                d.clients = if up {
                    d.clients + 1
                } else {
                    d.clients.saturating_sub(1)
                };
                self.deck_arm_idle();
                self.deck_apps_sync();
                self.deck_system_sync();
            }
            DeckEvent::Activity => self.deck_arm_idle(),
            DeckEvent::MirrorItem(monitor, reply) => {
                let d = &mut self.modules.deck;
                if !d.mirror_item.as_ref().is_some_and(|c| c.serves(monitor)) {
                    d.mirror_item = None;
                    d.mirror_item = platform::mirror::CachedItem::new(monitor);
                }
                // The connection thread waits on this answer; a dropped receiver is fine.
                let _ = reply.send(d.mirror_item.as_ref().map(|c| c.item()));
            }
            DeckEvent::MirrorItemBad => self.modules.deck.mirror_item = None,
            DeckEvent::Mirror(on) => {
                let d = &mut self.modules.deck;
                // A mirroring phone counts as connected (the idle turn-off waits for it).
                d.clients = if on {
                    d.clients + 1
                } else {
                    d.clients.saturating_sub(1)
                };
                d.mirroring = on && d.is_on();
                log!("deck: mirroring={on}");
                self.deck_arm_idle();
                self.refresh_rec();
                self.draw_deck();
            }
            DeckEvent::Audio(on) => {
                let d = &mut self.modules.deck;
                // A listening phone counts as connected, like a mirroring one.
                d.clients = if on {
                    d.clients + 1
                } else {
                    d.clients.saturating_sub(1)
                };
                log!("deck: phone audio={on}");
                self.deck_arm_idle();
            }
            DeckEvent::Uploaded { name, bytes } => {
                let text = format!("Received {name}");
                let d = &mut self.modules.deck;
                transfer::note_received(&mut d.received, name.clone(), bytes);
                d.last_upload = Some((name, bytes));
                d.uploads += 1;
                self.hud_alert(HudAlert::Text(Note::Phone, text), 4000);
                self.deck_publish_transfer();
            }
            DeckEvent::UploadFailed => {
                self.hud_alert(
                    HudAlert::Text(Note::Warn, "Upload refused".to_owned()),
                    1600,
                );
            }
            DeckEvent::Key(k) => {
                self.modules.deck.set_key(k);
                self.content.deck.forget_code();
            }
            DeckEvent::NewCode(k) => {
                self.modules.deck.set_key(k);
                if let Some(s) = &self.modules.deck.server {
                    s.new_code();
                }
                self.content.deck.forget_code();
            }
            DeckEvent::NoCipher => self.modules.deck.link = Link::OldWindows,
            DeckEvent::KeyRead(k) => {
                if self.modules.deck.key.is_none() {
                    self.modules.deck.key = Some(k);
                }
            }
            DeckEvent::PairAsk(a) => {
                self.on_pair_ask(a);
                return;
            }
            DeckEvent::PairOver(a) => {
                self.on_pair_over(&a);
                return;
            }
            DeckEvent::NetChanged => {
                window::set_timer(&self.proxy, TIMER_DECK_NET, NET_SETTLE_MS);
                return;
            }
            DeckEvent::Status(s) => self.deck_status(s),
            DeckEvent::FirewallAllow(o) => {
                let d = &mut self.modules.deck;
                d.allowing = false;
                d.allow_cancelled = o == AllowOutcome::Cancelled;
                self.deck_refresh_status();
            }
            DeckEvent::Remote(a) => {
                self.deck_remote(a);
                return;
            }
            DeckEvent::Transfer(c) => {
                self.deck_transfer(c);
                return;
            }
            DeckEvent::ClipPull(tx) => {
                let r = self.deck_clip_pull();
                log!(
                    "deck: clip pull code={}",
                    r.as_ref().map_or_else(|c| *c, |_| 200)
                );
                // The phone's thread may have given up waiting; nothing to do then.
                let _ = tx.try_send(r);
                return;
            }
            DeckEvent::RemoteTab(tab) => {
                self.deck_apps_sync();
                self.deck_system_sync();
                self.deck_remote_tab(tab);
                return;
            }
            DeckEvent::System(c) => {
                self.deck_system(c);
                return;
            }
            DeckEvent::SystemInfo { gpu, ram_total } => {
                self.deck_system_info(gpu, ram_total);
                return;
            }
            DeckEvent::Apps(c) => {
                self.deck_apps(c);
                return;
            }
            DeckEvent::Mixer(ev) => {
                self.deck_mixer(ev);
                return;
            }
            DeckEvent::Catalog(list) => {
                self.deck_apps_catalog(list);
                return;
            }
            DeckEvent::AppsInfo {
                running,
                icons,
                windows,
            } => {
                self.deck_apps_found(running, icons, windows);
                return;
            }
            DeckEvent::LauncherApps(mut list) => {
                list.truncate(crate::platform::launcher::COMMON.len());
                self.modules.deck.quick = list;
            }
            DeckEvent::OfferPicked(paths) => {
                self.modules.deck.offer_picking = false;
                log!("deck: offer picker closed files={}", paths.len());
                self.deck_offer(paths);
            }
            DeckEvent::Offered(found) => self.deck_offered(found),
            DeckEvent::OfferChecked(now) => {
                if self.modules.deck.offers.apply_check(&now) {
                    log!(
                        "deck: offered files checked, now={}",
                        self.modules.deck.offers.len()
                    );
                    self.deck_offers_changed();
                }
            }
            DeckEvent::LauncherPicked(item) => {
                self.modules.deck.picking = false;
                if let Some(l) = item {
                    if self.settings.launcher_add(&l.name, &l.target) {
                        self.launcher_changed(true);
                    } else {
                        log!("launcher: picked app not added (listed or full)");
                    }
                }
            }
        }
        self.draw_deck();
        self.settings_refresh();
    }

    /// A new adapter list: while on with an automatic address, a chosen adapter whose address
    /// is no longer the bound one restarts the server there (same PIN and phones); one that has
    /// become public turns it off, as a start there would have been refused.
    fn deck_status(&mut self, s: deck::RemoteStatus) {
        self.modules.deck.status = s;
        let auto = matches!(
            deck::bind_plan(&self.settings.deck.address, self.opts.demo.is_some()),
            Some((_, true))
        );
        let d = &mut self.modules.deck;
        let (true, Link::On { addr, .. }) = (auto, &d.link) else {
            return;
        };
        let m = deck::net_move(*addr, d.status.adapter());
        let seen = std::mem::replace(&mut d.public_seen, m == NetMove::Public);
        match m {
            NetMove::Stay => {}
            NetMove::Restart => {
                self.deck_off("network changed");
                self.deck_start();
            }
            NetMove::Public if !seen => {
                window::set_timer(&self.proxy, TIMER_DECK_NET, NET_PUBLIC_MS);
            }
            NetMove::Public => {
                self.deck_off("the network is public");
                self.modules.deck.link = Link::Public;
            }
        }
    }

    pub(super) fn on_deck_net_timer(&mut self) {
        window::kill_timer(&self.proxy, TIMER_DECK_NET);
        log!("deck: network changed");
        self.deck_refresh_status();
    }

    /// A phone control: the same call the island's own control makes. Scripted runs log the
    /// ones that would touch the owner's PC instead (`scripted_skip`).
    fn deck_remote(&mut self, a: RemoteAction) {
        if self.opts.demo.is_some() && scripted_skip(&a) {
            log!("deck: remote {a:?} (scripted run: not run)");
            self.deck_publish(false);
            return;
        }
        match a {
            RemoteAction::Media(k) => {
                let c = match k {
                    MediaKey::PlayPause => Command::PlayPause,
                    MediaKey::Next => Command::Next,
                    MediaKey::Previous => Command::Previous,
                };
                self.modules.media.send(
                    &Ctx {
                        worker: &self.worker,
                    },
                    c,
                );
            }
            RemoteAction::Volume(v) => self.set_volume(f32::from(v) / 100.0),
            RemoteAction::MuteToggle => {
                if let Some(v) = self.volume {
                    self.worker.send(crate::worker::Job::SetMute(!v.muted));
                }
            }
            RemoteAction::Brightness(v) => {
                if self.modules.hud.state.brightness.is_some() {
                    if self.island.set_slider(
                        crate::render::island::SLIDER_BRIGHTNESS,
                        f32::from(v) / 100.0,
                        true,
                    ) {
                        self.start_animation();
                    }
                    self.modules.hud.set_brightness(
                        &Ctx {
                            worker: &self.worker,
                        },
                        v,
                    );
                    // One phone step is a whole drag: T2 lets go of its writer after it.
                    self.modules.hud.brightness_drag_end(&Ctx {
                        worker: &self.worker,
                    });
                }
            }
            RemoteAction::FocusStart(min) => self.focus_cmd(FocusCmd::Start(u32::from(min))),
            RemoteAction::FocusPause => self.focus_cmd(FocusCmd::Pause),
            RemoteAction::FocusResume => self.focus_cmd(FocusCmd::Resume),
            RemoteAction::FocusEnd => self.focus_cmd(FocusCmd::End),
            RemoteAction::Power(p) => {
                self.worker.send(Job::P8(P8Job::Power(p)));
            }
            RemoteAction::SeekTo(secs) => match self.modules.media.snapshot() {
                Some(s) => {
                    let to = remote::seek_abs(secs, s.timeline.start, s.timeline.end);
                    self.modules.media.send(
                        &Ctx {
                            worker: &self.worker,
                        },
                        Command::Seek(to),
                    );
                }
                None => log!("deck: seek with no session"),
            },
            RemoteAction::IslandTheme(i) => {
                let i = usize::from(i);
                if i < THEMES.len() && i != self.theme {
                    // Like the tray menu; a scripted run never saves it.
                    self.set_theme(i, self.opts.demo.is_none());
                }
            }
            RemoteAction::GameGate(on) => self.set_game_gate(on),
            RemoteAction::HideIsland(hide) => {
                if hide != (self.state == IslandState::Hidden) {
                    self.apply_intent(Intent::ToggleHidden);
                }
            }
            RemoteAction::ReminderDone(id) => {
                // Only a reminder the PC still lists as pending (the one the phone shows).
                if self.modules.reminders.upcoming.iter().any(|r| r.id == id) {
                    self.worker.send(Job::Reminders(ReminderJob::Done { id }));
                } else {
                    log!("deck: reminder done for a reminder no longer pending");
                }
            }
        }
        log!("deck: remote {a:?}");
        self.deck_publish(false);
    }

    /// The artwork for the phone: encoded once per cover from the display-size pixels the
    /// island already holds; the generation moves so the phone's cached copy is replaced.
    pub(super) fn deck_art(&mut self) {
        let d = &mut self.modules.deck;
        let Some(s) = d.server.as_ref() else {
            return;
        };
        d.art_gen += 1;
        let art = self
            .art_pixels
            .as_deref()
            .and_then(|p| remote::art_bmp(p, crate::render::artwork::ART_PX))
            .map(|b| (d.art_gen, Arc::<[u8]>::from(b)));
        if art.is_none() {
            d.art_gen = 0;
        }
        s.set_art(art);
        self.deck_publish(false);
    }

    /// The phone's view of the app, as JSON: `moving` adds the parts that change with time
    /// (the extrapolated position, Focus's seconds left); without them the text is the change
    /// key.
    fn deck_state(&self, moving: bool) -> String {
        use serde_json::json;
        let now = platform::filetime_now();
        let media = self.modules.media.snapshot().map(|s| {
            let tl = s.timeline;
            let playing = s.status == crate::modules::media::Status::Playing;
            let tpm = crate::modules::media::timeline::TICKS_PER_MS;
            let dur = if tl.has_duration() {
                (tl.end - tl.start) / tpm
            } else {
                0
            };
            let mut m = json!({
                "title": s.track.title,
                "artist": s.track.artist,
                "source": player_label(&self.settings.media_app),
                "playing": playing,
                "dur": dur,
                "rate": tl.rate,
                "art": self.modules.deck.art_gen,
            });
            if moving {
                m["pos"] = json!((tl.position_at(playing, now) - tl.start).max(0) / tpm);
            } else {
                m["anchor"] = json!([tl.position, tl.updated]);
            }
            m
        });
        let focus = self.focus_json(moving);
        json!({
            "media": media,
            "volume": self.volume.map(|v| json!({
                "level": (v.scalar * 100.0).round() as i32,
                "muted": v.muted,
            })),
            "brightness": self.modules.hud.state.brightness,
            "focus": focus,
            "island": {
                "themes": THEMES.iter().map(|t| t.name).collect::<Vec<_>>(),
                "theme": self.theme,
                "game": self.game_setting() != GameSetting::Off,
                "hidden": self.state == IslandState::Hidden,
            },
            "reminder": self.modules.reminders.upcoming.first().map(|r| json!({
                "id": r.id,
                "text": r.text,
                "due": unix_ms(r.due),
            })),
        })
        .to_string()
    }

    /// The lyrics sheet's lines, to phones on Home only: built and sent when the song, its
    /// status, the offset or the line count changed, or `force` (a phone just opened Home).
    fn deck_publish_lyrics(&mut self, force: bool) {
        use serde_json::json;
        let (gen, status, offset, lines) = self.modules.media.phone_lyrics();
        let lines = &lines[..lines.len().min(PHONE_LYRIC_LINES)];
        let key = (gen, status, offset, lines.len());
        if !force && self.modules.deck.last_lyrics == Some(key) {
            return;
        }
        let rows: Vec<_> = lines.iter().map(|l| json!([l.ms, l.text])).collect();
        let data = json!({ "gen": gen, "status": status, "offset": offset, "lines": rows });
        let msg = Arc::from(proto::lyrics(&data.to_string()));
        self.modules.deck.last_lyrics = Some(key);
        if let Some(s) = self.modules.deck.server.as_mut() {
            s.publish_tab(PhoneTab::Home, msg);
        }
    }

    /// Sends Home's state to the Remote sockets on Home when it changed (or `force`: a socket
    /// just opened Home), and the song's lyrics. Nothing is built while no phone has Home
    /// open; T0 never waits on a phone.
    pub(super) fn deck_publish(&mut self, force: bool) {
        let Some(s) = self.modules.deck.server.as_mut() else {
            return;
        };
        if !s.has_tab(PhoneTab::Home) {
            return;
        }
        let key = self.deck_state(false);
        if force || key != self.modules.deck.last_state {
            let full = self.deck_state(true);
            self.modules.deck.last_state = key;
            if let Some(s) = self.modules.deck.server.as_mut() {
                s.publish_tab(
                    PhoneTab::Home,
                    Arc::from(proto::state(PhoneTab::Home, &full)),
                );
            }
        }
        // After the state, so a phone that just opened Home has the song before its lines.
        self.deck_publish_lyrics(force);
    }

    /// A Remote socket opened `tab`: its state now. Home carries the app's snapshot (media,
    /// volume, brightness, Focus); Control has no state.
    fn deck_remote_tab(&mut self, tab: PhoneTab) {
        if tab == PhoneTab::System {
            self.deck_publish_system(None);
        } else if tab == PhoneTab::Home {
            self.deck_publish(true);
        } else if tab == PhoneTab::Apps {
            self.deck_publish_apps(true);
        } else if tab == PhoneTab::Transfer {
            self.deck_publish_transfer();
            // A file deleted or moved on the PC drops off: T2 looks, the list follows.
            let d = &self.modules.deck;
            if !d.offers.is_empty() {
                self.worker
                    .send(Job::P8(P8Job::DeckOfferCheck(d.offers.to_check())));
            }
        } else if let Some(s) = self.modules.deck.server.as_mut() {
            s.publish_tab(tab, Arc::from(proto::state(tab, "null")));
        }
    }

    /// Transfer's state (the upload cap, the files received while the remote is on, the files
    /// offered to the phone) to phones on Transfer; nothing is built while none is.
    fn deck_publish_transfer(&mut self) {
        let cap = u64::from(self.settings.deck.upload_cap_mb) * 1024 * 1024;
        let d = &mut self.modules.deck;
        let Some(s) = d.server.as_mut() else {
            return;
        };
        if !s.has_tab(PhoneTab::Transfer) {
            return;
        }
        let data = transfer::state_json(cap, &d.received, d.offers.files());
        s.publish_tab(
            PhoneTab::Transfer,
            Arc::from(proto::state(PhoneTab::Transfer, &data)),
        );
    }

    /// A Transfer command from a phone (Remote Phase 4B). Send becomes Pilox's own clipboard
    /// write (the clipboard history skips it, as it does every write of Pilox's); Open URL goes
    /// to T2. A scripted run keeps the text in `test_clip` and opens nothing. Neither the text
    /// nor the link is logged.
    fn deck_transfer(&mut self, c: TransferCmd) {
        let scripted = self.opts.demo.is_some();
        match c {
            TransferCmd::ClipSend(text) => {
                let chars = text.chars().count();
                if scripted {
                    log!("deck: clip set {chars} chars (scripted run: not set)");
                    self.modules.deck.test_clip = Some(text);
                    return;
                }
                match platform::clipboard::set_text(self.proxy.hwnd(), &text) {
                    Ok(()) => {
                        log!("deck: clip set {chars} chars");
                        self.hud_alert(
                            HudAlert::Text(Note::Copy, "Copied from phone".to_owned()),
                            1600,
                        );
                    }
                    Err(e) => {
                        log!("deck: clip set failed hr={:#010x}", e.code().0);
                        self.hud_alert(
                            HudAlert::Text(Note::Warn, "Clipboard busy".to_owned()),
                            1600,
                        );
                    }
                }
            }
            TransferCmd::OpenUrl(url) => {
                if scripted {
                    log!("deck: url open (scripted run: not opened)");
                    return;
                }
                log!("deck: url open");
                self.worker.send(Job::P8(P8Job::Open(url)));
            }
            // Answered on the phone's own thread through `DeckEvent::ClipPull`.
            TransferCmd::ClipPull => {}
        }
    }

    /// The clipboard's text for a phone's Pull: 204 none, 403 marked private (password
    /// managers), 409 busy, 413 over the limit. A scripted run answers from `test_clip` and
    /// never reads the owner's clipboard.
    fn deck_clip_pull(&self) -> Result<String, u16> {
        use crate::platform::clipread::{self, TextRead};
        if self.opts.demo.is_some() {
            return self
                .modules
                .deck
                .test_clip
                .as_deref()
                .map_or(Err(204), transfer::clip_out);
        }
        match clipread::read_text(self.proxy.hwnd()) {
            TextRead::Text(t) => transfer::clip_out(&t),
            TextRead::Private => Err(403),
            TextRead::NoText => Err(204),
            TextRead::TooLarge => Err(413),
            TextRead::Busy => Err(409),
        }
    }

    pub(super) fn on_deck_idle_timer(&mut self) {
        if deck::idle_off(self.settings.deck.auto_off, self.modules.deck.clients) {
            self.deck_off("10 min idle");
        } else {
            self.deck_arm_idle();
        }
    }

    /// The owner has the code in front of them: phones may pair for a while.
    fn deck_open_pairing(&self) {
        if let Some(s) = &self.modules.deck.server {
            s.open_pairing();
        }
    }

    /// New code: a new PIN (T2 writes deck.key). The paired phones stay; each can be removed.
    pub(super) fn deck_new_code(&mut self) {
        if let Some(k) = self.modules.deck.key.clone() {
            log!("deck: new code asked for");
            self.worker.send(Job::P8(P8Job::DeckNewCode(k)));
        }
    }

    /// Settings › Remote › Phones: the paired phones, and when each was last here.
    pub(super) fn deck_phones(&self) -> Vec<(String, String)> {
        let phones = self.modules.deck.key.as_ref().map(|k| &k.phones[..]);
        let day = |secs: i64| {
            let t = platform::time::local_of_unix(secs)?;
            Some(platform::time::day_name(&platform::time::now(), &t))
        };
        let row = |p: &crate::store::deck_key::Phone| {
            let used = match day(p.seen) {
                Some(d) if d == "Today" => "Used today".to_owned(),
                Some(d) => format!("Last used {d}"),
                None => String::new(),
            };
            (p.name.clone(), used)
        };
        phones.unwrap_or_default().iter().map(row).collect()
    }

    /// Takes phone `i` of that list its key away: it is told, and has to pair again.
    pub(super) fn deck_forget(&mut self, i: usize) {
        let Some(k) = self.modules.deck.key.clone() else {
            return;
        };
        if let Some(id) = k.phones.get(i).map(|p| p.number()) {
            self.worker.send(Job::P8(P8Job::DeckForget(k, id)));
        }
    }

    /// Allow in Firewall: the elevated netsh is the owner's step (UAC). A demo or a script
    /// never runs it: it changes the system's firewall rules.
    pub(super) fn deck_allow_firewall(&mut self) {
        if self.opts.demo.is_some() {
            log!("firewall: allow skipped (scripted run)");
            return;
        }
        if self.modules.deck.allowing {
            return;
        }
        self.modules.deck.allowing = true;
        self.modules.deck.allow_cancelled = false;
        self.worker.send(Job::P8(P8Job::FirewallAllow));
        self.settings_refresh();
    }

    pub(super) fn deck_open_network(&mut self) {
        let kind = self.modules.deck.status.adapter().map(|a| a.kind());
        self.worker
            .send(Job::Hud(crate::modules::hud::backend::Job::OpenSettings {
                intent: "remote-network",
                uri: network_settings_uri(kind),
            }));
    }

    /// The card's switcher: the next adapter, saved; a running remote moves to it.
    pub(super) fn deck_next_adapter(&mut self, persist: bool) {
        let st = &self.modules.deck.status;
        self.settings.deck.adapter = deck::next_adapter(&st.adapters, st.chosen);
        log!("deck: adapter switched (of {})", st.adapters.len());
        if persist {
            self.worker.send(Job::SaveSettings(self.settings.to_json()));
        }
        if self.modules.deck.is_on() {
            self.deck_off("adapter switched");
            self.deck_start();
        } else {
            self.deck_refresh_status();
        }
    }

    pub(super) fn deck_toggle_auto_off(&mut self, persist: bool) {
        self.settings.deck.auto_off = !self.settings.deck.auto_off;
        log!("deck: auto off={}", self.settings.deck.auto_off);
        if persist {
            self.worker.send(Job::SaveSettings(self.settings.to_json()));
        }
        self.deck_arm_idle();
    }

    /// Settings › Remote opened: the adapters, the firewall and the PIN, read on T2 once.
    pub(super) fn remote_tab_opened(&mut self) {
        self.deck_open_pairing();
        self.deck_refresh_status();
        if self.modules.deck.key.is_none() {
            self.worker.send(Job::P8(P8Job::DeckKeyRead));
        }
    }

    /// What Settings › Remote shows.
    pub(super) fn remote_data(&self) -> RemoteData {
        let d = &self.modules.deck;
        let adapter = d.status.adapter();
        let (status, url) = match &d.link {
            Link::Off => ("Off".to_owned(), String::new()),
            Link::Starting => ("Starting\u{2026}".to_owned(), String::new()),
            Link::On { addr, port } => (
                if d.clients > 0 {
                    "On \u{00B7} phone connected".to_owned()
                } else {
                    "On".to_owned()
                },
                format!("http://{addr}:{port}/"),
            ),
            Link::Failed => ("Address not available".to_owned(), String::new()),
            Link::OldWindows => ("Off: it needs Windows 11".to_owned(), String::new()),
            Link::Public => ("Off: the network is public".to_owned(), String::new()),
            Link::NoNetwork => ("Off: no network to share".to_owned(), String::new()),
        };
        let (firewall, firewall_tone) =
            firewall_line(d.status.firewall, d.allowing, d.allow_cancelled);
        let (profile, profile_tone) = profile_line(adapter.and_then(|a| a.category));
        let adapter_name = match adapter {
            Some(a) if self.settings.deck.adapter.eq_ignore_ascii_case("auto") => {
                format!("{} (automatic)", a.name)
            }
            Some(a) => a.name.clone(),
            None => "No network connection".to_owned(),
        };
        RemoteData {
            on: d.is_on(),
            status,
            url,
            adapter: adapter_name,
            adapter_glyph: match adapter.map(|a| a.kind()) {
                Some(AdapterKind::WiFi) => "\u{E701}",
                Some(AdapterKind::Ethernet) => "\u{E839}",
                _ => "\u{E968}",
            },
            adapters: d.status.adapters.len(),
            profile: profile.to_owned(),
            profile_tone,
            firewall,
            firewall_tone,
            pin: d.key.as_ref().map(|k| k.pin.clone()).unwrap_or_default(),
            phones: d.key.as_ref().map_or(0, |k| k.phones.len()),
            qr: d.qr.clone(),
            auto_off: self.settings.deck.auto_off,
            allowing: d.allowing,
        }
    }

    /// The island's Share tile: offers the shelf's files to the phone, or, while any file is
    /// offered, withdraws them all (Clear).
    fn deck_share_toggle(&mut self) {
        if self.modules.deck.offers.is_empty() {
            let paths = self
                .modules
                .shelf
                .items
                .iter()
                .take(deck::MAX_SHARED)
                .map(|r| std::path::PathBuf::from(&r.path))
                .collect();
            self.deck_offer(paths);
        } else {
            self.deck_offer_clear();
        }
    }

    /// Settings › Remote's Send to phone: the Open dialog, many files at once. A scripted run
    /// never opens a modal dialog; it offers its test folder's `offer` files instead. `owner` is
    /// the Settings window (raw value, owned by T0 for the process lifetime) or 0.
    pub(super) fn deck_offer_pick(&mut self, owner: isize) {
        if let Some(dir) = self.opts.demo.and(self.opts.data_dir.as_ref()) {
            log!("deck: offer picker skipped (scripted run)");
            self.worker
                .send(Job::P8(P8Job::DeckOfferDir(dir.join("offer"))));
            return;
        }
        if self.opts.demo.is_some() || self.modules.deck.offer_picking {
            return;
        }
        self.modules.deck.offer_picking =
            platform::filepick::open_files(owner, "Send to phone", deck::MAX_SHARED, |paths| {
                let paths = paths.into_iter().map(std::path::PathBuf::from).collect();
                crate::event::post_event(crate::event::AppEvent::Deck(DeckEvent::OfferPicked(
                    paths,
                )));
            });
        log!(
            "deck: offer picker open={}",
            self.modules.deck.offer_picking
        );
        self.settings_refresh();
    }

    /// Files dropped on "Send to phone".
    pub(super) fn deck_send(&mut self, paths: Vec<std::path::PathBuf>) {
        log!("deck: dropped files={}", paths.len());
        let text = match paths.len() {
            1 => "File ready for your phone".to_owned(),
            n => format!("{n} files ready for your phone"),
        };
        self.deck_offer(paths);
        if self.state == crate::intent::IslandState::Expanded {
            self.apply_intent(crate::intent::Intent::ToggleOpen);
        }
        self.hud_alert(HudAlert::Text(Note::Phone, text), 2200);
    }

    /// Files to offer go to T2, which reads which exist and their sizes (no file I/O on T0).
    fn deck_offer(&mut self, paths: Vec<std::path::PathBuf>) {
        if !paths.is_empty() {
            self.worker.send(Job::P8(P8Job::DeckOffer(paths)));
        }
    }

    /// T2 read the files to offer: they join the list (a repeat is skipped, 64 at most) and
    /// every phone is sent the new ones, which an open page saves at once.
    fn deck_offered(&mut self, found: Vec<(std::path::PathBuf, u64)>) {
        let d = &mut self.modules.deck;
        let tried = found.len();
        let added = d.offers.add(found);
        log!(
            "deck: offered files=+{added} of {tried} total={}",
            d.offers.len()
        );
        if added == 0 {
            if tried > 0 && d.offers.len() >= deck::MAX_SHARED {
                self.hud_alert(
                    HudAlert::Text(Note::Warn, format!("{} files at most", deck::MAX_SHARED)),
                    1600,
                );
            }
            return;
        }
        if let Some(s) = d.server.as_mut() {
            // `add` appends, so the new files are the list's last `added`.
            let files = d.offers.files();
            s.publish_remote(Arc::from(proto::offer(&files[files.len() - added..])));
        }
        self.deck_offers_changed();
    }

    /// Withdraws every offered file (Settings › Remote's Clear, the island's Share tile).
    pub(super) fn deck_offer_clear(&mut self) {
        if self.modules.deck.offers.is_empty() {
            return;
        }
        self.modules.deck.offers.clear();
        log!("deck: offered files cleared");
        self.deck_offers_changed();
        self.draw_deck();
        self.settings_refresh();
    }

    /// The offered list changed: the server's copy, then phones on Transfer.
    fn deck_offers_changed(&mut self) {
        let d = &self.modules.deck;
        if let Some(s) = &d.server {
            s.set_shared(d.offers.files().to_vec());
        }
        self.deck_publish_transfer();
    }

    pub(super) fn deck_target(&mut self, t: DeckTarget) {
        match t.0 {
            DeckTile::Power => self.deck_toggle(),
            DeckTile::Share => self.deck_share_toggle(),
            DeckTile::Address => self.settings_open_tab(Category::Remote),
            DeckTile::NetworkSettings => self.deck_open_network(),
            DeckTile::TryAgain => {
                log!("deck: try again");
                self.deck_start();
            }
            DeckTile::Phone if self.modules.deck.mirroring => self.deck_stop_mirror(),
            DeckTile::Phone | DeckTile::Files | DeckTile::Folder => {}
        }
    }

    pub(super) fn draw_deck(&mut self) {
        if !(self.state == IslandState::Expanded && self.island.tab() == Tab::Deck) {
            return;
        }
        self.deck_open_pairing();
        let d = &self.modules.deck;
        let on = d.is_on();
        let address = match &d.link {
            Link::On { addr, port } => format!("{addr}:{port}"),
            _ => match deck::bind_plan(&self.settings.deck.address, self.opts.demo.is_some()) {
                Some((_, true)) => d
                    .status
                    .adapter()
                    .map_or_else(|| "Automatic".to_owned(), |a| a.name.clone()),
                _ => self.settings.deck.address.clone(),
            },
        };
        let shelf = self.modules.shelf.items.len();
        let tiles = [
            DeckTileState {
                on,
                glyph: '\u{E7E8}',
                name: "Remote",
                state: match d.link {
                    Link::Off => "Off".into(),
                    Link::Starting => "Starting".into(),
                    Link::On { .. } => "On".into(),
                    Link::Failed | Link::Public | Link::NoNetwork | Link::OldWindows => {
                        "Not available".into()
                    }
                },
            },
            DeckTileState {
                on: false,
                glyph: '\u{E968}',
                name: "Address",
                state: address,
            },
            DeckTileState {
                on: d.clients > 0,
                glyph: '\u{E8EA}',
                name: "Phone",
                // While a phone mirrors the screen, this tile is its one-click stop.
                state: if d.mirroring {
                    "Mirroring \u{00B7} Stop".into()
                } else if d.clients > 0 {
                    "Connected".into()
                } else {
                    "None yet".into()
                },
            },
            DeckTileState {
                on: false,
                glyph: '\u{E896}',
                name: "Received",
                state: match &d.last_upload {
                    Some((name, _)) => name.clone(),
                    None => "Nothing yet".into(),
                },
            },
            DeckTileState {
                on: !d.offers.is_empty(),
                glyph: '\u{E7B8}',
                name: "Shelf",
                state: if !d.offers.is_empty() {
                    format!("Sharing {}", d.offers.len())
                } else if shelf == 0 {
                    "Empty".into()
                } else {
                    format!("Share {shelf}")
                },
            },
            DeckTileState {
                on: false,
                glyph: '\u{E8B7}',
                name: "Saved in",
                // Downloads\Pilox: the full path does not fit the tile.
                state: "Downloads".into(),
            },
        ];
        let hint = deck_hint(&d.link, d.key.as_ref().map(|k| k.pin.as_str()));
        let notice = deck_notice(&d.link);
        let qr = d.qr.clone();
        if let Err(e) =
            self.content
                .deck
                .set(&self.shaper, qr.as_ref(), &tiles, &hint, notice.as_ref())
        {
            log!("deck view: {:?}", e.code());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    #[test]
    fn scripted_runs_leave_the_owners_pc_alone() {
        assert!(!scripted_skip(&RemoteAction::FocusStart(25)));
        assert!(!scripted_skip(&RemoteAction::FocusEnd));
        assert!(scripted_skip(&RemoteAction::Media(MediaKey::Next)));
        assert!(scripted_skip(&RemoteAction::Power(
            remote::PowerAction::Lock
        )));
        // Home's island controls run in a scripted run (never saved); the owner's sound,
        // screen, playback and reminders are left alone.
        assert!(!scripted_skip(&RemoteAction::IslandTheme(1)));
        assert!(!scripted_skip(&RemoteAction::GameGate(false)));
        assert!(!scripted_skip(&RemoteAction::HideIsland(true)));
        for a in [
            RemoteAction::SeekTo(30),
            RemoteAction::Volume(40),
            RemoteAction::MuteToggle,
            RemoteAction::Brightness(50),
            RemoteAction::ReminderDone(3),
        ] {
            assert!(scripted_skip(&a), "{a:?}");
        }
    }

    #[test]
    fn players_are_named_in_words() {
        assert_eq!(
            player_label("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify"),
            "Spotify"
        );
        assert_eq!(player_label("Spotify.exe"), "Spotify");
        assert_eq!(
            player_label("Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic"),
            "Media Player"
        );
        assert_eq!(player_label("MSEdge"), "Edge");
        assert_eq!(player_label("C:\\Apps\\musicbee.EXE"), "Musicbee");
        assert_eq!(player_label("Vendor.Player_abc!App.Tunes"), "Tunes");
        assert_eq!(player_label("  "), "");
        assert_eq!(player_label("é.exe"), "É");
        assert_eq!(
            player_label(&"x".repeat(40)).chars().count(),
            MAX_PLAYER_CHARS
        );
    }

    #[test]
    fn reminder_times_reach_the_phone_in_unix_ms() {
        assert_eq!(unix_ms(116_444_736_000_000_000), 0);
        assert_eq!(unix_ms(116_444_736_000_000_000 + 15_000_000), 1_500);
    }

    #[test]
    fn hints_follow_the_link() {
        assert!(deck_hint(&Link::Off, None).contains("Remote"));
        let lo = Link::On {
            addr: Ipv4Addr::LOCALHOST,
            port: 1,
        };
        assert!(deck_hint(&lo, Some("123456")).contains("Only this PC"));
        let lan = Link::On {
            addr: Ipv4Addr::new(192, 168, 1, 5),
            port: 1,
        };
        assert!(deck_hint(&lan, Some("123456")).contains("PIN 123456"));
        assert!(deck_hint(&lan, None).contains("Scan"));
        assert!(deck_hint(&Link::Failed, None).contains("not this PC"));
        let public = deck_notice(&Link::Public).unwrap();
        assert!(public.title.contains("public") && public.line.len() <= 60);
        assert!(deck_notice(&Link::NoNetwork).is_some());
        assert!(deck_notice(&Link::Off).is_none());
    }

    #[test]
    fn card_lines_never_rely_on_colour_alone() {
        let (t, tone) = firewall_line(Some(FwStatus::Blocked), false, false);
        assert!(t.contains("blocks") && tone == FwTone::Bad);
        assert_eq!(
            firewall_line(Some(FwStatus::Allowed), false, false).1,
            FwTone::Good
        );
        assert_eq!(
            firewall_line(Some(FwStatus::NoRule), false, false).1,
            FwTone::Warn
        );
        assert!(firewall_line(Some(FwStatus::NoRule), false, true)
            .0
            .ends_with("(cancelled)"));
        assert!(!firewall_line(Some(FwStatus::Allowed), false, true)
            .0
            .contains("cancelled"));
        assert!(firewall_line(None, true, false).0.contains("Waiting"));
        let (p, tone) = profile_line(Some(NetCategory::Public));
        assert!(
            p.contains("Private") && tone == FwTone::Bad,
            "says how to fix it"
        );
        assert_eq!(profile_line(Some(NetCategory::Private)).1, FwTone::Good);
        assert_eq!(
            network_settings_uri(Some(AdapterKind::WiFi)),
            "ms-settings:network-wifi"
        );
        assert_eq!(
            network_settings_uri(Some(AdapterKind::Ethernet)),
            "ms-settings:network-ethernet"
        );
        assert_eq!(network_settings_uri(None), "ms-settings:network-status");
    }
}
