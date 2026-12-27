//! One-shot thread-pool timer at an absolute wall-clock time (ARCHITECTURE §9.10: exactly one,
//! armed for the next due reminder). The callback runs on a pool thread and only posts an
//! `AppEvent`; the timer object exists only while something is due.

use std::ffi::c_void;

use windows::core::Result;
use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::Threading::{
    CloseThreadpoolTimer, CreateThreadpoolTimer, SetThreadpoolTimer,
    WaitForThreadpoolTimerCallbacks, PTP_CALLBACK_INSTANCE, PTP_TIMER,
};

/// What the callback posts.
pub type Sink = fn();

/// A thread-pool timer; cancelled, drained and closed on drop.
pub struct OneShot {
    /// Owned: from CreateThreadpoolTimer, closed exactly once in Drop.
    timer: PTP_TIMER,
}

unsafe extern "system" fn fired(_i: PTP_CALLBACK_INSTANCE, ctx: *mut c_void, _t: PTP_TIMER) {
    // SAFETY: `ctx` is the `Sink` function pointer passed at creation; fn pointers are 'static.
    let sink: Sink = unsafe { std::mem::transmute::<*mut c_void, Sink>(ctx) };
    sink();
}

impl OneShot {
    pub fn new(sink: Sink) -> Result<Self> {
        // SAFETY: the callback is a plain extern fn and the context a 'static fn pointer; the
        // default environment (process pool) is used.
        let timer = unsafe { CreateThreadpoolTimer(Some(fired), Some(sink as *mut c_void), None)? };
        Ok(Self { timer })
    }

    /// Arms (or re-arms) the timer for `utc_ticks` (FILETIME, 100 ns since 1601, UTC). A time
    /// in the past fires at once.
    pub fn arm_at(&self, utc_ticks: i64) {
        let ft = FILETIME {
            dwLowDateTime: utc_ticks as u32,
            dwHighDateTime: (utc_ticks >> 32) as u32,
        };
        // SAFETY: live timer; a positive FILETIME is an absolute UTC due time; no period and
        // no coalescing window, so it fires as close to the time as the pool allows.
        unsafe { SetThreadpoolTimer(self.timer, Some(&ft), 0, Some(0)) };
    }
}

impl Drop for OneShot {
    fn drop(&mut self) {
        // SAFETY: cancel, wait for (and cancel queued) callbacks, then close the owned timer.
        unsafe {
            SetThreadpoolTimer(self.timer, None, 0, None);
            WaitForThreadpoolTimerCallbacks(self.timer, true);
            CloseThreadpoolTimer(self.timer);
        }
    }
}
