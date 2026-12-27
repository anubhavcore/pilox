//! The app's routing for the data modules (Phase 5): clipboard history, the file shelf and
//! reminders. Turns module events into view updates, owns the clipboard listener, the drop
//! target, the text input and the thumbnails on the Warm artwork device. Every pointer and
//! keyboard decision is a pure function elsewhere (`render::data_view` hit tests,
//! `edit::Edit`, `reminders::submit`); `--demo --scenario clipboard|shelf|reminders` fires the
//! same intents.

use crate::edit::Outcome;
use crate::event::{post_event, AppEvent};
use crate::intent::{Intent, IslandState};
use crate::log;
use crate::modules::clipboard::backend::ClipJob;
use crate::modules::clipboard::{next_page, ClipEvent, Restore, PAGE as CLIP_PAGE, THUMB_PX};
use crate::modules::reminders::{self, AlertAction, ReminderEvent, ReminderJob, Submit};
use crate::modules::shelf::backend::ShelfJob;
use crate::modules::shelf::{ShelfEvent, PAGE as SHELF_PAGE, THUMB_PX as SHELF_PX};
use crate::modules::Ctx;
use crate::platform::clipread::{self, Read};
use crate::platform::dragdrop::{self, DropEvent, Dropped};
use crate::platform::textinput::{TextEvent, TextInput};
use crate::platform::{self, clipboard, time, window};
use crate::render::card::Tab;
use crate::render::data_view::{
    zone_at, zone_rect, ClipLayout, ClipTarget, DropZone, RemindTarget, ShelfTarget,
};
use crate::store::db::ClipFilter;
use crate::worker::Job;

use super::{App, CLIP_RETRIES, CLIP_RETRY_MS, TIMER_CLIP_RETRY};

/// Which field the open text input edits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum InputFor {
    Search,
    Reminder,
    /// The Web view's add-site field.
    Site,
    /// A field that replaces a raw settings key (app/more.rs `Field`).
    Field,
    /// The open desktop sheet's keys (Step 10a): the Reminders field, Esc on either sheet.
    Bento,
    /// The desktop Timer card's typed length.
    Minutes,
}

/// Pointer travel (DIP) that turns a press on a shelf item into a drag-out.
const DRAG_START_DIP: f32 = 4.0;
/// Thumbnail slots on the Warm device: the clipboard page, then the shelf page.
pub(super) const CLIP_SLOT0: usize = 0;
pub(super) const SHELF_SLOT0: usize = CLIP_PAGE;
pub const THUMB_SLOTS: usize = CLIP_PAGE + SHELF_PAGE;

/// The files of a drop for the phone; None when some have no path (a browser's image): the
/// shelf copies those, the phone is offered files only. Pure.
fn phone_paths(items: &[Dropped]) -> Option<Vec<std::path::PathBuf>> {
    items
        .iter()
        .map(|d| match d {
            Dropped::Path(p) => Some(std::path::PathBuf::from(p)),
            Dropped::Virtual { .. } => None,
        })
        .collect()
}

fn drop_sink(ev: DropEvent) {
    post_event(AppEvent::Drop(ev));
}

/// Thumbnails waiting for (or shown on) the Warm device, by slot. Panel-only data.
#[derive(Default)]
pub(super) struct Thumbs {
    pub pixels: Vec<Option<(u32, Vec<u8>)>>,
    pub dirty: bool,
    pub live: bool,
}

impl Thumbs {
    pub fn clear(&mut self) {
        self.pixels = Vec::new();
        self.dirty = false;
        self.live = false;
    }
}

impl App {
    fn data_ctx(&self) -> Ctx<'_> {
        Ctx {
            worker: &self.worker,
        }
    }

    /// Registers the clipboard listener and the drop target on the proxy (late start).
    pub(super) fn data_start(&mut self) {
        self.clip_listen();
        match dragdrop::Registration::register(self.proxy.hwnd(), drop_sink) {
            Ok(r) => self.drop_target = Some(r),
            Err(e) => log!("shelf: drop target failed {:?}", e.code()),
        }
        log!(
            "data: listeners clipboard={} drop={}",
            self.clip_listener.is_some(),
            self.drop_target.is_some()
        );
    }

    /// Listens to the clipboard while its history is wanted.
    pub(super) fn clip_listen(&mut self) {
        let on = self.settings.clip_on();
        if on == self.clip_listener.is_some() {
            return;
        }
        self.clip_listener = None;
        if on {
            match clipread::Listener::add(self.proxy.hwnd()) {
                Ok(l) => self.clip_listener = Some(l),
                Err(e) => log!("clipboard: listener failed {:?}", e.code()),
            }
        }
    }

    /// Settings › Panels: what is copied is kept from now on, or no longer. What was kept stays
    /// until its owner deletes it.
    pub(super) fn clip_history_toggle(&mut self) {
        let on = !self.settings.clip_on();
        self.settings.clip_history = Some(on);
        self.clip_listen();
        log!("clipboard: history on={on}");
        if self.opts.demo.is_none() {
            self.worker.send(Job::SaveSettings(self.settings.to_json()));
        }
        self.draw_clip();
        self.settings_refresh();
    }

    fn view_open(&self, tab: Tab) -> bool {
        self.state == IslandState::Expanded && self.island.tab() == tab
    }

    /// WM_CLIPBOARDUPDATE (or its retry): one quick read on T0; T2 does the rest. Every
    /// clipboard reader reacts to the same change, so the clipboard is often still open in
    /// another process; T0 cannot wait, so a busy read re-arms a short one-shot timer.
    pub(super) fn on_clipboard_update(&mut self) {
        match clipread::read(self.proxy.hwnd()) {
            Read::Busy => {
                if self.clip_retries < CLIP_RETRIES
                    && window::set_timer(&self.proxy, TIMER_CLIP_RETRY, CLIP_RETRY_MS)
                {
                    self.clip_retries += 1;
                } else {
                    log!("clipboard: busy, change dropped");
                }
            }
            Read::Excluded => log!("clipboard: excluded (marked private by its source)"),
            Read::Own | Read::Nothing => {}
            Read::Capture(c) => {
                self.worker
                    .send(Job::Clipboard(ClipJob::Capture(Box::new(c))));
            }
        }
    }

    pub(super) fn on_clip_event(&mut self, ev: ClipEvent) {
        match ev {
            ClipEvent::List(rows) => {
                self.modules.clipboard.on_list(rows);
                self.draw_clip();
                self.queue_clip_thumbs();
            }
            ClipEvent::Stored {
                new,
                rows,
                unpinned,
            } => {
                log!("clipboard: stored new={new} rows={rows} unpinned={unpinned}");
                if self.view_open(Tab::Clipboard) {
                    self.modules.clipboard.refresh(&self.data_ctx());
                }
            }
            ClipEvent::Restore { content, paste } => self.restore_clip(*content, paste),
        }
    }

    fn restore_clip(&mut self, content: Restore, paste: bool) {
        let owner = self.proxy.hwnd();
        let r = match &content {
            Restore::Text(t) => clipboard::set_text(owner, t),
            Restore::Files(f) => clipread::put_files(owner, f),
            Restore::Image { w, h, bgra } => clipboard::set_dib(owner, *w, *h, bgra),
        };
        match r {
            Ok(()) => log!("clipboard: copied back"),
            Err(e) => {
                log!("clipboard: copy back failed {:?}", e.code());
                return;
            }
        }
        if paste {
            // Enter in the search field: the entry goes into the window that had the focus.
            self.close_input();
            clipread::paste_into(self.prev_foreground);
            log!("clipboard: pasted");
        }
    }

    pub(super) fn draw_clip(&mut self) {
        let m = &self.modules.clipboard;
        let field = (self.input_for == Some(InputFor::Search)).then(|| m.search.with_caret());
        let page = m.visible().to_vec();
        let highlight = if self.input_for == Some(InputFor::Search) {
            Some(m.selected % CLIP_PAGE)
        } else if m.page == 0 {
            Some(0)
        } else {
            None
        };
        let paged = m.items.len() > CLIP_PAGE;
        let filter = m.filter;
        let now = platform::filetime_now();
        let layout = ClipLayout::from_list(self.settings.clip_list);
        let off = !self.settings.clip_on();
        self.draw(|c, s| {
            c.clip.set_off(s, off)?;
            c.clip.set(
                s,
                layout,
                filter,
                field.as_deref(),
                &page,
                highlight,
                paged,
                now,
            )
        });
    }

    fn queue_clip_thumbs(&mut self) {
        let page: Vec<Option<(u32, Vec<u8>)>> = self
            .modules
            .clipboard
            .visible()
            .iter()
            .map(|r| {
                (r.thumb.len() == (THUMB_PX * THUMB_PX * 4) as usize)
                    .then(|| (THUMB_PX, r.thumb.clone()))
            })
            .collect();
        self.set_thumb_slots(CLIP_SLOT0, CLIP_PAGE, page);
    }

    fn set_thumb_slots(&mut self, first: usize, n: usize, images: Vec<Option<(u32, Vec<u8>)>>) {
        if self.thumbs.pixels.len() < THUMB_SLOTS {
            self.thumbs.pixels.resize_with(THUMB_SLOTS, || None);
        }
        for i in 0..n {
            self.thumbs.pixels[first + i] = images.get(i).cloned().flatten();
        }
        self.thumbs.dirty = true;
        self.flush_thumbs();
    }

    /// Uploads dirty thumbnails when the device exists (requesting it otherwise) and attaches
    /// them to the visible cards and tiles.
    pub(super) fn flush_thumbs(&mut self) {
        if !self.thumbs.dirty {
            return;
        }
        let any = self.thumbs.pixels.iter().any(Option::is_some);
        let Some(art) = self.artwork.as_mut() else {
            if any {
                self.request_device();
            } else {
                self.thumbs.dirty = false;
            }
            return;
        };
        self.thumbs.dirty = false;
        let mut live = false;
        for (slot, img) in self.thumbs.pixels.iter().enumerate() {
            let sf = match img {
                Some((px, pixels)) => match art.upload_slot(slot, *px, pixels) {
                    Ok(sf) => {
                        live = true;
                        Some(sf.clone())
                    }
                    Err(e) => {
                        log!("thumbnail upload failed: {:?}", e.code());
                        None
                    }
                },
                None => None,
            };
            let r = if slot < SHELF_SLOT0 {
                self.content.clip.set_thumb(slot - CLIP_SLOT0, sf.as_ref())
            } else {
                self.content
                    .shelf
                    .set_thumb(slot - SHELF_SLOT0, sf.as_ref())
            };
            if let Err(e) = r {
                log!("thumbnail attach failed: {:?}", e.code());
            }
        }
        self.thumbs.live = live;
        if !live {
            self.release_if_unused();
        }
    }

    /// Drops the thumbnails (collapse trim): their surfaces go, and the device with them when
    /// no artwork needs it.
    pub(super) fn trim_thumbs(&mut self) {
        if self.thumbs.pixels.is_empty() && !self.thumbs.live {
            return;
        }
        for i in 0..CLIP_PAGE {
            let _ = self.content.clip.set_thumb(i, None);
        }
        for i in 0..SHELF_PAGE {
            let _ = self.content.shelf.set_thumb(i, None);
        }
        if let Some(a) = self.artwork.as_mut() {
            a.clear_slots();
        }
        self.thumbs.clear();
        self.release_if_unused();
    }

    pub(super) fn on_drop_event(&mut self, ev: DropEvent) {
        match ev {
            DropEvent::Enter(at) => {
                log!("shelf: drag enter");
                self.modules.shelf.dragging = true;
                self.region_full = true;
                self.island.invalidate_region();
                self.select_tab(Tab::Shelf);
                if self.state != IslandState::Expanded {
                    self.apply_intent(Intent::ToggleOpen);
                }
                self.render_frame();
                self.draw_shelf();
                self.drop_hover(at);
            }
            DropEvent::Over(at) => self.drop_hover(at),
            DropEvent::Leave => {
                self.hover_at(None, false);
                self.modules.shelf.dragging = false;
                self.region_full = false;
                self.island.invalidate_region();
                self.draw_shelf();
            }
            DropEvent::Dropped(items, at) => {
                let zone = self.drop_zone(at);
                self.hover_at(None, false);
                self.modules.shelf.dragging = false;
                self.region_full = false;
                self.island.invalidate_region();
                log!("shelf: drop items={}", items.len());
                if !items.is_empty() {
                    self.mochi_moment(crate::render::mochi::Moment::Yay);
                    match (zone, phone_paths(&items)) {
                        (Some(DropZone::Phone), Some(paths)) => self.deck_send(paths),
                        _ => {
                            self.worker.send(Job::Shelf(ShelfJob::Add(items)));
                        }
                    }
                }
                self.draw_shelf();
            }
        }
    }

    /// The zone under a drag at `at` (screen px); None while there is only the shelf.
    fn drop_zone(&self, at: dragdrop::Place) -> Option<DropZone> {
        self.modules.deck.server.as_ref()?;
        let f = self.island.frame(self.mode, &self.layout);
        let client = (at.0 - self.layout.x, at.1 - self.layout.y);
        let p = crate::render::card::card_point(client, (f.x0, f.y0), f.w / f.scale, f.scale);
        Some(zone_at(p))
    }

    /// The zone the drag would land in lights up.
    fn drop_hover(&mut self, at: dragdrop::Place) {
        let spot = self
            .drop_zone(at)
            .map(|z| crate::render::button::Spot::tile(zone_rect(z)));
        if let Err(e) = self.content.set_highlight(spot, None, false) {
            log!("shelf: zone {:?}", e.code());
        }
    }

    pub(super) fn on_shelf_event(&mut self, ev: ShelfEvent) {
        match ev {
            ShelfEvent::List(rows) => {
                log!("shelf: items={}", rows.len());
                self.modules.shelf.on_list(rows);
                self.draw_shelf();
                if self.view_open(Tab::Shelf) {
                    self.request_shelf_thumbs();
                }
            }
            ShelfEvent::Thumbs(t) => {
                let visible: Vec<i64> = self.modules.shelf.visible().iter().map(|r| r.id).collect();
                let images = visible
                    .iter()
                    .map(|id| {
                        t.iter()
                            .find(|(i, _)| i == id)
                            .and_then(|(_, img)| img.clone())
                            .map(|p| (SHELF_PX, p))
                    })
                    .collect();
                self.set_thumb_slots(SHELF_SLOT0, SHELF_PAGE, images);
            }
        }
    }

    fn request_shelf_thumbs(&mut self) {
        let items: Vec<(i64, String)> = self
            .modules
            .shelf
            .visible()
            .iter()
            .map(|r| (r.id, r.path.clone()))
            .collect();
        if !items.is_empty() {
            self.worker.send(Job::Shelf(ShelfJob::Thumbs(items)));
        }
    }

    pub(super) fn draw_shelf(&mut self) {
        let m = &self.modules.shelf;
        let page = m.visible().to_vec();
        let paged = m.items.len() > SHELF_PAGE;
        let dragging = m.dragging;
        let zones = self.modules.deck.server.is_some() || self.opts.drop_zones;
        self.draw(|c, s| c.shelf.set(s, &page, paged, dragging, zones));
    }

    pub(super) fn on_reminder_event(&mut self, ev: ReminderEvent) {
        let now = platform::filetime_now();
        match ev {
            ReminderEvent::State(rows, total, days) => {
                self.modules.reminders.days = days;
                self.modules.reminders.on_state(rows, total, now);
                self.draw_remind();
                self.bento_reminders_changed();
            }
            ReminderEvent::History(h) => {
                self.modules.reminders.history = h;
                self.bento_reminders_changed();
            }
            ReminderEvent::Due => {
                // A due time passed: the desktop card's row turns overdue.
                self.bento_reminders_changed();
                self.reminder_due();
            }
            ReminderEvent::Refused => {
                self.remind_hint = "Too many reminders pending".to_owned();
                self.draw_remind();
            }
        }
    }

    /// The island can show a reminder: nothing is open, nobody points at it and no permission
    /// card is up.
    pub(super) fn reminder_room(&self) -> bool {
        self.state == IslandState::Compact && !self.hover.inside && self.pending_ask.is_none()
    }

    /// Shows the reminder that is due, now or (`apply_intent`) once there is room.
    pub(super) fn reminder_due(&mut self) {
        let free = self.reminder_room() && self.peek_ok(crate::modules::focus::PeekKind::Reminder);
        let now = platform::filetime_now();
        if let Some(r) = self.modules.reminders.on_due(now, free) {
            self.draw(|c, s| c.show_reminder(s, &r));
            self.alert_ms = reminders::ALERT_MS;
            self.apply_intent(Intent::Alert);
            if self.state != IslandState::Alert {
                self.modules.reminders.interrupted();
            }
        }
    }

    pub(super) fn draw_remind(&mut self) {
        let field =
            (self.input_for == Some(InputFor::Reminder)).then(|| self.remind_edit.with_caret());
        let rows: Vec<(String, String)> = self
            .modules
            .reminders
            .upcoming
            .iter()
            .map(|r| (r.text.clone(), time::due_label(r.due)))
            .collect();
        let hint = if self.remind_hint.is_empty() {
            match rows.first() {
                Some((_, due)) => format!("Next: {due}"),
                None => "No reminders".to_owned(),
            }
        } else {
            self.remind_hint.clone()
        };
        self.draw(|c, s| c.remind.set(s, field.as_deref(), &hint, &rows));
    }

    /// A reminder phrase from the input's Enter or from `--demo --scenario reminders`. A
    /// phrase that starts with "todo" goes to the to-do widget instead.
    pub(super) fn submit_reminder(&mut self, phrase: &str) {
        if let Some(text) = crate::modules::widgets::cells::todo_text(phrase) {
            self.add_todo(text);
            self.remind_edit.clear();
            self.remind_hint = "Added to the to-do list".to_owned();
            self.draw_remind();
            return;
        }
        match reminders::submit(phrase) {
            Submit::Add { when, text } => match time::due_utc(when) {
                Some(due) => {
                    log!(
                        "reminders: submitted due_in_ms={}",
                        (due - platform::filetime_now()) / reminders::TICKS_PER_MS
                    );
                    self.worker
                        .send(Job::Reminders(ReminderJob::Add { due, text }));
                    self.remind_edit.clear();
                    self.remind_hint.clear();
                }
                None => self.remind_hint = "That time has already passed today".to_owned(),
            },
            Submit::NoTime => {
                self.remind_hint = "Add a time: in 20m, at 5pm, tomorrow 9:00".to_owned();
            }
            Submit::Empty => {}
        }
        self.draw_remind();
    }

    /// A click on the reminder alert (or the alert timing out: `None` = the first snooze).
    pub(super) fn reminder_alert(&mut self, action: Option<AlertAction>) {
        let a = action.unwrap_or(AlertAction::Snooze(reminders::SNOOZE_MIN[0]));
        let now = platform::filetime_now();
        let ctx = Ctx {
            worker: &self.worker,
        };
        self.modules.reminders.act(a, now, &ctx);
        self.content.alert_reminder = false;
        if action.is_some() && self.state == IslandState::Alert {
            self.apply_intent(Intent::AlertTimer);
        }
    }

    /// Called when the island state or tab changed.
    pub(super) fn data_view_changed(&mut self) {
        if self.view_open(Tab::Clipboard) {
            if self.modules.clipboard.items.is_empty() {
                self.modules.clipboard.refresh(&self.data_ctx());
            }
        } else if self.input_for == Some(InputFor::Search) {
            self.close_input();
        }
        if self.view_open(Tab::Shelf) {
            self.draw_shelf();
            self.request_shelf_thumbs();
        }
        if self.view_open(Tab::Widgets) {
            self.draw_remind();
            self.draw_widgets_tab();
        } else {
            if self.input_for == Some(InputFor::Reminder) {
                self.close_input();
            }
            self.set_widgets_remind(false);
        }
        // The PC-stats tile samples only while the tab is visible.
        self.update_sampler();
    }

    /// The Widgets tab shows the reminder field (its button was pressed) or the widgets.
    pub(super) fn set_widgets_remind(&mut self, on: bool) {
        if self.widgets_remind != on {
            self.widgets_remind = on;
            if let Err(e) = self.content.set_widgets_remind(on) {
                log!("widgets tab: {:?}", e.code());
            }
        }
    }

    /// The calendar, date and PC-stats tiles of the Widgets tab.
    pub(super) fn draw_widgets_tab(&mut self) {
        if !self.view_open(Tab::Widgets) {
            return;
        }
        let t = super::widgets::local_time(&time::now());
        let next = self.calendar_next();
        let shaper = &self.shaper;
        let r = self
            .content
            .widgets
            .set_date(shaper, &t, next.as_deref())
            .and_then(|()| self.content.widgets.set_stats(shaper, &self.wdata.history));
        if let Err(e) = r {
            log!("widgets tab: {:?}", e.code());
        }
    }

    /// A click in the Widgets tab: the reminder button opens the reminder field.
    pub(super) fn widgets_target(&mut self, t: crate::render::widgets_view::WidgetsTarget) {
        match t {
            crate::render::widgets_view::WidgetsTarget::Reminder => {
                self.set_widgets_remind(true);
                let r = crate::render::data_view::remind_field();
                self.open_input(InputFor::Reminder, (r.x + 12.0, r.y + r.h));
            }
        }
    }

    pub(super) fn open_input(&mut self, what: InputFor, field_dip: (f32, f32)) {
        self.close_input();
        let f = self.island.frame(self.mode, &self.layout);
        let x = self.layout.x + (f.x0 + field_dip.0 * f.scale) as i32;
        let y = self.layout.y + (f.y0 + field_dip.1 * f.scale) as i32;
        self.prev_foreground = window::foreground();
        match TextInput::open((x, y)) {
            Ok(t) => {
                self.text_input = Some(t);
                self.input_for = Some(what);
                log!("text: field open");
            }
            Err(e) => log!("text input failed {:?}", e.code()),
        }
        self.redraw_input();
    }

    pub(super) fn close_input(&mut self) {
        if let Some(input) = self.text_input.take() {
            log!("text: field closed");
            if let Some(thread) = input.close() {
                self.worker.send(Job::Join(thread));
            }
            let was = self.input_for.take();
            if was == Some(InputFor::Search) {
                self.draw_clip();
            } else if was == Some(InputFor::Site) {
                self.draw_web();
            } else if was == Some(InputFor::Field) {
                self.field_closed();
            } else if was == Some(InputFor::Bento) {
                self.bento_sheet_refresh();
            } else if was == Some(InputFor::Minutes) {
                // Closed for another field: what was typed is dropped.
                self.bento_minutes_dropped();
            } else {
                self.draw_remind();
                // The reminder field closed: the Widgets tab shows its widgets again.
                self.set_widgets_remind(false);
            }
        }
        self.input_for = None;
    }

    fn redraw_input(&mut self) {
        match self.input_for {
            Some(InputFor::Search) => self.draw_clip(),
            Some(InputFor::Reminder) => self.draw_remind(),
            Some(InputFor::Site) => self.draw_web(),
            Some(InputFor::Field) => self.draw_stream(),
            Some(InputFor::Bento) => self.bento_sheet_refresh(),
            Some(InputFor::Minutes) => self.bento_refresh(),
            None => {}
        }
    }

    /// A key from the text input thread.
    pub(super) fn on_text(&mut self, ev: TextEvent) {
        let Some(what) = self.input_for else {
            return;
        };
        if what == InputFor::Bento {
            self.bento_text(ev);
            return;
        }
        if what == InputFor::Minutes {
            self.bento_minutes_key(ev);
            return;
        }
        let outcome = match what {
            InputFor::Search => self.modules.clipboard.search.apply(ev),
            InputFor::Reminder => self.remind_edit.apply(ev),
            InputFor::Site => self.site_edit.apply(ev),
            InputFor::Field => self.field_edit.apply(ev),
            InputFor::Bento | InputFor::Minutes => return,
        };
        match (what, outcome) {
            (_, Outcome::Unchanged) => {}
            (_, Outcome::Cancel) => self.close_input(),
            (InputFor::Search, Outcome::Changed) => {
                self.modules.clipboard.page = 0;
                self.modules.clipboard.selected = 0;
                self.modules.clipboard.refresh(&self.data_ctx());
                self.draw_clip();
            }
            (InputFor::Search, Outcome::Move(d)) => {
                self.modules.clipboard.move_selection(d);
                self.draw_clip();
                self.queue_clip_thumbs();
            }
            (InputFor::Search, Outcome::Submit) => {
                let m = &self.modules.clipboard;
                if let Some(r) = m.items.get(m.selected) {
                    self.worker.send(Job::Clipboard(ClipJob::CopyBack {
                        id: r.id,
                        paste: true,
                    }));
                }
            }
            (InputFor::Reminder, Outcome::Changed) => {
                self.remind_hint.clear();
                self.draw_remind();
            }
            (InputFor::Reminder, Outcome::Submit) => {
                let phrase = self.remind_edit.text().to_owned();
                self.submit_reminder(&phrase);
            }
            (InputFor::Reminder, Outcome::Move(_)) => {}
            (InputFor::Site, o) => self.site_key(o),
            (InputFor::Field, o) => self.field_key(o),
            (InputFor::Bento | InputFor::Minutes, _) => {}
        }
    }

    /// Clipboard rows or cards (the view's toggle or the Settings window).
    pub(super) fn clip_layout_toggle(&mut self) {
        self.settings.clip_list = !self.settings.clip_list;
        log!(
            "clipboard: layout {:?}",
            ClipLayout::from_list(self.settings.clip_list)
        );
        // Scripted runs never write the owner's settings.
        if self.opts.demo.is_none() {
            self.worker.send(Job::SaveSettings(self.settings.to_json()));
        }
        self.draw_clip();
        self.settings_refresh();
    }

    /// A click in the Clipboard view (pointer or demo).
    pub(super) fn clip_target(&mut self, t: ClipTarget) {
        match t {
            ClipTarget::Chip(i) => {
                let m = &mut self.modules.clipboard;
                m.filter = ClipFilter::ALL[i.min(ClipFilter::ALL.len() - 1)];
                m.page = 0;
                m.refresh(&Ctx {
                    worker: &self.worker,
                });
            }
            ClipTarget::Search => {
                let r = crate::render::data_view::field_rect(&self.content.clip.clear_rect());
                self.open_input(InputFor::Search, (r.x + 12.0, r.y + r.h));
            }
            ClipTarget::Layout => self.clip_layout_toggle(),
            ClipTarget::Clear => {
                self.worker.send(Job::Clipboard(ClipJob::Clear));
                self.modules.clipboard.refresh(&self.data_ctx());
            }
            ClipTarget::Card(i) => {
                let m = &self.modules.clipboard;
                if let Some(r) = m.visible().get(i) {
                    self.worker.send(Job::Clipboard(ClipJob::CopyBack {
                        id: r.id,
                        paste: false,
                    }));
                }
            }
            ClipTarget::Next => {
                let m = &mut self.modules.clipboard;
                m.page = next_page(m.page, m.items.len());
                self.draw_clip();
                self.queue_clip_thumbs();
            }
        }
    }

    /// Right-click on a clipboard card pins or unpins it.
    pub(super) fn clip_toggle_pin(&mut self, i: usize) {
        if let Some(r) = self.modules.clipboard.visible().get(i) {
            let (id, pinned) = (r.id, !r.pinned);
            self.worker
                .send(Job::Clipboard(ClipJob::Pin { id, pinned }));
            self.modules.clipboard.refresh(&self.data_ctx());
        }
    }

    pub(super) fn shelf_target(&mut self, t: ShelfTarget) {
        if let ShelfTarget::Next = t {
            self.modules.shelf.next_page();
            self.draw_shelf();
            self.request_shelf_thumbs();
        }
    }

    pub(super) fn shelf_remove(&mut self, i: usize) {
        if let Some(r) = self.modules.shelf.visible().get(i) {
            self.worker.send(Job::Shelf(ShelfJob::Remove(r.id)));
        }
    }

    /// Pointer moved with the button down after a press on a shelf item: past the threshold,
    /// the drag-out starts (returned paths; the window procedure runs the modal loop).
    pub(super) fn shelf_drag_check(&mut self, p: (f32, f32)) -> Option<Vec<String>> {
        let (i, start) = self.shelf_press?;
        if (p.0 - start.0).hypot(p.1 - start.1) < DRAG_START_DIP {
            return None;
        }
        self.shelf_press = None;
        let path = self.modules.shelf.visible().get(i)?.path.clone();
        log!("shelf: drag out");
        Some(vec![path])
    }

    pub(super) fn remind_target(&mut self, t: RemindTarget) {
        match t {
            RemindTarget::Field => {
                let r = crate::render::data_view::remind_field();
                self.open_input(InputFor::Reminder, (r.x + 12.0, r.y + r.h));
            }
            RemindTarget::Done(i) => {
                if let Some(r) = self.modules.reminders.upcoming.get(i) {
                    let id = r.id;
                    let ctx = Ctx {
                        worker: &self.worker,
                    };
                    self.modules.reminders.done(id, &ctx);
                }
            }
        }
    }

    /// `--demo --scenario clipboard|shelf|reminders`: the intents a pointer or the keyboard
    /// would fire (scripts\data.ps1 measures around them).
    pub(super) fn demo_data(&mut self, step: u8) {
        log!("demo data step {step}");
        match step {
            // Clipboard: open the view, filter, copy the newest back, collapse.
            STEP_CLIP_OPEN => self.open_tab(Tab::Clipboard),
            STEP_CLIP_IMAGES => self.clip_target(ClipTarget::Chip(3)),
            STEP_CLIP_ALL => self.clip_target(ClipTarget::Chip(0)),
            STEP_CLIP_LAYOUT => self.clip_target(ClipTarget::Layout),
            STEP_CLIP_COPY => self.clip_target(ClipTarget::Card(0)),
            STEP_COLLAPSE => {
                if self.state == IslandState::Expanded {
                    self.apply_intent(Intent::ToggleOpen);
                }
            }
            // Shelf: feed the drop target a shell data object for the test folder, as OLE would.
            STEP_SHELF_DROP => self.demo_drop(),
            STEP_SHELF_OPEN => self.open_tab(Tab::Shelf),
            // Reminders: the phrase the input's Enter would submit, then Done on the alert.
            STEP_REMIND_SUBMIT => self.submit_reminder("in 5s gate check"),
            STEP_REMIND_DONE => self.reminder_alert(Some(AlertAction::Done)),
            STEP_REMIND_OPEN => {
                self.open_tab(Tab::Widgets);
                self.set_widgets_remind(true);
            }
            _ => {}
        }
    }

    fn open_tab(&mut self, tab: Tab) {
        self.select_tab(tab);
        if self.state != IslandState::Expanded {
            self.apply_intent(Intent::ToggleOpen);
        }
    }

    fn demo_drop(&mut self) {
        let Some(dir) = self.opts.shelf_test.clone() else {
            log!("shelf: no --shelf-test folder");
            return;
        };
        let mut paths: Vec<String> = std::fs::read_dir(&dir)
            .map(|rd| {
                rd.filter_map(|e| e.ok())
                    .map(|e| e.path().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        paths.sort();
        paths.truncate(DEMO_DROP_FILES);
        let Some(reg) = self.drop_target.as_ref() else {
            log!("shelf: no drop target");
            return;
        };
        let r = dragdrop::data_object(&paths)
            .and_then(|data| dragdrop::simulate_drop(reg.target(), &data));
        if let Err(e) = r {
            log!("shelf: simulated drop failed {:?}", e.code());
        }
    }
}

/// Files the shelf demo drops.
pub const DEMO_DROP_FILES: usize = 20;
pub const STEP_CLIP_OPEN: u8 = 0;
pub const STEP_CLIP_IMAGES: u8 = 1;
pub const STEP_CLIP_ALL: u8 = 2;
pub const STEP_CLIP_COPY: u8 = 3;
pub const STEP_CLIP_LAYOUT: u8 = 10;
pub const STEP_COLLAPSE: u8 = 4;
pub const STEP_SHELF_DROP: u8 = 5;
pub const STEP_SHELF_OPEN: u8 = 6;
pub const STEP_REMIND_SUBMIT: u8 = 7;
pub const STEP_REMIND_DONE: u8 = 8;
pub const STEP_REMIND_OPEN: u8 = 9;
