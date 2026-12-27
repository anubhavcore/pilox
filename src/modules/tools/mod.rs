//! Region snip and eyedropper (ARCHITECTURE §9.14). Cold tier: the overlay window, its GDI
//! objects and the screen snapshot exist only between the hotkey (or the `--demo` intent) and
//! completion. A snip goes to the clipboard and to `Pictures\Pilox`; a colour goes to the
//! clipboard as `#RRGGBB`. With `--sink <dir>` (scripts only) both go to files in that folder
//! instead, so a test never touches the owner's clipboard or Pictures.

use std::path::PathBuf;

use windows::core::Result;
use windows::Win32::Foundation::HWND;

use super::hud::{HudAlert, Note};
use super::{Ctx, Module, ModuleId};
use crate::event::{post_event, AppEvent};
use crate::log;
use crate::platform::clipboard;
use crate::platform::overlay::{self, Overlay, ToolKind, ToolResult};
use crate::worker::Job;

fn tool_sink(r: ToolResult) {
    post_event(AppEvent::ToolDone(r));
}

pub struct ToolsModule {
    overlay: Option<Overlay>,
    sink: Option<PathBuf>,
}

impl ToolsModule {
    pub fn new(sink: Option<PathBuf>) -> Self {
        Self {
            overlay: None,
            sink,
        }
    }

    /// Opens a tool; a second hotkey while one is open is ignored.
    pub fn open(&mut self, kind: ToolKind) {
        if self.overlay.is_some() {
            return;
        }
        match Overlay::open(kind, tool_sink) {
            Ok(o) => {
                log!("tools: {kind:?} open");
                self.overlay = Some(o);
            }
            Err(e) => log!("tools: {kind:?} overlay failed {:?}", e.code()),
        }
    }

    /// `--demo`: completes the open tool as the pointer would.
    pub fn demo_complete(&mut self, a: (i32, i32), b: (i32, i32)) {
        if let Some(o) = self.overlay.as_mut() {
            o.complete_at(a, b);
        }
    }

    /// The overlay reported its result: destroy it (window, GDI objects, snapshot) and deliver.
    /// Returns the alert to show.
    pub fn done(&mut self, r: ToolResult, owner: HWND, ctx: &Ctx) -> Option<HudAlert> {
        let kind = self.overlay.take().map(|o| o.kind());
        log!("tools: {kind:?} done {r:?}");
        match r {
            ToolResult::Cancelled => None,
            ToolResult::Colour(c) => {
                let text = overlay::hex(c);
                match &self.sink {
                    Some(dir) => {
                        ctx.worker.send(Job::WriteFile(
                            dir.join("colour.txt"),
                            text.clone().into_bytes(),
                        ));
                    }
                    None => {
                        if let Err(e) = clipboard::set_text(owner, &text) {
                            log!("tools: clipboard failed {:?}", e.code());
                            return None;
                        }
                    }
                }
                Some(HudAlert::Text(Note::Copy, format!("Copied {text}")))
            }
            ToolResult::Snip { w, h, pixels } => {
                match &self.sink {
                    Some(dir) => {
                        ctx.worker.send(Job::SavePng {
                            path: Some(dir.join("snip.png")),
                            w,
                            h,
                            pixels,
                            copy_to: None,
                        });
                    }
                    None => {
                        if let Err(e) = clipboard::set_dib(owner, w, h, &pixels) {
                            log!("tools: clipboard failed {:?}", e.code());
                        }
                        ctx.worker.send(Job::SavePng {
                            path: None,
                            w,
                            h,
                            pixels,
                            copy_to: None,
                        });
                    }
                }
                Some(HudAlert::Text(Note::Copy, "Snip copied".to_owned()))
            }
        }
    }
}

impl Module for ToolsModule {
    fn id(&self) -> ModuleId {
        ModuleId::Tools
    }

    fn start(&mut self, _ctx: &Ctx) -> Result<()> {
        Ok(())
    }

    fn on_event(&mut self, _ev: &AppEvent, _ctx: &Ctx) {}

    fn stop(&mut self, _ctx: &Ctx) {
        self.overlay = None;
    }
}
