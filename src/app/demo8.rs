//! Phase 8's view bookkeeping and `--demo` steps (no input is ever injected: the demo fires
//! the intents the pointer would). The Deck, agents and taskbar scenarios drive the gates in
//! scripts\deck.ps1, agents.ps1 and taskbar.ps1; `all` is the 10-minute soak (G7).

use windows::Win32::Foundation::HWND;

use crate::intent::{Intent, IslandState};
use crate::log;
use crate::modules::agents::hook::AskDecision;
use crate::modules::widgets::textclock::Plate;
use crate::platform::textinput::TextEvent;
use crate::render::card::Tab;
use crate::render::settings_view::{Category, TextField};

use super::App;

pub const STEP_DECK_ON: u8 = 1;
pub const STEP_DECK_OFF: u8 = 2;
pub const STEP_DECK_FORGET: u8 = 3;
pub const STEP_PHONES: u8 = 75;
pub const STEP_SETTINGS_REMOTE: u8 = 35;
/// Launcher apps sub-view clicks: Edit, quick-add, Remove, scroll, Back (base + 0..=4).
pub const STEP_LAUNCHER: u8 = 60;
/// A demo track (with its cover) and the demo permission request, for the phone page.
pub const STEP_DECK_SHOW: u8 = 70;
/// "Allow screen mirroring" off for the rest of the run (not saved): the 403 gate.
pub const STEP_MIRROR_DENY: u8 = 71;
/// Send to phone: the test folder's `offer` files (a scripted run's stand-in for the picker).
pub const STEP_OFFER: u8 = 72;
/// Send to phone's Clear.
pub const STEP_OFFER_CLEAR: u8 = 73;
pub const STEP_AGENT_THINKING: u8 = 10;
pub const STEP_AGENT_RUNNING: u8 = 11;
pub const STEP_AGENT_NEEDS: u8 = 12;
pub const STEP_AGENT_DONE: u8 = 13;
pub const STEP_AGENT_ENDED: u8 = 14;
pub const STEP_NOTCH_ON: u8 = 20;
pub const STEP_NOTCH_OFF: u8 = 21;
pub const STEP_TAB_AGENTS: u8 = 30;
pub const STEP_TAB_DECK: u8 = 31;
pub const STEP_COLLAPSE: u8 = 32;
pub const STEP_TAB_SETTINGS_MORE: u8 = 33;
pub const STEP_TAB_STREAM: u8 = 34;
pub const STEP_FIELD_PLACE: u8 = 40;
pub const STEP_FIELD_TYPE: u8 = 41;
pub const STEP_NET_PROBE: u8 = 42;
pub const STEP_TAB_CONTROLS: u8 = 43;
pub const STEP_TAB_NOTIFICATIONS: u8 = 44;
pub const STEP_DOCK_HOVER: u8 = 45;
pub const STEP_DOCK_TRAY: u8 = 46;
pub const STEP_DOCK_APP: u8 = 47;
pub const STEP_WALL_ON: u8 = 48;
pub const STEP_WALL_OFF: u8 = 49;
pub const STEP_DOCK_AWAY: u8 = 54;
pub const STEP_DOCK_BACK: u8 = 55;
pub const STEP_DOCK_MENU: u8 = 56;
pub const STEP_DOCK_MENU_END: u8 = 57;
pub const STEP_GLASS_DARK: u8 = 58;
pub const STEP_GLASS_CLEAR: u8 = 59;
pub const STEP_GLASS_DRAG: u8 = 74;
pub const STEP_DOCK_START: u8 = 76;
pub const STEP_DOCK_QUICK: u8 = 77;
pub const STEP_DOCK_CLOCK: u8 = 78;
pub const STEP_ASK_FAKE: u8 = 50;
pub const STEP_ASK_ALLOW: u8 = 51;
pub const STEP_ASK_DENY: u8 = 52;
pub const STEP_ASK_DISMISS: u8 = 53;

impl App {
    /// The visible view may have changed: Phase 8 views redraw, and a field whose view went
    /// away closes.
    pub(super) fn phase8_view_changed(&mut self) {
        let expanded = self.state == IslandState::Expanded;
        // The chat-address field lives in the Stream tab's hint line.
        if self.field.is_some() && !(expanded && self.island.tab() == Tab::Stream) {
            self.close_input();
        }
        self.draw_agents();
        self.draw_deck();
    }

    pub(super) fn is_dock(&self, hwnd: HWND) -> bool {
        self.dock.as_ref().is_some_and(|d| d.window.hwnd() == hwnd)
    }

    fn demo_open(&mut self, tab: Tab) {
        self.select_tab(tab);
        if self.state != IslandState::Expanded {
            self.apply_intent(Intent::ToggleOpen);
        }
    }

    pub(super) fn demo_phase8(&mut self, step: u8) {
        log!("demo step {step}");
        match step {
            STEP_DECK_ON => {
                if !self.modules.deck.is_on() {
                    self.deck_toggle();
                }
            }
            STEP_DECK_OFF => self.deck_off("demo"),
            STEP_DECK_FORGET => self.deck_forget(0),
            STEP_PHONES => self.demo_phones(),
            STEP_SETTINGS_REMOTE => self.settings_open_tab(Category::Remote),
            STEP_MIRROR_DENY => {
                if self.settings.deck.allow_mirror {
                    self.deck_toggle_mirror(false);
                }
            }
            STEP_DECK_SHOW => {
                self.demo_lyrics(super::media::STEP_LYRICS_START);
                self.demo_ask();
            }
            STEP_OFFER => self.deck_offer_pick(0),
            STEP_OFFER_CLEAR => self.deck_offer_clear(),
            s if (STEP_LAUNCHER..STEP_LAUNCHER + 5).contains(&s) => {
                self.demo_launcher(s - STEP_LAUNCHER)
            }
            STEP_AGENT_THINKING => self.demo_agent_line("thinking", ""),
            STEP_AGENT_RUNNING => self.demo_agent_line("running", "Bash"),
            STEP_AGENT_NEEDS => self.demo_agent_line("needs_approval", ""),
            STEP_AGENT_DONE => self.demo_agent_line("done", ""),
            STEP_AGENT_ENDED => self.demo_agent_line("ended", ""),
            STEP_ASK_FAKE => self.demo_ask(),
            // The intents the card's pills fire, on whatever request is pending (the fake or
            // the script's real one).
            STEP_ASK_ALLOW => self.answer_ask(AskDecision::Allow),
            STEP_ASK_DENY => self.answer_ask(AskDecision::Deny),
            STEP_ASK_DISMISS => self.answer_ask(AskDecision::Dismiss),
            STEP_NOTCH_ON => self.taskbar_set(true, false),
            STEP_NOTCH_OFF => self.taskbar_set(false, false),
            STEP_WALL_ON => {
                let file = self.opts.wallpaper.clone().unwrap_or_default();
                self.wallpaper_set(file, false);
            }
            STEP_WALL_OFF => self.wallpaper_set(String::new(), false),
            STEP_DOCK_HOVER => self.demo_dock(false),
            STEP_DOCK_TRAY => self.dock_click(crate::render::taskbar_view::DockTarget::Tray),
            STEP_DOCK_APP => self.demo_dock(true),
            STEP_DOCK_START => self.dock_click(crate::render::taskbar_view::DockTarget::Start),
            STEP_DOCK_QUICK => self.dock_click(crate::render::taskbar_view::DockTarget::Quick),
            STEP_DOCK_CLOCK => self.dock_click(crate::render::taskbar_view::DockTarget::Clock),
            STEP_GLASS_DARK => self.demo_plate(Plate::Dark),
            STEP_GLASS_CLEAR => self.demo_plate(Plate::Clear),
            STEP_GLASS_DRAG => self.demo_glass_drag(),
            STEP_DOCK_AWAY => {
                self.dock_leave();
                self.dock_autohide_set(true, false);
            }
            STEP_DOCK_BACK => self.dock_return(),
            STEP_DOCK_MENU => self.demo_dock_menu(),
            STEP_DOCK_MENU_END => crate::platform::tray::end_menu(),
            STEP_TAB_AGENTS => self.demo_open(Tab::Agents),
            STEP_TAB_DECK => self.demo_open(Tab::Deck),
            STEP_TAB_STREAM => self.demo_open(Tab::Stream),
            STEP_TAB_SETTINGS_MORE => self.settings_open_tab(Category::Panels),
            // The weather place is a Settings-window field since Step 5b.
            STEP_FIELD_PLACE => self.settings_open_field(TextField::Place),
            STEP_NET_PROBE => {
                self.worker
                    .send(crate::worker::Job::P8(crate::worker::P8Job::NetProbe));
            }
            STEP_TAB_CONTROLS => self.demo_open(Tab::Controls),
            STEP_TAB_NOTIFICATIONS => self.demo_open(Tab::Notifications),
            STEP_FIELD_TYPE => {
                // Not a place: the refusal path (a valid place would start the weather service,
                // a network egress no test may open).
                for c in "here".chars() {
                    self.settings_text(TextEvent::Char(c));
                }
                self.settings_text(TextEvent::Enter);
            }
            STEP_COLLAPSE => {
                self.settings_close();
                if self.state == IslandState::Expanded {
                    self.apply_intent(Intent::ToggleOpen);
                }
            }
            _ => {}
        }
    }
}

/// `--demo --scenario deck`: on at 7 s, the Deck tab 22-27 s, its first phone removed at 30 s,
/// off at 32 s
/// (scripts\deck.ps1).
pub const DEMO_DECK_STEPS: [(u64, u8); 5] = [
    (7_000, STEP_DECK_ON),
    (22_000, STEP_TAB_DECK),
    (27_000, STEP_COLLAPSE),
    (30_000, STEP_DECK_FORGET),
    (32_000, STEP_DECK_OFF),
];
/// `--demo --scenario remote`: the remote on (loopback) at 1.5 s, the test folder's `offer`
/// files offered at 2 s, Settings › Remote from 3 s, its list of phones from 11 s
/// (scripts\shots.ps1 -Remote), closed and off at 20 s.
pub const DEMO_REMOTE_STEPS: [(u64, u8); 6] = [
    (1_500, STEP_DECK_ON),
    // Send to phone with files offered (shots.ps1 puts two in the test folder's `offer`).
    (2_000, STEP_OFFER),
    (3_000, STEP_SETTINGS_REMOTE),
    (11_000, STEP_PHONES),
    (20_000, STEP_COLLAPSE),
    (21_000, STEP_DECK_OFF),
];
/// `--demo --scenario launcher`: the remote on (loopback), Settings › Remote at 3 s (shot at
/// 4.5 s), Edit › at 5 s, a quick-add chip at 6.2 s (shot at 7.5 s), the list scrolled at 8.5 s
/// (shot at 9.5 s), back at 12 s; closed and off at 20 s (scripts\shots.ps1 -Remote).
pub const DEMO_LAUNCHER_STEPS: [(u64, u8); 8] = [
    (1_500, STEP_DECK_ON),
    (3_000, STEP_SETTINGS_REMOTE),
    (5_000, STEP_LAUNCHER),
    (6_200, STEP_LAUNCHER + 1),
    (8_500, STEP_LAUNCHER + 3),
    (12_000, STEP_LAUNCHER + 4),
    (20_000, STEP_COLLAPSE),
    (21_000, STEP_DECK_OFF),
];
/// `--demo --scenario deckcycle`: the remote on at 8, 16 and 24 s, off at 12, 20 and 28 s
/// (scripts\deck.ps1 samples handles after each off and opens a stream while each is on).
pub const DEMO_DECK_CYCLE_STEPS: [(u64, u8); 6] = [
    (8_000, STEP_DECK_ON),
    (12_000, STEP_DECK_OFF),
    (16_000, STEP_DECK_ON),
    (20_000, STEP_DECK_OFF),
    (24_000, STEP_DECK_ON),
    (28_000, STEP_DECK_OFF),
];
/// `--demo --scenario deckshow`: the remote on (loopback) at 1 s, a demo track and the demo
/// permission request at 6.5 s (after the media source's first read), left as they are (the
/// phone page's screenshots).
pub const DEMO_DECK_SHOW_STEPS: [(u64, u8); 2] = [(1_000, STEP_DECK_ON), (6_500, STEP_DECK_SHOW)];
/// `--demo --scenario mirror`: the remote on (loopback) at 1 s, screen mirroring disallowed at
/// 100 s, off at 106 s (scripts\deck.ps1's M gate drives the mirror sessions over loopback).
pub const DEMO_MIRROR_STEPS: [(u64, u8); 3] = [
    (1_000, STEP_DECK_ON),
    (100_000, STEP_MIRROR_DENY),
    (106_000, STEP_DECK_OFF),
];
/// `--demo --scenario deckon`: the remote on (loopback) at 1 s and left on (measure.ps1 -DeckOn).
pub const DEMO_DECK_ON_STEPS: [(u64, u8); 1] = [(1_000, STEP_DECK_ON)];
/// `--demo --scenario deckoffer` (scripts\deck.ps1 R9): the remote on at 1 s, the test folder's
/// files offered at 10 s, Clear at 24 s, offered again at 27 s, the remote off at 30 s and on
/// again at 32 s (the offers outlive it).
pub const DEMO_DECK_OFFER_STEPS: [(u64, u8); 6] = [
    (1_000, STEP_DECK_ON),
    (10_000, STEP_OFFER),
    (24_000, STEP_OFFER_CLEAR),
    (27_000, STEP_OFFER),
    (30_000, STEP_DECK_OFF),
    (32_000, STEP_DECK_ON),
];
/// `--demo --scenario pairing` (scripts\pairing.ps1): the remote on at 1 s, then Allow, Deny and
/// the close glyph for the phones the script sends 3 s before each.
pub const DEMO_PAIRING_STEPS: [(u64, u8); 4] = [
    (1_000, STEP_DECK_ON),
    (9_000, STEP_ASK_ALLOW),
    (14_000, STEP_ASK_DENY),
    (19_000, STEP_ASK_DISMISS),
];
/// `--demo --scenario agents`: the Agents tab after the script's hooks (scripts\agents.ps1).
pub const DEMO_AGENTS_STEPS: [(u64, u8); 2] = [(26_000, STEP_TAB_AGENTS), (30_000, STEP_COLLAPSE)];
/// `--demo --scenario permission` (scripts\agents.ps1 -Ask): a session thinking (the live
/// dot), the fake `Bash: cargo test` card held 6-10 s (screenshots at 9 s) and dismissed, then
/// Allow, Deny and Dismiss for the script's real requests sent at 12, 16 and 20 s.
pub const DEMO_PERMISSION_STEPS: [(u64, u8); 6] = [
    (3_000, STEP_AGENT_THINKING),
    (6_000, STEP_ASK_FAKE),
    (10_000, STEP_ASK_DISMISS),
    (14_000, STEP_ASK_ALLOW),
    (18_000, STEP_ASK_DENY),
    (22_000, STEP_ASK_DISMISS),
];
/// `--demo --scenario wallpaper --wallpaper <file>` (scripts\wallpaper.ps1): the picture or
/// video from 7 s to 14 s, then the owner's own back.
pub const DEMO_WALLPAPER_STEPS: [(u64, u8); 2] = [(7_000, STEP_WALL_ON), (14_000, STEP_WALL_OFF)];
/// `--demo --scenario taskbar` (scripts\taskbar.ps1): the dock on at 7 s, its last app hovered
/// (the script's picture), the hidden icons opened over the dock, that app brought to the front
/// (the icons close), auto-hide on (the dock goes away by itself), back as if the pointer
/// touched the edge, and the dock off at 18 s. The forced-kill run stops Pilox at 9.5 s.
pub const DEMO_TASKBAR_STEPS: [(u64, u8); 7] = [
    (7_000, STEP_NOTCH_ON),
    (8_400, STEP_DOCK_HOVER),
    (10_000, STEP_DOCK_TRAY),
    (11_500, STEP_DOCK_APP),
    (13_000, STEP_DOCK_AWAY),
    (16_500, STEP_DOCK_BACK),
    (18_000, STEP_NOTCH_OFF),
];
/// `--demo --scenario widgetglass` (scripts\widgetglass.ps1): Clear widgets from the start, a
/// drag, then Dark, and Clear and Dark four times more: the glass has to leave nothing behind.
pub const DEMO_WIDGET_GLASS_STEPS: [(u64, u8); 10] = [
    (17_500, STEP_GLASS_DRAG),
    (19_000, STEP_GLASS_DARK),
    (27_000, STEP_GLASS_CLEAR),
    (28_500, STEP_GLASS_DARK),
    (29_500, STEP_GLASS_CLEAR),
    (31_000, STEP_GLASS_DARK),
    (32_000, STEP_GLASS_CLEAR),
    (33_500, STEP_GLASS_DARK),
    (34_500, STEP_GLASS_CLEAR),
    (36_000, STEP_GLASS_DARK),
];
/// `--demo --scenario dockmenu` (scripts\taskbar.ps1 -Menu): the last app's name, then its menu.
pub const DEMO_DOCK_MENU_STEPS: [(u64, u8); 4] = [
    (3_000, STEP_NOTCH_ON),
    (6_000, STEP_DOCK_HOVER),
    (7_500, STEP_DOCK_MENU),
    (9_500, STEP_DOCK_MENU_END),
];
/// `--demo --scenario dockpanels` (scripts\dockpanels.ps1), what users of 1.0.0 did: the hidden
/// icons asked for while Start is open, then every panel clicked twice; the last app of the dock
/// and Pilox's Settings brought to the front from the desktop.
pub const DEMO_DOCK_PANEL_STEPS: [(u64, u8); 10] = [
    (7_000, STEP_NOTCH_ON),
    (8_500, STEP_DOCK_START),
    (10_000, STEP_DOCK_TRAY),
    (11_700, STEP_DOCK_TRAY),
    (12_800, STEP_DOCK_QUICK),
    (14_000, STEP_DOCK_QUICK),
    (15_200, STEP_DOCK_CLOCK),
    (16_400, STEP_DOCK_CLOCK),
    (19_000, STEP_DOCK_APP),
    (23_000, STEP_SETTINGS_REMOTE),
];
/// `--demo --scenario fix` (Phase 9.1): the owner's 12:34 hang path (since Step 5b in the
/// Settings window: Panels, the weather field focused, then focused again while focused, as
/// the owner's second click did, then a refused entry), then the Controls and Notifications tabs (screenshots), the Deck tab with
/// the network read (no socket) and the Deck on loopback and off.
pub const DEMO_FIX_STEPS: [(u64, u8); 13] = [
    (3_000, STEP_TAB_SETTINGS_MORE),
    (4_000, STEP_FIELD_PLACE),
    (5_000, STEP_FIELD_PLACE),
    (5_050, STEP_FIELD_PLACE),
    (6_000, STEP_FIELD_PLACE),
    (7_000, STEP_FIELD_TYPE),
    (9_000, STEP_COLLAPSE),
    (10_000, STEP_TAB_CONTROLS),
    (13_000, STEP_TAB_NOTIFICATIONS),
    (16_000, STEP_TAB_DECK),
    (17_000, STEP_NET_PROBE),
    (19_000, STEP_DECK_ON),
    (23_000, STEP_DECK_OFF),
];

/// One step of the soak cycle: what it posts.
#[derive(Clone, Copy)]
pub enum Soak {
    Expand(bool),
    Tab,
    Theme,
    Web(u8),
    Creator(u8),
    P8(u8),
}

/// The soak's cycle length; the last `SOAK_REST_MS` of the run is quiet (the island rests and
/// trims, and the script checks the idle budget).
pub const SOAK_CYCLE_MS: u64 = 60_000;
pub const SOAK_REST_MS: u64 = 40_000;

/// `--demo <s> --scenario all` (G7): every 60 s the card opens and steps through all ten
/// tabs, a theme changes, the Deck starts, shows and stops, an agent session runs into a
/// "needs" alert and ends, the web drawer opens a local page and closes, and the fake OBS
/// stream records and streams over the Stream tab. (The Settings window is a separate
/// top-level window with its own gate, `measure.ps1 -SettingsWindow`.)
pub const SOAK_STEPS: [(u64, Soak); 35] = [
    (0, Soak::Expand(true)),
    (1_300, Soak::Tab),
    (2_600, Soak::Tab),
    (3_900, Soak::Tab),
    (5_200, Soak::Tab),
    (6_500, Soak::Tab),
    (7_800, Soak::Tab),
    (9_100, Soak::Tab),
    (10_400, Soak::Tab),
    (11_700, Soak::Tab),
    (13_000, Soak::Tab),
    (15_000, Soak::Theme),
    (16_000, Soak::Expand(false)),
    (18_000, Soak::P8(STEP_DECK_ON)),
    (20_000, Soak::P8(STEP_TAB_DECK)),
    (23_000, Soak::P8(STEP_COLLAPSE)),
    (25_000, Soak::P8(STEP_DECK_OFF)),
    (26_000, Soak::P8(STEP_AGENT_THINKING)),
    (27_000, Soak::P8(STEP_AGENT_RUNNING)),
    (28_000, Soak::P8(STEP_AGENT_NEEDS)),
    (32_000, Soak::P8(STEP_AGENT_DONE)),
    (33_000, Soak::P8(STEP_TAB_AGENTS)),
    (36_000, Soak::P8(STEP_COLLAPSE)),
    (37_000, Soak::P8(STEP_AGENT_ENDED)),
    (38_000, Soak::Web(super::web::STEP_OPEN)),
    (42_000, Soak::Web(super::web::STEP_CLOSE)),
    (45_000, Soak::Creator(0)),
    (45_200, Soak::Creator(1)),
    (45_800, Soak::Creator(2)),
    (46_000, Soak::Creator(3)),
    (49_000, Soak::Creator(4)),
    (51_000, Soak::P8(STEP_TAB_STREAM)),
    (54_000, Soak::P8(STEP_COLLAPSE)),
    (55_000, Soak::Creator(7)),
    (56_000, Soak::Creator(8)),
];

/// Runs the soak timeline on the demo thread until `end` (cycles stop `SOAK_REST_MS` before
/// it). Returns false when the demo was stopped.
pub fn run_soak(
    stop: &crate::platform::Event,
    start: std::time::Instant,
    end: std::time::Instant,
) -> bool {
    use crate::event::{post_event, AppEvent};
    use std::time::Duration;
    let last = end
        .checked_sub(Duration::from_millis(SOAK_REST_MS))
        .unwrap_or(start);
    let mut cycle = 0u64;
    loop {
        for &(at, step) in &SOAK_STEPS {
            let due = start + Duration::from_millis(cycle * SOAK_CYCLE_MS + at);
            if due >= last {
                return true;
            }
            let wait = due.saturating_duration_since(std::time::Instant::now());
            if !matches!(
                stop.wait(Some(wait.as_millis() as u32)),
                crate::platform::Wait::Timeout
            ) {
                return false;
            }
            post_event(match step {
                Soak::Expand(expand) => AppEvent::Demo { expand },
                Soak::Tab => AppEvent::DemoTab,
                Soak::Theme => AppEvent::DemoTheme,
                Soak::Web(s) => AppEvent::DemoWeb(s),
                Soak::Creator(s) => AppEvent::DemoCreator(s),
                Soak::P8(s) => AppEvent::DemoPhase8(s),
            });
        }
        cycle += 1;
    }
}
