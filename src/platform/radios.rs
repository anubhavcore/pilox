//! Wi-Fi and Bluetooth radios (ARCHITECTURE §9.8) through Windows.Devices.Radios. The radio
//! objects live on T2 with a StateChanged subscription each; handlers only call a `fn` sink
//! (docs/RULES.md §3). Airplane mode is "every radio off". Setting a radio happens only on the
//! user's click and is never exercised by the scripts.

use windows::core::Result;
use windows::Devices::Radios::{Radio, RadioAccessStatus, RadioKind, RadioState};
use windows::Foundation::TypedEventHandler;

/// Radios watched (a PC has one or two of each kind at most).
const MAX_RADIOS: usize = 8;

/// Radio states for the Controls tiles; None when the PC has no radio of that kind.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RadioStates {
    pub wifi: Option<bool>,
    pub bluetooth: Option<bool>,
}

impl RadioStates {
    /// Airplane mode as Windows shows it: there are radios and all of them are off. Pure.
    pub fn airplane(&self) -> bool {
        let known = [self.wifi, self.bluetooth];
        known.iter().any(Option::is_some) && known.iter().all(|s| *s != Some(true))
    }
}

/// Which radio a tile controls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RadioTile {
    Wifi,
    Bluetooth,
}

pub type RadioSink = fn();

pub struct RadioWatch {
    radios: Vec<(Radio, i64)>,
}

impl RadioWatch {
    /// Enumerates the radios and subscribes to their state changes. Blocking: T2 only.
    pub fn open(sink: RadioSink) -> Result<Self> {
        let list = Radio::GetRadiosAsync()?.join()?;
        let n = list.Size()?.min(MAX_RADIOS as u32);
        let mut radios = Vec::with_capacity(n as usize);
        for i in 0..n {
            let r = list.GetAt(i)?;
            let token = r.StateChanged(&TypedEventHandler::new(move |_, _| {
                sink();
                Ok(())
            }))?;
            radios.push((r, token));
        }
        Ok(Self { radios })
    }

    pub fn states(&self) -> RadioStates {
        let mut s = RadioStates::default();
        for (r, _) in &self.radios {
            let on = r.State().map(|st| st == RadioState::On).unwrap_or(false);
            match r.Kind() {
                Ok(RadioKind::WiFi) => s.wifi = Some(s.wifi.unwrap_or(false) | on),
                Ok(RadioKind::Bluetooth) => s.bluetooth = Some(s.bluetooth.unwrap_or(false) | on),
                _ => {}
            }
        }
        s
    }

    /// Turns every radio of `tile`'s kind on or off. Blocking: T2 only.
    pub fn set(&self, tile: RadioTile, on: bool) -> Result<bool> {
        if Radio::RequestAccessAsync()?.join()? != RadioAccessStatus::Allowed {
            return Ok(false);
        }
        let kind = match tile {
            RadioTile::Wifi => RadioKind::WiFi,
            RadioTile::Bluetooth => RadioKind::Bluetooth,
        };
        let state = if on { RadioState::On } else { RadioState::Off };
        let mut ok = true;
        for (r, _) in &self.radios {
            if r.Kind()? == kind {
                ok &= r.SetStateAsync(state)?.join()? == RadioAccessStatus::Allowed;
            }
        }
        Ok(ok)
    }
}

impl Drop for RadioWatch {
    fn drop(&mut self) {
        for (r, token) in &self.radios {
            let _ = r.RemoveStateChanged(*token);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn airplane_means_radios_exist_and_all_are_off() {
        let s = |wifi, bluetooth| RadioStates { wifi, bluetooth };
        assert!(s(Some(false), Some(false)).airplane());
        assert!(s(Some(false), None).airplane());
        assert!(!s(Some(true), Some(false)).airplane());
        assert!(!s(None, Some(true)).airplane());
        assert!(!s(None, None).airplane(), "no radios is not airplane mode");
    }
}
