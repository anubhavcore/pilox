//! The next calendar event on the island (modules/calendar): the feed's address from the
//! clipboard, one one-shot timer to the next thing to do, the pop-up and its Join button.

use crate::log;
use crate::modules::calendar::{self, Event};
use crate::modules::hud::{HudAlert, Note};
use crate::platform::clipread::{self, TextRead};
use crate::platform::{time, window};
use crate::render::ask_view::AskTarget;
use crate::render::card::Tab;
use crate::worker::{Job, P8Job};

use super::App;
use crate::intent::{Intent, IslandState};

pub(super) const TIMER_CALENDAR: usize = 47;
/// How long an event stays on the island.
const EVENT_MS: u32 = 20_000;
/// A permission card is up: ask again after this long.
const BUSY_MS: u32 = 15_000;

impl App {
    /// The address was set, changed or removed (and at start-up): read the calendar, or forget
    /// everything about it. Never in a scripted run.
    pub(super) fn calendar_configure(&mut self) {
        window::kill_timer(&self.proxy, TIMER_CALENDAR);
        self.modules.calendar = calendar::Calendar::default();
        if !self.settings.calendar.link.is_empty() && !self.calendar_scripted() {
            self.calendar_fetch();
        }
        self.draw_widgets_tab();
    }

    fn calendar_scripted(&self) -> bool {
        self.opts.demo.is_some() || crate::platform::instance::test()
    }

    fn calendar_fetch(&mut self) {
        self.modules.calendar.asked = time::unix_now();
        self.modules.calendar.zone = time::zone();
        let link = self.settings.calendar.link.clone();
        self.worker.send(Job::P8(P8Job::Calendar(link)));
        self.calendar_arm();
    }

    fn calendar_arm(&mut self) {
        let s = self.modules.calendar.wait(time::unix_now());
        window::set_timer(&self.proxy, TIMER_CALENDAR, (s * 1000) as u32);
    }

    /// T2 read the calendar (None: no answer, or not a calendar). A failed read keeps what is
    /// known.
    pub(super) fn on_calendar(&mut self, events: Option<Vec<Event>>) {
        if self.settings.calendar.link.is_empty() {
            return;
        }
        let c = &mut self.modules.calendar;
        c.answered(events.is_some());
        if let Some(e) = events {
            c.events = e;
        }
        self.calendar_step();
        self.draw_widgets_tab();
        self.settings_refresh();
    }

    /// The one-shot fired: an event is due, or the calendar is old.
    pub(super) fn on_calendar_timer(&mut self) {
        window::kill_timer(&self.proxy, TIMER_CALENDAR);
        self.calendar_check();
    }

    /// Reads the calendar again when it is old, says what is due and sets the timer anew.
    pub(super) fn calendar_check(&mut self) {
        // Before the first read (the start-up asks on its own) there is nothing to look at.
        let asked = self.modules.calendar.asked != 0;
        if !asked || self.settings.calendar.link.is_empty() {
            return;
        }
        if self.modules.calendar.stale(time::unix_now(), &time::zone()) {
            self.calendar_fetch();
        }
        self.calendar_step();
    }

    fn calendar_step(&mut self) {
        let now = time::unix_now();
        if let Some(e) = self.modules.calendar.announce(now).cloned() {
            let free = self.pending_ask.is_none() && self.state == IslandState::Compact;
            if !free {
                // Something else has the island: the event waits, it is not lost.
                window::set_timer(&self.proxy, TIMER_CALENDAR, BUSY_MS);
                return;
            }
            // Without an answer it comes back at its start.
            self.modules.calendar.told(&e, now < e.start, now);
            self.event_show(e, now);
        }
        self.calendar_arm();
        self.draw_widgets_tab();
    }

    /// The pop-up: with a Join button when the event has a meeting link.
    pub(super) fn event_show(&mut self, e: Event, now: i64) {
        let when = calendar::when(e.start, now);
        log!("calendar: event shown, link={}", e.link.is_some());
        if e.link.is_none() {
            let text = format!("{} {when}", e.title);
            self.hud_alert(HudAlert::Text(Note::Calendar, text), EVENT_MS / 2);
            return;
        }
        self.draw(|c, s| c.show_event(s, &e.title, &when));
        self.agent_alert = None;
        self.event_card = Some(e);
        self.alert_ms = EVENT_MS;
        self.apply_intent(Intent::Alert);
        if self.state != IslandState::Alert {
            self.event_card = None;
        }
    }

    /// A click on the event's card.
    pub(super) fn event_target(&mut self, t: AskTarget) {
        let Some(e) = self.event_card.clone() else {
            return;
        };
        let now = time::unix_now();
        match t {
            AskTarget::Focus => return,
            AskTarget::Allow => {
                self.modules.calendar.told(&e, false, now);
                log!("calendar: join");
                // The link passed `ics::meeting_link`: https, a known meeting host.
                if let Some(link) = e.link.filter(|_| !self.calendar_scripted()) {
                    self.worker.send(Job::P8(P8Job::Open(link)));
                }
            }
            AskTarget::Deny => self.modules.calendar.told(&e, true, now),
            AskTarget::Dismiss => self.modules.calendar.told(&e, false, now),
        }
        self.apply_intent(Intent::AlertTimer);
        self.calendar_arm();
    }

    /// Settings › Calls: Paste link takes the address from the clipboard, Remove forgets it.
    pub(super) fn calendar_button(&mut self) {
        if self.settings.calendar.link.is_empty() {
            let text = match clipread::read_text(self.proxy.hwnd()) {
                TextRead::Text(t) => t,
                _ => String::new(),
            };
            let Some(link) = calendar::feed_address(&text) else {
                self.settings_note =
                    Some("Copy your calendar's private iCal address first".to_owned());
                self.settings_refresh();
                return;
            };
            self.settings.calendar.link = link;
        } else {
            self.settings.calendar.link.clear();
        }
        // Only whether there is one: the address is a key to the calendar.
        log!(
            "calendar: link set={}",
            !self.settings.calendar.link.is_empty()
        );
        self.settings_note = None;
        if let Err(e) = self.apply_settings(true) {
            log!("settings: apply {:?}", e.code());
        }
        self.calendar_configure();
        self.settings_refresh();
    }

    /// What Settings says under the row.
    pub(super) fn calendar_status(&self) -> &'static str {
        match (
            self.settings.calendar.link.is_empty(),
            self.modules.calendar.ok,
        ) {
            (true, _) => {
                "Copy its private iCal address (Google, Outlook, iCloud), then Paste link."
            }
            (false, None) => "Reading\u{2026}",
            (false, Some(true)) => "Connected. Read every 30 minutes; a pop-up 5 minutes before.",
            (false, Some(false)) => "No answer from that address, or it is not a calendar.",
        }
    }

    /// "Design sync 14:30" for the Widgets tab's date.
    pub(super) fn calendar_next(&self) -> Option<String> {
        let e = self.modules.calendar.next(time::unix_now())?;
        let t = time::local_of_unix(e.start)?;
        Some(format!("{} {}", time::time_string(&t), e.title))
    }

    /// `--view calendar` (screenshot aid): a made-up event.
    pub(super) fn event_sample(&mut self) {
        let now = time::unix_now();
        let e = Event {
            start: now + 300,
            title: "Design sync".into(),
            link: Some("https://meet.google.com/abc-defg-hij".into()),
        };
        self.modules.calendar.events = vec![e.clone()];
        if self.opts.view == crate::cli::View::Calendar {
            self.event_show(e, now);
        } else if self.island.tab() == Tab::Widgets {
            self.draw_widgets_tab();
        }
    }
}
