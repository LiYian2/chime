#![cfg(unix)]
//! Local Codex app-server status notifications. A connection marks the start
//! of observation only. It says nothing about threads already in progress.
//! No thread reads, subscriptions or request responses are issued.

use serde::{de::IgnoredAny, Deserialize};
use sha2::{Digest, Sha256};
use std::{
    io,
    net::Shutdown,
    os::unix::{
        fs::{FileTypeExt, MetadataExt},
        net::UnixStream,
    },
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use tungstenite::{client::client_with_config, protocol::WebSocketConfig, Message};
use uuid::Uuid;

pub(crate) enum Event {
    Connected,
    Disconnected,
    Active {
        id: u64,
        approval: bool,
        input: bool,
    },
    Idle {
        id: u64,
    },
    Failed {
        id: u64,
    },
}

#[derive(Default)]
struct Queue {
    events: Vec<Event>,
    stream: Option<UnixStream>,
    stopped: bool,
}

pub(crate) struct Listener {
    queue: Arc<Mutex<Queue>>,
    worker: thread::JoinHandle<()>,
}

impl Listener {
    pub(crate) fn start(path: PathBuf, wake: cpui::Waker) -> io::Result<Self> {
        if !path.is_absolute()
            || path
                .components()
                .any(|v| matches!(v, std::path::Component::ParentDir))
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let queue = Arc::new(Mutex::new(Queue::default()));
        let pending = queue.clone();
        let worker = thread::Builder::new()
            .name("chime-status".into())
            .spawn(move || listen(&path, &pending, wake))?;
        Ok(Self { queue, worker })
    }

    pub(crate) fn drain(&self) -> Vec<Event> {
        std::mem::take(&mut self.queue.lock().unwrap().events)
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        // Wake both a pending handshake/read and a retry delay. Never join an
        // I/O thread from the UI.
        let mut queue = self.queue.lock().unwrap();
        queue.stopped = true;
        if let Some(stream) = queue.stream.take() {
            let _ = stream.shutdown(Shutdown::Both);
        }
        self.worker.thread().unpark();
    }
}

fn listen(path: &Path, queue: &Mutex<Queue>, wake: cpui::Waker) {
    let mut delay = Duration::from_secs(1);
    let mut offline = false;
    let report = |event| {
        let mut pending = queue.lock().unwrap();
        if pending.stopped {
            return Err(());
        }
        // Losing a status transition might leave an approval stuck forever.
        // On overflow explicitly mark the feed unknown and reconnect.
        if pending.events.len() >= 256 {
            if !matches!(event, Event::Disconnected) {
                return Err(());
            }
            pending.events.clear();
        }
        let notify = pending.events.is_empty();
        pending.events.push(event);
        drop(pending);
        if notify {
            wake.wake();
        }
        Ok(())
    };
    while !queue.lock().unwrap().stopped {
        let start = Instant::now();
        let _ = observe(path, queue, |event| {
            offline = false;
            report(event)
        });
        queue.lock().unwrap().stream = None;
        if !offline && report(Event::Disconnected).is_err() {
            break;
        }
        offline = true;
        if start.elapsed() >= Duration::from_secs(30) {
            delay = Duration::from_secs(1);
        }
        thread::park_timeout(delay);
        delay = (delay * 2).min(Duration::from_secs(60));
    }
}

#[derive(PartialEq, Eq)]
struct Node(u64, u64, i64, i64);

fn identity(info: &std::fs::Metadata) -> Node {
    Node(info.dev(), info.ino(), info.ctime(), info.ctime_nsec())
}

#[derive(PartialEq, Eq)]
struct Endpoint {
    address: PathBuf,
    parent: Node,
    socket: Node,
    rendezvous: Option<(Node, Node)>,
}

fn owned(path: &Path, uid: u32) -> Result<std::fs::Metadata, ()> {
    let info = path.symlink_metadata().map_err(|_| ())?;
    if info.uid() != uid {
        return Err(());
    }
    Ok(info)
}

fn endpoint(path: &Path, tmp: &Path) -> Result<Endpoint, ()> {
    use std::os::unix::ffi::OsStrExt;
    let uid = rustix::process::geteuid().as_raw();
    let parent = path.parent().ok_or(())?;
    let dir = owned(parent, uid)?;
    let root = parent.canonicalize().map_err(|_| ())?;
    if !dir.is_dir() || dir.mode() & 0o077 != 0 || root.as_os_str() != parent.as_os_str() {
        return Err(());
    }
    let node = owned(path, uid)?;
    if node.nlink() != 1 {
        return Err(());
    }
    if node.file_type().is_socket() {
        return Ok(Endpoint {
            address: path.to_owned(),
            parent: identity(&dir),
            socket: identity(&node),
            rendezvous: None,
        });
    }
    if !node.file_type().is_symlink() || dir.mode() & 0o7777 != 0o700 {
        return Err(());
    }
    // Codex publishes a rendezvous symlink for Unix transports. Derive its
    // address independently from the logical name before looking at a target.
    let logical = root.join(path.file_name().ok_or(())?);
    let digest = Sha256::digest(logical.as_os_str().as_bytes());
    let daemon = tmp
        .canonicalize()
        .map_err(|_| ())?
        .join(format!("codex-daemon-{uid}"));
    let address = daemon.join(format!("{digest:x}"));
    if path.read_link().map_err(|_| ())?.as_os_str() != address.as_os_str() {
        return Err(());
    }
    let protected = owned(&daemon, uid)?;
    if !protected.is_dir() || protected.mode() & 0o7777 != 0o700 {
        return Err(());
    }
    let socket = owned(&address, uid)?;
    if !socket.file_type().is_socket() || socket.mode() & 0o7777 != 0o600 || socket.nlink() != 1 {
        return Err(());
    }
    Ok(Endpoint {
        address,
        parent: identity(&protected),
        socket: identity(&socket),
        rendezvous: Some((identity(&dir), identity(&node))),
    })
}

fn connect_verified(
    path: &Path,
    tmp: &Path,
    open: impl FnOnce(&Path) -> io::Result<UnixStream>,
) -> Result<UnixStream, ()> {
    // The rendezvous, directories and endpoint must still be the same after
    // connect, before we put a single byte on the stream.
    let expected = endpoint(path, tmp)?;
    let stream = open(&expected.address).map_err(|_| ())?;
    if endpoint(path, tmp)? != expected {
        return Err(());
    }
    Ok(stream)
}

fn observe(
    path: &Path,
    queue: &Mutex<Queue>,
    mut report: impl FnMut(Event) -> Result<(), ()>,
) -> Result<(), ()> {
    let stream = connect_verified(path, Path::new("/tmp"), |address| {
        UnixStream::connect(address)
    })?;
    {
        let mut pending = queue.lock().unwrap();
        if pending.stopped {
            return Err(());
        }
        pending.stream = Some(stream.try_clone().map_err(|_| ())?);
    }
    const TIMEOUT: Duration = Duration::from_secs(4);
    stream.set_read_timeout(Some(TIMEOUT)).map_err(|_| ())?;
    stream.set_write_timeout(Some(TIMEOUT)).map_err(|_| ())?;
    let config = WebSocketConfig::default()
        .read_buffer_size(8192)
        .write_buffer_size(8192)
        .max_message_size(Some(256 * 1024))
        .max_frame_size(Some(256 * 1024));
    // The URL supplies just the HTTP upgrade headers. All traffic uses the
    // verified Unix stream and no address is resolved.
    let (mut ws, _) =
        client_with_config("ws://localhost/", stream, Some(config)).map_err(|_| ())?;
    let hello = serde_json::json!({
        "id":1,"method":"initialize","params":{
            "clientInfo":{"name":"chime_status","title":"Chime","version":env!("CARGO_PKG_VERSION")},
            "capabilities":{
                "experimentalApi":false,"requestAttestation":false,
                "optOutNotificationMethods":[
                    "thread/started","thread/name/updated","turn/started","turn/completed",
                    "turn/diff/updated","turn/plan/updated","item/started","item/completed",
                    "item/agentMessage/delta","item/commandExecution/outputDelta",
                    "item/reasoning/textDelta","item/reasoning/summaryTextDelta"
                ]
            }
        }
    });
    ws.send(Message::text(hello.to_string())).map_err(|_| ())?;
    #[derive(Deserialize)]
    struct Hello {
        id: u64,
        result: Option<ServerInfo>,
        error: Option<IgnoredAny>,
    }
    #[derive(Deserialize)]
    struct ServerInfo {
        #[serde(rename = "userAgent")]
        _agent: IgnoredAny,
    }
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let remaining = deadline.checked_duration_since(Instant::now()).ok_or(())?;
        ws.get_ref()
            .set_read_timeout(Some(remaining))
            .map_err(|_| ())?;
        let Message::Text(reply) = ws.read().map_err(|_| ())? else {
            continue;
        };
        if let Ok(Hello {
            id: 1,
            result,
            error,
        }) = serde_json::from_str(&reply)
        {
            if result.is_none() || error.is_some() {
                return Err(());
            }
            break;
        }
    }
    ws.send(Message::text(r#"{"method":"initialized"}"#))
        .map_err(|_| ())?;
    ws.get_ref().set_read_timeout(None).map_err(|_| ())?;
    report(Event::Connected)?;
    while let Ok(frame) = ws.read() {
        if let Message::Text(body) = frame {
            if let Some(event) = changed(&body) {
                report(event)?;
            }
        }
    }
    Ok(())
}

#[derive(Deserialize)]
struct Notification<'a> {
    id: Option<IgnoredAny>,
    method: &'a str,
    #[serde(borrow)]
    params: Change<'a>,
}

#[derive(Deserialize)]
struct Change<'a> {
    #[serde(rename = "threadId")]
    thread_id: &'a str,
    #[serde(borrow)]
    status: Status<'a>,
}

#[derive(Deserialize)]
struct Status<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    #[serde(rename = "activeFlags", borrow)]
    flags: Option<Vec<&'a str>>,
}

// Decode only the declared status fields. Even errors must not retain or
// print the frame, a path, the raw thread ID or any request content.
fn changed(frame: &str) -> Option<Event> {
    let message: Notification<'_> = serde_json::from_str(frame).ok()?;
    if message.id.is_some() || message.method != "thread/status/changed" {
        return None;
    }
    let Change { thread_id, status } = message.params;
    let uuid = Uuid::parse_str(thread_id).ok()?;
    let id = u64::from_be_bytes(Sha256::digest(uuid.as_bytes())[..8].try_into().ok()?);
    match status.kind {
        "active" => {
            let flags = status.flags?;
            let approval = flags.contains(&"waitingOnApproval");
            let input = flags.contains(&"waitingOnUserInput");
            // An unknown wait must not appear to clear a pending approval.
            if !flags.is_empty() && !approval && !input {
                return None;
            }
            Some(Event::Active {
                id,
                approval,
                input,
            })
        }
        // A turn can leave the active state by interruption or failure too.
        "idle" | "notLoaded" => Some(Event::Idle { id }),
        "systemError" => Some(Event::Failed { id }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    use std::{
        os::unix::{
            fs::PermissionsExt,
            net::{UnixListener, UnixStream},
        },
        sync::mpsc,
        thread,
        time::{Duration, Instant},
    };
    use tungstenite::{accept, Message, WebSocket};

    const ID: &str = "00112233-4455-6677-8899-AABBCCDDEEFF";
    const KEY: u64 = 0xa8faed6abbf35c12;
    const LIMIT: Duration = Duration::from_secs(5);

    struct Peer {
        _dir: tempfile::TempDir,
        server: UnixListener,
        listener: Listener,
        woke: mpsc::Receiver<()>,
    }

    impl Peer {
        fn new() -> Self {
            let dir = tempfile::Builder::new()
                .prefix("")
                .permissions(std::fs::Permissions::from_mode(0o700))
                .tempdir()
                .unwrap();
            let path = dir.path().canonicalize().unwrap().join("s");
            let server = UnixListener::bind(&path).unwrap();
            server.set_nonblocking(true).unwrap();
            let (tx, woke) = mpsc::sync_channel(1);
            let wake = cpui::Waker::new(move || {
                let _ = tx.try_send(());
            });
            let listener = Listener::start(path, wake).unwrap();
            Self {
                _dir: dir,
                server,
                listener,
                woke,
            }
        }

        fn begin(&self) -> WebSocket<UnixStream> {
            let until = Instant::now() + LIMIT;
            let stream = loop {
                match self.server.accept() {
                    Ok((stream, _)) => break stream,
                    Err(e)
                        if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < until =>
                    {
                        thread::sleep(Duration::from_millis(5))
                    }
                    _ => panic!("no listener connected"),
                }
            };
            stream.set_nonblocking(false).unwrap();
            stream.set_read_timeout(Some(LIMIT)).unwrap();
            stream.set_write_timeout(Some(LIMIT)).unwrap();
            let mut ws = accept(stream).unwrap();
            let req: Value = serde_json::from_str(ws.read().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(req["method"], "initialize");
            assert_eq!(req["params"]["capabilities"]["experimentalApi"], false);
            assert_eq!(req["id"], 1);
            ws
        }

        fn accept(&self) -> WebSocket<UnixStream> {
            let mut ws = self.begin();
            ws.send(Message::text(
                json!({"id":1,"result":{"userAgent":"synthetic/0.180.0"}}).to_string(),
            ))
            .unwrap();
            let msg: Value = serde_json::from_str(ws.read().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(msg, json!({"method":"initialized"}));
            ws
        }

        fn read(&self, n: usize) -> Vec<Event> {
            let mut out = Vec::new();
            let deadline = Instant::now() + LIMIT;
            while out.len() < n {
                self.woke
                    .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    .unwrap();
                out.extend(self.listener.drain());
            }
            out
        }
    }

    fn send(ws: &mut WebSocket<UnixStream>, status: Value) {
        ws.send(Message::text(
            json!({"method":"thread/status/changed","params":{"threadId":ID, "status":status}})
                .to_string(),
        ))
        .unwrap();
    }

    #[test]
    fn tracks_valid_status_only_and_never_assumes_idle_is_success() {
        let peer = Peer::new();
        let mut ws = peer.accept();
        ws.send(Message::text("not a notification")).unwrap();
        ws.send(Message::text(
            json!({"method":"thread/status/changed",
            "params":{"threadId":"not-a-uuid","status":{"type":"idle"}}})
            .to_string(),
        ))
        .unwrap();
        ws.send(Message::text(
            json!({"method":"thread/started",
            "params":{"threadId":ID,"status":{"type":"systemError"},"preview":"ignored"}})
            .to_string(),
        ))
        .unwrap();
        send(&mut ws, json!({"type":"futureStatus"}));
        send(&mut ws, json!({"type":"active"}));
        send(
            &mut ws,
            json!({"type":"active","activeFlags":["waitingOnUnknown"]}),
        );
        send(&mut ws, json!({"type":"active","activeFlags":[]}));
        send(
            &mut ws,
            json!({"type":"active","activeFlags":["waitingOnApproval"]}),
        );
        send(
            &mut ws,
            json!({"type":"active","activeFlags":["waitingOnUserInput"]}),
        );
        send(&mut ws, json!({"type":"systemError"}));
        send(&mut ws, json!({"type":"idle"}));
        send(&mut ws, json!({"type":"notLoaded"}));
        ws.send(Message::Ping(vec![2].into())).unwrap();
        assert!(matches!(ws.read().unwrap(), Message::Pong(_)));
        assert!(matches!(
            &peer.listener.drain()[..],
            [
                Event::Connected,
                Event::Active {
                    id: KEY,
                    approval: false,
                    input: false
                },
                Event::Active {
                    id: KEY,
                    approval: true,
                    input: false
                },
                Event::Active {
                    id: KEY,
                    approval: false,
                    input: true
                },
                Event::Failed { id: KEY },
                Event::Idle { id: KEY },
                Event::Idle { id: KEY },
            ]
        ));
    }

    #[test]
    fn reconnects_after_disconnect_and_cancels_an_idle_read_on_drop() {
        let peer = Peer::new();
        let first = peer.accept();
        assert!(matches!(&peer.read(1)[..], [Event::Connected]));
        drop(first);
        assert!(matches!(&peer.read(1)[..], [Event::Disconnected]));
        let mut next = peer.accept();
        send(&mut next, json!({"type":"active","activeFlags":[]}));
        assert!(matches!(
            &peer.read(2)[..],
            [Event::Connected, Event::Active { id: KEY, .. }]
        ));
        next.get_ref()
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        drop(peer.listener);
        use std::io::Read;
        assert_eq!(next.get_mut().read(&mut [0]).unwrap(), 0);
    }

    // Use short relative names for the actual UDS operations in tests. The
    // absolute private checkout plus a 64-character basename can exceed SUN_LEN.
    struct Rendezvous {
        _dir: tempfile::TempDir,
        root: PathBuf,
        entry: PathBuf,
        target: PathBuf,
        server: UnixListener,
    }

    impl Rendezvous {
        fn new() -> Self {
            use std::{
                fs,
                os::unix::{ffi::OsStrExt, fs::symlink},
            };
            let dir = tempfile::Builder::new()
                .prefix("")
                .permissions(fs::Permissions::from_mode(0o700))
                .tempdir_in(".")
                .unwrap();
            let root = dir.path().canonicalize().unwrap();
            let logical = root.join("client");
            let daemon = root.join(format!(
                "codex-daemon-{}",
                rustix::process::geteuid().as_raw()
            ));
            for folder in [&logical, &daemon] {
                fs::create_dir(folder).unwrap();
                fs::set_permissions(folder, fs::Permissions::from_mode(0o700)).unwrap();
            }
            let entry = logical.join("daemon.sock");
            let digest = Sha256::digest(entry.as_os_str().as_bytes())
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>();
            let target = daemon.join(digest);
            let server = UnixListener::bind(Self::short(&target)).unwrap();
            fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();
            symlink(&target, &entry).unwrap();
            Self {
                _dir: dir,
                root,
                entry,
                target,
                server,
            }
        }

        fn short(path: &Path) -> &Path {
            path.strip_prefix(std::env::current_dir().unwrap()).unwrap()
        }

        fn reject(&self, path: &Path) {
            let result = connect_verified(path, &self.root, |_| panic!("unexpected connection"));
            assert!(result.is_err());
        }
    }

    #[test]
    fn official_rendezvous_uses_only_the_verified_physical_address() {
        let fixture = Rendezvous::new();
        let _client = connect_verified(&fixture.entry, &fixture.root, |address| {
            assert!(address.as_os_str() == fixture.target.as_os_str());
            UnixStream::connect(Rendezvous::short(address))
        })
        .unwrap();
        fixture.server.set_nonblocking(true).unwrap();
        assert!(fixture.server.accept().is_ok());
    }

    #[test]
    fn rendezvous_rejects_other_names_relative_links_and_noncanonical_targets() {
        use std::{fs, os::unix::fs::symlink};
        let t = Rendezvous::new();
        let other = t.entry.with_file_name("other.sock");
        symlink(&t.target, &other).unwrap();
        t.reject(&other);
        let daemon = t.target.parent().unwrap();
        for wrong in [
            t.target.strip_prefix(&t.root).unwrap().to_owned(),
            daemon.join(".").join(t.target.file_name().unwrap()),
            t.entry
                .parent()
                .unwrap()
                .join("..")
                .join(t.target.strip_prefix(&t.root).unwrap()),
        ] {
            fs::remove_file(&t.entry).unwrap();
            symlink(wrong, &t.entry).unwrap();
            t.reject(&t.entry);
        }
    }

    #[test]
    fn rendezvous_requires_private_directories_a_private_socket_and_no_extra_links() {
        use std::{fs, os::unix::fs::symlink};
        let t = Rendezvous::new();
        let daemon = t.target.parent().unwrap();
        for (path, mode) in [
            (t.entry.parent().unwrap(), 0o700),
            (daemon, 0o700),
            (&t.target, 0o600),
        ] {
            fs::set_permissions(path, fs::Permissions::from_mode(mode | 0o040)).unwrap();
            t.reject(&t.entry);
            fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
        }
        for node in [&*t.target, daemon, t.entry.parent().unwrap()] {
            let old = node.with_file_name("displaced");
            fs::rename(node, &old).unwrap();
            symlink(&old, node).unwrap();
            t.reject(&t.entry);
            fs::remove_file(node).unwrap();
            fs::rename(old, node).unwrap();
        }
    }

    #[test]
    fn replacing_either_end_of_the_rendezvous_aborts_before_the_handshake() {
        use std::{fs, io::Read, os::unix::fs::symlink};
        for replace_target in [true, false] {
            let t = Rendezvous::new();
            let mut replacement = None;
            let mut swapped = false;
            let result = connect_verified(&t.entry, &t.root, |address| {
                let stream = UnixStream::connect(Rendezvous::short(address))?;
                let node = if replace_target { &t.target } else { &t.entry };
                fs::rename(node, node.with_file_name("previous"))?;
                if replace_target {
                    replacement = Some(UnixListener::bind(Rendezvous::short(node))?);
                    fs::set_permissions(node, fs::Permissions::from_mode(0o600))?;
                } else {
                    symlink(&t.target, node)?;
                }
                swapped = true;
                Ok(stream)
            });
            assert!(swapped && result.is_err());
            t.server.set_nonblocking(true).unwrap();
            let (mut remote, _) = t.server.accept().unwrap();
            remote.set_nonblocking(true).unwrap();
            assert_eq!(remote.read(&mut [0]).unwrap(), 0);
        }
    }

    #[test]
    fn refuses_symbolic_links_and_shared_directories() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::Builder::new()
            .prefix("")
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let root = dir.path().canonicalize().unwrap();
        let real = root.join("u");
        let link = root.join("s");
        let server = UnixListener::bind(&real).unwrap();
        server.set_nonblocking(true).unwrap();
        symlink(&real, &link).unwrap();
        for path in [link, real] {
            let (tx, rx) = mpsc::sync_channel(1);
            let listener = Listener::start(
                path,
                cpui::Waker::new(move || {
                    let _ = tx.try_send(());
                }),
            )
            .unwrap();
            rx.recv_timeout(LIMIT).unwrap();
            assert!(matches!(&listener.drain()[..], [Event::Disconnected]));
            assert!(
                matches!(server.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock)
            );
            drop(listener);
            std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o750)).unwrap();
        }
    }

    #[test]
    fn ignores_early_frames_and_never_signals_connected_on_initialize_error() {
        let peer = Peer::new();
        let mut first = peer.begin();
        first
            .send(Message::text(
                json!({"id":1,"error":{"code":-32601,"message":"test"}}).to_string(),
            ))
            .unwrap();
        assert!(matches!(&peer.read(1)[..], [Event::Disconnected]));
        let mut ws = peer.begin();
        ws.send(Message::Ping(vec![3].into())).unwrap();
        send(&mut ws, json!({"type":"systemError"}));
        ws.send(Message::text(
            json!({"id":1,"result":{"userAgent":"synthetic/0.180.0"}}).to_string(),
        ))
        .unwrap();
        assert!(matches!(ws.read().unwrap(), Message::Pong(_)));
        let reply = ws.read().unwrap();
        let msg: Value = serde_json::from_str(reply.to_text().unwrap()).unwrap();
        assert_eq!(msg, json!({"method":"initialized"}));
        assert!(matches!(&peer.read(1)[..], [Event::Connected]));
    }

    #[test]
    fn overflow_clears_stale_statuses_and_does_not_block_the_feed() {
        let peer = Peer::new();
        let mut first = peer.accept();
        let frame = json!({
            "method":"thread/status/changed",
            "params":{"threadId":ID,"status":{"type":"active","activeFlags":["waitingOnApproval"]}}
        })
        .to_string();
        for _ in 0..512 {
            if first.send(Message::text(frame.as_str())).is_err() {
                break;
            }
        }
        let _next = peer.accept();
        assert!(matches!(
            &peer.read(2)[..],
            [Event::Disconnected, Event::Connected]
        ));
    }

    #[test]
    fn reports_both_waiting_flags_without_requesting_or_answering_anything() {
        let peer = Peer::new();
        let mut ws = peer.accept();
        assert!(matches!(&peer.read(1)[..], [Event::Connected]));
        ws.send(Message::text(
            json!({"id":29,"method":"item/commandExecution/requestApproval",
            "params":{"threadId":ID,"command":"private-placeholder"}})
            .to_string(),
        ))
        .unwrap();
        send(
            &mut ws,
            json!({"type":"active","activeFlags":["waitingOnApproval","waitingOnUserInput"]}),
        );
        assert!(matches!(
            &peer.read(1)[..],
            [Event::Active {
                id: KEY,
                approval: true,
                input: true
            }]
        ));
        // The next reply must be a protocol pong, never a thread read or decision.
        ws.send(Message::Ping(vec![1].into())).unwrap();
        assert!(matches!(ws.read().unwrap(), Message::Pong(_)));
    }
}
