//! Media controller (ARCHITECTURE §9.1). The T0 half: the current session's snapshot, the
//! pending artwork, lyrics, and the on-demand loopback thread. The T2 half (`backend`) owns the
//! GSMTC objects. The app turns the returned `Update` into redraws and one-shot timers.

pub mod backend;
pub mod colour;
pub mod lrc;
pub mod query;
pub mod timeline;

use windows::core::Result;

use super::{Ctx, Module, ModuleId};
use crate::event::{post_event, AppEvent};
use crate::log;
use crate::platform::audio::{Loopback, BANDS};
use crate::render::artwork::SendDevice;
use crate::worker::Job;
use timeline::{Sample, Timeline, TICKS_PER_MS, TICKS_PER_SECOND};

/// Characters kept of a title, artist or album (the view clips to its width anyway).
pub const TEXT_CAP: usize = 64;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Track {
    pub title: String,
    pub artist: String,
    pub album: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Status {
    #[default]
    Stopped,
    Paused,
    Playing,
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub track: Track,
    pub status: Status,
    pub timeline: Timeline,
    /// The track differs from the previous snapshot of this session.
    pub new_track: bool,
}

/// Decoded artwork: 96 px premultiplied BGRA plus the album colour, if any.
pub struct Art {
    pub pixels: Vec<u8>,
    pub accent: Option<(u8, u8, u8)>,
}

/// The source app's icon: `px` x `px` premultiplied BGRA (decoded at the badge's display size).
pub struct Badge {
    pub pixels: Vec<u8>,
    pub px: u32,
}

/// Which GSMTC event fired (the handler posts only this).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signal {
    Sessions,
    Properties,
    Playback,
    Timeline,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    PlayPause,
    Next,
    Previous,
    /// Absolute position, 100 ns ticks.
    Seek(i64),
}

impl Command {
    pub fn name(self) -> &'static str {
        match self {
            Command::PlayPause => "play/pause",
            Command::Next => "next",
            Command::Previous => "previous",
            Command::Seek(_) => "seek",
        }
    }
}

/// The media key to press when the session did not take a command: `smtc` is the session's
/// answer (None: no session). Seeking has no key. Pure.
pub fn key_fallback(c: Command, smtc: Option<bool>) -> Option<Command> {
    match (c, smtc) {
        (Command::Seek(_), _) | (_, Some(true)) => None,
        (c, _) => Some(c),
    }
}

/// A pointer target of the Music view (hit-tested by `render::media_view`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Control {
    Previous,
    PlayPause,
    Next,
    /// Scrubber, at this fraction of the track.
    Scrub(f32),
    /// Volume bar, at this level (handled by the app: it is the render endpoint's volume).
    Volume(f32),
}

/// The transport command a control asks for. Pure; scrubbing an unknown-length track does
/// nothing.
pub fn command_for(control: Control, timeline: &Timeline) -> Option<Command> {
    match control {
        Control::Previous => Some(Command::Previous),
        Control::PlayPause => Some(Command::PlayPause),
        Control::Next => Some(Command::Next),
        Control::Scrub(f) if timeline.has_duration() => {
            Some(Command::Seek(timeline.seek_target(f)))
        }
        Control::Scrub(_) | Control::Volume(_) => None,
    }
}

/// A session that stays paused this long while the Music view is not on screen gives its Warm
/// resources (artwork and badge surfaces) back; the pill shows the clock alone.
pub const REST_AFTER_MS: u32 = 60_000;

/// What the one-shot rest timer should do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RestTimer {
    Keep,
    /// (Re)arm it for `REST_AFTER_MS`.
    Arm,
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RestDecision {
    pub timer: RestTimer,
    /// Bring the artwork back (it was released).
    pub wake: bool,
}

/// The artwork rest rule, evaluated on every playback, track, island-state and tab change.
/// `idle` means a session exists, it is not playing and the Music view is not on screen;
/// `resting`: the artwork was released; `armed`: the rest timer runs. Play, a track change or
/// opening the Music view brings the artwork back; a track change while idle starts a fresh
/// period.
pub fn rest_decision(
    session: bool,
    playing: bool,
    music_open: bool,
    track_changed: bool,
    resting: bool,
    armed: bool,
) -> RestDecision {
    let cancel = if armed {
        RestTimer::Cancel
    } else {
        RestTimer::Keep
    };
    if !session {
        // The session's end releases everything on its own path.
        return RestDecision {
            timer: cancel,
            wake: false,
        };
    }
    if playing || music_open {
        return RestDecision {
            timer: cancel,
            wake: resting,
        };
    }
    if track_changed {
        return RestDecision {
            timer: RestTimer::Arm,
            wake: resting,
        };
    }
    RestDecision {
        timer: if resting || armed {
            RestTimer::Keep
        } else {
            RestTimer::Arm
        },
        wake: false,
    }
}

/// The rest timer fired: release the artwork only if the session is still idle.
pub fn rest_due(session: bool, playing: bool, music_open: bool) -> bool {
    session && !playing && !music_open
}

pub struct LyricsQuery {
    /// The track generation this query belongs to; its reply carries it back.
    pub gen: u64,
    /// The one artist sent to LRCLIB; empty when unknown.
    pub artist: String,
    /// Every credited name, for matching results (`query::MAX_ARTISTS` cap).
    pub artists: Vec<String>,
    pub title: String,
    pub duration_s: u32,
}

pub enum MediaEvent {
    Signal(Signal),
    Snapshot(Box<Snapshot>),
    NoSession,
    Artwork(Option<Box<Art>>),
    /// The new session's source-app icon (None: not resolvable).
    Badge(Option<Box<Badge>>),
    /// The new session's source app (its AppUserModelID or executable name): the player the
    /// Now Playing card's OPEN PLAYER starts again later.
    Source(String),
    Device(Box<SendDevice>),
    DeviceFailed,
    /// Loopback levels, or None once when capture is unavailable.
    Bands(Option<[f32; BANDS]>),
    /// Lyrics for the track generation (`LyricsQuery::gen`) they were asked for.
    Lyrics(u64, Option<lrc::Lyrics>),
}

impl std::fmt::Debug for MediaEvent {
    // Variant names only: track text never reaches the log (docs/RULES.md §7).
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = match self {
            MediaEvent::Signal(_) => "Signal",
            MediaEvent::Snapshot(_) => "Snapshot",
            MediaEvent::NoSession => "NoSession",
            MediaEvent::Artwork(_) => "Artwork",
            MediaEvent::Badge(_) => "Badge",
            MediaEvent::Source(_) => "Source",
            MediaEvent::Device(_) => "Device",
            MediaEvent::DeviceFailed => "DeviceFailed",
            MediaEvent::Bands(_) => "Bands",
            MediaEvent::Lyrics(..) => "Lyrics",
        };
        f.write_str(name)
    }
}

/// What changed, for the app to redraw and re-arm.
#[derive(Default)]
pub struct Update {
    pub session: bool,
    pub track: bool,
    pub status: bool,
    pub timeline: bool,
    pub ended: bool,
    pub art: Option<Box<Art>>,
    pub art_gone: bool,
    pub badge: Option<Box<Badge>>,
    pub badge_gone: bool,
    /// A new session's source app.
    pub source: Option<String>,
    pub device: Option<SendDevice>,
    pub bands: Option<[f32; BANDS]>,
    pub fallback: bool,
    pub lyrics: bool,
    /// The raw timeline read differs from the previous one (a fresher sample landed).
    pub raw_timeline: bool,
}

/// Where the current song's lyrics stand (Step 8b). Kept with `MediaModule::track_gen`, reset
/// to `None` on every track change.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FetchStatus {
    #[default]
    None,
    /// A job is out for this generation.
    Pending,
    /// Lines arrived (and sit in the disk cache); they may have been trimmed since.
    Fetched,
    /// No match or a failed lookup: not asked again for this song.
    NotFound,
}

/// Whether a lyrics job goes out now: once per song while lyrics are wanted. A song whose
/// lines were trimmed (Fetched, no lines) asks again, which reads the disk cache; NotFound
/// never re-hits LRCLIB on play/pause. Pure.
pub fn should_fetch(wanted: bool, status: FetchStatus, have_lines: bool, has_title: bool) -> bool {
    wanted
        && has_title
        && match status {
            FetchStatus::None => true,
            FetchStatus::Fetched => !have_lines,
            FetchStatus::Pending | FetchStatus::NotFound => false,
        }
}

/// What the phone's lyrics sheet shows (Remote Phase 2): "off" (fetching is off on the PC),
/// "idle" (no song), "finding", "synced", "plain" or "none". Pure.
pub fn lyric_status(
    enabled: bool,
    has_title: bool,
    fetch: FetchStatus,
    lyrics: Option<&lrc::Lyrics>,
) -> &'static str {
    match lyrics {
        _ if !enabled => "off",
        _ if !has_title => "idle",
        Some(l) if l.lines.is_empty() => "none",
        Some(l) if l.synced => "synced",
        Some(_) => "plain",
        None if fetch == FetchStatus::NotFound => "none",
        None => "finding",
    }
}

/// What a lyrics reply means for the current song: `None` drops it (stale generation, or
/// lyrics switched off meanwhile), else the new status. Pure.
pub fn reply_status(
    wanted: bool,
    current_gen: u64,
    reply_gen: u64,
    has_lines: bool,
) -> Option<FetchStatus> {
    if !wanted || reply_gen != current_gen {
        return None;
    }
    Some(if has_lines {
        FetchStatus::Fetched
    } else {
        FetchStatus::NotFound
    })
}

fn bands_sink(levels: Option<[f32; BANDS]>) {
    post_event(AppEvent::Media(MediaEvent::Bands(levels)));
}

/// What a snapshot does to the one-shot timeline re-read after a track change (Step 8b-sync):
/// the first snapshot of a new song often still carries the old song's position or 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resync {
    Arm,
    Kill,
    Leave,
}

/// Arm on a track change while playing; kill on pause or stop, session end, a track change
/// while not playing, or a fresher raw timeline (a TimelinePropertiesChanged already landed).
/// Pure.
pub fn resync_action(u: &Update, playing: bool) -> Resync {
    if u.ended {
        Resync::Kill
    } else if u.track {
        if playing {
            Resync::Arm
        } else {
            Resync::Kill
        }
    } else if (u.status && !playing) || u.raw_timeline {
        Resync::Kill
    } else {
        Resync::Leave
    }
}

/// Lyric time for a track position and the user's offset (positive = lines sooner, the sign
/// of LRC `[offset:]`), clamped at 0. Pure.
pub fn offset_ms(pos_ms: i64, offset: i32) -> u32 {
    pos_ms
        .saturating_add(i64::from(offset))
        .clamp(0, i64::from(u32::MAX)) as u32
}

pub struct MediaModule {
    loopback: Option<Loopback>,
    /// The current snapshot with its timeline ANCHORED (`timeline::anchor`): what every
    /// position read (lyrics, scrubber) extrapolates from.
    snapshot: Option<Snapshot>,
    /// The last raw timeline read as the source reported it, judged against the next one.
    raw: Option<Sample>,
    /// Settings > Panels > Lyric offset: positive shows lines sooner.
    lyric_offset_ms: i32,
    /// `--log-lyrics`: Snapshot lines go to the worker's lyrics log.
    log_lyrics: bool,
    lyrics: Option<lrc::Lyrics>,
    lyrics_enabled: bool,
    /// Bumped on every track change and session end; stale lyrics replies are dropped.
    track_gen: u64,
    fetch: FetchStatus,
    /// Loopback reported it cannot capture: bars use the procedural pattern.
    pub procedural: bool,
}

impl MediaModule {
    pub fn new(lyrics_enabled: bool) -> Self {
        Self {
            loopback: None,
            snapshot: None,
            raw: None,
            lyric_offset_ms: 0,
            log_lyrics: false,
            lyrics: None,
            lyrics_enabled,
            track_gen: 0,
            fetch: FetchStatus::None,
            procedural: false,
        }
    }

    pub fn snapshot(&self) -> Option<&Snapshot> {
        self.snapshot.as_ref()
    }

    pub fn playing(&self) -> bool {
        self.snapshot
            .as_ref()
            .is_some_and(|s| s.status == Status::Playing)
    }

    pub fn set_lyric_offset(&mut self, ms: i32) {
        self.lyric_offset_ms = ms;
    }

    pub fn set_log_lyrics(&mut self, on: bool) {
        self.log_lyrics = on;
    }

    /// (track ms, lyric ms) at `now`: the anchored position, then plus the user's offset.
    fn lyric_ms(&self, s: &Snapshot, now: i64) -> (u32, u32) {
        let pos = s.timeline.position_at(s.status == Status::Playing, now);
        let pos_ms = (pos - s.timeline.start).max(0) / TICKS_PER_MS;
        let eff = offset_ms(pos_ms, self.lyric_offset_ms);
        (pos_ms.min(i64::from(u32::MAX)) as u32, eff)
    }

    /// `--log-lyrics`: one update_lyric line (no lyric text, no titles).
    pub fn lyric_trace(&self, now: i64, delay: Option<u32>) -> Option<String> {
        let s = self.snapshot.as_ref()?;
        let (pos_ms, eff) = self.lyric_ms(s, now);
        let line = self.lyrics.as_ref().and_then(|l| {
            let i = if l.synced {
                lrc::line_at(&l.lines, eff)?
            } else {
                let dur = ((s.timeline.end - s.timeline.start).max(0) / TICKS_PER_MS) as u32;
                lrc::plain_at(l.lines.len(), eff, dur)?.0
            };
            Some((i, l.lines[i].ms))
        });
        let (li, lt) = match line {
            Some((i, t)) => (i as i64, i64::from(t)),
            None => (-1, -1),
        };
        Some(format!(
            "lyric gen={} now={now} extrapolated_ms={pos_ms} offset_ms={} effective_ms={eff} line={li} line_ms={lt} delay_ms={}",
            self.track_gen,
            self.lyric_offset_ms,
            delay.map_or(-1, i64::from),
        ))
    }

    /// Lyrics fetching on or off. Turning it on mid-song fetches the current song once.
    pub fn set_lyrics_enabled(&mut self, on: bool, ctx: &Ctx) {
        self.lyrics_enabled = on;
        if !on {
            self.lyrics = None;
            self.fetch = FetchStatus::None;
        }
        self.ensure_lyrics(ctx);
    }

    /// Sends the lyrics job for the current song when `should_fetch` says so.
    fn ensure_lyrics(&mut self, ctx: &Ctx) {
        let Some(s) = self.snapshot.as_ref() else {
            return;
        };
        let go = should_fetch(
            self.lyrics_enabled,
            self.fetch,
            self.lyrics.is_some(),
            !s.track.title.is_empty(),
        );
        if !go {
            return;
        }
        let d = s.timeline.end - s.timeline.start;
        // Browser sessions report channel names and decorated video titles.
        let q = query::clean(&s.track.artist, &s.track.title);
        ctx.worker
            .send(Job::Media(backend::Job::Lyrics(Box::new(LyricsQuery {
                gen: self.track_gen,
                artist: q.artist,
                artists: q.artists,
                title: q.title,
                duration_s: (d.max(0) / TICKS_PER_SECOND) as u32,
            }))));
        self.fetch = FetchStatus::Pending;
    }

    /// `--demo --scenario lyrics`: lines for the current song without any lookup.
    pub fn demo_lyrics(&mut self, l: lrc::Lyrics) {
        self.lyrics = Some(l);
        self.fetch = FetchStatus::Fetched;
    }

    /// Where the current song's lyrics lookup stands (the sheet says "Finding lyrics…").
    pub fn lyrics_status(&self) -> FetchStatus {
        self.fetch
    }

    #[cfg(test)]
    pub fn track_gen(&self) -> u64 {
        self.track_gen
    }

    pub fn loopback_running(&self) -> bool {
        self.loopback.is_some()
    }

    /// Starts or stops (and joins) the loopback thread.
    pub fn set_loopback(&mut self, on: bool) {
        if on == self.loopback.is_some() || (on && self.procedural) {
            return;
        }
        if on {
            match Loopback::start(bands_sink) {
                Ok(l) => self.loopback = Some(l),
                Err(e) => {
                    log!("loopback thread failed: {:?}", e.code());
                    self.procedural = true;
                }
            }
        } else {
            self.loopback = None;
        }
    }

    /// The track-change re-read: the timeline is read again and goes through the anchor rule.
    pub fn resync(&self, ctx: &Ctx) {
        if self.playing() {
            ctx.worker
                .send(Job::Media(backend::Job::Refresh(Signal::Timeline)));
        }
    }

    pub fn send(&self, ctx: &Ctx, c: Command) {
        ctx.worker.send(Job::Media(backend::Job::Command(c)));
    }

    /// The lyric line showing at `now` and the wall-clock ms until the next one.
    pub fn lyric(&self, now: i64) -> Option<(&str, Option<u32>)> {
        let lyrics = self.lyrics.as_ref()?;
        let lines = &lyrics.lines;
        let s = self.snapshot.as_ref()?;
        let (_, ms) = self.lyric_ms(s, now);
        let wall = |n: u32| timeline::wall_ms(n, s.timeline.rate);
        if !lyrics.synced {
            let dur = ((s.timeline.end - s.timeline.start).max(0) / TICKS_PER_MS) as u32;
            let (i, next) = lrc::plain_at(lines.len(), ms, dur)?;
            return Some((lines[i].text.as_str(), next.map(wall)));
        }
        let i = lrc::line_at(lines, ms)?;
        let next = lrc::next_after(lines, ms).map(|n| wall(n - ms));
        Some((lines[i].text.as_str(), next))
    }

    /// Every lyric line and the one showing at `now` (the desktop Now Playing sheet's list):
    /// synced lines by their time tags, plain lines spread over the track.
    pub fn lyric_lines(&self, now: i64) -> Option<(&[lrc::Line], Option<usize>)> {
        let lyrics = self.lyrics.as_ref()?;
        let s = self.snapshot.as_ref()?;
        let (_, ms) = self.lyric_ms(s, now);
        let i = if lyrics.synced {
            lrc::line_at(&lyrics.lines, ms)
        } else {
            let dur = ((s.timeline.end - s.timeline.start).max(0) / TICKS_PER_MS) as u32;
            lrc::plain_at(lyrics.lines.len(), ms, dur).map(|(i, _)| i)
        };
        Some((&lyrics.lines, i))
    }

    /// The current song's lyrics for the phone: the generation (it moves with every song), the
    /// sheet's status (`lyric_status`), the owner's offset and the lines, if any.
    pub fn phone_lyrics(&self) -> (u64, &'static str, i32, &[lrc::Line]) {
        let has_title = self
            .snapshot
            .as_ref()
            .is_some_and(|s| !s.track.title.is_empty());
        let l = self.lyrics.as_ref();
        let status = lyric_status(self.lyrics_enabled, has_title, self.fetch, l);
        let lines = l.map_or(&[][..], |l| l.lines.as_slice());
        (self.track_gen, status, self.lyric_offset_ms, lines)
    }

    /// Synced lines are in hand for the current song (the Now Playing card's band shows them).
    pub fn has_synced(&self) -> bool {
        self.lyrics
            .as_ref()
            .is_some_and(|l| l.synced && !l.lines.is_empty())
    }

    /// The live (pill) lyric: the synced line showing at `now`, None in a gap (before the
    /// first line, a blank line) or without synced lyrics, plus the wall-clock ms until the
    /// next time tag. Plain lyrics never drive the pill.
    pub fn live_lyric(&self, now: i64) -> (Option<&str>, Option<u32>) {
        let (Some(lyrics), Some(s)) = (self.lyrics.as_ref(), self.snapshot.as_ref()) else {
            return (None, None);
        };
        if !lyrics.synced {
            return (None, None);
        }
        let (_, ms) = self.lyric_ms(s, now);
        let (i, next) = lrc::live_at(&lyrics.lines, ms);
        let next = next.map(|n| timeline::wall_ms(n, s.timeline.rate));
        (i.map(|i| lyrics.lines[i].text.as_str()), next)
    }

    /// The time tags of the live line at `now` (its karaoke sweep), playing or paused.
    pub fn live_time(&self, now: i64) -> Option<lrc::LineTime> {
        let (lyrics, s) = (self.lyrics.as_ref()?, self.snapshot.as_ref()?);
        if !lyrics.synced {
            return None;
        }
        let (_, ms) = self.lyric_ms(s, now);
        lrc::live_time(&lyrics.lines, ms)
    }

    pub fn on_media(&mut self, ev: MediaEvent, ctx: &Ctx) -> Update {
        let mut u = Update::default();
        match ev {
            MediaEvent::Signal(s) => {
                // Session-list changes are rare and explain any wake-up at idle.
                if s == Signal::Sessions {
                    log!("media: sessions changed");
                }
                ctx.worker.send(Job::Media(backend::Job::Refresh(s)));
            }
            MediaEvent::Snapshot(s) => {
                let mut s = *s;
                u.session = self.snapshot.is_none();
                u.track = s.new_track || u.session;
                if u.track {
                    self.lyrics = None;
                    self.track_gen += 1;
                    self.fetch = FetchStatus::None;
                    u.lyrics = true;
                }
                let raw = Sample {
                    timeline: s.timeline,
                    status: s.status,
                    gen: self.track_gen,
                };
                let now = crate::platform::filetime_now();
                let prev = match (&self.raw, &self.snapshot) {
                    (Some(r), Some(o)) => Some((r, &o.timeline)),
                    _ => None,
                };
                let (anchored, how, valid) = timeline::anchor(prev, &raw, now);
                u.raw_timeline = self.raw.is_none_or(|r| r.timeline != raw.timeline);
                if self.log_lyrics {
                    let t = &raw.timeline;
                    ctx.worker.send(Job::LyricsLog(format!(
                        "snapshot gen={} now={now} pos_ms={} start_ms={} end_ms={} last_updated={} rate={} status={:?} valid={valid} anchor={}",
                        raw.gen,
                        t.position / TICKS_PER_MS,
                        t.start / TICKS_PER_MS,
                        t.end / TICKS_PER_MS,
                        t.updated,
                        t.rate,
                        raw.status,
                        how.name(),
                    )));
                }
                self.raw = Some(raw);
                s.timeline = anchored;
                let old = self.snapshot.as_ref();
                u.status = old.is_none_or(|o| o.status != s.status);
                u.timeline = old.is_none_or(|o| o.timeline != s.timeline);
                self.snapshot = Some(s);
                // A track change, or a resume after the trim dropped the lines (cache read).
                if u.track || u.status {
                    self.ensure_lyrics(ctx);
                }
            }
            MediaEvent::NoSession => {
                if self.snapshot.take().is_some() {
                    u.ended = true;
                }
                self.raw = None;
                self.lyrics = None;
                self.track_gen += 1;
                self.fetch = FetchStatus::None;
                self.loopback = None;
            }
            MediaEvent::Artwork(Some(a)) => u.art = Some(a),
            MediaEvent::Artwork(None) => u.art_gone = true,
            MediaEvent::Badge(Some(b)) => u.badge = Some(b),
            MediaEvent::Badge(None) => u.badge_gone = true,
            MediaEvent::Source(id) => u.source = Some(id),
            MediaEvent::Device(d) => u.device = Some(*d),
            MediaEvent::DeviceFailed => {
                u.art_gone = true;
                u.badge_gone = true;
            }
            MediaEvent::Bands(Some(b)) => {
                if self.loopback.is_some() {
                    u.bands = Some(b);
                }
            }
            MediaEvent::Bands(None) => {
                self.loopback = None;
                self.procedural = true;
                u.fallback = true;
            }
            MediaEvent::Lyrics(gen, l) => {
                let l = l.filter(|v| !v.lines.is_empty());
                let wanted = self.lyrics_enabled && self.snapshot.is_some();
                match reply_status(wanted, self.track_gen, gen, l.is_some()) {
                    Some(status) => {
                        self.fetch = status;
                        self.lyrics = l;
                        u.lyrics = true;
                    }
                    None if gen != self.track_gen => log!("lyrics: stale reply dropped"),
                    None => {}
                }
            }
        }
        u
    }
}

impl Module for MediaModule {
    fn id(&self) -> ModuleId {
        ModuleId::Media
    }

    fn start(&mut self, ctx: &Ctx) -> Result<()> {
        ctx.worker.send(Job::Media(backend::Job::Start));
        Ok(())
    }

    fn on_event(&mut self, ev: &AppEvent, _ctx: &Ctx) {
        // Lyrics are panel data; while nothing plays they are dropped on the collapse trim.
        // The status stays Fetched: resuming reads the lines back from the disk cache.
        if matches!(ev, AppEvent::Trim) && !self.playing() {
            self.lyrics = None;
        }
    }

    fn stop(&mut self, ctx: &Ctx) {
        self.loopback = None;
        self.snapshot = None;
        self.raw = None;
        self.lyrics = None;
        ctx.worker.send(Job::Media(backend::Job::Stop));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refused_or_sessionless_commands_fall_back_to_keys() {
        for c in [Command::PlayPause, Command::Next, Command::Previous] {
            assert_eq!(key_fallback(c, Some(true)), None, "the session took it");
            assert_eq!(key_fallback(c, Some(false)), Some(c), "refused: the key");
            assert_eq!(key_fallback(c, None), Some(c), "no session: the key");
        }
        assert_eq!(key_fallback(Command::Seek(5), Some(false)), None);
        assert_eq!(key_fallback(Command::Seek(5), None), None);
    }

    #[test]
    fn controls_map_to_commands() {
        let t = Timeline {
            start: 0,
            end: 100 * TICKS_PER_SECOND,
            ..Default::default()
        };
        assert_eq!(
            command_for(Control::PlayPause, &t),
            Some(Command::PlayPause)
        );
        assert_eq!(command_for(Control::Next, &t), Some(Command::Next));
        assert_eq!(command_for(Control::Previous, &t), Some(Command::Previous));
        assert_eq!(
            command_for(Control::Scrub(0.5), &t),
            Some(Command::Seek(50 * TICKS_PER_SECOND))
        );
        assert_eq!(command_for(Control::Volume(0.5), &t), None);
        let live = Timeline::default();
        assert_eq!(
            command_for(Control::Scrub(0.5), &live),
            None,
            "unknown length"
        );
    }

    #[test]
    fn paused_session_rests_after_a_period_and_wakes_on_demand() {
        use RestTimer::*;
        let d = |timer, wake| RestDecision { timer, wake };
        // (session, playing, music_open, track_changed, resting, armed)
        // Paused with the pill showing: the period starts once, then runs undisturbed.
        assert_eq!(
            rest_decision(true, false, false, false, false, false),
            d(Arm, false)
        );
        assert_eq!(
            rest_decision(true, false, false, false, false, true),
            d(Keep, false)
        );
        // Already resting and still idle: nothing runs (no timer at rest).
        assert_eq!(
            rest_decision(true, false, false, false, true, false),
            d(Keep, false)
        );
        // Play wakes and stops the period.
        assert_eq!(
            rest_decision(true, true, false, false, true, false),
            d(Keep, true)
        );
        assert_eq!(
            rest_decision(true, true, false, false, false, true),
            d(Cancel, false)
        );
        // Opening the Music view wakes, even while paused.
        assert_eq!(
            rest_decision(true, false, true, false, true, false),
            d(Keep, true)
        );
        assert_eq!(
            rest_decision(true, false, true, false, false, true),
            d(Cancel, false)
        );
        // A track change while paused wakes and starts a fresh period.
        assert_eq!(
            rest_decision(true, false, false, true, true, false),
            d(Arm, true)
        );
        assert_eq!(
            rest_decision(true, false, false, true, false, true),
            d(Arm, false)
        );
        // No session: only the timer goes.
        assert_eq!(
            rest_decision(false, false, false, false, false, true),
            d(Cancel, false)
        );
        assert_eq!(
            rest_decision(false, false, false, false, false, false),
            d(Keep, false)
        );
        // The timer acts only on a session that is still idle.
        assert!(rest_due(true, false, false));
        assert!(!rest_due(true, true, false));
        assert!(!rest_due(true, false, true));
        assert!(!rest_due(false, false, false));
    }

    #[test]
    fn fetch_rules_fetch_once_per_song() {
        use FetchStatus::*;
        // (wanted, status, have_lines, has_title)
        assert!(should_fetch(true, None, false, true), "track change");
        assert!(
            !should_fetch(false, None, false, true),
            "lyrics off: no egress"
        );
        assert!(!should_fetch(true, None, false, false), "no title");
        assert!(
            !should_fetch(true, Pending, false, true),
            "one job at a time"
        );
        assert!(!should_fetch(true, Fetched, true, true), "lines in hand");
        assert!(
            should_fetch(true, Fetched, false, true),
            "trimmed: re-read the cache"
        );
        assert!(
            !should_fetch(true, NotFound, false, true),
            "a miss stays a miss"
        );
    }

    #[test]
    fn replies_attach_only_to_their_own_song() {
        use FetchStatus::*;
        assert_eq!(reply_status(true, 3, 3, true), Some(Fetched));
        assert_eq!(reply_status(true, 3, 3, false), Some(NotFound));
        assert_eq!(reply_status(true, 4, 3, true), Option::None, "stale reply");
        assert_eq!(
            reply_status(false, 3, 3, true),
            Option::None,
            "switched off"
        );
    }

    fn snap(title: &str, status: Status, new_track: bool) -> MediaEvent {
        MediaEvent::Snapshot(Box::new(Snapshot {
            track: Track {
                title: title.into(),
                artist: "A".into(),
                album: String::new(),
            },
            status,
            timeline: Timeline {
                start: 0,
                end: 200 * TICKS_PER_SECOND,
                ..Default::default()
            },
            new_track,
        }))
    }

    fn lyrics() -> Option<lrc::Lyrics> {
        Some(lrc::Lyrics {
            lines: lrc::parse(
                "[00:01.00]one
[00:05.00]two",
            ),
            synced: true,
        })
    }

    /// The module's fetch bookkeeping end to end: jobs counted on a test worker.
    #[test]
    fn module_fetch_lifecycle() {
        let (worker, rx) = crate::worker::Worker::null();
        let ctx = Ctx { worker: &worker };
        let mut total = 0;
        let mut sent = || {
            total += rx
                .try_iter()
                .filter(|j| matches!(j, Job::Media(backend::Job::Lyrics(_))))
                .count();
            total
        };
        let mut m = MediaModule::new(false);
        m.on_media(snap("Song", Status::Playing, true), &ctx);
        assert_eq!(m.lyrics_status(), FetchStatus::None, "off: nothing asked");
        // Toggling on mid-song fetches once; a second toggle while pending does not.
        m.set_lyrics_enabled(true, &ctx);
        assert_eq!(m.lyrics_status(), FetchStatus::Pending);
        let gen = m.track_gen();
        m.set_lyrics_enabled(true, &ctx);
        assert_eq!(sent(), 1);
        // A miss: pause and resume never ask again.
        m.on_media(MediaEvent::Lyrics(gen, Option::None), &ctx);
        assert_eq!(m.lyrics_status(), FetchStatus::NotFound);
        m.on_media(snap("Song", Status::Paused, false), &ctx);
        m.on_media(snap("Song", Status::Playing, false), &ctx);
        assert_eq!(sent(), 1);
        // Next song: a late reply for the old one is dropped.
        m.on_media(snap("Next", Status::Playing, true), &ctx);
        assert_eq!(sent(), 2);
        m.on_media(MediaEvent::Lyrics(gen, lyrics()), &ctx);
        assert_eq!(m.lyrics_status(), FetchStatus::Pending);
        assert_eq!(
            m.live_lyric(0).0,
            Option::None,
            "never the previous song's line"
        );
        m.on_media(MediaEvent::Lyrics(m.track_gen(), lyrics()), &ctx);
        assert_eq!(m.lyrics_status(), FetchStatus::Fetched);
        // Trimmed while paused, resumed: one cache read goes out.
        m.on_media(snap("Next", Status::Paused, false), &ctx);
        m.on_event(&AppEvent::Trim, &ctx);
        m.on_media(snap("Next", Status::Playing, false), &ctx);
        assert_eq!(sent(), 3);
    }

    /// Plain lyrics feed the music view only: no pill line, no sweep, no Auto-Hide hold.
    #[test]
    fn plain_lyrics_never_drive_the_pill() {
        let (worker, _rx) = crate::worker::Worker::null();
        let ctx = Ctx { worker: &worker };
        let mut m = MediaModule::new(true);
        m.on_media(snap("Song", Status::Playing, true), &ctx);
        let plain = lrc::Lyrics {
            lines: lrc::parse_plain("one\ntwo"),
            synced: false,
        };
        m.on_media(MediaEvent::Lyrics(m.track_gen(), Some(plain)), &ctx);
        assert_eq!(m.lyrics_status(), FetchStatus::Fetched);
        assert!(m.lyric(0).is_some(), "the view still shows plain text");
        for now in [0, 3 * TICKS_PER_SECOND] {
            assert_eq!(m.live_lyric(now), (Option::None, Option::None));
            assert!(m.live_time(now).is_none());
        }
    }

    #[test]
    fn debug_output_never_contains_track_text() {
        let ev = MediaEvent::Snapshot(Box::new(Snapshot {
            track: Track {
                title: "Secret Song".into(),
                artist: "Someone".into(),
                album: String::new(),
            },
            status: Status::Playing,
            timeline: Timeline::default(),
            new_track: true,
        }));
        let s = format!("{ev:?}");
        assert_eq!(s, "Snapshot");
    }

    #[test]
    fn user_offset_moves_the_lyric_time() {
        assert_eq!(offset_ms(10_000, 0), 10_000);
        assert_eq!(offset_ms(10_000, 250), 10_250, "positive = sooner");
        assert_eq!(offset_ms(10_000, -1_500), 8_500);
        assert_eq!(offset_ms(1_000, -5_000), 0, "clamped at 0");
        // Active line with the offset: [00:01] one, [00:05] two.
        let l = lyrics().map(|l| l.lines).unwrap_or_default();
        assert_eq!(lrc::line_at(&l, offset_ms(4_800, 0)), Some(0));
        assert_eq!(lrc::line_at(&l, offset_ms(4_800, 250)), Some(1));
        assert_eq!(lrc::line_at(&l, offset_ms(5_100, -250)), Some(0));
    }

    #[test]
    fn module_applies_offset_and_rate_to_the_lyric() {
        let (worker, _rx) = crate::worker::Worker::null();
        let ctx = Ctx { worker: &worker };
        let mut m = MediaModule::new(true);
        let now = crate::platform::filetime_now();
        let ev = |rate: f64| {
            MediaEvent::Snapshot(Box::new(Snapshot {
                track: Track {
                    title: "T".into(),
                    artist: "A".into(),
                    album: String::new(),
                },
                status: Status::Playing,
                timeline: Timeline {
                    start: 0,
                    end: 200 * TICKS_PER_SECOND,
                    position: 3 * TICKS_PER_SECOND,
                    updated: now,
                    rate,
                },
                new_track: true,
            }))
        };
        m.on_media(ev(2.0), &ctx);
        m.demo_lyrics(lrc::Lyrics {
            lines: lrc::parse("[00:01.00]one\n[00:05.00]two\n[00:09.00]three"),
            synced: true,
        });
        // At 3 s (plus a few ms of test time) at 2x: line "one", next tag 2 s of media = 1 s.
        let (line, next) = m
            .lyric(now)
            .map(|(l, n)| (l.to_owned(), n))
            .unwrap_or_default();
        assert_eq!(line, "one");
        assert_eq!(next, Some(1_000));
        m.set_lyric_offset(2_500);
        let (line, next) = m
            .lyric(now)
            .map(|(l, n)| (l.to_owned(), n))
            .unwrap_or_default();
        assert_eq!(line, "two", "offset +2.5 s shows the next line sooner");
        assert_eq!(next, Some(1_750), "(9000 - 5500) / 2");
        let (pill, n) = m.live_lyric(now);
        assert_eq!(pill, Some("two"));
        assert_eq!(n, Some(1_750));
    }

    #[test]
    fn snapshots_go_through_the_anchor() {
        let (worker, _rx) = crate::worker::Worker::null();
        let ctx = Ctx { worker: &worker };
        let mut m = MediaModule::new(false);
        let mk = |position: i64, updated: i64, new_track: bool| {
            MediaEvent::Snapshot(Box::new(Snapshot {
                track: Track::default(),
                status: Status::Playing,
                timeline: Timeline {
                    start: 0,
                    end: 200 * TICKS_PER_SECOND,
                    position,
                    updated,
                    rate: 1.0,
                },
                new_track,
            }))
        };
        let now = crate::platform::filetime_now();
        let u = m.on_media(
            mk(30 * TICKS_PER_SECOND, now - 10 * TICKS_PER_SECOND, true),
            &ctx,
        );
        assert!(u.track && u.raw_timeline);
        assert_eq!(resync_action(&u, m.playing()), Resync::Arm);
        let first = m.snapshot().map(|s| s.timeline).unwrap_or_default();
        // A stale Position with a fresh LastUpdatedTime: the anchor (and the screen) holds.
        let u = m.on_media(mk(30 * TICKS_PER_SECOND, now, false), &ctx);
        assert!(!u.timeline, "anchored timeline unchanged");
        assert!(u.raw_timeline);
        assert_eq!(
            resync_action(&u, m.playing()),
            Resync::Kill,
            "a fresher read landed"
        );
        assert_eq!(m.snapshot().map(|s| s.timeline), Some(first));
        // LastUpdatedTime 0 with a new position: anchored on now, never frozen.
        m.on_media(mk(50 * TICKS_PER_SECOND, 0, false), &ctx);
        let t = m.snapshot().map(|s| s.timeline).unwrap_or_default();
        assert!(t.updated >= now);
        assert_eq!(t.position, 50 * TICKS_PER_SECOND);
    }

    #[test]
    fn resync_arms_only_for_a_playing_track_change() {
        let u = |f: fn(&mut Update)| {
            let mut u = Update::default();
            f(&mut u);
            u
        };
        assert_eq!(resync_action(&u(|u| u.track = true), true), Resync::Arm);
        assert_eq!(resync_action(&u(|u| u.track = true), false), Resync::Kill);
        assert_eq!(
            resync_action(&u(|u| u.status = true), false),
            Resync::Kill,
            "pause"
        );
        assert_eq!(resync_action(&u(|u| u.status = true), true), Resync::Leave);
        assert_eq!(resync_action(&u(|u| u.ended = true), true), Resync::Kill);
        assert_eq!(
            resync_action(&u(|u| u.raw_timeline = true), true),
            Resync::Kill
        );
        assert_eq!(resync_action(&Update::default(), true), Resync::Leave);
    }

    #[test]
    fn phone_lyric_status() {
        let line = lrc::Line {
            ms: 0,
            text: "la".into(),
        };
        let synced = lrc::Lyrics {
            lines: vec![line.clone()],
            synced: true,
        };
        let plain = lrc::Lyrics {
            lines: vec![line],
            synced: false,
        };
        let empty = lrc::Lyrics {
            lines: Vec::new(),
            synced: true,
        };
        use FetchStatus as F;
        assert_eq!(lyric_status(false, true, F::Fetched, Some(&synced)), "off");
        assert_eq!(lyric_status(true, false, F::None, None), "idle");
        assert_eq!(
            lyric_status(true, true, F::Fetched, Some(&synced)),
            "synced"
        );
        assert_eq!(lyric_status(true, true, F::Fetched, Some(&plain)), "plain");
        assert_eq!(lyric_status(true, true, F::Fetched, Some(&empty)), "none");
        assert_eq!(lyric_status(true, true, F::NotFound, None), "none");
        assert_eq!(lyric_status(true, true, F::Pending, None), "finding");
        assert_eq!(lyric_status(true, true, F::None, None), "finding");
        assert_eq!(
            lyric_status(true, true, F::Fetched, None),
            "finding",
            "trimmed lines come back from the disk cache"
        );
    }
}
