//! The app's agents routing (Phase 8, ARCHITECTURE §9.2): hook lines into the session table,
//! the Agents tab, the alert on "needs" states and the click that focuses the agent's window.
//! The Connect / Disconnect pills are the owner's action: T2 edits the agent's config, and no
//! demo ever reads or writes it.

use std::sync::Arc;

use crate::cli::Scenario;
use crate::intent::{Intent, IslandState};
use crate::log;
use crate::modules::agents::connect::{Agent, Status, Statuses};
use crate::modules::agents::plan::{PlanOp, Step};
use crate::modules::agents::usage;
use crate::modules::agents::{age_label, drop_stale, hook, AgentEvent, Progress, Session};
use crate::modules::deck::pairing::{PairAnswer, PairAsk};
use crate::modules::hud::{HudAlert, Note};
use crate::platform::window;
use crate::render::agents_view::{AgentRow, AgentsTarget, RowState, AGENT_ROWS, ROWS};
use crate::render::ask_view::AskTarget;
use crate::render::card::Tab;
use crate::worker::{AgentsSetup, Job, P8Job};

use super::App;

/// Moves the open Agents tab's times along; armed only while that tab shows a working agent.
pub(super) const TIMER_AGENTS: usize = 43;
const AGENTS_MS: u32 = 1000;

/// A "needs" alert stays up as long as a mirrored toast.
const AGENT_ALERT_MS: u32 = 4000;

/// The question on the island's card; it stays until it is answered.
#[derive(Debug)]
pub enum PendingAsk {
    /// An agent's permission request.
    Agent {
        id: u32,
        /// The session line it came with (agent, session, folder, pid); its state is replaced
        /// when the request ends.
        line: hook::Line,
        tool: String,
    },
    /// A phone with the right PIN wants to pair.
    Phone(Arc<PairAsk>),
}

/// The session state a request leaves behind: the tool runs after Allow; anything else hands
/// the turn back (the terminal prompts after a dismiss, and its own Notification follows).
/// Pure.
pub fn after_ask(d: Option<hook::AskDecision>) -> &'static str {
    match d {
        Some(hook::AskDecision::Allow) => "running",
        _ => "thinking",
    }
}

/// The island has no room for a permission card and will not have it soon: hidden, or lent to a
/// game or the web drawer. The agent waits for the hook, so its own prompt has to take over.
/// Pure.
pub fn no_card(s: IslandState) -> bool {
    matches!(
        s,
        IslandState::Hidden | IslandState::GameStrip | IslandState::Drawer
    )
}

/// The alert text for a session that needs the owner. Pure.
pub fn alert_text(agent: &str, needs_approval: bool, project: &str) -> String {
    format!(
        "{} needs {} \u{00B7} {project}",
        hook::agent_name(agent),
        if needs_approval { "approval" } else { "input" }
    )
}

/// The notice for a session that just finished. Pure.
pub fn finished_text(agent: &str, project: &str) -> String {
    format!("{} finished \u{00B7} {project}", hook::agent_name(agent))
}

/// A row's second line: who, how far, and how long (the turn's time while it works, else how
/// long ago it last spoke). Pure.
pub fn source_text(s: &Session, now_ms: u64) -> String {
    let mut t = hook::agent_name(&s.agent).to_owned();
    if let Some(Progress::Steps { done, all }) = s.progress() {
        t.push_str(&format!(" \u{00B7} {done} of {all}"));
    }
    let time = if s.state.busy() {
        age_label(now_ms.saturating_sub(s.turn_ms))
    } else {
        match age_label(now_ms.saturating_sub(s.updated_ms)) {
            a if a == "now" => a,
            a => format!("{a} ago"),
        }
    };
    // A turn that has only just begun has no time worth reading.
    if !(s.state.busy() && time == "now") {
        t.push_str(&format!(" \u{00B7} {time}"));
    }
    t
}

/// The pill agents in row order.
const SETUP_AGENTS: [Agent; 2] = [Agent::Claude, Agent::Codex];

/// Codex runs a new hook only after its owner trusts it once.
const CODEX_TRUST: &str = "Connected, trust it in /hooks";

/// The three agent rows. `setup` is None until T2 has read it (always in a demo); `busy`
/// while a job runs. Pure.
/// "86% of 5 h, until 14:20": the row's second half once an agent's limits are known.
fn usage_text(w: &usage::Window, now: i64) -> String {
    let left = (w.resets - now).max(0);
    let until = crate::platform::time::local_of_unix(w.resets).map_or_else(String::new, |t| {
        if left < 86_400 {
            format!(" \u{00B7} until {}", crate::platform::time::time_string(&t))
        } else {
            format!(" \u{00B7} {} days left", (left + 43_200) / 86_400)
        }
    });
    let span = usage::span(w.minutes);
    let the = if span.starts_with(|c: char| c.is_ascii_digit()) {
        ""
    } else {
        "the "
    };
    format!("{:.0}% of {the}{span}{until}", w.used)
}

/// The one-time warning. Pure.
fn limit_text(agent: &str, w: &usage::Window) -> String {
    format!(
        "{agent}: {:.0}% of the {} used",
        w.used,
        usage::span(w.minutes)
    )
}

pub fn agent_rows(setup: Option<&Statuses>, busy: bool, demo: bool) -> [AgentRow; AGENT_ROWS] {
    let row = |name: &'static str, st: Option<&Status>| {
        let status = match st {
            _ if busy => "Working\u{2026}",
            None if demo => "Connected",
            None => "Not checked",
            Some(s) => s.label(),
        };
        let button = match st {
            Some(Status::Failed(_)) => None,
            Some(Status::Connected) => Some("Disconnect"),
            // A demo reads nobody's settings: its rows look as they do for somebody who uses both.
            None if demo => Some("Disconnect"),
            _ => Some("Connect"),
        };
        AgentRow {
            name,
            status,
            button,
            usage: None,
        }
    };
    let antigravity = match setup {
        Some(s) if s.antigravity => "Installed, no hook support",
        Some(_) => "Not installed",
        None if demo => "Not installed",
        None => "Not checked",
    };
    [
        row("Claude Code", setup.map(|s| &s.claude)),
        row("Codex", setup.map(|s| &s.codex)),
        AgentRow {
            name: "Antigravity",
            status: antigravity,
            button: None,
            usage: None,
        },
    ]
}

impl App {
    pub(super) fn on_agents(&mut self, ev: AgentEvent) {
        let l = match ev {
            AgentEvent::Line(l) => l,
            AgentEvent::Setup(s) => {
                self.modules.agents.setup = Some(s);
                self.modules.agents.setup_busy = false;
                self.draw_agents();
                self.settings_refresh();
                return;
            }
            AgentEvent::Usage(u) => return self.on_agents_usage(u),
            AgentEvent::Ask { id, ask } => return self.on_ask(id, ask),
            AgentEvent::AskGone { id } => {
                if matches!(&self.pending_ask, Some(PendingAsk::Agent { id: i, .. }) if *i == id) {
                    log!("agents: ask gone id={id}");
                    self.clear_ask(None);
                }
                return;
            }
        };
        // The state name only: never the session, the folder or a tool's input.
        log!("agents: line agent={} state={}", l.agent, l.state);
        let now = self.now_ms();
        let alert = self.modules.agents.on_line(l, now).map(|s| {
            let done = s.state == hook::State::Done;
            let text = if done {
                finished_text(&s.agent, s.project())
            } else {
                alert_text(&s.agent, s.state == hook::State::NeedsApproval, s.project())
            };
            (text, s.pid, done)
        });
        // The permission card is the alert while a request waits.
        let alert = alert.filter(|_| {
            self.pending_ask.is_none() && self.peek_ok(crate::modules::focus::PeekKind::AgentAlert)
        });
        if let Some((text, pid, done)) = alert {
            if done {
                self.agent_done_unseen = true;
                self.agents_read_usage();
            }
            self.hud_alert(
                HudAlert::Text(if done { Note::Done } else { Note::Ask }, text),
                AGENT_ALERT_MS,
            );
            if self.state == IslandState::Alert {
                self.agent_alert = Some(pid);
                log!("agents: {}", if done { "finished notice" } else { "alert" });
            }
        }
        self.draw_agents();
    }

    pub(super) fn draw_agents(&mut self) {
        let now = self.now_ms();
        let open = self.state == IslandState::Expanded && self.island.tab() == Tab::Agents;
        if drop_stale(
            &mut self.modules.agents.sessions,
            now,
            crate::platform::procs::alive,
        ) {
            log!("agents: a closed session left the list");
        }
        let busy = self.modules.agents.sessions.iter().any(|s| s.state.busy());
        if open && busy {
            window::set_timer(&self.proxy, TIMER_AGENTS, AGENTS_MS);
        } else {
            window::kill_timer(&self.proxy, TIMER_AGENTS);
        }
        if !open {
            let c = &mut self.content;
            if let Err(e) = c.agents.rest(&c.agent_motion) {
                log!("agents view: {:?}", e.code());
            }
            return;
        }
        let rows: Vec<RowState> = self
            .modules
            .agents
            .sessions
            .iter()
            .take(ROWS)
            .map(|s| RowState {
                title: s.project().to_owned(),
                source: source_text(s, now),
                chip: s.state.label(),
                needs: s.state.needs(),
                progress: s.progress(),
            })
            .collect();
        let a = &self.modules.agents;
        let mut agents = agent_rows(a.setup.as_ref(), a.setup_busy, self.opts.demo.is_some());
        let codex = a.setup.as_ref().map(|s| &s.codex);
        if codex == Some(&Status::Connected) && !a.codex_heard && !a.setup_busy {
            agents[1].status = CODEX_TRUST;
        }
        let clock = crate::platform::time::unix_now();
        for (row, u) in agents.iter_mut().zip(self.modules.agents.usage) {
            let shown = row.button == Some("Disconnect") || crate::platform::instance::test();
            if let Some(w) = u.and_then(|u| u.tightest(clock)).filter(|_| shown) {
                row.usage = Some((usage_text(&w, clock), w.used / 100.0));
            }
        }
        let motion = self.motion_on();
        let c = &mut self.content;
        let loops = (&c.agent_motion, motion);
        if let Err(e) = c.agents.set(&self.shaper, &rows, &agents, loops) {
            log!("agents view: {:?}", e.code());
        }
    }

    /// One setup job to T2, never from a demo (a demo must not read the owner's config).
    fn agents_setup_job(&mut self, op: AgentsSetup) {
        if self.opts.demo.is_some() || self.modules.agents.setup_busy {
            return;
        }
        self.modules.agents.setup_busy = true;
        self.worker.send(Job::P8(P8Job::AgentsSetup(op)));
        self.draw_agents();
        self.settings_refresh();
    }

    /// The owner opened the Agents tab (pointer): read each agent's hook state.
    pub(super) fn agents_tab_opened(&mut self) {
        self.agents_setup_job(AgentsSetup::Status);
        self.agents_read_usage();
    }

    /// The agents' limits, read on T2. Never from a demo or a scripted run, which must not read
    /// the owner's files.
    fn agents_read_usage(&self) {
        if self.opts.demo.is_none() && !crate::platform::instance::test() {
            self.worker.send(Job::P8(P8Job::AgentsUsage));
        }
    }

    /// New limits: the tab shows them, and a limit that is nearly spent is said once.
    pub(super) fn on_agents_usage(&mut self, u: [Option<usage::Usage>; 2]) {
        self.modules.agents.usage = u;
        let now = crate::platform::time::unix_now();
        for (i, name) in ["Claude Code", "Codex"].into_iter().enumerate() {
            let said = &mut self.modules.agents.warned[i];
            let Some(w) = u[i].and_then(|u| usage::warning(&u, now, said)) else {
                continue;
            };
            if self.pending_ask.is_none()
                && self.state != IslandState::Expanded
                && self.peek_ok(crate::modules::focus::PeekKind::AgentAlert)
            {
                self.hud_alert(
                    HudAlert::Text(Note::Info, limit_text(name, &w)),
                    AGENT_ALERT_MS,
                );
            }
        }
        self.draw_agents();
    }

    /// A click in the Agents tab (pointer only).
    pub(super) fn agents_target(&mut self, t: AgentsTarget) {
        match t {
            AgentsTarget::Row(i) => {
                if let Some(s) = self.modules.agents.sessions.get(i) {
                    self.worker.send(Job::P8(P8Job::AgentFocus(s.pid)));
                }
            }
            AgentsTarget::Setup(i) => self.agents_setup_click(i),
        }
    }

    /// The Connect / Disconnect pill of setup row `i` (the Agents tab or the Settings window).
    pub(super) fn agents_setup_click(&mut self, i: usize) {
        let Some(&agent) = SETUP_AGENTS.get(i) else {
            return;
        };
        let connected = self.modules.agents.setup.as_ref().is_some_and(|s| {
            let st = if agent == Agent::Claude {
                &s.claude
            } else {
                &s.codex
            };
            *st == Status::Connected
        });
        self.agents_setup_job(if connected {
            AgentsSetup::Disconnect(agent)
        } else {
            AgentsSetup::Connect(agent)
        });
    }

    /// The island was clicked while an agent's alert showed: its window comes forward.
    pub(super) fn agent_alert_click(&mut self) -> bool {
        match self.agent_alert.take() {
            Some(pid) if self.state == IslandState::Alert => {
                self.worker.send(Job::P8(P8Job::AgentFocus(pid)));
                self.apply_intent(crate::intent::Intent::AlertTimer);
                true
            }
            _ => false,
        }
    }

    /// A permission request arrived (the pipe holds it until the card is answered). Only the
    /// id is logged: never the tool's input or its summary.
    fn on_ask(&mut self, id: u32, ask: hook::AskLine) {
        if self.pending_ask.is_some() {
            // One card at a time (only a demo's fake can overlap a real request): the newer
            // one falls back to the terminal prompt.
            self.modules.agents.answer(id, hook::AskDecision::Dismiss);
            log!("agents: ask id={id} refused, one pending");
            return;
        }
        let now = self.now_ms();
        if no_card(self.state) {
            self.modules.agents.answer(id, hook::AskDecision::Dismiss);
            log!("agents: ask id={id} left to the agent, no room for a card");
            let _ = self.modules.agents.on_line(ask.line, now);
            self.draw_agents();
            return;
        }
        self.draw(|c, s| c.show_ask(s, &ask.tool, &ask.summary));
        if !self.content.ask.whole() {
            // Allow runs all of a command, so a card that cannot show all of it does not ask.
            self.modules.agents.answer(id, hook::AskDecision::Dismiss);
            log!("agents: ask id={id} left to the agent, too long for the card");
            self.on_agents(AgentEvent::Line(ask.line));
            return;
        }
        log!("agents: ask id={id}");
        // The card is this transition's alert: the table's notice is not used.
        let _ = self.modules.agents.on_line(ask.line.clone(), now);
        self.hold_card(PendingAsk::Agent {
            id,
            line: ask.line,
            tool: ask.tool,
        });
        self.draw_agents();
    }

    /// A phone gave the right PIN and waits: the owner says whether it may control this PC.
    pub(super) fn on_pair_ask(&mut self, ask: Arc<PairAsk>) {
        if self.opts.demo.is_some() && self.opts.scenario != Scenario::Pairing {
            log!("deck: pairing allowed (scripted run)");
            ask.answer(PairAnswer::Allow);
            return;
        }
        if self.pending_ask.is_some() || no_card(self.state) {
            log!("deck: pairing not asked, no room for a card");
            ask.answer(PairAnswer::Later);
            return;
        }
        log!("deck: pairing asked");
        self.draw(|c, s| c.show_pair(s, ask.phone));
        self.hold_card(PendingAsk::Phone(ask));
    }

    /// The phone stopped waiting: its card goes.
    pub(super) fn on_pair_over(&mut self, ask: &Arc<PairAsk>) {
        if matches!(&self.pending_ask, Some(PendingAsk::Phone(a)) if Arc::ptr_eq(a, ask)) {
            log!("deck: pairing over, nobody answered");
            self.clear_ask(None);
        }
    }

    /// Holds the island in the Alert shape around the card just drawn, until it is answered.
    fn hold_card(&mut self, ask: PendingAsk) {
        self.agent_alert = None;
        self.event_card = None;
        self.pending_ask = Some(ask);
        self.hover.held = true;
        if self.state == IslandState::Alert {
            window::kill_timer(&self.proxy, super::TIMER_ALERT);
            self.reveal_peek();
            self.start_animation();
        } else {
            self.apply_intent(Intent::Alert);
        }
    }

    /// The question ended (`d`: the owner's answer; None: whoever asked went away). The card
    /// fades out with the Alert shape; the session's state moves on so the hold lets go.
    fn clear_ask(&mut self, d: Option<hook::AskDecision>) {
        let Some(p) = self.pending_ask.take() else {
            return;
        };
        self.hover.held = false;
        if let PendingAsk::Agent {
            line: mut l, tool, ..
        } = p
        {
            l.plan = None;
            l.state = after_ask(d).into();
            l.detail = if l.state == "running" {
                tool
            } else {
                String::new()
            };
            let now = self.now_ms();
            let _ = self.modules.agents.on_line(l, now);
        }
        if self.state == IslandState::Alert {
            self.apply_intent(Intent::AlertTimer);
        }
        self.start_animation();
        self.draw_agents();
    }

    /// The owner answered the card (pointer or `--demo`).
    pub(super) fn answer_ask(&mut self, d: hook::AskDecision) {
        match &self.pending_ask {
            None => {
                log!("agents: no ask to answer");
                return;
            }
            Some(PendingAsk::Agent { id, .. }) => {
                log!("agents: ask {d:?} id={id}");
                // The demo's id 0 is never held by the pipe: ignored there.
                self.modules.agents.answer(*id, d);
            }
            // Its connection thread logs the answer.
            Some(PendingAsk::Phone(a)) => a.answer(match d {
                hook::AskDecision::Allow => PairAnswer::Allow,
                hook::AskDecision::Deny => PairAnswer::Deny,
                hook::AskDecision::Dismiss => PairAnswer::Later,
            }),
        }
        self.clear_ask(Some(d));
    }

    /// A click on the card.
    pub(super) fn ask_target(&mut self, t: AskTarget) {
        match t {
            AskTarget::Allow => self.answer_ask(hook::AskDecision::Allow),
            AskTarget::Deny => self.answer_ask(hook::AskDecision::Deny),
            AskTarget::Dismiss => self.answer_ask(hook::AskDecision::Dismiss),
            AskTarget::Focus => {
                if let Some(PendingAsk::Agent { line, .. }) = &self.pending_ask {
                    self.worker.send(Job::P8(P8Job::AgentFocus(line.pid)));
                }
            }
        }
    }

    /// `--demo`: a permission request as the pipe would deliver it, with id 0 (never held).
    pub(super) fn demo_ask(&mut self) {
        let ask = hook::AskLine {
            line: hook::Line {
                agent: "claude".into(),
                session: "demo".into(),
                cwd: "C:\\demo\\pilox".into(),
                pid: 0,
                state: "needs_approval".into(),
                detail: "Bash".into(),
                plan: None,
            },
            tool: "Bash".into(),
            summary: "cargo test".into(),
        };
        self.on_agents(AgentEvent::Ask { id: 0, ask });
    }

    /// settings.json's log file for other CLIs (T2 tails it).
    pub(super) fn agents_configure(&mut self) {
        let f = self.settings.agents.log_file.trim();
        let path = (!f.is_empty()).then(|| std::path::PathBuf::from(f));
        self.worker.send(Job::P8(P8Job::AgentsTail(path)));
    }

    /// `--demo`: a hook line as the pipe would deliver it (session `demo`, no real agent).
    pub(super) fn demo_agent_line(&mut self, state: &str, detail: &str) {
        let l = hook::Line {
            agent: "claude".into(),
            session: "demo".into(),
            cwd: "C:\\demo\\pilox".into(),
            pid: 0,
            state: state.into(),
            detail: detail.into(),
            // The demo agent keeps a list: two of five done once a tool runs.
            plan: match state {
                "running" => Some(PlanOp::Set(vec![
                    Step::Done,
                    Step::Done,
                    Step::Active,
                    Step::Pending,
                    Step::Pending,
                ])),
                "done" => Some(PlanOp::Finish),
                _ => None,
            },
        };
        self.on_agents(AgentEvent::Line(l));
        self.demo_usage();
    }

    /// Made-up limits: a demo or a scripted run never reads the owner's files.
    pub(super) fn demo_usage(&mut self) {
        let now = crate::platform::time::unix_now();
        let sample = |used: f32, minutes: u32| usage::Usage {
            windows: [
                Some(usage::Window {
                    used,
                    minutes,
                    resets: now + i64::from(minutes) * 30,
                }),
                None,
            ],
            at: now,
        };
        self.on_agents_usage([Some(sample(62.0, 300)), Some(sample(38.0, 10_080))]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_hands_the_session_on() {
        assert_eq!(after_ask(Some(hook::AskDecision::Allow)), "running");
        assert_eq!(after_ask(Some(hook::AskDecision::Deny)), "thinking");
        assert_eq!(after_ask(Some(hook::AskDecision::Dismiss)), "thinking");
        assert_eq!(after_ask(None), "thinking");
    }

    #[test]
    fn a_request_goes_back_to_the_agent_while_no_card_can_show() {
        use IslandState::*;
        for s in [Hidden, GameStrip, Drawer] {
            assert!(no_card(s), "{s:?}");
        }
        // Open or peeking: the card follows as soon as the island closes.
        for s in [Compact, Peek, Alert, Expanded] {
            assert!(!no_card(s), "{s:?}");
        }
    }

    #[test]
    fn alert_texts() {
        assert_eq!(
            alert_text("claude", true, "pilox"),
            "Claude Code needs approval \u{00B7} pilox"
        );
        assert_eq!(
            alert_text("codex", false, "x"),
            "Codex needs input \u{00B7} x"
        );
        assert_eq!(
            finished_text("claude", "pilox"),
            "Claude Code finished \u{00B7} pilox"
        );
    }

    #[test]
    fn the_second_line_says_how_far_and_how_long() {
        let mut s = Session {
            agent: "claude".into(),
            session: "a".into(),
            cwd: String::new(),
            pid: 0,
            state: hook::State::Thinking,
            updated_ms: 60_000,
            turn_ms: 10_000,
            plan: Default::default(),
        };
        assert_eq!(source_text(&s, 12_000), "Claude Code");
        assert_eq!(source_text(&s, 40_000), "Claude Code \u{00B7} 30 s");
        s.plan.apply(&PlanOp::Set(vec![Step::Done, Step::Active]));
        assert_eq!(
            source_text(&s, 130_000),
            "Claude Code \u{00B7} 1 of 2 \u{00B7} 2 min"
        );
        s.state = hook::State::Done;
        assert_eq!(
            source_text(&s, 80_000),
            "Claude Code \u{00B7} 1 of 2 \u{00B7} 20 s ago"
        );
        assert_eq!(
            source_text(&s, 60_000),
            "Claude Code \u{00B7} 1 of 2 \u{00B7} now"
        );
    }

    #[test]
    fn agent_rows_follow_the_setup() {
        let r = agent_rows(None, false, true);
        assert_eq!(r[0].status, "Connected");
        assert_eq!(r[0].button, Some("Disconnect"));
        assert_eq!(r[2].button, None, "Antigravity has no hook");
        let s = Statuses {
            claude: Status::Connected,
            codex: Status::Failed("hooks.json unreadable"),
            antigravity: true,
        };
        let r = agent_rows(Some(&s), false, false);
        assert_eq!(
            (r[0].status, r[0].button),
            ("Connected", Some("Disconnect"))
        );
        assert_eq!(r[1].button, None, "an error shows instead of a pill");
        assert_eq!(r[2].status, "Installed, no hook support");
        let r = agent_rows(Some(&s), true, false);
        assert_eq!(r[0].status, "Working\u{2026}");
        let s = Statuses {
            claude: Status::NotConnected,
            codex: Status::NotConnected,
            antigravity: false,
        };
        let r = agent_rows(Some(&s), false, false);
        assert_eq!(
            (r[1].status, r[1].button),
            ("Not connected", Some("Connect"))
        );
        assert_eq!(r[2].status, "Not installed");
    }

    #[test]
    fn limits_in_words() {
        let w = usage::Window {
            used: 86.4,
            minutes: 300,
            resets: 1_000_000,
        };
        assert_eq!(limit_text("Codex", &w), "Codex: 86% of the 5 h used");
        assert!(usage_text(&w, 1_000_000 - 600).starts_with("86% of 5 h \u{00B7} until "));
        let week = usage::Window {
            minutes: 10_080,
            resets: 1_000_000 + 3 * 86_400,
            ..w
        };
        assert_eq!(
            usage_text(&week, 1_000_000),
            "86% of the week \u{00B7} 3 days left"
        );
    }
}
