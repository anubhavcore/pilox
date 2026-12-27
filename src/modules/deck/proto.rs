//! Pilox Remote's messages (Remote Phases 1-5B): JSON text messages on a sealed
//! connection (`seal::Open::Remote`).
//!
//! Phone -> PC: `hello {v}` first, then `sub {tab}` whenever the open tab changes, `ping`
//! (every 20 s while the page is visible) and `cmd {id, op, arg}`, where `op` and `arg` are
//! one of Pilox Remote's own commands (`remote_cmd`, `key_cmd`, `apps_cmd`, `transfer_cmd`,
//! `system::system_cmd`) or one of the shared actions (`remote::parse_action`: media, volume,
//! Focus, power).
//! `pic {id, op, arg}` asks for a picture (`art` by its generation, `icon` by its key), answered with
//! bytes: the id (u32, little-endian), then the picture, or nothing when there is none.
//! PC -> phone: `welcome {v, pc}`, `state {tab, data}` (only for the tab the phone has open),
//! `lyrics {data}` (the song's lines, to phones on Home, once per change), `catalog {data}`
//! (the Add sheet's apps, to phones on Apps, when asked), `offer {files}` (the files just offered
//! to the phone, each `{id, name, bytes}`, which an open page saves at once: to every Remote
//! socket, whatever its tab), `cpu {pct}` (the processor use for the header pill, every 2 s to
//! phones on Home, Apps or Transfer), `ack {id, code}`
//! (the action's HTTP-style status: 200, 202 = tap again, 4xx; a Pull's `ack` also carries
//! `text`), `pong`, and `bye {reason}` just before the PC closes the socket.
//!
//! Parsing is pure and strict: a message is at most `MAX_MESSAGE` bytes (only a `clip/send` or
//! `url/open` command may be longer, up to `MAX_FRAME`), unknown fields and types are refused,
//! and nothing in it is ever logged. Only those two and `reminder/add` take an argument over
//! the 16-byte action body; each checks its own limit (413).

use serde::Deserialize;

use super::apps::{self, AppsCmd, Macro};
use super::remote::RemoteAction;
use super::trackpad::{text_ok, Combo, KeyCmd, MAX_BACKSPACES};
use super::transfer::{self, TransferCmd};

/// The protocol version; a page of another version is told `bye version` and reloads (2: the
/// Home tab's commands and `lyrics`, Remote Phase 2; 3: the Control tab's keys, Phase 3; 4: the
/// Apps tab's commands and `catalog`, Phase 4A; 5: mixer Solo and Open Windows, Phase 4A.2;
/// 6: the Transfer tab's commands and a Pull's `ack` text, Phase 4B; 7: `offer`, and the
/// offered files' ids and sizes, Phase 4B.2; 8: `offer` lists the files, Phase 4B.3; 9: the
/// System tab's state and commands, Restart / Shutdown, `cpu`, Phase 5B; 10: sealed connections and
/// `pic`).
pub const VERSION: u32 = 10;
/// The largest message the PC reads (a `cmd` is well under 100 bytes).
pub const MAX_MESSAGE: usize = 1024;
/// The largest frame the socket reads: a `clip/send` of `transfer::MAX_CLIP_BYTES` with room
/// for its JSON escaping. Any other message over `MAX_MESSAGE` is refused.
pub const MAX_FRAME: usize = 160 * 1024;
/// An `op` is a lowercase action path, at most this long.
const MAX_OP: usize = 32;
/// The furthest absolute seek, seconds (a day: longer than any track).
pub const MAX_SEEK_S: u32 = 86_400;
/// Reminder ids are SQLite row ids: positive, at most this many digits (within `arg`'s bytes).
const MAX_ID_DIGITS: usize = 15;

/// The five tabs of the phone app, in the bottom bar's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Tab {
    Home = 0,
    Control = 1,
    Apps = 2,
    Transfer = 3,
    System = 4,
}

/// A connection with no tab yet (before its first `sub`), as its atomic holds it.
pub const NO_TAB: u8 = u8::MAX;

impl Tab {
    pub const ALL: [Tab; 5] = [
        Tab::Home,
        Tab::Control,
        Tab::Apps,
        Tab::Transfer,
        Tab::System,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Tab::Home => "home",
            Tab::Control => "control",
            Tab::Apps => "apps",
            Tab::Transfer => "transfer",
            Tab::System => "system",
        }
    }

    fn from_name(s: &str) -> Option<Tab> {
        Tab::ALL.into_iter().find(|t| t.name() == s)
    }
}

/// A parsed phone message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClientMsg {
    Hello {
        v: u32,
    },
    Sub(Tab),
    Ping,
    /// `op` is checked to be an action path; the action parser validates it and `arg`.
    Cmd {
        id: u32,
        op: String,
        arg: String,
    },
    /// A picture for the page.
    Pic {
        id: u32,
        pic: Pic,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pic {
    /// The cover of this generation (Home's `art`).
    Art(u64),
    /// An Apps tab icon by its key.
    Icon(String),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    t: String,
    v: Option<u32>,
    tab: Option<String>,
    id: Option<u32>,
    op: Option<String>,
    arg: Option<String>,
}

fn op_ok(op: &str) -> bool {
    !op.is_empty()
        && op.len() <= MAX_OP
        && op
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b == b'/' || b == b'-')
        && !op.starts_with('/')
        && !op.ends_with('/')
        && !op.contains("//")
}

/// The commands whose argument is text or a link: their limits are checked by
/// `transfer_cmd` and `system::system_cmd` (413), not by the 16-byte action body.
fn long_arg(op: &str) -> bool {
    matches!(op, "clip/send" | "url/open" | "reminder/add")
}

/// One text frame -> a message; None for anything malformed. Pure.
pub fn parse(text: &str) -> Option<ClientMsg> {
    if text.len() > MAX_FRAME {
        return None;
    }
    let small = text.len() <= MAX_MESSAGE;
    let r: Raw = serde_json::from_str(text).ok()?;
    let only = |v: bool, tab: bool, cmd: bool| {
        r.v.is_some() == v
            && r.tab.is_some() == tab
            && (r.id.is_some() && r.op.is_some()) == cmd
            && (cmd || (r.id.is_none() && r.op.is_none() && r.arg.is_none()))
    };
    match r.t.as_str() {
        _ if !small && !r.op.as_deref().is_some_and(long_arg) => None,
        "hello" if only(true, false, false) => r.v.map(|v| ClientMsg::Hello { v }),
        "sub" if only(false, true, false) => r
            .tab
            .as_deref()
            .and_then(Tab::from_name)
            .map(ClientMsg::Sub),
        "ping" if only(false, false, false) => Some(ClientMsg::Ping),
        "cmd" if only(false, false, true) => {
            let op = r.op?;
            let arg = r.arg.unwrap_or_default();
            let fits = long_arg(&op) || arg.len() as u64 <= super::remote::MAX_ACTION_BODY;
            (op_ok(&op) && fits).then_some(ClientMsg::Cmd { id: r.id?, op, arg })
        }
        "pic" if only(false, false, true) => {
            let arg = r.arg?;
            let pic = match r.op.as_deref()? {
                "art" => Pic::Art(digits(&arg, 15)? as u64),
                "icon" if apps::key_ok(&arg) => Pic::Icon(arg),
                _ => return None,
            };
            Some(ClientMsg::Pic { id: r.id?, pic })
        }
        _ => None,
    }
}

/// 1..=`max` ASCII digits and nothing else (no sign, space or point). Pure.
fn digits(arg: &str, max: usize) -> Option<i64> {
    if arg.is_empty() || arg.len() > max || !arg.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    arg.parse().ok()
}

fn flag(arg: &str) -> Result<bool, u16> {
    match arg {
        "1" => Ok(true),
        "0" => Ok(false),
        _ => Err(400),
    }
}

/// Pilox Remote's own Home commands (Remote Phase 2). `None` when `op` is not one of them (the
/// shared action parser reads it then), else the action or 400 for an argument that does not
/// fit.
/// Pure.
pub fn remote_cmd(op: &str, arg: &str) -> Option<Result<RemoteAction, u16>> {
    use RemoteAction as A;
    let upto = |max: usize| digits(arg, 6).filter(|&n| n <= max as i64).ok_or(400);
    Some(match op {
        "media/seek-to" => upto(MAX_SEEK_S as usize).map(|s| A::SeekTo(s as u32)),
        "island/theme" => {
            upto(crate::render::theme::THEMES.len() - 1).map(|i| A::IslandTheme(i as u8))
        }
        "island/game" => flag(arg).map(A::GameGate),
        "island/hide" => flag(arg).map(A::HideIsland),
        "reminder/done" => digits(arg, MAX_ID_DIGITS)
            .filter(|&id| id > 0)
            .map(A::ReminderDone)
            .ok_or(400),
        _ => return None,
    })
}

/// The Control tab's keys (Remote Phase 3), also only on Pilox Remote's socket: `key/press
/// <name>` (an allowlisted combination), `key/back <n>` (1..=`MAX_BACKSPACES` backspaces) and
/// `key/type <text>` (printable text, at most `arg`'s 16 bytes). `None` when `op` is not one of
/// them, else the command or 400. Pure.
pub fn key_cmd(op: &str, arg: &str) -> Option<Result<KeyCmd, u16>> {
    Some(match op {
        "key/press" => Combo::from_name(arg).map(KeyCmd::Press).ok_or(400),
        "key/back" => digits(arg, 2)
            .filter(|n| (1..=i64::from(MAX_BACKSPACES)).contains(n))
            .map(|n| KeyCmd::Back(n as u8))
            .ok_or(400),
        "key/type" if text_ok(arg) => Ok(KeyCmd::Type(arg.to_owned())),
        "key/type" => Err(400),
        _ => return None,
    })
}

/// The Transfer tab's commands (Remote Phase 4B), only on Pilox Remote's socket: `clip/send
/// <text>` (`transfer::clip_in`), `clip/pull` and `url/open <link>` (`transfer::web_url`).
/// `None` when `op` is not one of them, else the command, 400, or 413 for text or a link over
/// its limit. Pure.
pub fn transfer_cmd(op: &str, arg: &str) -> Option<Result<TransferCmd, u16>> {
    Some(match op {
        "clip/send" => transfer::clip_in(arg).map(TransferCmd::ClipSend),
        "clip/pull" if arg.is_empty() => Ok(TransferCmd::ClipPull),
        "clip/pull" => Err(400),
        "url/open" => transfer::web_url(arg).map(|u| TransferCmd::OpenUrl(u.to_owned())),
        _ => return None,
    })
}

/// `<a>:<b>` split at its only colon. Pure.
fn pair(arg: &str) -> Option<(&str, &str)> {
    let (a, b) = arg.split_once(':')?;
    (!b.contains(':')).then_some((a, b))
}

/// The Apps tab's commands (Remote Phase 4A), also only on Pilox Remote's socket. Every
/// argument names something the PC published (a key, a process id from the mixer, an
/// allowlisted macro) and is checked against it by the connection thread: `audio/output
/// <key>`, `mic/mute 0|1`, `app/launch|add|remove <key>`, `app/move <key>:<0..11>`,
/// `app/catalog`, `mixer/volume <pid>:<0..100>`, `mixer/mute <pid>:<0|1>`, `mixer/solo <pid>`,
/// `mixer/unsolo`, `win/focus <window handle>`, `macro/run <id>`,
/// `macro/set <slot 0..5>:<id>`. `None` when `op` is not one of them, else the command or
/// 400. Pure.
pub fn apps_cmd(op: &str, arg: &str) -> Option<Result<AppsCmd, u16>> {
    use AppsCmd as C;
    let hex = |s: &str| apps::key_ok(s).then(|| s.to_owned());
    let pid = |s: &str| {
        digits(s, 10)
            .filter(|&p| p > 0 && p <= i64::from(u32::MAX))
            .map(|p| p as u32)
    };
    let max_pos = crate::store::settings::MAX_LAUNCHER as i64 - 1;
    let r = match op {
        "audio/output" => hex(arg).map(C::Output),
        "mic/mute" => return Some(flag(arg).map(C::Mic)),
        "app/launch" => hex(arg).map(C::Launch),
        "app/add" => hex(arg).map(C::Add),
        "app/remove" => hex(arg).map(C::Remove),
        "app/move" => pair(arg).and_then(|(k, p)| {
            let to = digits(p, 2).filter(|&n| n <= max_pos)?;
            Some(C::Move(hex(k)?, to as u8))
        }),
        "app/catalog" => arg.is_empty().then_some(C::Catalog),
        "mixer/volume" => pair(arg).and_then(|(p, v)| {
            let v = digits(v, 3).filter(|&n| n <= 100)?;
            Some(C::Volume(pid(p)?, v as u8))
        }),
        "mixer/mute" => pair(arg).and_then(|(p, m)| Some(C::Mute(pid(p)?, flag(m).ok()?))),
        "mixer/solo" => pid(arg).map(C::Solo),
        "mixer/unsolo" => arg.is_empty().then_some(C::Unsolo),
        "win/focus" => pid(arg).map(|h| C::Focus(h as isize)),
        "macro/run" => Macro::from_id(arg).map(C::Run),
        "macro/set" => pair(arg).and_then(|(slot, id)| {
            let slot = digits(slot, 1).filter(|&n| n < apps::SLOTS as i64)?;
            Some(C::SetMacro(slot as u8, Macro::from_id(id)?))
        }),
        _ => return None,
    };
    Some(r.ok_or(400))
}

/// Why the PC ends a connection (sent as `bye` before the close).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bye {
    /// Pilox Remote was turned off on the PC.
    Off,
    /// Regenerate made the phone's address invalid: it must scan the new QR code.
    Unpaired,
    /// The page speaks another protocol version: it reloads.
    Version,
}

impl Bye {
    pub fn name(self) -> &'static str {
        match self {
            Bye::Off => "off",
            Bye::Unpaired => "unpaired",
            Bye::Version => "version",
        }
    }
}

/// `welcome`: the version and this PC's name for the status pill. Pure.
pub fn welcome(pc: &str) -> String {
    serde_json::json!({ "t": "welcome", "v": VERSION, "pc": pc }).to_string()
}

/// `state` for `tab`; `data` is already JSON (the app's snapshot, or `null`). Pure.
pub fn state(tab: Tab, data: &str) -> String {
    format!(
        "{{\"t\":\"state\",\"tab\":\"{}\",\"data\":{data}}}",
        tab.name()
    )
}

/// `lyrics`: the current song's lines for the Home tab's sheet; `data` is already JSON. Pure.
pub fn lyrics(data: &str) -> String {
    format!("{{\"t\":\"lyrics\",\"data\":{data}}}")
}

/// `catalog`: the apps the Add sheet offers; `data` is already JSON. Pure.
pub fn catalog(data: &str) -> String {
    format!("{{\"t\":\"catalog\",\"data\":{data}}}")
}

/// `offer`: the files just offered to the phone, which an open page saves without a tap. Pure.
pub fn offer(files: &[super::SharedFile]) -> String {
    serde_json::json!({ "t": "offer", "files": transfer::shared_json(files) }).to_string()
}

/// `cpu`: the processor use, whole percent, for the header pill. Pure.
pub fn cpu(pct: f32) -> String {
    format!(
        "{{\"t\":\"cpu\",\"pct\":{}}}",
        pct.clamp(0.0, 100.0).round() as u32
    )
}

/// `ack` for the `cmd` with this id. Pure.
pub fn ack(id: u32, code: u16) -> String {
    format!("{{\"t\":\"ack\",\"id\":{id},\"code\":{code}}}")
}

/// `ack` for a Pull: the PC clipboard's text rides on it. Pure.
pub fn ack_text(id: u32, code: u16, text: &str) -> String {
    serde_json::json!({ "t": "ack", "id": id, "code": code, "text": text }).to_string()
}

pub const PONG: &str = "{\"t\":\"pong\"}";

/// `bye` with its reason. Pure.
pub fn bye(b: Bye) -> String {
    format!("{{\"t\":\"bye\",\"reason\":\"{}\"}}", b.name())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_each_message() {
        assert_eq!(
            parse(r#"{"t":"hello","v":2}"#),
            Some(ClientMsg::Hello { v: 2 })
        );
        for t in Tab::ALL {
            let m = format!(r#"{{"t":"sub","tab":"{}"}}"#, t.name());
            assert_eq!(parse(&m), Some(ClientMsg::Sub(t)));
            assert_ne!(t as u8, NO_TAB);
        }
        assert_eq!(parse(r#"{"t":"ping"}"#), Some(ClientMsg::Ping));
        assert_eq!(
            parse(r#"{"t":"cmd","id":7,"op":"power/lock"}"#),
            Some(ClientMsg::Cmd {
                id: 7,
                op: "power/lock".into(),
                arg: String::new()
            })
        );
        assert_eq!(
            parse(r#"{"t":"cmd","id":0,"op":"volume","arg":"40"}"#),
            Some(ClientMsg::Cmd {
                id: 0,
                op: "volume".into(),
                arg: "40".into()
            })
        );
    }

    #[test]
    fn pictures_are_asked_for_by_name() {
        let p = |op: &str, arg: &str| {
            parse(&format!(
                r#"{{"t":"pic","id":4,"op":"{op}","arg":"{arg}"}}"#
            ))
        };
        let want = |pic| Some(ClientMsg::Pic { id: 4, pic });
        assert_eq!(p("art", "12"), want(Pic::Art(12)));
        assert_eq!(p("icon", "00aabbcc"), want(Pic::Icon("00aabbcc".into())));
        for (op, arg) in [
            ("art", "-1"),
            ("art", ""),
            ("icon", "../x"),
            ("icon", ""),
            ("file", "1"),
        ] {
            assert_eq!(p(op, arg), None, "{op} {arg}");
        }
        assert_eq!(parse(r#"{"t":"pic","id":4,"op":"art"}"#), None);
    }

    #[test]
    fn refuses_malformed_messages() {
        let long_arg = format!(
            r#"{{"t":"cmd","id":1,"op":"volume","arg":"{}"}}"#,
            "1".repeat(17)
        );
        let huge = format!(r#"{{"t":"ping","x":"{}"}}"#, "a".repeat(MAX_MESSAGE));
        for bad in [
            "",
            "ping",
            "{}",
            "[]",
            "null",
            r#"{"t":"hello"}"#,
            r#"{"t":"hello","v":-1}"#,
            r#"{"t":"hello","v":"1"}"#,
            r#"{"t":"hello","v":1,"tab":"home"}"#,
            r#"{"t":"sub"}"#,
            r#"{"t":"sub","tab":"Home"}"#,
            r#"{"t":"sub","tab":"settings"}"#,
            r#"{"t":"sub","tab":null}"#,
            r#"{"t":"ping","v":1}"#,
            r#"{"t":"ping","extra":1}"#,
            r#"{"t":"pong"}"#,
            r#"{"t":"cmd","op":"power/lock"}"#,
            r#"{"t":"cmd","id":1}"#,
            r#"{"t":"cmd","id":1,"op":""}"#,
            r#"{"t":"cmd","id":1,"op":"/api/x"}"#,
            r#"{"t":"cmd","id":1,"op":"../x"}"#,
            r#"{"t":"cmd","id":1,"op":"a//b"}"#,
            r#"{"t":"cmd","id":1,"op":"a/"}"#,
            r#"{"t":"cmd","id":1,"op":"Power/Lock"}"#,
            r#"{"t":"cmd","id":1,"op":"media next"}"#,
            r#"{"t":"cmd","id":1,"op":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}"#,
            r#"{"t":"cmd","id":4294967296,"op":"mute"}"#,
            r#"{"t":"cmd","id":1,"op":"mute","tab":"home"}"#,
            r#"{"t":"hello","v":1}{"t":"ping"}"#,
            long_arg.as_str(),
            huge.as_str(),
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn builds_server_messages() {
        assert_eq!(
            welcome("Desk \"PC\""),
            r#"{"t":"welcome","v":10,"pc":"Desk \"PC\""}"#
        );
        assert_eq!(
            state(Tab::Apps, "null"),
            r#"{"t":"state","tab":"apps","data":null}"#
        );
        assert_eq!(
            state(Tab::Home, r#"{"a":1}"#),
            r#"{"t":"state","tab":"home","data":{"a":1}}"#
        );
        assert_eq!(ack(9, 202), r#"{"t":"ack","id":9,"code":202}"#);
        let files = [super::super::SharedFile {
            id: 4,
            name: "a \"b\".txt".into(),
            path: "C:\\private\\a \"b\".txt".into(),
            bytes: 12,
        }];
        assert_eq!(
            offer(&files),
            r#"{"t":"offer","files":[{"id":4,"name":"a \"b\".txt","bytes":12}]}"#
        );
        assert!(!offer(&files).contains("private"));
        assert_eq!(offer(&[]), r#"{"t":"offer","files":[]}"#);
        assert_eq!(
            lyrics(r#"{"status":"off"}"#),
            r#"{"t":"lyrics","data":{"status":"off"}}"#
        );
        assert_eq!(bye(Bye::Unpaired), r#"{"t":"bye","reason":"unpaired"}"#);
        assert_eq!(cpu(23.5), r#"{"t":"cpu","pct":24}"#);
        assert_eq!(cpu(-3.0), r#"{"t":"cpu","pct":0}"#);
        assert_eq!(cpu(250.0), r#"{"t":"cpu","pct":100}"#);
        for m in [
            cpu(7.0),
            welcome("x"),
            state(Tab::System, "null"),
            ack(1, 200),
            bye(Bye::Off),
            lyrics("null"),
        ] {
            assert!(serde_json::from_str::<serde_json::Value>(&m).is_ok(), "{m}");
        }
        assert!(serde_json::from_str::<serde_json::Value>(PONG).is_ok());
    }

    #[test]
    fn parses_home_commands_strictly() {
        use RemoteAction as A;
        let last = crate::render::theme::THEMES.len() - 1;
        assert_eq!(remote_cmd("media/seek-to", "0"), Some(Ok(A::SeekTo(0))));
        assert_eq!(
            remote_cmd("media/seek-to", "86400"),
            Some(Ok(A::SeekTo(86_400)))
        );
        assert_eq!(
            remote_cmd("island/theme", &last.to_string()),
            Some(Ok(A::IslandTheme(last as u8)))
        );
        assert_eq!(remote_cmd("island/game", "1"), Some(Ok(A::GameGate(true))));
        assert_eq!(remote_cmd("island/game", "0"), Some(Ok(A::GameGate(false))));
        assert_eq!(
            remote_cmd("island/hide", "1"),
            Some(Ok(A::HideIsland(true)))
        );
        assert_eq!(
            remote_cmd("reminder/done", "123456789012345"),
            Some(Ok(A::ReminderDone(123_456_789_012_345)))
        );
        let theme_past = (last + 1).to_string();
        for (op, bad) in [
            ("media/seek-to", ""),
            ("media/seek-to", "-1"),
            ("media/seek-to", "+1"),
            ("media/seek-to", " 1"),
            ("media/seek-to", "1.5"),
            ("media/seek-to", "86401"),
            ("media/seek-to", "0000001"),
            ("island/theme", theme_past.as_str()),
            ("island/theme", "x"),
            ("island/game", ""),
            ("island/game", "2"),
            ("island/game", "true"),
            ("island/hide", "01"),
            ("reminder/done", "0"),
            ("reminder/done", "-5"),
            ("reminder/done", "1234567890123456"),
            ("reminder/done", "1e3"),
        ] {
            assert_eq!(remote_cmd(op, bad), Some(Err(400)), "{op} {bad:?}");
        }
        // Everything else is the shared parser's, and it does not know these.
        assert_eq!(remote_cmd("volume", "40"), None);
        assert_eq!(remote_cmd("island", "1"), None);
        for op in [
            "media/seek-to",
            "island/theme",
            "island/game",
            "island/hide",
            "reminder/done",
        ] {
            assert!(op_ok(op), "{op}");
            assert_eq!(
                super::super::remote::parse_action(op, b"1"),
                Err(404),
                "{op}"
            );
        }
    }

    #[test]
    fn parses_control_keys_strictly() {
        for c in Combo::KEYS {
            assert_eq!(key_cmd("key/press", c.name()), Some(Ok(KeyCmd::Press(c))));
        }
        assert_eq!(key_cmd("key/back", "1"), Some(Ok(KeyCmd::Back(1))));
        assert_eq!(key_cmd("key/back", "64"), Some(Ok(KeyCmd::Back(64))));
        assert_eq!(
            key_cmd("key/type", "héllo 😀"),
            Some(Ok(KeyCmd::Type("héllo 😀".into())))
        );
        for (op, bad) in [
            ("key/press", ""),
            ("key/press", "win-r"),
            ("key/press", "ctrl-alt-del"),
            ("key/press", "ESC"),
            ("key/back", ""),
            ("key/back", "0"),
            ("key/back", "65"),
            ("key/back", "-1"),
            ("key/back", "100"),
            ("key/type", ""),
            ("key/type", "a\nb"),
            ("key/type", "\u{1b}"),
            ("key/type", "\t"),
        ] {
            assert_eq!(key_cmd(op, bad), Some(Err(400)), "{op} {bad:?}");
        }
        // Not keys: the Home commands and the shared parser read these.
        assert_eq!(key_cmd("key", "esc"), None);
        assert_eq!(key_cmd("media/seek-to", "1"), None);
        // Longer text never reaches the parser: `cmd`'s argument is 16 bytes at most.
        let long = format!(
            r#"{{"t":"cmd","id":1,"op":"key/type","arg":"{}"}}"#,
            "a".repeat(17)
        );
        assert_eq!(parse(&long), None);
        for op in ["key/press", "key/back", "key/type"] {
            assert!(op_ok(op), "{op}");
            assert_eq!(remote_cmd(op, "1"), None, "{op}");
            assert_eq!(
                super::super::remote::parse_action(op, b"esc"),
                Err(404),
                "{op}"
            );
        }
    }

    #[test]
    fn parses_apps_commands_strictly() {
        use super::super::apps::{AppsCmd as C, Macro};
        let k = "0123abcd";
        assert_eq!(apps_cmd("audio/output", k), Some(Ok(C::Output(k.into()))));
        assert_eq!(apps_cmd("mic/mute", "1"), Some(Ok(C::Mic(true))));
        assert_eq!(apps_cmd("app/launch", k), Some(Ok(C::Launch(k.into()))));
        assert_eq!(apps_cmd("app/add", k), Some(Ok(C::Add(k.into()))));
        assert_eq!(apps_cmd("app/remove", k), Some(Ok(C::Remove(k.into()))));
        assert_eq!(
            apps_cmd("app/move", "0123abcd:11"),
            Some(Ok(C::Move(k.into(), 11)))
        );
        assert_eq!(apps_cmd("app/catalog", ""), Some(Ok(C::Catalog)));
        assert_eq!(
            apps_cmd("mixer/volume", "4294967295:100"),
            Some(Ok(C::Volume(u32::MAX, 100)))
        );
        assert_eq!(apps_cmd("mixer/mute", "42:0"), Some(Ok(C::Mute(42, false))));
        assert_eq!(apps_cmd("macro/run", "snip"), Some(Ok(C::Run(Macro::Snip))));
        assert_eq!(apps_cmd("mixer/solo", "42"), Some(Ok(C::Solo(42))));
        assert_eq!(apps_cmd("mixer/unsolo", ""), Some(Ok(C::Unsolo)));
        assert_eq!(
            apps_cmd("win/focus", "1311242"),
            Some(Ok(C::Focus(1_311_242)))
        );
        assert_eq!(
            apps_cmd("macro/set", "5:display-off"),
            Some(Ok(C::SetMacro(5, Macro::DisplayOff)))
        );
        for (op, bad) in [
            ("audio/output", ""),
            ("audio/output", "0123ABCD"),
            ("audio/output", "0123abc"),
            ("audio/output", r"C:\x.exe"),
            ("mic/mute", "2"),
            ("app/launch", "notepad"),
            ("app/launch", "0123abcd "),
            ("app/add", "../../x"),
            ("app/move", "0123abcd"),
            ("app/move", "0123abcd:12"),
            ("app/move", "0123abcd:-1"),
            ("app/move", "0123abcd:1:2"),
            ("app/catalog", "x"),
            ("mixer/solo", ""),
            ("mixer/solo", "0"),
            ("mixer/solo", "42:1"),
            ("mixer/unsolo", "42"),
            ("win/focus", "0"),
            ("win/focus", "-5"),
            ("win/focus", "0x1A2B"),
            ("win/focus", "12345678901"),
            ("mixer/volume", "42"),
            ("mixer/volume", "42:101"),
            ("mixer/volume", "0:50"),
            ("mixer/volume", "4294967296:5"),
            ("mixer/volume", "-1:5"),
            ("mixer/mute", "42:true"),
            ("macro/run", "cmd.exe"),
            ("macro/run", "CUT"),
            ("macro/set", "6:cut"),
            ("macro/set", "0:bogus"),
            ("macro/set", "cut"),
        ] {
            assert_eq!(apps_cmd(op, bad), Some(Err(400)), "{op} {bad:?}");
        }
        assert_eq!(apps_cmd("app/run", k), None, "not an Apps command");
        // Not the shared parser's.
        for op in [
            "audio/output",
            "mic/mute",
            "app/launch",
            "app/add",
            "app/remove",
            "app/move",
            "app/catalog",
            "mixer/volume",
            "mixer/mute",
            "macro/run",
            "macro/set",
            "mixer/solo",
            "mixer/unsolo",
            "win/focus",
        ] {
            assert!(op_ok(op), "{op}");
            assert_eq!(
                super::super::remote::parse_action(op, b"1"),
                Err(404),
                "{op}"
            );
        }
        assert!(catalog("[]").starts_with("{\"t\":\"catalog\""));
    }

    #[test]
    fn transfer_commands_take_long_text_and_nothing_else_does() {
        let send = |text: &str| {
            serde_json::json!({ "t": "cmd", "id": 3, "op": "clip/send", "arg": text }).to_string()
        };
        // A Send longer than any other message is read; its text is checked by transfer_cmd.
        let big = "x".repeat(transfer::MAX_CLIP_BYTES);
        let m = send(&big);
        assert!(m.len() > MAX_MESSAGE);
        let Some(ClientMsg::Cmd { op, arg, .. }) = parse(&m) else {
            panic!("long clip/send refused");
        };
        assert_eq!(
            transfer_cmd(&op, &arg),
            Some(Ok(TransferCmd::ClipSend(big)))
        );
        let over = "x".repeat(transfer::MAX_CLIP_BYTES + 1);
        let Some(ClientMsg::Cmd { op, arg, .. }) = parse(&send(&over)) else {
            panic!("over-cap clip/send must reach transfer_cmd for its 413");
        };
        assert_eq!(transfer_cmd(&op, &arg), Some(Err(413)));
        // Past MAX_FRAME nothing is read.
        assert_eq!(parse(&send(&"\"".repeat(MAX_FRAME / 2))), None);
        // Any other long message, or a long argument for any other command, is refused.
        for bad in [
            serde_json::json!({ "t": "cmd", "id": 1, "op": "key/type", "arg": "x".repeat(17) }),
            serde_json::json!({ "t": "cmd", "id": 1, "op": "clip/pull", "arg": "x".repeat(2000) }),
            serde_json::json!({ "t": "cmd", "id": 1, "op": "mute", "arg": "x".repeat(2000) }),
        ] {
            assert_eq!(parse(&bad.to_string()), None, "{bad}");
        }
        let url = format!("https://example.com/{}", "a".repeat(1500));
        let m = serde_json::json!({ "t": "cmd", "id": 4, "op": "url/open", "arg": url });
        assert!(matches!(
            parse(&m.to_string()),
            Some(ClientMsg::Cmd { id: 4, .. })
        ));
        // A reminder's text rides on its argument; system_cmd caps it (413).
        let text = "é".repeat(super::super::system::MAX_REMINDER_CHARS);
        let m = serde_json::json!({ "t": "cmd", "id": 5, "op": "reminder/add", "arg": format!("1765800600000 {text}") });
        let Some(ClientMsg::Cmd { op, arg, .. }) = parse(&m.to_string()) else {
            panic!("a reminder with text refused");
        };
        assert!(matches!(
            super::super::system::system_cmd(&op, &arg, 1_765_800_000_000),
            Some(Ok(super::super::system::SystemCmd::Reminder { .. }))
        ));
    }

    #[test]
    fn parses_transfer_commands_strictly() {
        assert_eq!(
            transfer_cmd("clip/send", "a\nb"),
            Some(Ok(TransferCmd::ClipSend("a\r\nb".into())))
        );
        assert_eq!(transfer_cmd("clip/send", ""), Some(Err(400)));
        assert_eq!(transfer_cmd("clip/send", "a\0"), Some(Err(400)));
        assert_eq!(
            transfer_cmd("clip/pull", ""),
            Some(Ok(TransferCmd::ClipPull))
        );
        assert_eq!(transfer_cmd("clip/pull", "1"), Some(Err(400)));
        assert_eq!(
            transfer_cmd("url/open", "https://example.com/x"),
            Some(Ok(TransferCmd::OpenUrl("https://example.com/x".into())))
        );
        for bad in [
            "file:///C:/x",
            "javascript:alert(1)",
            "ms-settings:",
            "cmd",
            "",
        ] {
            assert_eq!(transfer_cmd("url/open", bad), Some(Err(400)), "{bad}");
        }
        assert_eq!(transfer_cmd("clip/other", ""), None);
        assert_eq!(transfer_cmd("volume", "1"), None);
        // A Pull's text is escaped like any JSON string.
        let a: serde_json::Value = serde_json::from_str(&ack_text(9, 200, "a\"b\n")).unwrap();
        assert_eq!((a["t"].as_str(), a["id"].as_u64()), (Some("ack"), Some(9)));
        assert_eq!(
            (a["code"].as_u64(), a["text"].as_str()),
            (Some(200), Some("a\"b\n"))
        );
    }
}
