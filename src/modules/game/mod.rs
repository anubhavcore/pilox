//! Fullscreen game strip and smart hiding (ARCHITECTURE §9.6). Pure decisions: the platform
//! layer classifies the foreground window (`classify`), the app applies what these return.

pub mod classify;

use classify::{Fullscreen, RectI};

/// What the island does over a fullscreen application (settings.json "game_mode").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameSetting {
    /// The 28 DIP telemetry strip.
    Strip,
    /// The island hides.
    Hide,
    /// Fullscreen applications are ignored.
    Off,
}

impl GameSetting {
    pub fn parse(s: &str) -> GameSetting {
        match s.trim().to_ascii_lowercase().as_str() {
            "hide" => GameSetting::Hide,
            "off" => GameSetting::Off,
            _ => GameSetting::Strip,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            GameSetting::Strip => "strip",
            GameSetting::Hide => "hide",
            GameSetting::Off => "off",
        }
    }

    /// The choices of Settings › Gaming, in the order of `LABELS`.
    pub const ALL: [GameSetting; 3] = [Self::Strip, Self::Hide, Self::Off];
    pub const LABELS: [&'static str; 3] = ["Strip", "Hide", "Off"];

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|&v| v == self).unwrap_or(0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameView {
    Normal,
    Strip,
    Hidden,
}

/// The island over the current foreground. Exclusive fullscreen cannot be drawn over and a
/// presentation must not show the island, so both hide it whatever the setting. Pure.
pub fn view(fs: Fullscreen, setting: GameSetting) -> GameView {
    match (setting, fs) {
        (GameSetting::Off, _) | (_, Fullscreen::None) => GameView::Normal,
        (_, Fullscreen::Exclusive | Fullscreen::Presentation) => GameView::Hidden,
        (GameSetting::Strip, Fullscreen::Borderless) => GameView::Strip,
        (GameSetting::Hide, Fullscreen::Borderless) => GameView::Hidden,
    }
}

/// The foreground window, as far as the island's monitor is concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Front {
    pub fs: Fullscreen,
    pub monitor: RectI,
}

/// Which full-screen window the island gives way to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cover {
    /// The foreground decides (it may be an ordinary window).
    Front,
    /// The one that covered the island's monitor before the owner went to another monitor.
    Held,
    Nobody,
}

/// A film or a game on another monitor is none of the island's business, and one on its own
/// monitor stays there while the owner works on another. `held`: that window still covers the
/// monitor. `island`: a point of the island's monitor, physical px. Pure.
pub fn cover(front: Option<Front>, held: bool, island: (i32, i32)) -> Cover {
    match front {
        // Shown to an audience: nobody knows on which screens.
        Some(f) if f.fs == Fullscreen::Presentation => Cover::Front,
        Some(f) if f.monitor.contains(island) => Cover::Front,
        _ if held => Cover::Held,
        _ => Cover::Nobody,
    }
}

/// The proxy window (the island's pointer target) is hidden while the strip shows and the
/// game has hidden the cursor, so aiming never hovers the island. Ctrl+Alt+N (`forced`) or a
/// visible cursor brings it back. Pure.
pub fn proxy_hidden(view: GameView, cursor_hidden: bool, forced: bool) -> bool {
    view == GameView::Strip && cursor_hidden && !forced
}

/// The telemetry sampler runs while the strip shows, the System Stats card can be seen, the
/// island's Widgets tab is visible, or a phone shows Pilox Remote's System tab; never
/// otherwise. Pure.
pub fn sampler_wanted(view: GameView, stats_card: bool, widgets_tab: bool, phone: bool) -> bool {
    view == GameView::Strip || stats_card || widgets_tab || phone
}

/// The desktop widgets cannot be seen: a fullscreen application is in front on the monitor
/// that holds `widgets_at` (the widget area's centre, physical px) and the layer is not
/// raised over it (edit mode, "on top"). Win+D is not this: the shell's desktop in front
/// raises the layer. Pure.
pub fn widgets_covered(
    fs: Fullscreen,
    fs_monitor: Option<RectI>,
    at: (i32, i32),
    on_top: bool,
) -> bool {
    fs != Fullscreen::None && !on_top && fs_monitor.is_some_and(|m| m.contains(at))
}

/// One sample every 2 s when only the System stats widget reads them; the strip's FPS, the
/// Widgets tab's sparklines and the phone's System cards keep one a second. Pure.
pub fn sampler_slow(strip: bool, widgets_tab: bool, phone: bool) -> bool {
    !strip && !widgets_tab && !phone
}

/// The strip's one line. Pure.
pub fn strip_text(s: &crate::modules::widgets::cells::Stats) -> String {
    let pct = |v: Option<f32>| v.map_or_else(|| "--".to_string(), |v| format!("{v:.0}%"));
    let mut out = format!(
        "CPU {}   GPU {}   RAM {}",
        pct(s.cpu),
        pct(s.gpu),
        pct(s.ram)
    );
    if let Some(t) = s.gpu_temp {
        out.push_str(&format!("   {t:.0}\u{00B0}C"));
    }
    if let Some(f) = s.fps {
        out.push_str(&format!("   {f:.0} FPS"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::widgets::cells::Stats;

    #[test]
    fn view_per_setting_and_kind() {
        use Fullscreen::*;
        use GameSetting::*;
        let cases = [
            (None, Strip, GameView::Normal),
            (Borderless, Strip, GameView::Strip),
            (Borderless, Hide, GameView::Hidden),
            (Borderless, Off, GameView::Normal),
            (Exclusive, Strip, GameView::Hidden),
            (Presentation, Strip, GameView::Hidden),
            (Exclusive, Off, GameView::Normal),
        ];
        for (fs, set, want) in cases {
            assert_eq!(view(fs, set), want, "{fs:?} {set:?}");
        }
        assert_eq!(GameSetting::parse("HIDE"), Hide);
        assert_eq!(GameSetting::parse("whatever"), Strip);
        assert_eq!(GameSetting::parse(Off.id()), Off);
        for (i, g) in GameSetting::ALL.into_iter().enumerate() {
            assert_eq!(g.index(), i);
        }
        assert_eq!(GameSetting::ALL.len(), GameSetting::LABELS.len());
    }

    #[test]
    fn proxy_hides_only_while_aiming_over_the_strip() {
        assert!(proxy_hidden(GameView::Strip, true, false));
        assert!(!proxy_hidden(GameView::Strip, false, false));
        assert!(
            !proxy_hidden(GameView::Strip, true, true),
            "Ctrl+Alt+N brings it back"
        );
        assert!(!proxy_hidden(GameView::Normal, true, false));
        assert!(!proxy_hidden(GameView::Hidden, true, false));
        assert!(sampler_wanted(GameView::Strip, false, false, false));
        assert!(sampler_wanted(GameView::Normal, true, false, false));
        assert!(sampler_wanted(GameView::Normal, false, true, false));
        assert!(
            sampler_wanted(GameView::Hidden, false, false, true),
            "a phone on System"
        );
        assert!(!sampler_wanted(GameView::Hidden, false, false, false));
        // A fullscreen app on the widgets' monitor covers them, unless they are raised;
        // one on another monitor, or none, does not.
        let primary = classify::RectI {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        let mid = (960, 520);
        let b = Fullscreen::Borderless;
        assert!(widgets_covered(b, Some(primary), mid, false));
        assert!(widgets_covered(
            Fullscreen::Exclusive,
            Some(primary),
            mid,
            false
        ));
        assert!(!widgets_covered(b, Some(primary), mid, true), "on top");
        assert!(
            !widgets_covered(b, Some(primary), (2880, 520), false),
            "other monitor"
        );
        assert!(!widgets_covered(
            Fullscreen::None,
            Some(primary),
            mid,
            false
        ));
        assert!(!widgets_covered(b, None, mid, false));
        assert!(
            sampler_slow(false, false, false),
            "the stats widget alone: every 2 s"
        );
        assert!(!sampler_slow(true, false, false) && !sampler_slow(false, true, false));
        assert!(
            !sampler_slow(false, false, true),
            "a phone on System: every second"
        );
    }

    #[test]
    fn only_the_islands_own_monitor_counts() {
        let left = RectI {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        let right = RectI {
            left: 1920,
            right: 3840,
            ..left
        };
        let island = (960, 270);
        let front = |fs, monitor| Some(Front { fs, monitor });
        let (none, film) = (Fullscreen::None, Fullscreen::Borderless);
        // One monitor: the foreground decides, as ever.
        assert_eq!(cover(front(film, left), false, island), Cover::Front);
        assert_eq!(cover(front(none, left), true, island), Cover::Front);
        // A film on the other monitor, and work on the other monitor beside a film on this one.
        assert_eq!(cover(front(film, right), false, island), Cover::Nobody);
        assert_eq!(cover(front(film, right), true, island), Cover::Held);
        assert_eq!(cover(front(none, right), true, island), Cover::Held);
        assert_eq!(cover(None, true, island), Cover::Held);
        let show = front(Fullscreen::Presentation, right);
        assert_eq!(cover(show, false, island), Cover::Front);
    }

    #[test]
    fn strip_line() {
        let s = Stats {
            cpu: Some(12.4),
            gpu: Some(88.0),
            ram: Some(41.0),
            gpu_temp: Some(66.0),
            fps: None,
            net: None,
            threads: None,
        };
        assert_eq!(strip_text(&s), "CPU 12%   GPU 88%   RAM 41%   66\u{00B0}C");
        assert_eq!(strip_text(&Stats::default()), "CPU --   GPU --   RAM --");
    }
}
