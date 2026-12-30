//! Command-line options. Everything except `--demo` is a test aid for the scripts.

/// Initial island view for `--view` (screenshots; no input is ever injected).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum View {
    #[default]
    Compact,
    Music,
    Notifications,
    Controls,
    /// The standalone Settings window (Step 5b: the card has no Settings tab any more).
    Settings,
    Clipboard,
    Shelf,
    Reminders,
    Web,
    Stream,
    Agents,
    Deck,
    Focus,
    /// The connect pop-up with made-up headphones.
    Headphones,
    /// A made-up calendar event's card.
    Calendar,
    /// The Settings window on its Calls page.
    SettingsCalls,
    /// Settings, on the Desktop page.
    SettingsDesktop,
}

/// What `--demo` exercises besides the Compact <-> Expanded loop.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scenario {
    #[default]
    Shape,
    /// Theme switch every 2 s, tab switch, and a mode switch now and then (leak soak).
    Themes,
    /// The media gate timeline (`media_step`): open the Music view, fire the transport intents
    /// the pointer would, collapse.
    Media,
    /// First open after the start-up trim (`DEMO_REOPEN_STEPS`): idle until the trim has run,
    /// then expand, collapse, expand, collapse.
    Reopen,
    /// Phase 4 G4: the mic toggle intent twice (mute, then restore).
    Mic,
    /// Phase 4 G5: snip, then eyedropper, completed as a pointer would (results to `--sink`).
    Tools,
    /// Step 3a: built-in screenshot, region snip completed at a fixed rectangle, region snip
    /// cancelled as Esc would, screenshot again (results to `--sink`).
    Capture,
    Record,
    /// Desktop clock: edit, drag, recolour, respace, resize, restyle, then off and on twice.
    Widgets,
    /// Phase 5 G3: open the Clipboard view, filter, copy the newest back, collapse.
    Clipboard,
    /// Phase 5 G4: drop the `--shelf-test` files on the drop target, open the Shelf view.
    Shelf,
    /// Phase 5 G6: submit "in 5s gate check", answer the alert with Done.
    Reminders,
    /// Phase 6 G3 G4: a fullscreen game's foreground and cursor intents.
    Game,
    /// Phase 6 G5: pin all eight widgets, edit one, unpin all.
    Pins,
    /// Step 7c-polish: the clocks plus System stats and the visualizer, for shots.
    Showcase,
    /// Step 7c-spacing: a text clock's Letter and Line spacing sliders and the grouped card's
    /// scroll, for shots.
    Spacing,
    /// Phase 7 G3 G4: open and close the web drawer ten times (the chat drawer once).
    Web,
    /// Phase 7: drive the REC / LIVE pill from a fake OBS event stream.
    Creator,
    /// Phase 8 G3 G4: the Deck on and off.
    Deck,
    /// Step 9a: the remote on (loopback) and Settings › Remote open (screenshots).
    Remote,
    /// Step 9a: the remote on (loopback) at 1 s and left on (measure.ps1 -DeckOn).
    DeckOn,
    /// Remote Phase 4B.2: Send to phone from the test folder, Clear, and the remote off and on
    /// (scripts\deck.ps1 R9).
    DeckOffer,
    /// The pairing card (scripts\pairing.ps1): answered by the demo, not allowed at once.
    Pairing,
    /// Settings › Remote › Launcher apps clicks (Step 9b; scripts\shots.ps1 -Remote).
    Launcher,
    /// The remote on and off three times (Step 9b; scripts\deck.ps1 handle cycles).
    DeckCycle,
    /// The remote on with a demo track and a demo permission request (the phone page's shots).
    DeckShow,
    /// Screen mirroring gate (Step 9c, scripts\deck.ps1 M).
    Mirror,
    /// Phase 8 G5: the Agents tab after the script's hook runs.
    Agents,
    /// Phase 8 G6: the taskbar notch on and off.
    Taskbar,
    /// The dock's name label and its menu (scripts\taskbar.ps1 -Menu).
    DockMenu,
    /// Start, the hidden icons, quick settings and notifications from the dock, and what the
    /// desktop clock does when Pilox brings a window forward (scripts\dockpanels.ps1).
    DockPanels,
    /// The Clear widgets' glass on and off (scripts\widgetglass.ps1).
    WidgetGlass,
    /// `--wallpaper <file>` on, then the owner's own back.
    Wallpaper,
    /// Step 8: a fake permission card, then Allow / Deny / Dismiss for the script's requests.
    Permission,
    /// Phase 8 G7: every feature in a 60 s cycle (the full-feature soak).
    All,
    /// Phase 9.1: the owner's hang path (the weather field opened again while open, a stale
    /// close), the Controls tab with its intents planned but never written, the Deck.
    Fix,
    /// Steps 5a/5b: open the Settings window through the gear, walk its tabs (Appearance, a
    /// theme, Reduce transparency on and off, Widgets, a colour drag, General, Island, Panels,
    /// Streaming, AI Agents), open again (focus), close.
    Settings,
    /// Step 6: Mochi's poke, moods from demo agent lines, the hover look.
    Mochi,
    /// Step 7e: auto-hide's strip dwell, leave, quick pass and peeks (`app/reveal.rs`).
    Reveal,
    /// Step 7e-fix: a brightness HUD over the playing compact pill (scripts\glass.ps1 -Hud).
    Hud,
    /// Step 8b: the live lyric pill over a fake playing track, a HUD over it, for shots.
    Lyrics,
    /// Step 9d: the Focus tab, a session (pill countdown, pause, +5 min), its completion
    /// alert and Mochi's right click (`app/focus.rs`).
    Focus,
    /// Step 10a: the Bento stack, its sheets and their controls (`app/bento.rs`), for shots.
    Bento,
    /// Step 10a: the default stack pinned, the sheets opened and closed (measure.ps1 -Bento).
    BentoMeasure,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Options {
    /// `--demo <seconds>`: scripted Compact <-> Expanded loop, then exit 0.
    pub demo: Option<u32>,
    /// `--scenario shape|themes`.
    pub scenario: Scenario,
    /// `--offset-x <dip>`: shifts the island anchor horizontally (screenshots and hit tests on a
    /// PC where another overlay occupies the top centre). 0 keeps the anchor top-centre.
    pub offset_x_dip: f32,
    /// `--view compact|music|notifications|controls|settings` (`home` is the Phase 2 name of
    /// the first tab).
    pub view: View,
    /// `--sink <dir>`: tool results go to files there instead of the clipboard and Pictures.
    pub sink: Option<std::path::PathBuf>,
    /// `--media-source <text>` (test aid approved by the architect): the media module only sees
    /// sessions whose SourceAppUserModelId contains this text, so gates do not depend on the
    /// owner's media sessions. Without it every session is seen.
    pub media_source: Option<String>,
    /// `--data-dir <path>` (test aid): pilox.db, clip\ and shelf\ live there instead of
    /// %AppData%\Pilox, so scripts never touch the owner's data.
    pub data_dir: Option<std::path::PathBuf>,
    /// `--shelf-test <dir>`: the files the shelf demo drops (up to 20).
    pub shelf_test: Option<std::path::PathBuf>,
    /// `--web-local` (test aid): every drawer shows the built-in local page through
    /// NavigateToString instead of its URL, so gates open no network connection.
    pub web_local: bool,
    /// `--tuck-freeze <0..1>` (screenshot aid, honoured only with `--demo`): the auto-hide tuck
    /// stops at this progress so a mid-tuck frame can be captured.
    pub tuck_freeze: Option<f32>,
    /// `--lens-still` (screenshot aid): the real glass keeps its first look at the desktop and
    /// lets captures see the island.
    pub lens_still: bool,
    /// `--film <window>` (a test instance; scripts\readme_shots.ps1): the glass looks at this window
    /// instead of the screen, and captures see Pilox while its glass moves.
    pub film: Option<isize>,
    /// `--dpi <n>` (a test instance): everything drawn for this scale, for large pictures.
    pub dpi: Option<u32>,
    /// `--hover-at <x,y>` (screenshot aid): the highlight of the button at this card-local DIP
    /// point, as if the pointer were there (the scripts never move the mouse).
    pub hover_at: Option<(f32, f32)>,
    /// `--mochi <mood>` (screenshot aid): Mochi keeps this mood (`Mood`'s names, any case).
    pub mochi: Option<crate::render::mochi::Mood>,
    /// `--drop-zones` (screenshot aid): the Shelf tab as during a drag with a phone to send to.
    pub drop_zones: bool,
    /// `--wallpaper <file>`: what the wallpaper scenario shows.
    pub wallpaper: Option<String>,
    /// `--log-lyrics` (Step 8b-sync diagnosis): timeline anchors and lyric timer decisions go
    /// to %TEMP%\pilox-lyrics.log, truncated at start-up. No file I/O without it.
    pub log_lyrics: bool,
}

/// `--version`'s text. Pure.
pub fn version_text() -> String {
    format!("Pilox {}\n", env!("CARGO_PKG_VERSION"))
}

/// The commands that run before any window, COM or log set-up: `--hook <agent>` (the agent
/// hook client, ARCHITECTURE §9.2) and `--version`. None: start normally.
pub fn fast_path(args: &[String]) -> Option<i32> {
    match args.first().map(String::as_str) {
        Some("--hook") => Some(crate::platform::pipe::hook_main(args)),
        Some(crate::platform::guard::FLAG) => Some(crate::platform::guard::child_main(args)),
        Some("--version") => {
            crate::platform::console_print(&version_text());
            Some(0)
        }
        _ => None,
    }
}

/// Longest offset accepted; anything larger would push the island off a 1080p monitor.
const MAX_OFFSET_DIP: f32 = 2000.0;

pub fn parse(args: impl IntoIterator<Item = String>) -> Options {
    let mut o = Options::default();
    let mut it = args.into_iter().peekable();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--demo" => {
                // The number is optional; default 10 s.
                let secs = it.peek().and_then(|s| s.parse::<u32>().ok());
                if secs.is_some() {
                    it.next();
                }
                o.demo = Some(secs.unwrap_or(10));
            }
            "--scenario" => {
                o.scenario = match it.next().as_deref() {
                    Some("themes") => Scenario::Themes,
                    Some("media") => Scenario::Media,
                    Some("reopen") => Scenario::Reopen,
                    Some("mic") => Scenario::Mic,
                    Some("tools") => Scenario::Tools,
                    Some("capture") => Scenario::Capture,
                    Some("record") => Scenario::Record,
                    Some("widgets") => Scenario::Widgets,
                    Some("clipboard") => Scenario::Clipboard,
                    Some("shelf") => Scenario::Shelf,
                    Some("reminders") => Scenario::Reminders,
                    Some("game") => Scenario::Game,
                    Some("pins") => Scenario::Pins,
                    Some("showcase") => Scenario::Showcase,
                    Some("spacing") => Scenario::Spacing,
                    Some("web") => Scenario::Web,
                    Some("creator") => Scenario::Creator,
                    Some("deck") => Scenario::Deck,
                    Some("remote") => Scenario::Remote,
                    Some("deckon") => Scenario::DeckOn,
                    Some("deckoffer") => Scenario::DeckOffer,
                    Some("pairing") => Scenario::Pairing,
                    Some("launcher") => Scenario::Launcher,
                    Some("deckcycle") => Scenario::DeckCycle,
                    Some("deckshow") => Scenario::DeckShow,
                    Some("mirror") => Scenario::Mirror,
                    Some("agents") => Scenario::Agents,
                    Some("taskbar") => Scenario::Taskbar,
                    Some("dockmenu") => Scenario::DockMenu,
                    Some("dockpanels") => Scenario::DockPanels,
                    Some("widgetglass") => Scenario::WidgetGlass,
                    Some("wallpaper") => Scenario::Wallpaper,
                    Some("permission") => Scenario::Permission,
                    Some("all") => Scenario::All,
                    Some("fix") => Scenario::Fix,
                    Some("settings") => Scenario::Settings,
                    Some("mochi") => Scenario::Mochi,
                    Some("reveal") => Scenario::Reveal,
                    Some("hud") => Scenario::Hud,
                    Some("lyrics") => Scenario::Lyrics,
                    Some("focus") => Scenario::Focus,
                    Some("bento") => Scenario::Bento,
                    Some("bentomeasure") => Scenario::BentoMeasure,
                    _ => Scenario::Shape,
                };
            }
            "--sink" => {
                o.sink = it.next().map(std::path::PathBuf::from);
            }
            "--media-source" => {
                o.media_source = it.next();
            }
            "--data-dir" => {
                o.data_dir = it.next().map(std::path::PathBuf::from);
            }
            "--shelf-test" => {
                o.shelf_test = it.next().map(std::path::PathBuf::from);
            }
            "--web-local" => o.web_local = true,
            "--log-lyrics" => o.log_lyrics = true,
            "--lens-still" => o.lens_still = true,
            "--film" => o.film = it.next().and_then(|v| v.parse().ok()),
            "--dpi" => o.dpi = it.next().and_then(|v| v.parse().ok()),
            "--drop-zones" => o.drop_zones = true,
            "--wallpaper" => o.wallpaper = it.next(),
            "--mochi" => {
                o.mochi = it
                    .next()
                    .and_then(|s| crate::render::mochi::Mood::named(&s));
            }
            "--hover-at" => {
                o.hover_at = it.next().and_then(|s| {
                    let (x, y) = s.split_once(',')?;
                    Some((x.parse().ok()?, y.parse().ok()?))
                });
            }
            "--tuck-freeze" => {
                o.tuck_freeze = it
                    .next()
                    .and_then(|s| s.parse::<f32>().ok())
                    .filter(|v| v.is_finite())
                    .map(|v| v.clamp(0.0, 1.0));
            }
            "--offset-x" => {
                if let Some(v) = it.next().and_then(|s| s.parse::<f32>().ok()) {
                    if v.is_finite() {
                        o.offset_x_dip = v.clamp(-MAX_OFFSET_DIP, MAX_OFFSET_DIP);
                    }
                }
            }
            "--view" => {
                o.view = match it.next().as_deref() {
                    Some("music") | Some("home") | Some("expanded") => View::Music,
                    Some("settings") => View::Settings,
                    Some("calls") => View::SettingsCalls,
                    Some("desktop") => View::SettingsDesktop,
                    Some("controls") => View::Controls,
                    Some("notifications") => View::Notifications,
                    Some("clipboard") => View::Clipboard,
                    Some("shelf") => View::Shelf,
                    Some("reminders") | Some("widgets") => View::Reminders,
                    Some("web") => View::Web,
                    Some("stream") => View::Stream,
                    Some("agents") => View::Agents,
                    Some("deck") => View::Deck,
                    Some("focus") => View::Focus,
                    Some("headphones") => View::Headphones,
                    Some("calendar") => View::Calendar,
                    _ => View::Compact,
                };
            }
            _ => {}
        }
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_path_and_version() {
        assert!(version_text().starts_with("Pilox "));
        assert_eq!(fast_path(&[]), None);
        assert_eq!(fast_path(&["--demo".to_string()]), None);
    }

    fn p(s: &[&str]) -> Options {
        parse(s.iter().map(|x| x.to_string()))
    }

    #[test]
    fn defaults() {
        assert_eq!(p(&[]), Options::default());
        assert_eq!(p(&["--unknown", "7"]), Options::default());
        // A start after a crash is the owner's normal run, and is registered as one again.
        assert_eq!(p(&[crate::platform::guard::RESTARTED]), Options::default());
    }

    #[test]
    fn demo_with_and_without_seconds() {
        assert_eq!(p(&["--demo", "130"]).demo, Some(130));
        assert_eq!(p(&["--demo"]).demo, Some(10));
        assert_eq!(p(&["--tuck-freeze", "0.5"]).tuck_freeze, Some(0.5));
        assert_eq!(p(&["--hover-at", "60,50"]).hover_at, Some((60.0, 50.0)));
        assert_eq!(p(&["--hover-at", "60"]).hover_at, None);
        assert!(p(&["--lens-still"]).lens_still && !p(&[]).lens_still);
        assert_eq!(p(&["--film", "4711"]).film, Some(4711));
        assert_eq!(p(&["--film", "x"]).film, None);
        assert_eq!(p(&["--dpi", "336"]).dpi, Some(336));
        assert_eq!(p(&["--tuck-freeze", "7"]).tuck_freeze, Some(1.0));
        assert_eq!(p(&["--tuck-freeze", "x"]).tuck_freeze, None);
        let o = p(&["--demo", "--offset-x", "400"]);
        assert_eq!(o.demo, Some(10));
        assert_eq!(o.offset_x_dip, 400.0);
        assert_eq!(
            p(&["--demo", "5", "--scenario", "themes"]).scenario,
            Scenario::Themes
        );
        assert_eq!(p(&["--scenario", "x"]).scenario, Scenario::Shape);
        assert_eq!(p(&["--scenario", "media"]).scenario, Scenario::Media);
        assert_eq!(p(&["--scenario", "settings"]).scenario, Scenario::Settings);
        assert_eq!(p(&["--scenario", "reopen"]).scenario, Scenario::Reopen);
        assert_eq!(p(&["--scenario", "mic"]).scenario, Scenario::Mic);
        assert_eq!(p(&["--scenario", "focus"]).scenario, Scenario::Focus);
        assert_eq!(p(&["--scenario", "bento"]).scenario, Scenario::Bento);
        assert_eq!(
            p(&["--scenario", "bentomeasure"]).scenario,
            Scenario::BentoMeasure
        );
        let t = p(&["--scenario", "tools", "--sink", "C:\\x"]);
        assert_eq!(t.scenario, Scenario::Tools);
        assert_eq!(p(&["--scenario", "capture"]).scenario, Scenario::Capture);
        assert_eq!(p(&["--scenario", "record"]).scenario, Scenario::Record);
        assert_eq!(t.sink, Some(std::path::PathBuf::from("C:\\x")));
        let m = p(&["--media-source", "powershell.exe"]);
        assert_eq!(m.media_source.as_deref(), Some("powershell.exe"));
        assert_eq!(p(&["--media-source"]).media_source, None);
        let d = p(&[
            "--data-dir",
            "C:\\t",
            "--scenario",
            "shelf",
            "--shelf-test",
            "C:\\f",
        ]);
        assert_eq!(d.data_dir, Some(std::path::PathBuf::from("C:\\t")));
        assert_eq!(d.shelf_test, Some(std::path::PathBuf::from("C:\\f")));
        assert_eq!(d.scenario, Scenario::Shelf);
        assert_eq!(
            p(&["--scenario", "clipboard"]).scenario,
            Scenario::Clipboard
        );
        assert_eq!(
            p(&["--scenario", "reminders"]).scenario,
            Scenario::Reminders
        );
    }

    #[test]
    fn offset_is_validated() {
        assert_eq!(p(&["--offset-x", "-420"]).offset_x_dip, -420.0);
        assert_eq!(p(&["--offset-x", "1e9"]).offset_x_dip, MAX_OFFSET_DIP);
        assert_eq!(p(&["--offset-x", "NaN"]).offset_x_dip, 0.0);
        assert_eq!(p(&["--offset-x", "abc"]).offset_x_dip, 0.0);
        assert_eq!(p(&["--offset-x"]).offset_x_dip, 0.0);
    }

    #[test]
    fn view_names() {
        assert_eq!(p(&["--view", "home"]).view, View::Music);
        assert_eq!(p(&["--view", "music"]).view, View::Music);
        assert_eq!(p(&["--view", "clipboard"]).view, View::Clipboard);
        assert_eq!(p(&["--view", "shelf"]).view, View::Shelf);
        assert_eq!(p(&["--view", "reminders"]).view, View::Reminders);
        assert_eq!(p(&["--scenario", "game"]).scenario, Scenario::Game);
        assert_eq!(p(&["--scenario", "pins"]).scenario, Scenario::Pins);
        assert_eq!(p(&["--scenario", "showcase"]).scenario, Scenario::Showcase);
        assert_eq!(p(&["--scenario", "spacing"]).scenario, Scenario::Spacing);
        assert_eq!(p(&["--scenario", "web"]).scenario, Scenario::Web);
        assert_eq!(p(&["--scenario", "creator"]).scenario, Scenario::Creator);
        assert_eq!(p(&["--scenario", "deck"]).scenario, Scenario::Deck);
        assert_eq!(p(&["--scenario", "remote"]).scenario, Scenario::Remote);
        assert_eq!(p(&["--scenario", "deckon"]).scenario, Scenario::DeckOn);
        assert_eq!(
            p(&["--scenario", "deckoffer"]).scenario,
            Scenario::DeckOffer
        );
        assert_eq!(p(&["--scenario", "pairing"]).scenario, Scenario::Pairing);
        assert_eq!(p(&["--scenario", "launcher"]).scenario, Scenario::Launcher);
        assert_eq!(
            p(&["--scenario", "deckcycle"]).scenario,
            Scenario::DeckCycle
        );
        assert_eq!(p(&["--scenario", "mirror"]).scenario, Scenario::Mirror);
        assert_eq!(p(&["--scenario", "agents"]).scenario, Scenario::Agents);
        assert_eq!(p(&["--scenario", "taskbar"]).scenario, Scenario::Taskbar);
        assert_eq!(p(&["--scenario", "all"]).scenario, Scenario::All);
        assert_eq!(p(&["--view", "agents"]).view, View::Agents);
        assert_eq!(p(&["--view", "deck"]).view, View::Deck);
        assert_eq!(p(&["--view", "web"]).view, View::Web);
        assert_eq!(p(&["--view", "stream"]).view, View::Stream);
        assert!(p(&["--web-local"]).web_local && !p(&[]).web_local);
        assert!(p(&["--log-lyrics"]).log_lyrics && !p(&[]).log_lyrics);
        assert_eq!(p(&["--view", "expanded"]).view, View::Music);
        assert_eq!(p(&["--view", "settings"]).view, View::Settings);
        assert_eq!(p(&["--view", "controls"]).view, View::Controls);
        assert_eq!(p(&["--view", "notifications"]).view, View::Notifications);
        assert_eq!(p(&["--view", "compact"]).view, View::Compact);
        assert_eq!(p(&["--view", "bogus"]).view, View::Compact);
        assert_eq!(p(&["--view"]).view, View::Compact);
    }
}
