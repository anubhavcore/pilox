//! One-click hook setup (ARCHITECTURE §9.2): Pilox adds or removes its own hook entries in
//! Claude Code's `settings.json` and Codex's `hooks.json` (the same shape), touching nothing
//! else. The `notify` line older versions wrote to Codex's `config.toml` is taken out again. The edits are pure functions over the file text; the file functions take the
//! home folder as a parameter (T2 resolves the real one) and write through temp + rename.
//! Before the first change to an existing file a `.pilox-bak` copy is kept, never overwritten.

use std::path::Path;

use serde_json::{json, Map, Value};

use crate::store::settings::write_named_atomic;

/// The events Pilox hooks, and whether the entry takes a tool matcher.
type Events = &'static [(&'static str, bool)];
const CLAUDE_EVENTS: Events = &[
    ("UserPromptSubmit", false),
    ("PreToolUse", true),
    ("PermissionRequest", true),
    ("PostToolUse", true),
    // Without these a failed or refused tool leaves the session on "Running".
    ("PostToolUseFailure", true),
    ("PermissionDenied", true),
    ("Notification", false),
    ("Stop", false),
    ("StopFailure", false),
    ("SessionEnd", false),
];
const CODEX_EVENTS: Events = &[
    ("UserPromptSubmit", false),
    ("PreToolUse", true),
    ("PermissionRequest", true),
    ("PostToolUse", true),
    ("Stop", false),
    ("Interrupt", false),
    ("SessionEnd", false),
];
/// The event whose hook waits for the owner's answer on the island (Step 8): its command gets
/// a timeout above the client's own 80 s deadline (hook::ASK_DEADLINE_MS).
const ASK_EVENT: &str = "PermissionRequest";
const ASK_TIMEOUT_S: u64 = 90;
const CLAUDE_DIR: &str = ".claude";
const CLAUDE_FILE: &str = "settings.json";
const CODEX_DIR: &str = ".codex";
const CODEX_FILE: &str = "hooks.json";
/// Where the retired `notify` line may still be.
const CODEX_OLD_FILE: &str = "config.toml";
const BOM: char = '\u{FEFF}';

const CLAUDE_UNREADABLE: &str = "settings.json unreadable";
const CODEX_UNREADABLE: &str = "hooks.json unreadable";
const CODEX_OLD_UNREADABLE: &str = "config.toml unreadable";
const READ_FAILED: &str = "Could not read the config";
const WRITE_FAILED: &str = "Could not write the config";
const BACKUP_FAILED: &str = "Could not back up the config";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Agent {
    Claude,
    Codex,
}

impl Agent {
    pub fn name(self) -> &'static str {
        match self {
            Agent::Claude => "claude",
            Agent::Codex => "codex",
        }
    }

    fn events(self) -> Events {
        match self {
            Agent::Claude => CLAUDE_EVENTS,
            Agent::Codex => CODEX_EVENTS,
        }
    }

    /// The hook command. Codex runs it in PowerShell, where a quoted path needs `&`.
    fn command(self, exe: &str) -> String {
        match self {
            Agent::Claude => format!("\"{exe}\" --hook claude"),
            Agent::Codex => format!("& \"{exe}\" --hook codex"),
        }
    }

    fn unreadable(self) -> &'static str {
        match self {
            Agent::Claude => CLAUDE_UNREADABLE,
            Agent::Codex => CODEX_UNREADABLE,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Connected,
    NotConnected,
    /// Nothing was written; the text says why.
    Failed(&'static str),
}

impl Status {
    pub fn label(&self) -> &'static str {
        match self {
            Status::Connected => "Connected",
            Status::NotConnected => "Not connected",
            Status::Failed(t) => t,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Statuses {
    pub claude: Status,
    pub codex: Status,
    /// Antigravity is installed (it has no hook Pilox could add).
    pub antigravity: bool,
}

// ---- settings.json and hooks.json ----------------------------------------------------------

/// The part of a command before `flag` names an exe called pilox.exe (any folder: a stale
/// path from an older location is still ours).
fn is_pilox_command(cmd: &str, flag: &str) -> bool {
    let Some(at) = cmd.find(flag) else {
        return false;
    };
    let exe = cmd[..at]
        .trim()
        .trim_start_matches('&')
        .trim()
        .trim_matches('"')
        .trim();
    exe.rsplit(['\\', '/'])
        .next()
        .is_some_and(|n| n.eq_ignore_ascii_case("pilox.exe"))
}

fn hook_is_ours(h: &Value, agent: Agent) -> bool {
    let flag = format!("--hook {}", agent.name());
    h.get("command")
        .and_then(Value::as_str)
        .is_some_and(|c| is_pilox_command(c, &flag))
}

/// The settings object and whether the text had a byte-order mark. A blank file is an empty
/// object; anything else that is not a JSON object is refused.
fn parse(text: &str, agent: Agent) -> Result<(Map<String, Value>, bool), &'static str> {
    let bom = text.starts_with(BOM);
    let body = text.trim_start_matches(BOM);
    if body.trim().is_empty() {
        return Ok((Map::new(), bom));
    }
    match serde_json::from_str::<Value>(body) {
        Ok(Value::Object(m)) => Ok((m, bom)),
        _ => Err(agent.unreadable()),
    }
}

fn write(root: &Map<String, Value>, bom: bool) -> Result<String, &'static str> {
    let mut s = serde_json::to_string_pretty(root).map_err(|_| WRITE_FAILED)?;
    s.push('\n');
    if bom {
        s.insert(0, BOM);
    }
    Ok(s)
}

/// Removes Pilox's hook commands (and an entry left with no command). Returns the event names
/// whose arrays this emptied.
fn remove_ours(hooks: &mut Map<String, Value>, agent: Agent) -> Vec<String> {
    let mut emptied = Vec::new();
    for (event, arr) in hooks.iter_mut() {
        let Value::Array(entries) = arr else { continue };
        let before = entries.len();
        entries.retain_mut(|e| match e.get_mut("hooks") {
            Some(Value::Array(hs)) => {
                let n = hs.len();
                hs.retain(|h| !hook_is_ours(h, agent));
                !(n > 0 && hs.is_empty())
            }
            _ => true,
        });
        if before > 0 && entries.is_empty() {
            emptied.push(event.clone());
        }
    }
    emptied
}

/// `text` (None: no file yet) with exactly one Pilox entry per hooked event. Pure.
pub fn hooks_connect(text: Option<&str>, agent: Agent, exe: &str) -> Result<String, &'static str> {
    let (mut root, bom) = parse(text.unwrap_or(""), agent)?;
    let hooks = root
        .entry("hooks")
        .or_insert_with(|| Value::Object(Map::new()));
    let Value::Object(hooks) = hooks else {
        return Err(agent.unreadable());
    };
    // The hooked events keep their place in the file; any other array emptied (a stale entry
    // under an event Pilox no longer hooks) goes.
    for e in remove_ours(hooks, agent) {
        if !agent.events().iter().any(|(n, _)| *n == e) {
            hooks.remove(&e);
        }
    }
    let cmd = agent.command(exe);
    for &(event, matcher) in agent.events() {
        let arr = hooks
            .entry(event)
            .or_insert_with(|| Value::Array(Vec::new()));
        let Value::Array(arr) = arr else {
            return Err(agent.unreadable());
        };
        let command = if event == ASK_EVENT {
            json!([{ "type": "command", "command": cmd, "timeout": ASK_TIMEOUT_S }])
        } else {
            json!([{ "type": "command", "command": cmd }])
        };
        let mut entry = Map::new();
        if matcher {
            entry.insert("matcher".into(), Value::String(String::new()));
        }
        entry.insert("hooks".into(), command);
        arr.push(Value::Object(entry));
    }
    write(&root, bom)
}

/// `text` without Pilox's entries; event arrays and `hooks` this empties go. Pure.
pub fn hooks_disconnect(text: &str, agent: Agent) -> Result<String, &'static str> {
    let (mut root, bom) = parse(text, agent)?;
    let mut drop_hooks = false;
    if let Some(Value::Object(hooks)) = root.get_mut("hooks") {
        let had = !hooks.is_empty();
        for e in remove_ours(hooks, agent) {
            hooks.remove(&e);
        }
        drop_hooks = had && hooks.is_empty();
    }
    if drop_hooks {
        root.remove("hooks");
    }
    write(&root, bom)
}

/// Connected when every hooked event runs this exe. Pure.
pub fn hooks_status(text: Option<&str>, agent: Agent, exe: &str) -> Status {
    let Some(text) = text else {
        return Status::NotConnected;
    };
    let root = match parse(text, agent) {
        Ok((r, _)) => r,
        Err(e) => return Status::Failed(e),
    };
    let cmd = agent.command(exe);
    let has = |event: &str| {
        root.get("hooks")
            .and_then(|h| h.get(event))
            .and_then(Value::as_array)
            .is_some_and(|entries| {
                entries.iter().any(|e| {
                    e.get("hooks").and_then(Value::as_array).is_some_and(|hs| {
                        hs.iter()
                            .any(|h| h.get("command").and_then(Value::as_str) == Some(&cmd))
                    })
                })
            })
    };
    if agent.events().iter().all(|(e, _)| has(e)) {
        Status::Connected
    } else {
        Status::NotConnected
    }
}

// ---- Codex: the retired notify line in config.toml (line edits: no TOML crate) ---------------

struct Lines {
    bom: bool,
    crlf: bool,
    lines: Vec<String>,
    /// The text ended with a line break.
    trailing: bool,
}

fn split_lines(text: &str) -> Lines {
    let bom = text.starts_with(BOM);
    let body = text.trim_start_matches(BOM);
    let crlf = body.contains("\r\n");
    let trailing = body.is_empty() || body.ends_with('\n');
    let mut lines: Vec<String> = body
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l).to_owned())
        .collect();
    if body.ends_with('\n') || body.is_empty() {
        lines.pop();
    }
    Lines {
        bom,
        crlf,
        lines,
        trailing,
    }
}

fn join_lines(l: &Lines) -> String {
    let eol = if l.crlf { "\r\n" } else { "\n" };
    let mut s = String::new();
    if l.bom {
        s.push(BOM);
    }
    s.push_str(&l.lines.join(eol));
    if l.trailing && !l.lines.is_empty() {
        s.push_str(eol);
    }
    s
}

fn is_notify_key(line: &str) -> bool {
    line.trim_start()
        .strip_prefix("notify")
        .is_some_and(|r| r.trim_start().starts_with('='))
}

fn is_our_notify(line: &str) -> bool {
    is_notify_key(line)
        && line.contains("\"--hook\"")
        && line.contains("\"codex\"")
        && line.to_ascii_lowercase().contains("pilox.exe")
}

/// `text` without Pilox's notify line(s). Pure.
pub fn drop_codex_notify(text: &str) -> String {
    let mut l = split_lines(text);
    l.lines.retain(|x| !is_our_notify(x));
    join_lines(&l)
}

// ---- Files (blocking: T2 only) ---------------------------------------------------------------

/// The file's text, None when it (or its folder) does not exist.
fn read(path: &Path, unreadable: &'static str) -> Result<Option<String>, &'static str> {
    match std::fs::read_to_string(path) {
        Ok(s) => Ok(Some(s)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) if e.kind() == std::io::ErrorKind::InvalidData => Err(unreadable),
        Err(_) => Err(READ_FAILED),
    }
}

/// Writes `new` unless it equals `old`; keeps a one-time backup of an existing file first.
fn save(dir: &Path, name: &str, old: Option<&str>, new: &str) -> Result<(), &'static str> {
    if old == Some(new) {
        return Ok(());
    }
    if old.is_some() {
        let bak = dir.join(format!("{name}.pilox-bak"));
        if !bak.exists() {
            std::fs::copy(dir.join(name), &bak).map_err(|_| BACKUP_FAILED)?;
        }
    }
    write_named_atomic(dir, name, new.as_bytes()).map_err(|_| WRITE_FAILED)
}

fn place(home: &Path, agent: Agent) -> (std::path::PathBuf, &'static str, &'static str) {
    match agent {
        Agent::Claude => (home.join(CLAUDE_DIR), CLAUDE_FILE, CLAUDE_UNREADABLE),
        Agent::Codex => (home.join(CODEX_DIR), CODEX_FILE, CODEX_UNREADABLE),
    }
}

/// Adds Pilox's hook for `agent` under `home`. Ok, or why nothing was written.
pub fn connect(home: &Path, agent: Agent, exe: &str) -> Result<(), &'static str> {
    let (dir, name, unreadable) = place(home, agent);
    let old = read(&dir.join(name), unreadable)?;
    let new = hooks_connect(old.as_deref(), agent, exe)?;
    save(&dir, name, old.as_deref(), &new)?;
    drop_old_notify(home, agent)
}

/// Takes out the `notify` line an older Pilox wrote; a turn would end twice with both.
fn drop_old_notify(home: &Path, agent: Agent) -> Result<(), &'static str> {
    if agent != Agent::Codex {
        return Ok(());
    }
    let dir = home.join(CODEX_DIR);
    match read(&dir.join(CODEX_OLD_FILE), CODEX_OLD_UNREADABLE)? {
        Some(t) => save(&dir, CODEX_OLD_FILE, Some(&t), &drop_codex_notify(&t)),
        None => Ok(()),
    }
}

/// Removes Pilox's hook for `agent` under `home`; a missing file is left missing.
pub fn disconnect(home: &Path, agent: Agent) -> Result<(), &'static str> {
    drop_old_notify(home, agent)?;
    let (dir, name, unreadable) = place(home, agent);
    let Some(old) = read(&dir.join(name), unreadable)? else {
        return Ok(());
    };
    let new = hooks_disconnect(&old, agent)?;
    save(&dir, name, Some(&old), &new)
}

fn status_of(home: &Path, agent: Agent, exe: &str) -> Status {
    let (dir, name, unreadable) = place(home, agent);
    match read(&dir.join(name), unreadable) {
        Ok(t) => hooks_status(t.as_deref(), agent, exe),
        Err(e) => Status::Failed(e),
    }
}

/// Every agent's state under `home` (`local_app_data`: where Antigravity installs per user).
pub fn statuses(home: &Path, local_app_data: Option<&Path>, exe: &str) -> Statuses {
    Statuses {
        claude: status_of(home, Agent::Claude, exe),
        codex: status_of(home, Agent::Codex, exe),
        antigravity: home.join(".gemini").join("antigravity").is_dir()
            || local_app_data.is_some_and(|l| l.join("Programs").join("Antigravity").is_dir()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const EXE: &str = "C:\\Apps\\Pilox\\pilox.exe";

    /// A throwaway home folder under the temp folder (never the real profile).
    struct Home(PathBuf);

    impl Home {
        fn new(tag: &str) -> Self {
            let p =
                std::env::temp_dir().join(format!("pilox-connect-{}-{tag}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).expect("temp home");
            Home(p)
        }
        fn put(&self, rel: &str, text: &str) {
            let f = self.0.join(rel);
            std::fs::create_dir_all(f.parent().expect("parent")).expect("dir");
            std::fs::write(f, text).expect("write");
        }
        fn get(&self, rel: &str) -> Option<String> {
            std::fs::read_to_string(self.0.join(rel)).ok()
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const CS: &str = ".claude\\settings.json";
    const CX: &str = ".codex\\hooks.json";
    const CX_OLD: &str = ".codex\\config.toml";

    fn ours_per_event(text: &str) -> Vec<usize> {
        let v: Value = serde_json::from_str(text).expect("json");
        CLAUDE_EVENTS
            .iter()
            .map(|(e, _)| {
                v["hooks"][e].as_array().map_or(0, |a| {
                    a.iter()
                        .filter(|x| hook_is_ours(&x["hooks"][0], Agent::Claude))
                        .count()
                })
            })
            .collect()
    }

    #[test]
    fn claude_fresh_create_and_double_connect() {
        let h = Home::new("claude-fresh");
        assert_eq!(statuses(&h.0, None, EXE).claude, Status::NotConnected);
        connect(&h.0, Agent::Claude, EXE).expect("connect");
        let a = h.get(CS).expect("created");
        assert!(a.ends_with("}\n") && a.contains("\n  \"hooks\": {"));
        assert_eq!(ours_per_event(&a), vec![1; CLAUDE_EVENTS.len()]);
        assert!(a.contains("\"matcher\": \"\""));
        assert!(
            h.get(".claude\\settings.json.pilox-bak").is_none(),
            "no file to back up"
        );
        connect(&h.0, Agent::Claude, EXE).expect("again");
        assert_eq!(h.get(CS).expect("file"), a, "idempotent");
        assert_eq!(statuses(&h.0, None, EXE).claude, Status::Connected);
    }

    #[test]
    fn claude_partial_and_stale_state_is_fixed() {
        let stale = r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"\"D:\\old\\PILOX.EXE\" --hook claude"}]}],
            "PreToolUse":[{"matcher":"","hooks":[{"type":"command","command":"\"C:\\Apps\\Pilox\\pilox.exe\" --hook claude"}]},
                          {"matcher":"","hooks":[{"type":"command","command":"\"C:\\Apps\\Pilox\\pilox.exe\" --hook claude"}]}],
            "SubagentStop":[{"hooks":[{"type":"command","command":"pilox.exe --hook claude"}]}]}}"#;
        let out = hooks_connect(Some(stale), Agent::Claude, EXE).expect("connect");
        assert_eq!(ours_per_event(&out), vec![1; CLAUDE_EVENTS.len()]);
        assert!(!out.contains("old"), "the stale path went");
        assert!(!out.contains("SubagentStop"), "an array Pilox emptied went");
        assert_eq!(
            hooks_status(Some(&out), Agent::Claude, EXE),
            Status::Connected
        );
        assert_eq!(
            hooks_status(Some(stale), Agent::Claude, EXE),
            Status::NotConnected
        );
    }

    #[test]
    fn claude_unrelated_settings_survive_and_disconnect_removes_only_ours() {
        let mine = r#"{
  "model": "opus",
  "hooks": {
    "Stop": [{"hooks": [{"type": "command", "command": "notify-send done"}]}],
    "PreCompact": [{"hooks": [{"type": "command", "command": "x.exe --hook claude"}]}]
  },
  "permissions": {"allow": ["Bash(ls)"]}
}"#;
        let on = hooks_connect(Some(mine), Agent::Claude, EXE).expect("connect");
        let v: Value = serde_json::from_str(&on).expect("json");
        let keys: Vec<&String> = v.as_object().expect("obj").keys().collect();
        assert_eq!(keys, ["model", "hooks", "permissions"], "order kept");
        assert_eq!(v["hooks"]["Stop"].as_array().map(Vec::len), Some(2));
        assert_eq!(
            v["hooks"]["Stop"][0]["hooks"][0]["command"],
            "notify-send done"
        );
        assert_eq!(v["permissions"]["allow"][0], "Bash(ls)");
        let off = hooks_disconnect(&on, Agent::Claude).expect("disconnect");
        let w: Value = serde_json::from_str(&off).expect("json");
        assert_eq!(
            w,
            serde_json::from_str::<Value>(mine).expect("json"),
            "back to the start"
        );
        assert_eq!(
            hooks_status(Some(&off), Agent::Claude, EXE),
            Status::NotConnected
        );
    }

    #[test]
    fn claude_foreign_permission_hooks_survive() {
        let mine = r#"{
  "hooks": {
    "PermissionRequest": [
      {"matcher": "Bash", "hooks": [{"type": "command", "command": "guard.exe", "timeout": 5}]}
    ]
  },
  "env": {"A": "1"}
}"#;
        let on = hooks_connect(Some(mine), Agent::Claude, EXE).expect("connect");
        let v: Value = serde_json::from_str(&on).expect("json");
        let arr = v["hooks"]["PermissionRequest"].as_array().expect("array");
        assert_eq!(arr.len(), 2);
        assert_eq!(arr[0]["hooks"][0]["command"], "guard.exe");
        assert_eq!(arr[0]["matcher"], "Bash");
        assert_eq!(arr[1]["matcher"], "");
        assert_eq!(
            arr[1]["hooks"][0]["timeout"], 90,
            "ours waits past the 80 s deadline"
        );
        assert!(
            v["hooks"]["PreToolUse"][0]["hooks"][0]
                .get("timeout")
                .is_none(),
            "the timeout is on the permission entry only"
        );
        assert_eq!(v["env"]["A"], "1");
        assert_eq!(
            hooks_status(Some(&on), Agent::Claude, EXE),
            Status::Connected
        );
        let off = hooks_disconnect(&on, Agent::Claude).expect("disconnect");
        assert_eq!(
            serde_json::from_str::<Value>(&off).expect("json"),
            serde_json::from_str::<Value>(mine).expect("json"),
            "the foreign hook and every other key are back as they were"
        );
    }

    #[test]
    fn claude_disconnect_cleans_up_empties() {
        let on = hooks_connect(Some("{\"a\": 1}"), Agent::Claude, EXE).expect("connect");
        assert_eq!(
            hooks_disconnect(&on, Agent::Claude).expect("off"),
            "{\n  \"a\": 1\n}\n"
        );
        let keep = r#"{"hooks": {}, "x": {"Stop": []}}"#;
        let off = hooks_disconnect(keep, Agent::Claude).expect("off");
        assert!(
            off.contains("\"hooks\": {}"),
            "an empty hooks Pilox did not empty stays"
        );
        let h = Home::new("claude-missing");
        disconnect(&h.0, Agent::Claude).expect("no-op");
        assert!(h.get(CS).is_none(), "nothing created");
    }

    #[test]
    fn claude_unreadable_json_is_refused() {
        let h = Home::new("claude-bad");
        h.put(CS, "{ \"model\": \"opus\", ");
        assert_eq!(connect(&h.0, Agent::Claude, EXE), Err(CLAUDE_UNREADABLE));
        assert_eq!(disconnect(&h.0, Agent::Claude), Err(CLAUDE_UNREADABLE));
        assert_eq!(
            h.get(CS).as_deref(),
            Some("{ \"model\": \"opus\", "),
            "untouched"
        );
        assert!(h.get(".claude\\settings.json.pilox-bak").is_none());
        assert_eq!(
            statuses(&h.0, None, EXE).claude,
            Status::Failed(CLAUDE_UNREADABLE)
        );
        assert_eq!(
            hooks_connect(Some("[1]"), Agent::Claude, EXE),
            Err(CLAUDE_UNREADABLE)
        );
        assert_eq!(
            hooks_connect(Some("{\"hooks\": 3}"), Agent::Claude, EXE),
            Err(CLAUDE_UNREADABLE)
        );
    }

    #[test]
    fn backup_is_made_once() {
        let h = Home::new("backup");
        h.put(CS, "{\"model\": \"opus\"}");
        connect(&h.0, Agent::Claude, EXE).expect("connect");
        let bak = ".claude\\settings.json.pilox-bak";
        assert_eq!(h.get(bak).as_deref(), Some("{\"model\": \"opus\"}"));
        disconnect(&h.0, Agent::Claude).expect("off");
        connect(&h.0, Agent::Claude, EXE).expect("on");
        assert_eq!(
            h.get(bak).as_deref(),
            Some("{\"model\": \"opus\"}"),
            "never overwritten"
        );
        h.put(CX, "{\"hooks\": {}}");
        connect(&h.0, Agent::Codex, EXE).expect("codex");
        assert_eq!(
            h.get(".codex\\hooks.json.pilox-bak").as_deref(),
            Some("{\"hooks\": {}}")
        );
        assert!(
            !h.0.join(".claude\\settings.json.tmp").exists(),
            "temp renamed"
        );
    }

    #[test]
    fn codex_hooks_beside_others() {
        let h = Home::new("codex");
        let theirs = r#"{"hooks":{"Stop":[{"hooks":[{"command":"& 'C:/x/other.exe' native-hook codex","type":"command"}]}]}}"#;
        h.put(CX, theirs);
        assert_eq!(statuses(&h.0, None, EXE).codex, Status::NotConnected);
        connect(&h.0, Agent::Codex, EXE).expect("connect");
        let on = h.get(CX).expect("file");
        let v: Value = serde_json::from_str(&on).expect("json");
        assert_eq!(v["hooks"]["Stop"].as_array().map(Vec::len), Some(2));
        assert_eq!(
            v["hooks"]["PostToolUse"][0]["hooks"][0]["command"],
            "& \"C:\\Apps\\Pilox\\pilox.exe\" --hook codex"
        );
        assert_eq!(
            v["hooks"]["PermissionRequest"][0]["hooks"][0]["timeout"],
            90
        );
        assert_eq!(statuses(&h.0, None, EXE).codex, Status::Connected);
        connect(&h.0, Agent::Codex, EXE).expect("again");
        assert_eq!(h.get(CX).expect("file"), on, "idempotent");
        disconnect(&h.0, Agent::Codex).expect("off");
        assert_eq!(
            serde_json::from_str::<Value>(&h.get(CX).expect("file")).expect("json"),
            serde_json::from_str::<Value>(theirs).expect("json")
        );
    }

    #[test]
    fn the_old_codex_notify_line_goes() {
        let h = Home::new("codex-old");
        let ours = "notify = [\"D:\\\\old\\\\Pilox.exe\", \"--hook\", \"codex\"]";
        h.put(CX_OLD, &format!("model = \"o3\"\r\n{ours}\r\n[a]\r\nb = 1"));
        connect(&h.0, Agent::Codex, EXE).expect("connect");
        assert_eq!(
            h.get(CX_OLD).as_deref(),
            Some("model = \"o3\"\r\n[a]\r\nb = 1")
        );
        let foreign = "notify = [\"python\", \"notify.py\"]\n";
        h.put(CX_OLD, foreign);
        connect(&h.0, Agent::Codex, EXE).expect("someone else's stays and is no obstacle");
        assert_eq!(h.get(CX_OLD).as_deref(), Some(foreign));
    }

    #[test]
    fn antigravity_is_status_only() {
        let h = Home::new("antigravity");
        assert!(!statuses(&h.0, None, EXE).antigravity);
        std::fs::create_dir_all(h.0.join("lad\\Programs\\Antigravity")).expect("dir");
        assert!(statuses(&h.0, Some(&h.0.join("lad")), EXE).antigravity);
        std::fs::create_dir_all(h.0.join(".gemini\\antigravity")).expect("dir");
        assert!(statuses(&h.0, None, EXE).antigravity);
    }

    #[test]
    fn statuses_label() {
        assert_eq!(Status::Connected.label(), "Connected");
        assert_eq!(Status::NotConnected.label(), "Not connected");
        assert_eq!(Status::Failed(READ_FAILED).label(), READ_FAILED);
        assert_eq!(Agent::Codex.name(), "codex");
    }
}
