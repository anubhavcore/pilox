//! obs-websocket v5 messages (protocol.md): the few the REC/LIVE pill needs, parsed from and
//! written to JSON text frames. Pure; the client thread (`client.rs`) and the `--demo` fake
//! event stream feed the same parser.

use serde_json::{json, Value};

/// `Outputs` event subscription (`1 << 6`): RecordStateChanged and StreamStateChanged only.
pub const SUBSCRIBE_OUTPUTS: u64 = 1 << 6;
/// The only RPC version this client speaks.
pub const RPC_VERSION: u64 = 1;
/// WebSocket close code obs-websocket sends after a wrong password.
pub const CLOSE_AUTH_FAILED: u16 = 4009;
/// Largest text frame parsed; the pill's messages are a few hundred bytes.
pub const MAX_FRAME: usize = 64 * 1024;

pub const GET_RECORD_STATUS: &str = "GetRecordStatus";
pub const GET_STREAM_STATUS: &str = "GetStreamStatus";

/// `ObsOutputState` (protocol.md enums).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputState {
    Starting,
    Started,
    Stopping,
    Stopped,
    Reconnecting,
    Reconnected,
    Paused,
    Resumed,
    Unknown,
}

impl OutputState {
    fn parse(s: &str) -> Self {
        match s {
            "OBS_WEBSOCKET_OUTPUT_STARTING" => Self::Starting,
            "OBS_WEBSOCKET_OUTPUT_STARTED" => Self::Started,
            "OBS_WEBSOCKET_OUTPUT_STOPPING" => Self::Stopping,
            "OBS_WEBSOCKET_OUTPUT_STOPPED" => Self::Stopped,
            "OBS_WEBSOCKET_OUTPUT_RECONNECTING" => Self::Reconnecting,
            "OBS_WEBSOCKET_OUTPUT_RECONNECTED" => Self::Reconnected,
            "OBS_WEBSOCKET_OUTPUT_PAUSED" => Self::Paused,
            "OBS_WEBSOCKET_OUTPUT_RESUMED" => Self::Resumed,
            _ => Self::Unknown,
        }
    }
}

/// One output's news: from a state-change event, or from a status request's answer (which
/// carries the time it has been running).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutputUpdate {
    pub active: bool,
    pub state: OutputState,
    pub paused: Option<bool>,
    pub duration_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ObsMsg {
    /// OpCode 0; `auth` is (challenge, salt) when the server wants a password.
    Hello {
        auth: Option<(String, String)>,
    },
    /// OpCode 2.
    Identified,
    Record(OutputUpdate),
    Stream(OutputUpdate),
    /// Anything the pill does not use.
    Other,
}

fn output_from_status(d: &Value) -> Option<OutputUpdate> {
    let active = d.get("outputActive")?.as_bool()?;
    let paused = d.get("outputPaused").and_then(Value::as_bool);
    Some(OutputUpdate {
        active,
        state: match (active, paused) {
            (true, Some(true)) => OutputState::Paused,
            (true, _) => OutputState::Started,
            (false, _) => OutputState::Stopped,
        },
        paused,
        duration_ms: d.get("outputDuration").and_then(Value::as_u64),
    })
}

/// Parses one text frame. Malformed or unknown messages are `Other`, never an error.
pub fn parse(text: &str) -> ObsMsg {
    if text.len() > MAX_FRAME {
        return ObsMsg::Other;
    }
    let Ok(v) = serde_json::from_str::<Value>(text) else {
        return ObsMsg::Other;
    };
    let d = &v["d"];
    match v["op"].as_u64() {
        Some(0) => {
            let a = &d["authentication"];
            let auth = match (a["challenge"].as_str(), a["salt"].as_str()) {
                (Some(c), Some(s)) => Some((c.to_owned(), s.to_owned())),
                _ => None,
            };
            ObsMsg::Hello { auth }
        }
        Some(2) => ObsMsg::Identified,
        Some(5) => {
            let data = &d["eventData"];
            let update = || {
                Some(OutputUpdate {
                    active: data["outputActive"].as_bool()?,
                    state: OutputState::parse(data["outputState"].as_str()?),
                    paused: None,
                    duration_ms: None,
                })
            };
            match (d["eventType"].as_str(), update()) {
                (Some("RecordStateChanged"), Some(u)) => ObsMsg::Record(u),
                (Some("StreamStateChanged"), Some(u)) => ObsMsg::Stream(u),
                _ => ObsMsg::Other,
            }
        }
        Some(7) if d["requestStatus"]["result"].as_bool() == Some(true) => {
            match (
                d["requestType"].as_str(),
                output_from_status(&d["responseData"]),
            ) {
                (Some(GET_RECORD_STATUS), Some(u)) => ObsMsg::Record(u),
                (Some(GET_STREAM_STATUS), Some(u)) => ObsMsg::Stream(u),
                _ => ObsMsg::Other,
            }
        }
        _ => ObsMsg::Other,
    }
}

/// OpCode 1, subscribing to output events only.
pub fn identify(auth: Option<&str>) -> String {
    let mut d = json!({
        "rpcVersion": RPC_VERSION,
        "eventSubscriptions": SUBSCRIBE_OUTPUTS,
    });
    if let Some(a) = auth {
        d["authentication"] = Value::from(a);
    }
    json!({ "op": 1, "d": d }).to_string()
}

/// OpCode 6 without request data.
pub fn request(kind: &str, id: &str) -> String {
    json!({ "op": 6, "d": { "requestType": kind, "requestId": id } }).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hello_with_and_without_authentication() {
        // protocol.md's Hello example.
        let hello = r#"{"op":0,"d":{"obsStudioVersion":"30.2.2","obsWebSocketVersion":"5.5.2","rpcVersion":1,
            "authentication":{"challenge":"+IxH4CnCiqpX1rM9scsNynZzbOe4KhDeYcTNS3PDaeY=",
            "salt":"lM1GncleQOaCu9lT1yeUZhFYnqhsLLP1G5lAGo3ixaI="}}}"#;
        assert_eq!(
            parse(hello),
            ObsMsg::Hello {
                auth: Some((
                    "+IxH4CnCiqpX1rM9scsNynZzbOe4KhDeYcTNS3PDaeY=".into(),
                    "lM1GncleQOaCu9lT1yeUZhFYnqhsLLP1G5lAGo3ixaI=".into()
                ))
            }
        );
        assert_eq!(
            parse(r#"{"op":0,"d":{"rpcVersion":1}}"#),
            ObsMsg::Hello { auth: None }
        );
        assert_eq!(
            parse(r#"{"op":2,"d":{"negotiatedRpcVersion":1}}"#),
            ObsMsg::Identified
        );
    }

    #[test]
    fn output_events_and_status_answers() {
        let ev = r#"{"op":5,"d":{"eventType":"RecordStateChanged","eventIntent":64,
            "eventData":{"outputActive":true,"outputState":"OBS_WEBSOCKET_OUTPUT_STARTED","outputPath":null}}}"#;
        assert_eq!(
            parse(ev),
            ObsMsg::Record(OutputUpdate {
                active: true,
                state: OutputState::Started,
                paused: None,
                duration_ms: None
            })
        );
        let st = r#"{"op":5,"d":{"eventType":"StreamStateChanged","eventData":{"outputActive":false,"outputState":"OBS_WEBSOCKET_OUTPUT_STOPPED"}}}"#;
        assert!(
            matches!(parse(st), ObsMsg::Stream(u) if !u.active && u.state == OutputState::Stopped)
        );
        let rs = r#"{"op":7,"d":{"requestType":"GetRecordStatus","requestId":"r","requestStatus":{"result":true,"code":100},
            "responseData":{"outputActive":true,"outputPaused":true,"outputTimecode":"00:01:02.000","outputDuration":62000,"outputBytes":1}}}"#;
        assert_eq!(
            parse(rs),
            ObsMsg::Record(OutputUpdate {
                active: true,
                state: OutputState::Paused,
                paused: Some(true),
                duration_ms: Some(62000)
            })
        );
        let failed = r#"{"op":7,"d":{"requestType":"GetStreamStatus","requestId":"s","requestStatus":{"result":false,"code":501}}}"#;
        assert_eq!(parse(failed), ObsMsg::Other);
        for junk in [
            "",
            "{",
            "[]",
            r#"{"op":5,"d":{"eventType":"SceneChanged"}}"#,
            "\u{0}",
        ] {
            assert_eq!(parse(junk), ObsMsg::Other, "{junk:?}");
        }
        assert_eq!(parse(&" ".repeat(MAX_FRAME + 1)), ObsMsg::Other);
    }

    #[test]
    fn identify_and_requests_are_well_formed() {
        let v: Value = serde_json::from_str(&identify(Some("abc="))).unwrap();
        assert_eq!(v["op"], 1);
        assert_eq!(v["d"]["rpcVersion"], 1);
        assert_eq!(v["d"]["eventSubscriptions"], 64);
        assert_eq!(v["d"]["authentication"], "abc=");
        let v: Value = serde_json::from_str(&identify(None)).unwrap();
        assert!(v["d"].get("authentication").is_none());
        let r: Value = serde_json::from_str(&request(GET_RECORD_STATUS, "1")).unwrap();
        assert_eq!(r["op"], 6);
        assert_eq!(r["d"]["requestType"], "GetRecordStatus");
        assert_eq!(r["d"]["requestId"], "1");
    }
}
