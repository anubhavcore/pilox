//! Audio Visualizer capture (Step 7c; Dot-Matrix Bento Phase 2): a thread that exists only while
//! the Audio Visualizer card is pinned and seen, media is Playing and the speakers are not muted.
//! It opens the WASAPI loopback (platform/loopback.rs), wakes on a ~33 ms stop-event timeout
//! (owner-approved exception to the >= 1 s rule: active playback only), drains, analyses
//! (spectrum.rs), folds the 36 bands into the card's `COLUMNS` and posts them to T0 when they
//! change. After `HOLD_FRAMES` below the noise floor it posts `Silent` once and nothing more
//! until sound returns, so T0 does no work for a quiet stream.
//! Dropping the capture sets the event and joins the thread, which returns within one wait;
//! the loopback stream is stopped and released on the thread. A drain error (device
//! invalidated, endpoint change) ends the thread and posts `Stopped`: no retry, no spin.

use std::sync::Arc;
use std::thread::JoinHandle;

use super::spectrum::{Spectrum, BANDS};
use crate::event::{post_event, AppEvent};
use crate::platform::loopback::{self, Loopback};
use crate::platform::{ComMta, Event, Wait};

/// Wake period while capturing: about 30 frames a second.
const FRAME_MS: u32 = 33;
/// Distinct columns of the card's wave, centre out (the wave mirrors them: 19 on screen).
pub const COLUMNS: usize = 10;
/// Bands folded into each column, centre (lows) out to the edges (highs); they sum to BANDS.
const FOLD: [usize; COLUMNS] = [2, 2, 3, 3, 3, 4, 4, 5, 5, 5];
/// A frame whose loudest column is at or under this is quiet (the analysis rests at exact 0).
const QUIET: u8 = 2;
/// Quiet frames before the card shows SILENT: about 1.5 s, so a pause between notes stays live.
pub const HOLD_FRAMES: u16 = 45;

/// What the capture thread tells T0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VizFrame {
    /// New column levels (0..=255, centre out).
    Levels([u8; COLUMNS]),
    /// Below the noise floor for `HOLD_FRAMES`; levels follow again when sound returns.
    Silent,
    /// The thread stopped on its own (loopback unavailable or the device went away).
    Stopped,
}

/// The card's columns from the 36 band levels: the loudest band of each group. Pure.
pub fn fold(bands: &[u8; BANDS]) -> [u8; COLUMNS] {
    let mut out = [0u8; COLUMNS];
    let mut b = 0;
    for (o, n) in out.iter_mut().zip(FOLD) {
        *o = bands[b..b + n].iter().copied().max().unwrap_or(0);
        b += n;
    }
    out
}

/// Counts quiet frames: returns the new count and whether this frame just reached the hold
/// (the one moment `Silent` is posted). A loud frame resets the count. Pure.
pub fn quiet_step(count: u16, cols: &[u8; COLUMNS]) -> (u16, bool) {
    if cols.iter().any(|&v| v > QUIET) {
        (0, false)
    } else {
        let next = count.saturating_add(1);
        (next, next == HOLD_FRAMES)
    }
}

pub struct Capture {
    stop: Arc<Event>,
    thread: Option<JoinHandle<()>>,
}

impl Capture {
    /// `gen` tags every event this thread posts, so a late "stopped" from an old thread is not
    /// mistaken for the current one's.
    pub fn start(gen: u32) -> windows::core::Result<Self> {
        let stop = Arc::new(Event::new(true)?);
        let s = Arc::clone(&stop);
        let thread = std::thread::Builder::new()
            .name("pilox-visualizer".into())
            .stack_size(128 * 1024)
            .spawn(move || run(&s, gen))
            .map_err(|_| crate::platform::spawn_error())?;
        Ok(Self {
            stop,
            thread: Some(thread),
        })
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.stop.set();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn run(stop: &Event, gen: u32) {
    let _com = ComMta::init();
    let mut lb = match Loopback::open() {
        Ok(l) => l,
        Err(e) => {
            crate::log!("visualizer: loopback unavailable {:?}", e.code());
            post_event(AppEvent::Viz(gen, VizFrame::Stopped));
            return;
        }
    };
    crate::log!("visualizer: capture started");
    // Set up once; the loop below allocates nothing (post_event boxes the fixed-size event,
    // the one cross-thread channel, only when the levels changed).
    let mut sp = Box::new(Spectrum::new(loopback::RATE));
    let mut last = [0u8; COLUMNS];
    let mut quiet = 0u16;
    let mut failed = false;
    // Signalled (T0 stops it) or a failed wait ends the loop.
    while let Wait::Timeout = stop.wait(Some(FRAME_MS)) {
        let drained = lb.drain(|p| match p.data {
            Some(bytes) => sp.push_pcm16_stereo(bytes),
            None => sp.push_silence(p.frames as usize),
        });
        if let Err(e) = drained {
            crate::log!("visualizer: capture ended {:?}", e.code());
            failed = true;
            break;
        }
        let cols = fold(&sp.frame());
        let (q, hold) = quiet_step(quiet, &cols);
        quiet = q;
        if hold {
            post_event(AppEvent::Viz(gen, VizFrame::Silent));
        } else if quiet < HOLD_FRAMES && cols != last {
            // A level after Silent (quiet reset to 0) always differs from the resting zeros.
            last = cols;
            post_event(AppEvent::Viz(gen, VizFrame::Levels(cols)));
        }
    }
    drop(lb);
    if failed {
        post_event(AppEvent::Viz(gen, VizFrame::Stopped));
    }
    crate::log!("visualizer: capture stopped");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bands_fold_into_the_columns_lows_at_the_centre() {
        assert_eq!(FOLD.iter().sum::<usize>(), BANDS);
        let mut bands = [0u8; BANDS];
        bands[1] = 200;
        bands[BANDS - 1] = 40;
        bands[4] = 90;
        let cols = fold(&bands);
        assert_eq!(cols[0], 200, "band 1 is in the centre column");
        assert_eq!(cols[1], 0);
        assert_eq!(cols[2], 90);
        assert_eq!(cols[COLUMNS - 1], 40, "the highest band at the edges");
        assert_eq!(fold(&[0; BANDS]), [0; COLUMNS]);
    }

    #[test]
    fn silence_is_reported_once_after_the_hold() {
        let quiet = [QUIET; COLUMNS];
        let mut loud = [0u8; COLUMNS];
        loud[3] = QUIET + 1;
        let mut n = 0;
        let mut posts = 0;
        for _ in 0..HOLD_FRAMES * 3 {
            let (next, hold) = quiet_step(n, &quiet);
            n = next;
            posts += u16::from(hold);
        }
        assert_eq!(posts, 1, "one Silent per quiet stretch");
        assert!(n > HOLD_FRAMES);
        assert_eq!(quiet_step(n, &loud), (0, false), "sound resets the hold");
        // A pause shorter than the hold never reaches it.
        let mut n = 0;
        for _ in 0..HOLD_FRAMES - 1 {
            let (next, hold) = quiet_step(n, &quiet);
            assert!(!hold);
            n = next;
        }
        assert_eq!(quiet_step(n, &quiet), (HOLD_FRAMES, true));
    }
}
