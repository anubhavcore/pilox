//! DWM's compositor clock, which paces the frame clock (render/clock.rs). It is part of Windows
//! 11 (build 22000); an import of it would keep Pilox from starting on Windows 10, so it is
//! looked up. Without it a frame is awaited with `DwmFlush`, which returns after the next
//! composition.

use windows::core::{s, w, BOOL, HRESULT};
use windows::Win32::Foundation::{HANDLE, WAIT_FAILED};
use windows::Win32::Graphics::Dwm::DwmFlush;

use super::lookup::{find, library};

type Wait = unsafe extern "system" fn(u32, *const HANDLE, u32) -> u32;
type Boost = unsafe extern "system" fn(BOOL) -> HRESULT;

pub struct CompositorClock(Option<(Wait, Boost)>);

impl CompositorClock {
    pub fn find() -> Self {
        let found = library(w!("dcomp.dll")).and_then(|m| {
            // SAFETY: the documented signatures of the two functions.
            unsafe {
                Some((
                    find::<Wait>(m, s!("DCompositionWaitForCompositorClock"))?,
                    find::<Boost>(m, s!("DCompositionBoostCompositorClock"))?,
                ))
            }
        });
        if found.is_none() {
            crate::log!("clock: no compositor clock, frames follow DwmFlush");
        }
        Self(found)
    }

    /// Asks DWM for the display's highest refresh rate while something animates.
    pub fn boost(&self, on: bool) {
        if let Some((_, boost)) = self.0 {
            // SAFETY: a plain flag call into dcomp.dll.
            let _ = unsafe { boost(on.into()) };
        }
    }

    /// Waits for the next frame, at most `ms` where Windows has the clock. False: it failed.
    pub fn wait(&self, ms: u32) -> bool {
        match self.0 {
            // SAFETY: no handles are passed.
            Some((wait, _)) => unsafe { wait(0, std::ptr::null(), ms) != WAIT_FAILED.0 },
            // SAFETY: no arguments; returns after the next composition or with an error.
            None => unsafe { DwmFlush() }.is_ok(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_ways_of_waiting_return() {
        // The values depend on the display (off, remote): only that neither hangs.
        let _ = CompositorClock::find().wait(50);
        let none = CompositorClock(None);
        none.boost(true);
        let _ = none.wait(50);
    }
}
