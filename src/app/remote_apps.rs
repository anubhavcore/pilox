//! Pilox Remote's Apps tab on T0 (Remote Phase 4A): its lifecycle, state and commands.
//!
//! Everything here exists only while a Remote socket has the Apps tab open: the first such
//! phone starts the per-app mixer on T2 and reads the outputs, pinned apps' icons and running
//! state; the last one leaving (another tab, a closed or hidden page, the Remote off) stops
//! the mixer and drops every list and icon. Commands arrive already checked against the index
//! the PC published (`deck::apps::AppsIndex`), so they only ever name the PC's own entries.

use std::sync::atomic::Ordering;
use std::sync::Arc;

use crate::log;
use crate::modules::capture::CaptureKind;
use crate::modules::deck::apps::{self, AppWindow, AppsCmd, AppsIndex, Macro, MixerApp, MAX_ICONS};
use crate::modules::deck::mixer::{MixerEvent, MixerJob};
use crate::modules::deck::proto::{self, Tab as PhoneTab};
use crate::platform::appbar;
use crate::platform::endpoint::Output;
use crate::platform::window;
use crate::store::settings::{LaunchItem, MAX_LAUNCHER};
use crate::worker::{Job, P8Job};

use super::focus::FocusCmd;
use super::App;

/// One re-read of the open windows and running apps after window changes settle (shell hook
/// messages come in bursts), and after a launch from the phone had time to start.
pub(super) const TIMER_APPS_REFRESH: usize = 30;
const SETTLE_MS: u32 = 600;
const RUNNING_AFTER_LAUNCH_MS: u32 = 2500;

impl App {
    /// Starts or stops the Apps tab's data with its first or last phone. Called after every
    /// socket opens, closes or changes tab, and when the Remote turns off.
    pub(super) fn deck_apps_sync(&mut self) {
        let want = self
            .modules
            .deck
            .server
            .as_mut()
            .is_some_and(|s| s.has_tab(PhoneTab::Apps));
        let a = &mut self.modules.deck.apps;
        if want == a.on {
            return;
        }
        if want {
            a.on = true;
            a.rescan_pending = false;
            self.worker.send(Job::Mixer(MixerJob::Start));
            self.worker.send(Job::AudioOutputs);
            // Window created / destroyed / activated messages, only while the tab is open.
            let msg = appbar::register_shell_hook(&self.proxy);
            if msg != 0 {
                super::taskbar::SHELLHOOK_MSG.store(msg, Ordering::Relaxed);
            }
            log!("deck: apps tab open");
            self.deck_apps_info();
        } else {
            *a = apps::AppsTab::default();
            self.worker.send(Job::Mixer(MixerJob::Stop));
            appbar::deregister_shell_hook(&self.proxy);
            window::kill_timer(&self.proxy, TIMER_APPS_REFRESH);
            if let Some(s) = &self.modules.deck.server {
                s.set_apps(Arc::default());
            }
            log!("deck: apps tab closed");
        }
    }

    /// Asks T2 for the open windows, which pinned apps run, and the icons not asked yet this
    /// visit (pinned apps, mixer rows, open windows).
    pub(super) fn deck_apps_info(&mut self) {
        let a = &mut self.modules.deck.apps;
        if !a.on {
            return;
        }
        let targets: Vec<String> = self
            .settings
            .launcher
            .iter()
            .map(|l| l.target.clone())
            .collect();
        let wanted = self
            .settings
            .launcher
            .iter()
            .map(|l| l.target.as_str())
            .chain(a.mixer.iter().map(|m| m.path.as_str()))
            .chain(a.windows.iter().map(|w| w.path.as_str()))
            .filter(|p| !p.is_empty());
        let mut icons = Vec::new();
        for path in wanted {
            let k = apps::key(path);
            if a.asked.len() < MAX_ICONS * 2 && !a.asked.contains(&k) {
                a.asked.push(k.clone());
                icons.push((k, path.to_owned()));
            }
        }
        self.worker
            .send(Job::P8(P8Job::AppsInfo { targets, icons }));
    }

    pub(super) fn on_apps_refresh_timer(&mut self) {
        window::kill_timer(&self.proxy, TIMER_APPS_REFRESH);
        self.deck_apps_info();
    }

    /// A shell hook message (an app window came, went or moved to the front) while the tab is
    /// open: one refresh once they settle.
    pub(super) fn deck_apps_windows_changed(&mut self) {
        if self.modules.deck.apps.on {
            window::set_timer(&self.proxy, TIMER_APPS_REFRESH, SETTLE_MS);
        }
    }

    /// The Apps tab's state for the phone. Paths and endpoint ids never leave the PC: rows
    /// carry the keys made from them.
    fn deck_apps_state(&self) -> String {
        use serde_json::json;
        let a = &self.modules.deck.apps;
        let outputs: Vec<_> = a
            .outputs
            .iter()
            .map(|o| json!({ "k": apps::key(&o.id), "name": o.name }))
            .collect();
        let pins: Vec<_> = self
            .settings
            .launcher
            .iter()
            .map(|l| {
                let k = apps::key(&l.target);
                json!({
                    "k": k,
                    "name": l.name,
                    "run": a.running.contains(&k),
                    "ic": a.icons.contains_key(&k),
                })
            })
            .collect();
        let mixer: Vec<_> = a
            .mixer
            .iter()
            .map(|m| {
                let ik = apps::key(&m.path);
                json!({
                    "pid": m.pid,
                    "name": m.name,
                    "vol": m.volume,
                    "muted": m.muted,
                    "on": m.active,
                    "ic": a.icons.contains_key(&ik),
                    "ik": ik,
                })
            })
            .collect();
        let windows: Vec<_> = a
            .windows
            .iter()
            .map(|w| {
                let ik = apps::key(&w.path);
                json!({
                    "h": w.hwnd,
                    "name": w.name,
                    "title": w.title,
                    "on": w.active,
                    "ic": a.icons.contains_key(&ik),
                    "ik": ik,
                })
            })
            .collect();
        let mic = self.modules.mic.endpoints > 0;
        json!({
            "out": {
                "list": outputs,
                "cur": a.current_output.and_then(|i| a.outputs.get(i)).map(|o| apps::key(&o.id)),
            },
            "mic": mic.then(|| json!({ "muted": self.modules.mic.muted })),
            "pins": pins,
            "max": MAX_LAUNCHER,
            "mixer": mixer,
            "macros": self.settings.deck.macros,
            "solo": self.modules.deck.solo.as_ref().map(|s| s.pid),
            "windows": windows,
        })
        .to_string()
    }

    /// The keys a command may name and the icons served, as the phone was just shown them.
    fn deck_apps_index(&self) {
        let a = &self.modules.deck.apps;
        let Some(s) = &self.modules.deck.server else {
            return;
        };
        let idx = AppsIndex {
            pins: self
                .settings
                .launcher
                .iter()
                .map(|l| apps::key(&l.target))
                .collect(),
            catalog: a.catalog.iter().map(|l| apps::key(&l.target)).collect(),
            outputs: a.outputs.iter().map(|o| apps::key(&o.id)).collect(),
            pids: a.mixer.iter().map(|m| m.pid).collect(),
            windows: a.windows.iter().map(|w| w.hwnd).collect(),
            full: self.settings.launcher.len() >= MAX_LAUNCHER,
            icons: a.icons.clone(),
        };
        s.set_apps(Arc::new(idx));
    }

    /// Sends the Apps state to phones on Apps when it changed (or `force`: a phone just
    /// opened the tab). Nothing is built while no phone has it open.
    pub(super) fn deck_publish_apps(&mut self, force: bool) {
        if !self.modules.deck.apps.on {
            return;
        }
        let st = self.deck_apps_state();
        if !force && st == self.modules.deck.apps.last {
            return;
        }
        self.deck_apps_index();
        if let Some(s) = self.modules.deck.server.as_mut() {
            s.publish_tab(PhoneTab::Apps, Arc::from(proto::state(PhoneTab::Apps, &st)));
        }
        self.modules.deck.apps.last = st;
    }

    /// The pinned list changed (here or in Settings): new keys, icons and running dots.
    pub(super) fn deck_apps_pins_changed(&mut self) {
        self.deck_apps_info();
        self.deck_publish_apps(false);
    }

    pub(super) fn deck_apps_outputs(&mut self, list: &[Output], current: Option<usize>) {
        let a = &mut self.modules.deck.apps;
        if !a.on {
            return;
        }
        a.outputs = list.to_vec();
        a.outputs.truncate(crate::platform::endpoint::MAX_OUTPUTS);
        a.current_output = current.filter(|&i| i < a.outputs.len());
        self.deck_publish_apps(false);
    }

    /// The default output or the device set changed: the tab reads the outputs again and the
    /// mixer follows the new default output.
    pub(super) fn deck_apps_devices(&mut self) {
        if self.modules.deck.apps.on {
            self.modules.deck.apps.rescan_pending = false;
            self.worker.send(Job::AudioOutputs);
            self.worker.send(Job::Mixer(MixerJob::Start));
        }
    }

    pub(super) fn deck_mixer(&mut self, ev: MixerEvent) {
        let a = &mut self.modules.deck.apps;
        if !a.on {
            return;
        }
        match ev {
            MixerEvent::Signal => {
                if !a.rescan_pending {
                    a.rescan_pending = true;
                    self.worker.send(Job::Mixer(MixerJob::Rescan));
                }
            }
            MixerEvent::List(list) => {
                a.rescan_pending = false;
                let new_app = list
                    .iter()
                    .any(|m| !m.path.is_empty() && !a.asked.contains(&apps::key(&m.path)));
                a.mixer = list;
                if new_app {
                    self.deck_apps_info();
                }
                self.deck_publish_apps(false);
            }
        }
    }

    pub(super) fn deck_apps_catalog(&mut self, mut list: Vec<LaunchItem>) {
        if !self.modules.deck.apps.on {
            return;
        }
        list.truncate(apps::MAX_CATALOG);
        let items: Vec<_> = list
            .iter()
            .map(|l| serde_json::json!({ "k": apps::key(&l.target), "name": l.name }))
            .collect();
        self.modules.deck.apps.catalog = list;
        // The index first: a pick right after the sheet fills must find its key.
        self.deck_apps_index();
        let data = serde_json::json!({ "items": items }).to_string();
        if let Some(s) = self.modules.deck.server.as_mut() {
            s.publish_tab(PhoneTab::Apps, Arc::from(proto::catalog(&data)));
        }
    }

    pub(super) fn deck_apps_found(
        &mut self,
        running: Vec<String>,
        icons: Vec<(String, Arc<[u8]>)>,
        windows: Vec<AppWindow>,
    ) {
        let a = &mut self.modules.deck.apps;
        if !a.on {
            return;
        }
        a.running = running;
        for (k, png) in icons {
            if a.icons.len() < MAX_ICONS {
                a.icons.insert(k, png);
            }
        }
        let new_app = windows
            .iter()
            .any(|w| !w.path.is_empty() && !a.asked.contains(&apps::key(&w.path)));
        a.windows = windows;
        if new_app {
            self.deck_apps_info();
        }
        self.deck_publish_apps(false);
    }

    /// A checked Apps tab command. Scripted runs edit the pinned list and the tiles in memory
    /// (never saved) and log everything that would touch the owner's apps, sound, microphone
    /// or screen.
    pub(super) fn deck_apps(&mut self, c: AppsCmd) {
        let scripted = self.opts.demo.is_some();
        if scripted && !c.scripted_ok() {
            log!("deck: apps {} (scripted run: not run)", c.label());
            return;
        }
        let find =
            |list: &[LaunchItem], k: &str| list.iter().position(|l| apps::key(&l.target) == k);
        match &c {
            AppsCmd::Output(k) => {
                let a = &self.modules.deck.apps;
                if let Some(o) = a.outputs.iter().find(|o| apps::key(&o.id) == *k) {
                    self.worker.send(Job::SetOutput(o.id.clone()));
                }
            }
            AppsCmd::Mic(mute) => {
                if self.modules.mic.endpoints > 0 && *mute != self.modules.mic.muted {
                    self.mic_toggle();
                }
            }
            AppsCmd::Launch(k) => {
                if let Some(i) = find(&self.settings.launcher, k) {
                    let target = self.settings.launcher[i].target.clone();
                    self.worker.send(Job::P8(P8Job::Open(target)));
                    window::set_timer(&self.proxy, TIMER_APPS_REFRESH, RUNNING_AFTER_LAUNCH_MS);
                }
            }
            AppsCmd::Add(k) => {
                let a = &self.modules.deck.apps;
                if let Some(l) = find(&a.catalog, k).map(|i| a.catalog[i].clone()) {
                    if self.settings.launcher_add(&l.name, &l.target) {
                        self.launcher_changed(!scripted);
                    }
                }
            }
            AppsCmd::Remove(k) => {
                if let Some(i) = find(&self.settings.launcher, k) {
                    if self.settings.launcher_remove(i) {
                        self.launcher_changed(!scripted);
                    }
                }
            }
            AppsCmd::Move(k, to) => {
                if let Some(i) = find(&self.settings.launcher, k) {
                    if self.settings.launcher_move(i, usize::from(*to)) {
                        self.launcher_changed(!scripted);
                    }
                }
            }
            AppsCmd::Catalog => {
                self.worker.send(Job::P8(P8Job::AppCatalog));
            }
            AppsCmd::Volume(pid, v) => {
                if let Some(m) = self.mixer_row(*pid) {
                    m.volume = *v;
                    self.worker.send(Job::Mixer(MixerJob::Volume(*pid, *v)));
                }
            }
            AppsCmd::Mute(pid, muted) => {
                if let Some(m) = self.mixer_row(*pid) {
                    m.muted = *muted;
                    self.worker.send(Job::Mixer(MixerJob::Mute(*pid, *muted)));
                }
            }
            AppsCmd::Run(m) => self.run_macro(*m),
            AppsCmd::Solo(pid) => {
                self.mixer_unsolo();
                if let Some((changes, solo)) = apps::solo_plan(&self.modules.deck.apps.mixer, *pid)
                {
                    self.mixer_apply(&changes);
                    self.modules.deck.solo = Some(solo);
                }
            }
            AppsCmd::Unsolo => self.mixer_unsolo(),
            AppsCmd::Focus(hwnd) => {
                self.worker.send(Job::P8(P8Job::FocusWindow(*hwnd)));
            }
            AppsCmd::SetMacro(slot, m) => {
                let slot = usize::from(*slot);
                if slot < self.settings.deck.macros.len() {
                    self.settings.deck.macros[slot] = m.id().to_owned();
                    if !scripted {
                        self.worker.send(Job::SaveSettings(self.settings.to_json()));
                    }
                }
            }
        }
        // A drag sends many volumes; the log keeps the rest (never which app or output).
        if !matches!(c, AppsCmd::Volume(..)) {
            log!("deck: apps {}", c.label());
        }
        self.deck_publish_apps(false);
    }

    /// Undo the Solo in force: the apps it changed get their mute back (those still listed).
    fn mixer_unsolo(&mut self) {
        if let Some(solo) = self.modules.deck.solo.take() {
            let changes = apps::unsolo_plan(&self.modules.deck.apps.mixer, &solo);
            self.mixer_apply(&changes);
        }
    }

    /// Mute changes on T2, mirrored in T0's rows (their own change events are not echoed).
    fn mixer_apply(&mut self, changes: &[(u32, bool)]) {
        for &(pid, muted) in changes {
            if let Some(m) = self.mixer_row(pid) {
                m.muted = muted;
                self.worker.send(Job::Mixer(MixerJob::Mute(pid, muted)));
            }
        }
    }

    fn mixer_row(&mut self, pid: u32) -> Option<&mut MixerApp> {
        self.modules
            .deck
            .apps
            .mixer
            .iter_mut()
            .find(|m| m.pid == pid)
    }

    /// The macros only T0 can run (the rest ran on the connection thread).
    fn run_macro(&mut self, m: Macro) {
        match m {
            Macro::Screenshot => self.capture_start(CaptureKind::Screen),
            Macro::Record => self.record_toggle(),
            Macro::Mic => self.mic_toggle(),
            Macro::Focus => {
                if self.modules.focus.focus.active() {
                    self.focus_cmd(FocusCmd::End);
                } else {
                    let minutes = self.modules.focus.custom_minutes;
                    self.focus_cmd(FocusCmd::Start(minutes));
                }
            }
            _ => {}
        }
    }
}
