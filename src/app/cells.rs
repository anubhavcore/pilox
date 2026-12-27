//! Widget data: the untimed reminders (to-do items), the weather, the photo frame and the PC-stats
//! history, and the services that feed them. Each exists only while its widget is pinned (the
//! history only while the Widgets tab or the strip needs it), and updates from a one-shot timer
//! aligned to its next change or from an event, never from a repeating timer at idle.

use std::collections::VecDeque;

use windows::core::w;

use super::App;
use crate::event::{post_event, AppEvent};
use crate::log;
use crate::modules::widgets::cells::{self, Kind, Picture, Stats, WeatherNow};
use crate::modules::widgets::visualizer::{self, VizFrame, COLUMNS};
use crate::platform::filepick::{self, Filter};
use crate::platform::system::Battery;
use crate::platform::window;
use crate::render::bento::{AudioState, Face, PhotoFace};
use crate::render::widget_layer::CellId;
use crate::store::db::TodoRow;
use crate::store::settings::{Settings, MAX_PATH_CHARS};
use crate::worker::{Job, PhotoPick, TodoJob};

/// One-shot: the next weather request.
pub(super) const TIMER_WEATHER: usize = 15;
/// One-shot: the Photo card's next picture ("Change every").
pub(super) const TIMER_PHOTO: usize = 29;
/// Open-Meteo is asked every 30 minutes while the weather widget is pinned and weather is on.
const WEATHER_MS: u32 = 30 * 60 * 1000;
/// PC-stats samples kept for the sparklines (one a second): capped.
pub const HISTORY: usize = crate::render::widgets_view::SPARK_SLOTS;

pub(super) struct WidgetData {
    /// The first open to-do items (the Reminders card's untimed rows, at most
    /// `reminders::LIST_ROWS`) and how many are open.
    pub todos: Vec<TodoRow>,
    pub todo_total: usize,
    todos_loaded: bool,
    /// The last good answer: shown until a new one replaces it (a failed request keeps it).
    pub weather: Option<WeatherNow>,
    weather_timer: bool,
    /// Requests sent and not yet answered. T2 answers in order, so only the answer to the
    /// last one counts (an earlier one is for a place since changed).
    pub weather_asking: u8,
    /// The last answer was a failure (no network, a bad reply).
    pub weather_failed: bool,
    pub stats: Option<Stats>,
    /// Panel-only: the Widgets tab's sparklines (dropped on Trim). Capped at `HISTORY`.
    pub history: VecDeque<Stats>,
    /// The System Stats card's samples, bars and Peak state (fixed size). Fed only while the
    /// card can be seen; emptied when it cannot.
    pub stats_card: cells::StatsHistory,
    /// The bento demo holds the card's Stitch numbers: the sampler's do not reach it.
    pub stats_held: bool,
    /// Installed memory, GiB: read once, when the card first needs it.
    pub ram_gib: Option<f32>,
    /// The photo frame's decoded picture while it is pinned.
    pub photo: Option<Picture>,
    photo_requested: bool,
    /// T2 answered the request (with a picture or without one).
    photo_answered: bool,
    /// The photo is on a Warm-device surface.
    pub photo_live: bool,
    /// The Photo card's file dialog is open (one at a time).
    photo_picking: bool,
    /// The request out is a step (next, a new folder): its picture becomes the one saved.
    photo_follow: bool,
    /// The interval the slideshow's one-shot is armed for, minutes.
    photo_timer: Option<u32>,
}

impl WidgetData {
    pub fn new() -> Self {
        WidgetData {
            todos: Vec::new(),
            todo_total: 0,
            todos_loaded: false,
            weather: None,
            weather_timer: false,
            weather_asking: 0,
            weather_failed: false,
            stats: None,
            history: VecDeque::with_capacity(HISTORY),
            stats_card: cells::StatsHistory::default(),
            stats_held: false,
            ram_gib: None,
            photo: None,
            photo_requested: false,
            photo_answered: false,
            photo_live: false,
            photo_picking: false,
            photo_follow: false,
            photo_timer: None,
        }
    }

    /// Everything the widget tokens show right now.
    pub fn data<'a>(&'a self, battery: Option<Battery>, s: &Settings) -> cells::Data<'a> {
        cells::Data {
            battery: battery.map(Battery::level),
            stats: self.stats,
            weather: self.weather,
            weather_note: if !s.weather.enabled {
                "Weather off"
            } else if s.weather.place().is_none() {
                "Set a place"
            } else {
                ""
            },
        }
    }

    /// The bento demo's forecast and states go with it (the test settings keep weather off,
    /// so no request of the service's is in them).
    pub fn weather_demo_end(&mut self) {
        if !self.weather_timer {
            (self.weather, self.weather_asking, self.weather_failed) = (None, 0, false);
        }
    }

    /// AppEvent::Trim: the sparkline history is panel-only.
    pub fn trim(&mut self) {
        self.history = VecDeque::new();
    }

    pub fn push_sample(&mut self, s: Stats) {
        self.stats = Some(s);
        if self.history.len() == HISTORY {
            self.history.pop_front();
        }
        self.history.push_back(s);
    }
}

/// The Audio Visualizer's capture thread runs only while its card can be seen (pinned, no
/// fullscreen app over the widgets, no demo holding it), media is Playing and the speakers are
/// not muted, and not again after it stopped on its own until the playback status changes.
/// Pure.
pub(super) fn visualizer_wanted(seen: bool, playing: bool, muted: bool, failed: bool) -> bool {
    seen && playing && !muted && !failed
}

/// What the Audio Visualizer card shows: muted speakers first, then whether anything is
/// listened to, then whether it is quiet. Pure.
pub(super) fn audio_state(muted: bool, capturing: bool, silent: bool) -> AudioState {
    match (muted, capturing, silent) {
        (true, _, _) => AudioState::Muted,
        (false, false, _) => AudioState::Idle,
        (false, true, true) => AudioState::Silent,
        (false, true, false) => AudioState::Live,
    }
}

impl App {
    /// Re-arms the widget timer after a change that is not a timer tick.
    pub(super) fn sync_widget_timer(&mut self) {
        let t = super::widgets::local_time(&crate::platform::time::now());
        self.arm_widget_timer(&t);
    }

    /// A phrase from the reminder field that starts with "todo" (or the Reminders sheet's
    /// "No time" chip): a new untimed item.
    pub(super) fn add_todo(&mut self, text: &str) {
        self.worker.send(Job::Todo(TodoJob::Add(text.to_owned())));
        self.wdata.todos_loaded = true;
    }

    pub(super) fn on_todos(&mut self, rows: Vec<TodoRow>, total: usize) {
        let mut rows = rows;
        rows.truncate(crate::modules::reminders::LIST_ROWS);
        self.wdata.todo_total = total.max(rows.len());
        self.wdata.todos = rows;
        log!("todo: {} open shown", self.wdata.todos.len());
        self.bento_reminders_changed();
    }

    pub(super) fn on_weather(&mut self, w: Option<WeatherNow>) {
        let d = &mut self.wdata;
        d.weather_asking = d.weather_asking.saturating_sub(1);
        // A newer request is out, or weather went off since this one was sent.
        if d.weather_asking > 0 || !d.weather_timer {
            return;
        }
        match w {
            Some(w) => {
                log!("weather: updated");
                d.weather = Some(w);
                d.weather_failed = false;
            }
            None => d.weather_failed = true,
        }
        self.refresh_widget_texts();
    }

    pub(super) fn on_weather_timer(&mut self) {
        self.wdata.weather_timer = false;
        self.widget_services();
    }

    /// Asks Open-Meteo now and restarts the 30-minute wait (the Offline card's RETRY, a new
    /// place). Nothing is sent while weather is off or has no place: the card says so.
    pub(super) fn weather_ask_now(&mut self) {
        log!("weather: retry");
        if self.wdata.weather_timer {
            window::kill_timer(&self.proxy, TIMER_WEATHER);
            self.wdata.weather_timer = false;
        }
        self.wdata.weather_failed = false;
        self.widget_services();
        self.refresh_widget_texts();
    }

    /// A place typed in Settings: its name (may be empty) becomes the Weather card's title,
    /// the last place's forecast goes and the new one is asked for at once.
    pub(super) fn weather_new_place(&mut self, name: &str) {
        let at = match self
            .settings
            .widgets
            .iter()
            .position(|w| w.kind == Kind::Weather)
        {
            Some(i) => i,
            None => {
                // Named before the card is pinned: it keeps the name, unpinned.
                let mut w = cells::Widget::new(Kind::Weather);
                w.look.enabled = false;
                self.settings.widgets.push(w);
                self.settings.widgets.len() - 1
            }
        };
        let w = &mut self.settings.widgets[at];
        name.clone_into(&mut w.place);
        w.sanitise();
        self.wdata.weather = None;
        self.weather_ask_now();
    }

    /// The Settings place field's value: "New Delhi, 28.61, 77.21" (no name: the numbers).
    pub(super) fn weather_place_text(&self) -> String {
        let Some((a, o)) = self.settings.weather.place() else {
            return String::new();
        };
        let name = self
            .settings
            .widgets
            .iter()
            .find(|w| w.kind == Kind::Weather)
            .map_or("", |w| w.place.as_str());
        if name.is_empty() {
            format!("{a:.2}, {o:.2}")
        } else {
            format!("{name}, {a:.2}, {o:.2}")
        }
    }

    pub(super) fn on_photo(&mut self, picture: Option<Picture>) {
        if !self.pinned(Kind::Photo) || !self.wdata.photo_requested {
            return;
        }
        if std::mem::take(&mut self.wdata.photo_follow) {
            match &picture {
                // The slideshow's picture is the frame's from now on (saved).
                Some(p) => {
                    let path = p.path.to_string_lossy();
                    if path.chars().count() <= MAX_PATH_CHARS {
                        self.settings.photo = path.into_owned();
                        self.widget_save(true);
                    }
                    log!("photo: stepped");
                }
                // An empty folder, or a file that would not decode: the picture stays.
                None if self.wdata.photo.is_some() => {
                    self.wdata.photo_answered = true;
                    log!("photo: no other picture");
                    return;
                }
                None => {}
            }
        }
        self.wdata.photo = picture;
        self.wdata.photo_answered = true;
        // A later answer (a file picked while the last one was read) replaces what is shown.
        self.photo_detach();
        self.attach_photo();
        self.refresh_widget_texts();
        log!("photo: {:?}", self.photo_face());
    }

    /// `--demo --scenario bento`: T2's answer on a PC with no picture at all, without reading
    /// the owner's Pictures folder (an empty path would).
    pub(super) fn photo_demo_none(&mut self) {
        self.settings.photo.clear();
        self.wdata.photo = None;
        self.wdata.photo_answered = true;
        self.photo_detach();
        self.refresh_widget_texts();
        log!("photo: {:?}", self.photo_face());
    }

    /// What the Photo card shows now: nothing while the picture is read, the picture (with
    /// its date unless the badge is off), or the hint and CHOOSE PHOTO when there is none.
    pub(super) fn photo_face(&self) -> PhotoFace {
        match &self.wdata.photo {
            Some(p) => PhotoFace::Shown {
                date: p
                    .day
                    .filter(|_| self.settings.photo_badge)
                    .map(cells::photo_date),
            },
            None if !self.wdata.photo_answered => PhotoFace::Loading,
            // A file the owner picked that is gone or unreadable, or no picture at all.
            None => PhotoFace::Empty {
                unavailable: !self.settings.photo.is_empty(),
            },
        }
    }

    /// The Photo card's CHOOSE PHOTO (its pill or its menu): the Open dialog on its own
    /// thread; the file comes back as `AppEvent::PhotoPicked`.
    pub(super) fn photo_choose(&mut self) {
        if self.wdata.photo_picking {
            return;
        }
        let images = Filter {
            title: "Choose a photo",
            name: w!("Images"),
            spec: w!("*.jpg;*.jpeg;*.png;*.bmp;*.gif;*.tif;*.tiff;*.webp;*.heic;*.jxr"),
        };
        self.wdata.photo_picking = filepick::open(0, images, |p| {
            log!("photo: picker closed chosen={}", p.is_some());
            post_event(AppEvent::PhotoPicked(p));
        });
        log!("photo: picker open={}", self.wdata.photo_picking);
    }

    /// The Photo card's next picture: the one after it by name in its folder (a click on the
    /// card, its menu, "Change every"). One request at a time; the picture shown stays until
    /// the next is decoded.
    pub(super) fn photo_next(&mut self) {
        if self.pinned(Kind::Photo) && self.wdata.photo_answered {
            log!("photo: next");
            self.photo_ask(PhotoPick::Next);
        }
    }

    /// Asks T2 for picture `pick`, decoded to the frame's pixel size.
    fn photo_ask(&mut self, pick: PhotoPick) {
        self.wdata.photo_requested = true;
        self.wdata.photo_answered = false;
        self.wdata.photo_follow = pick != PhotoPick::Shown;
        let scale = self
            .settings
            .widgets
            .iter()
            .find(|w| w.kind == Kind::Photo)
            .map_or(1.0, |w| w.look.scale);
        let px = (cells::PHOTO_DIP * scale * self.widget_area.scale)
            .round()
            .clamp(32.0, 512.0) as u32;
        let path = (!self.settings.photo.is_empty())
            .then(|| std::path::PathBuf::from(&self.settings.photo));
        self.worker.send(Job::Photo { path, px, pick });
    }

    /// The Photo card's "Choose folder…" (its menu, Settings): the folder dialog on its own
    /// thread; the folder comes back as `AppEvent::PhotoFolder`.
    pub(super) fn photo_folder_choose(&mut self) {
        if self.wdata.photo_picking {
            return;
        }
        self.wdata.photo_picking = filepick::open_folder(0, "Choose a photo folder", |p| {
            log!("photo: folder picker closed chosen={}", p.is_some());
            post_event(AppEvent::PhotoFolder(p));
        });
        log!("photo: folder picker open={}", self.wdata.photo_picking);
    }

    /// The folder dialog closed: the folder's first picture by name is shown (and saved); the
    /// slideshow then steps through that folder.
    pub(super) fn on_photo_folder(&mut self, dir: Option<String>) {
        self.wdata.photo_picking = false;
        if let Some(dir) = dir.filter(|_| self.pinned(Kind::Photo)) {
            self.photo_ask(PhotoPick::FirstIn(std::path::PathBuf::from(dir)));
        }
    }

    /// Arms the slideshow's one-shot for the chosen interval while the card is pinned (left
    /// alone when already armed for it); none otherwise.
    pub(super) fn photo_timer_sync(&mut self) {
        let every = self.settings.photo_every_min;
        let want = (every > 0 && self.pinned(Kind::Photo)).then_some(every);
        if want == self.wdata.photo_timer {
            return;
        }
        match want {
            Some(min) => {
                window::set_timer(&self.proxy, TIMER_PHOTO, min * 60_000);
            }
            None => window::kill_timer(&self.proxy, TIMER_PHOTO),
        }
        self.wdata.photo_timer = want;
    }

    /// "Change every" choice `i` (index into `PHOTO_EVERY`; its menu, Settings, the demo):
    /// the one-shot starts over for the new interval. The caller saves.
    pub(super) fn set_photo_every(&mut self, i: usize) {
        let min = cells::PHOTO_EVERY[i.min(cells::PHOTO_EVERY.len() - 1)];
        self.settings.photo_every_min = min;
        log!("photo: every {min} min");
        self.photo_timer_sync();
    }

    /// The interval passed: the next picture, unless a fullscreen application covers the
    /// widgets (nobody would see it); then the next interval.
    pub(super) fn on_photo_timer(&mut self) {
        window::kill_timer(&self.proxy, TIMER_PHOTO);
        self.wdata.photo_timer = None;
        if !self.widgets_covered() {
            self.photo_next();
        }
        self.photo_timer_sync();
    }

    /// The dialog closed: a picked file becomes the frame's picture (saved), read at once.
    pub(super) fn on_photo_picked(&mut self, path: Option<String>) {
        self.wdata.photo_picking = false;
        let Some(path) = path else {
            return;
        };
        if path.chars().count() > MAX_PATH_CHARS {
            log!("photo: picked path too long");
            return;
        }
        self.settings.photo = path;
        self.widget_save(true);
        self.photo_reload();
    }

    /// Forgets the picture shown (its surface stays for the next one) and asks for it again.
    pub(super) fn photo_reload(&mut self) {
        self.wdata.photo = None;
        self.wdata.photo_requested = false;
        self.wdata.photo_answered = false;
        self.photo_detach();
        self.widget_services();
        self.refresh_widget_texts();
    }

    /// Empties the frame (the surface is kept for the next picture).
    fn photo_detach(&mut self) {
        if !self.wdata.photo_live {
            return;
        }
        self.wdata.photo_live = false;
        if let Some(layer) = self.widgets.as_mut() {
            if let Err(e) = layer.set_photo(CellId::Widget(Kind::Photo), None, false) {
                log!("photo: detach failed {:?}", e.code());
            }
        }
    }

    /// Puts the decoded photo on the Warm device (asking T2 for it first when needed).
    pub(super) fn attach_photo(&mut self) {
        if !self.pinned(Kind::Photo) || self.wdata.photo_live || self.widgets.is_none() {
            return;
        }
        let animate = self.motion_on();
        let Some(Picture { px, pixels, .. }) = self.wdata.photo.as_ref() else {
            return;
        };
        let Some(art) = self.artwork.as_mut() else {
            self.request_device();
            return;
        };
        match art.upload_photo(*px, pixels) {
            Ok(sf) => {
                let sf = sf.clone();
                if let Some(layer) = self.widgets.as_mut() {
                    if let Err(e) = layer.set_photo(CellId::Widget(Kind::Photo), Some(&sf), animate)
                    {
                        log!("photo: attach failed {:?}", e.code());
                    }
                }
                self.wdata.photo_live = true;
                log!("photo: shown ({px} px)");
            }
            Err(e) => log!("photo: upload failed {:?}", e.code()),
        }
    }

    /// Starts, keeps or stops each widget service for what is pinned now.
    pub(super) fn widget_services(&mut self) {
        // Untimed items: loaded once while Reminders is pinned; forgotten when unpinned.
        if self.pinned(Kind::Reminders) {
            if !self.wdata.todos_loaded {
                self.wdata.todos_loaded = true;
                self.worker.send(Job::Todo(TodoJob::Load));
            }
        } else if self.wdata.todos_loaded {
            self.wdata.todos_loaded = false;
            self.wdata.todos = Vec::new();
            self.wdata.todo_total = 0;
        }
        // Weather: one request now and a one-shot timer for the next, only while pinned with
        // weather on and a place set. No request, no socket otherwise.
        let place = self.settings.weather.place();
        match (self.pinned(Kind::Weather), place) {
            (true, Some((lat, lon))) => {
                if !self.wdata.weather_timer {
                    self.wdata.weather_timer = true;
                    window::set_timer(&self.proxy, TIMER_WEATHER, WEATHER_MS);
                    self.wdata.weather_asking = self.wdata.weather_asking.saturating_add(1);
                    self.worker.send(Job::Weather { lat, lon });
                }
            }
            // Unpinned, off or no place: the forecast goes with the service (every change of
            // those comes through here while the timer is armed).
            _ => {
                if self.wdata.weather_timer {
                    window::kill_timer(&self.proxy, TIMER_WEATHER);
                    self.wdata.weather_timer = false;
                    self.wdata.weather = None;
                    self.wdata.weather_failed = false;
                }
            }
        }
        // Photo: decoded to the frame's pixel size while pinned; released when unpinned.
        self.photo_timer_sync();
        if self.pinned(Kind::Photo) {
            if self.wdata.photo.is_none() && !self.wdata.photo_requested {
                self.photo_ask(PhotoPick::Shown);
            }
        } else if self.wdata.photo.is_some() || self.wdata.photo_requested {
            self.wdata.photo = None;
            self.wdata.photo_requested = false;
            self.wdata.photo_answered = false;
            if self.wdata.photo_live {
                self.wdata.photo_live = false;
                if let Some(art) = self.artwork.as_mut() {
                    art.clear_photo();
                }
                log!("photo: released");
                self.release_if_unused();
            }
        }
        self.update_sampler();
        self.update_visualizer();
    }

    /// Starts or stops (and joins) the Audio Visualizer's capture thread for what is seen,
    /// playing and muted now, then shows the card's state (that card alone).
    pub(super) fn update_visualizer(&mut self) {
        let seen = self.widgets.is_some()
            && self.pinned(Kind::Visualizer)
            && !self.widgets_covered()
            && self.viz_demo.is_none();
        let want = visualizer_wanted(
            seen,
            self.modules.media.playing(),
            self.speakers_muted(),
            self.viz_failed,
        );
        if want != self.viz.is_some() {
            if want {
                self.viz_gen = self.viz_gen.wrapping_add(1);
                match visualizer::Capture::start(self.viz_gen) {
                    Ok(c) => {
                        self.viz = Some(c);
                        self.viz_silent = false;
                        log!("visualizer: on");
                    }
                    Err(e) => {
                        log!("visualizer: thread failed {:?}", e.code());
                        self.viz_failed = true;
                    }
                }
            } else {
                // Returns within one 33 ms wait; the loopback stream is stopped and released
                // on the thread, which is joined here.
                self.viz = None;
                log!("visualizer: off");
            }
        }
        self.show_audio_card();
    }

    fn speakers_muted(&self) -> bool {
        self.volume.is_some_and(|v| v.muted)
    }

    /// The Audio Visualizer card's state now (the demo's while it holds the card).
    pub(super) fn audio_card_state(&self) -> AudioState {
        match self.viz_demo {
            Some((s, _)) => s,
            None => audio_state(self.speakers_muted(), self.viz.is_some(), self.viz_silent),
        }
    }

    /// Writes the card's state to the Audio Visualizer card alone (no other cell is touched;
    /// an unchanged state writes nothing): at rest its waveform stops every animation.
    pub(super) fn show_audio_card(&mut self) {
        let face = Face::Audio(self.audio_card_state());
        if let Some(layer) = self.widgets.as_mut() {
            let id = CellId::Widget(Kind::Visualizer);
            if let Err(e) = layer.set_face(&self.shaper, id, &face) {
                log!("visualizer: card update failed {:?}", e.code());
            }
        }
    }

    /// Writes column levels to the card's waveform alone (ignored unless it is live).
    fn show_audio_levels(&mut self, levels: &[u8; COLUMNS]) {
        if let Some(layer) = self.widgets.as_mut() {
            // No log here: this runs per frame; a failing write shows on the next state.
            let _ = layer.set_audio_levels(levels);
        }
    }

    /// The capture thread's frame (about 30 a second while sound plays), its silence or its
    /// own stop.
    pub(super) fn on_viz(&mut self, gen: u32, frame: VizFrame) {
        if gen != self.viz_gen || self.viz.is_none() {
            return;
        }
        match frame {
            VizFrame::Levels(l) => {
                if self.viz_silent {
                    self.viz_silent = false;
                    log!("visualizer: sound");
                    self.show_audio_card();
                }
                self.show_audio_levels(&l);
            }
            VizFrame::Silent => {
                self.viz_silent = true;
                log!("visualizer: silent");
                self.show_audio_card();
            }
            VizFrame::Stopped => {
                self.viz = None;
                self.viz_failed = true;
                log!("visualizer: capture stopped on its own");
                self.show_audio_card();
            }
        }
    }

    /// The card's speaker button: the system's mute flips at once on the card (the volume
    /// callback confirms it), and the capture follows. A demo holding the card flips it in
    /// memory only, never the PC's speakers.
    pub(super) fn audio_mute_click(&mut self) {
        if let Some((s, levels)) = self.viz_demo {
            let next = if s == AudioState::Muted {
                AudioState::Live
            } else {
                AudioState::Muted
            };
            self.viz_demo = Some((next, levels));
            log!("visualizer: mute={} (demo)", next == AudioState::Muted);
            self.show_audio_card();
            self.show_audio_levels(&levels);
            return;
        }
        let Some(mut v) = self.volume else {
            log!("visualizer: mute: no speakers");
            return;
        };
        v.muted = !v.muted;
        self.worker.send(Job::SetMute(v.muted));
        log!("visualizer: mute={}", v.muted);
        self.on_volume(Some(v));
        self.update_visualizer();
    }

    /// The demo holds the card in `state` with `levels` (None: hands it back to the capture).
    pub(super) fn demo_audio(&mut self, held: Option<(AudioState, [u8; COLUMNS])>) {
        self.viz_demo = held;
        self.update_visualizer();
        if let Some((s, levels)) = held {
            self.show_audio_levels(&levels);
            log!("visualizer: demo {s:?}");
        }
    }

    /// The playback status changed: a capture that stopped on its own may start again.
    pub(super) fn visualizer_status_changed(&mut self) {
        self.viz_failed = false;
        self.update_visualizer();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visualizer_captures_only_while_seen_playing_and_unmuted() {
        assert!(visualizer_wanted(true, true, false, false));
        assert!(
            !visualizer_wanted(false, true, false, false),
            "unpinned, covered or held by the demo"
        );
        assert!(
            !visualizer_wanted(true, false, false, false),
            "paused or stopped"
        );
        assert!(!visualizer_wanted(true, true, true, false), "muted");
        assert!(
            !visualizer_wanted(true, true, false, true),
            "stopped on its own: no retry"
        );
    }

    #[test]
    fn the_card_state_puts_mute_first_then_listening_then_quiet() {
        assert_eq!(audio_state(false, true, false), AudioState::Live);
        assert_eq!(audio_state(false, true, true), AudioState::Silent);
        assert_eq!(audio_state(false, false, false), AudioState::Idle);
        assert_eq!(audio_state(false, false, true), AudioState::Idle);
        for (c, q) in [(false, false), (true, false), (true, true)] {
            assert_eq!(audio_state(true, c, q), AudioState::Muted);
        }
        assert_eq!(AudioState::Live.label(), "LIVE AUDIO");
        assert_eq!(AudioState::Muted.label(), "MUTED");
        assert_eq!(AudioState::Silent.label(), "SILENT");
        assert_eq!(AudioState::Idle.label(), "IDLE");
    }
}
