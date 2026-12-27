//! What a Controls tile click does (Phase 9.1), as pure functions the scripts can test without
//! touching the owner's radios, Night light, Focus or power mode: the intent becomes a plan
//! (which API, or which Settings page when the direct switch is unavailable), and the state
//! read back becomes what the tile shows. Never a dead tile.

use std::time::{Duration, Instant};

use crate::platform::radios::{RadioStates, RadioTile};

/// A radio switch the user asked for that the radio has not reported yet. The radio takes
/// seconds (Bluetooth in the owner's test); the tile shows "Turning on…" at once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pending {
    pub on: bool,
    pub since: Instant,
}

/// How long a switch may stay unreported before the tile shows the radio's real state again.
pub const PENDING_MAX: Duration = Duration::from_secs(12);

/// The Controls tiles, in grid order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tile {
    Wifi,
    Bluetooth,
    NightLight,
    Focus,
    Mic,
    Battery,
}

/// Settings pages (learn.microsoft.com, "Launch Windows Settings": the ms-settings URIs).
pub const SETTINGS_WIFI: &str = "ms-settings:network-wifi";
pub const SETTINGS_BLUETOOTH: &str = "ms-settings:bluetooth";
/// Night light's page: the fallback when its CloudStore blob (undocumented; the direct switch,
/// Step 2) is missing or has a layout Pilox does not recognise.
pub const SETTINGS_NIGHT_LIGHT: &str = "ms-settings:nightlight";
/// Focus / Do not disturb's page: Windows ignores an app's quiet-hours write, so the tile
/// opens the page directly.
pub const SETTINGS_FOCUS: &str = "ms-settings:quiethours";
/// Battery saver's page, opened by the Battery tile; Power & sleep on a PC without a battery.
pub const SETTINGS_BATTERY: &str = "ms-settings:batterysaver";
pub const SETTINGS_POWER: &str = "ms-settings:powersleep";
pub const SETTINGS_NOTIFICATIONS: &str = "ms-settings:notifications";
pub const SETTINGS_NETWORK: &str = "ms-settings:network-status";

/// The switch Pilox flips directly on T2, falling back to its Settings page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Toggle {
    NightLight,
}

impl Toggle {
    /// Slot in `HudModule::toggles`.
    pub fn slot(self) -> usize {
        match self {
            Toggle::NightLight => 0,
        }
    }
}

/// What a click does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plan {
    /// Windows.Devices.Radios: Radio.SetStateAsync on every radio of that kind.
    Radio(RadioTile, bool),
    /// The default microphone's mute (IAudioEndpointVolume::SetMute).
    Mic,
    /// A direct switch to the given state (T2), Settings page as its fallback.
    Toggle(Toggle, bool),
    /// ShellExecute of an ms-settings page.
    Settings(&'static str),
    /// A click while the radio is still switching: nothing more to do.
    Wait,
}

/// The plan for a tile click. Pure.
/// `toggles` are the pending direct switches and `states` the last read states, both in
/// `Toggle::slot` order.
pub fn plan(
    tile: Tile,
    radios: RadioStates,
    pending: [Option<Pending>; 2],
    toggles: [Option<Pending>; 1],
    states: [Option<bool>; 1],
    battery: bool,
) -> Plan {
    let radio = |t: RadioTile, state: Option<bool>, p: Option<Pending>, page| match (p, state) {
        (Some(_), _) => Plan::Wait,
        (None, Some(on)) => Plan::Radio(t, !on),
        // No radio of that kind is visible to the app: the page explains why.
        (None, None) => Plan::Settings(page),
    };
    let toggle = |t: Toggle, page| match (toggles[t.slot()], states[t.slot()]) {
        (Some(_), _) => Plan::Wait,
        (None, Some(on)) => Plan::Toggle(t, !on),
        (None, None) => Plan::Settings(page),
    };
    match tile {
        Tile::Wifi => radio(RadioTile::Wifi, radios.wifi, pending[0], SETTINGS_WIFI),
        Tile::Bluetooth => radio(
            RadioTile::Bluetooth,
            radios.bluetooth,
            pending[1],
            SETTINGS_BLUETOOTH,
        ),
        Tile::NightLight => toggle(Toggle::NightLight, SETTINGS_NIGHT_LIGHT),
        Tile::Focus => Plan::Settings(SETTINGS_FOCUS),
        Tile::Mic => Plan::Mic,
        Tile::Battery if battery => Plan::Settings(SETTINGS_BATTERY),
        Tile::Battery => Plan::Settings(SETTINGS_POWER),
    }
}

/// The Battery tile's state text: percent and charger for a PC with a battery, "Desktop / AC"
/// without. `on_ac` is the AC line status as Windows reports it. Pure.
pub fn battery_label(battery: Option<(u8, bool)>) -> String {
    match battery {
        Some((p, true)) => format!("{p}% charging"),
        Some((p, false)) => format!("{p}% \u{b7} On battery"),
        None => "Desktop / AC".to_owned(),
    }
}

/// The Settings page a radio opens when switching it was refused (the radio access setting,
/// or the radio itself). Pure.
pub fn radio_page(t: RadioTile) -> &'static str {
    match t {
        RadioTile::Wifi => SETTINGS_WIFI,
        RadioTile::Bluetooth => SETTINGS_BLUETOOTH,
    }
}

/// The pending switch after a radio reading: cleared once the radio reports the asked state,
/// or after `PENDING_MAX`. Pure.
pub fn settle(p: Option<Pending>, state: Option<bool>, now: Instant) -> Option<Pending> {
    let p = p?;
    if state == Some(p.on) || now.duration_since(p.since) >= PENDING_MAX {
        None
    } else {
        Some(p)
    }
}

/// A radio tile: (lit, state text). A pending switch lights the tile for its target at once.
/// Pure.
pub fn radio_tile(state: Option<bool>, pending: Option<Pending>) -> (Option<bool>, String) {
    match (pending, state) {
        (Some(p), _) => (
            Some(p.on),
            if p.on {
                "Turning on\u{2026}"
            } else {
                "Turning off\u{2026}"
            }
            .to_owned(),
        ),
        (None, Some(true)) => (Some(true), "On".to_owned()),
        (None, Some(false)) => (Some(false), "Off".to_owned()),
        (None, None) => (Some(false), "Settings".to_owned()),
    }
}

/// The intent's name in the one log line every control writes. Pure.
pub fn intent_name(tile: Tile) -> &'static str {
    match tile {
        Tile::Wifi => "wifi",
        Tile::Bluetooth => "bluetooth",
        Tile::NightLight => "night-light",
        Tile::Focus => "focus",
        Tile::Mic => "microphone",
        Tile::Battery => "battery",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(wifi: Option<bool>, bluetooth: Option<bool>) -> RadioStates {
        RadioStates { wifi, bluetooth }
    }

    /// `plan` with no pending direct switch and no toggle state read yet.
    fn plan(tile: Tile, radios: RadioStates, pending: [Option<Pending>; 2], battery: bool) -> Plan {
        super::plan(tile, radios, pending, [None; 1], [None; 1], battery)
    }

    #[test]
    fn battery_label_reads_percent_and_charger() {
        assert_eq!(battery_label(Some((82, true))), "82% charging");
        assert_eq!(battery_label(Some((82, false))), "82% \u{b7} On battery");
        assert_eq!(battery_label(None), "Desktop / AC");
    }

    #[test]
    fn direct_switches_flip_the_read_state() {
        let radios = r(None, None);
        let states = [Some(false)];
        let p = |t| super::plan(t, radios, [None, None], [None; 1], states, true);
        assert_eq!(p(Tile::NightLight), Plan::Toggle(Toggle::NightLight, true));
        assert_eq!(p(Tile::Focus), Plan::Settings(SETTINGS_FOCUS));
        assert_eq!(p(Tile::Battery), Plan::Settings(SETTINGS_BATTERY));
        // No battery: nothing to show, the power page.
        assert_eq!(
            super::plan(
                Tile::Battery,
                radios,
                [None, None],
                [None; 1],
                states,
                false
            ),
            Plan::Settings(SETTINGS_POWER)
        );
        // A switch still running: the second click waits, the tile says so at once.
        let busy = Some(Pending {
            on: true,
            since: Instant::now(),
        });
        assert_eq!(
            super::plan(Tile::NightLight, radios, [None, None], [busy], states, true),
            Plan::Wait
        );
        assert_eq!(radio_tile(states[0], busy).1, "Turning on\u{2026}");
    }

    #[test]
    fn every_tile_does_something() {
        let none = [None, None];
        let radios = r(Some(true), Some(false));
        assert_eq!(
            plan(Tile::Wifi, radios, none, true),
            Plan::Radio(RadioTile::Wifi, false)
        );
        assert_eq!(
            plan(Tile::Bluetooth, radios, none, true),
            Plan::Radio(RadioTile::Bluetooth, true)
        );
        assert_eq!(
            plan(Tile::NightLight, radios, none, true),
            Plan::Settings(SETTINGS_NIGHT_LIGHT)
        );
        assert_eq!(
            plan(Tile::Focus, radios, none, true),
            Plan::Settings(SETTINGS_FOCUS)
        );
        assert_eq!(plan(Tile::Mic, radios, none, true), Plan::Mic);
        assert_eq!(
            plan(Tile::Battery, radios, none, true),
            Plan::Settings(SETTINGS_BATTERY)
        );
        assert_eq!(
            plan(Tile::Battery, radios, none, false),
            Plan::Settings(SETTINGS_POWER)
        );
        // A PC whose radios the app cannot see: the page, not a dead tile.
        assert_eq!(
            plan(Tile::Bluetooth, r(None, None), none, true),
            Plan::Settings(SETTINGS_BLUETOOTH)
        );
    }

    #[test]
    fn a_second_click_while_switching_waits() {
        let p = Pending {
            on: true,
            since: Instant::now(),
        };
        assert_eq!(
            plan(Tile::Bluetooth, r(None, Some(false)), [None, Some(p)], true),
            Plan::Wait
        );
    }

    #[test]
    fn turning_on_shows_at_once_and_settles_on_the_report() {
        let t0 = Instant::now();
        let p = Some(Pending {
            on: true,
            since: t0,
        });
        assert_eq!(
            radio_tile(Some(false), p),
            (Some(true), "Turning on\u{2026}".to_owned())
        );
        assert_eq!(settle(p, Some(false), t0 + Duration::from_secs(2)), p);
        assert_eq!(settle(p, Some(true), t0 + Duration::from_secs(3)), None);
        assert_eq!(settle(p, Some(false), t0 + PENDING_MAX), None, "gave up");
        assert_eq!(radio_tile(Some(true), None), (Some(true), "On".to_owned()));
        let off = Some(Pending {
            on: false,
            since: t0,
        });
        assert_eq!(radio_tile(Some(true), off).1, "Turning off\u{2026}");
    }
}
