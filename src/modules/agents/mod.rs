//! AI agents monitor (ARCHITECTURE §9.2, Phase 8). Resident: the named pipe
//! `\\.\pipe\pilox.agents` (platform/pipe.rs) waits on its own thread with no CPU; each line a
//! hook client writes becomes an `AgentEvent::Line` here. The session table and the decisions
//! (state chips, alerts on "needs" states) are pure.

pub mod connect;
pub mod hook;
pub mod plan;
pub mod tail;
pub mod usage;

use windows::core::Result;

use crate::event::{post_event, AppEvent};
use crate::log;

use super::{Ctx, Module, ModuleId};
use hook::{Line, State};
use plan::Plan;

/// Sessions shown; the least recently updated goes first (ARCHITECTURE §9.2).
pub const MAX_SESSIONS: usize = 32;

#[derive(Debug)]
pub enum AgentEvent {
    /// A hook line from the pipe or the log tail, already parsed and capped.
    Line(Line),
    /// The hook setup state of each agent, read (or just changed) on T2.
    Setup(connect::Statuses),
    /// A permission request is waiting on the ask pipe (Step 8). `id` counts up from 1;
    /// `--demo` uses 0, which the pipe never holds.
    Ask { id: u32, ask: hook::AskLine },
    /// Request `id`'s client went away (answered in the terminal, cancelled, its deadline).
    AskGone { id: u32 },
    /// Claude Code's and Codex's usage limits (`usage.rs`), read on T2.
    Usage([Option<usage::Usage>; 2]),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub agent: String,
    pub session: String,
    pub cwd: String,
    pub pid: u32,
    pub state: State,
    /// Monotonic ms of the last line.
    pub updated_ms: u64,
    /// Monotonic ms the running (or last) turn began.
    pub turn_ms: u64,
    /// The agent's own task list.
    pub plan: Plan,
}

/// A session quiet for this long whose process is gone was closed without saying so.
const STALE_MS: u64 = 60_000;

impl Session {
    pub fn project(&self) -> &str {
        hook::project_of(&self.cwd)
    }

    /// How far the agent is: its own steps, or only that it works. None: nothing to draw. Pure.
    pub fn progress(&self) -> Option<Progress> {
        match self.plan.count() {
            Some((done, all)) => Some(Progress::Steps { done, all }),
            None if self.state.busy() => Some(Progress::Working),
            None => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Progress {
    /// The agent's task list.
    Steps { done: usize, all: usize },
    /// Busy without a list: never shown as a share.
    Working,
}

impl Progress {
    /// The filled share, None while unknown. Pure.
    pub fn share(self) -> Option<f32> {
        match self {
            Progress::Steps { done, all } => Some(done as f32 / all.max(1) as f32),
            Progress::Working => None,
        }
    }
}

/// Drops quiet sessions whose process ended (a closed terminal sends no last line). True when
/// one went. Pure but for `alive`.
pub fn drop_stale(sessions: &mut Vec<Session>, now_ms: u64, alive: impl Fn(u32) -> bool) -> bool {
    let n = sessions.len();
    sessions
        .retain(|s| s.pid == 0 || now_ms.saturating_sub(s.updated_ms) < STALE_MS || alive(s.pid));
    sessions.len() != n
}

/// Applies a line to the table. Returns the index of a session that has just entered a
/// "needs" state or finished (Done): the island alerts once per transition. None otherwise. Pure.
pub fn apply_line(sessions: &mut Vec<Session>, l: Line, now_ms: u64) -> Option<usize> {
    let state = hook::state_of(&l)?;
    let at = sessions
        .iter()
        .position(|s| s.agent == l.agent && s.session == l.session);
    if state == State::Ended {
        if let Some(i) = at {
            sessions.remove(i);
        }
        return None;
    }
    let was_needs = at.is_some_and(|i| sessions[i].state.needs());
    let was_done = at.is_some_and(|i| sessions[i].state == State::Done);
    // A finished turn's successor starts the clock again, and a list that was all done is over.
    let (turn_ms, mut plan) = match at.map(|i| &sessions[i]) {
        Some(p) if state.busy() && matches!(p.state, State::Done | State::Idle) => {
            let mut plan = p.plan.clone();
            if plan.complete() {
                plan.clear();
            }
            (now_ms, plan)
        }
        Some(p) => (p.turn_ms, p.plan.clone()),
        None => (now_ms, Plan::default()),
    };
    if let Some(op) = &l.plan {
        plan.apply(op);
    }
    let s = Session {
        agent: l.agent,
        session: l.session,
        cwd: l.cwd,
        pid: l.pid,
        state,
        updated_ms: now_ms,
        turn_ms,
        plan,
    };
    if let Some(i) = at {
        sessions.remove(i);
    } else if sessions.len() >= MAX_SESSIONS {
        // The oldest is last.
        sessions.pop();
    }
    let notice = (s.state.needs() && !was_needs) || (s.state == State::Done && !was_done);
    // Newest first.
    sessions.insert(0, s);
    notice.then_some(0)
}

/// "now", "12 s", "4 min", "2 h". Pure.
pub fn age_label(ms: u64) -> String {
    let s = ms / 1000;
    match s {
        0..=4 => "now".into(),
        5..=59 => format!("{s} s"),
        60..=3599 => format!("{} min", s / 60),
        _ => format!("{} h", s / 3600),
    }
}

pub struct AgentsModule {
    /// Newest first; capped at MAX_SESSIONS (the oldest goes).
    pub sessions: Vec<Session>,
    pipe: Option<crate::platform::pipe::PipeServer>,
    /// Whether the pipe listens (shown in the Agents tab).
    pub listening: bool,
    /// Hook setup per agent; None until T2 has read it (never read in a demo).
    pub setup: Option<connect::Statuses>,
    /// A Codex line arrived this run, so its hooks are trusted.
    pub codex_heard: bool,
    /// The last limits read, Claude Code then Codex.
    pub usage: [Option<usage::Usage>; 2],
    /// What was said about each agent's limits.
    pub warned: [[usage::Said; 2]; 2],
    /// A status, connect or disconnect job is on T2.
    pub setup_busy: bool,
}

fn line_sink(bytes: &[u8]) {
    if let Some(l) = hook::parse_line(bytes) {
        post_event(AppEvent::Agents(AgentEvent::Line(l)));
    }
}

fn ask_sink(id: u32, bytes: &[u8]) -> bool {
    match hook::parse_ask(bytes) {
        Some(ask) => {
            post_event(AppEvent::Agents(AgentEvent::Ask { id, ask }));
            true
        }
        None => false,
    }
}

fn gone_sink(id: u32) {
    post_event(AppEvent::Agents(AgentEvent::AskGone { id }));
}

impl AgentsModule {
    pub fn new() -> Self {
        Self {
            sessions: Vec::new(),
            pipe: None,
            listening: false,
            setup: None,
            setup_busy: false,
            codex_heard: false,
            usage: [None; 2],
            warned: [[None; 2]; 2],
        }
    }

    /// A line arrived. Returns the session to alert for (needs, or just finished).
    pub fn on_line(&mut self, l: Line, now_ms: u64) -> Option<&Session> {
        self.codex_heard |= l.agent == "codex";
        let i = apply_line(&mut self.sessions, l, now_ms)?;
        self.sessions.get(i)
    }

    /// The owner's answer to permission request `id` (a stale id is ignored by the pipe).
    pub fn answer(&self, id: u32, d: hook::AskDecision) {
        if let Some(p) = &self.pipe {
            p.decide(id, d);
        }
    }
}

impl Module for AgentsModule {
    fn id(&self) -> ModuleId {
        ModuleId::Agents
    }

    fn start(&mut self, _ctx: &Ctx) -> Result<()> {
        match crate::platform::pipe::PipeServer::start(crate::platform::pipe::Sinks {
            line: line_sink,
            ask: ask_sink,
            gone: gone_sink,
        }) {
            Ok(p) => {
                self.pipe = Some(p);
                self.listening = true;
                log!("agents: pipe listening");
            }
            Err(e) => log!("agents: pipe failed {:?}", e.code()),
        }
        Ok(())
    }

    /// No panel-only data to drop on Trim: the session table is the module's state (capped
    /// at MAX_SESSIONS) and the rows are drawn from it.
    fn on_event(&mut self, _ev: &AppEvent, _ctx: &Ctx) {}

    fn stop(&mut self, _ctx: &Ctx) {
        self.pipe = None;
        self.listening = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(session: &str, state: &str, detail: &str) -> Line {
        Line {
            agent: "claude".into(),
            session: session.into(),
            cwd: format!("C:\\code\\{session}"),
            pid: 1,
            state: state.into(),
            detail: detail.into(),
            plan: None,
        }
    }

    #[test]
    fn progress_follows_the_agents_list() {
        use plan::{PlanOp, Step};
        let mut s = Vec::new();
        apply_line(&mut s, line("a", "thinking", ""), 100);
        assert_eq!(s[0].progress(), Some(Progress::Working));
        assert_eq!(Progress::Working.share(), None);
        let mut l = line("a", "thinking", "");
        l.plan = Some(PlanOp::Set(vec![Step::Done, Step::Active]));
        apply_line(&mut s, l, 200);
        apply_line(&mut s, line("a", "running", "Bash"), 300);
        assert_eq!(s[0].progress(), Some(Progress::Steps { done: 1, all: 2 }));
        assert_eq!(s[0].turn_ms, 100, "one turn");
        apply_line(&mut s, line("a", "done", ""), 400);
        apply_line(&mut s, line("a", "thinking", ""), 500);
        assert_eq!(s[0].turn_ms, 500, "the next turn");
        assert!(
            s[0].progress().and_then(Progress::share) == Some(0.5),
            "unfinished work stays"
        );
        let mut l = line("a", "done", "");
        l.plan = Some(PlanOp::Finish);
        apply_line(&mut s, l, 600);
        apply_line(&mut s, line("a", "thinking", ""), 700);
        assert_eq!(
            s[0].progress(),
            Some(Progress::Working),
            "a finished list is over"
        );
    }

    #[test]
    fn closed_terminals_leave_the_table() {
        let mut s = Vec::new();
        apply_line(&mut s, line("a", "running", "Bash"), 0);
        assert!(!drop_stale(&mut s, 1_000, |_| false), "too soon");
        assert!(!drop_stale(&mut s, 90_000, |_| true), "a long command");
        assert!(drop_stale(&mut s, 90_000, |_| false));
        assert!(s.is_empty());
    }

    #[test]
    fn sessions_update_in_place_newest_first() {
        let mut s = Vec::new();
        assert_eq!(apply_line(&mut s, line("a", "thinking", ""), 1), None);
        assert_eq!(apply_line(&mut s, line("b", "running", "Bash"), 2), None);
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].state, State::Running("Bash".into()));
        assert_eq!(
            apply_line(&mut s, line("a", "done", ""), 3),
            Some(0),
            "finished"
        );
        assert_eq!((s[0].session.as_str(), &s[0].state), ("a", &State::Done));
        assert_eq!(s[0].project(), "a");
        assert_eq!(s.len(), 2);
        assert_eq!(apply_line(&mut s, line("a", "ended", ""), 4), None);
        assert_eq!(s.len(), 1);
        assert_eq!(apply_line(&mut s, line("zz", "ended", ""), 5), None);
        let mut bad = line("q", "x", "");
        bad.state = "nonsense".into();
        assert_eq!(apply_line(&mut s, bad, 6), None);
        assert_eq!(s.len(), 1);
    }

    #[test]
    fn needs_states_alert_once() {
        let mut s = Vec::new();
        apply_line(&mut s, line("a", "running", "Bash"), 1);
        assert_eq!(
            apply_line(&mut s, line("a", "needs_approval", ""), 2),
            Some(0)
        );
        assert_eq!(
            apply_line(&mut s, line("a", "needs_input", ""), 3),
            None,
            "still needs"
        );
        apply_line(&mut s, line("a", "thinking", ""), 4);
        assert_eq!(apply_line(&mut s, line("a", "needs_input", ""), 5), Some(0));
        assert_eq!(
            apply_line(&mut s, line("a", "done", ""), 6),
            Some(0),
            "finished once"
        );
        assert_eq!(apply_line(&mut s, line("a", "done", ""), 7), None);
    }

    #[test]
    fn the_table_is_capped() {
        let mut s = Vec::new();
        for i in 0..(MAX_SESSIONS + 10) {
            apply_line(&mut s, line(&format!("s{i}"), "thinking", ""), i as u64);
        }
        assert_eq!(s.len(), MAX_SESSIONS);
        assert_eq!(s[0].session, format!("s{}", MAX_SESSIONS + 9));
        assert!(s.iter().all(|x| x.session != "s0"), "the oldest went");
    }

    #[test]
    fn ages() {
        assert_eq!(age_label(0), "now");
        assert_eq!(age_label(12_000), "12 s");
        assert_eq!(age_label(240_000), "4 min");
        assert_eq!(age_label(7_300_000), "2 h");
    }
}
