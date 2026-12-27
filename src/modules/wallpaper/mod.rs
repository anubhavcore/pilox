//! The wallpaper the owner picks in Pilox (ARCHITECTURE §9.17): a picture, handed to Windows
//! itself, or a video, played by `platform/videowall.rs`. This file holds the rules, all pure.

use serde_json::{json, Value};

#[derive(Debug)]
pub enum WallpaperEvent {
    /// The owner chose this file in the dialog ("": none).
    Picked(String),
    /// Video `id` cannot be played, and what Settings says about it.
    Failed(u32, &'static str),
    /// T2 handed the picture to Windows (or could not).
    PictureSet(bool),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Picture,
    Video,
}

pub const PICTURES: [&str; 6] = ["jpg", "jpeg", "png", "bmp", "webp", "heic"];
pub const VIDEOS: [&str; 6] = ["mp4", "m4v", "mov", "mkv", "webm", "wmv"];

/// What a file is, by its extension. Pure.
pub fn kind_of(path: &str) -> Option<Kind> {
    let ext = std::path::Path::new(path)
        .extension()?
        .to_string_lossy()
        .to_lowercase();
    if PICTURES.contains(&ext.as_str()) {
        Some(Kind::Picture)
    } else if VIDEOS.contains(&ext.as_str()) {
        Some(Kind::Video)
    } else {
        None
    }
}

/// The part of a video `[left, top, right, bottom]` (0..=1) that fills a screen without
/// stretching it: what does not fit is cut off evenly. Pure.
pub fn crop(video: (u32, u32), screen: (u32, u32)) -> [f32; 4] {
    let (vw, vh) = (video.0.max(1) as f32, video.1.max(1) as f32);
    let (sw, sh) = (screen.0.max(1) as f32, screen.1.max(1) as f32);
    let k = (sw / vw).max(sh / vh);
    let (w, h) = ((sw / k / vw).min(1.0), (sh / k / vh).min(1.0));
    let (x, y) = ((1.0 - w) * 0.5, (1.0 - h) * 0.5);
    [x, y, x + w, y + h]
}

/// Whether a window hides a monitor's wallpaper: a maximised one whose middle is on it, or one
/// that spans it. Pure.
pub fn covers(w: [i32; 4], maximised: bool, screen: [i32; 4]) -> bool {
    let (x, y) = ((w[0] + w[2]) / 2, (w[1] + w[3]) / 2);
    let on = x >= screen[0] && x < screen[2] && y >= screen[1] && y < screen[3];
    let spans = w[0] <= screen[0] && w[1] <= screen[1] && w[2] >= screen[2] && w[3] >= screen[3];
    (maximised && on) || spans
}

/// The owner's own wallpaper, kept while Pilox shows a picture instead.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Original {
    /// The one picture set for all monitors together ("": each has its own, below). Windows
    /// tells the two apart, and so does its Settings page.
    pub all: String,
    /// Each monitor's id and picture ("" for a plain colour).
    pub pictures: Vec<(String, String)>,
    /// DESKTOP_WALLPAPER_POSITION.
    pub position: i32,
    /// The picture Pilox shows instead: when Windows shows another, the owner chose it.
    pub ours: String,
}

pub fn original_json(o: &Original) -> String {
    let p: Vec<Value> = o
        .pictures
        .iter()
        .map(|(m, p)| json!({ "monitor": m, "picture": p }))
        .collect();
    json!({ "all": o.all, "pictures": p, "position": o.position, "ours": o.ours }).to_string()
}

pub fn parse_original(bytes: &[u8]) -> Option<Original> {
    let v: Value = serde_json::from_slice(bytes).ok()?;
    let text = |v: &Value, k: &str| Some(v.get(k)?.as_str()?.to_owned());
    Some(Original {
        all: text(&v, "all")?,
        pictures: v
            .get("pictures")?
            .as_array()?
            .iter()
            .take(16)
            .filter_map(|p| Some((text(p, "monitor")?, text(p, "picture")?)))
            .collect(),
        // Centre, tile, stretch, fit, fill, span.
        position: v
            .get("position")?
            .as_i64()
            .filter(|p| (0..=5).contains(p))? as i32,
        ours: text(&v, "ours")?,
    })
}

/// Why a video stands still although nothing covers it. Pure.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Rest {
    pub on_battery: bool,
    pub locked: bool,
    pub display_off: bool,
}

impl Rest {
    pub fn holds(self) -> bool {
        self.on_battery || self.locked || self.display_off
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_told_apart_by_their_extension() {
        assert_eq!(kind_of(r"C:\a b\Sea.JPG"), Some(Kind::Picture));
        assert_eq!(kind_of(r"C:\clips\loop.Mp4"), Some(Kind::Video));
        for no in ["", "C:\\x", "C:\\x.exe", "C:\\mp4"] {
            assert_eq!(kind_of(no), None, "{no}");
        }
    }

    #[test]
    fn a_video_fills_the_screen_and_keeps_its_shape() {
        assert_eq!(crop((1920, 1080), (1920, 1080)), [0.0, 0.0, 1.0, 1.0]);
        for (v, s) in [
            ((1920, 1080), (1920, 1200)),
            ((1080, 1920), (1920, 1080)),
            ((3840, 1600), (2560, 1440)),
        ] {
            let c = crop(v, s);
            let (w, h) = ((c[2] - c[0]) * v.0 as f32, (c[3] - c[1]) * v.1 as f32);
            assert!(
                (w / h - s.0 as f32 / s.1 as f32).abs() < 0.01,
                "{v:?} {s:?}"
            );
            assert!((c[0] - (1.0 - c[2])).abs() < 1e-5 && (c[1] - (1.0 - c[3])).abs() < 1e-5);
            assert!(c[0] == 0.0 || c[1] == 0.0, "only one side is cut");
        }
    }

    #[test]
    fn only_a_window_over_the_whole_monitor_covers_it() {
        let left = [0, 0, 1920, 1080];
        let right = [1920, 0, 3840, 1080];
        // Maximised beside a dock that keeps a strip.
        let max = [-8, -8, 1928, 984];
        assert!(covers(max, true, left) && !covers(max, true, right));
        assert!(!covers(max, false, left), "just large");
        assert!(covers(right, false, right), "full screen");
        assert!(!covers([100, 100, 900, 700], false, left));
    }

    #[test]
    fn the_original_round_trips_and_garbage_is_refused() {
        let o = Original {
            all: r"C:\me\both.png".into(),
            pictures: vec![
                (r"\\?\DISPLAY#A".into(), r"C:\me\sea.png".into()),
                (r"\\?\DISPLAY#B".into(), String::new()),
            ],
            position: 4,
            ours: r"C:\me\new.png".into(),
        };
        assert_eq!(parse_original(original_json(&o).as_bytes()), Some(o));
        assert_eq!(parse_original(b"{"), None);
        assert_eq!(
            parse_original(br#"{"all":"","pictures":[],"position":9,"ours":""}"#),
            None
        );
    }

    #[test]
    fn it_rests_on_battery_locked_or_dark() {
        assert!(!Rest::default().holds());
        assert!(Rest {
            on_battery: true,
            ..Default::default()
        }
        .holds());
        assert!(Rest {
            locked: true,
            ..Default::default()
        }
        .holds());
        assert!(Rest {
            display_off: true,
            ..Default::default()
        }
        .holds());
    }
}
