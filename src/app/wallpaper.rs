//! App side of the wallpaper (ARCHITECTURE §9.17): the owner's choice, the picture handed to
//! Windows on T2, the video's thread and the reasons it rests.

use windows::core::w;

use crate::event::{post_event, AppEvent};
use crate::log;
use crate::modules::wallpaper::{kind_of, Kind, Rest, WallpaperEvent};
use crate::platform::filepick::{self, Filter};
use crate::platform::monitor;
use crate::platform::videowall::{VideoWall, NOT_SHOWN};
use crate::worker::{Job, P8Job};

use super::App;

#[derive(Default)]
pub(super) struct WallpaperState {
    video: Option<VideoWall>,
    /// The monitors it plays on.
    screens: Vec<[i32; 4]>,
    /// Counts videos, so a late answer of an old one is known.
    id: u32,
    rest: Rest,
    picking: bool,
    /// Why the file could not be shown (Settings says so).
    failed: Option<&'static str>,
}

impl App {
    fn wallpaper_dir(&self) -> Option<std::path::PathBuf> {
        self.opts
            .data_dir
            .clone()
            .or_else(crate::store::settings::data_dir)
    }

    /// At the late start: a video plays again. A picture is Windows' own by now.
    pub(super) fn wallpaper_start(&mut self) {
        self.wall.rest.on_battery = self.battery.is_some_and(|b| !b.ac);
        self.wallpaper_video();
    }

    /// Settings: the file dialog, on its own thread.
    pub(super) fn wallpaper_choose(&mut self) {
        if self.wall.picking {
            return;
        }
        let files = Filter {
            title: "Choose a wallpaper",
            name: w!("Pictures and videos"),
            spec: w!("*.jpg;*.jpeg;*.png;*.bmp;*.webp;*.heic;*.mp4;*.m4v;*.mov;*.mkv;*.webm;*.wmv"),
        };
        self.wall.picking = filepick::open(0, files, |p| {
            log!("wallpaper: picker closed chosen={}", p.is_some());
            post_event(AppEvent::Wallpaper(WallpaperEvent::Picked(
                p.unwrap_or_default(),
            )));
        });
    }

    /// The owner's choice; "" brings their own wallpaper back.
    pub(super) fn wallpaper_set(&mut self, file: String, persist: bool) {
        self.wall.failed = None;
        self.settings.wallpaper = file;
        let kind = kind_of(&self.settings.wallpaper);
        if let Some(dir) = self.wallpaper_dir() {
            // Under a video the owner's own picture comes back, for when it stops.
            let picture = (kind == Some(Kind::Picture)).then(|| self.settings.wallpaper.clone());
            self.worker
                .send(Job::P8(P8Job::WallpaperPicture(picture, dir)));
        }
        self.wallpaper_stop();
        self.wallpaper_video();
        if persist && self.opts.demo.is_none() {
            self.worker.send(Job::SaveSettings(self.settings.to_json()));
        }
        log!("wallpaper: {kind:?}");
        self.settings_refresh();
    }

    /// Starts the video when one is the wallpaper and none plays.
    fn wallpaper_video(&mut self) {
        if self.wall.video.is_some() || kind_of(&self.settings.wallpaper) != Some(Kind::Video) {
            return;
        }
        let w = &mut self.wall;
        w.id = w.id.wrapping_add(1);
        w.screens = monitor::all();
        let file = self.settings.wallpaper.clone();
        match VideoWall::start(w.id, file, w.rest.holds()) {
            Ok(v) => w.video = Some(v),
            Err(e) => {
                w.failed = Some(NOT_SHOWN);
                log!("wallpaper: video not started {:?}", e.code());
            }
        }
    }

    pub(super) fn wallpaper_stop(&mut self) {
        if let Some(t) = self.wall.video.take().and_then(VideoWall::stop) {
            self.worker.send(Job::Join(t));
        }
    }

    pub(super) fn on_wallpaper(&mut self, ev: WallpaperEvent) {
        match ev {
            WallpaperEvent::Picked(p) => {
                self.wall.picking = false;
                if !p.is_empty() {
                    self.wallpaper_set(p, true);
                }
            }
            WallpaperEvent::Failed(id, why) => {
                if self.wall.video.as_ref().is_some_and(|v| v.id == id) {
                    self.wallpaper_stop();
                    self.wall.failed = Some(why);
                    self.settings_refresh();
                }
            }
            WallpaperEvent::PictureSet(ok) => {
                if !ok {
                    self.wall.failed = Some(NOT_SHOWN);
                }
                self.settings_refresh();
            }
        }
    }

    /// Battery, lock or display changed.
    pub(super) fn wallpaper_rest(&mut self, change: impl FnOnce(&mut Rest)) {
        change(&mut self.wall.rest);
        if let Some(v) = &self.wall.video {
            v.hold(self.wall.rest.holds());
        }
    }

    /// Monitors came, went or changed size.
    pub(super) fn wallpaper_displays(&mut self) {
        if self.wall.video.is_some() && monitor::all() != self.wall.screens {
            self.wallpaper_stop();
            self.wallpaper_video();
        }
    }

    /// Settings: what the row says about the choice.
    pub(super) fn wallpaper_note(&self) -> String {
        let file = std::path::Path::new(&self.settings.wallpaper)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned());
        match (file, self.wall.failed) {
            (None, _) => "A picture or a video, on every monitor.".to_owned(),
            (Some(_), Some(why)) => why.to_owned(),
            (Some(n), None) => n,
        }
    }
}
