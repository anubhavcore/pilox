//! Pilox Remote's System tab (Remote Phase 5B): its commands, its state for the phone, the
//! screen-time counter and the processor use behind the other tabs' header pill. Pure: the app
//! feeds readings and clock values in; nothing here reads the OS.

use serde_json::{json, Value};

use crate::modules::widgets::cells::Stats;

/// The longest reminder text a phone may send, characters.
pub const MAX_REMINDER_CHARS: usize = 120;
/// `reminder/add`'s whole argument: the due time (unix ms, at most 15 digits), a space and the
/// text, at most four bytes a character.
pub const MAX_REMINDER_ARG: usize = 16 + MAX_REMINDER_CHARS * 4;
/// A reminder is due at most a year ahead, and no more than a minute in the past (the phone's
/// clock may lag the PC's a little).
const REMINDER_AHEAD_MS: i64 = 366 * 86_400_000;
const REMINDER_LATE_MS: i64 = 60_000;
/// 1601-01-01 to 1970-01-01 in 100 ns ticks (FILETIME's epoch to Unix's).
const UNIX_EPOCH_TICKS: i64 = 116_444_736_000_000_000;
/// The longest GPU name the phone shows, characters.
const MAX_GPU_CHARS: usize = 24;

/// A System tab command from a phone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SystemCmd {
    /// Mute PC on or off (the default output, as the island's volume mutes it).
    Mute(bool),
    NightLight(bool),
    /// The PC and its display stay awake until this is turned off, the remote turns off or
    /// Pilox exits.
    KeepAwake(bool),
    /// A new reminder: due (FILETIME, UTC) and its text.
    Reminder {
        due: i64,
        text: String,
    },
}

impl SystemCmd {
    /// The command's name for the log (never the reminder's text).
    pub fn name(&self) -> &'static str {
        match self {
            SystemCmd::Mute(_) => "mute",
            SystemCmd::NightLight(_) => "night-light",
            SystemCmd::KeepAwake(_) => "keep-awake",
            SystemCmd::Reminder { .. } => "reminder",
        }
    }
}

fn flag(arg: &str) -> Result<bool, u16> {
    match arg {
        "1" => Ok(true),
        "0" => Ok(false),
        _ => Err(400),
    }
}

/// `sys/mute 0|1`, `sys/night-light 0|1`, `sys/keep-awake 0|1` and `reminder/add <unix ms>
/// <text>`. `None` when `op` is not one of them, else the command, 400, 413 (text over
/// `MAX_REMINDER_CHARS`) or 422 (no time, or one in the past or over a year ahead of
/// `now_unix_ms`, the PC's clock). An empty text becomes the island's default. Pure.
pub fn system_cmd(op: &str, arg: &str, now_unix_ms: i64) -> Option<Result<SystemCmd, u16>> {
    Some(match op {
        "sys/mute" => flag(arg).map(SystemCmd::Mute),
        "sys/night-light" => flag(arg).map(SystemCmd::NightLight),
        "sys/keep-awake" => flag(arg).map(SystemCmd::KeepAwake),
        "reminder/add" => reminder(arg, now_unix_ms),
        _ => return None,
    })
}

fn reminder(arg: &str, now: i64) -> Result<SystemCmd, u16> {
    if arg.len() > MAX_REMINDER_ARG {
        return Err(413);
    }
    let (when, text) = arg.split_once(' ').unwrap_or((arg, ""));
    if when.is_empty() || when.len() > 15 || !when.bytes().all(|b| b.is_ascii_digit()) {
        return Err(422);
    }
    let due = when.parse::<i64>().map_err(|_| 422u16)?;
    if due < now - REMINDER_LATE_MS || due > now + REMINDER_AHEAD_MS {
        return Err(422);
    }
    let text = text.trim();
    if text.chars().any(char::is_control) {
        return Err(400);
    }
    if text.chars().count() > MAX_REMINDER_CHARS {
        return Err(413);
    }
    let text = if text.is_empty() {
        crate::modules::reminders::DEFAULT_TEXT
    } else {
        text
    };
    Ok(SystemCmd::Reminder {
        due: due * 10_000 + UNIX_EPOCH_TICKS,
        text: text.to_owned(),
    })
}

/// System-wide processor times from GetSystemTimes, 100 ns ticks; kernel includes idle.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CpuTimes {
    pub idle: u64,
    pub kernel: u64,
    pub user: u64,
}

/// Processor use between two readings, percent; None when no time passed between them. Pure.
pub fn cpu_pct(a: CpuTimes, b: CpuTimes) -> Option<f32> {
    let total = b.kernel.saturating_sub(a.kernel) + b.user.saturating_sub(a.user);
    let idle = b.idle.saturating_sub(a.idle);
    if total == 0 || idle > total {
        return None;
    }
    Some(((total - idle) as f64 * 100.0 / total as f64) as f32)
}

/// The GPU's name as the card shows it: "NVIDIA GeForce RTX 4060 Laptop GPU" -> "RTX 4060",
/// "AMD Radeon RX 7800 XT" -> "RX 7800 XT", "Intel(R) UHD Graphics 770" -> "UHD Graphics 770".
/// None when nothing is left. Pure.
pub fn gpu_short(desc: &str) -> Option<String> {
    let clean = desc
        .replace("(R)", "")
        .replace("(TM)", "")
        .replace("(tm)", "");
    let mut words: Vec<&str> = clean.split_whitespace().collect();
    while words
        .first()
        .is_some_and(|w| matches!(*w, "NVIDIA" | "AMD" | "Intel" | "GeForce"))
    {
        words.remove(0);
    }
    if words.len() > 2 && words[0] == "Radeon" && words[1] == "RX" {
        words.remove(0);
    }
    if words.last() == Some(&"GPU") {
        words.pop();
        if words.last() == Some(&"Laptop") {
            words.pop();
        }
    }
    let name: String = words.join(" ").chars().take(MAX_GPU_CHARS).collect();
    let name = name.trim_end().to_owned();
    (!name.is_empty()).then_some(name)
}

/// A reading of the clocks for `ScreenTime`: monotonic ms, the local date (yyyymmdd) and the ms
/// since local midnight.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Clock {
    pub mono_ms: u64,
    pub day: u32,
    pub ms_of_day: u64,
}

/// Today's screen time, counted while a display is on and the session is unlocked, from those
/// events alone (no timer). A reading on a new local date starts a new day; the part of a
/// running stretch after midnight counts for it. Pure.
#[derive(Debug)]
pub struct ScreenTime {
    day: u32,
    /// Counted today before `since`.
    done_ms: u64,
    /// Counting since this monotonic ms (a display on, the session unlocked).
    since: Option<u64>,
    display_on: bool,
    locked: bool,
    /// The last unlock (or Pilox's start).
    unlocked_at: u64,
    /// The saved total was added (once a run).
    seeded: bool,
}

impl ScreenTime {
    /// Pilox starts on an unlocked desktop with a display on.
    pub fn new(c: Clock) -> Self {
        Self {
            day: c.day,
            done_ms: 0,
            since: Some(c.mono_ms),
            display_on: true,
            locked: false,
            unlocked_at: c.mono_ms,
            seeded: false,
        }
    }

    fn roll(&mut self, c: Clock) {
        if c.day == self.day {
            return;
        }
        self.day = c.day;
        self.done_ms = 0;
        if let Some(s) = self.since {
            // Only what ran after midnight belongs to the new day.
            self.since = Some(s.max(c.mono_ms.saturating_sub(c.ms_of_day)));
        }
    }

    fn set(&mut self, display_on: bool, locked: bool, c: Clock) {
        self.roll(c);
        if let Some(s) = self.since.take() {
            self.done_ms += c.mono_ms.saturating_sub(s);
        }
        if self.locked && !locked {
            self.unlocked_at = c.mono_ms;
        }
        self.display_on = display_on;
        self.locked = locked;
        if display_on && !locked {
            self.since = Some(c.mono_ms);
        }
    }

    /// The console display turned on (dimmed counts as on) or off.
    pub fn display(&mut self, on: bool, c: Clock) {
        self.set(on, self.locked, c);
    }

    /// The session locked or unlocked.
    pub fn lock(&mut self, locked: bool, c: Clock) {
        self.set(self.display_on, locked, c);
    }

    /// Adds the total saved earlier today (Pilox restarted); a total from another day, or a
    /// second seed, is ignored.
    pub fn seed(&mut self, day: u32, secs: u64) {
        if !self.seeded && day == self.day {
            self.done_ms += secs.saturating_mul(1000);
        }
        self.seeded = true;
    }

    /// Settings were read (seeded): only then may the total be saved over them.
    pub fn seeded(&self) -> bool {
        self.seeded
    }

    pub fn today_secs(&mut self, c: Clock) -> u64 {
        self.roll(c);
        (self.done_ms + self.since.map_or(0, |s| c.mono_ms.saturating_sub(s))) / 1000
    }

    /// Time since the last unlock; 0 while locked.
    pub fn session_secs(&self, c: Clock) -> u64 {
        if self.locked {
            0
        } else {
            c.mono_ms.saturating_sub(self.unlocked_at) / 1000
        }
    }

    /// (day, today's seconds) to save.
    pub fn saved(&mut self, c: Clock) -> (u32, u64) {
        let secs = self.today_secs(c);
        (self.day, secs)
    }
}

/// The System tab on T0.
#[derive(Debug, Default)]
pub struct SystemTab {
    /// A phone shows the System tab: the sampler runs for it, once a second.
    pub on: bool,
    /// A phone shows Home, Apps or Transfer: the CPU pill's 2 s timer runs.
    pub pill: bool,
    /// The pill's previous processor times (the next reading is measured from them).
    pub cpu_last: Option<CpuTimes>,
    /// The sampler's last reading while a phone shows the tab.
    pub last: Option<Stats>,
    /// T2 was asked for the GPU and RAM (once a run).
    pub info_asked: bool,
    pub gpu: Option<(String, u64)>,
    pub ram_total: Option<u64>,
    /// A scripted run's stand-ins: its toggles change these, never the PC.
    pub test_mute: Option<bool>,
    pub test_night: Option<bool>,
    pub test_awake: bool,
}

/// The tabs whose header shows the CPU pill. Pure.
pub fn pill_tab(tab: super::proto::Tab) -> bool {
    use super::proto::Tab;
    matches!(tab, Tab::Home | Tab::Apps | Tab::Transfer)
}

/// What the System tab shows, as the app read it.
#[derive(Debug, Default)]
pub struct View {
    /// The sampler's last reading (CPU, GPU, RAM percent, network rates, thread count).
    pub stats: Option<Stats>,
    pub ram_total: Option<u64>,
    /// The GPU's short name and dedicated memory, bytes (0 for a GPU that shares RAM).
    pub gpu: Option<(String, u64)>,
    /// Percent and on the charger.
    pub battery: Option<(u8, bool)>,
    pub today_secs: u64,
    pub session_secs: u64,
    pub mute: Option<bool>,
    pub night: Option<bool>,
    pub awake: bool,
}

fn tenth(v: Option<f32>) -> Value {
    match v.filter(|v| v.is_finite()) {
        Some(v) => json!((f64::from(v) * 10.0).round() / 10.0),
        None => Value::Null,
    }
}

/// The System tab's state; `focus` is the Home tab's Focus object (the Timer row). Pure.
pub fn state_json(v: &View, focus: Value) -> String {
    let s = v.stats.unwrap_or_default();
    let ram_used = match (s.ram.filter(|r| r.is_finite()), v.ram_total) {
        (Some(pct), Some(total)) => json!((f64::from(pct) / 100.0 * total as f64).round() as u64),
        _ => Value::Null,
    };
    json!({
        "cpu": { "pct": tenth(s.cpu), "threads": s.threads },
        "ram": { "pct": tenth(s.ram), "used": ram_used, "total": v.ram_total },
        "gpu": {
            "pct": tenth(s.gpu),
            "name": v.gpu.as_ref().map(|g| g.0.as_str()),
            "vram": v.gpu.as_ref().map(|g| g.1).filter(|&b| b > 0),
        },
        "bat": v.battery.map(|(pct, ac)| json!({ "pct": pct, "plugged": ac })),
        "net": s.net
            .filter(|(d, u)| d.is_finite() && u.is_finite())
            .map(|(d, u)| json!({ "down": d.round().max(0.0), "up": u.round().max(0.0) })),
        "screen": { "today": v.today_secs, "session": v.session_secs },
        "mute": v.mute,
        "night": v.night,
        "awake": v.awake,
        "focus": focus,
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_765_800_000_000;

    #[test]
    fn the_pill_shows_on_home_apps_and_transfer() {
        use super::super::proto::Tab;
        let on: Vec<Tab> = Tab::ALL.into_iter().filter(|&t| pill_tab(t)).collect();
        assert_eq!(on, [Tab::Home, Tab::Apps, Tab::Transfer]);
    }

    #[test]
    fn toggles_take_a_flag_and_nothing_else() {
        assert_eq!(
            system_cmd("sys/mute", "1", NOW),
            Some(Ok(SystemCmd::Mute(true)))
        );
        assert_eq!(
            system_cmd("sys/night-light", "0", NOW),
            Some(Ok(SystemCmd::NightLight(false)))
        );
        assert_eq!(
            system_cmd("sys/keep-awake", "1", NOW),
            Some(Ok(SystemCmd::KeepAwake(true)))
        );
        for bad in ["", "2", "true", " 1", "01"] {
            assert_eq!(system_cmd("sys/mute", bad, NOW), Some(Err(400)), "{bad:?}");
        }
        assert_eq!(system_cmd("sys/dnd", "1", NOW), None);
        assert_eq!(system_cmd("mute", "", NOW), None);
    }

    #[test]
    fn a_reminder_needs_a_time_in_range() {
        let ok = system_cmd("reminder/add", &format!("{} Call mum", NOW + 600_000), NOW);
        assert_eq!(
            ok,
            Some(Ok(SystemCmd::Reminder {
                due: (NOW + 600_000) * 10_000 + UNIX_EPOCH_TICKS,
                text: "Call mum".into()
            }))
        );
        for no_time in [
            "",
            "Call mum",
            " Call mum",
            "-5 x",
            "12a x",
            "1234567890123456 x",
        ] {
            assert_eq!(
                system_cmd("reminder/add", no_time, NOW),
                Some(Err(422)),
                "{no_time:?}"
            );
        }
        let at = |ms: i64| system_cmd("reminder/add", &format!("{ms} x"), NOW);
        assert_eq!(at(NOW - REMINDER_LATE_MS - 1), Some(Err(422)), "past");
        assert!(matches!(at(NOW - REMINDER_LATE_MS), Some(Ok(_))));
        assert!(matches!(at(NOW + REMINDER_AHEAD_MS), Some(Ok(_))));
        assert_eq!(at(NOW + REMINDER_AHEAD_MS + 1), Some(Err(422)), "too far");
        // Text: trimmed, default when empty, no control characters, capped.
        let text = |t: &str| match system_cmd("reminder/add", &format!("{NOW} {t}"), NOW) {
            Some(Ok(SystemCmd::Reminder { text, .. })) => Ok(text),
            Some(Ok(_)) | None => Err(0),
            Some(Err(c)) => Err(c),
        };
        assert_eq!(text("  Stretch  "), Ok("Stretch".into()));
        assert_eq!(text(""), Ok(crate::modules::reminders::DEFAULT_TEXT.into()));
        assert_eq!(
            system_cmd("reminder/add", &NOW.to_string(), NOW).map(|r| r.is_ok()),
            Some(true),
            "a time alone is enough"
        );
        assert_eq!(text("a\nb"), Err(400));
        assert_eq!(
            text(&"é".repeat(MAX_REMINDER_CHARS)),
            Ok("é".repeat(MAX_REMINDER_CHARS))
        );
        assert_eq!(text(&"a".repeat(MAX_REMINDER_CHARS + 1)), Err(413));
        assert_eq!(text(&"a".repeat(MAX_REMINDER_ARG)), Err(413));
    }

    #[test]
    fn cpu_use_comes_from_two_readings() {
        let a = CpuTimes {
            idle: 1_000,
            kernel: 1_500,
            user: 500,
        };
        // 1000 ticks passed, 250 of them idle: 75 % busy.
        let b = CpuTimes {
            idle: 1_250,
            kernel: 2_200,
            user: 800,
        };
        assert_eq!(cpu_pct(a, b), Some(75.0));
        assert_eq!(cpu_pct(a, a), None, "no time passed");
        let bad = CpuTimes { idle: 9_000, ..b };
        assert_eq!(cpu_pct(a, bad), None, "idle over the total");
        assert_eq!(cpu_pct(b, a), None, "backwards");
    }

    #[test]
    fn gpu_names_are_short() {
        let n = |s: &str| gpu_short(s);
        assert_eq!(
            n("NVIDIA GeForce RTX 4060 Laptop GPU").as_deref(),
            Some("RTX 4060")
        );
        assert_eq!(n("NVIDIA GeForce GTX 1650").as_deref(), Some("GTX 1650"));
        assert_eq!(n("AMD Radeon RX 7800 XT").as_deref(), Some("RX 7800 XT"));
        assert_eq!(
            n("AMD Radeon(TM) Graphics").as_deref(),
            Some("Radeon Graphics")
        );
        assert_eq!(
            n("Intel(R) UHD Graphics 770").as_deref(),
            Some("UHD Graphics 770")
        );
        assert_eq!(
            n("Intel(R) Iris(R) Xe Graphics").as_deref(),
            Some("Iris Xe Graphics")
        );
        assert_eq!(
            n("NVIDIA RTX A2000 8GB Laptop GPU").as_deref(),
            Some("RTX A2000 8GB")
        );
        assert_eq!(n("  NVIDIA  "), None);
        assert_eq!(n(""), None);
        assert!(n(&"x".repeat(80)).is_some_and(|s| s.chars().count() == MAX_GPU_CHARS));
    }

    fn at(mono_ms: u64, day: u32, ms_of_day: u64) -> Clock {
        Clock {
            mono_ms,
            day,
            ms_of_day,
        }
    }

    #[test]
    fn screen_time_counts_only_unlocked_with_a_display_on() {
        let mut t = ScreenTime::new(at(0, 20261215, 36_000_000));
        assert_eq!(t.today_secs(at(60_000, 20261215, 36_060_000)), 60);
        t.display(false, at(60_000, 20261215, 36_060_000));
        assert_eq!(
            t.today_secs(at(600_000, 20261215, 36_600_000)),
            60,
            "display off"
        );
        t.display(true, at(600_000, 20261215, 36_600_000));
        t.lock(true, at(630_000, 20261215, 36_630_000));
        assert_eq!(
            t.session_secs(at(640_000, 20261215, 36_640_000)),
            0,
            "locked"
        );
        // Display on while locked (the lock screen) is not screen time.
        t.display(true, at(650_000, 20261215, 36_650_000));
        assert_eq!(t.today_secs(at(700_000, 20261215, 36_700_000)), 90);
        t.lock(false, at(700_000, 20261215, 36_700_000));
        assert_eq!(t.today_secs(at(710_000, 20261215, 36_710_000)), 100);
        assert_eq!(t.session_secs(at(710_000, 20261215, 36_710_000)), 10);
        assert_eq!(t.saved(at(710_000, 20261215, 36_710_000)), (20261215, 100));
    }

    #[test]
    fn screen_time_starts_over_at_midnight() {
        // Counting from 23:59:00; read at 00:01:00 the next day: only the minute after midnight.
        let mut t = ScreenTime::new(at(1_000, 20261215, 86_340_000));
        assert_eq!(t.today_secs(at(121_000, 20261216, 60_000)), 60);
        assert_eq!(t.saved(at(121_000, 20261216, 60_000)), (20261216, 60));
        // A stretch that ended before midnight leaves nothing for the new day.
        let mut u = ScreenTime::new(at(0, 20261215, 86_000_000));
        u.display(false, at(100_000, 20261215, 86_100_000));
        assert_eq!(u.today_secs(at(500_000, 20261216, 100_000)), 0);
        u.display(true, at(500_000, 20261216, 100_000));
        assert_eq!(u.today_secs(at(530_000, 20261216, 130_000)), 30);
    }

    #[test]
    fn a_saved_total_seeds_today_once() {
        let mut t = ScreenTime::new(at(0, 20261215, 0));
        t.seed(20261215, 3_600);
        t.seed(20261215, 3_600);
        assert_eq!(t.today_secs(at(10_000, 20261215, 10_000)), 3_610);
        let mut u = ScreenTime::new(at(0, 20261215, 0));
        u.seed(20261214, 3_600);
        assert_eq!(
            u.today_secs(at(10_000, 20261215, 10_000)),
            10,
            "yesterday's total"
        );
    }

    #[test]
    fn the_state_carries_every_card() {
        let v = View {
            stats: Some(Stats {
                cpu: Some(23.44),
                gpu: None,
                ram: Some(50.0),
                net: Some((1_234.4, 56.6)),
                threads: Some(3_120),
                ..Stats::default()
            }),
            ram_total: Some(16_000_000_000),
            gpu: Some(("RTX 4060".into(), 8_589_934_592)),
            battery: Some((84, true)),
            today_secs: 15_120,
            session_secs: 3_600,
            mute: Some(false),
            night: None,
            awake: true,
        };
        let s: Value = serde_json::from_str(&state_json(&v, json!({ "active": false }))).unwrap();
        assert_eq!(s["cpu"], json!({ "pct": 23.4, "threads": 3120 }));
        assert_eq!(
            s["ram"],
            json!({ "pct": 50.0, "used": 8_000_000_000u64, "total": 16_000_000_000u64 })
        );
        assert_eq!(
            s["gpu"],
            json!({ "pct": null, "name": "RTX 4060", "vram": 8_589_934_592u64 })
        );
        assert_eq!(s["bat"], json!({ "pct": 84, "plugged": true }));
        assert_eq!(s["net"], json!({ "down": 1234.0, "up": 57.0 }));
        assert_eq!(s["screen"], json!({ "today": 15120, "session": 3600 }));
        assert_eq!(
            (s["mute"].clone(), s["night"].clone(), s["awake"].clone()),
            (json!(false), Value::Null, json!(true))
        );
        assert_eq!(s["focus"]["active"], json!(false));
        // Nothing read yet: every reading null, no made-up zero.
        let empty: Value =
            serde_json::from_str(&state_json(&View::default(), Value::Null)).unwrap();
        assert_eq!(empty["cpu"], json!({ "pct": null, "threads": null }));
        assert_eq!(empty["ram"]["used"], Value::Null);
        assert_eq!(
            empty["gpu"],
            json!({ "pct": null, "name": null, "vram": null })
        );
        assert_eq!(
            (empty["bat"].clone(), empty["net"].clone()),
            (Value::Null, Value::Null)
        );
    }
}
