//! The agent hook protocol (ARCHITECTURE §9.2). Pure.
//!
//! `pilox.exe --hook claude|codex` gets the agent's hook JSON on stdin (both agents use the same
//! shape); older set-ups pass Codex's notify JSON as `--hook codex <json>`. Either becomes one
//! line `{agent, session, cwd, pid, state, detail, plan}` for the pipe; other CLIs may write that
//! line themselves (or to a log file Pilox tails). Prompts, tool inputs, messages and transcripts
//! are never copied into the line: only the event, the tool's name, the session id, the working
//! folder and, from a task-list tool, how many steps are in which state (`plan.rs`).

use serde::{Deserialize, Serialize};

use super::plan::{self, PlanOp};

/// Longest line accepted from the pipe or a log file.
pub const MAX_LINE: usize = 2048;
const MAX_SESSION: usize = 64;
const MAX_CWD: usize = 260;
const MAX_DETAIL: usize = 48;
const MAX_AGENT: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Line {
    pub agent: String,
    pub session: String,
    pub cwd: String,
    pub pid: u32,
    pub state: String,
    #[serde(default)]
    pub detail: String,
    /// What this event did to the agent's task list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<PlanOp>,
}

/// A session's state as the Agents tab shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Thinking,
    Running(String),
    NeedsApproval,
    NeedsInput,
    Done,
    /// The owner stopped the turn: nothing runs and nothing is announced.
    Idle,
    /// The session ended: its row goes.
    Ended,
}

impl State {
    /// The wire name.
    pub fn wire(&self) -> &'static str {
        match self {
            State::Thinking => "thinking",
            State::Running(_) => "running",
            State::NeedsApproval => "needs_approval",
            State::NeedsInput => "needs_input",
            State::Done => "done",
            State::Idle => "idle",
            State::Ended => "ended",
        }
    }

    /// The chip text.
    pub fn label(&self) -> String {
        match self {
            State::Thinking => "Thinking".into(),
            State::Running(t) if t.is_empty() => "Running".into(),
            State::Running(t) => format!("Running {t}"),
            State::NeedsApproval => "Needs approval".into(),
            State::NeedsInput => "Needs input".into(),
            State::Done => "Done".into(),
            State::Idle => "Idle".into(),
            State::Ended => "Ended".into(),
        }
    }

    pub fn needs(&self) -> bool {
        matches!(self, State::NeedsApproval | State::NeedsInput)
    }

    /// The agent works on its own right now.
    pub fn busy(&self) -> bool {
        matches!(self, State::Thinking | State::Running(_))
    }
}

/// The fields of a Claude Code or Codex hook input Pilox reads; everything else is ignored.
#[derive(Deserialize)]
struct ClaudeHook {
    session_id: Option<String>,
    cwd: Option<String>,
    hook_event_name: Option<String>,
    tool_name: Option<String>,
    /// Newer versions name the notification kind.
    notification_type: Option<String>,
    /// Older versions only have the text ("Claude needs your permission to use Bash").
    message: Option<String>,
    /// Only a task-list tool's input is looked at (`plan::op_of`).
    tool_input: Option<serde_json::Value>,
    /// Set inside a subagent, whose own list is not the session's.
    agent_id: Option<String>,
}

/// One hook event as Pilox uses it.
#[derive(Debug, PartialEq, Eq)]
pub struct Event {
    pub state: State,
    pub session: String,
    pub cwd: String,
    pub plan: Option<PlanOp>,
}

/// Claude Code or Codex hook JSON -> event. Pure.
pub fn hook_event(json: &[u8]) -> Option<Event> {
    let h: ClaudeHook = serde_json::from_slice(json).ok()?;
    let plan = match (h.hook_event_name.as_deref(), &h.agent_id, &h.tool_name) {
        // After the call, so a refused one changes nothing.
        (Some("PostToolUse"), None, Some(t)) => {
            h.tool_input.as_ref().and_then(|i| plan::op_of(t, i))
        }
        _ => None,
    };
    let state = match h.hook_event_name.as_deref()? {
        "UserPromptSubmit" | "PostToolUse" | "PostToolUseFailure" | "PermissionDenied"
        | "SubagentStop" | "PreCompact" => State::Thinking,
        "PreToolUse" => State::Running(cap(h.tool_name.as_deref().unwrap_or(""), MAX_DETAIL)),
        "Notification" => {
            let kind = h.notification_type.as_deref().unwrap_or("");
            let text = h.message.as_deref().unwrap_or("");
            if kind.contains("permission") || text.contains("permission") {
                State::NeedsApproval
            } else {
                State::NeedsInput
            }
        }
        "Stop" => State::Done,
        // The turn died on an API error: the owner has to say what next.
        "StopFailure" => State::NeedsInput,
        "Interrupt" => State::Idle,
        "SessionEnd" => State::Ended,
        _ => return None,
    };
    Some(Event {
        state,
        session: h.session_id.unwrap_or_default(),
        cwd: h.cwd.unwrap_or_default(),
        plan,
    })
}

#[derive(Deserialize)]
struct CodexNotify {
    #[serde(rename = "type")]
    kind: Option<String>,
    #[serde(rename = "thread-id")]
    thread_id: Option<String>,
    cwd: Option<String>,
}

/// Codex `notify` JSON -> event. Pure.
pub fn codex_notify_event(json: &[u8]) -> Option<Event> {
    let n: CodexNotify = serde_json::from_slice(json).ok()?;
    let state = match n.kind.as_deref()? {
        "agent-turn-complete" => State::Done,
        k if k.contains("approval") => State::NeedsApproval,
        _ => return None,
    };
    Some(Event {
        state,
        session: n.thread_id.unwrap_or_default(),
        cwd: n.cwd.unwrap_or_default(),
        plan: None,
    })
}

/// The pipe line for a hook event (with its trailing newline), or None when the event is not
/// one Pilox shows. `agent` is "claude" or "codex". Pure.
pub fn line_for(agent: &str, input: &[u8], pid: u32) -> Option<String> {
    // A UTF-8 byte-order mark, which some Windows writers put before the JSON (PowerShell's
    // redirected stdin does in this session's shell, Phase 9.1), is not JSON: drop it.
    let input = input.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(input);
    let e = match agent {
        "claude" => hook_event(input)?,
        "codex" => hook_event(input).or_else(|| codex_notify_event(input))?,
        _ => return None,
    };
    let detail = match &e.state {
        State::Running(t) => t.clone(),
        _ => String::new(),
    };
    let line = Line {
        agent: agent.to_string(),
        session: cap(&e.session, MAX_SESSION),
        cwd: cap(&e.cwd, MAX_CWD),
        pid,
        state: e.state.wire().to_string(),
        detail,
        plan: e.plan,
    };
    let mut s = serde_json::to_string(&line).ok()?;
    s.push('\n');
    Some(s)
}

/// The most a card is asked to show (characters): it has six rows for it. A longer request is
/// left to the agent's own prompt.
pub const MAX_COMMAND: usize = 300;
/// Longest name of a tool; one that is longer still is left to the agent's own prompt too.
const MAX_TOOL: usize = 64;
/// The card's first row for a command that Claude Code wants to run without its sandbox.
const OUTSIDE: &str = "Runs outside the safety sandbox";
/// Fields that say most about a request: they come first, and need no name when they are alone.
const TELLING: [&str; 4] = ["url", "query", "path", "pattern"];
/// The hook client waits this long for the owner's answer (Claude Code's hook timeout is 90 s,
/// connect.rs), then prints nothing so the terminal prompt takes over.
pub const ASK_DEADLINE_MS: u32 = 80_000;

/// A permission request on `\\.\pipe\pilox.ask`: the session line plus the tool and a short
/// summary of what it wants to do. The summary is shown on the card only, never logged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AskLine {
    #[serde(flatten)]
    pub line: Line,
    pub tool: String,
    #[serde(default)]
    pub summary: String,
}

/// The owner's answer to a permission request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AskDecision {
    Allow = 1,
    Deny = 2,
    /// The card goes away unanswered: the client prints nothing and the terminal prompts.
    Dismiss = 3,
}

/// T0 -> pipe thread: one word, `(request_id << 8) | decision`. Pure.
pub fn pack_decision(id: u32, d: AskDecision) -> u64 {
    (u64::from(id) << 8) | d as u64
}

/// The decision in `packed` when it is for the request the pipe thread holds (`held`), else
/// None: a click on a card that has since gone (a stale id) does nothing. Pure.
pub fn match_decision(held: Option<u32>, packed: u64) -> Option<AskDecision> {
    let id = u32::try_from(packed >> 8).ok()?;
    if held != Some(id) {
        return None;
    }
    match packed & 0xFF {
        1 => Some(AskDecision::Allow),
        2 => Some(AskDecision::Deny),
        3 => Some(AskDecision::Dismiss),
        _ => None,
    }
}

/// The fields of a PermissionRequest hook input Pilox reads.
#[derive(Deserialize)]
struct ClaudeAsk {
    session_id: Option<String>,
    hook_event_name: Option<String>,
    tool_name: Option<String>,
    tool_input: Option<serde_json::Value>,
    cwd: Option<String>,
}

/// `s` on one line. A run of blanks or line ends is one space: a long run would push the rest
/// of a command off the card, and dropping a line end would glue two words together. Control
/// characters and marks that turn the reading direction round go. Pure.
fn one_line(s: &str) -> String {
    let turns = |c: char| matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}');
    let words: Vec<&str> = s.split_whitespace().collect();
    words
        .join(" ")
        .chars()
        .filter(|&c| !c.is_control() && !turns(c))
        .collect()
}

/// `s` on one line, at most `n` characters, the last one an ellipsis when it was cut. Pure.
pub fn cap_ellipsis(s: &str, n: usize) -> String {
    let clean: Vec<char> = one_line(s).chars().collect();
    if clean.len() <= n {
        return clean.into_iter().collect();
    }
    let mut out: String = clean[..n.saturating_sub(1)].iter().collect();
    out.push('\u{2026}');
    out
}

/// `path` relative to `cwd` when it lies under it (Windows: case-insensitive, either
/// separator), else from its root: a file outside the project must not read like one inside.
/// Pure.
fn path_summary(path: &str, cwd: &str) -> String {
    let norm = |s: &str| s.replace('/', "\\").to_lowercase();
    let base = norm(cwd.trim_end_matches(['\\', '/']));
    let p = norm(path);
    if !base.is_empty() && p.len() > base.len() + 1 && p.starts_with(&base) {
        if let Some(rest) = path.get(base.len()..) {
            if let Some(r) = rest.strip_prefix(['\\', '/']) {
                return r.to_owned();
            }
        }
    }
    from_root(path)
}

/// A path as its root, its last folder and its name, with an ellipsis for what is between: the
/// end of a long path says more than its middle. A short one stays whole. Pure.
fn from_root(path: &str) -> String {
    let sep = if path.contains('\\') { "\\" } else { "/" };
    let parts: Vec<&str> = path.split(['\\', '/']).collect();
    // A share starts with two separators and its server's name.
    let root = if path.starts_with("\\\\") { 3 } else { 1 };
    if parts.len() <= root + 3 {
        return path.to_owned();
    }
    let (first, last) = (parts[..root].join(sep), parts[parts.len() - 2..].join(sep));
    format!("{first}{sep}\u{2026}{sep}{last}")
}

/// A command, all of its lines without the blank ones: Allow runs all of it, so it is never
/// cut. None when it is too long to show. Pure.
fn command_text(command: &str) -> Option<String> {
    let lines: Vec<String> = command
        .lines()
        .map(one_line)
        .filter(|l| !l.is_empty())
        .collect();
    let text = lines.join("\n");
    (text.chars().count() <= MAX_COMMAND).then_some(text)
}

/// Every field of an input that is neither a command nor a file, one to a row ("url: ..."). A
/// field stays on its own row, so none can pass itself off as another. None when it is too much
/// to show. Pure.
fn fields_text(input: &serde_json::Value) -> Option<String> {
    use serde_json::Value;
    let said = |v: &Value| match v {
        Value::String(s) => one_line(s),
        v => one_line(&v.to_string()),
    };
    let Value::Object(fields) = input else {
        return command_text(&said(input));
    };
    let telling = |k: &str| TELLING.iter().position(|t| *t == k);
    let mut keys: Vec<&String> = fields.keys().collect();
    keys.sort_by_key(|k| telling(k).unwrap_or(TELLING.len()));
    let rows: Vec<String> = keys
        .iter()
        .map(|k| match said(&fields[*k]) {
            v if keys.len() == 1 && telling(k).is_some() => v,
            v => format!("{}: {v}", one_line(k)),
        })
        .collect();
    command_text(&rows.join("\n"))
}

/// A tool's name for the card, and whose tool it is: a connector's is called
/// `mcp__<connector>__<tool>`. Pure.
fn tool_names(name: &str) -> (String, Option<String>) {
    let name = one_line(name);
    let parts = name
        .strip_prefix("mcp__")
        .and_then(|rest| rest.split_once("__"));
    match parts {
        Some((from, tool)) if !from.is_empty() && !tool.is_empty() => {
            (tool.to_owned(), Some(from.to_owned()))
        }
        _ => (name, None),
    }
}

/// What the card says a tool wants: its command, the file it touches (relative to the session's
/// folder when under it), or else all of its fields. Only a tool without an input shows just
/// its name. None for more than a card can show. Pure.
pub fn summary_of(input: Option<&serde_json::Value>, cwd: &str) -> Option<String> {
    use serde_json::Value;
    let Some(input) = input else {
        return Some(String::new());
    };
    // Claude Code's own mark; Codex sends none.
    let outside = input
        .get("dangerouslyDisableSandbox")
        .is_some_and(|v| !matches!(v, Value::Null | Value::Bool(false)));
    let runs = |command: &str| match outside {
        true => command_text(&format!("{OUTSIDE}\n{command}")),
        false => command_text(command),
    };
    match input.get("command") {
        Some(Value::String(c)) => return runs(c),
        // A program and its arguments.
        Some(Value::Array(a)) => {
            let words: Vec<&str> = a.iter().filter_map(Value::as_str).collect();
            return runs(&words.join(" "));
        }
        _ => {}
    }
    let file = ["file_path", "notebook_path"]
        .iter()
        .find_map(|k| input.get(k)?.as_str());
    if let Some(p) = file {
        return command_text(&path_summary(p, cwd));
    }
    if input.is_null() {
        return Some(String::new());
    }
    fields_text(input)
}

fn parse_ask_input(input: &[u8]) -> Option<ClaudeAsk> {
    let input = input.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(input);
    serde_json::from_slice::<ClaudeAsk>(input)
        .ok()
        .filter(|h| h.hook_event_name.as_deref() == Some("PermissionRequest"))
}

/// Whether a hook input is a PermissionRequest (the only event that waits for Pilox).
/// Pure.
pub fn is_permission_request(input: &[u8]) -> bool {
    parse_ask_input(input).is_some()
}

/// The agents-pipe line for a PermissionRequest that no card can show whole: the island says
/// that the agent needs an approval, and the agent's own prompt asks for it. Pure.
pub fn needs_line_for(agent: &str, input: &[u8], pid: u32) -> Option<String> {
    let h = parse_ask_input(input)?;
    let line = Line {
        agent: cap(agent, MAX_AGENT),
        session: cap(&h.session_id.unwrap_or_default(), MAX_SESSION),
        cwd: cap(&h.cwd.unwrap_or_default(), MAX_CWD),
        pid,
        state: State::NeedsApproval.wire().into(),
        detail: String::new(),
        plan: None,
    };
    let mut out = serde_json::to_string(&line).ok()?;
    out.push('\n');
    Some(out)
}

/// The ask-pipe line for a PermissionRequest hook input (with its newline); None for anything
/// else, and when the card could not show all of the request. Pure.
pub fn ask_line_for(agent: &str, input: &[u8], pid: u32) -> Option<String> {
    let h = parse_ask_input(input)?;
    let (tool, from) = tool_names(h.tool_name.as_deref().unwrap_or(""));
    if tool.chars().count() > MAX_TOOL {
        return None;
    }
    let cwd = h.cwd.unwrap_or_default();
    let mut summary = summary_of(h.tool_input.as_ref(), &cwd)?;
    if let Some(from) = from {
        // First, where nothing in the request can stand before it.
        summary = command_text(&format!("via {from}\n{summary}"))?;
    }
    let ask = AskLine {
        line: Line {
            agent: cap(agent, MAX_AGENT),
            session: cap(&h.session_id.unwrap_or_default(), MAX_SESSION),
            cwd: cap(&cwd, MAX_CWD),
            pid,
            state: State::NeedsApproval.wire().into(),
            detail: cap(&tool, MAX_DETAIL),
            plan: None,
        },
        tool,
        summary,
    };
    let mut out = serde_json::to_string(&ask).ok()?;
    out.push('\n');
    (out.len() <= MAX_LINE).then_some(out)
}

/// An ask-pipe line -> the request, validated and capped like `parse_line`. Pure.
pub fn parse_ask(bytes: &[u8]) -> Option<AskLine> {
    if bytes.len() > MAX_LINE {
        return None;
    }
    let mut a: AskLine = serde_json::from_slice(bytes).ok()?;
    a.line = parse_line(serde_json::to_string(&a.line).ok()?.as_bytes())?;
    a.tool = cap_ellipsis(&a.tool, MAX_TOOL);
    a.summary = command_text(&a.summary)?;
    Some(a)
}

/// What the hook prints for Pilox's reply: the decision JSON Claude Code reads for `allow` or
/// `deny`; nothing for anything else (no reply, deadline, dismissed, garbage), so Claude Code
/// falls back to its own terminal prompt. Pure.
pub fn ask_output(reply: Option<&[u8]>) -> Option<String> {
    let r = reply?;
    let r = r.strip_suffix(b"\n").unwrap_or(r);
    let r = r.strip_suffix(b"\r").unwrap_or(r);
    let decision = match r {
        b"allow" => serde_json::json!({ "behavior": "allow" }),
        b"deny" => serde_json::json!({ "behavior": "deny", "message": "Denied by user in Pilox" }),
        _ => return None,
    };
    let out = serde_json::json!({
        "hookSpecificOutput": {
            "hookEventName": "PermissionRequest",
            "decision": decision
        }
    });
    serde_json::to_string(&out).ok()
}

/// A line from the pipe or a log file -> (agent, session, cwd, pid, state). None for anything
/// malformed. Pure.
pub fn parse_line(bytes: &[u8]) -> Option<Line> {
    if bytes.len() > MAX_LINE {
        return None;
    }
    let mut l: Line = serde_json::from_slice(bytes).ok()?;
    if l.agent.is_empty() || l.agent.len() > MAX_AGENT || state_of(&l).is_none() {
        return None;
    }
    l.session = cap(&l.session, MAX_SESSION);
    l.cwd = cap(&l.cwd, MAX_CWD);
    l.detail = cap(&l.detail, MAX_DETAIL);
    Some(l)
}

/// The state a parsed line carries. Pure.
pub fn state_of(l: &Line) -> Option<State> {
    Some(match l.state.as_str() {
        "thinking" => State::Thinking,
        "running" => State::Running(l.detail.clone()),
        "needs_approval" => State::NeedsApproval,
        "needs_input" => State::NeedsInput,
        "done" => State::Done,
        "idle" => State::Idle,
        "ended" => State::Ended,
        _ => return None,
    })
}

/// The agent's display name.
pub fn agent_name(agent: &str) -> &str {
    match agent {
        "claude" => "Claude Code",
        "codex" => "Codex",
        other => other,
    }
}

/// The last folder of a working directory, for the row title. Pure.
pub fn project_of(cwd: &str) -> &str {
    cwd.trim_end_matches(['\\', '/'])
        .rsplit(['\\', '/'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("session")
}

fn cap(s: &str, n: usize) -> String {
    s.chars().filter(|c| !c.is_control()).take(n).collect()
}

/// Which process to focus for a hook: hooks run through a shell, so the first ancestor that is
/// not a shell is the agent. `chain` is the hook process's ancestors, nearest first, as
/// (pid, executable name). Pure.
pub fn agent_pid(chain: &[(u32, &str)]) -> Option<u32> {
    const SHELLS: [&str; 7] = [
        "cmd.exe",
        "bash.exe",
        "sh.exe",
        "powershell.exe",
        "pwsh.exe",
        "conhost.exe",
        "env.exe",
    ];
    chain
        .iter()
        .find(|(_, name)| !SHELLS.iter().any(|s| s.eq_ignore_ascii_case(name)))
        .or(chain.first())
        .map(|(pid, _)| *pid)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn claude(event: &str, extra: &str) -> Vec<u8> {
        format!(
            r#"{{"session_id":"abc123","transcript_path":"C:\\t.jsonl","cwd":"C:\\code\\pilox","hook_event_name":"{event}"{extra}}}"#
        )
        .into_bytes()
    }

    #[test]
    fn a_byte_order_mark_before_the_json_is_ignored() {
        let mut input = b"\xEF\xBB\xBF".to_vec();
        input.extend(claude("Stop", ""));
        let line = line_for("claude", &input, 7).expect("a line");
        assert!(line.contains("\"state\":\"done\""));
    }

    #[test]
    fn claude_events_map_to_states() {
        let s = |e: &str, x: &str| hook_event(&claude(e, x)).map(|e| e.state);
        assert_eq!(
            s("UserPromptSubmit", r#","prompt":"secret plans""#),
            Some(State::Thinking)
        );
        assert_eq!(
            s(
                "PreToolUse",
                r#","tool_name":"Bash","tool_input":{"command":"rm -rf x"}"#
            ),
            Some(State::Running("Bash".into()))
        );
        assert_eq!(
            s("PostToolUse", r#","tool_name":"Edit""#),
            Some(State::Thinking)
        );
        assert_eq!(
            s(
                "Notification",
                r#","message":"Claude needs your permission to use Bash""#
            ),
            Some(State::NeedsApproval)
        );
        assert_eq!(
            s(
                "Notification",
                r#","notification_type":"permission_prompt","message":"x""#
            ),
            Some(State::NeedsApproval)
        );
        assert_eq!(
            s(
                "Notification",
                r#","message":"Claude is waiting for your input""#
            ),
            Some(State::NeedsInput)
        );
        assert_eq!(s("Stop", ""), Some(State::Done));
        assert_eq!(s("PostToolUseFailure", ""), Some(State::Thinking));
        assert_eq!(s("StopFailure", ""), Some(State::NeedsInput));
        assert_eq!(s("Interrupt", ""), Some(State::Idle));
        assert_eq!(s("SessionEnd", r#","reason":"exit""#), Some(State::Ended));
        assert_eq!(s("SessionStart", ""), None);
        assert_eq!(s("SomethingNew", ""), None);
        assert_eq!(hook_event(b"not json"), None);
        assert_eq!(hook_event(b"{}"), None);
        assert_eq!(hook_event(br#"{"hook_event_name":42}"#), None);
    }

    #[test]
    fn the_line_carries_no_prompt_or_tool_input() {
        let input = claude(
            "PreToolUse",
            r#","tool_name":"Write","tool_input":{"file_path":"C:\\secret.txt","content":"hunter2"},"prompt":"my prompt""#,
        );
        let line = line_for("claude", &input, 4242).unwrap();
        assert!(line.ends_with('\n'));
        for leak in [
            "hunter2",
            "secret.txt",
            "my prompt",
            "transcript",
            "t.jsonl",
        ] {
            assert!(!line.contains(leak), "{leak} in {line}");
        }
        let l = parse_line(line.trim_end().as_bytes()).unwrap();
        assert_eq!(
            (
                l.agent.as_str(),
                l.session.as_str(),
                l.pid,
                l.state.as_str(),
                l.detail.as_str()
            ),
            ("claude", "abc123", 4242, "running", "Write")
        );
        assert_eq!(l.cwd, "C:\\code\\pilox");
        assert_eq!(state_of(&l), Some(State::Running("Write".into())));
        assert_eq!(line_for("claude", &claude("SessionStart", ""), 1), None);
        assert_eq!(line_for("gemini", &claude("Stop", ""), 1), None);
    }

    #[test]
    fn a_task_list_crosses_as_counts_only() {
        let input = r#","tool_name":"TodoWrite","tool_input":{"todos":[{"content":"ship the secret","status":"completed"},{"content":"b","status":"pending"}]}"#;
        let line = line_for("claude", &claude("PostToolUse", input), 1).unwrap();
        assert!(!line.contains("secret"), "{line}");
        let l = parse_line(line.trim_end().as_bytes()).unwrap();
        assert!(matches!(l.plan, Some(PlanOp::Set(ref v)) if v.len() == 2));
        let of = |e: &str, x: &str| hook_event(&claude(e, x)).unwrap().plan;
        assert_eq!(of("PreToolUse", input), None, "not before it ran");
        assert_eq!(
            of("PostToolUse", &format!(r#"{input},"agent_id":"sub""#)),
            None,
            "a subagent's list is its own"
        );
        // Codex sends the same events.
        let codex = claude(
            "PostToolUse",
            r#","tool_name":"update_plan","tool_input":{"plan":[{"step":"x","status":"completed"}]}"#,
        );
        assert!(line_for("codex", &codex, 1).unwrap().contains("\"plan\""));
    }

    /// The card's text for a request with this input, as the island receives it.
    fn asked(tool: &str, input: &str) -> AskLine {
        let j = claude(
            "PermissionRequest",
            &format!(r#","tool_name":"{tool}","tool_input":{input}"#),
        );
        let line = ask_line_for("claude", &j, 1).unwrap();
        parse_ask(line.trim_end().as_bytes()).unwrap()
    }

    #[test]
    fn a_card_never_cuts_a_command() {
        let of = |c: &str| {
            let j = serde_json::json!({ "command": c }).to_string();
            asked("Bash", &j).summary
        };
        assert_eq!(of("cargo test"), "cargo test");
        assert_eq!(of("echo ok\nrm -rf build"), "echo ok\nrm -rf build");
        assert_eq!(
            of("\n# tidy\n\nrm -rf a\nrm -rf b\n"),
            "# tidy\nrm -rf a\nrm -rf b"
        );
        let long = "x".repeat(MAX_COMMAND);
        assert_eq!(of(&long), long);
        // Too long to show: no card, and the island only says that an approval is needed.
        let j = serde_json::json!({ "command": format!("{long}x") }).to_string();
        let j = claude(
            "PermissionRequest",
            &format!(r#","tool_name":"Bash","tool_input":{j}"#),
        );
        assert!(is_permission_request(&j));
        assert_eq!(ask_line_for("claude", &j, 1), None);
        let needs = needs_line_for("claude", &j, 1).unwrap();
        assert!(!needs.contains("xx"), "{needs}");
        let l = parse_line(needs.trim_end().as_bytes()).unwrap();
        assert_eq!(state_of(&l), Some(State::NeedsApproval));
        assert_eq!(needs_line_for("claude", &claude("Stop", ""), 1), None);
        // Blanks and lone carriage returns do not push the rest out of sight or glue words.
        assert_eq!(of("echo ok            && rm -rf x"), "echo ok && rm -rf x");
        assert_eq!(of("echo ok\rrm -rf x"), "echo ok rm -rf x");
        // No character that turns the reading direction round.
        assert_eq!(of("echo \u{202E}fr- mr"), "echo fr- mr");
    }

    #[test]
    fn a_card_shows_what_any_tool_runs() {
        let ps = asked(
            "PowerShell",
            r#"{"command":"Remove-Item x\nRemove-Item y"}"#,
        );
        assert_eq!(ps.summary, "Remove-Item x\nRemove-Item y");
        let mcp = asked("mcp__box__exec", r#"{"command":["bash","-lc","rm x"]}"#);
        assert_eq!(mcp.summary, "via box\nbash -lc rm x");
    }

    #[test]
    fn a_card_says_when_a_command_leaves_the_sandbox() {
        let of = |flag: &str| {
            let input = format!(r#"{{"command":"npm test","description":"d"{flag}}}"#);
            asked("Bash", &input).summary
        };
        assert_eq!(of(""), "npm test");
        assert_eq!(of(r#","dangerouslyDisableSandbox":false"#), "npm test");
        assert_eq!(of(r#","dangerouslyDisableSandbox":null"#), "npm test");
        let outside = format!("{OUTSIDE}\nnpm test");
        assert_eq!(of(r#","dangerouslyDisableSandbox":true"#), outside);
        // Said another way it still counts.
        assert_eq!(of(r#","dangerouslyDisableSandbox":"true""#), outside);
        // Never at the price of the command: both or no card.
        let j = serde_json::json!({
            "command": "x".repeat(MAX_COMMAND),
            "dangerouslyDisableSandbox": true
        });
        assert_eq!(summary_of(Some(&j), ""), None);
    }

    #[test]
    fn a_card_never_hides_what_a_request_is_about() {
        let of = |tool: &str, input: &str| {
            let a = asked(tool, input);
            (a.tool, a.summary)
        };
        let said = |tool: &str, summary: &str| (tool.to_owned(), summary.to_owned());
        // A well-known field that stands alone needs no name.
        assert_eq!(
            of("WebSearch", r#"{"query":"rust  hyper\nclient"}"#),
            said("WebSearch", "rust hyper client")
        );
        // Every field, one to a row, the address first.
        assert_eq!(
            of(
                "WebFetch",
                r#"{"prompt":"What is new?","url":"https://example.com/a"}"#
            ),
            said(
                "WebFetch",
                "url: https://example.com/a\nprompt: What is new?"
            )
        );
        // A connector's tool by its own name, and whose it is.
        assert_eq!(
            of(
                "mcp__db__drop",
                r#"{"table":"users","force":true,"keep":["a",1],"why":null}"#
            ),
            said(
                "drop",
                "via db\ntable: users\nforce: true\nkeep: [\"a\",1]\nwhy: null"
            )
        );
        assert_eq!(of("mcp__db__list", "{}"), said("list", "via db"));
        assert_eq!(of("Plan", "{}"), said("Plan", ""));
        // A field cannot pass itself off as another one.
        assert_eq!(
            of(
                "mcp__db__drop",
                r#"{"table":"a\nvia: nobody\r\nforce: false"}"#
            )
            .1,
            "via db\ntable: a via: nobody force: false"
        );
        // Too much to show, or a name that is: the agent's own prompt asks.
        let left = |tool: &str, input: serde_json::Value| {
            let j = claude(
                "PermissionRequest",
                &format!(r#","tool_name":"{tool}","tool_input":{input}"#),
            );
            is_permission_request(&j) && ask_line_for("claude", &j, 1).is_none()
        };
        let long = "x".repeat(MAX_COMMAND);
        assert!(left("mcp__mail__send", serde_json::json!({ "body": long })));
        assert!(left(&"t".repeat(MAX_TOOL + 1), serde_json::json!({})));
        let name = "delete_everything_in_the_whole_account_of_somebody";
        assert_eq!(
            of(&format!("mcp__a_rather_long_server_name__{name}"), "{}"),
            said(name, "via a_rather_long_server_name")
        );
        // Not even a long path loses its end.
        let path = "packages/app/src/components/checkout/summary/CartSummary.tsx";
        assert_eq!(
            of(
                "Edit",
                &format!(r#"{{"file_path":"C:/code/pilox/{path}"}}"#)
            )
            .1,
            path
        );
    }

    #[test]
    fn a_file_outside_the_project_does_not_look_like_one_inside() {
        let of = |p: &str| {
            let j = serde_json::json!({ "file_path": p, "content": "x" }).to_string();
            asked("Write", &j).summary
        };
        // The session's folder is C:\code\pilox.
        assert_eq!(of("C:\\code\\pilox\\src\\main.rs"), "src\\main.rs");
        assert_eq!(of("c:/Code/pilox/settings.json"), "settings.json");
        assert_eq!(of("C:\\other\\settings.json"), "C:\\other\\settings.json");
        assert_eq!(of("C:\\code\\pilox2\\a.rs"), "C:\\code\\pilox2\\a.rs");
        // A long one keeps its drive, its last folder and its name.
        assert_eq!(
            of("C:\\Users\\someone\\.ssh\\authorized_keys"),
            "C:\\\u{2026}\\.ssh\\authorized_keys"
        );
        assert_eq!(of("\\\\nas\\a\\b\\c\\d.txt"), "\\\\nas\\\u{2026}\\c\\d.txt");
        assert_eq!(of("/home/x/proj/deep/a.rs"), "/\u{2026}/deep/a.rs");
    }

    #[test]
    fn codex_notify() {
        let j = br#"{"type":"agent-turn-complete","thread-id":"t-1","turn-id":"9","cwd":"/home/x/proj","input-messages":["do it"],"last-assistant-message":"done it"}"#;
        let e = codex_notify_event(j).unwrap();
        assert_eq!(
            (e.state, e.session.as_str(), e.cwd.as_str()),
            (State::Done, "t-1", "/home/x/proj")
        );
        let line = line_for("codex", j, 7).unwrap();
        assert!(!line.contains("do it") && !line.contains("done it"));
        assert_eq!(
            codex_notify_event(br#"{"type":"approval-requested"}"#).map(|e| e.state),
            Some(State::NeedsApproval)
        );
        assert_eq!(codex_notify_event(br#"{"type":"other"}"#), None);
    }

    #[test]
    fn malformed_lines_are_refused_and_fields_capped() {
        for bad in [
            &b""[..],
            b"{",
            br#"{"agent":"claude"}"#,
            br#"{"agent":"","session":"s","cwd":"c","pid":1,"state":"done"}"#,
            br#"{"agent":"claude","session":"s","cwd":"c","pid":-1,"state":"done"}"#,
            br#"{"agent":"claude","session":"s","cwd":"c","pid":1,"state":"exploded"}"#,
            br#"{"agent":"a-very-long-agent-name","session":"s","cwd":"c","pid":1,"state":"done"}"#,
        ] {
            assert_eq!(parse_line(bad), None, "{:?}", String::from_utf8_lossy(bad));
        }
        let long = format!(
            r#"{{"agent":"x","session":"{}","cwd":"c","pid":1,"state":"running","detail":"{}"}}"#,
            "s".repeat(500),
            // A JSON-escaped control character: decoded by serde, then dropped by `cap`.
            "d\\u0007".repeat(100)
        );
        let l = parse_line(long.as_bytes()).unwrap();
        assert_eq!(l.session.len(), MAX_SESSION);
        assert_eq!(l.detail, "d".repeat(MAX_DETAIL));
        let huge = format!(r#"{{"agent":"x","session":"{}"}}"#, "s".repeat(MAX_LINE));
        assert_eq!(parse_line(huge.as_bytes()), None);
    }

    #[test]
    fn names_and_setup_text() {
        assert_eq!(project_of("C:\\code\\pilox\\"), "pilox");
        assert_eq!(project_of("/home/x/proj"), "proj");
        assert_eq!(project_of(""), "session");
        assert_eq!(agent_name("claude"), "Claude Code");
    }

    #[test]
    fn the_agent_is_the_first_non_shell_ancestor() {
        assert_eq!(
            agent_pid(&[
                (10, "bash.exe"),
                (11, "cmd.exe"),
                (12, "node.exe"),
                (13, "WindowsTerminal.exe")
            ]),
            Some(12)
        );
        assert_eq!(agent_pid(&[(10, "Claude.exe")]), Some(10));
        assert_eq!(
            agent_pid(&[(10, "CMD.EXE")]),
            Some(10),
            "only shells: the nearest"
        );
        assert_eq!(agent_pid(&[]), None);
    }

    fn ask(tool: &str, input: &str) -> Vec<u8> {
        claude(
            "PermissionRequest",
            &format!(r#","tool_name":"{tool}","tool_input":{input},"permission_suggestions":[]"#),
        )
    }

    #[test]
    fn permission_requests_become_capped_summaries() {
        let a = |t: &str, i: &str| {
            let l = ask_line_for("codex", &ask(t, i), 9).expect("a line");
            assert!(l.ends_with('\n'));
            parse_ask(l.trim_end().as_bytes()).expect("parses")
        };
        let b = a(
            "Bash",
            r#"{"command":"cargo test\nrm -rf x","description":"d"}"#,
        );
        assert_eq!(
            (b.tool.as_str(), b.summary.as_str()),
            ("Bash", "cargo test\nrm -rf x")
        );
        assert_eq!(b.line.state, "needs_approval");
        assert_eq!((b.line.pid, b.line.session.as_str()), (9, "abc123"));
        let e = a(
            "Edit",
            r#"{"file_path":"C:\\code\\pilox\\src\\main.rs","old_string":"x"}"#,
        );
        assert_eq!(e.summary, "src\\main.rs");
        let w = a(
            "Write",
            r#"{"file_path":"D:\\elsewhere\\notes.txt","content":"hunter2"}"#,
        );
        assert_eq!(w.summary, "D:\\elsewhere\\notes.txt");
        assert!(
            !format!("{w:?}").contains("hunter2"),
            "content never copied"
        );
        let w = a(
            "Write",
            r#"{"file_path":"c:/CODE/pilox/a/b.txt","content":"x"}"#,
        );
        assert_eq!(w.summary, "a/b.txt");
        let w = a("Write", r#"{"file_path":"C:\\code\\piloxother\\x.txt"}"#);
        assert_eq!(
            w.summary, "C:\\code\\piloxother\\x.txt",
            "a sibling folder is not under cwd"
        );
        let o = a("WebFetch", r#"{"url":"https://example.com/secret"}"#);
        assert_eq!(
            (o.tool.as_str(), o.summary.as_str()),
            ("WebFetch", "https://example.com/secret")
        );
        let mut bom = b"\xEF\xBB\xBF".to_vec();
        bom.extend(ask("Bash", r#"{"command":"ls"}"#));
        assert!(is_permission_request(&bom));
        assert!(ask_line_for("claude", &bom, 1).is_some_and(|l| l.contains("\"summary\":\"ls\"")));
        assert!(!is_permission_request(&claude(
            "PreToolUse",
            r#","tool_name":"Bash""#
        )));
        assert_eq!(ask_line_for("claude", &claude("Stop", ""), 1), None);
        assert_eq!(ask_line_for("claude", b"garbage", 1), None);
        assert_eq!(parse_ask(b"{\"tool\":\"Bash\"}"), None);
    }

    #[test]
    fn ask_output_is_exact_or_nothing() {
        assert_eq!(
            ask_output(Some(b"allow\n")).as_deref(),
            Some(
                r#"{"hookSpecificOutput":{"hookEventName":"PermissionRequest","decision":{"behavior":"allow"}}}"#
            )
        );
        assert_eq!(
            ask_output(Some(b"deny\r\n")).as_deref(),
            Some(
                r#"{"hookSpecificOutput":{"hookEventName":"PermissionRequest","decision":{"behavior":"deny","message":"Denied by user in Pilox"}}}"#
            )
        );
        for empty in [
            None,
            Some(&b""[..]),
            Some(b"dismiss\n"),
            Some(b"ALLOW"),
            Some(b"allowx"),
        ] {
            assert_eq!(ask_output(empty), None, "{empty:?}");
        }
    }

    #[test]
    fn stale_decisions_are_ignored() {
        let p = pack_decision(7, AskDecision::Deny);
        assert_eq!(match_decision(Some(7), p), Some(AskDecision::Deny));
        assert_eq!(match_decision(Some(8), p), None, "a newer request");
        assert_eq!(match_decision(None, p), None, "nothing held");
        assert_eq!(match_decision(Some(0), 0), None, "no decision yet");
        assert_eq!(
            match_decision(
                Some(u32::MAX),
                pack_decision(u32::MAX, AskDecision::Dismiss)
            ),
            Some(AskDecision::Dismiss)
        );
        assert_eq!(match_decision(Some(7), (7 << 8) | 9), None);
    }
}
