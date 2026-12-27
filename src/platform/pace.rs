//! How often the glass looks at what is behind it, matched to the PC it runs on: the display's
//! refresh rate, whether the graphics chip shares the CPU's memory, battery or mains, and what a
//! look really costs there. Only the background follows this pace. Pilox's own motion, the
//! glass's shape and its light always run at the display's full rate.

use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D11::{
    ID3D11Device, D3D11_FEATURE_D3D11_OPTIONS2, D3D11_FEATURE_DATA_D3D11_OPTIONS2,
};
use windows::Win32::Graphics::Dwm::{DwmGetCompositionTimingInfo, DWM_TIMING_INFO};

/// Looks per second aimed at: with graphics that share the CPU's memory or on battery, and with
/// a graphics card of its own on mains.
const SHARED_HZ: f32 = 30.0;
const CARD_HZ: f32 = 60.0;
/// Heavily frosted glass (the Settings window) hides fine motion and is the largest surface: it
/// looks this much less often.
const FROSTED: f32 = 0.6;
/// A look may take this share of the time between two; above it the pace halves, and it doubles
/// again once that would leave half as much.
const LOAD: f32 = 0.20;
const MAX_SLOWER: u32 = 2;
/// The display, the battery and the cost are looked at again this often, while there are frames.
const REVIEW: Duration = Duration::from_secs(2);
/// Assumed when DWM does not say.
const USUAL_HZ: f32 = 60.0;
/// The pointer's light was tuned at this rate.
const TUNED_HZ: f32 = 144.0;

/// Time between two looks, ms: a whole number of refreshes near `target` looks per second,
/// doubled `slower` times. Pure.
fn interval(refresh: f32, target: f32, slower: u32) -> f32 {
    let n = (refresh / target).round().max(1.0);
    n * 1000.0 / refresh * (1u32 << slower.min(MAX_SLOWER)) as f32
}

fn target(shared: bool, battery: bool, frosted: bool) -> f32 {
    let hz = if shared || battery {
        SHARED_HZ
    } else {
        CARD_HZ
    };
    if frosted {
        hz * FROSTED
    } else {
        hz
    }
}

/// The next `slower` for looks of `cost` ms every `every` ms. Pure.
fn review(slower: u32, cost: f32, every: f32) -> u32 {
    if cost > LOAD * every {
        (slower + 1).min(MAX_SLOWER)
    } else if slower > 0 && cost < LOAD * 0.25 * every {
        slower - 1
    } else {
        slower
    }
}

/// The display's refresh rate as DWM runs it.
fn refresh_hz() -> f32 {
    let mut t = DWM_TIMING_INFO {
        cbSize: std::mem::size_of::<DWM_TIMING_INFO>() as u32,
        ..Default::default()
    };
    // SAFETY: a sized, live out value; a null window asks for the whole composition.
    if unsafe { DwmGetCompositionTimingInfo(Default::default(), &mut t) }.is_err() {
        return USUAL_HZ;
    }
    // The struct is packed: copied out before use.
    let r = t.rateRefresh;
    let (n, d) = (r.uiNumerator, r.uiDenominator);
    if d == 0 {
        return USUAL_HZ;
    }
    let hz = n as f32 / d as f32;
    if (20.0..=1000.0).contains(&hz) {
        hz
    } else {
        USUAL_HZ
    }
}

/// Whether the device's memory is the CPU's (integrated graphics).
fn shares_memory(d: &ID3D11Device) -> bool {
    let mut o = D3D11_FEATURE_DATA_D3D11_OPTIONS2::default();
    // SAFETY: the query's own struct and its size, live for the call.
    let known = unsafe {
        d.CheckFeatureSupport(
            D3D11_FEATURE_D3D11_OPTIONS2,
            std::ptr::from_mut(&mut o).cast(),
            std::mem::size_of_val(&o) as u32,
        )
    };
    // An old driver that does not say is treated as the weaker kind.
    known.is_err() || o.UnifiedMemoryArchitecture.as_bool()
}

fn on_battery() -> bool {
    super::system::battery().is_some_and(|b| !b.ac)
}

pub struct Pace {
    refresh: f32,
    shared: bool,
    battery: bool,
    frosted: bool,
    slower: u32,
    /// A look's running average, ms.
    cost: f32,
    last: Option<Instant>,
    reviewed: Instant,
}

impl Pace {
    pub fn new(d: &ID3D11Device, frosted: bool) -> Self {
        Self {
            refresh: refresh_hz(),
            shared: shares_memory(d),
            battery: on_battery(),
            frosted,
            slower: 0,
            cost: 0.0,
            last: None,
            reviewed: Instant::now(),
        }
    }

    pub fn every(&self) -> Duration {
        let ms = interval(
            self.refresh,
            target(self.shared, self.battery, self.frosted),
            self.slower,
        );
        Duration::from_secs_f32(ms / 1000.0)
    }

    /// How long until the next look (None: now). A frame a little early still counts.
    pub fn wait(&self) -> Option<Duration> {
        let since = self.last?.elapsed();
        self.every().mul_f32(0.8).checked_sub(since)
    }

    /// A look that began at `t` is done; true when the pace changed.
    pub fn looked(&mut self, t: Instant) -> bool {
        // The first look pays for the driver getting ready.
        if self.last.replace(t).is_none() {
            return false;
        }
        self.cost += (t.elapsed().as_secs_f32() * 1000.0 - self.cost) * 0.1;
        if self.reviewed.elapsed() < REVIEW {
            return false;
        }
        self.reviewed = Instant::now();
        let was = self.every();
        self.refresh = refresh_hz();
        self.battery = on_battery();
        let every = self.every().as_secs_f32() * 1000.0;
        self.slower = review(self.slower, self.cost, every);
        // DWM's rate wavers in the third decimal.
        self.every().abs_diff(was) > Duration::from_micros(500)
    }

    /// The share of its way the pointer's light goes in one refresh: as fast on every display.
    pub fn glow(&self, rate: f32) -> f32 {
        1.0 - (1.0 - rate).powf(TUNED_HZ / self.refresh)
    }
}

impl std::fmt::Display for Pace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "every {:.1} ms (display {:.0} Hz, {}{}, look {:.1} ms)",
            self.every().as_secs_f32() * 1000.0,
            self.refresh,
            if self.shared {
                "shared memory"
            } else {
                "own memory"
            },
            if self.battery { ", battery" } else { "" },
            self.cost
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pace_fits_the_display() {
        // Whole refreshes, near 30 looks a second, on every usual display.
        for hz in [50.0, 60.0, 75.0, 90.0, 120.0, 144.0, 165.0, 240.0, 360.0] {
            let ms = interval(hz, SHARED_HZ, 0);
            let n = ms * hz / 1000.0;
            assert!((n - n.round()).abs() < 1e-3, "{hz}: {n} refreshes");
            assert!((22.0..=45.0).contains(&(1000.0 / ms)), "{hz}: {ms} ms");
        }
        assert!((interval(60.0, CARD_HZ, 0) - 16.667).abs() < 0.01);
        assert!((interval(144.0, CARD_HZ, 0) - 13.889).abs() < 0.01);
        // Never more often than the display shows it.
        assert!((interval(30.0, CARD_HZ, 0) - 33.333).abs() < 0.01);
        assert!((interval(60.0, SHARED_HZ, 9) - 133.333).abs() < 0.01);
    }

    #[test]
    fn a_slow_chip_looks_less_often_and_recovers() {
        assert_eq!(review(0, 2.0, 33.0), 0);
        assert_eq!(review(0, 8.0, 33.0), 1);
        assert_eq!(review(MAX_SLOWER, 90.0, 133.0), MAX_SLOWER);
        // Back only when the doubled pace is comfortable: no flapping between the two.
        assert_eq!(review(1, 8.0, 66.0), 1);
        assert_eq!(review(1, 2.0, 66.0), 0);
        assert_eq!(review(0, 2.0, 33.0), 0);
    }

    #[test]
    fn battery_counts_as_a_weak_chip() {
        assert_eq!(target(false, false, false), CARD_HZ);
        assert_eq!(target(false, true, false), SHARED_HZ);
        assert_eq!(target(true, false, false), SHARED_HZ);
    }
}
