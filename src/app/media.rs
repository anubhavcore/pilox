//! The app's media routing (ARCHITECTURE §9.1): turns `MediaModule` updates into redraws, the
//! Warm artwork device, and the visibility-bound timers and threads (1 Hz scrubber timer,
//! lyric timer, loopback thread). Every timer here is one-shot and exists only while the thing
//! it feeds is visible.

use crate::intent::{Intent, IslandState};
use crate::log;
use crate::modules::media::{
    colour, command_for, lrc, rest_decision, rest_due, resync_action, Control, MediaEvent,
    RestTimer, Resync, Status, REST_AFTER_MS,
};
use crate::modules::Ctx;
use crate::platform::endpoint::VolumeState;
use crate::platform::{self, window};
use crate::render::artwork::{Artwork, SendDevice};
use crate::render::card::Tab;
use crate::render::island::SLIDER_VOLUME;
use crate::render::theme::{Rgba, THEMES};
use crate::worker::Job;

use super::{App, TIMER_LYRIC, TIMER_REST, TIMER_RESYNC, TIMER_SCRUB, TIMER_WAVE};

/// The scrubber labels tick once a second while the Music view is visible (docs/RULES.md §3: ≥ 1 s).
const SCRUB_MS: u32 = 1000;
/// The loopback thread outlives a hidden waveform by this long, so expand/collapse does not
/// restart it every time.
const WAVE_GRACE_MS: u32 = 1500;
/// Shortest lyric timer, ms.
const LYRIC_MIN_MS: u32 = 50;
/// The timeline is read once more this long after a track change (Step 8b-sync).
const RESYNC_MS: u32 = 400;

/// `--demo --scenario lyrics` (Step 8b, scripts\lyrics.ps1): a fake playing track with
/// artwork and synced lyrics at 2 s (a 1.5 s instrumental intro shows no line, then a line
/// like the reference, a short line, an over-cap line), a brightness HUD over the long line at
/// 14.5 s, and the pill's return. No network: the lines are handed to the module directly and
/// the fetch switch stays off. The roll into the second line (8 s) is held 130 ms in, both
/// lines on screen, from 8.15 s to 9.2 s for scripts\lyrics.ps1's `lyrics_roll` shot.
pub const STEP_LYRICS_START: u8 = 100;
pub const STEP_LYRICS_HUD: u8 = 101;
pub const STEP_LYRICS_HOLD: u8 = 102;
pub const STEP_LYRICS_RELEASE: u8 = 103;
pub const DEMO_LYRICS_STEPS: [(u64, u8); 4] = [
    (2_000, STEP_LYRICS_START),
    (8_150, STEP_LYRICS_HOLD),
    (9_200, STEP_LYRICS_RELEASE),
    (14_500, STEP_LYRICS_HUD),
];
/// Where the demo holds the roll, ms into it.
const DEMO_ROLL_HOLD_MS: u32 = 130;
const DEMO_LRC: &str = "[00:00.00]\n\
    [00:01.50]Keep on dreaming, hold on to the evening light\n\
    [00:06.00]Hold on\n\
    [00:10.00]And the night keeps folding open like a letter we forgot to send, every word \
    still warm\n\
    [00:16.00]Keep on dreaming, hold on to the evening light\n\
    [00:21.00]\n";

/// Demo artwork: a warm-to-violet diagonal gradient with a soft light spot, premultiplied
/// BGRA at the decode size.
pub(super) fn demo_art() -> crate::modules::media::Art {
    let n = crate::render::artwork::ART_PX as usize;
    let mut pixels = Vec::with_capacity(n * n * 4);
    for y in 0..n {
        for x in 0..n {
            let t = (x + y) as f32 / (2 * n) as f32;
            let (dx, dy) = (x as f32 - n as f32 * 0.35, y as f32 - n as f32 * 0.4);
            let spot = (1.0 - (dx * dx + dy * dy).sqrt() / (n as f32 * 0.45)).max(0.0);
            let r = 250.0 - 150.0 * t + 40.0 * spot;
            let g = 90.0 + 30.0 * t + 120.0 * spot;
            let b = 120.0 + 120.0 * t + 60.0 * spot;
            pixels.extend_from_slice(&[
                b.min(255.0) as u8,
                g.min(255.0) as u8,
                r.min(255.0) as u8,
                255,
            ]);
        }
    }
    crate::modules::media::Art {
        pixels,
        accent: Some((236, 120, 170)),
    }
}

impl App {
    fn media_ctx(&self) -> Ctx<'_> {
        Ctx {
            worker: &self.worker,
        }
    }

    /// The compact waveform is on screen.
    fn pill_visible(&self) -> bool {
        // A pill whose tuck slide has settled is not seen: its waveform (and the loopback
        // feeding it) stops. During the slide it is still on screen.
        self.shown
            && !self.island.tuck_settled()
            && matches!(
                self.state,
                IslandState::Compact | IslandState::Peek | IslandState::Alert
            )
    }

    /// The Music view is on screen.
    fn music_visible(&self) -> bool {
        self.state == IslandState::Expanded && self.island.tab() == Tab::Music
    }

    pub(super) fn on_media(&mut self, ev: MediaEvent) {
        if matches!(ev, MediaEvent::NoSession) && self.bento.demo_media.is_some_and(|d| d.own) {
            // The demo's own session has no player behind it for the backend to see.
            return;
        }
        let ctx = Ctx {
            worker: &self.worker,
        };
        let u = self.modules.media.on_media(ev, &ctx);
        let resync = resync_action(&u, self.modules.media.playing());
        if let Some(levels) = u.bands {
            // At most 15 times a second while visible: one ease restart (render/media_view.rs).
            if let Err(e) = self.content.media.set_bands(&levels) {
                log!("waveform: {:?}", e.code());
            }
            return;
        }
        if u.track || u.ended {
            let track = self.modules.media.snapshot().map(|s| s.track.clone());
            self.draw(|c, s| c.media.set_track(s, track.as_ref()));
            if u.ended {
                log!("media: session ended");
            } else if u.session {
                log!("media: session started");
            }
        }
        if u.status || u.track || u.ended {
            let playing = self.modules.media.playing();
            self.draw(|c, s| c.media.set_playing(s, playing));
        }
        if u.status || u.ended {
            self.visualizer_status_changed();
        }
        let art_changed = u.art.is_some() || u.art_gone;
        if let Some(a) = u.art {
            self.art_accent = a.accent;
            self.update_media_colours();
            self.art_pixels = Some(a.pixels);
            self.art_dirty = true;
        }
        if let Some(b) = u.badge {
            self.badge_pixels = Some(b);
            self.badge_dirty = true;
        }
        if let Some(id) = u.source {
            self.media_source(id);
        }
        if u.art_gone && !u.ended {
            self.art_accent = None;
            self.update_media_colours();
            self.art_pixels = None;
            self.art_dirty = false;
            self.art_live = false;
            self.bento_art();
            if let Err(e) = self.content.media.set_artwork(None) {
                log!("artwork detach failed: {:?}", e.code());
            }
        }
        if art_changed {
            // Before a rest can release the pixels: the phone keeps its own encoded copy.
            self.deck_art();
        }
        if u.badge_gone && !u.ended {
            self.badge_pixels = None;
            self.badge_dirty = false;
            self.badge_live = false;
            if let Err(e) = self.content.media.set_badge(None) {
                log!("badge detach failed: {:?}", e.code());
            }
        }
        if let Some(d) = u.device {
            self.attach_device(d);
        }
        if u.ended {
            self.art_accent = None;
            self.update_media_colours();
            self.release_artwork(false);
        }
        if u.session || u.track || u.status || u.ended {
            self.update_artwork_rest(u.track && !u.session);
        }
        if !u.ended {
            self.flush_images();
        }
        if u.fallback {
            log!("waveform: procedural fallback");
        }
        if u.track
            && !u.session
            && !u.ended
            && self.state == IslandState::Compact
            && self.peek_ok(crate::modules::focus::PeekKind::TrackChange)
        {
            log!("media: track changed, alert");
            self.content.alert_hud = false;
            self.content.alert_reminder = false;
            self.alert_ms = crate::intent::ALERT_TTL_MS;
            self.apply_intent(Intent::Alert);
        }
        match resync {
            Resync::Arm => {
                if !window::set_timer(&self.proxy, TIMER_RESYNC, RESYNC_MS) {
                    log!("SetTimer {TIMER_RESYNC} failed");
                }
            }
            Resync::Kill => window::kill_timer(&self.proxy, TIMER_RESYNC),
            Resync::Leave => {}
        }
        if u.status || u.timeline || u.track || u.ended || u.lyrics || u.fallback {
            self.media_progress();
            self.update_media_activity();
        }
        if u.session || u.status || u.timeline || u.track || u.ended || art_changed {
            self.bento_media_changed();
        }
    }

    /// One shot: the track-change re-read (its answer goes through the anchor rule).
    pub(super) fn on_resync_timer(&mut self) {
        window::kill_timer(&self.proxy, TIMER_RESYNC);
        let ctx = Ctx {
            worker: &self.worker,
        };
        self.modules.media.resync(&ctx);
    }

    fn attach_device(&mut self, device: SendDevice) {
        self.device_requested = false;
        let thumbs = self.thumbs.pixels.iter().any(Option::is_some);
        let art = !self.art_resting && (self.art_pixels.is_some() || self.badge_pixels.is_some());
        let photo =
            self.wdata.photo.is_some() && self.pinned(crate::modules::widgets::cells::Kind::Photo);
        if self.artwork.is_some() || !(art || thumbs || photo || self.kept_device()) {
            // The session or its images went away (or rested) while T2 answered.
            return;
        }
        match Artwork::new(&self._core.compositor, device) {
            Ok(art) => {
                self.artwork = Some(art);
                log!("artwork: WARP device ready");
                self.mochi_upload();
                self.dock_upload();
                // Images first: the thumbnail pass releases the device when nothing is live.
                self.thumbs.dirty = true;
                self.attach_photo();
                self.flush_images();
                self.flush_thumbs();
            }
            Err(e) => log!("artwork surface failed: {:?}", e.code()),
        }
    }

    /// Mochi's layers or the dock's icons need the graphics device for as long as they show.
    fn kept_device(&self) -> bool {
        self.mochi_needs_device() || self.dock_needs_device()
    }

    /// Uploads changed artwork and badge pixels when the device exists, requests the device
    /// when it does not, and releases it when neither image is shown any more. Nothing is
    /// built while the artwork rests.
    fn flush_images(&mut self) {
        if self.art_resting {
            return;
        }
        let Some(art) = self.artwork.as_mut() else {
            if self.art_pixels.is_some() || self.badge_pixels.is_some() {
                self.request_device();
            }
            return;
        };
        if std::mem::take(&mut self.art_dirty) {
            if let Some(pixels) = self.art_pixels.as_deref() {
                let r = art
                    .upload(pixels)
                    .and_then(|sf| self.content.media.set_artwork(Some(sf)));
                match r {
                    Ok(()) => self.art_live = true,
                    Err(e) => log!("artwork upload failed: {:?}", e.code()),
                }
            }
        }
        if std::mem::take(&mut self.badge_dirty) {
            if let Some(b) = self.badge_pixels.as_deref() {
                let r = art
                    .upload_badge(b.px, &b.pixels)
                    .and_then(|sf| self.content.media.set_badge(Some(sf)));
                match r {
                    Ok(()) => self.badge_live = true,
                    Err(e) => log!("badge upload failed: {:?}", e.code()),
                }
            }
        }
        self.bento_art();
        self.release_if_unused();
    }

    /// Asks T2 for the Warm device (once until it answers).
    pub(super) fn request_device(&mut self) {
        if let Some(art) = self.artwork_parked.take() {
            self.artwork = Some(art);
            log!("artwork: device reused");
            self.mochi_upload();
            self.dock_upload();
            self.attach_photo();
            self.thumbs.dirty = true;
            self.flush_images();
            self.flush_thumbs();
            return;
        }
        if !self.device_requested {
            self.device_requested = true;
            self.worker.send(Job::CreateArtworkDevice);
        }
    }

    /// Releases the device when no artwork, badge or thumbnail is on screen.
    pub(super) fn release_if_unused(&mut self) {
        let thumbs = self.thumbs.live || self.thumbs.dirty;
        if self.artwork.is_some()
            && !self.art_live
            && !self.badge_live
            && !thumbs
            && !self.wdata.photo_live
            && !self.kept_device()
        {
            self.release_artwork(self.art_resting);
        }
    }

    /// Drops the surfaces, then asks T2 to trim the WARP device (which it keeps) and the working
    /// set. `keep` is set for a resting (paused) session: it holds on to the decoded pixels (96
    /// px artwork and the badge, about 40 KB) so the artwork comes back without a new decode,
    /// and drops the composition graphics device, because a paused tab can rest for hours and
    /// the parked device costs about 0.3 MB private.
    /// Otherwise (a session ended, thumbnails went) the graphics device is parked for reuse:
    /// sessions come and go often and every create/release of the device leaks three handles.
    fn release_artwork(&mut self, keep: bool) {
        if keep {
            self.art_dirty = self.art_pixels.is_some();
            self.badge_dirty = self.badge_pixels.is_some();
        } else {
            self.art_pixels = None;
            self.badge_pixels = None;
            self.art_dirty = false;
            self.badge_dirty = false;
        }
        self.art_live = false;
        self.badge_live = false;
        // The desktop card and sheet share the surface: they let go first.
        self.bento_art();
        if let Err(e) = self
            .content
            .media
            .set_artwork(None)
            .and_then(|()| self.content.media.set_badge(None))
        {
            log!("artwork detach failed: {:?}", e.code());
        }
        if self.thumbs.live || self.wdata.photo_live || self.kept_device() {
            // The clipboard or shelf thumbnails, the photo frame or Mochi still use the device:
            // only the artwork and badge surfaces go.
            if let Some(art) = self.artwork.as_mut() {
                art.release_media();
                log!("artwork: surfaces released (device kept)");
            }
            return;
        }
        if let Some(mut art) = self.artwork.take() {
            if keep {
                drop(art);
            } else {
                art.release_surfaces();
                self.artwork_parked = Some(art);
            }
            self.worker.send(Job::ReleaseArtworkDevice);
            log!("artwork: surfaces released");
        }
    }

    /// Applies the rest rule (media::rest_decision) after a playback, track, state or tab
    /// change: arms or cancels the one-shot rest timer and brings resting artwork back.
    fn update_artwork_rest(&mut self, track_changed: bool) {
        let session = self.modules.media.snapshot().is_some();
        let d = rest_decision(
            session,
            self.modules.media.playing(),
            self.music_visible(),
            track_changed,
            self.art_resting,
            self.rest_timer,
        );
        match d.timer {
            RestTimer::Keep => {}
            RestTimer::Arm => {
                self.rest_timer = window::set_timer(&self.proxy, TIMER_REST, REST_AFTER_MS);
            }
            RestTimer::Cancel => {
                window::kill_timer(&self.proxy, TIMER_REST);
                self.rest_timer = false;
            }
        }
        if d.wake || (!session && self.art_resting) {
            self.art_resting = false;
            if let Err(e) = self.content.media.set_resting(false) {
                log!("pill: {:?}", e.code());
            }
            self.fit_pill();
            if session {
                log!("artwork: awake");
                self.flush_images();
            }
        }
    }

    /// The rest timer fired: a session idle for REST_AFTER_MS gives its surfaces back and
    /// the pill shows the clock alone.
    pub(super) fn on_rest_timer(&mut self) {
        self.rest_timer = false;
        let due = rest_due(
            self.modules.media.snapshot().is_some(),
            self.modules.media.playing(),
            self.music_visible(),
        );
        if !due || self.art_resting {
            return;
        }
        self.art_resting = true;
        if let Err(e) = self.content.media.set_resting(true) {
            log!("pill: {:?}", e.code());
        }
        self.fit_pill();
        self.release_artwork(true);
        log!("artwork: resting (paused)");
    }

    /// Album colour (contrast-adjusted against the theme body) and scrubber track colour.
    pub(super) fn update_media_colours(&mut self) {
        let t = &THEMES[self.theme];
        let body = if t.body.a > 0 { t.body } else { t.tint };
        let album = match self.art_accent {
            Some(c) => colour::with_contrast(c, (body.r, body.g, body.b)),
            None => t.accent,
        };
        let track: Rgba = t.text.with_alpha(0.18);
        if let Err(e) = self.content.media.set_colours(album, track) {
            log!("media colours: {:?}", e.code());
        }
    }

    /// Scrubber and time labels, when the Music view shows them; the lyric line(s) always.
    fn media_progress(&mut self) {
        if !self.music_visible() {
            self.update_lyric();
            return;
        }
        let Some(s) = self.modules.media.snapshot() else {
            return;
        };
        let tl = s.timeline;
        let pos = tl.position_at(s.status == Status::Playing, platform::filetime_now());
        self.draw(|c, sh| c.media.set_progress(sh, &tl, pos));
        self.update_lyric();
    }

    /// Shows the current lyric line (Music view and live pill) and arms the one-shot timer
    /// to the next time tag while either can show one. No timer while paused or off.
    pub(super) fn update_lyric(&mut self) {
        window::kill_timer(&self.proxy, TIMER_LYRIC);
        let Some(track) = self.modules.media.snapshot().map(|s| s.track.clone()) else {
            self.set_lyric_pill(None, None);
            return;
        };
        let now = platform::filetime_now();
        let playing = self.modules.media.playing();
        let music = self.music_visible();
        let mut next = None;
        // The desktop Now Playing sheet lists the lines around the current one.
        let sheet = self.bento_lyrics_visible();
        if sheet {
            next = self.modules.media.lyric(now).and_then(|(_, n)| n);
            self.bento_sheet_refresh();
        }
        // The Now Playing card's band shows the synced line, while it can be seen moving.
        let card = self.media_card_live() && self.modules.media.has_synced();
        if card {
            let (_, n) = self.modules.media.live_lyric(now);
            next = match (next, n) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
        }
        self.show_media_card();
        if music {
            let (line, n) = match self.modules.media.lyric(now) {
                Some((l, n)) => (Some(l.to_owned()), n),
                None => (None, None),
            };
            next = n;
            self.draw(|c, s| c.media.set_lyric(s, line.as_deref(), &track));
        }
        // The pill yields to REC (a privacy indicator) and Mochi, and needs synced lyrics.
        let live = self.settings.live_lyrics
            && playing
            && !self.content.rec_on
            && !self.content.focus_on
            && self.content.mochi.is_none();
        let (pill, n) = if live {
            let (l, n) = self.modules.media.live_lyric(now);
            (l.map(str::to_owned), n)
        } else {
            (None, None)
        };
        if live {
            next = match (next, n) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
        }
        // Where the line's karaoke sweep stands, playing or paused (a pause freezes it there).
        let sweep = self.modules.media.live_time(now).map(lrc::sweep);
        self.set_lyric_pill(pill.as_deref(), sweep);
        // `next` is wall ms (media ms / rate), recomputed from the anchor on every firing.
        let delay = match (playing && (music || live || sheet || card), next) {
            (true, Some(ms)) => Some(ms.max(LYRIC_MIN_MS)),
            _ => None,
        };
        if let Some(ms) = delay {
            window::set_timer(&self.proxy, TIMER_LYRIC, ms);
        }
        if self.opts.log_lyrics {
            if let Some(line) = self.modules.media.lyric_trace(now, delay) {
                self.worker.send(Job::LyricsLog(line));
            }
        }
    }

    /// Engages, changes or releases the pill's lyric line: width override, roll, sweep and the
    /// reveal hold all follow the same condition, from the same call.
    fn set_lyric_pill(&mut self, line: Option<&str>, sweep: Option<lrc::Sweep>) {
        let r = self.content.set_lyric(&self.shaper, line);
        let fit = match r {
            Ok(v) => v,
            Err(e) => {
                log!("lyric pill: {:?}", e.code());
                None
            }
        };
        let on = fit.is_some();
        let mut moved = self.island.set_lyric_width(fit);
        moved |= self.island.set_lyric(on);
        if moved {
            self.start_animation();
        }
        if on != self.lyric_engaged {
            self.lyric_engaged = on;
            log!("lyric pill: {}", if on { "on" } else { "off" });
            self.reveal_input(crate::intent::reveal::RevealInput::Lyrics(on));
        }
        // The roll and sweep run only while the line is on screen: no alert (HUD, title,
        // permission card) over it, not tucked, not expanded. REC already releases the line.
        let active = on
            && matches!(self.state, IslandState::Compact | IslandState::Peek)
            && !self.reveal.tucked();
        let reduce = !self.motion_on();
        if let Err(e) = self.content.media.sync_lyric(active, sweep, reduce) {
            log!("lyric motion: {:?}", e.code());
        }
    }

    pub(super) fn on_lyric_timer(&mut self) {
        self.update_lyric();
    }

    pub(super) fn on_scrub_timer(&mut self) {
        self.scrub_timer = false;
        self.media_progress();
        self.update_media_activity();
    }

    /// The pill shows its bars: on screen, and their place beside Mochi not taken by a running
    /// time (a track alert always has them).
    fn bars_visible(&self) -> bool {
        self.pill_visible() && (self.content.bars_on() || self.state == IslandState::Alert)
    }

    pub(super) fn on_wave_timer(&mut self) {
        if !(self.modules.media.playing() && self.bars_visible()) {
            self.modules.media.set_loopback(false);
            log!("loopback: joined");
        }
    }

    /// Starts and stops what depends on visibility and playback: the loopback thread (or the
    /// procedural bars), the 1 Hz scrubber timer, the lyric timer. Called on every state, tab
    /// and playback change.
    pub(super) fn update_media_activity(&mut self) {
        let playing = self.modules.media.playing();
        let pill = self.bars_visible();
        let music = self.music_visible();
        let session = self.modules.media.snapshot().is_some();

        if playing && pill {
            window::kill_timer(&self.proxy, TIMER_WAVE);
            if self.modules.media.procedural {
                if let Err(e) = self.content.media.start_procedural() {
                    log!("waveform: {:?}", e.code());
                }
            } else if !self.modules.media.loopback_running() {
                self.modules.media.set_loopback(true);
            }
        } else {
            let _ = self.content.media.stop_procedural();
            if self.modules.media.loopback_running() {
                if playing {
                    window::set_timer(&self.proxy, TIMER_WAVE, WAVE_GRACE_MS);
                } else {
                    // Playback stopped: the thread goes now (G5).
                    window::kill_timer(&self.proxy, TIMER_WAVE);
                    self.modules.media.set_loopback(false);
                    log!("loopback: joined");
                }
            }
            if !playing {
                let _ = self.content.media.rest_bars();
            }
        }

        let want_scrub = music && session && playing;
        if want_scrub && !self.scrub_timer {
            self.scrub_timer = window::set_timer(&self.proxy, TIMER_SCRUB, SCRUB_MS);
            if !self.scrub_on {
                self.scrub_on = true;
                log!("media: scrubber timer on");
            }
        } else if !want_scrub && self.scrub_on {
            window::kill_timer(&self.proxy, TIMER_SCRUB);
            self.scrub_timer = false;
            self.scrub_on = false;
            log!("media: scrubber timer off");
        }
        if !playing {
            window::kill_timer(&self.proxy, TIMER_LYRIC);
            self.set_lyric_pill(None, None);
        }
    }

    /// Called when the island state or tab changed.
    pub(super) fn media_view_changed(&mut self) {
        self.media_progress();
        self.update_media_activity();
        self.update_artwork_rest(false);
    }

    /// A Music-view control, from a click or from `--demo media` (same path).
    pub(super) fn media_control(&mut self, control: Control) {
        if let Control::Volume(level) = control {
            self.set_volume(level);
            return;
        }
        let Some(tl) = self.modules.media.snapshot().map(|s| s.timeline) else {
            return;
        };
        if let Some(cmd) = command_for(control, &tl) {
            log!("media: intent {}", cmd.name());
            self.modules.media.send(&self.media_ctx(), cmd);
        }
    }

    /// Sets the render endpoint volume from the pointer: the bar follows at once, T2 makes the
    /// (cross-process) call, and the endpoint callback confirms it.
    pub(super) fn set_volume(&mut self, level: f32) {
        if self.volume.is_none() {
            return;
        }
        if self.island.set_slider(SLIDER_VOLUME, level, true) {
            self.start_animation();
        }
        self.worker.send(Job::SetVolume(level));
    }

    /// Scrubber drag preview (pointer held down on the track).
    pub(super) fn media_scrub_preview(&mut self, fraction: f32) {
        if let Err(e) = self.content.media.preview_fraction(fraction) {
            log!("scrub preview: {:?}", e.code());
        }
    }

    /// Render endpoint volume changed (callback, start-up read or device change).
    pub(super) fn on_volume(&mut self, v: Option<VolumeState>) {
        self.volume = v;
        let level = v.map_or(0.0, |v| if v.muted { 0.0 } else { v.scalar });
        if self.island.set_slider(SLIDER_VOLUME, level, false) {
            self.start_animation();
        }
        if let Err(e) = self
            .content
            .media
            .set_volume_state(v.is_some(), v.is_some_and(|v| v.muted))
        {
            log!("volume view: {:?}", e.code());
        }
    }

    /// `--demo --scenario lyrics` steps.
    pub(super) fn demo_lyrics(&mut self, step: u8) {
        use crate::modules::media::timeline::{Timeline, TICKS_PER_SECOND};
        use crate::modules::media::{lrc, Snapshot, Track};
        log!("demo lyrics step {step}");
        match step {
            STEP_LYRICS_START => {
                // In memory only: the run's settings file is the script's.
                self.settings.live_lyrics = true;
                self.modules.media.procedural = true;
                let snap = Snapshot {
                    track: Track {
                        title: "Evening Light".into(),
                        artist: "Pilox Demo".into(),
                        album: String::new(),
                    },
                    status: Status::Playing,
                    timeline: Timeline {
                        start: 0,
                        end: 200 * TICKS_PER_SECOND,
                        position: 0,
                        updated: platform::filetime_now(),
                        rate: 1.0,
                    },
                    new_track: true,
                };
                self.on_media(MediaEvent::Snapshot(Box::new(snap)));
                self.on_media(MediaEvent::Artwork(Some(Box::new(demo_art()))));
                self.modules.media.demo_lyrics(lrc::Lyrics {
                    lines: lrc::parse(DEMO_LRC),
                    synced: true,
                });
                self.update_lyric();
            }
            STEP_LYRICS_HUD => self.demo_system(super::sysui::STEP_HUD_BRIGHTNESS),
            STEP_LYRICS_HOLD | STEP_LYRICS_RELEASE => {
                let at = (step == STEP_LYRICS_HOLD).then_some(DEMO_ROLL_HOLD_MS);
                if let Err(e) = self.content.media.demo_hold_lyric(at) {
                    log!("lyric roll hold: {:?}", e.code());
                }
            }
            _ => {}
        }
    }

    pub(super) fn media_lyrics_setting(&mut self, on: bool) {
        let ctx = Ctx {
            worker: &self.worker,
        };
        self.modules.media.set_lyrics_enabled(on, &ctx);
        self.update_lyric();
        self.deck_publish(false);
    }
}
