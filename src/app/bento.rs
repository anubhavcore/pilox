//! Step 10a glue: the Bento cards' faces, their clicks, and the two sheets (Now Playing,
//! Reminders). Kept thin: the layouts and hit-tests are pure (render/bento.rs), the press
//! translation and the commands below are pure and unit tested, and `--demo --scenario bento`
//! fires the same intents the pointer does.
//!
//! Lifecycle: a sheet's visuals exist from its open until its close animation ends (a
//! one-shot timer then drops them) or a Trim; the text input that takes the sheet's keys
//! (Esc closes it; the Reminders field's text) exists only while the sheet is open and is
//! joined on close. The output-device list is read on T2 only while the Now Playing sheet is
//! open and again on device events. The face updates follow events and one one-shot timer
//! (the widget timer); nothing ticks at idle. Now Playing redraws its own card alone: its
//! ring and the sheet's scrubber are DWM animations, its lyric line follows the lyric timer
//! (app/media.rs), and the open sheet's times a one-shot second timer while it plays.

use super::data::InputFor;
use super::focus::FocusCmd;
use super::App;
use crate::edit::{Edit, Outcome};
use crate::log;
use crate::modules::focus;
use crate::modules::media::{timeline::TICKS_PER_MS, Command, FetchStatus, Status};
use crate::modules::reminders::{self, ReminderJob};
use crate::modules::widgets::calendar::{self, CalendarFace};
use crate::modules::widgets::cells::{self, Kind, StatsView, Widget, MAX_ZONES};
use crate::modules::widgets::textclock::{self, LocalTime, Paint, Plate};
use crate::modules::widgets::zones;
use crate::modules::Ctx;
use crate::platform::endpoint::{self, Output, MAX_OUTPUTS};
use crate::platform::system::{self, Battery};
use crate::platform::textinput::{TextEvent, TextInput};
use crate::platform::{self, time, window};
use crate::render::bento::{
    self, BatteryFace, CardHit, ClockFace, Face, MediaFace, MediaSheetData, MediaState, RemRow,
    RemSheetData, RemState, RemindersFace, SheetHit, SheetKind, StatsFace, TimerFace, TimerState,
    WeatherDay, WeatherFace, WeatherLive, WorldFace, WorldRow, REM_DAYS,
};
use crate::render::matte;
use crate::render::widget_layer::CellId;
use crate::render::widgets_view::rate_label;
use crate::store::db::{DoneRow, ReminderRow, TodoRow};
use crate::worker::{Job, P8Job, TodoJob};

/// One-shot: the closed sheet's visuals go once its close animation has run.
pub(super) const TIMER_BENTO_SHEET: usize = 61;
/// One-shot: the open Now Playing sheet's times move to the next whole second (only while
/// it is open, the track plays and the widgets can be seen).
pub(super) const TIMER_BENTO_SECOND: usize = 62;
/// Lyric lines the sheet keeps (the window around the current one).
const SHEET_LYRICS: usize = bento::MS_LYRICS;
/// Windows' Media Player, which OPEN PLAYER starts when no player is known.
pub(super) const MEDIA_PLAYER: &str =
    "shell:AppsFolder\\Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic";

/// A press waiting for its button-up (a click fires only if the pointer did not drag).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Pending {
    Card(CellId, CardHit),
    Sheet(SheetHit),
}

/// A slider being dragged on the open sheet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Slider {
    Volume,
    Scrub,
}

#[derive(Default)]
pub(super) struct BentoState {
    /// The open sheet and the card it came from.
    pub sheet: Option<(SheetKind, CellId)>,
    pub pending: Option<Pending>,
    pub slider: Option<Slider>,
    /// The Reminders sheet's first list row shown (its scroll, a row at a time).
    pub scroll: usize,
    pub edit: Edit,
    /// The render endpoints while the Now Playing sheet is open (capped at `MAX_OUTPUTS`).
    pub outputs: Vec<Output>,
    pub current_output: Option<usize>,
    /// Bumped on a clock change, resume or display change: the second hand re-syncs.
    pub epoch: u32,
    /// The scrubber fraction while it is dragged.
    pub scrub: Option<f32>,
    /// Wheel delta over the idle Timer card or the Reminders sheet's list not yet a whole
    /// notch (precision touchpads send fractions of one).
    pub wheel: i16,
    /// The Timer card's length being typed: the digits so far (at most
    /// `focus::TYPED_DIGITS`). None while not typing.
    pub minutes: Option<String>,
    /// `--demo --scenario bento`: the test picture, put back for the slideshow steps after
    /// the empty-card steps cleared it.
    pub demo_photo: Option<String>,
    /// `--demo --scenario bento`: the Calendar's reminder days held in memory (None: the
    /// store's). At most `DEMO_DAYS.len()`.
    pub demo_days: Option<Vec<i64>>,
    /// `--demo --scenario bento`: the Reminders list held in memory (None: the stores'); its
    /// ticks and adds never reach a store. Capped like the stores' answers.
    pub demo_rem: Option<DemoRem>,
    /// `--demo --scenario bento`: Now Playing's state and volume held in memory; while set,
    /// no transport, seek, volume, device or OPEN PLAYER command leaves the app.
    pub demo_media: Option<DemoMedia>,
}

/// The Now Playing states the demo shows over the session (which it never commands).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct DemoMedia {
    /// The state shown instead of the session's (None: the session's own).
    pub state: Option<MediaState>,
    /// Where a held (paused) track stands, ms.
    pub held_ms: u64,
    pub volume: f32,
    /// The session is the demo's own (in memory, no player behind it): the backend's "no
    /// session" does not end it.
    pub own: bool,
}

/// What OPEN PLAYER tries, in order: the last player (an executable name through the App
/// Paths, then its AppsFolder entry), then Media Player. Pure.
pub(super) fn player_targets(last: &str) -> Vec<String> {
    let id = last.trim();
    let mut out = Vec::new();
    if crate::platform::appicon::is_exe_name(id) {
        out.push(id.to_owned());
    }
    out.extend(crate::platform::appicon::candidates(id));
    out.push(MEDIA_PLAYER.to_owned());
    out.dedup();
    out
}

/// The Reminders card's and sheet's rows held in memory for the demo, in the stores' shapes.
#[derive(Default)]
pub(super) struct DemoRem {
    /// Pending reminders (at most `reminders::LIST_ROWS`).
    pub timed: Vec<ReminderRow>,
    /// Open untimed items (at most `reminders::LIST_ROWS`).
    pub untimed: Vec<TodoRow>,
    /// Completed today, newest first (at most `reminders::LIST_ROWS`).
    pub done: Vec<DoneRow>,
    /// Day numbers with a completion (the card's two weeks of dots; at most `REM_DAYS`).
    pub days: Vec<i64>,
    next_id: i64,
}

impl DemoRem {
    /// Ticks row `id` (or opens a completed one again), as the stores would.
    fn toggle(&mut self, id: RowId, now: i64, today: i64) {
        let at = |done: &DoneRow| match id {
            RowId::Timed(i) => done.due.is_some() && done.id == i,
            RowId::Untimed(i) => done.due.is_none() && done.id == i,
        };
        if let Some(k) = self.done.iter().position(at) {
            let d = self.done.remove(k);
            match d.due {
                Some(due) => self.timed.push(ReminderRow {
                    id: d.id,
                    due,
                    first: due,
                    text: d.text,
                }),
                None => self.untimed.push(TodoRow {
                    id: d.id,
                    text: d.text,
                }),
            }
            if self.done.is_empty() {
                self.days.retain(|&d| d != today);
            }
            return;
        }
        let done = match id {
            RowId::Timed(i) => self.timed.iter().position(|r| r.id == i).map(|k| {
                let r = self.timed.remove(k);
                (r.id, Some(r.first), r.text)
            }),
            RowId::Untimed(i) => self.untimed.iter().position(|r| r.id == i).map(|k| {
                let r = self.untimed.remove(k);
                (r.id, None, r.text)
            }),
        };
        if let Some((id, due, text)) = done {
            self.done.insert(
                0,
                DoneRow {
                    id,
                    due,
                    text,
                    done: now,
                },
            );
            self.done.truncate(reminders::LIST_ROWS);
            if !self.days.contains(&today) {
                self.days.push(today);
            }
        }
    }

    /// Adds a row as the stores would: timed when `due` is known.
    fn add(&mut self, due: Option<i64>, text: String) {
        self.next_id += 1;
        let id = 1000 + self.next_id;
        match due {
            Some(due) if self.timed.len() < reminders::LIST_ROWS => self.timed.push(ReminderRow {
                id,
                due,
                first: due,
                text,
            }),
            None if self.untimed.len() < reminders::LIST_ROWS => {
                self.untimed.push(TodoRow { id, text })
            }
            _ => {}
        }
        self.timed.sort_by_key(|r| (r.due, r.id));
    }
}

/// Where a press is relative to the open sheet.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum SheetPoint {
    Inside(Option<SheetHit>),
    Outside,
}

/// What a press does before the drag logic of the layer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum BentoPress {
    /// On the sheet: a control (fired on button-up; a slider starts at once), or nothing.
    Sheet(Option<SheetHit>),
    /// Outside the open sheet: it closes; the press does nothing else.
    Close,
    /// A card control: fired on button-up unless the press became a drag.
    Card(CellId, CardHit),
    /// Not a Bento control: the layer's usual press (drag or select).
    Pass,
}

/// The press translation (pointer and demo alike). Edit mode only moves cards. Pure.
pub(super) fn bento_press(
    editing: bool,
    sheet: Option<SheetPoint>,
    card: Option<(CellId, Option<CardHit>)>,
) -> BentoPress {
    if editing {
        return BentoPress::Pass;
    }
    match (sheet, card) {
        (Some(SheetPoint::Inside(h)), _) => BentoPress::Sheet(h),
        (Some(SheetPoint::Outside), _) => BentoPress::Close,
        (None, Some((id, Some(h)))) => BentoPress::Card(id, h),
        _ => BentoPress::Pass,
    }
}

/// A click fires on button-up only when the press did not become a drag. Pure.
pub(super) fn click_fires(dragged: bool) -> bool {
    !dragged
}

/// The Focus command a Timer card control asks for; `minutes`: the picked length. Pure.
pub(super) fn timer_cmd(hit: CardHit, state: TimerState, minutes: u32) -> Option<FocusCmd> {
    use TimerState::{Done, Idle, Paused, Running};
    Some(match (hit, state) {
        (CardHit::TimerPrimary, Idle) => FocusCmd::Start(minutes),
        (CardHit::TimerPrimary, Running) => FocusCmd::Pause,
        (CardHit::TimerPrimary, Paused) => FocusCmd::Resume,
        (CardHit::TimerPrimary, Done) => FocusCmd::StartBreak,
        (CardHit::TimerSecondary, Running | Paused) => FocusCmd::End,
        (CardHit::TimerSecondary, Done) => FocusCmd::Dismiss,
        // The picker steps like the island's stepper, so both show the same lengths.
        (CardHit::TimerPrev, Idle) => FocusCmd::SetMinutes(focus::step_minutes(minutes, false)),
        (CardHit::TimerNext, Idle) => FocusCmd::SetMinutes(focus::step_minutes(minutes, true)),
        _ => return None,
    })
}

/// What a key does to a typed length.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MinKey {
    Changed,
    Unchanged,
    /// Enter, or the keys went elsewhere (a click away): what was typed counts.
    Commit,
    /// Esc: nothing changes.
    Cancel,
}

/// One key on the typed length `buf`: digits only, at most `focus::TYPED_DIGITS`. Pure.
pub(super) fn minutes_key(buf: &mut String, ev: TextEvent) -> MinKey {
    match ev {
        TextEvent::Char(c) if c.is_ascii_digit() && buf.len() < focus::TYPED_DIGITS => {
            buf.push(c);
            MinKey::Changed
        }
        TextEvent::Backspace if !buf.is_empty() => {
            buf.pop();
            MinKey::Changed
        }
        TextEvent::Enter | TextEvent::Closed => MinKey::Commit,
        TextEvent::Escape => MinKey::Cancel,
        _ => MinKey::Unchanged,
    }
}

/// One wheel notch (WHEEL_DELTA).
const NOTCH: i32 = 120;

/// Picker steps for a wheel message of `delta` on top of the `acc` left over: whole notches
/// (positive: away from the user, a shorter length) and the new remainder. Pure.
pub(super) fn wheel_steps(acc: i16, delta: i16) -> (i32, i16) {
    let total = i32::from(acc) + i32::from(delta);
    let steps = total / NOTCH;
    (steps, (total - steps * NOTCH) as i16)
}

/// Delay until the elapsed time shown next changes (whole seconds of track time), while
/// playing. Pure.
pub(super) fn media_wake(playing: bool, elapsed_ms: u64, rate: f32) -> Option<u32> {
    if !playing {
        return None;
    }
    let left = 1000 - (elapsed_ms % 1000);
    Some(((left as f32 / rate.max(0.05)).ceil() as u32).max(1))
}

/// Rows the Reminders sheet's list holds at most (the stores send at most
/// `reminders::LIST_ROWS` of each kind).
pub(super) const REM_LIST_MAX: usize = 64;

/// A row of the day's Reminders list: its store id, when it was first due (None: untimed),
/// its title and state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct DayRow {
    pub id: RowId,
    pub due: Option<i64>,
    pub title: String,
    pub state: RemState,
}

/// The day's Reminders list at UTC FILETIME `now`: pending and today's completed reminders by
/// the time they were first due (overdue ones lead, being the earliest), then the open untimed
/// items, then today's completed ones in the order they were ticked; at most `REM_LIST_MAX`.
/// `done`: today's completed rows, newest first. Pure.
pub(super) fn day_rows(
    timed: &[ReminderRow],
    untimed: &[TodoRow],
    done: &[DoneRow],
    now: i64,
) -> Vec<DayRow> {
    let mut out: Vec<DayRow> = timed
        .iter()
        .map(|r| DayRow {
            id: RowId::Timed(r.id),
            due: Some(r.first),
            title: r.text.clone(),
            state: if r.first <= now {
                RemState::Overdue
            } else {
                RemState::Open
            },
        })
        .collect();
    for d in done.iter().rev() {
        if let Some(due) = d.due {
            out.push(DayRow {
                id: RowId::Timed(d.id),
                due: Some(due),
                title: d.text.clone(),
                state: RemState::Done,
            });
        }
    }
    out.sort_by_key(|r| r.due);
    out.extend(untimed.iter().map(|t| DayRow {
        id: RowId::Untimed(t.id),
        due: None,
        title: t.text.clone(),
        state: RemState::Open,
    }));
    out.extend(
        done.iter()
            .rev()
            .filter(|d| d.due.is_none())
            .map(|d| DayRow {
                id: RowId::Untimed(d.id),
                due: None,
                title: d.text.clone(),
                state: RemState::Done,
            }),
    );
    out.truncate(REM_LIST_MAX);
    out
}

/// The first of the rows the compact card shows: one before the first pending row (the last
/// ticked one stays in view), the last rows when fewer follow. Pure.
pub(super) fn card_first(rows: &[DayRow]) -> usize {
    let open = rows
        .iter()
        .position(|r| r.state != RemState::Done)
        .unwrap_or(0);
    open.saturating_sub(1)
        .min(rows.len().saturating_sub(bento::CARD_ROWS))
}

/// The card's completion dots for day numbers `days` with a completion and local day `today`:
/// last week then this week, Monday first (days after today stay unlit), and today's column.
/// Pure.
pub(super) fn week_dots(days: &[i64], today: i64) -> ([bool; REM_DAYS], usize) {
    let col = calendar::row_of(today) as usize;
    let first = today - col as i64 - 7;
    let mut lit = [false; REM_DAYS];
    for (i, l) in lit.iter_mut().enumerate() {
        let d = first + i as i64;
        *l = d <= today && days.contains(&d);
    }
    (lit, col)
}

/// A sheet row's right-hand time: the time alone today, else the day before it.
fn rem_time(due: Option<i64>) -> String {
    let Some(due) = due else {
        return String::new();
    };
    match (
        time::local_of(due),
        time::local_of(platform::filetime_now()),
    ) {
        (Some(t), Some(today)) => {
            let day = time::day_name(&today, &t);
            let at = time::time_string(&t);
            if day == "Today" {
                at
            } else {
                format!("{day} {at}")
            }
        }
        _ => String::new(),
    }
}

/// At or under this charge, on battery, the Battery card turns to the low-power alert.
const LOW_POWER: u8 = 20;

/// Low power: on battery at `LOW_POWER` % or less. Pure.
pub(super) fn power_alert(b: Option<Battery>) -> bool {
    b.is_some_and(|b| !b.ac && b.percent <= LOW_POWER)
}

/// Windows' time left as the LED face shows it: "18M", "2H 05M", "12H" (minutes dropped from
/// ten hours, so the row never outgrows the card). Pure.
fn time_left(secs: u32) -> String {
    let m = secs / 60;
    match (m / 60, m % 60) {
        (0, m) => format!("{m}M"),
        (h, m) if h < 10 => format!("{h}H {m:02}M"),
        (h, _) => format!("{h}H"),
    }
}

/// The System Stats card in view `view` from its history and the installed memory (GiB).
/// Loads chart in percent (100% / average / 0%); the Network view charts the download rate
/// against a 1-2-5 top ("2M"). CPU and GPU show their Peak card at the alert line. Pure.
pub(super) fn stats_face(
    h: &cells::StatsHistory,
    ram_gib: Option<f32>,
    view: StatsView,
) -> StatsFace {
    let s = h.last.unwrap_or_default();
    let load = |v: Option<f32>| v.filter(|v| v.is_finite()).map(|v| v.clamp(0.0, 100.0));
    let whole = |v: f32| v.clamp(0.0, 100.0).round() as u8;
    let pct =
        |v: Option<f32>| load(v).map_or_else(|| "--".to_owned(), |v| format!("{}%", whole(v)));
    let used = load(s.ram).zip(ram_gib).map(|(r, total)| total * r / 100.0);
    let used_gb = used.map_or_else(|| pct(s.ram), |u| format!("{u:.1} GB"));
    let rate = |v: Option<f64>| v.map_or_else(|| "--".to_owned(), rate_label);
    let (down, up) = s.net.map_or((None, None), |(d, u)| (Some(d), Some(u)));
    let (summary, readouts, series, peak) = match view {
        StatsView::Cpu => (
            format!("CPU {} \u{2022} RAM {used_gb}", pct(s.cpu)),
            [
                ("CPU LOAD".to_owned(), pct(s.cpu)),
                ("RAM USAGE".to_owned(), pct(s.ram)),
            ],
            &h.cpu,
            h.cpu.peak.then_some("CPU peak"),
        ),
        StatsView::Gpu => (
            format!("GPU {} \u{2022} CPU {}", pct(s.gpu), pct(s.cpu)),
            [
                ("GPU LOAD".to_owned(), pct(s.gpu)),
                ("PEAK 1 MIN".to_owned(), pct(h.gpu.max())),
            ],
            &h.gpu,
            h.gpu.peak.then_some("GPU peak"),
        ),
        StatsView::Ram => (
            match (used, ram_gib) {
                (Some(u), Some(total)) => format!("RAM {u:.1} of {total:.1} GB"),
                _ => format!("RAM {}", pct(s.ram)),
            },
            [
                ("RAM USAGE".to_owned(), pct(s.ram)),
                (
                    "USED GB".to_owned(),
                    used.map_or_else(|| "--".to_owned(), |u| format!("{u:.1}")),
                ),
            ],
            &h.ram,
            None,
        ),
        StatsView::Net => {
            let part = |name: &str, v: Option<f64>| match v {
                Some(v) => {
                    let (n, unit) = cells::rate_parts(v);
                    (format!("{name} {unit}"), n)
                }
                None => (name.to_owned(), "--".to_owned()),
            };
            (
                format!("\u{2193} {} \u{2022} \u{2191} {}", rate(down), rate(up)),
                [part("DOWN", down), part("UP", up)],
                &h.net,
                None,
            )
        }
    };
    let (bars, avg, scale) = if view == StatsView::Net {
        let top = cells::rate_scale(series.max().unwrap_or(0.0).max(series.avg().unwrap_or(0.0)));
        let of = |v: f32| whole(v / top * 100.0);
        (
            series.bars().map(|b| b.map(of)),
            series.avg().map(of),
            [
                cells::compact_rate(top),
                series.avg().map_or_else(String::new, cells::compact_rate),
                "0".to_owned(),
            ],
        )
    } else {
        let avg = series.avg().map(whole);
        (
            series.bars().map(|b| b.map(whole)),
            avg,
            [
                "100%".to_owned(),
                avg.map_or_else(String::new, |a| format!("{a}%")),
                "0%".to_owned(),
            ],
        )
    };
    StatsFace {
        view,
        peak,
        summary,
        readouts,
        bars,
        avg,
        scale,
    }
}

/// The Battery card for battery `b` (None: a PC without one). Windows gives no time to full,
/// so on the charger the meta row says "AC / PLUGGED IN"; on battery it shows the estimate,
/// or "-- / ESTIMATING" until Windows has one. The bar lights a dot per 10 % (to the nearest,
/// at least one above zero); charging, the dots already full and the lime dot taking charge.
/// Pure.
pub(super) fn battery_face(b: Option<Battery>) -> BatteryFace {
    let Some(b) = b else {
        return BatteryFace {
            alert: false,
            status: matte::Status::Plain,
            badge: "AC POWER",
            level: "AC".to_owned(),
            meta: "--".to_owned(),
            meta_label: "NO BATTERY",
            lit: 0,
            head: None,
        };
    };
    let p = b.percent.min(100);
    let alert = power_alert(Some(b));
    let (status, badge) = if alert {
        (matte::Status::Alert, "LOW POWER")
    } else if b.charging && p < 100 {
        (matte::Status::Live, "CHARGING")
    } else if b.ac && p >= 100 {
        (matte::Status::Plain, "FULL")
    } else if b.ac {
        (matte::Status::Plain, "AC POWER")
    } else {
        (matte::Status::Plain, "ON BATTERY")
    };
    let (meta, meta_label) = match (b.ac, b.secs_left) {
        (true, _) => ("AC".to_owned(), "PLUGGED IN"),
        (false, Some(s)) => (time_left(s), "REMAINING"),
        (false, None) => ("--".to_owned(), "ESTIMATING"),
    };
    let tenths = p / 10;
    let (lit, head) = if status == matte::Status::Live {
        (tenths, Some(tenths))
    } else {
        (
            crate::modules::widgets::dotmatrix::lit(f32::from(p) / 100.0, 10) as u8,
            None,
        )
    };
    BatteryFace {
        alert,
        status,
        badge,
        level: format!("{p}%"),
        meta,
        meta_label,
        lit,
        head,
    }
}

/// The World Time card at `utc` (`local`: this PC's row): a row per zone (its place
/// upper-cased), in the widget's 12 / 24-hour time (Settings › Time format; 24-hour by
/// default, like Stitch). Pure.
pub(super) fn world_face(w: &Widget, local: &LocalTime, utc: &LocalTime) -> WorldFace {
    let twelve = textclock::is_12h(&w.look).unwrap_or(false);
    WorldFace {
        rows: w
            .zones
            .iter()
            .take(MAX_ZONES)
            .map(|z| {
                let (time, night) = cells::zone_time(z, local, utc, twelve);
                WorldRow {
                    place: z.place.to_uppercase(),
                    time,
                    night,
                }
            })
            .collect(),
    }
}

/// Where the weather request stands: one is out, the last one failed, weather is on with a
/// place to ask for.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct WeatherAsk {
    pub asking: bool,
    pub failed: bool,
    pub placed: bool,
}

/// The Weather card: the forecast while there is one (the last good answer, after a failed
/// request too), else Loading while a request is out, Offline after a failure and Off with
/// weather off or no place. Temperatures in the unit chosen. Pure.
pub(super) fn weather_face(
    data: Option<&cells::WeatherNow>,
    ask: WeatherAsk,
    fahrenheit: bool,
    place: &str,
) -> WeatherFace {
    let Some(w) = data else {
        return if ask.asking {
            WeatherFace::Loading
        } else if ask.failed {
            WeatherFace::Offline
        } else if !ask.placed {
            WeatherFace::Off
        } else {
            WeatherFace::Loading
        };
    };
    let t = |c: f32| cells::temp_text(c, fahrenheit);
    WeatherFace::Live(WeatherLive {
        sky: cells::sky_of(w.code),
        temp: t(w.temp),
        hi: format!("H {}", t(w.hi)),
        lo: format!("L {}", t(w.lo)),
        place: place.to_owned(),
        condition: cells::sky(w.code).to_owned(),
        days: w
            .days
            .iter()
            .map(|d| WeatherDay {
                name: cells::weekday_short(d.weekday),
                sky: cells::sky_of(d.code),
                hi: t(d.hi),
                lo: t(d.lo),
            })
            .collect(),
    })
}

/// A reminders row's store.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RowId {
    Timed(i64),
    Untimed(i64),
}

/// `--demo --scenario bento` steps (shots) and `bentomeasure` (measure.ps1 -Bento).
pub const STEP_PIN: u8 = 1;
pub const STEP_MEDIA: u8 = 2;
pub const STEP_TIMER_START: u8 = 3;
pub const STEP_OPEN_MEDIA: u8 = 4;
pub const STEP_VOLUME: u8 = 5;
pub const STEP_TOGGLE_PLAY: u8 = 6;
pub const STEP_BACK: u8 = 7;
pub const STEP_OPEN_REMIND: u8 = 8;
pub const STEP_ADD: u8 = 9;
pub const STEP_TOGGLE: u8 = 10;
pub const STEP_ESC: u8 = 11;
pub const STEP_CLOCK_DARK: u8 = 12;
pub const STEP_CLOCK_WHITE: u8 = 13;
pub const STEP_TIMER_END: u8 = 14;
pub const STEP_RESTORE: u8 = 15;
pub const STEP_OPEN_REMIND_QUIET: u8 = 16;
pub const STEP_CLOSE: u8 = 17;
pub const STEP_CLOCK_CLEAR: u8 = 18;
pub const STEP_BATTERY_CHARGING: u8 = 19;
pub const STEP_BATTERY_LOW: u8 = 20;
pub const STEP_BATTERY_DARK: u8 = 21;
pub const STEP_TIMER_PAUSE: u8 = 22;
pub const STEP_TIMER_WHEEL: u8 = 23;
pub const STEP_TIMER_DONE: u8 = 24;
pub const STEP_TIMER_BREAK: u8 = 25;
pub const STEP_TIMER_TYPE: u8 = 26;
pub const STEP_TIMER_TYPED: u8 = 27;
pub const STEP_WORLD: u8 = 28;
pub const STEP_WORLD_WHITE: u8 = 29;
pub const STEP_WORLD_EMPTY: u8 = 30;
pub const STEP_WORLD_ADD: u8 = 31;
pub const STEP_PHOTO: u8 = 32;
pub const STEP_PHOTO_PLAIN: u8 = 33;
pub const STEP_PHOTO_MISSING: u8 = 34;
pub const STEP_PHOTO_EMPTY: u8 = 35;
pub const STEP_WEATHER: u8 = 36;
pub const STEP_WEATHER_WHITE: u8 = 37;
pub const STEP_WEATHER_LOADING: u8 = 38;
pub const STEP_WEATHER_OFFLINE: u8 = 39;
pub const STEP_WEATHER_RETRY: u8 = 40;
pub const STEP_STATS: u8 = 41;
pub const STEP_STATS_PEAK: u8 = 42;
pub const STEP_STATS_WHITE: u8 = 43;
pub const STEP_STATS_GPU: u8 = 44;
pub const STEP_STATS_NEXT: u8 = 45;
pub const STEP_PHOTO_BACK: u8 = 46;
pub const STEP_PHOTO_NEXT: u8 = 47;
pub const STEP_SETTINGS_PHOTO: u8 = 48;
pub const STEP_SETTINGS_STATS: u8 = 49;
pub const STEP_SETTINGS_CLOSE: u8 = 50;
pub const STEP_AUDIO_LIVE: u8 = 51;
pub const STEP_AUDIO_MUTE: u8 = 52;
pub const STEP_AUDIO_SILENT: u8 = 53;
pub const STEP_AUDIO_WHITE: u8 = 54;
pub const STEP_AUDIO_BLUSH: u8 = 55;
pub const STEP_CAL_BLUSH: u8 = 56;
pub const STEP_CAL_DARK: u8 = 57;
pub const STEP_CAL_WHITE: u8 = 58;
pub const STEP_CAL_EMPTY: u8 = 59;
pub const STEP_REM_DARK: u8 = 60;
pub const STEP_REM_WHITE: u8 = 61;
pub const STEP_REM_EMPTY: u8 = 62;
pub const STEP_REM_SHEET: u8 = 63;
pub const STEP_NP_PLAYING: u8 = 64;
pub const STEP_NP_PAUSED: u8 = 65;
pub const STEP_NP_IDLE: u8 = 66;
pub const STEP_NP_WHITE: u8 = 67;
pub const STEP_NP_SHEET: u8 = 68;

/// The Calendar demo's reminders, days from today: two on one day this week, then the weeks
/// after (some land next month, so its dim dots show rose marks too).
const DEMO_DAYS: [i64; 5] = [3, 3, 11, 26, 47];

/// The demo's Reminders rows (Stitch's day: one overdue, two ticked, two later, then an open
/// and a ticked untimed item: seven rows, so the sheet scrolls; titles short enough for the
/// 1x1 card), or every row ticked (the empty card). Completion dots on last
/// week's weekdays, this week's first two days and today.
fn demo_rem(all_done: bool) -> DemoRem {
    let now = platform::filetime_now();
    let min = 60 * 1000 * TICKS_PER_MS;
    let row = |id, at: i64, text: &str| ReminderRow {
        id,
        due: now + at * min,
        first: now + at * min,
        text: text.to_owned(),
    };
    let done = |id, due: Option<i64>, text: &str, ago: i64| DoneRow {
        id,
        due: due.map(|m| now + m * min),
        text: text.to_owned(),
        done: now - ago * min,
    };
    let today = App::today_number();
    let monday = today - calendar::row_of(today);
    let mut days: Vec<i64> = (monday - 7..monday - 2).collect();
    days.extend(
        [monday, monday + 1, today]
            .into_iter()
            .filter(|&d| d <= today),
    );
    days.dedup();
    let mut d = DemoRem {
        timed: vec![
            row(1, -120, "Finalize icon grid"),
            row(4, 120, "Review desk setup"),
            row(5, 240, "Export MSIX build"),
        ],
        untimed: vec![TodoRow {
            id: 6,
            text: "Water the plants".to_owned(),
        }],
        done: vec![
            done(3, Some(-30), "Sync widget tokens", 5),
            done(2, Some(-60), "Ship Pilox v2.4", 10),
            done(7, None, "Order desk lamp", 20),
        ],
        days,
        ..DemoRem::default()
    };
    if all_done {
        d.timed.clear();
        d.untimed.clear();
        d.done.insert(0, done(6, None, "Water the plants", 1));
    }
    d
}

/// The Audio Visualizer demo's levels (centre out): a bass hump falling to the highs with a
/// ripple, so the waveform reads as music (Stitch's heights 7 / 6 / 5 / 3 dots).
const AUDIO_DEMO: [u8; crate::modules::widgets::visualizer::COLUMNS] =
    [235, 200, 150, 215, 120, 175, 90, 130, 55, 30];

/// `--demo 107 --scenario bento` (ms, step): the stack pinned (the Reminders rows held in
/// memory), a Now Playing session with lyrics, the timer started (and shown running), the
/// media sheet (volume, play toggled twice), Back, the Reminders sheet (an untimed item and a
/// reminder with a time in its words added, the overdue row ticked; all in memory), Esc, the clock's three Stitch variants through the Settings commands (Obsidian
/// digital in a wheel colour, then live to White in its own ink, then the Clear dot dial at
/// 1.2x), the timer paused, the Battery card's states (charging on White, the low-power alert,
/// on battery on Obsidian), the timer reset from its badge, the picker a notch longer, the
/// length typed ("45", then Enter), a session run to its end (SESSION DONE), its break
/// started, the World Time card's states (BOG / LON / BKK on Obsidian, so one row is always
/// night and one day; then White; every zone cleared; the pill clicked and "This PC's time"
/// picked), the Photo card's states (the test picture under its date badge, the badge off
/// from the card's menu, a picked file that is gone: "Photo unavailable", no picture at all:
/// "No photo"), the Weather card's states (a six-day forecast held in memory on Obsidian, then
/// White in degrees F from the card's menu, Loading, Offline, RETRY clicked: weather is off in
/// the test settings, so the card asks for a place and nothing leaves the PC), the System
/// Stats card's states from numbers held in memory (34 % / 68 %, High Load 94 %, 34 % on
/// White, then clicked through its GPU, RAM and Network views), the test picture back with
/// "Change every" 5 min from the Photo card's menu and a click to the next picture, Settings
/// on the Photo card then the Stats card (their own rows), the Audio Visualizer's states held
/// in memory (live levels on Obsidian, MUTED from its speaker button, which in the demo never
/// touches the PC's speakers, SILENT, live on White and on Blush), the Calendar with reminder
/// days held in memory (on Blush, Obsidian and White, then on Blush with none: NO EVENTS), the
/// Reminders card's states held in memory (Stitch's day on Obsidian, then White, every row
/// ticked: "All clear for today", the 2x2 sheet scrolled a notch, closed), Now Playing's
/// states held in memory over the demo's own session (playing with its lyric line on
/// Obsidian, paused, idle with OPEN PLAYER clicked, playing on White, the 2x2 sheet with
/// the synced lyric window), the sheets again, restore (the real battery read again, the break ended, the default length, the zones, the
/// forecast dropped, the Stats card the sampler's again, the stores' reminders and days).
pub const DEMO_BENTO_STEPS: [(u64, u8); 73] = [
    (1_000, STEP_PIN),
    (3_000, STEP_MEDIA),
    (5_000, STEP_TIMER_START),
    (8_000, STEP_OPEN_MEDIA),
    (12_000, STEP_VOLUME),
    (12_500, STEP_TOGGLE_PLAY),
    (13_000, STEP_TOGGLE_PLAY),
    (16_000, STEP_BACK),
    (18_000, STEP_OPEN_REMIND),
    (20_000, STEP_ADD),
    (24_000, STEP_TOGGLE),
    (27_000, STEP_ESC),
    (29_000, STEP_CLOCK_DARK),
    (32_000, STEP_CLOCK_WHITE),
    (35_000, STEP_CLOCK_CLEAR),
    (38_000, STEP_TIMER_PAUSE),
    (39_500, STEP_BATTERY_CHARGING),
    (41_000, STEP_BATTERY_LOW),
    (42_500, STEP_BATTERY_DARK),
    (44_000, STEP_TIMER_END),
    (44_400, STEP_TIMER_WHEEL),
    (45_500, STEP_TIMER_TYPE),
    (46_800, STEP_TIMER_TYPED),
    (48_000, STEP_TIMER_DONE),
    (49_300, STEP_TIMER_BREAK),
    (50_600, STEP_WORLD),
    (51_900, STEP_WORLD_WHITE),
    (53_200, STEP_WORLD_EMPTY),
    (54_500, STEP_WORLD_ADD),
    (55_800, STEP_PHOTO),
    (57_100, STEP_PHOTO_PLAIN),
    (58_400, STEP_PHOTO_MISSING),
    (59_700, STEP_PHOTO_EMPTY),
    (61_000, STEP_WEATHER),
    (62_300, STEP_WEATHER_WHITE),
    (63_600, STEP_WEATHER_LOADING),
    (64_900, STEP_WEATHER_OFFLINE),
    (66_200, STEP_WEATHER_RETRY),
    (67_500, STEP_STATS),
    (68_800, STEP_STATS_PEAK),
    (70_100, STEP_STATS_WHITE),
    (71_400, STEP_STATS_GPU),
    (72_700, STEP_STATS_NEXT),
    (74_000, STEP_STATS_NEXT),
    (75_300, STEP_PHOTO_BACK),
    (76_600, STEP_PHOTO_NEXT),
    (77_900, STEP_SETTINGS_PHOTO),
    (79_400, STEP_SETTINGS_STATS),
    (80_900, STEP_SETTINGS_CLOSE),
    (81_900, STEP_AUDIO_LIVE),
    (83_200, STEP_AUDIO_MUTE),
    (84_500, STEP_AUDIO_SILENT),
    (85_800, STEP_AUDIO_WHITE),
    (87_100, STEP_AUDIO_BLUSH),
    (88_400, STEP_CAL_BLUSH),
    (89_700, STEP_CAL_DARK),
    (91_000, STEP_CAL_WHITE),
    (92_300, STEP_CAL_EMPTY),
    (94_000, STEP_REM_DARK),
    (95_400, STEP_REM_WHITE),
    (96_800, STEP_REM_EMPTY),
    (98_200, STEP_REM_SHEET),
    (100_000, STEP_CLOSE),
    (101_000, STEP_NP_PLAYING),
    (102_400, STEP_NP_PAUSED),
    (103_800, STEP_NP_IDLE),
    (105_200, STEP_NP_WHITE),
    (106_600, STEP_NP_SHEET),
    (108_600, STEP_CLOSE),
    (109_400, STEP_OPEN_MEDIA),
    (110_200, STEP_BACK),
    (111_000, STEP_OPEN_REMIND),
    (112_000, STEP_RESTORE),
];

/// `--demo 70 --scenario bentomeasure`: the default stack pinned (nothing playing), then
/// the Reminders and Now Playing sheets opened and closed three times; the sheet stays open
/// 24-36 s for the CPU sample.
pub const DEMO_BENTO_MEASURE_STEPS: [(u64, u8); 12] = [
    (1_000, STEP_PIN),
    (22_000, STEP_OPEN_REMIND_QUIET),
    (38_000, STEP_CLOSE),
    (42_000, STEP_OPEN_MEDIA),
    (44_000, STEP_CLOSE),
    (46_000, STEP_OPEN_REMIND_QUIET),
    (48_000, STEP_CLOSE),
    (50_000, STEP_OPEN_MEDIA),
    (52_000, STEP_CLOSE),
    (54_000, STEP_OPEN_REMIND_QUIET),
    (56_000, STEP_CLOSE),
    (68_000, STEP_RESTORE),
];

/// The demo's forecast (Stitch's New Delhi, WED to MON), its six days through every glyph
/// group the hero does not show.
fn demo_forecast() -> cells::WeatherNow {
    let day = |weekday, code, hi, lo| cells::Day {
        weekday,
        code,
        hi,
        lo,
    };
    cells::WeatherNow {
        temp: 29.6,
        code: 2,
        hi: 35.0,
        lo: 16.0,
        days: [
            day(3, 0, 31.0, 17.0),
            day(4, 3, 29.0, 15.0),
            day(5, 61, 28.0, 14.0),
            day(6, 95, 30.0, 16.0),
            day(0, 71, 27.0, 14.0),
            day(1, 45, 29.0, 15.0),
        ],
    }
}

/// The demo's Devanagari and Latin lyric lines (synced, 4 s apart).
const DEMO_LRC: &str = "[00:00.00]\u{0915}\u{0930} \u{0928}\u{093E} \u{0907}\u{0928}\u{0915}\u{093E}\u{0930}, \u{092C}\u{093E}\u{0930}-\u{092C}\u{093E}\u{0930} \u{0915}\u{0947} \u{0938}\u{093E}\u{0925}\n[00:04.00]\u{266A}\n[00:08.00]\u{0913}\u{090F}-\u{0913}\u{090F}-\u{0913}, \u{091C}\u{094B} \u{0917}\u{093E}\u{090F} \u{0926}\u{093F}\u{0932} \u{092E}\u{0947}\u{0930}\u{093E}\n[00:12.00]Evening light on the water\n[00:16.00]\u{092A}\u{0930} \u{0924}\u{0941}\u{092E} \u{0938}\u{0941}\u{0928} \u{0928}\u{093E} \u{092A}\u{093E}\u{090F} \u{0939}\u{092E}\u{093E}\u{0930}\u{0940} \u{092C}\u{093E}\u{0924}\n[00:20.00]Follow the river home\n";

impl App {
    /// The Focus timer card is pinned (its countdown is on screen).
    pub(super) fn bento_timer_shown(&self) -> bool {
        self.widgets.is_some() && self.pinned(Kind::Timer)
    }

    pub(super) fn bento_timer_state(&self) -> TimerState {
        let f = &self.modules.focus.focus;
        if f.running() {
            TimerState::Running
        } else if f.paused() {
            TimerState::Paused
        } else if self.bento.minutes.is_some() {
            TimerState::Entry
        } else if f.break_due {
            TimerState::Done
        } else {
            TimerState::Idle
        }
    }

    /// The Timer card's header and pill label now (the widget menu shows the label).
    pub(super) fn bento_timer_labels(&self) -> (&'static str, &'static str) {
        let f = &self.modules.focus.focus;
        bento::timer_labels(self.bento_timer_state(), f.brk && f.active())
    }

    fn timer_face(&self) -> TimerFace {
        let m = &self.modules.focus;
        let f = &m.focus;
        let now = self.now_ms();
        let state = self.bento_timer_state();
        let minutes = |v: Option<u32>| v.map_or_else(String::new, |v| v.to_string());
        let (time, prev, next) = match state {
            TimerState::Idle => {
                let (down, up) = focus::neighbours(m.custom_minutes);
                let picked = focus::format_secs(u64::from(m.custom_minutes) * 60);
                (picked, minutes(down), minutes(up))
            }
            TimerState::Done => (focus::format_secs(0), String::new(), String::new()),
            // The field's placeholder: the picked length in minutes.
            TimerState::Entry => (m.custom_minutes.to_string(), String::new(), String::new()),
            TimerState::Running | TimerState::Paused => {
                (f.label(now), String::new(), String::new())
            }
        };
        // The deadline moves on start, resume and +5 min; a pause keeps what was left.
        let anchor = match f.phase {
            focus::Phase::Running { end_ms, .. } => end_ms,
            focus::Phase::Paused { remaining_ms, .. } => remaining_ms,
            focus::Phase::Idle => 0,
        };
        TimerFace {
            state,
            brk: f.brk && f.active(),
            time,
            prev,
            next,
            entry: self.bento.minutes.clone(),
            progress: f.progress(now),
            left_ms: f.remaining_ms(now),
            anchor: anchor ^ (u64::from(self.bento.epoch) << 48),
        }
    }

    fn media_face(&self) -> MediaFace {
        let demo = self.bento.demo_media;
        let idle = MediaFace {
            state: MediaState::Idle,
            title: String::new(),
            artist: String::new(),
            elapsed_ms: 0,
            total_ms: 0,
            rate: 1.0,
            anchor: 0,
            live: false,
            band: String::new(),
            lyric: false,
        };
        let Some(s) = self.modules.media.snapshot() else {
            return idle;
        };
        let state = match demo.and_then(|d| d.state) {
            Some(MediaState::Idle) => return idle,
            Some(st) => st,
            None => match s.status {
                Status::Playing => MediaState::Playing,
                Status::Paused => MediaState::Paused,
                Status::Stopped => MediaState::Stopped,
            },
        };
        let now = platform::filetime_now();
        let tl = s.timeline;
        let playing = state == MediaState::Playing;
        let pos = tl.position_at(playing, now);
        let total = if tl.has_duration() {
            ((tl.end - tl.start) / TICKS_PER_MS).max(0) as u64
        } else {
            0
        };
        let elapsed = match demo.and_then(|d| d.state) {
            Some(MediaState::Paused | MediaState::Stopped) => demo.map_or(0, |d| d.held_ms),
            _ => ((pos - tl.start) / TICKS_PER_MS).max(0) as u64,
        };
        // The band: the synced line showing (empty in a gap), else the album.
        let media = &self.modules.media;
        let (band, lyric) = if media.has_synced() {
            (media.live_lyric(now).0.unwrap_or("").to_owned(), true)
        } else {
            (s.track.album.clone(), false)
        };
        MediaFace {
            state,
            title: s.track.title.clone(),
            artist: s.track.artist.clone(),
            elapsed_ms: elapsed,
            total_ms: total,
            rate: tl.rate as f32,
            anchor: tl.updated ^ tl.position ^ (state as i64),
            live: playing && !self.widgets_covered(),
            band,
            lyric,
        }
    }

    /// The Now Playing card's ring and lyric line can be seen moving: pinned, playing and the
    /// widgets not covered.
    pub(super) fn media_card_live(&self) -> bool {
        self.widgets.is_some() && self.pinned(Kind::NowPlaying) && self.media_face().live
    }

    /// Redraws the Now Playing card alone (a media event, a lyric line, a cover change): the
    /// face is rebuilt and the card writes only what differs; no other card is touched.
    pub(super) fn show_media_card(&mut self) {
        if !self.pinned(Kind::NowPlaying) {
            return;
        }
        let face = Face::Media(self.media_face());
        if let Some(layer) = self.widgets.as_mut() {
            let id = CellId::Widget(Kind::NowPlaying);
            if let Err(e) = layer.set_face(&self.shaper, id, &face) {
                log!("media: card update failed {:?}", e.code());
            }
        }
    }

    /// Arms the open Now Playing sheet's one-shot to the track's next whole second, or kills
    /// it (no sheet, paused, no length, covered).
    pub(super) fn bento_second_sync(&self) {
        let open = matches!(self.bento.sheet, Some((SheetKind::Media, _)));
        let f = open.then(|| self.media_face());
        match f.and_then(|f| media_wake(f.live && f.total_ms > 0, f.elapsed_ms, f.rate)) {
            Some(ms) => {
                window::set_timer(&self.proxy, TIMER_BENTO_SECOND, ms);
            }
            None => window::kill_timer(&self.proxy, TIMER_BENTO_SECOND),
        }
    }

    pub(super) fn on_bento_second(&mut self) {
        self.bento_sheet_refresh();
        self.bento_second_sync();
    }

    /// A fullscreen application covered the widgets or left them: the ring, the scrubber and
    /// the lyric line hold or run again from where the track stands.
    pub(super) fn bento_media_cover(&mut self) {
        self.show_media_card();
        self.bento_sheet_refresh();
        self.bento_second_sync();
        self.update_lyric();
    }

    /// The day's Reminders list now (the stores', or the demo's held in memory), how many
    /// were completed on local day `today`, and that plus every pending one.
    fn rem_rows(&self, today: i64) -> (Vec<DayRow>, usize, usize) {
        let now = platform::filetime_now();
        if let Some(d) = &self.bento.demo_rem {
            let rows = day_rows(&d.timed, &d.untimed, &d.done, now);
            let done = d.done.len();
            return (rows, done, done + d.timed.len() + d.untimed.len());
        }
        let r = &self.modules.reminders;
        // Rows read on an earlier day are no longer today's (the midnight wake redraws).
        let done: &[DoneRow] = if r.history.today == today {
            &r.history.rows
        } else {
            &[]
        };
        let rows = day_rows(&r.listed, &self.wdata.todos, done, now);
        let pending = r.total + self.wdata.todo_total;
        (rows, done.len(), done.len() + pending)
    }

    /// Today's local day number.
    fn today_number() -> i64 {
        let local = super::widgets::local_time(&time::now());
        calendar::day_number(i64::from(local.year), local.month, local.day)
    }

    /// The Reminders card for the local time `local`.
    fn reminders_face(&self, local: &LocalTime) -> RemindersFace {
        let today = calendar::day_number(i64::from(local.year), local.month, local.day);
        let (rows, done, total) = self.rem_rows(today);
        let days = match &self.bento.demo_rem {
            Some(d) => d.days.as_slice(),
            None => &self.modules.reminders.history.days,
        };
        let (lit, col) = week_dots(days, today);
        RemindersFace {
            done,
            total,
            rows: rows
                .iter()
                .skip(card_first(&rows))
                .take(bento::CARD_ROWS)
                .map(|r| RemRow {
                    title: r.title.clone(),
                    time: String::new(),
                    state: r.state,
                })
                .collect(),
            lit,
            today: col,
        }
    }

    /// The face of widget `w` now (None: not a card).
    pub(super) fn bento_face(
        &self,
        w: &Widget,
        local: &LocalTime,
        utc: &LocalTime,
    ) -> Option<Face> {
        Some(match w.kind {
            Kind::Visualizer => Face::Audio(self.audio_card_state()),
            Kind::Clock => {
                let twelve = textclock::is_12h(&w.look).unwrap_or(true);
                let [time, date, meridiem] = cells::clock_texts(local, twelve);
                Face::Clock(ClockFace {
                    analog: w.analog,
                    hour: local.hour,
                    minute: local.minute,
                    ms_in_minute: u32::from(local.second) * 1000 + u32::from(local.millis),
                    time,
                    date,
                    meridiem,
                    epoch: self.bento.epoch,
                })
            }
            Kind::Battery => Face::Battery(battery_face(self.battery)),
            Kind::Timer => Face::Timer(self.timer_face()),
            Kind::NowPlaying => Face::Media(self.media_face()),
            Kind::Reminders => Face::Reminders(self.reminders_face(local)),
            Kind::Photo => Face::Photo(self.photo_face()),
            Kind::Stats => Face::Stats(stats_face(
                &self.wdata.stats_card,
                self.wdata.ram_gib,
                w.stats_view,
            )),
            Kind::World => Face::World(world_face(w, local, utc)),
            Kind::Weather => Face::Weather(self.weather_card(w)),
            Kind::Calendar => Face::Calendar(self.calendar_face(local)),
        })
    }

    /// The Calendar card for the local time `local`: the store's reminder days, or the demo's.
    fn calendar_face(&self, local: &LocalTime) -> CalendarFace {
        let days = match &self.bento.demo_days {
            Some(d) => d.as_slice(),
            None => &self.modules.reminders.days,
        };
        calendar::face(local, days)
    }

    /// The Weather card of widget `w` now, titled with its place's name or else the
    /// coordinates.
    fn weather_card(&self, w: &Widget) -> WeatherFace {
        let s = &self.settings.weather;
        let place = match (w.place.is_empty(), s.lat, s.lon) {
            (true, Some(a), Some(o)) => cells::coords_label(a, o),
            _ => w.place.clone(),
        };
        let d = &self.wdata;
        weather_face(
            d.weather.as_ref(),
            WeatherAsk {
                asking: d.weather_asking > 0,
                failed: d.weather_failed,
                placed: s.place().is_some(),
            },
            s.fahrenheit,
            &place,
        )
    }

    /// The wake the widget timer serves for the cards: the timer's next second while it
    /// runs. None when nothing moves (Now Playing has its own wakes).
    pub(super) fn bento_wake(&self) -> Option<u32> {
        if self.pinned(Kind::Timer) {
            self.modules.focus.focus.next_label_in(self.now_ms())
        } else {
            None
        }
    }

    /// Something a card shows changed (Focus, media, reminders): faces, sheet and timer.
    pub(super) fn bento_refresh(&mut self) {
        if self.widgets.is_none() {
            return;
        }
        if self.bento.minutes.is_some()
            && (self.modules.focus.focus.active() || !self.pinned(Kind::Timer))
        {
            // A session started elsewhere, or the card went: the field closes unchanged (and
            // refreshes again without it).
            self.bento_minutes_end(false);
            return;
        }
        self.refresh_widget_texts();
        self.sync_widget_timer();
    }

    pub(super) fn bento_reminders_changed(&mut self) {
        if self.pinned(Kind::Reminders) || self.pinned(Kind::Calendar) {
            self.bento_refresh();
        }
    }

    /// A media event: the Now Playing card alone, the open sheet and its second timer.
    pub(super) fn bento_media_changed(&mut self) {
        if self.pinned(Kind::NowPlaying) {
            self.show_media_card();
            self.bento_art();
        }
        if matches!(self.bento.sheet, Some((SheetKind::Media, _))) {
            self.bento_sheet_refresh();
        }
        self.bento_second_sync();
    }

    /// The artwork on the Now Playing card and sheet (the island's surface, shared).
    pub(super) fn bento_art(&mut self) {
        let surface = if self.art_live {
            self.artwork.as_ref().and_then(|a| a.media_surface())
        } else {
            None
        };
        if let Some(layer) = self.widgets.as_ref() {
            let r = layer
                .set_card_art(CellId::Widget(Kind::NowPlaying), surface)
                .and_then(|()| layer.sheet_art(surface));
            if let Err(e) = r {
                log!("bento: art failed {:?}", e.code());
            }
        }
    }

    /// WM_TIMECHANGE, resume from sleep, display or DPI change: the clock's seconds restart
    /// from the true phase, its minute and the countdowns are read again.
    pub(super) fn bento_resync(&mut self, why: &str) {
        if self.widgets.is_none() {
            return;
        }
        self.bento.epoch = self.bento.epoch.wrapping_add(1);
        log!("bento: resync ({why})");
        self.bento_refresh();
    }

    /// The clock's face (Settings › Widgets › Clock face): the dot dial or the LED card,
    /// applied, shown and saved.
    pub(super) fn clock_face(&mut self, analog: bool) {
        if !self.settings.widgets.iter().any(|w| w.kind == Kind::Clock) {
            // Styled before it is pinned: it keeps the look.
            let mut w = Widget::new(Kind::Clock);
            w.look.enabled = false;
            self.settings.widgets.push(w);
            self.dress_new(self.settings.widgets.len() - 1);
        }
        if let Some(w) = self
            .settings
            .widgets
            .iter_mut()
            .find(|w| w.kind == Kind::Clock)
        {
            w.analog = analog;
        }
        log!("settings: clock analog={analog}");
        self.sync_widgets();
        self.widget_save(true);
    }

    // ---- the pointer -----------------------------------------------------------------------

    /// Translates a press at `p` (layer DIP) and acts on it; returns true when the press was
    /// taken (the layer's drag logic is skipped).
    pub(super) fn bento_on_press(&mut self, p: (f32, f32)) -> bool {
        let Some(layer) = self.widgets.as_ref() else {
            return false;
        };
        let sheet = layer.sheet().map(|(kind, r, rows)| {
            if r.contains(p) {
                SheetPoint::Inside(bento::sheet_hit(kind, rows, (p.0 - r.x, p.1 - r.y)))
            } else {
                SheetPoint::Outside
            }
        });
        let card = layer.hit(p).and_then(|id| {
            let CellId::Widget(k) = id else {
                return None;
            };
            let (local, shown) = layer.card_point(id, p)?;
            Some((id, bento::card_hit(k, shown, local)))
        });
        match bento_press(self.widget_editing, sheet, card) {
            BentoPress::Pass => {
                self.bento.pending = None;
                false
            }
            BentoPress::Close => {
                log!("bento: press outside the sheet");
                self.bento_close_sheet();
                true
            }
            BentoPress::Sheet(hit) => {
                match hit {
                    Some(SheetHit::Volume(v)) => {
                        self.bento.slider = Some(Slider::Volume);
                        self.bento_capture();
                        self.bento_sheet_hit(SheetHit::Volume(v));
                    }
                    Some(SheetHit::Scrub(f)) => {
                        self.bento.slider = Some(Slider::Scrub);
                        self.bento.scrub = Some(f);
                        self.bento_capture();
                    }
                    Some(h) => self.bento.pending = Some(Pending::Sheet(h)),
                    None => {}
                }
                // A click back on the sheet after the keys went elsewhere takes them again.
                if self.text_input.is_none() {
                    self.bento_open_keys();
                }
                true
            }
            BentoPress::Card(id, hit) => {
                self.bento.pending = Some(Pending::Card(id, hit));
                // A locked card never drags; an unlocked one still may (the click is dropped
                // if it does).
                self.cell_locked(id)
            }
        }
    }

    fn bento_capture(&self) {
        if let Some(w) = &self.widget_hit_win {
            window::set_capture(w);
        }
    }

    /// The pointer moved with a slider held (layer DIP).
    pub(super) fn bento_slider_to(&mut self, p: (f32, f32)) -> bool {
        let Some(slider) = self.bento.slider else {
            return false;
        };
        let Some((kind, r, rows)) = self.widgets.as_ref().and_then(|l| l.sheet()) else {
            return true;
        };
        // The slider follows x; y is clamped onto its track.
        let local = (p.0 - r.x, p.1 - r.y);
        let probe = match slider {
            Slider::Volume => (local.0, bento::VOLUME_Y),
            Slider::Scrub => (local.0, bento::SCRUB_Y),
        };
        match bento::sheet_hit(kind, rows, probe) {
            Some(SheetHit::Volume(v)) => self.bento_sheet_hit(SheetHit::Volume(v)),
            Some(SheetHit::Scrub(f)) => self.bento.scrub = Some(f),
            _ => {}
        }
        true
    }

    /// Button-up: a pending click fires (unless the press became a drag); a slider ends.
    pub(super) fn bento_button_up(&mut self, dragged: bool) {
        if let Some(s) = self.bento.slider.take() {
            window::release_capture();
            if s == Slider::Scrub {
                if let Some(f) = self.bento.scrub.take() {
                    self.bento_sheet_hit(SheetHit::Scrub(f));
                }
            }
        }
        let Some(p) = self.bento.pending.take() else {
            return;
        };
        if !click_fires(dragged) {
            log!("bento: click dropped (dragged)");
            return;
        }
        match p {
            Pending::Card(id, hit) => self.bento_card_hit(id, hit),
            Pending::Sheet(hit) => self.bento_sheet_hit(hit),
        }
    }

    /// A wheel message at `p` (layer DIP): over the idle Timer card (not while editing, where
    /// the wheel sizes cards) it steps the picker; over its open field it does nothing. True
    /// when taken.
    pub(super) fn bento_wheel(&mut self, p: (f32, f32), delta: i16) -> bool {
        // Over the open Reminders sheet: its list scrolls a row a notch.
        let sheet = self.widgets.as_ref().and_then(|l| l.sheet());
        if let Some((SheetKind::Reminders, r, _)) = sheet {
            if !r.contains(p) {
                return false;
            }
            let (steps, rest) = wheel_steps(self.bento.wheel, delta);
            self.bento.wheel = rest;
            if steps != 0 {
                let len = self.rem_rows(Self::today_number()).0.len();
                let at = self.bento.scroll as i64 - i64::from(steps);
                self.bento.scroll = bento::sheet_first(at.max(0) as usize, len);
                self.bento_sheet_refresh();
            }
            return true;
        }
        let id = CellId::Widget(Kind::Timer);
        let state = self
            .widgets
            .as_ref()
            .filter(|l| l.hit(p) == Some(id))
            .and_then(|l| l.card_point(id, p))
            .map(|(_, s)| s.timer);
        match state {
            _ if self.widget_editing => false,
            Some(TimerState::Idle) => {
                self.bento_wheel_steps(delta);
                true
            }
            Some(TimerState::Entry) => true,
            _ => false,
        }
    }

    /// A click on the picked length: the field opens with the keys (the short-lived text input
    /// at the card's centre); a click on the open field takes them back if they went elsewhere.
    fn bento_minutes_open(&mut self) {
        if self.bento.minutes.is_none() {
            self.bento.minutes = Some(String::new());
            log!("bento: timer length field");
        }
        if self.input_for != Some(InputFor::Minutes) {
            if self.text_input.is_some() {
                self.close_input();
            }
            let a = self.widget_area;
            let at = self
                .widgets
                .as_ref()
                .and_then(|l| l.rect(CellId::Widget(Kind::Timer)))
                .map(|r| {
                    (
                        a.x + ((r.x + r.w * 0.5) * a.scale) as i32,
                        a.y + ((r.y + r.h * 0.5) * a.scale) as i32,
                    )
                });
            match at.map(TextInput::open) {
                Some(Ok(t)) => {
                    self.text_input = Some(t);
                    self.input_for = Some(InputFor::Minutes);
                    log!("text: field open");
                }
                Some(Err(e)) => {
                    log!("text input failed {:?}", e.code());
                    self.bento.minutes = None;
                }
                None => self.bento.minutes = None,
            }
        }
        self.bento_refresh();
    }

    /// A key for the typed length (the text input's, or the demo's).
    pub(super) fn bento_minutes_key(&mut self, ev: TextEvent) {
        let Some(buf) = self.bento.minutes.as_mut() else {
            if self.input_for == Some(InputFor::Minutes) {
                self.close_input();
            }
            return;
        };
        match minutes_key(buf, ev) {
            MinKey::Changed => self.bento_refresh(),
            MinKey::Unchanged => {}
            MinKey::Commit => self.bento_minutes_end(true),
            MinKey::Cancel => self.bento_minutes_end(false),
        }
    }

    /// The field closes: `commit` sets the typed length (nothing typed, or zero, changes
    /// nothing), the keys' thread is joined, the card shows the picker again.
    fn bento_minutes_end(&mut self, commit: bool) {
        let Some(typed) = self.bento.minutes.take() else {
            return;
        };
        if self.input_for == Some(InputFor::Minutes) {
            self.close_input();
        }
        let m = if commit {
            focus::typed_minutes(&typed)
        } else {
            None
        };
        log!("bento: timer length {m:?} (commit={commit})");
        if let Some(m) = m {
            self.focus_cmd(FocusCmd::SetMinutes(m));
        }
        self.bento_refresh();
    }

    /// The keys closed for another field: the typed length is dropped.
    pub(super) fn bento_minutes_dropped(&mut self) {
        if self.bento.minutes.take().is_some() {
            log!("bento: timer length dropped");
            self.bento_refresh();
        }
    }

    fn bento_wheel_steps(&mut self, delta: i16) {
        let (steps, rest) = wheel_steps(self.bento.wheel, delta);
        self.bento.wheel = rest;
        let hit = if steps > 0 {
            CardHit::TimerPrev
        } else {
            CardHit::TimerNext
        };
        for _ in 0..steps.unsigned_abs() {
            self.bento_card_hit(CellId::Widget(Kind::Timer), hit);
        }
    }

    /// A card control (click or demo).
    pub(super) fn bento_card_hit(&mut self, id: CellId, hit: CardHit) {
        log!("bento: card {id:?} {hit:?}");
        match hit {
            CardHit::TimerType => self.bento_minutes_open(),
            CardHit::TimerPrimary
            | CardHit::TimerSecondary
            | CardHit::TimerPrev
            | CardHit::TimerNext => {
                if hit == CardHit::TimerPrimary && self.bento.minutes.is_some() {
                    // START SESSION while typing: the typed length, then the session.
                    self.bento_minutes_end(true);
                }
                let cmd = timer_cmd(
                    hit,
                    self.bento_timer_state(),
                    self.modules.focus.custom_minutes,
                );
                if let Some(c) = cmd {
                    self.focus_cmd(c);
                    self.bento_refresh();
                }
            }
            CardHit::Prev => self.bento_media(Command::Previous),
            CardHit::PlayPause => self.bento_media(Command::PlayPause),
            CardHit::Next => self.bento_media(Command::Next),
            CardHit::Open => {
                let kind = match id {
                    CellId::Widget(Kind::NowPlaying) => SheetKind::Media,
                    _ => SheetKind::Reminders,
                };
                self.bento_open_sheet(kind, id);
            }
            CardHit::Check(i) => {
                let rows = self.rem_rows(Self::today_number()).0;
                self.bento_toggle(card_first(&rows) + i);
            }
            // The "Add time zone" list opens once the button-up handler has returned (its
            // modal loop must not run inside it).
            CardHit::WorldAdd => {
                self.widget_active = id;
                self.world_picker = true;
                log!("bento: world picker");
            }
            CardHit::PhotoChoose => self.photo_choose(),
            CardHit::PhotoNext => self.photo_next(),
            CardHit::WeatherRetry => self.weather_ask_now(),
            CardHit::WeatherPlace => {
                self.settings_open_field(crate::render::settings_view::TextField::Place)
            }
            CardHit::StatsNext => {
                self.set_stats_view(self.stats_view().next());
                self.widget_save(true);
                self.settings_refresh();
            }
            CardHit::Mute => self.audio_mute_click(),
            CardHit::OpenPlayer => self.open_player(),
        }
    }

    /// OPEN PLAYER: the app that last played media, else Media Player (T2 tries each target
    /// quietly). The demo only logs it.
    fn open_player(&mut self) {
        if self.bento.demo_media.is_some() {
            log!("bento: open player (demo)");
            return;
        }
        log!(
            "bento: open player (last known={})",
            !self.settings.media_app.trim().is_empty()
        );
        let targets = player_targets(&self.settings.media_app);
        self.worker.send(Job::P8(P8Job::OpenFirst(targets)));
    }

    /// A new media session's source app: kept as the player OPEN PLAYER starts (saved).
    pub(super) fn media_source(&mut self, id: String) {
        let id: String = id
            .trim()
            .chars()
            .take(crate::store::settings::MAX_PATH_CHARS)
            .collect();
        if id.is_empty() || id == self.settings.media_app {
            return;
        }
        self.settings.media_app = id;
        log!("media: player remembered");
        self.widget_save(true);
    }

    /// The System Stats card's view (CPU before the card was ever pinned).
    pub(super) fn stats_view(&self) -> StatsView {
        self.settings
            .widgets
            .iter()
            .find(|w| w.kind == Kind::Stats)
            .map_or(StatsView::Cpu, |w| w.stats_view)
    }

    /// Shows view `v` on the System Stats card (its click, menu, Settings and the demo); the
    /// caller saves. Every view's minute is already measured, so its chart is full at once.
    pub(super) fn set_stats_view(&mut self, v: StatsView) {
        if let Some(w) = self
            .settings
            .widgets
            .iter_mut()
            .find(|w| w.kind == Kind::Stats)
        {
            w.stats_view = v;
        }
        log!("stats: view {v:?}");
        self.show_stats_card();
    }

    /// Edits the World clock's rows (its menu, the demo). The caller syncs and saves.
    pub(super) fn world_edit(&mut self, f: impl FnOnce(&mut Widget)) {
        let Some(w) = self
            .settings
            .widgets
            .iter_mut()
            .find(|w| w.kind == Kind::World)
        else {
            return;
        };
        f(w);
        w.sanitise();
        log!("bento: world zones {}", w.zones.len());
    }

    fn bento_media(&mut self, cmd: Command) {
        if let Some(d) = self.bento.demo_media {
            // The demo's play / pause holds the track where it stands, in memory; nothing is
            // sent to a player.
            log!("media: intent {} (demo)", cmd.name());
            if cmd == Command::PlayPause {
                let face = self.media_face();
                let state = match face.state {
                    MediaState::Playing => Some(MediaState::Paused),
                    _ => None,
                };
                self.bento.demo_media = Some(DemoMedia {
                    state,
                    held_ms: face.elapsed_ms,
                    ..d
                });
                self.bento_media_changed();
                self.update_lyric();
            }
            return;
        }
        let ctx = Ctx {
            worker: &self.worker,
        };
        log!("media: intent {}", cmd.name());
        self.modules.media.send(&ctx, cmd);
    }

    /// Ticks row `i` of the day's list, or opens it again when it is completed: through the
    /// stores (T2 answers with the new state), or in memory for the demo.
    fn bento_toggle(&mut self, i: usize) {
        let today = Self::today_number();
        let rows = self.rem_rows(today).0;
        let Some(row) = rows.get(i) else {
            return;
        };
        let done = row.state == RemState::Done;
        log!(
            "bento: reminder row {i} {}",
            if done { "reopened" } else { "done" }
        );
        if let Some(d) = self.bento.demo_rem.as_mut() {
            d.toggle(row.id, platform::filetime_now(), today);
            self.bento_refresh();
            return;
        }
        let job = match (row.id, done) {
            (RowId::Timed(id), false) => Job::Reminders(ReminderJob::Done { id }),
            (RowId::Timed(id), true) => Job::Reminders(ReminderJob::Undo { id }),
            (RowId::Untimed(id), false) => Job::Todo(TodoJob::Done(id)),
            (RowId::Untimed(id), true) => Job::Todo(TodoJob::Undo(id)),
        };
        self.worker.send(job);
    }

    /// A sheet control (click, slider or demo).
    pub(super) fn bento_sheet_hit(&mut self, hit: SheetHit) {
        if !matches!(hit, SheetHit::Volume(_)) {
            log!("bento: sheet {hit:?}");
        }
        match hit {
            SheetHit::Back => self.bento_close_sheet(),
            SheetHit::Prev => self.bento_media(Command::Previous),
            SheetHit::PlayPause => self.bento_media(Command::PlayPause),
            SheetHit::Next => self.bento_media(Command::Next),
            SheetHit::Scrub(_) | SheetHit::Device if self.bento.demo_media.is_some() => {
                log!("bento: sheet control held in memory (demo)");
            }
            SheetHit::Volume(v) if self.bento.demo_media.is_some() => {
                if let Some(d) = self.bento.demo_media.as_mut() {
                    d.volume = v;
                }
                log!("bento: demo volume {:.1}", v);
                self.bento_sheet_refresh();
            }
            SheetHit::Scrub(f) => self.media_control(crate::modules::media::Control::Scrub(f)),
            SheetHit::Volume(v) => {
                if self.volume.is_some() {
                    self.volume = self.volume.map(|mut s| {
                        s.scalar = v;
                        s
                    });
                    self.worker.send(Job::SetVolume(v));
                    self.bento_sheet_refresh();
                }
            }
            SheetHit::Device => {
                let next =
                    endpoint::next_output(self.bento.outputs.len(), self.bento.current_output);
                match next.and_then(|i| self.bento.outputs.get(i)) {
                    Some(o) => {
                        log!("bento: output device -> next");
                        self.worker.send(Job::SetOutput(o.id.clone()));
                    }
                    None => log!("bento: no other output device"),
                }
            }
            SheetHit::Field => {
                if self.text_input.is_none() {
                    self.bento_open_keys();
                }
            }
            SheetHit::Add => self.bento_add(),
            SheetHit::Check(i) => {
                let len = self.rem_rows(Self::today_number()).0.len();
                self.bento_toggle(bento::sheet_first(self.bento.scroll, len) + i);
            }
        }
    }

    /// Adds the field's text: a time in the words ("call Sam at 5pm") makes a reminder,
    /// otherwise an untimed item (the whole text). Both persist on T2 (in memory for the demo).
    fn bento_add(&mut self) {
        let text = self.bento.edit.text().trim().to_owned();
        if text.is_empty() {
            return;
        }
        let timed = match reminders::submit(&text) {
            reminders::Submit::Add { when, text } => time::due_utc(when).map(|d| (d, text)),
            _ => None,
        };
        log!(
            "bento: {} added",
            if timed.is_some() {
                "reminder"
            } else {
                "untimed item"
            }
        );
        match (self.bento.demo_rem.as_mut(), timed) {
            (Some(d), Some((due, t))) => d.add(Some(due), t),
            (Some(d), None) => d.add(None, text),
            (None, Some((due, text))) => {
                self.worker
                    .send(Job::Reminders(ReminderJob::Add { due, text }));
            }
            (None, None) => {
                self.worker.send(Job::Todo(TodoJob::Add(text)));
            }
        }
        self.bento.edit.clear();
        if self.bento.demo_rem.is_some() {
            self.bento_refresh();
        }
        self.bento_sheet_refresh();
    }

    // ---- sheets ------------------------------------------------------------------------------

    pub(super) fn bento_open_sheet(&mut self, kind: SheetKind, from: CellId) {
        let env = self.widget_env();
        window::kill_timer(&self.proxy, TIMER_BENTO_SHEET);
        let r = match self.widgets.as_mut() {
            Some(l) => l.open_sheet(&self.shaper, kind, from, &env),
            None => return,
        };
        if let Err(e) = r {
            log!("bento: sheet failed {:?}", e.code());
            return;
        }
        self.bento.sheet = Some((kind, from));
        self.bento.edit.clear();
        // The list opens where the card's rows start.
        self.bento.scroll = card_first(&self.rem_rows(Self::today_number()).0);
        log!("bento: sheet {kind:?} open");
        if kind == SheetKind::Media {
            self.worker.send(Job::AudioOutputs);
        }
        self.bento_sheet_refresh();
        self.bento_art();
        self.widget_hit_update();
        self.bento_open_keys();
        // The lyric timer and the second timer follow the open sheet.
        self.update_lyric();
        self.bento_second_sync();
    }

    /// Back, Esc, a press outside, unpinning or the layer going: the close animation starts,
    /// the keys' thread is joined, every sheet timer stops; the visuals go after the
    /// animation (or at once without motion).
    pub(super) fn bento_close_sheet(&mut self) {
        let Some((kind, _)) = self.bento.sheet.take() else {
            return;
        };
        if self.input_for == Some(InputFor::Bento) {
            self.close_input();
        }
        self.bento.slider = None;
        self.bento.pending = None;
        self.bento.outputs = Vec::new();
        self.bento.current_output = None;
        let env = self.widget_env();
        let closed = match self.widgets.as_mut() {
            Some(l) => l.close_sheet(&env),
            None => Ok(false),
        };
        match closed {
            Ok(true) if env.animate => {
                window::set_timer(
                    &self.proxy,
                    TIMER_BENTO_SHEET,
                    bento::SHEET_CLOSE_MS as u32 + 40,
                );
            }
            Ok(_) => self.on_bento_sheet_timer(),
            Err(e) => {
                log!("bento: close failed {:?}", e.code());
                self.on_bento_sheet_timer();
            }
        }
        log!("bento: sheet {kind:?} closed");
        self.widget_hit_update();
        self.update_lyric();
        self.bento_second_sync();
    }

    /// The close animation ran: the sheet's visuals go.
    pub(super) fn on_bento_sheet_timer(&mut self) {
        if self.bento.sheet.is_some() {
            return;
        }
        if let Some(l) = self.widgets.as_mut() {
            if let Err(e) = l.drop_sheet() {
                log!("bento: drop failed {:?}", e.code());
            }
        }
        log!("bento: sheet released");
    }

    /// AppEvent::Trim: a closed sheet's visuals go now.
    pub(super) fn bento_trim(&mut self) {
        if self.bento.sheet.is_none() {
            window::kill_timer(&self.proxy, TIMER_BENTO_SHEET);
            self.on_bento_sheet_timer_quiet();
        }
    }

    fn on_bento_sheet_timer_quiet(&mut self) {
        if let Some(l) = self.widgets.as_mut() {
            let _ = l.drop_sheet();
        }
    }

    /// Opens the short-lived text input that takes the sheet's keys (the Reminders field's
    /// text; Esc on either sheet), with its caret at the field.
    fn bento_open_keys(&mut self) {
        let Some((_, r, _)) = self.widgets.as_ref().and_then(|l| l.sheet()) else {
            return;
        };
        if self.text_input.is_some() && self.input_for != Some(InputFor::Bento) {
            self.close_input();
        }
        if self.text_input.is_some() {
            return;
        }
        let f = bento::field_rect();
        let a = self.widget_area;
        let x = a.x + ((r.x + f.x + 12.0) * a.scale) as i32;
        let y = a.y + ((r.y + f.y + f.h) * a.scale) as i32;
        match TextInput::open((x, y)) {
            Ok(t) => {
                self.text_input = Some(t);
                self.input_for = Some(InputFor::Bento);
                log!("text: field open");
            }
            Err(e) => log!("text input failed {:?}", e.code()),
        }
        self.bento_sheet_refresh();
    }

    /// A key for the open sheet. Esc closes the sheet; losing the focus only ends the keys'
    /// thread (the sheet stays until Back, Esc or a press outside).
    pub(super) fn bento_text(&mut self, ev: TextEvent) {
        match ev {
            TextEvent::Escape => {
                log!("bento: escape");
                self.bento_close_sheet();
                return;
            }
            TextEvent::Closed => {
                self.close_input();
                self.bento_sheet_refresh();
                return;
            }
            _ => {}
        }
        if !matches!(self.bento.sheet, Some((SheetKind::Reminders, _))) {
            return;
        }
        match self.bento.edit.apply(ev) {
            Outcome::Submit => self.bento_add(),
            Outcome::Changed => self.bento_sheet_refresh(),
            Outcome::Cancel => self.bento_close_sheet(),
            Outcome::Unchanged | Outcome::Move(_) => {}
        }
    }

    /// Redraws the open sheet from the app's state (never from the tick).
    pub(super) fn bento_sheet_refresh(&mut self) {
        let Some((kind, _)) = self.bento.sheet else {
            return;
        };
        let r = match kind {
            SheetKind::Media => {
                let face = self.media_face();
                let (lyrics, current) =
                    match self.modules.media.lyric_lines(platform::filetime_now()) {
                        Some((lines, now)) => {
                            let (first, slot) = bento::lyric_window(now, lines.len());
                            let shown: Vec<String> = lines
                                .iter()
                                .skip(first)
                                .take(SHEET_LYRICS)
                                .map(|l| l.text.clone())
                                .collect();
                            (shown, slot)
                        }
                        None => (Vec::new(), None),
                    };
                let (volume, muted) = match self.bento.demo_media {
                    Some(d) => (Some(d.volume), false),
                    None => (
                        self.volume.map(|v| v.scalar),
                        self.volume.is_some_and(|v| v.muted),
                    ),
                };
                let media = &self.modules.media;
                let d = MediaSheetData {
                    face,
                    album: media
                        .snapshot()
                        .map(|s| s.track.album.clone())
                        .unwrap_or_default(),
                    lyrics,
                    current,
                    finding: media.lyrics_status() == FetchStatus::Pending,
                    volume,
                    muted,
                    device: self
                        .bento
                        .current_output
                        .and_then(|i| self.bento.outputs.get(i))
                        .map(|o| o.name.clone())
                        .unwrap_or_default(),
                };
                match self.widgets.as_mut() {
                    Some(l) => l.sheet_media(&self.shaper, &d),
                    None => Ok(()),
                }
            }
            SheetKind::Reminders => {
                let open = self.input_for == Some(InputFor::Bento);
                let field = if open {
                    Some(self.bento.edit.with_caret())
                } else if self.bento.edit.text().is_empty() {
                    None
                } else {
                    Some(self.bento.edit.text().to_owned())
                };
                let (rows, done, total) = self.rem_rows(Self::today_number());
                self.bento.scroll = bento::sheet_first(self.bento.scroll, rows.len());
                let d = RemSheetData {
                    field,
                    rows: rows
                        .into_iter()
                        .map(|r| RemRow {
                            time: rem_time(r.due),
                            title: r.title,
                            state: r.state,
                        })
                        .collect(),
                    first: self.bento.scroll,
                    done,
                    total,
                };
                match self.widgets.as_mut() {
                    Some(l) => l.sheet_reminders(&self.shaper, &d),
                    None => Ok(()),
                }
            }
        };
        if let Err(e) = r {
            log!("bento: sheet draw failed {:?}", e.code());
        }
    }

    /// The device set or the default changed: the open Now Playing sheet reads the list again.
    pub(super) fn bento_devices_changed(&mut self) {
        if matches!(self.bento.sheet, Some((SheetKind::Media, _))) {
            self.worker.send(Job::AudioOutputs);
        }
    }

    pub(super) fn bento_outputs(&mut self, mut list: Vec<Output>, current: Option<usize>) {
        if !matches!(self.bento.sheet, Some((SheetKind::Media, _))) {
            return;
        }
        list.truncate(MAX_OUTPUTS);
        self.bento.current_output = current.filter(|&i| i < list.len());
        self.bento.outputs = list;
        self.bento_sheet_refresh();
    }

    /// The sheet's lyric list follows the lyric timer (app/media.rs update_lyric).
    pub(super) fn bento_lyrics_visible(&self) -> bool {
        matches!(self.bento.sheet, Some((SheetKind::Media, _)))
    }

    // ---- demo --------------------------------------------------------------------------------

    /// `--demo --scenario bento | bentomeasure` (the same intents the pointer makes).
    pub(super) fn demo_bento(&mut self, step: u8) {
        log!("demo bento step {step}");
        match step {
            STEP_PIN => {
                if self.widget_saved.is_none() {
                    self.widget_saved =
                        Some((self.settings.clocks.clone(), self.settings.widgets.clone()));
                }
                self.settings
                    .clocks
                    .iter_mut()
                    .for_each(|c| c.enabled = false);
                self.settings.widgets.clear();
                for k in crate::modules::widgets::grid::HOME_ORDER {
                    self.pin_toggle(k);
                }
                // The demo's reminders live in memory only (the store is the test folder's),
                // and so do its media commands and volume (no player or speaker is touched).
                self.bento.demo_rem = Some(demo_rem(false));
                self.bento.demo_media = Some(DemoMedia {
                    volume: 0.6,
                    ..DemoMedia::default()
                });
                self.sync_widgets();
                log!(
                    "bento: pinned {}",
                    self.settings
                        .widgets
                        .iter()
                        .filter(|w| w.look.enabled)
                        .count()
                );
            }
            STEP_MEDIA => self.demo_bento_media(),
            // Start, pause and the break are the pill; the paused card's reset badge ends.
            STEP_TIMER_START | STEP_TIMER_PAUSE | STEP_TIMER_BREAK => {
                self.demo_card(Kind::Timer, CardHit::TimerPrimary)
            }
            STEP_TIMER_END => self.demo_card(Kind::Timer, CardHit::TimerSecondary),
            // One notch toward the owner: a longer session.
            STEP_TIMER_WHEEL => self.bento_wheel_steps(-(NOTCH as i16)),
            // The field through a click on the picked length; the keys as the input sends them.
            STEP_TIMER_TYPE => {
                self.demo_card(Kind::Timer, CardHit::TimerType);
                for c in "45".chars() {
                    self.bento_minutes_key(TextEvent::Char(c));
                }
            }
            STEP_TIMER_TYPED => self.bento_minutes_key(TextEvent::Enter),
            STEP_TIMER_DONE => {
                // A one-minute session whose deadline is now: the real completion path runs
                // (the alert, the break offer).
                let now = self.now_ms();
                self.modules
                    .focus
                    .focus
                    .start(1, now.saturating_sub(60_000));
                log!("bento: demo session at its end");
                self.focus_refresh();
            }
            STEP_OPEN_MEDIA => self.demo_card(Kind::NowPlaying, CardHit::Open),
            // Down and back on the dots, held in memory (the speakers are never touched).
            STEP_VOLUME => {
                self.bento_sheet_hit(SheetHit::Volume(0.3));
                self.bento_sheet_hit(SheetHit::Volume(0.6));
            }
            STEP_TOGGLE_PLAY => self.bento_sheet_hit(SheetHit::PlayPause),
            STEP_BACK | STEP_CLOSE => self.bento_sheet_hit(SheetHit::Back),
            STEP_OPEN_REMIND | STEP_OPEN_REMIND_QUIET => {
                self.demo_card(Kind::Reminders, CardHit::Open)
            }
            // Typed as the input sends keys: Enter adds the untimed item, the "+" the reminder
            // (its time is in the words).
            STEP_ADD => {
                for c in "Book dentist".chars() {
                    self.bento_text(TextEvent::Char(c));
                }
                self.bento_text(TextEvent::Enter);
                for c in "Call Sam at 9pm".chars() {
                    self.bento_text(TextEvent::Char(c));
                }
                self.bento_sheet_hit(SheetHit::Add);
            }
            STEP_TOGGLE => self.bento_sheet_hit(SheetHit::Check(0)),
            STEP_NP_PLAYING | STEP_NP_PAUSED | STEP_NP_IDLE | STEP_NP_WHITE | STEP_NP_SHEET => {
                self.demo_now_playing(step)
            }
            STEP_REM_DARK | STEP_REM_WHITE | STEP_REM_EMPTY | STEP_REM_SHEET => {
                self.demo_reminders(step)
            }
            STEP_ESC => self.bento_text(TextEvent::Escape),
            STEP_CLOCK_DARK | STEP_CLOCK_WHITE | STEP_CLOCK_CLEAR => {
                // The same commands as Settings: a Style change on a shown card is the live
                // path the owner takes (the face must follow the new surface).
                let (analog, plate, paint, scale) = match step {
                    STEP_CLOCK_DARK => (false, Plate::Dark, Paint::Fixed(matte::ROSE), 1.0),
                    STEP_CLOCK_WHITE => (false, Plate::White, Paint::Fixed(textclock::WHITE), 1.0),
                    _ => (true, Plate::Clear, Paint::Fixed(textclock::WHITE), 1.2),
                };
                self.clock_face(analog);
                let id = CellId::Widget(Kind::Clock);
                for cmd in [
                    textclock::Command::Plate(plate),
                    textclock::Command::Colour(paint),
                    textclock::Command::SetScale(scale),
                ] {
                    self.widget_customise(id, cmd, false);
                }
            }
            STEP_BATTERY_CHARGING | STEP_BATTERY_LOW | STEP_BATTERY_DARK => {
                let (percent, ac, secs_left) = match step {
                    STEP_BATTERY_CHARGING => (84, true, None),
                    STEP_BATTERY_LOW => (12, false, Some(18 * 60)),
                    _ => (64, false, Some(2 * 3600 + 15 * 60)),
                };
                if step == STEP_BATTERY_DARK {
                    // Obsidian picked in Settings: the alert's surface stays, its rose goes.
                    let id = CellId::Widget(Kind::Battery);
                    self.widget_customise(id, textclock::Command::Plate(Plate::Dark), false);
                }
                log!("bento: demo battery {percent}% ac={ac}");
                self.set_battery(Some(Battery {
                    percent,
                    ac,
                    charging: ac,
                    secs_left,
                }));
            }
            STEP_WORLD => {
                // Bogotá and Bangkok are twelve hours apart all year (no summer time).
                self.world_edit(|w| {
                    w.zones = ["BOG", "LON", "BKK"]
                        .iter()
                        .filter_map(|c| zones::pick(zones::pick_of(c)?))
                        .collect()
                });
                self.sync_widgets();
                let id = CellId::Widget(Kind::World);
                self.widget_customise(id, textclock::Command::Plate(Plate::Dark), false);
            }
            STEP_WORLD_WHITE => {
                let id = CellId::Widget(Kind::World);
                self.widget_customise(id, textclock::Command::Plate(Plate::White), false);
            }
            STEP_WORLD_EMPTY => {
                self.world_edit(|w| w.zones.clear());
                self.sync_widgets();
            }
            // The pill's click, then the list's "This PC's time" (the menu itself is modal and
            // only opens from the pointer).
            STEP_WORLD_ADD => {
                self.demo_card(Kind::World, CardHit::WorldAdd);
                if std::mem::take(&mut self.world_picker) {
                    let local = platform::tray::WIDGET_ZONE_ADD_BASE + zones::PICK_LOCAL as u32;
                    self.widget_command(local);
                }
            }
            STEP_PHOTO => {
                self.bento.demo_photo = Some(self.settings.photo.clone());
                log!("bento: photo {:?}", self.photo_face());
            }
            // The test picture back, and "Change every" 5 min through the card's menu.
            STEP_PHOTO_BACK => {
                if let Some(p) = self.bento.demo_photo.clone() {
                    self.settings.photo = p;
                }
                self.photo_reload();
                self.widget_active = CellId::Widget(Kind::Photo);
                self.widget_command(platform::tray::WIDGET_PHOTO_EVERY_BASE + 1);
            }
            // A click on the picture: the next one by name in its folder.
            STEP_PHOTO_NEXT => self.demo_card(Kind::Photo, CardHit::PhotoNext),
            STEP_SETTINGS_PHOTO => self.settings_open_cell(CellId::Widget(Kind::Photo)),
            STEP_SETTINGS_STATS => self.settings_open_cell(CellId::Widget(Kind::Stats)),
            STEP_SETTINGS_CLOSE => self.settings_close(),
            // The badge's switch, as the card's menu sends it; the next step turns it back on.
            STEP_PHOTO_PLAIN | STEP_PHOTO_MISSING => {
                self.widget_active = CellId::Widget(Kind::Photo);
                self.widget_command(platform::tray::WIDGET_PHOTO_BADGE);
                if step == STEP_PHOTO_MISSING {
                    // A picked file that has since gone: T2 reads it and finds nothing.
                    self.settings.photo.push_str(".gone");
                    self.photo_reload();
                }
            }
            STEP_PHOTO_EMPTY => self.photo_demo_none(),
            STEP_WEATHER | STEP_WEATHER_WHITE | STEP_WEATHER_LOADING | STEP_WEATHER_OFFLINE => {
                self.demo_weather(step)
            }
            STEP_WEATHER_RETRY => {
                self.demo_card(Kind::Weather, CardHit::WeatherRetry);
                self.demo_weather_log();
            }
            STEP_STATS | STEP_STATS_PEAK | STEP_STATS_WHITE | STEP_STATS_GPU | STEP_STATS_NEXT => {
                self.demo_stats(step)
            }
            STEP_AUDIO_MUTE => self.demo_card(Kind::Visualizer, CardHit::Mute),
            STEP_AUDIO_LIVE | STEP_AUDIO_SILENT | STEP_AUDIO_WHITE | STEP_AUDIO_BLUSH => {
                let plate = match step {
                    STEP_AUDIO_WHITE => Plate::White,
                    STEP_AUDIO_BLUSH => Plate::Blush,
                    _ => Plate::Dark,
                };
                let id = CellId::Widget(Kind::Visualizer);
                self.widget_customise(id, textclock::Command::Plate(plate), false);
                let state = if step == STEP_AUDIO_SILENT {
                    bento::AudioState::Silent
                } else {
                    bento::AudioState::Live
                };
                self.demo_audio(Some((state, AUDIO_DEMO)));
            }
            STEP_CAL_BLUSH | STEP_CAL_DARK | STEP_CAL_WHITE | STEP_CAL_EMPTY => {
                self.demo_calendar(step)
            }
            STEP_RESTORE => {
                self.bento.demo_days = None;
                self.bento.demo_rem = None;
                self.bento.demo_media = None;
                self.demo_audio(None);
                self.wdata.weather_demo_end();
                self.set_photo_every(0);
                // The card is the sampler's again, from its next sample.
                self.wdata.stats_held = false;
                self.wdata.stats_card = cells::StatsHistory::default();
                self.wdata.ram_gib = None;
                self.set_battery(system::battery());
                self.bento_close_sheet();
                if self.modules.focus.focus.active() {
                    self.focus_cmd(FocusCmd::End);
                }
                self.focus_cmd(FocusCmd::SetMinutes(focus::DEFAULT_MINUTES));
                if let Some((clocks, widgets)) = self.widget_saved.take() {
                    self.settings.clocks = clocks;
                    self.settings.widgets = widgets;
                    self.sync_widgets();
                }
            }
            _ => {}
        }
        if let Some(r) = self.widgets.as_ref().and_then(|l| l.sheet()).map(|s| s.1) {
            let a = self.widget_area;
            log!(
                "bento: sheet rect x={} y={} w={} h={}",
                a.x + (r.x * a.scale).round() as i32,
                a.y + (r.y * a.scale).round() as i32,
                (r.w * a.scale).round() as i32,
                (r.h * a.scale).round() as i32
            );
        }
    }

    /// The Weather card's states from a forecast held in memory (the test settings keep
    /// weather off: nothing is asked of Open-Meteo). The Style and unit go through the same
    /// commands as Settings and the card's menu.
    fn demo_weather(&mut self, step: u8) {
        let id = CellId::Widget(Kind::Weather);
        match step {
            STEP_WEATHER => {
                if let Some(w) = self
                    .settings
                    .widgets
                    .iter_mut()
                    .find(|w| w.kind == Kind::Weather)
                {
                    w.place = "New Delhi".to_owned();
                }
                self.wdata.weather = Some(demo_forecast());
                self.widget_customise(id, textclock::Command::Plate(Plate::Dark), false);
            }
            STEP_WEATHER_WHITE | STEP_WEATHER_LOADING => {
                let plate = if step == STEP_WEATHER_WHITE {
                    Plate::White
                } else {
                    // A request on its way, nothing held yet.
                    let d = &mut self.wdata;
                    (d.weather, d.weather_asking) = (None, 1);
                    Plate::Dark
                };
                self.widget_customise(id, textclock::Command::Plate(plate), false);
                self.widget_active = id;
                self.widget_command(platform::tray::WIDGET_WEATHER_UNIT);
            }
            // The request failed and nothing was held: OFFLINE • RETRY.
            _ => (self.wdata.weather_asking, self.wdata.weather_failed) = (0, true),
        }
        self.refresh_widget_texts();
        self.demo_weather_log();
    }

    /// Redraws the System Stats card alone from its history (a sample, the demo): the face is
    /// rebuilt from whole percents and rate texts, and the card writes only what differs.
    pub(super) fn show_stats_card(&mut self) {
        if self.wdata.ram_gib.is_none() {
            self.wdata.ram_gib = platform::telemetry::total_ram_gib();
        }
        let face = Face::Stats(stats_face(
            &self.wdata.stats_card,
            self.wdata.ram_gib,
            self.stats_view(),
        ));
        if let Some(layer) = self.widgets.as_mut() {
            let id = CellId::Widget(Kind::Stats);
            if let Err(e) = layer.set_face(&self.shaper, id, &face) {
                log!("stats: card update failed {:?}", e.code());
            }
        }
    }

    /// The Reminders card's states from rows held in memory (the stores are never touched):
    /// Stitch's day on Obsidian, then White, every row ticked (the empty card), and the 2x2
    /// sheet scrolled a notch down its list.
    fn demo_reminders(&mut self, step: u8) {
        let id = CellId::Widget(Kind::Reminders);
        let plate = if step == STEP_REM_WHITE {
            Plate::White
        } else {
            Plate::Dark
        };
        self.bento.demo_rem = Some(demo_rem(step == STEP_REM_EMPTY));
        self.widget_customise(id, textclock::Command::Plate(plate), false);
        self.bento_refresh();
        let face = self.reminders_face(&super::widgets::local_time(&time::now()));
        log!(
            "bento: reminders {plate:?} {}/{} rows={}",
            face.done,
            face.total,
            face.rows.len()
        );
        if step == STEP_REM_SHEET {
            self.demo_card(Kind::Reminders, CardHit::Open);
            if let Some((_, r, _)) = self.widgets.as_ref().and_then(|l| l.sheet()) {
                self.bento_wheel((r.x + r.w * 0.5, r.y + r.h * 0.5), -(NOTCH as i16));
            }
            log!("bento: reminders sheet first row {}", self.bento.scroll);
        }
    }

    /// Now Playing's states held in memory over the demo's session (Baaraat, its art and
    /// lyrics; injected, as the test source has ended by then): playing on Obsidian with its
    /// lyric line, paused, idle (OPEN PLAYER clicked: logged only), playing on White, and the
    /// 2x2 sheet on Obsidian. No command reaches a player.
    fn demo_now_playing(&mut self, step: u8) {
        let id = CellId::Widget(Kind::NowPlaying);
        let plate = if step == STEP_NP_WHITE {
            Plate::White
        } else {
            Plate::Dark
        };
        self.widget_customise(id, textclock::Command::Plate(plate), false);
        if matches!(step, STEP_NP_PLAYING | STEP_NP_SHEET) {
            // A fresh window of lines (the second one current).
            self.bento.demo_media = self
                .bento
                .demo_media
                .map(|d| DemoMedia { state: None, ..d });
            self.demo_bento_media();
        }
        let held = self.media_face().elapsed_ms;
        let state = match step {
            STEP_NP_PAUSED => Some(MediaState::Paused),
            STEP_NP_IDLE => Some(MediaState::Idle),
            _ => None,
        };
        let volume = self.bento.demo_media.map_or(0.6, |d| d.volume);
        let own = self.bento.demo_media.is_some_and(|d| d.own);
        self.bento.demo_media = Some(DemoMedia {
            state,
            held_ms: held,
            volume,
            own,
        });
        self.bento_media_changed();
        self.update_lyric();
        let f = self.media_face();
        let band = if f.lyric {
            "lyric"
        } else if f.band.is_empty() {
            "none"
        } else {
            "album"
        };
        log!("bento: media {plate:?} {:?} band={band}", f.state);
        match step {
            STEP_NP_IDLE => self.demo_card(Kind::NowPlaying, CardHit::OpenPlayer),
            STEP_NP_SHEET => self.demo_card(Kind::NowPlaying, CardHit::Open),
            _ => {}
        }
    }

    /// The Calendar card on a Style with reminder days held in memory (none for the empty
    /// step); the store is never touched.
    fn demo_calendar(&mut self, step: u8) {
        let plate = match step {
            STEP_CAL_DARK => Plate::Dark,
            STEP_CAL_WHITE => Plate::White,
            _ => Plate::Blush,
        };
        let local = super::widgets::local_time(&time::now());
        let today = calendar::day_number(i64::from(local.year), local.month, local.day);
        self.bento.demo_days = Some(if step == STEP_CAL_EMPTY {
            Vec::new()
        } else {
            DEMO_DAYS.iter().map(|d| today + d).collect()
        });
        let id = CellId::Widget(Kind::Calendar);
        self.widget_customise(id, textclock::Command::Plate(plate), false);
        self.bento_refresh();
        log!(
            "bento: calendar {plate:?} footer {:?}",
            self.calendar_face(&local).footer
        );
    }

    /// The System Stats card from numbers held in memory (the sampler's samples do not reach
    /// the card meanwhile): Stitch's 34 % / 68 % on a 16.8 GB PC, the High Load card at 94 %,
    /// the first on White, then back on Obsidian clicked through GPU, RAM and Network.
    fn demo_stats(&mut self, step: u8) {
        use cells::{Stats, StatsHistory};
        let id = CellId::Widget(Kind::Stats);
        if step == STEP_STATS_NEXT {
            self.demo_card(Kind::Stats, CardHit::StatsNext);
        } else {
            let (cpu, bars) = if step == STEP_STATS_PEAK {
                (94.0, [64.0, 72.0, 80.0, 94.0, 86.0, 92.0])
            } else {
                (34.0, [46.0, 62.0, 88.0, 34.0, 68.0, 52.0])
            };
            let s = Stats {
                cpu: Some(cpu),
                gpu: Some(41.0),
                ram: Some(68.0),
                net: Some((1_200_000.0, 84_000.0)),
                ..Stats::default()
            };
            self.wdata.stats_held = true;
            self.wdata.stats_card = StatsHistory::held(s, bars, 56.0);
            self.wdata.ram_gib = Some(16.8);
            let plate = if step == STEP_STATS_WHITE {
                Plate::White
            } else {
                Plate::Dark
            };
            self.widget_customise(id, textclock::Command::Plate(plate), false);
            self.set_stats_view(StatsView::Cpu);
            if step == STEP_STATS_GPU {
                self.demo_card(Kind::Stats, CardHit::StatsNext);
            }
        }
        let f = stats_face(
            &self.wdata.stats_card,
            self.wdata.ram_gib,
            self.stats_view(),
        );
        log!(
            "bento: stats view={:?} peak={:?} readouts={:?} scale={:?} bars={:?}",
            f.view,
            f.peak,
            f.readouts,
            f.scale,
            f.bars
        );
    }

    /// The Weather card's state (never its place: that is what the owner typed).
    fn demo_weather_log(&self) {
        let state = match self
            .settings
            .widgets
            .iter()
            .find(|w| w.kind == Kind::Weather)
            .map(|w| self.weather_card(w))
        {
            Some(WeatherFace::Live(w)) => format!("Live {} days={}", w.temp, w.days.len()),
            Some(WeatherFace::Loading) => "loading".to_owned(),
            Some(WeatherFace::Offline) => "offline (retry)".to_owned(),
            Some(WeatherFace::Off) => "off (set a place)".to_owned(),
            None => "none".to_owned(),
        };
        log!("bento: weather {state}");
    }

    /// A click on card `kind`'s control, through the pointer's translation: the press at the
    /// control's centre and its button-up.
    fn demo_card(&mut self, kind: Kind, hit: CardHit) {
        let id = CellId::Widget(kind);
        if self.widgets.as_ref().is_none_or(|l| !l.is_card(id)) {
            log!("bento: demo card {kind:?} not shown");
            return;
        }
        self.bento.pending = Some(Pending::Card(id, hit));
        self.bento_button_up(false);
    }

    /// A Now Playing session in memory (a song with Devanagari lyrics and art), like the
    /// lyrics demo: the media module's own snapshot path.
    fn demo_bento_media(&mut self) {
        use crate::modules::media::timeline::{Timeline, TICKS_PER_SECOND};
        use crate::modules::media::{lrc, MediaEvent, Snapshot, Track};
        // With the test media source playing (scripts\widgets.ps1 -Bento) its session is
        // shown and only the lyrics are added; without one, a session in memory.
        let base = match self.modules.media.snapshot() {
            Some(s) => {
                log!("bento: lyrics added to the playing session");
                let pos = s.timeline.position_at(true, platform::filetime_now());
                (((pos - s.timeline.start) / TICKS_PER_MS).max(0) as u32).saturating_sub(8_000)
            }
            None => {
                self.modules.media.procedural = true;
                let snap = Snapshot {
                    track: Track {
                        title: "Baaraat".into(),
                        artist: "Ritviz & Nucleya".into(),
                        album: String::new(),
                    },
                    status: Status::Playing,
                    timeline: Timeline {
                        start: 0,
                        end: 222 * TICKS_PER_SECOND,
                        position: 93 * TICKS_PER_SECOND,
                        updated: platform::filetime_now(),
                        rate: 1.0,
                    },
                    new_track: true,
                };
                if let Some(d) = self.bento.demo_media.as_mut() {
                    d.own = true;
                }
                self.on_media(MediaEvent::Snapshot(Box::new(snap)));
                self.on_media(MediaEvent::Artwork(Some(
                    Box::new(super::media::demo_art()),
                )));
                85_000
            }
        };
        // Line times from 8 s before now, so the third line (a sung one) is current in the shots.
        let mut lines = lrc::parse(DEMO_LRC);
        for l in &mut lines {
            l.ms += base;
        }
        self.modules.media.demo_lyrics(lrc::Lyrics {
            lines,
            synced: true,
        });
        self.update_lyric();
        self.bento_media_changed();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stats_face_rounds_and_summarises() {
        use cells::{Stats, StatsHistory};
        let s = Stats {
            cpu: Some(34.4),
            ram: Some(68.0),
            net: Some((1_200_000.0, 84_000.0)),
            ..Stats::default()
        };
        let bars = [46.0, 62.0, 88.0, 34.0, 68.0, 52.0];
        let h = StatsHistory::held(s, bars, 56.0);
        let pair = |a: &str, b: &str| (a.to_owned(), b.to_owned());
        let f = stats_face(&h, Some(16.8), StatsView::Cpu);
        assert_eq!((f.view, f.peak, f.avg), (StatsView::Cpu, None, Some(56)));
        assert_eq!(f.summary, "CPU 34% \u{2022} RAM 11.4 GB");
        assert_eq!(
            f.readouts,
            [pair("CPU LOAD", "34%"), pair("RAM USAGE", "68%")]
        );
        assert_eq!(f.scale, ["100%", "56%", "0%"]);
        assert_eq!(f.bars[2], Some(88));
        // GPU: its load and the minute's peak; no GPU reading is dashes.
        let g = stats_face(&h, Some(16.8), StatsView::Gpu);
        assert_eq!(g.summary, "GPU -- \u{2022} CPU 34%");
        assert_eq!(
            g.readouts,
            [pair("GPU LOAD", "--"), pair("PEAK 1 MIN", "88%")]
        );
        // RAM: used of installed; without the total, the percent.
        let r = stats_face(&h, Some(16.8), StatsView::Ram);
        assert_eq!(r.summary, "RAM 11.4 of 16.8 GB");
        assert_eq!(
            r.readouts,
            [pair("RAM USAGE", "68%"), pair("USED GB", "11.4")]
        );
        assert_eq!(stats_face(&h, None, StatsView::Ram).summary, "RAM 68%");
        assert_eq!(
            stats_face(&h, None, StatsView::Cpu).summary,
            "CPU 34% \u{2022} RAM 68%"
        );
        // Network: rates with their units; bars against a 1-2-5 top (88 x 25 KB/s = 2.2 MB/s
        // peaks under 5M).
        let n = stats_face(&h, Some(16.8), StatsView::Net);
        assert_eq!(n.summary, "\u{2193} 1.2 MB/s \u{2022} \u{2191} 84 KB/s");
        assert_eq!(
            n.readouts,
            [pair("DOWN MB/S", "1.2"), pair("UP KB/S", "84")]
        );
        assert_eq!(n.scale, ["5M", "1.4M", "0"]);
        assert_eq!((n.bars[2], n.avg, n.peak), (Some(44), Some(28), None));
        // No sample: dashes, no bars, no line.
        let empty = stats_face(&StatsHistory::default(), Some(16.0), StatsView::Cpu);
        assert_eq!(empty.summary, "CPU -- \u{2022} RAM --");
        assert_eq!((empty.avg, empty.bars[0]), (None, None));
        assert_eq!(empty.scale[1], "");
        let quiet = stats_face(&StatsHistory::default(), None, StatsView::Net);
        assert_eq!(quiet.readouts[0], pair("DOWN", "--"));
        assert_eq!(quiet.scale, ["10K", "", "0"]);
        // A sample within the same whole percents is the same face: nothing to redraw.
        let near = Stats {
            cpu: Some(34.2),
            ..s
        };
        let held = StatsHistory::held(near, bars, 56.0);
        assert_eq!(stats_face(&held, Some(16.8), StatsView::Cpu), f);
        // Peak: on the CPU and GPU views only.
        let hot = StatsHistory::held(s, [64.0, 72.0, 80.0, 94.0, 86.0, 92.0], 56.0);
        assert_eq!(
            stats_face(&hot, None, StatsView::Cpu).peak,
            Some("CPU peak")
        );
        assert_eq!(
            stats_face(&hot, None, StatsView::Gpu).peak,
            Some("GPU peak")
        );
        assert_eq!(stats_face(&hot, None, StatsView::Ram).peak, None);
        assert_eq!(stats_face(&hot, None, StatsView::Net).peak, None);
    }

    #[test]
    fn presses_translate_to_one_intent() {
        let card = CellId::Widget(Kind::Timer);
        let play = Some((card, Some(CardHit::TimerPrimary)));
        // Edit mode only moves cards.
        assert_eq!(bento_press(true, None, play), BentoPress::Pass);
        assert_eq!(
            bento_press(false, None, play),
            BentoPress::Card(card, CardHit::TimerPrimary)
        );
        // A card without a control under the pointer: the layer's drag or select.
        assert_eq!(
            bento_press(false, None, Some((card, None))),
            BentoPress::Pass
        );
        assert_eq!(bento_press(false, None, None), BentoPress::Pass);
        // The open sheet takes every press on it; a press outside closes it and nothing else.
        assert_eq!(
            bento_press(false, Some(SheetPoint::Inside(Some(SheetHit::Back))), play),
            BentoPress::Sheet(Some(SheetHit::Back))
        );
        assert_eq!(
            bento_press(false, Some(SheetPoint::Inside(None)), None),
            BentoPress::Sheet(None)
        );
        assert_eq!(
            bento_press(false, Some(SheetPoint::Outside), play),
            BentoPress::Close
        );
        assert!(click_fires(false));
        assert!(!click_fires(true), "a drag never also clicks");
    }

    #[test]
    fn timer_controls_drive_focus() {
        use CardHit::{TimerNext as N, TimerPrev as V, TimerPrimary as P, TimerSecondary as S};
        use TimerState::{Done, Idle, Paused, Running};
        assert_eq!(timer_cmd(P, Idle, 25), Some(FocusCmd::Start(25)));
        assert_eq!(timer_cmd(P, Running, 25), Some(FocusCmd::Pause));
        assert_eq!(timer_cmd(P, Paused, 25), Some(FocusCmd::Resume));
        assert_eq!(timer_cmd(P, Done, 25), Some(FocusCmd::StartBreak));
        assert_eq!(timer_cmd(S, Running, 25), Some(FocusCmd::End));
        assert_eq!(timer_cmd(S, Paused, 25), Some(FocusCmd::End));
        assert_eq!(timer_cmd(S, Done, 25), Some(FocusCmd::Dismiss));
        assert_eq!(timer_cmd(S, Idle, 40), None, "nothing to end");
        assert_eq!(timer_cmd(V, Idle, 25), Some(FocusCmd::SetMinutes(20)));
        assert_eq!(timer_cmd(N, Idle, 25), Some(FocusCmd::SetMinutes(30)));
        assert_eq!(timer_cmd(N, Idle, 180), Some(FocusCmd::SetMinutes(180)));
        for s in [Running, Paused, Done] {
            assert_eq!(timer_cmd(N, s, 25), None, "{s:?}: no picker");
        }
        assert_eq!(timer_cmd(CardHit::Open, Idle, 25), None);
    }

    #[test]
    fn a_typed_length_takes_three_digits_and_enter() {
        let mut b = String::new();
        assert_eq!(minutes_key(&mut b, TextEvent::Char('4')), MinKey::Changed);
        assert_eq!(minutes_key(&mut b, TextEvent::Char('x')), MinKey::Unchanged);
        assert_eq!(minutes_key(&mut b, TextEvent::Char('5')), MinKey::Changed);
        assert_eq!(minutes_key(&mut b, TextEvent::Char('0')), MinKey::Changed);
        assert_eq!(
            minutes_key(&mut b, TextEvent::Char('1')),
            MinKey::Unchanged,
            "three digits at most"
        );
        assert_eq!(b, "450");
        assert_eq!(minutes_key(&mut b, TextEvent::Backspace), MinKey::Changed);
        assert_eq!(b, "45");
        assert_eq!(minutes_key(&mut b, TextEvent::Left), MinKey::Unchanged);
        assert_eq!(minutes_key(&mut b, TextEvent::Enter), MinKey::Commit);
        assert_eq!(
            minutes_key(&mut b, TextEvent::Closed),
            MinKey::Commit,
            "a click away"
        );
        assert_eq!(minutes_key(&mut b, TextEvent::Escape), MinKey::Cancel);
        b.clear();
        assert_eq!(minutes_key(&mut b, TextEvent::Backspace), MinKey::Unchanged);
        // The typing card has no picker steps of its own and never runs a Focus command:
        // its pill commits first, then starts from Idle.
        use CardHit::{TimerNext, TimerPrev, TimerPrimary, TimerSecondary};
        for h in [TimerPrimary, TimerSecondary, TimerPrev, TimerNext] {
            assert_eq!(timer_cmd(h, TimerState::Entry, 25), None, "{h:?}");
        }
    }

    #[test]
    fn the_wheel_steps_the_picker_by_whole_notches() {
        assert_eq!(wheel_steps(0, 120), (1, 0), "away: shorter");
        assert_eq!(wheel_steps(0, -240), (-2, 0), "toward: longer, two notches");
        // A touchpad's fractions add up to a notch, and the rest is kept.
        assert_eq!(wheel_steps(0, 40), (0, 40));
        assert_eq!(wheel_steps(40, 40), (0, 80));
        assert_eq!(wheel_steps(80, 60), (1, 20));
        assert_eq!(wheel_steps(20, -60), (0, -40));
        assert_eq!(wheel_steps(-100, -30), (-1, -10));
    }

    #[test]
    fn the_day_list_orders_by_first_due_and_keeps_each_store() {
        let r = |id, first: i64, text: &str| ReminderRow {
            id,
            due: first.max(500),
            first,
            text: text.into(),
        };
        let d = |id, due: Option<i64>, done| DoneRow {
            id,
            due,
            text: format!("d{id}"),
            done,
        };
        let now = 400;
        let rows = day_rows(
            &[r(1, 100, "late"), r(4, 900, "later")],
            &[TodoRow {
                id: 7,
                text: "milk".into(),
            }],
            // Newest first, as T2 sends them.
            &[d(8, None, 390), d(3, Some(300), 380), d(2, Some(200), 370)],
            now,
        );
        let got: Vec<(RowId, RemState)> = rows.iter().map(|r| (r.id, r.state)).collect();
        assert_eq!(
            got,
            [
                (RowId::Timed(1), RemState::Overdue),
                (RowId::Timed(2), RemState::Done),
                (RowId::Timed(3), RemState::Done),
                (RowId::Timed(4), RemState::Open),
                (RowId::Untimed(7), RemState::Open),
                (RowId::Untimed(8), RemState::Done),
            ]
        );
        assert_eq!(
            rows[0].due,
            Some(100),
            "a snoozed one keeps its missed time"
        );
        // The card starts a row before the first pending one, and keeps three rows.
        assert_eq!(card_first(&rows), 0);
        let ticked: Vec<DayRow> = rows.iter().skip(1).cloned().collect();
        assert_eq!(card_first(&ticked), 1);
        assert_eq!(card_first(&ticked[..3]), 0);
        assert_eq!(card_first(&[]), 0);
        let many: Vec<ReminderRow> = (0..80).map(|i| r(i, 1000 + i, "x")).collect();
        assert_eq!(day_rows(&many, &[], &[], now).len(), REM_LIST_MAX);
    }

    #[test]
    fn the_completion_dots_cover_last_week_and_this_week_to_today() {
        // 2026-12-06 is a Sunday: this week runs from Monday 2026-11-30.
        let sun = calendar::day_number(2026, 12, 6);
        let mon = calendar::day_number(2026, 11, 30);
        let (lit, col) = week_dots(&[mon - 7, mon - 3, mon, sun, sun + 1, mon - 8], sun);
        assert_eq!(col, 6);
        let want: Vec<usize> = lit
            .iter()
            .enumerate()
            .filter(|l| *l.1)
            .map(|l| l.0)
            .collect();
        assert_eq!(want, [0, 4, 7, 13], "days outside the two weeks stay unlit");
        // On a Wednesday the rest of the week is ahead: unlit even if marked.
        let wed = calendar::day_number(2026, 12, 2);
        let (lit, col) = week_dots(&[wed, wed + 1], wed);
        assert_eq!(col, 2);
        assert!(lit[9] && !lit[10]);
    }

    #[test]
    fn the_demo_rows_tick_and_reopen_in_memory() {
        let mut d = demo_rem(false);
        let today = 20_000;
        let open = d.timed.len();
        d.toggle(RowId::Timed(1), 7, today);
        assert_eq!(d.timed.len(), open - 1);
        assert_eq!(d.done[0].id, 1);
        assert!(d.days.contains(&today));
        d.toggle(RowId::Timed(1), 8, today);
        assert_eq!(d.timed.len(), open);
        d.add(None, "milk".into());
        d.add(Some(5), "early".into());
        assert_eq!(d.untimed.len(), 2);
        assert_eq!(d.timed[0].text, "early", "kept soonest first");
        assert!(
            demo_rem(true).timed.is_empty() && demo_rem(true).untimed.is_empty(),
            "the empty card: nothing pending"
        );
    }

    #[test]
    fn the_world_card_follows_its_zones_and_the_time_format() {
        let utc = LocalTime {
            year: 2026,
            month: 12,
            day: 4,
            weekday: 5,
            hour: 7,
            minute: 50,
            second: 12,
            millis: 0,
        };
        let w = Widget::new(Kind::World);
        let rows = |w: &Widget| -> Vec<(String, String, bool)> {
            world_face(w, &utc, &utc)
                .rows
                .into_iter()
                .map(|r| (r.place, r.time, r.night))
                .collect()
        };
        let row = |p: &str, t: &str, night: bool| (p.to_string(), t.to_string(), night);
        // Stitch's sheet: New York's night, London's and Tokyo's day, 24-hour time.
        assert_eq!(
            rows(&w),
            [
                row("NYC", "02:50", true),
                row("LON", "07:50", false),
                row("TYO", "16:50", false)
            ]
        );
        // Settings › Time format rewrites the hour line: 12-hour rows.
        let mut twelve = w.clone();
        twelve.look.lines[1].template = "{hh}:{min}".to_string();
        assert_eq!(rows(&twelve)[2], row("TYO", "04:50", false));
        let mut picked = w.clone();
        picked.zones = vec![zones::pick(zones::pick_of("DEL").unwrap()).unwrap()];
        assert_eq!(rows(&picked), [row("DEL", "13:20", false)]);
        // Cleared: the empty state; its pill is the card's only control.
        let mut none = w.clone();
        none.zones.clear();
        assert!(rows(&none).is_empty());
        let pill = (UNIT_MID, 127.0);
        let empty = bento::Shown::default();
        assert_eq!(
            bento::card_hit(Kind::World, empty, pill),
            Some(CardHit::WorldAdd)
        );
        assert_eq!(bento::card_hit(Kind::World, empty, (UNIT_MID, 60.0)), None);
        let full = bento::Shown {
            rows: 3,
            ..bento::Shown::default()
        };
        assert_eq!(bento::card_hit(Kind::World, full, pill), None);
        // One or two rows: the pill sits in the first free row.
        let shown = |rows| bento::Shown {
            rows,
            ..bento::Shown::default()
        };
        let hit = |rows, y| bento::card_hit(Kind::World, shown(rows), (UNIT_MID, y));
        assert_eq!(hit(1, 95.0), Some(CardHit::WorldAdd));
        assert_eq!(hit(1, 55.0), None);
        assert_eq!(hit(2, 127.0), Some(CardHit::WorldAdd));
        assert_eq!(hit(2, 95.0), None);
        let card = Some((CellId::Widget(Kind::World), Some(CardHit::WorldAdd)));
        assert_eq!(
            bento_press(false, None, card),
            BentoPress::Card(CellId::Widget(Kind::World), CardHit::WorldAdd)
        );
    }

    /// The middle of a 1x1 card, DIP.
    const UNIT_MID: f32 = bento::UNIT * 0.5;

    #[test]
    fn the_battery_card_follows_the_stitch_states() {
        let b = |percent, ac, charging, secs_left| {
            Some(Battery {
                percent,
                ac,
                charging,
                secs_left,
            })
        };
        // Charging: the dots already full, the lime dot over the one taking charge (Stitch:
        // 84 % = 8 + the head); Windows gives no time to full.
        let f = battery_face(b(84, true, true, None));
        assert_eq!(
            (f.status, f.badge, f.level.as_str()),
            (matte::Status::Live, "CHARGING", "84%")
        );
        assert_eq!((f.meta.as_str(), f.meta_label), ("AC", "PLUGGED IN"));
        assert_eq!((f.lit, f.head, f.alert), (8, Some(8), false));
        assert_eq!(battery_face(b(3, true, true, None)).head, Some(0));
        // On battery: Windows' estimate, a dot per 10 % to the nearest (one at least).
        let f = battery_face(b(64, false, false, Some(2 * 3600 + 15 * 60)));
        assert_eq!((f.status, f.badge), (matte::Status::Plain, "ON BATTERY"));
        assert_eq!((f.meta.as_str(), f.meta_label), ("2H 15M", "REMAINING"));
        assert_eq!((f.lit, f.head), (6, None));
        let f = battery_face(b(70, false, false, None));
        assert_eq!((f.meta.as_str(), f.meta_label), ("--", "ESTIMATING"));
        assert_eq!(battery_face(b(5, false, false, None)).lit, 1);
        // Low power: on battery at 20 % or less (Stitch's 12 %: one rose dot).
        let f = battery_face(b(12, false, false, Some(18 * 60)));
        assert_eq!(
            (f.alert, f.status, f.badge),
            (true, matte::Status::Alert, "LOW POWER")
        );
        assert_eq!(
            (f.level.as_str(), f.meta.as_str(), f.lit),
            ("12%", "18M", 1)
        );
        assert!(power_alert(b(20, false, false, None)));
        assert!(!power_alert(b(21, false, false, None)));
        assert!(
            !power_alert(b(5, true, true, None)),
            "on the charger: no alert"
        );
        assert!(!power_alert(None));
        // On the charger, not charging: full, or held by a charge limit.
        let f = battery_face(b(100, true, false, None));
        assert_eq!((f.badge, f.lit, f.head), ("FULL", 10, None));
        let f = battery_face(b(80, true, false, None));
        assert_eq!((f.badge, f.lit, f.head), ("AC POWER", 8, None));
        // No battery.
        let f = battery_face(None);
        assert_eq!(
            (f.badge, f.level.as_str(), f.meta_label, f.lit),
            ("AC POWER", "AC", "NO BATTERY", 0)
        );
        // The time left never outgrows the meta row.
        assert_eq!(time_left(59), "0M");
        assert_eq!(time_left(18 * 60 + 30), "18M");
        assert_eq!(time_left(3600 + 5 * 60), "1H 05M");
        assert_eq!(time_left(12 * 3600 + 40 * 60), "12H");
    }

    #[test]
    fn the_weather_card_never_flashes_offline_while_asking() {
        let ask = |asking, failed, placed| WeatherAsk {
            asking,
            failed,
            placed,
        };
        let face = |data, a| weather_face(data, a, false, "New Delhi");
        assert_eq!(face(None, ask(true, false, true)), WeatherFace::Loading);
        // A retry clears the failure and asks again: Loading, not Offline.
        assert_eq!(face(None, ask(true, true, true)), WeatherFace::Loading);
        assert_eq!(face(None, ask(false, true, true)), WeatherFace::Offline);
        assert_eq!(face(None, ask(false, false, false)), WeatherFace::Off);
        assert_eq!(face(None, ask(false, false, true)), WeatherFace::Loading);
        // The last good forecast stays up through a failed request.
        let f = demo_forecast();
        let WeatherFace::Live(live) = face(Some(&f), ask(false, true, true)) else {
            panic!("live");
        };
        assert_eq!(
            (live.temp.as_str(), live.hi.as_str(), live.lo.as_str()),
            ("30\u{00B0}", "H 35\u{00B0}", "L 16\u{00B0}")
        );
        assert_eq!(live.condition, "Partly cloudy");
        assert_eq!(live.place, "New Delhi");
        let names: Vec<&str> = live.days.iter().map(|d| d.name).collect();
        assert_eq!(names, ["WED", "THU", "FRI", "SAT", "SUN", "MON"]);
        assert_eq!(
            (live.days[0].hi.as_str(), live.days[0].lo.as_str()),
            ("31\u{00B0}", "17\u{00B0}")
        );
        // Degrees F from the same answer.
        let WeatherFace::Live(f) = weather_face(Some(&f), ask(false, false, true), true, "") else {
            panic!("live");
        };
        assert_eq!(
            (f.temp.as_str(), f.hi.as_str()),
            ("85\u{00B0}", "H 95\u{00B0}")
        );
    }

    #[test]
    fn open_player_tries_the_last_player_then_media_player() {
        assert_eq!(player_targets(""), [MEDIA_PLAYER]);
        assert_eq!(player_targets("  "), [MEDIA_PLAYER]);
        assert_eq!(
            player_targets("Spotify.exe"),
            ["Spotify.exe", r"shell:AppsFolder\Spotify.exe", MEDIA_PLAYER]
        );
        let id = "SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify";
        assert_eq!(
            player_targets(id),
            vec![format!(r"shell:AppsFolder\{id}"), MEDIA_PLAYER.to_owned()]
        );
        assert!(MEDIA_PLAYER.starts_with(r"shell:AppsFolder\Microsoft.ZuneMusic_"));
    }

    #[test]
    fn the_media_card_wakes_on_the_next_whole_second_only_while_playing() {
        assert_eq!(media_wake(false, 1_500, 1.0), None);
        assert_eq!(media_wake(true, 1_500, 1.0), Some(500));
        assert_eq!(media_wake(true, 2_000, 1.0), Some(1_000));
        assert_eq!(media_wake(true, 1_500, 2.0), Some(250));
        // Demo steps run in order and close every sheet they open before restoring.
        assert!(DEMO_BENTO_STEPS.windows(2).all(|w| w[0].0 < w[1].0));
        assert!(DEMO_BENTO_MEASURE_STEPS.windows(2).all(|w| w[0].0 < w[1].0));
        let opens = DEMO_BENTO_MEASURE_STEPS
            .iter()
            .filter(|s| matches!(s.1, STEP_OPEN_MEDIA | STEP_OPEN_REMIND_QUIET))
            .count();
        let closes = DEMO_BENTO_MEASURE_STEPS
            .iter()
            .filter(|s| s.1 == STEP_CLOSE)
            .count();
        assert_eq!((opens, closes), (5, 5));
    }
}
