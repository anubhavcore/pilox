//! Pilox Remote's System tab on T0 (Remote Phase 5B): the sampler runs while a phone shows it,
//! the CPU pill's 2 s timer runs while a phone shows Home, Apps or Transfer, the tab's
//! toggles (Mute PC, Night Light, Keep Awake) and New Reminder, and today's screen time, which
//! counts from display and lock events whether or not the remote is on. A scripted run keeps
//! stand-ins for the toggles and never adds a reminder or saves the screen time.

use std::sync::Arc;

use crate::log;
use crate::modules::deck::proto::{self, Tab as PhoneTab};
use crate::modules::deck::system::{self, SystemCmd};
use crate::modules::reminders::ReminderJob;
use crate::modules::widgets::cells::Stats;
use crate::modules::Ctx;
use crate::platform::{self, window};
use crate::worker::{Job, P8Job};

use super::App;

pub(super) const TIMER_CPU_PILL: usize = 31;
/// The CPU pill's period (docs/RULES.md §3: periodic only while what it feeds shows, ≥ 1 s).
const CPU_PILL_MS: u32 = 2000;

impl App {
    /// Which tabs the phones show: the sampler serves a phone on System, the pill's timer the
    /// phones on Home, Apps or Transfer. Called when a socket opens a tab or closes, and when
    /// the remote turns off.
    pub(super) fn deck_system_sync(&mut self) {
        let (on, pill) = match self.modules.deck.server.as_mut() {
            Some(s) => (
                s.has_tab(PhoneTab::System),
                PhoneTab::ALL
                    .into_iter()
                    .any(|t| system::pill_tab(t) && s.has_tab(t)),
            ),
            None => (false, false),
        };
        let t = &mut self.modules.deck.system;
        if on != t.on {
            t.on = on;
            if on {
                if !t.info_asked {
                    t.info_asked = true;
                    self.worker.send(Job::P8(P8Job::SystemInfo));
                }
                // Night Light has no change event: read it as the island's Controls do.
                self.modules.hud.controls_opened(&Ctx {
                    worker: &self.worker,
                });
                log!("deck: system tab open");
            } else {
                t.last = None;
                log!("deck: system tab closed");
            }
            self.update_sampler();
        }
        let t = &mut self.modules.deck.system;
        if pill != t.pill {
            t.pill = pill;
            if pill {
                t.cpu_last = platform::system::cpu_times();
                window::set_timer(&self.proxy, TIMER_CPU_PILL, CPU_PILL_MS);
            } else {
                t.cpu_last = None;
                window::kill_timer(&self.proxy, TIMER_CPU_PILL);
            }
        }
    }

    /// The pill's reading: processor use since the last one, to the phones on Home, Apps and
    /// Transfer.
    pub(super) fn on_cpu_pill_timer(&mut self) {
        let t = &mut self.modules.deck.system;
        if !t.pill {
            window::kill_timer(&self.proxy, TIMER_CPU_PILL);
            return;
        }
        let now = platform::system::cpu_times();
        let pct = t.cpu_last.zip(now).and_then(|(a, b)| system::cpu_pct(a, b));
        t.cpu_last = now;
        let (Some(pct), Some(s)) = (pct, self.modules.deck.server.as_mut()) else {
            return;
        };
        let msg: Arc<str> = Arc::from(proto::cpu(pct));
        for tab in PhoneTab::ALL.into_iter().filter(|&t| system::pill_tab(t)) {
            s.publish_tab(tab, msg.clone());
        }
    }

    /// The System tab's state to the phones on it: each sample (`sample`), a phone opening the
    /// tab, after one of its commands. Nothing is built while no phone shows it.
    pub(super) fn deck_publish_system(&mut self, sample: Option<Stats>) {
        if !self.modules.deck.system.on {
            return;
        }
        if sample.is_some() {
            self.modules.deck.system.last = sample;
        }
        let c = self.screen_clock();
        let (today_secs, session_secs) = match self.modules.deck.screen.as_mut() {
            Some(st) => (st.today_secs(c), st.session_secs(c)),
            None => (0, 0),
        };
        let scripted = self.opts.demo.is_some();
        let d = &self.modules.deck;
        let t = &d.system;
        let view = system::View {
            stats: t.last,
            ram_total: t.ram_total,
            gpu: t.gpu.clone(),
            battery: platform::system::battery().map(|b| b.level()),
            today_secs,
            session_secs,
            mute: if scripted {
                t.test_mute
            } else {
                self.volume.map(|v| v.muted)
            },
            night: if scripted {
                t.test_night
            } else {
                self.modules.hud.state.reads.night_light
            },
            awake: if scripted {
                t.test_awake
            } else {
                d.awake.is_some()
            },
        };
        let data = system::state_json(&view, self.focus_json(true));
        if let Some(s) = self.modules.deck.server.as_mut() {
            s.publish_tab(
                PhoneTab::System,
                Arc::from(proto::state(PhoneTab::System, &data)),
            );
        }
    }

    /// T2 read the GPU and RAM (once a run).
    pub(super) fn deck_system_info(&mut self, gpu: Option<(String, u64)>, ram_total: Option<u64>) {
        let t = &mut self.modules.deck.system;
        log!(
            "deck: system info gpu={} vram_mb={} ram_mb={}",
            gpu.as_ref().map_or("none", |g| g.0.as_str()),
            gpu.as_ref().map_or(0, |g| g.1 >> 20),
            ram_total.map_or(0, |r| r >> 20)
        );
        t.gpu = gpu;
        t.ram_total = ram_total;
        self.deck_publish_system(None);
    }

    /// A System tab command from a phone. Only the command's name is logged.
    pub(super) fn deck_system(&mut self, c: SystemCmd) {
        let name = c.name();
        if self.opts.demo.is_some() {
            let t = &mut self.modules.deck.system;
            match c {
                SystemCmd::Mute(on) => t.test_mute = Some(on),
                SystemCmd::NightLight(on) => t.test_night = Some(on),
                SystemCmd::KeepAwake(on) => t.test_awake = on,
                SystemCmd::Reminder { .. } => {}
            }
            log!("deck: system {name} (scripted run: not run)");
            self.deck_publish_system(None);
            return;
        }
        match c {
            SystemCmd::Mute(on) => {
                self.worker.send(Job::SetMute(on));
            }
            SystemCmd::NightLight(on) => self.modules.hud.set_night_light(
                &Ctx {
                    worker: &self.worker,
                },
                on,
            ),
            SystemCmd::KeepAwake(on) => self.deck_keep_awake(on),
            SystemCmd::Reminder { due, text } => {
                self.worker
                    .send(Job::Reminders(ReminderJob::Add { due, text }));
            }
        }
        log!("deck: system {name}");
        self.deck_publish_system(None);
    }

    fn deck_keep_awake(&mut self, on: bool) {
        let d = &mut self.modules.deck;
        if !on {
            if d.awake.take().is_some() {
                log!("deck: keep awake off");
            }
            return;
        }
        if d.awake.is_some() {
            return;
        }
        match platform::power::KeepAwake::start() {
            Ok(k) => {
                d.awake = Some(k);
                log!("deck: keep awake on");
            }
            Err(e) => log!("deck: keep awake failed {:?}", e.code()),
        }
    }

    /// The remote turned off: Keep Awake ends with it, and so do the stand-ins of a scripted
    /// run.
    pub(super) fn deck_system_off(&mut self) {
        let d = &mut self.modules.deck;
        if d.awake.take().is_some() {
            log!("deck: keep awake off (remote off)");
        }
        let t = &mut d.system;
        t.test_mute = None;
        t.test_night = None;
        t.test_awake = false;
        self.deck_system_sync();
    }

    /// The clocks screen time reads: monotonic ms, the local date, ms since local midnight.
    fn screen_clock(&self) -> system::Clock {
        let t = platform::time::now();
        system::Clock {
            mono_ms: self.now_ms(),
            day: u32::from(t.wYear) * 10_000 + u32::from(t.wMonth) * 100 + u32::from(t.wDay),
            ms_of_day: u64::from(platform::time::seconds_of_day(&t)) * 1000
                + u64::from(t.wMilliseconds),
        }
    }

    /// Screen time starts counting (Pilox starts on an unlocked desktop with a display on).
    pub(super) fn screen_start(&mut self) {
        let c = self.screen_clock();
        self.modules.deck.screen = Some(system::ScreenTime::new(c));
    }

    /// The saved total of today, once settings are read (Pilox restarted the same day).
    pub(super) fn screen_seed(&mut self) {
        let saved = self.settings.screen_time;
        if let Some(st) = self.modules.deck.screen.as_mut() {
            st.seed(saved.day, saved.secs);
        }
    }

    /// The console display turned on (or dimmed) or off.
    pub(super) fn screen_display(&mut self, on: bool) {
        self.wallpaper_rest(|r| r.display_off = !on);
        let c = self.screen_clock();
        if let Some(st) = self.modules.deck.screen.as_mut() {
            st.display(on, c);
        }
    }

    /// The session locked or unlocked; a lock saves today's total.
    pub(super) fn screen_lock(&mut self, locked: bool) {
        self.wallpaper_rest(|r| r.locked = locked);
        let c = self.screen_clock();
        if let Some(st) = self.modules.deck.screen.as_mut() {
            st.lock(locked, c);
        }
        if locked {
            self.screen_save();
        }
    }

    /// Today's total into settings.json on T2 (a lock, the exit); never in a scripted run.
    pub(super) fn screen_save(&mut self) {
        if self.opts.demo.is_some() {
            return;
        }
        let c = self.screen_clock();
        // Before settings are read a save would write the defaults over them.
        let Some(st) = self.modules.deck.screen.as_mut().filter(|st| st.seeded()) else {
            return;
        };
        let (day, secs) = st.saved(c);
        self.settings.screen_time = crate::store::settings::ScreenTimeSaved { day, secs };
        self.worker.send(Job::SaveSettings(self.settings.to_json()));
    }
}
