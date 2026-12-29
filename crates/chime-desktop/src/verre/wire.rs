//! Verre protocol v1, loopback only. This transport has no generic RPC
//! entry point. The only WS requests are app.hello and threads.active.
use super::auth::{valid, Access, Session};
use chime_core::{VerreStatusSummary, VerreThreadSnapshot};
use serde::{
    de::{DeserializeOwned, IgnoredAny},
    Deserialize,
};
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, Shutdown, SocketAddr, TcpStream},
    sync::Mutex,
    time::{Duration, Instant},
};
use tungstenite::{client::client_with_config, protocol::WebSocketConfig, Message};

const TIMEOUT: Duration = Duration::from_secs(6);
const REFRESH: Duration = Duration::from_secs(45);
const COALESCE: Duration = Duration::from_secs(1);
const FRAME_LIMIT: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Fault {
    Offline,
    Denied,
    Incompatible,
    Stopped,
}

impl From<io::Error> for Fault {
    fn from(_: io::Error) -> Self {
        Self::Offline
    }
}

pub(super) enum Event {
    State(VerreStatusSummary),
    Completed,
    Resync,
}

#[derive(Default)]
struct Socket {
    stopped: bool,
    stream: Option<TcpStream>,
}

/// Closing the active socket interrupts a blocked read without polling.
#[derive(Default)]
pub(super) struct Link(Mutex<Socket>);
impl Link {
    pub fn stop(&self) {
        if let Ok(mut s) = self.0.lock() {
            s.stopped = true;
            if let Some(socket) = s.stream.take() {
                let _ = socket.shutdown(Shutdown::Both);
            }
        }
    }
}

#[derive(Deserialize)]
struct Health {
    ok: bool,
    version: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Login {
    session: String,
    remote_client: bool,
}

fn supported(version: &str) -> bool {
    matches!(version, "0.8.7" | "0.8.8" | "0.8.10")
}

// Axum's bounded, fixed-length JSON responses on the same connection as
// the WS upgrade. Never follow redirects or send credentials to a proxy.
fn response<T: DeserializeOwned>(stream: &mut TcpStream) -> Result<T, Fault> {
    let mut reader = BufReader::new(stream.take(8192));
    let mut line = String::new();
    reader.read_line(&mut line)?;
    match line.split_ascii_whitespace().nth(1) {
        Some("200") if line.starts_with("HTTP/1.1 ") => (),
        Some("401" | "403") => return Err(Fault::Denied),
        None => return Err(Fault::Offline),
        _ => return Err(Fault::Incompatible),
    }
    let mut length = None;
    loop {
        line.clear();
        reader.read_line(&mut line)?;
        if line == "\r\n" {
            break;
        }
        let (key, val) = line.split_once(':').ok_or(Fault::Incompatible)?;
        if key.eq_ignore_ascii_case("content-length") {
            if length.is_some() {
                return Err(Fault::Incompatible);
            }
            length = Some(
                val.trim()
                    .parse::<usize>()
                    .map_err(|_| Fault::Incompatible)?,
            );
        }
        if key.eq_ignore_ascii_case("transfer-encoding") {
            return Err(Fault::Incompatible);
        }
    }
    let mut bytes = vec![0; length.filter(|n| *n <= 1024).ok_or(Fault::Incompatible)?];
    reader.read_exact(&mut bytes)?;
    if !reader.buffer().is_empty() {
        return Err(Fault::Incompatible);
    }
    serde_json::from_slice(&bytes).map_err(|_| Fault::Incompatible)
}

fn authorize<'a>(stream: &mut TcpStream, access: &'a mut Access) -> Result<&'a Session, Fault> {
    let port = access.port();
    write!(
        stream,
        "GET /api/health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"
    )?;
    let probe: Health = response(stream)?;
    if !probe.ok || !supported(&probe.version) {
        return Err(Fault::Incompatible);
    }

    if let Access::Launch { token, .. } = access {
        let body = format!(r#"{{"token":"{token}"}}"#);
        write!(stream, "POST /api/auth/local HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len())?;
        // Don't repeatedly mint sessions if the POST outcome is uncertain.
        let grant: Login = response(stream).map_err(|_| Fault::Denied)?;
        if grant.remote_client || !valid(&grant.session) {
            return Err(Fault::Denied);
        }
        *access = Access::Local(Session {
            port,
            session: grant.session,
        });
    }
    match access {
        Access::Local(session) => Ok(session),
        _ => Err(Fault::Denied),
    }
}

#[derive(Deserialize)]
struct Envelope {
    id: Option<u64>,
    result: Option<Reply>,
    error: Option<IgnoredAny>,
    event: Option<String>,
    data: Option<EventData>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Reply {
    version: Option<String>,
    remote_client: Option<bool>,
    protocol_version: Option<u8>,
    threads: Option<Vec<VerreThreadSnapshot>>,
}

#[derive(Deserialize)]
struct EventData {
    thread: Option<VerreThreadSnapshot>,
}

pub(super) fn listen(
    access: &mut Access,
    link: &Link,
    emit: impl FnMut(Event, &Session),
) -> Result<(), Fault> {
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, access.port()));
    let stream = TcpStream::connect_timeout(&address, TIMEOUT)?;
    stream.set_write_timeout(Some(TIMEOUT))?;
    stream.set_read_timeout(Some(TIMEOUT))?;
    {
        let mut socket = link.0.lock().map_err(|_| Fault::Stopped)?;
        if socket.stopped {
            return Err(Fault::Stopped);
        }
        socket.stream = Some(stream.try_clone()?);
    }
    let result = receive(stream, access, emit);
    link.0.lock().map_err(|_| Fault::Stopped)?.stream = None;
    result
}

fn receive(
    mut stream: TcpStream,
    access: &mut Access,
    mut emit: impl FnMut(Event, &Session),
) -> Result<(), Fault> {
    let session = authorize(&mut stream, access)?;
    let url = format!("ws://127.0.0.1:{}/api/ws", session.port);
    let config = WebSocketConfig::default()
        .read_buffer_size(8192)
        .write_buffer_size(8192)
        .max_message_size(Some(FRAME_LIMIT))
        .max_frame_size(Some(FRAME_LIMIT));
    let (mut ws, _) = client_with_config(url, stream, Some(config)).map_err(|_| Fault::Offline)?;
    ws.send(Message::text(format!(
        r#"{{"id":1,"method":"app.hello","params":{{"clientName":"Chime","protocolVersion":1,"session":"{}"}}}}"#,
        session.session
    ))).map_err(|_| Fault::Offline)?;
    let mut request_id = 1_u64;
    let mut pending = true;
    let mut refresh_again = false;
    let mut discard = false;
    let mut deadline = Instant::now() + TIMEOUT;
    let mut sent = Instant::now();
    loop {
        let now = Instant::now();
        if now >= deadline {
            if pending {
                return Err(Fault::Offline);
            }
            request_id += 1;
            ws.send(Message::text(format!(
                r#"{{"id":{request_id},"method":"threads.active","params":{{}}}}"#
            )))
            .map_err(|_| Fault::Offline)?;
            sent = now;
            pending = true;
            refresh_again = false;
            discard = false;
            deadline = sent + TIMEOUT;
        }
        ws.get_ref()
            .set_read_timeout(Some(deadline.saturating_duration_since(now)))?;
        let text = match ws.read() {
            Ok(Message::Text(s)) => s,
            Ok(Message::Close(_)) => return Err(Fault::Offline),
            Ok(Message::Ping(_) | Message::Pong(_)) => continue,
            Err(tungstenite::Error::Io(e))
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                continue
            }
            Err(_) => return Err(Fault::Offline),
            _ => return Err(Fault::Incompatible),
        };
        // Unknown fields, including preview, title and paths, are skipped by
        // serde. Never construct a generic JSON value, log an error or a frame.
        let msg: Envelope = serde_json::from_str(&text).map_err(|_| Fault::Incompatible)?;
        if let Some(id) = msg.id {
            if !pending || id != request_id {
                return Err(Fault::Incompatible);
            }
            if msg.error.is_some() {
                return Err(if id == 1 {
                    Fault::Denied
                } else {
                    Fault::Incompatible
                });
            }
            let reply = msg.result.ok_or(Fault::Incompatible)?;
            pending = false;
            if id == 1 {
                if reply.remote_client != Some(false) {
                    return Err(Fault::Denied);
                }
                if reply.protocol_version != Some(1)
                    || !reply.version.as_deref().is_some_and(supported)
                {
                    return Err(Fault::Incompatible);
                }
                deadline = Instant::now();
            } else {
                let threads = reply.threads.ok_or(Fault::Incompatible)?;
                if !discard {
                    emit(Event::State(VerreStatusSummary::active(threads)), session);
                }
                deadline = if refresh_again {
                    sent + COALESCE
                } else {
                    Instant::now() + REFRESH
                };
            }
        } else if request_id > 1 {
            match msg.event.as_deref() {
                Some("thread.completed") => {
                    let thread = msg.data.and_then(|d| d.thread).ok_or(Fault::Incompatible)?;
                    if thread.visible_root() {
                        emit(Event::Completed, session);
                    }
                }
                Some("threads.upserted" | "threads.removed") => (),
                Some("app.resync") => {
                    discard = true;
                    emit(Event::Resync, session);
                }
                _ => continue,
            }
            if pending {
                refresh_again = true;
            } else {
                deadline = deadline.min(sent + COALESCE);
            }
        }
    }
}

#[cfg(test)]
mod tests;
