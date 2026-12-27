//! Feature modules (ARCHITECTURE §2, §9). Each lives in its own folder and implements `Module`;
//! modules never call each other, the app routes `AppEvent`s to them.

pub mod agents;
pub mod calendar;
pub mod capture;
pub mod clipboard;
pub mod creator;
pub mod deck;
pub mod focus;
pub mod game;
pub mod hud;
pub mod media;
pub mod mic;
pub mod notifications;
pub mod reminders;
pub mod shelf;
pub mod taskbar;
pub mod tools;
pub mod wallpaper;
pub mod webdrawer;
pub mod widgets;

use windows::core::Result;

use crate::event::AppEvent;
use crate::worker::Worker;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModuleId {
    Media,
    Hud,
    Mic,
    Notifications,
    Tools,
    Clipboard,
    Shelf,
    Reminders,
    Web,
    Creator,
    Agents,
    Deck,
    Taskbar,
    Capture,
    Focus,
}

/// What a module may use while handling a call on T0.
pub struct Ctx<'a> {
    pub worker: &'a Worker,
}

pub trait Module {
    fn id(&self) -> ModuleId;
    /// Register OS hooks only. Must not allocate more than 64 KB or start a thread that polls.
    fn start(&mut self, ctx: &Ctx) -> Result<()>;
    /// Runs on T0. Must return in under 1 ms; push anything slower to ctx.worker.
    fn on_event(&mut self, ev: &AppEvent, ctx: &Ctx);
    /// Release every handle, COM object, thread and buffer the module owns.
    fn stop(&mut self, ctx: &Ctx);
}

/// Every built module. The app reaches each by name for its view and broadcasts lifecycle
/// events through `each`.
pub struct Registry {
    pub media: media::MediaModule,
    pub hud: hud::HudModule,
    pub mic: mic::MicModule,
    pub notifications: notifications::NotificationsModule,
    pub tools: tools::ToolsModule,
    pub clipboard: clipboard::ClipboardModule,
    pub shelf: shelf::ShelfModule,
    pub reminders: reminders::RemindersModule,
    pub web: webdrawer::WebModule,
    pub creator: creator::CreatorModule,
    pub agents: agents::AgentsModule,
    pub deck: deck::DeckModule,
    pub taskbar: taskbar::TaskbarModule,
    pub capture: capture::CaptureModule,
    pub focus: focus::FocusModule,
    /// The next calendar event (no listeners: the app's timer drives it).
    pub calendar: calendar::Calendar,
}

impl Registry {
    pub fn new(lyrics_enabled: bool, tool_sink: Option<std::path::PathBuf>) -> Self {
        Self {
            media: media::MediaModule::new(lyrics_enabled),
            hud: hud::HudModule::new(),
            mic: mic::MicModule::new(),
            notifications: notifications::NotificationsModule::new(),
            capture: capture::CaptureModule::new(tool_sink.clone()),
            tools: tools::ToolsModule::new(tool_sink),
            clipboard: clipboard::ClipboardModule::new(),
            shelf: shelf::ShelfModule::new(),
            reminders: reminders::RemindersModule::new(),
            web: webdrawer::WebModule::new(),
            creator: creator::CreatorModule::new(),
            agents: agents::AgentsModule::new(),
            deck: deck::DeckModule::new(),
            taskbar: taskbar::TaskbarModule::new(),
            focus: focus::FocusModule::new(),
            calendar: calendar::Calendar::default(),
        }
    }

    /// Modules whose listeners register at once (the media session list drives the pill).
    pub fn each_early(&mut self, mut f: impl FnMut(&mut dyn Module)) {
        f(&mut self.media);
        f(&mut self.tools);
    }

    /// Modules whose listeners register after the start-up trim (`App::late_start`), so their
    /// initialisation pages are not part of the start-up peak.
    pub fn each_late(&mut self, mut f: impl FnMut(&mut dyn Module)) {
        f(&mut self.hud);
        f(&mut self.mic);
        f(&mut self.notifications);
        f(&mut self.clipboard);
        f(&mut self.shelf);
        f(&mut self.reminders);
        f(&mut self.web);
        f(&mut self.creator);
        f(&mut self.agents);
        f(&mut self.deck);
        f(&mut self.taskbar);
        f(&mut self.focus);
    }

    pub fn each(&mut self, mut f: impl FnMut(&mut dyn Module)) {
        f(&mut self.media);
        f(&mut self.hud);
        f(&mut self.mic);
        f(&mut self.notifications);
        f(&mut self.tools);
        f(&mut self.clipboard);
        f(&mut self.shelf);
        f(&mut self.reminders);
        f(&mut self.web);
        f(&mut self.creator);
        f(&mut self.agents);
        f(&mut self.deck);
        f(&mut self.taskbar);
        f(&mut self.capture);
        f(&mut self.focus);
    }
}
