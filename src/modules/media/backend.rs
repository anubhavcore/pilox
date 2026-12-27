//! The T2 half of the media module: the GSMTC session manager, the subscribed session, transport
//! commands, artwork decoding and the setting-gated lyrics fetch. Everything here may block (it
//! runs on the worker); WinRT event handlers only post a `Signal` to T0 (docs/RULES.md §3), which
//! answers with a `Refresh` job.

use std::path::{Path, PathBuf};

use windows::core::{Result, HSTRING};
use windows::Foundation::{TypedEventHandler, Uri};
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionMediaProperties as Properties,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as PlaybackStatus,
};
use windows::Storage::Streams::{Buffer, DataReader, InputStreamOptions};
use windows::Web::Http::HttpClient;
use windows::Win32::Foundation::E_INVALIDARG;

use super::timeline::Timeline;
use super::{
    colour, lrc, query, Art, Badge, Command, LyricsQuery, MediaEvent, Signal, Snapshot, Status,
    Track,
};
use crate::event::{post_event, AppEvent};
use crate::log;
use crate::platform::{appicon, wic};
use crate::render::artwork::{self, ART_PX};

/// Lyrics cache size cap (ARCHITECTURE §4 rule 3).
pub const LYRICS_CACHE_FILES: usize = 200;
/// A source may announce a new track before its thumbnail is readable; the thumbnail is tried
/// again on the next few signals of the same track.
const ART_ATTEMPTS: u8 = 3;
/// Sessions examined when `--media-source` filters the list (a PC rarely has more than a few).
const MAX_LISTED: usize = 16;
/// Longest lyrics response accepted, bytes.
const MAX_LYRICS_BYTES: usize = 512 * 1024;

pub enum Job {
    Start,
    Refresh(Signal),
    Command(Command),
    Lyrics(Box<LyricsQuery>),
    Stop,
}

fn post(ev: MediaEvent) {
    post_event(AppEvent::Media(ev));
}

fn signal(s: Signal) -> Result<()> {
    post(MediaEvent::Signal(s));
    Ok(())
}

/// Manager plus its two subscriptions; unsubscribes on drop.
struct ManagerSub {
    manager: Manager,
    tokens: [i64; 2],
}

impl Drop for ManagerSub {
    fn drop(&mut self) {
        let _ = self.manager.RemoveSessionsChanged(self.tokens[0]);
        let _ = self.manager.RemoveCurrentSessionChanged(self.tokens[1]);
    }
}

/// The current session plus its three subscriptions; unsubscribes on drop.
struct SessionSub {
    session: Session,
    tokens: [i64; 3],
}

impl SessionSub {
    fn new(session: Session) -> Result<Self> {
        let props = session
            .MediaPropertiesChanged(&TypedEventHandler::new(|_, _| signal(Signal::Properties)))?;
        let playback = session
            .PlaybackInfoChanged(&TypedEventHandler::new(|_, _| signal(Signal::Playback)))?;
        let timeline = session
            .TimelinePropertiesChanged(&TypedEventHandler::new(|_, _| signal(Signal::Timeline)))?;
        Ok(Self {
            session,
            tokens: [props, playback, timeline],
        })
    }
}

impl Drop for SessionSub {
    fn drop(&mut self) {
        let _ = self.session.RemoveMediaPropertiesChanged(self.tokens[0]);
        let _ = self.session.RemovePlaybackInfoChanged(self.tokens[1]);
        let _ = self.session.RemoveTimelinePropertiesChanged(self.tokens[2]);
    }
}

#[derive(Default)]
pub struct Backend {
    /// `--media-source` (test aid): only sessions whose app id contains this text are seen.
    filter: Option<String>,
    // Session before manager (drop order).
    session: Option<SessionSub>,
    manager: Option<ManagerSub>,
    track: Option<Track>,
    /// Thumbnail reads left for the current track while it has none.
    art_retries: u8,
    /// The last source app's icon (id, px, pixels): one entry, so a player that stops and
    /// starts again does not go through the shell every time.
    badge: Option<(String, u32, Option<Vec<u8>>)>,
}

/// Whether a session from the app `aumid` is seen with the `--media-source` filter (None: every
/// session; the match ignores ASCII case).
pub fn source_visible(filter: Option<&str>, aumid: &str) -> bool {
    filter.is_none_or(|f| aumid.to_ascii_lowercase().contains(&f.to_ascii_lowercase()))
}

/// Which session to follow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    /// The system's current session.
    Current,
    /// This entry of the session list.
    Listed(usize),
}

/// The system's current session when the filter lets it through, else the first listed
/// session that it lets through. Without a filter this is always the current session (the
/// product behaviour).
pub fn pick_session(
    filter: Option<&str>,
    current: Option<&str>,
    listed: &[String],
) -> Option<Pick> {
    match current {
        Some(id) if source_visible(filter, id) => return Some(Pick::Current),
        None if filter.is_none() => return None,
        _ => {}
    }
    filter?;
    listed
        .iter()
        .position(|id| source_visible(filter, id))
        .map(Pick::Listed)
}

fn app_id(s: &Session) -> String {
    s.SourceAppUserModelId()
        .map(|h| h.to_string_lossy())
        .unwrap_or_default()
}

impl Backend {
    pub fn new(filter: Option<String>) -> Self {
        Self {
            filter,
            ..Self::default()
        }
    }

    /// The session to follow, through the `--media-source` filter.
    fn visible_session(&self, m: &Manager) -> Option<Session> {
        let current = m.GetCurrentSession().ok();
        if self.filter.is_none() {
            return current;
        }
        let current_id = current.as_ref().map(app_id);
        let list: Vec<Session> = m
            .GetSessions()
            .map(|l| l.into_iter().take(MAX_LISTED).collect())
            .unwrap_or_default();
        let ids: Vec<String> = list.iter().map(app_id).collect();
        match pick_session(self.filter.as_deref(), current_id.as_deref(), &ids)? {
            Pick::Current => current,
            Pick::Listed(i) => list.into_iter().nth(i),
        }
    }

    pub fn handle(&mut self, job: Job, data_dir: Option<&Path>) {
        let r = match job {
            Job::Start => self.start(),
            Job::Refresh(Signal::Sessions) => self.refresh_session(),
            Job::Refresh(_) => self.snapshot(),
            Job::Command(c) => self.command(c),
            Job::Lyrics(q) => {
                lyrics(&q, data_dir);
                Ok(())
            }
            Job::Stop => {
                self.session = None;
                self.manager = None;
                self.track = None;
                Ok(())
            }
        };
        match r {
            // A WinRT getter returned null (the session is going away mid-call): nothing to show,
            // the next signal brings the new state.
            Err(e) if e.code().is_ok() => {}
            Err(e) => log!("media: backend call failed {:?}", e.code()),
            Ok(()) => {}
        }
    }

    fn start(&mut self) -> Result<()> {
        if self.manager.is_some() {
            return Ok(());
        }
        let manager = Manager::RequestAsync()?.join()?;
        let sessions =
            manager.SessionsChanged(&TypedEventHandler::new(|_, _| signal(Signal::Sessions)))?;
        let current = manager
            .CurrentSessionChanged(&TypedEventHandler::new(|_, _| signal(Signal::Sessions)))?;
        self.manager = Some(ManagerSub {
            manager,
            tokens: [sessions, current],
        });
        log!("media: session manager ready");
        self.refresh_session()
    }

    fn refresh_session(&mut self) -> Result<()> {
        let Some(m) = &self.manager else {
            return Ok(());
        };
        let current = self.visible_session(&m.manager);
        let same = match (&current, &self.session) {
            (Some(a), Some(b)) => *a == b.session,
            (None, None) => true,
            _ => false,
        };
        if !same {
            self.session = None;
            self.track = None;
            if let Some(s) = current {
                // The badge belongs to the session, not the track: decoded once per session.
                let id = app_id(&s);
                self.session = Some(SessionSub::new(s)?);
                let px = artwork::badge_px();
                let pixels = match &self.badge {
                    Some((last_id, last_px, pixels)) if *last_id == id && *last_px == px => {
                        pixels.clone()
                    }
                    _ => {
                        let pixels = appicon::source_icon_isolated(&id, px);
                        log!("media: badge resolved={}", pixels.is_some());
                        self.badge = Some((id, px, pixels.clone()));
                        pixels
                    }
                };
                post(MediaEvent::Badge(
                    pixels.map(|pixels| Box::new(Badge { pixels, px })),
                ));
                if let Some((id, _, _)) = &self.badge {
                    post(MediaEvent::Source(id.clone()));
                }
            }
        }
        self.snapshot()
    }

    fn snapshot(&mut self) -> Result<()> {
        let Some(sub) = &self.session else {
            post(MediaEvent::NoSession);
            return Ok(());
        };
        let s = &sub.session;
        let props = s.TryGetMediaPropertiesAsync()?.join()?;
        let text = |r: Result<HSTRING>| -> String {
            r.map(|h| h.to_string_lossy().chars().take(super::TEXT_CAP).collect())
                .unwrap_or_default()
        };
        let track = Track {
            title: text(props.Title()),
            artist: text(props.Artist()),
            album: text(props.AlbumTitle()),
        };
        let info = s.GetPlaybackInfo()?;
        let status = match info.PlaybackStatus()? {
            PlaybackStatus::Playing => Status::Playing,
            PlaybackStatus::Paused => Status::Paused,
            _ => Status::Stopped,
        };
        let rate = info.PlaybackRate().and_then(|r| r.Value()).unwrap_or(1.0);
        let t = s.GetTimelineProperties()?;
        let timeline = Timeline {
            start: t.StartTime()?.Duration,
            end: t.EndTime()?.Duration,
            position: t.Position()?.Duration,
            updated: t.LastUpdatedTime()?.UniversalTime,
            rate,
        };
        let new_track = self.track.as_ref() != Some(&track);
        post(MediaEvent::Snapshot(Box::new(Snapshot {
            track: track.clone(),
            status,
            timeline,
            new_track,
        })));
        if new_track || self.art_retries > 0 {
            if new_track {
                self.track = Some(track);
                self.art_retries = ART_ATTEMPTS;
            }
            self.art_retries -= 1;
            let art = match artwork(&props) {
                Ok(a) => a,
                Err(e) => {
                    log!("media: artwork decode failed {:?}", e.code());
                    None
                }
            };
            if art.is_some() {
                self.art_retries = 0;
            }
            // A retry that still finds nothing changes nothing on screen.
            if new_track || art.is_some() {
                post(MediaEvent::Artwork(art.map(Box::new)));
            }
        }
        Ok(())
    }

    /// Through the current session; a refused transport command (browser players often answer
    /// false for skip) or no session at all falls back to the media key (`key_fallback`).
    fn command(&self, c: Command) -> Result<()> {
        let ok = match &self.session {
            None => None,
            Some(sub) => {
                let s = &sub.session;
                let r = match c {
                    Command::PlayPause => s.TryTogglePlayPauseAsync().and_then(|o| o.join()),
                    Command::Next => s.TrySkipNextAsync().and_then(|o| o.join()),
                    Command::Previous => s.TrySkipPreviousAsync().and_then(|o| o.join()),
                    Command::Seek(t) => s.TryChangePlaybackPositionAsync(t).and_then(|o| o.join()),
                };
                match r {
                    Ok(ok) => Some(ok),
                    Err(e) => {
                        log!("media: command {} failed {:?}", c.name(), e.code());
                        Some(false)
                    }
                }
            }
        };
        match ok {
            Some(ok) => log!("media: command {} -> {ok}", c.name()),
            None => log!("media: command {} -> no session", c.name()),
        }
        if let Some(k) = super::key_fallback(c, ok) {
            let sent = crate::platform::input::media_key(k);
            log!("media: key fallback {} sent={sent}", k.name());
        }
        Ok(())
    }
}

/// Reads the thumbnail and decodes it to 96 px plus the album colour.
fn artwork(props: &Properties) -> Result<Option<Art>> {
    let Ok(reference) = props.Thumbnail() else {
        return Ok(None);
    };
    let stream = reference.OpenReadAsync()?.join()?;
    let size = stream.Size()? as usize;
    if size == 0 || size > wic::MAX_ENCODED {
        return Ok(None);
    }
    let buffer = Buffer::Create(size as u32)?;
    let filled = stream
        .ReadAsync(&buffer, size as u32, InputStreamOptions::None)?
        .join()?;
    let mut bytes = vec![0u8; filled.Length()? as usize];
    DataReader::FromBuffer(&filled)?.ReadBytes(&mut bytes)?;
    let pixels = wic::decode_square(&bytes, ART_PX)?;
    let accent = colour::dominant(&colour::downsample3(&pixels, ART_PX as usize));
    Ok(Some(Art { pixels, accent }))
}

/// First line of a cached plain-lyrics file, so the cache tells plain from synced.
const PLAIN_MARK: &str = "[pilox:plain]\n";

/// Lyrics found for a track: LRC text with time tags, or plain text.
#[derive(Debug, PartialEq, Eq)]
pub enum Found {
    Synced(String),
    Plain(String),
}

impl Found {
    fn parse(&self) -> lrc::Lyrics {
        match self {
            Found::Synced(t) => lrc::Lyrics {
                lines: lrc::parse(t),
                synced: true,
            },
            Found::Plain(t) => lrc::Lyrics {
                lines: lrc::parse_plain(t),
                synced: false,
            },
        }
    }

    /// The cache file's text.
    fn cached(&self) -> String {
        match self {
            Found::Synced(t) => t.clone(),
            Found::Plain(t) => format!("{PLAIN_MARK}{t}"),
        }
    }

    fn from_cache(text: String) -> Found {
        match text.strip_prefix(PLAIN_MARK) {
            Some(t) => Found::Plain(t.to_owned()),
            None => Found::Synced(text),
        }
    }
}

/// Cached or fetched lyrics for a track; posts the parsed lines (or None). The query is never
/// logged (docs/RULES.md §7).
fn lyrics(q: &LyricsQuery, data_dir: Option<&Path>) {
    let dir = data_dir.map(|d| d.join("lyrics"));
    let file = dir.as_ref().map(|d| d.join(cache_name(q)));
    if let Some(Ok(text)) = file.as_ref().map(std::fs::read_to_string) {
        post(MediaEvent::Lyrics(
            q.gen,
            Some(Found::from_cache(text).parse()),
        ));
        return;
    }
    let lines = match fetch(q) {
        Ok(Some(found)) => {
            if let (Some(d), Some(f)) = (&dir, &file) {
                if let Err(e) = store(d, f, &found.cached()) {
                    log!("lyrics: cache write failed: {}", e.kind());
                }
            }
            Some(found.parse())
        }
        Ok(None) => {
            log!("lyrics: no match");
            None
        }
        Err(e) => {
            log!("lyrics: client failed {:?}", e.code());
            None
        }
    };
    post(MediaEvent::Lyrics(q.gen, lines));
}

/// LRCLIB lookups (ARCHITECTURE §9.1, §9.16 egress point), at most four per track (`stages`).
/// Only reached when the user enabled lyrics.
fn fetch(q: &LyricsQuery) -> Result<Option<Found>> {
    if q.title.is_empty() {
        return Ok(None);
    }
    let client = HttpClient::new()?;
    // LRCLIB asks clients to identify themselves; the version only, nothing about the user.
    let ua = HSTRING::from(concat!("Pilox/", env!("CARGO_PKG_VERSION")));
    if let Err(e) = client
        .DefaultRequestHeaders()
        .and_then(|h| h.UserAgent())
        .and_then(|u| u.TryParseAdd(&ua))
        .and_then(|ok| if ok { Ok(()) } else { Err(E_INVALIDARG.into()) })
    {
        log!("lyrics: user agent not set {:?}", e.code());
    }
    let found = fetch_with(&client, q);
    let _ = client.Close();
    Ok(found)
}

/// Runs the stages until one yields a synced match that passes `query::score`. A miss, an
/// error or a plain-only answer moves on; the best plain match seen is the fallback.
fn fetch_with(client: &HttpClient, q: &LyricsQuery) -> Option<Found> {
    let mut plain: Option<(f32, String)> = None;
    for (name, url) in stages(q) {
        let Some(body) = step(client, name, &url) else {
            continue;
        };
        let picks = pick_from_search(&body, q);
        if let Some(text) = picks.synced {
            return Some(Found::Synced(text));
        }
        if let Some(p) = picks.plain {
            if plain.as_ref().is_none_or(|b| p.0 > b.0) {
                plain = Some(p);
            }
        }
    }
    plain.map(|(_, text)| Found::Plain(text))
}

/// The lookups in order, each with its step name for the log: the exact `/api/get` (artist and
/// duration known), a field search and a free-text search by title and artist, then a
/// title-only search for label uploads whose credits name no artist LRCLIB knows. The SMTC
/// album is never sent: browsers report none or the channel's.
pub fn stages(q: &LyricsQuery) -> Vec<(&'static str, String)> {
    const API: &str = "https://lrclib.net/api";
    let (title, artist) = (percent(&q.title), percent(&q.artist));
    let mut out = Vec::with_capacity(4);
    if !q.artist.is_empty() {
        if q.duration_s > 0 {
            out.push((
                "get",
                format!(
                    "{API}/get?track_name={title}&artist_name={artist}&duration={}",
                    q.duration_s
                ),
            ));
        }
        out.push((
            "search",
            format!("{API}/search?track_name={title}&artist_name={artist}"),
        ));
        let text = percent(&format!("{} {}", q.title, q.artist));
        out.push(("search?q", format!("{API}/search?q={text}")));
    }
    out.push(("search title", format!("{API}/search?track_name={title}")));
    out
}

/// Outcome of one GET.
#[derive(Debug, PartialEq, Eq)]
pub enum Got {
    Body(String),
    /// Non-success HTTP status (LRCLIB answers 404 for "no such track").
    Status(i32),
    /// Body over MAX_LYRICS_BYTES.
    TooLarge,
}

/// One lookup step: its own errors and misses fall through to the next step. Failures log the
/// step name and the status or HRESULT only, never the URL (it carries the query).
fn step(client: &HttpClient, name: &str, url: &str) -> Option<String> {
    match get(client, url) {
        Ok(Got::Body(b)) => Some(b),
        Ok(Got::Status(code)) => {
            log!("lyrics: {name} http {code}");
            None
        }
        Ok(Got::TooLarge) => {
            log!("lyrics: {name} body too large");
            None
        }
        Err(e) => {
            log!("lyrics: {name} failed {:?}", e.code());
            None
        }
    }
}

fn get(client: &HttpClient, url: &str) -> Result<Got> {
    let resp = client
        .GetAsync(&Uri::CreateUri(&HSTRING::from(url))?)?
        .join()?;
    if !resp.IsSuccessStatusCode()? {
        let code = resp.StatusCode().map_or(0, |c| c.0);
        let _ = resp.Close();
        return Ok(Got::Status(code));
    }
    let body = resp.Content()?.ReadAsStringAsync()?.join()?;
    let _ = resp.Close();
    let body = body.to_string_lossy();
    Ok(if body.len() <= MAX_LYRICS_BYTES {
        Got::Body(body)
    } else {
        Got::TooLarge
    })
}

/// Synced lyrics of one LRCLIB item, else its plain lyrics.
fn found_in(v: &serde_json::Value) -> Option<Found> {
    let field = |k: &str| {
        v.get(k)
            .and_then(|x| x.as_str())
            .filter(|t| !t.trim().is_empty())
            .map(str::to_owned)
    };
    field("syncedLyrics")
        .map(Found::Synced)
        .or_else(|| field("plainLyrics").map(Found::Plain))
}

/// The best synced and the best plain item of one response.
#[derive(Debug, Default, PartialEq)]
pub struct Picks {
    pub synced: Option<String>,
    /// With its score, so plain results of several stages can be compared.
    pub plain: Option<(f32, String)>,
}

/// Scores every item of an `/api/search` array (or the one `/api/get` object) against the
/// query (`query::best`); nothing is trusted unscored.
pub fn pick_from_search(json: &str, q: &LyricsQuery) -> Picks {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else {
        return Picks::default();
    };
    let items = match v {
        serde_json::Value::Array(a) => a,
        o @ serde_json::Value::Object(_) => vec![o],
        _ => return Picks::default(),
    };
    let text =
        |x: &serde_json::Value, k: &str| x.get(k).and_then(|s| s.as_str()).unwrap_or("").to_owned();
    let mut found: Vec<Option<Found>> = items.iter().map(found_in).collect();
    let cands: Vec<query::Candidate> = items
        .iter()
        .zip(&found)
        .map(|(x, f)| query::Candidate {
            title: text(x, "trackName"),
            artist: text(x, "artistName"),
            duration: x.get("duration").and_then(|d| d.as_f64()).unwrap_or(0.0) as f32,
            synced: matches!(f, Some(Found::Synced(_))),
            has_lyrics: f.is_some(),
        })
        .collect();
    let mut take = |synced: bool| {
        query::best(&cands, &q.title, &q.artists, q.duration_s, synced)
            .and_then(|(i, s)| found[i].take().map(|f| (s, f)))
    };
    let synced = match take(true) {
        Some((_, Found::Synced(t))) => Some(t),
        _ => None,
    };
    let plain = match take(false) {
        Some((s, Found::Plain(t))) => Some((s, t)),
        _ => None,
    };
    Picks { synced, plain }
}

/// Percent-encodes everything but RFC 3986 unreserved characters.
pub fn percent(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Cache file name: FNV-1a of the query, so no track text appears in file names.
pub fn cache_name(q: &LyricsQuery) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for part in [q.artist.as_str(), "\u{1f}", q.title.as_str()] {
        for b in part.bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    }
    format!("{h:016x}-{}.lrc", q.duration_s)
}

/// Writes a cache file, then deletes the oldest files beyond the cap.
fn store(dir: &Path, file: &Path, text: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::write(file, text)?;
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().is_some_and(|x| x == "lrc"))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    if files.len() > LYRICS_CACHE_FILES {
        files.sort();
        let excess = files.len() - LYRICS_CACHE_FILES;
        for (_, p) in files.into_iter().take(excess) {
            let _ = std::fs::remove_file(p);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_source_filter() {
        assert!(source_visible(None, "Chrome"));
        assert!(source_visible(Some("powershell.exe"), "PowerShell.exe"));
        assert!(!source_visible(Some("powershell.exe"), "Chrome"));
        assert!(!source_visible(Some("pilox-no-media"), "powershell.exe"));
        let ids = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let list = ids(&["Chrome", "powershell.exe"]);
        // The product follows the system's current session, whatever it is.
        assert_eq!(
            pick_session(None, Some("Chrome"), &list),
            Some(Pick::Current)
        );
        assert_eq!(pick_session(None, None, &list), None);
        // With a filter, a foreign current session is skipped for a matching listed one.
        let f = Some("powershell.exe");
        assert_eq!(
            pick_session(f, Some("Chrome"), &list),
            Some(Pick::Listed(1))
        );
        assert_eq!(pick_session(f, None, &list), Some(Pick::Listed(1)));
        assert_eq!(
            pick_session(f, Some("powershell.exe"), &list),
            Some(Pick::Current)
        );
        assert_eq!(pick_session(Some("nothing"), Some("Chrome"), &list), None);
        assert_eq!(pick_session(f, Some("Chrome"), &ids(&["Chrome"])), None);
    }

    #[test]
    fn percent_encoding_keeps_unreserved_only() {
        assert_eq!(percent("AC/DC & Co"), "AC%2FDC%20%26%20Co");
        assert_eq!(percent("a-b_c.d~"), "a-b_c.d~");
        assert_eq!(percent("é"), "%C3%A9");
    }

    fn item(json: &str) -> Option<Found> {
        found_in(&serde_json::from_str(json).ok()?)
    }

    #[test]
    fn lrclib_items_prefer_synced_then_plain() {
        assert_eq!(
            item(r#"{"id":1,"syncedLyrics":"[00:01.00]hi","plainLyrics":"hi"}"#),
            Some(Found::Synced("[00:01.00]hi".to_owned()))
        );
        assert_eq!(
            item(r#"{"syncedLyrics":null,"plainLyrics":"hi\nthere"}"#),
            Some(Found::Plain("hi\nthere".to_owned()))
        );
        assert_eq!(item(r#"{"syncedLyrics":"","plainLyrics":null}"#), None);
        assert_eq!(item("not json"), None);
    }

    fn query(artists: &[&str], title: &str, duration_s: u32) -> LyricsQuery {
        LyricsQuery {
            gen: 0,
            artist: artists.first().map_or(String::new(), |a| a.to_string()),
            artists: artists.iter().map(|a| a.to_string()).collect(),
            title: title.into(),
            duration_s,
        }
    }

    #[test]
    fn search_results_pick_the_best_match() {
        let q = query(&["Imagine Dragons"], "Believer", 204);
        let json = r#"[
            {"trackName":"Believer (Live)","artistName":"Imagine Dragons","duration":230,
             "syncedLyrics":"[00:01.00]live","plainLyrics":"live"},
            {"trackName":"Believer","artistName":"Imagine Dragons","duration":204,
             "syncedLyrics":null,"plainLyrics":"plain"},
            {"trackName":"Believer","artistName":"Imagine Dragons","duration":204,
             "syncedLyrics":"[00:01.00]yes","plainLyrics":"yes"},
            {"trackName":"Believer","artistName":"Imagine Dragons","instrumental":true,
             "syncedLyrics":null,"plainLyrics":null}
        ]"#;
        let p = pick_from_search(json, &q);
        assert_eq!(p.synced.as_deref(), Some("[00:01.00]yes"));
        assert_eq!(p.plain.map(|x| x.1).as_deref(), Some("plain"));
        assert_eq!(pick_from_search("[]", &q), Picks::default());
        assert_eq!(pick_from_search("not json", &q), Picks::default());
    }

    #[test]
    fn plain_first_result_does_not_hide_a_synced_one() {
        let q = query(&["Pritam", "Arijit Singh"], "Kesariya", 268);
        let json = r#"[
            {"trackName":"Kesariya","artistName":"Arijit Singh","duration":268,
             "syncedLyrics":null,"plainLyrics":"plain"},
            {"trackName":"Kesariya Rap","artistName":"Someone","duration":180,
             "syncedLyrics":"[00:01.00]no","plainLyrics":"no"},
            {"trackName":"Kesariya (Slowed)","artistName":"Arijit Singh","duration":300,
             "syncedLyrics":"[00:01.00]slow","plainLyrics":"slow"},
            {"trackName":"Kesariya (From \"Brahmāstra\")","artistName":"Pritam, Arijit Singh",
             "duration":268,"syncedLyrics":"[00:01.00]yes","plainLyrics":"yes"}
        ]"#;
        assert_eq!(
            pick_from_search(json, &q).synced.as_deref(),
            Some("[00:01.00]yes")
        );
    }

    #[test]
    fn get_responses_are_scored_too() {
        let q = query(&["Imagine Dragons"], "Believer", 204);
        let ok = r#"{"trackName":"Believer","artistName":"Imagine Dragons","duration":204,
            "syncedLyrics":"[00:01.00]yes","plainLyrics":"yes"}"#;
        assert_eq!(
            pick_from_search(ok, &q).synced.as_deref(),
            Some("[00:01.00]yes")
        );
        let wrong = r#"{"trackName":"Believer","artistName":"Imagine Dragons","duration":120,
            "syncedLyrics":"[00:01.00]no","plainLyrics":"no"}"#;
        assert_eq!(pick_from_search(wrong, &q), Picks::default());
    }

    #[test]
    fn stages_skip_what_the_query_lacks() {
        let names = |q: &LyricsQuery| stages(q).into_iter().map(|s| s.0).collect::<Vec<_>>();
        assert_eq!(
            names(&query(&["A"], "Song", 200)),
            ["get", "search", "search?q", "search title"]
        );
        assert_eq!(
            names(&query(&["A"], "Song", 0)),
            ["search", "search?q", "search title"]
        );
        assert_eq!(names(&query(&[], "Song", 200)), ["search title"]);
        let get = &stages(&query(&["A B"], "Song", 200))[0].1;
        assert!(get.ends_with("/get?track_name=Song&artist_name=A%20B&duration=200"));
        assert!(!get.contains("album"));
    }

    /// Pilox's own cleanup and lookup chain against lrclib.net (network; run by hand with
    /// `cargo test -- --ignored live_lrclib --nocapture`).
    #[test]
    #[ignore]
    fn live_lrclib_matches() {
        let tracks = [
            (
                "Pritam, Arijit Singh, Amitabh Bhattacharya",
                "Kesariya (From \"Brahmāstra\")",
                268,
            ),
            (
                "T-Series",
                "Tum Hi Ho | Aashiqui 2 | Aditya Roy Kapur, Shraddha Kapoor | Arijit Singh",
                262,
            ),
            ("Imagine Dragons - Topic", "Believer", 204),
        ];
        let mut misses = Vec::new();
        for (artist, title, d) in tracks {
            let c = query::clean(artist, title);
            let q = LyricsQuery {
                gen: 0,
                artist: c.artist,
                artists: c.artists,
                title: c.title,
                duration_s: d,
            };
            let found = fetch(&q).expect("http client");
            match found {
                Some(f @ Found::Synced(_)) => {
                    println!("{}: synced, {} lines", q.title, f.parse().lines.len());
                }
                other => {
                    println!("{}: {:?}", q.title, other.map(|f| f.parse().lines.len()));
                    misses.push(q.title);
                }
            }
        }
        assert!(misses.is_empty(), "no synced lyrics for {misses:?}");
    }

    #[test]
    fn plain_lyrics_round_trip_through_the_cache() {
        let plain = Found::Plain("a\nb".to_owned());
        assert_eq!(Found::from_cache(plain.cached()), plain);
        let synced = Found::Synced("[00:01.00]x".to_owned());
        assert_eq!(Found::from_cache(synced.cached()), synced);
        assert!(!plain.parse().synced && synced.parse().synced);
    }

    #[test]
    fn cache_names_hide_the_track_and_differ_per_track() {
        let q = |t: &str| LyricsQuery {
            gen: 0,
            artist: "A".into(),
            artists: vec!["A".into()],
            title: t.into(),
            duration_s: 200,
        };
        let a = cache_name(&q("Song"));
        assert!(!a.contains("Song") && a.ends_with("-200.lrc"));
        assert_ne!(a, cache_name(&q("Other")));
        assert_eq!(a, cache_name(&q("Song")));
    }

    #[test]
    fn cache_is_capped() {
        let dir = std::env::temp_dir().join(format!("pilox-lyrics-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for i in 0..(LYRICS_CACHE_FILES + 5) {
            store(&dir, &dir.join(format!("{i:04}.lrc")), "[00:01.00]x").expect("write");
        }
        let n = std::fs::read_dir(&dir).expect("dir").count();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(n, LYRICS_CACHE_FILES);
    }
}
