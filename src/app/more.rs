//! Phase 8 polish in the app, used by the Settings window since Step 5b: start with Windows,
//! settings export and import, the first-run tips, and the text fields that replace raw
//! settings keys (the weather place and the Deck address in the window, the chat address in
//! the Stream tab's hint line). `field_commit` is the one validation and save path for all
//! three.

use crate::edit::Outcome;
use crate::intent::{Intent, IslandState};
use crate::log;
use crate::modules::hud::{HudAlert, Note};
use crate::platform::{autostart, hotkeys, package, window};
use crate::store::settings::{self, parse_place};
use crate::worker::{Job, P8Job};

use super::data::InputFor;
use super::App;

pub(super) const TIMER_TIPS: usize = 24;
/// The first-run tips, one alert each; the first one with the hotkey that opens the island,
/// when it has one. Pure.
fn tip(i: usize, open: Option<String>) -> Option<String> {
    match (i, open) {
        (0, Some(keys)) => Some(format!("Tip: {keys} opens Pilox")),
        (0, None) => Some("Tip: the top edge opens Pilox".to_owned()),
        (1, _) => Some("Tip: right-click the tray icon".to_owned()),
        (2, _) => Some("Tip: the gear opens Settings".to_owned()),
        _ => None,
    }
}
const TIP_MS: u32 = 4000;
/// A notice waits for the island to be back at rest, and this long more.
pub(super) const TIMER_NOTICE: usize = 71;
const NOTICE_SOON_MS: u32 = 800;
const NOTICE_MS: u32 = 6000;
/// Notices waiting at most.
const MAX_NOTICES: usize = 4;

/// A text field that replaces a raw settings key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Field {
    /// "lat, lon" for the weather (Settings window, Panels).
    Place,
    /// The remote's fixed IPv4 address (Settings window, Remote; empty: automatic).
    DeckAddress,
    /// The pop-out chat address (the Stream tab's hint line).
    ChatUrl,
    /// The obs-websocket password (Settings window, Streaming).
    ObsPassword,
}

impl Field {
    /// The placeholder: what to type, Enter, Esc (the Web tab's grammar).
    pub fn placeholder(self) -> &'static str {
        match self {
            Field::Place => {
                "Type a name (optional), latitude, longitude \u{00B7} Enter saves \u{00B7} Esc cancels"
            }
            Field::DeckAddress => {
                "Type this PC\u{2019}s LAN address (e.g. 192.168.1.20) \u{00B7} Enter saves \u{00B7} Esc cancels"
            }
            Field::ChatUrl => "Paste the pop-out chat address \u{00B7} Enter saves \u{00B7} Esc cancels",
            Field::ObsPassword => "OBS\u{2019}s password \u{00B7} Enter saves \u{00B7} Esc cancels",
        }
    }

    /// What is wrong with a submitted text.
    pub fn refusal(self) -> &'static str {
        match self {
            Field::Place => "Not a latitude, longitude",
            Field::DeckAddress => "Not an IPv4 address of one interface",
            Field::ChatUrl => "Not a web address",
            Field::ObsPassword => "Too long for a password",
        }
    }
}

impl App {
    /// The Stream tab's hint line becomes the chat-address field.
    pub(super) fn open_chat_field(&mut self) {
        // Close an open field first: closing it clears `self.field`, so doing it inside
        // `open_input` (after `field` was set) left the new field without a target, and Enter
        // did nothing (the owner's second click on Weather place, Phase 9.1).
        self.close_input();
        self.field = Some(Field::ChatUrl);
        self.field_edit.clear();
        let r = crate::render::stream_view::FIELD;
        self.open_input(InputFor::Field, (r.x + 12.0, r.y + r.h));
        self.draw_stream();
    }

    /// Validates and saves a submitted field. Returns false (and nothing is saved) for text
    /// the field refuses. What was typed is never logged (an address, a place, a URL).
    pub(super) fn field_commit(&mut self, f: Field, text: &str) -> bool {
        let text = text.trim();
        // The place's name (empty: none typed), applied once the place is accepted.
        let mut named = None;
        let ok = match f {
            Field::Place => match parse_place(text) {
                Some((name, lat, lon)) => {
                    let w = &mut self.settings.weather;
                    w.lat = Some(lat);
                    w.lon = Some(lon);
                    // Typing a place is the owner turning weather on (egress 11).
                    w.enabled = true;
                    named = Some(name);
                    true
                }
                None => false,
            },
            // Empty: back to the chosen adapter's address (loopback is the "automatic" value).
            Field::DeckAddress if text.is_empty() => {
                self.settings.deck.address = "127.0.0.1".to_owned();
                true
            }
            Field::DeckAddress => match crate::modules::deck::parse_bind_address(text) {
                Some(a) => {
                    self.settings.deck.address = a.to_string();
                    true
                }
                None => false,
            },
            Field::ChatUrl => match crate::modules::webdrawer::site_from_input(text) {
                Some(site) => {
                    self.settings.creator.chat_url = site.url;
                    true
                }
                None => false,
            },
            Field::ObsPassword => {
                let fits = text.chars().count() <= settings::MAX_SECRET_CHARS;
                if fits {
                    self.settings.creator.obs_password = text.to_owned();
                    // A running link that was refused tries again with it.
                    self.creator_configure();
                }
                fits
            }
        };
        log!("settings: field {f:?} saved={ok}");
        if ok {
            if let Some(name) = named {
                self.weather_new_place(&name);
            }
            if self.opts.demo.is_none() {
                self.worker.send(Job::SaveSettings(self.settings.to_json()));
            }
        }
        ok
    }

    /// A key in an open field.
    pub(super) fn field_key(&mut self, o: Outcome) {
        let Some(f) = self.field else {
            return;
        };
        match o {
            Outcome::Submit => {
                let text = self.field_edit.text().to_owned();
                let ok = self.field_commit(f, &text);
                self.stream_note = (!ok).then(|| f.refusal().to_owned());
                self.field_edit.clear();
                self.close_input();
            }
            Outcome::Changed => self.draw_stream(),
            _ => {}
        }
    }

    /// The field closed (Enter, Esc, focus lost): the Stream tab shows its hint again.
    pub(super) fn field_closed(&mut self) {
        self.field = None;
        self.draw_stream();
    }

    pub(super) fn autostart_toggle(&mut self) {
        // The owner's toggle is the only writer of the Run key; demos never reach it.
        if self.opts.demo.is_some() {
            return;
        }
        let on = !self.autostart_on;
        if package::packaged() {
            // Windows answers with `AppEvent::Startup`.
            self.worker.send(Job::P8(P8Job::Startup(Some(on))));
            return;
        }
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        if autostart::set(on, &exe.display().to_string()) {
            self.autostart_on = on;
        }
        log!("settings: start with windows={}", self.autostart_on);
        self.settings_refresh();
    }

    /// Reads whether the Run value starts this exe (Settings › General shows it).
    pub(super) fn autostart_read(&mut self) {
        if package::packaged() {
            self.worker.send(Job::P8(P8Job::Startup(None)));
            return;
        }
        let exe = std::env::current_exe()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        self.autostart_on = autostart::read().is_some_and(|v| autostart::is_ours(&v, &exe));
    }

    /// The Store version's startup task, as Windows has it now.
    pub(super) fn on_startup(&mut self, on: bool) {
        self.autostart_on = on;
        log!("settings: start with windows={on}");
        self.settings_refresh();
    }

    pub(super) fn on_settings_io(&mut self, export: bool, ok: bool) {
        self.settings_note = Some(
            match (export, ok) {
                (true, true) => "Exported to Documents\\Pilox\\pilox-settings.json",
                (true, false) => "Export failed",
                (false, _) => "Nothing to import in Documents\\Pilox",
            }
            .to_owned(),
        );
        self.settings_refresh();
    }

    pub(super) fn on_settings_imported(&mut self, bytes: Vec<u8>) {
        match settings::import_json(&bytes, &self.settings) {
            Some(s) => {
                self.settings_replace(s);
                self.settings_note = Some("Imported".to_owned());
                log!("settings: imported");
            }
            None => self.settings_note = Some("The import file is not a settings file".to_owned()),
        }
        self.settings_refresh();
    }

    /// A whole new settings value (import, Reset defaults) through the normal apply and save
    /// path, and every module that reads its part of it.
    pub(super) fn settings_replace(&mut self, s: settings::Settings) {
        let notch = s.taskbar_notch;
        let lyrics = s.lyrics;
        let wallpaper = self.settings.wallpaper.clone();
        let calendar = self.settings.calendar.link != s.calendar.link;
        self.settings = s;
        self.modules.web.sites = self.settings.web.sites.clone();
        self.media_lyrics_setting(lyrics);
        if let Err(e) = self.apply_settings(self.opts.demo.is_none()) {
            log!("settings apply failed: {:?}", e.code());
        }
        self.sync_widgets();
        self.widget_services();
        self.refresh_widget_texts();
        self.creator_configure();
        self.agents_configure();
        if self.late_started {
            // Before that `data_start` does it.
            self.clip_listen();
        }
        if calendar {
            self.calendar_configure();
        }
        self.taskbar_set(notch, false);
        if self.dock.is_some() {
            self.dock_relist();
            self.dock_autohide_apply();
        }
        if wallpaper != self.settings.wallpaper {
            let file = std::mem::replace(&mut self.settings.wallpaper, wallpaper);
            self.wallpaper_set(file, false);
        }
    }

    /// The first-run tips (and "Show again"): one alert after another.
    pub(super) fn tips_start(&mut self) {
        self.tip = 0;
        self.on_tips_timer();
    }

    pub(super) fn on_tips_timer(&mut self) {
        let open = self.hotkeys.text(hotkeys::OPEN);
        let open = open.and_then(|(keys, works)| works.then_some(keys));
        let Some(text) = tip(self.tip, open) else {
            return;
        };
        self.hud_alert(HudAlert::Text(Note::Info, text), TIP_MS);
        log!("tips: {}", self.tip + 1);
        self.tip += 1;
        if tip(self.tip, None).is_some() {
            window::set_timer(&self.proxy, TIMER_TIPS, TIP_MS + 600);
        }
    }

    /// Something went wrong that the user has to know: one alert, as soon as the island can
    /// show it.
    pub(super) fn notice(&mut self, text: &'static str) {
        if self.notices.len() < MAX_NOTICES && !self.notices.contains(&text) {
            self.notices.push(text);
        }
        self.notice_soon();
    }

    /// The island came back to rest (or a notice came while it is): the next one is due.
    pub(super) fn notice_soon(&mut self) {
        if !self.notices.is_empty() && self.late_started {
            window::set_timer(&self.proxy, TIMER_NOTICE, NOTICE_SOON_MS);
        }
    }

    pub(super) fn on_notice_timer(&mut self) {
        window::kill_timer(&self.proxy, TIMER_NOTICE);
        // An alert never replaces an open card: it waits for the next rest.
        if self.state != IslandState::Compact || self.hover.inside || self.notices.is_empty() {
            return;
        }
        let text = self.notices.remove(0);
        log!("notice: shown");
        self.hud_alert(HudAlert::Text(Note::Warn, text.to_owned()), NOTICE_MS);
    }

    /// Pilox was started a second time: whoever did it looks for the island.
    pub(super) fn open_asked(&mut self) {
        log!("instance: asked to open");
        // An open card or drawer is found already; the intent would close it.
        let open = matches!(self.state, IslandState::Expanded | IslandState::Drawer);
        if self.shown && !open {
            self.game_hotkey();
            self.apply_intent(Intent::ToggleOpen);
        }
    }

    /// Registers or releases the global hotkeys as the settings say; also picks up a keyboard
    /// layout that was installed since. Does nothing when neither changed.
    pub(super) fn hotkeys_sync(&mut self) {
        if !self.hotkeys.set(self.settings.global_hotkeys) {
            return;
        }
        log!("hotkeys: on={}", self.settings.global_hotkeys);
        for (text, code) in self.hotkeys.conflicts() {
            log!("hotkey {text} not registered: 0x{:08X}", code as u32);
        }
        if !self.settings.global_hotkeys {
            self.card_keys = None;
        }
    }

    /// At the late start: the tips on the very first run (settings.json did not exist), and
    /// the file written so they show once.
    pub(super) fn first_run(&mut self) {
        if self.settings.first_run && self.opts.demo.is_none() {
            self.settings.first_run = false;
            self.worker.send(Job::SaveSettings(self.settings.to_json()));
            self.tips_start();
        }
        self.notice_soon();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_say_how_to_finish() {
        for f in [
            Field::Place,
            Field::DeckAddress,
            Field::ChatUrl,
            Field::ObsPassword,
        ] {
            assert!(f.placeholder().contains("Enter saves"));
            assert!(f.placeholder().contains("Esc cancels"));
            assert!(!f.refusal().is_empty());
        }
    }

    #[test]
    fn the_first_tip_names_a_way_that_works() {
        let keys = Some("Ctrl+Alt+Win+N".to_owned());
        assert_eq!(
            tip(0, keys).as_deref(),
            Some("Tip: Ctrl+Alt+Win+N opens Pilox")
        );
        assert!(tip(0, None).is_some_and(|t| t.contains("top edge")));
        assert!(tip(2, None).is_some() && tip(3, None).is_none());
    }

    #[test]
    fn notices_fit_the_alert() {
        use crate::render::hud_view::TEXT_MAX;
        use crate::render::text::{styles, TextShaper};
        use crate::store::{db, settings::Trouble};
        let d2d = crate::render::shape::factory().expect("d2d");
        let shaper = TextShaper::new(&d2d).expect("shaper");
        for text in [
            Trouble::Damaged.text(),
            Trouble::Locked.text(),
            db::REPLACED_TEXT,
            db::NOT_SAVED_TEXT,
            crate::platform::mf::MISSING_TEXT,
        ] {
            let w = shaper.measure(text, styles::TITLE).expect("width");
            assert!(w <= TEXT_MAX, "{w}: {text}");
        }
        let keys = Some("Ctrl+Alt+Win+N".to_owned());
        for text in [tip(0, keys), tip(0, None), tip(1, None), tip(2, None)] {
            let text = text.expect("tip");
            let w = shaper.measure(&text, styles::TITLE).expect("width");
            assert!(w <= TEXT_MAX, "{w}: {text}");
        }
    }
}
