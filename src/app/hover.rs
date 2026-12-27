//! Hover and press: which button is under the pointer, as a `Spot` for the shared highlight.

use super::App;
use crate::intent::ViewTarget;
use crate::log;
use crate::modules::media::Control;
use crate::render::agents_view::{self, AgentsTarget};
use crate::render::ask_view::{self, AskTarget};
use crate::render::button::Spot;
use crate::render::card::Tab;
use crate::render::controls_view::{self, ControlTarget};
use crate::render::data_view::{self, RemindTarget, ShelfTarget};
use crate::render::focus_view::{self, FocusTarget};
use crate::render::island::IslandState;
use crate::render::web_view::{self, WebTarget};
use crate::render::{deck_view, media_view, notif_view, stream_view, widgets_view};

impl App {
    /// The pointer is at `p` (card-local DIP), or gone. Never from the tick.
    pub(super) fn hover_at(&mut self, p: Option<(f32, f32)>, pressed: bool) {
        let (mut card, mut pill) = (None, None);
        if let Some(p) = p {
            match self.state {
                IslandState::Expanded => card = self.view_target(p).and_then(|t| self.view_spot(t)),
                IslandState::Alert => pill = self.alert_spot(p),
                _ => {}
            }
        }
        if let Err(e) = self.content.set_highlight(card, pill, pressed) {
            log!("highlight: {:?}", e.code());
        }
    }

    /// The button of the permission card or the reminder alert under `p`.
    fn alert_spot(&self, p: (f32, f32)) -> Option<Spot> {
        let f = self.island.frame(self.mode, &self.layout);
        let w = f.w / f.scale;
        if self.pending_ask.is_some() || self.event_card.is_some() {
            let card = self.content.ask.width();
            let [deny, allow, close] = ask_view::ask_rects(w, card);
            return match ask_view::ask_hit(p, (w, f.h / f.scale), card)? {
                AskTarget::Allow => Some(Spot::capsule(allow).light(self.accent_light())),
                AskTarget::Deny => Some(Spot::capsule(deny)),
                AskTarget::Dismiss => Some(Spot::capsule(close)),
                AskTarget::Focus => None,
            };
        }
        if self.content.alert_reminder {
            return data_view::alert_buttons(w)
                .into_iter()
                .find(|r| r.contains(p))
                .map(Spot::capsule);
        }
        None
    }

    fn accent_light(&self) -> bool {
        crate::render::theme::THEMES[self.theme].accent_is_light()
    }

    /// The button behind a view's target; None for what answers the pointer in its own way
    /// (sliders, the scrubber, text fields, the tab strip).
    fn view_spot(&self, t: ViewTarget) -> Option<Spot> {
        let light = self.accent_light();
        match t {
            ViewTarget::Media(c) => match c {
                Control::Scrub(_) | Control::Volume(_) => None,
                c => media_view::button_rect(c).map(Spot::capsule),
            },
            ViewTarget::Gear => None,
            ViewTarget::Controls(ControlTarget::Slider(..)) => None,
            ViewTarget::Controls(ControlTarget::Tile(t)) => {
                let i = controls_view::TILES.iter().position(|x| *x == t)?;
                self.content
                    .controls
                    .available(i)
                    .then(|| Spot::tile(controls_view::tile_rect(i)))
            }
            ViewTarget::Controls(ControlTarget::Power(m)) => {
                Some(Spot::capsule(controls_view::segment_rect(m.index())))
            }
            ViewTarget::Clip(t) => self.content.clip.spot(t),
            ViewTarget::Shelf(ShelfTarget::Item(i)) => Some(Spot::tile(data_view::shelf_tile(i))),
            ViewTarget::Shelf(ShelfTarget::Next) => Some(Spot::capsule(data_view::next_rect(
                data_view::SHELF_H,
                crate::render::card::VIEW_TOP,
            ))),
            ViewTarget::Remind(RemindTarget::Field) => None,
            ViewTarget::Remind(RemindTarget::Done(i)) => {
                Some(Spot::capsule(data_view::done_rect(i)))
            }
            ViewTarget::Widgets(_) => Some(Spot::capsule(widgets_view::bell_rect())),
            ViewTarget::Web(WebTarget::Site(i)) => Some(Spot::tile(web_view::cell_rect(i))),
            ViewTarget::Web(WebTarget::Add) => Some(Spot::tile(web_view::cell_rect(
                self.modules.web.sites.len(),
            ))),
            ViewTarget::Web(WebTarget::Field) => None,
            ViewTarget::Stream(t) => {
                let i = stream_view::TILES.iter().position(|x| *x == t.0)?;
                Some(Spot::tile(stream_view::tile_rect(i)))
            }
            ViewTarget::Focus(t) => {
                let chosen = self.content.focus.chosen();
                Some(match t {
                    FocusTarget::Preset(i) => Spot::capsule(focus_view::chip_rect(i.into()))
                        .light(light && chosen == Some(i.into())),
                    FocusTarget::Minus => Spot::capsule(focus_view::minus_rect()),
                    FocusTarget::Plus => Spot::capsule(focus_view::plus_rect()),
                    FocusTarget::Start => Spot::capsule(focus_view::start_rect()).light(light),
                    FocusTarget::PauseResume => {
                        Spot::capsule(focus_view::action_rect(0)).light(light)
                    }
                    FocusTarget::Extend => Spot::capsule(focus_view::action_rect(1)),
                    FocusTarget::End => Spot::capsule(focus_view::action_rect(2)),
                })
            }
            ViewTarget::Agents(AgentsTarget::Row(i)) => Some(Spot::tile(agents_view::row_rect(i))),
            ViewTarget::Agents(AgentsTarget::Setup(i)) => {
                Some(Spot::capsule(agents_view::pill_rect(i)))
            }
            ViewTarget::Deck(t) => Some(match t.0 {
                deck_view::DeckTile::NetworkSettings => Spot::capsule(deck_view::notice_button(0)),
                deck_view::DeckTile::TryAgain => {
                    Spot::capsule(deck_view::notice_button(1)).light(true)
                }
                t => Spot::tile(deck_view::tile_rect(
                    deck_view::TILES.iter().position(|x| *x == t)?,
                )),
            }),
            ViewTarget::NotifSettings => Some(Spot::capsule(notif_view::button_rect()).light(true)),
        }
    }

    /// `--hover-at` (screenshot aid): the highlight as if the pointer were there.
    pub(super) fn hover_test(&mut self) {
        if let Some(p) = self.opts.hover_at {
            log!("hover test: tab {:?}", Tab::index(self.island.tab()));
            self.hover_at(Some(p), false);
        }
    }
}
