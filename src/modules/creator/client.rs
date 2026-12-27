//! The obs-websocket client thread (ARCHITECTURE §9.9): a plain ws:// session over the socket
//! T2's probe connected to OBS on the loopback address. It exists only while OBS is reachable;
//! the owner shuts the socket down to end it. Every message is posted to T0 through the sink.

use std::io;
use std::net::{Shutdown, TcpStream};
use std::thread::JoinHandle;
use std::time::Duration;

use tungstenite::protocol::WebSocketConfig;
use tungstenite::{Message, WebSocket};

use super::auth::auth_string;
use super::obs::{self, ObsMsg};
use super::ObsSignal;

/// The upgrade, the Hello and the Identified answer must arrive within this.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
/// Largest message accepted (the pill's are a few hundred bytes).
const MAX_MESSAGE: usize = 256 * 1024;

pub struct ObsClient {
    /// A clone of the session socket: shutting it down ends the thread's blocking read.
    shutdown: TcpStream,
    thread: Option<JoinHandle<()>>,
}

impl ObsClient {
    pub fn start(
        stream: TcpStream,
        shutdown: TcpStream,
        port: u16,
        password: &str,
        sink: fn(ObsSignal),
    ) -> io::Result<Self> {
        let password = password.to_owned();
        let thread = std::thread::Builder::new()
            .name("pilox-obs".into())
            .stack_size(256 * 1024)
            .spawn(move || {
                let end = match session(stream, port, &password, sink) {
                    Err(End::Auth) => ObsSignal::AuthFailed,
                    _ => ObsSignal::Closed,
                };
                sink(end);
            })?;
        Ok(Self {
            shutdown,
            thread: Some(thread),
        })
    }
}

impl Drop for ObsClient {
    fn drop(&mut self) {
        let _ = self.shutdown.shutdown(Shutdown::Both);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

enum End {
    Auth,
    Other,
}

impl<T: tungstenite::handshake::HandshakeRole> From<tungstenite::HandshakeError<T>> for End {
    fn from(_: tungstenite::HandshakeError<T>) -> Self {
        End::Other
    }
}

impl From<tungstenite::Error> for End {
    fn from(_: tungstenite::Error) -> Self {
        End::Other
    }
}

/// The next text frame; a close with code 4009 is a wrong password.
fn read_text(ws: &mut WebSocket<TcpStream>) -> Result<String, End> {
    loop {
        match ws.read()? {
            Message::Text(t) => return Ok(t.as_str().to_owned()),
            Message::Close(Some(f)) if u16::from(f.code) == obs::CLOSE_AUTH_FAILED => {
                return Err(End::Auth)
            }
            Message::Close(_) => return Err(End::Other),
            // Pings are answered by the library on the next read.
            _ => {}
        }
    }
}

fn session(stream: TcpStream, port: u16, password: &str, sink: fn(ObsSignal)) -> Result<(), End> {
    let _ = stream.set_nodelay(true);
    stream
        .set_read_timeout(Some(HANDSHAKE_TIMEOUT))
        .map_err(|_| End::Other)?;
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE))
        .max_frame_size(Some(MAX_MESSAGE));
    let url = format!("ws://127.0.0.1:{port}");
    let (mut ws, _) = tungstenite::client::client_with_config(url.as_str(), stream, Some(config))?;
    let auth = match obs::parse(&read_text(&mut ws)?) {
        ObsMsg::Hello {
            auth: Some((challenge, salt)),
        } => Some(
            auth_string(password, &salt, &challenge, crate::platform::crypto::sha256)
                .ok_or(End::Other)?,
        ),
        ObsMsg::Hello { auth: None } => None,
        _ => return Err(End::Other),
    };
    ws.send(Message::text(obs::identify(auth.as_deref())))?;
    loop {
        if obs::parse(&read_text(&mut ws)?) == ObsMsg::Identified {
            break;
        }
    }
    sink(ObsSignal::Connected);
    // Outputs already running when the session starts: ask for their state and running time.
    ws.send(Message::text(obs::request(obs::GET_RECORD_STATUS, "rec")))?;
    ws.send(Message::text(obs::request(obs::GET_STREAM_STATUS, "live")))?;
    ws.get_ref()
        .set_read_timeout(None)
        .map_err(|_| End::Other)?;
    loop {
        if let m @ (ObsMsg::Record(_) | ObsMsg::Stream(_)) = obs::parse(&read_text(&mut ws)?) {
            sink(ObsSignal::Msg(m));
        }
    }
}
