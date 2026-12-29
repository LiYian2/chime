//! Optional Codex command hook. The writer never opens the Chime workspace,
//! returns an approval decision, or sends prompt or tool content to the app.
#![cfg(unix)]

use serde::{
    de::{value::MapAccessDeserializer, IntoDeserializer, MapAccess, Visitor},
    Deserialize, Deserializer,
};
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    fs,
    io::{self, Read},
    os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt},
    os::unix::net::UnixDatagram,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
    time::Duration,
};
use uuid::Uuid;

const SOCKET: &str = ".codex-hook.sock";
const SIZE: usize = 19;
const QUEUE_LIMIT: usize = 128;
const MAX_INPUT: u64 = 512 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[repr(u8)]
pub(crate) enum Phase {
    #[serde(rename = "UserPromptSubmit")]
    Prompt = 1,
    #[serde(rename = "PermissionRequest")]
    Permission = 2,
    #[serde(rename = "PreToolUse")]
    ToolStart = 3,
    #[serde(rename = "PostToolUse")]
    ToolDone = 4,
    Stop = 5,
    Interrupt = 6,
    #[serde(rename = "SessionEnd")]
    End = 7,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Event {
    pub id: u64,
    pub turn: Option<u64>,
    pub phase: Phase,
}

// Serde skips unknown fields directly from the reader. No intermediate
// JSON tree, transcript lookup or diagnostic containing the input.
#[derive(Deserialize)]
struct Hook {
    #[serde(deserialize_with = "event_name")]
    hook_event_name: Phase,
    session_id: String,
    turn_id: Option<String>,
}

// The hook protocol requires an object and a string event name. Serde's
// defaults would also accept positional arrays and externally tagged maps.
struct Envelope;
impl<'de> Visitor<'de> for Envelope {
    type Value = Hook;
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a Codex hook object")
    }
    fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<Hook, M::Error> {
        Hook::deserialize(MapAccessDeserializer::new(map))
    }
}

fn event_name<'de, D: Deserializer<'de>>(input: D) -> Result<Phase, D::Error> {
    Phase::deserialize(String::deserialize(input)?.into_deserializer())
}

fn digest(bytes: &[u8]) -> u64 {
    let mut prefix = [0; 8];
    prefix.copy_from_slice(&Sha256::digest(bytes)[..8]);
    u64::from_be_bytes(prefix)
}

fn read_event(input: impl Read) -> Option<Event> {
    let mut limited = input.take(MAX_INPUT + 1);
    let mut decoder = serde_json::Deserializer::from_reader(io::BufReader::new(&mut limited));
    let raw = decoder.deserialize_map(Envelope).ok()?;
    decoder.end().ok()?;
    if limited.limit() == 0 {
        return None;
    }
    let id = Uuid::parse_str(&raw.session_id).ok()?;
    let turn = raw
        .turn_id
        .filter(|t| !t.is_empty())
        .map(|t| match Uuid::parse_str(&t) {
            Ok(uuid) => digest(uuid.as_bytes()),
            Err(_) => digest(t.as_bytes()),
        });
    Some(Event {
        id: digest(id.as_bytes()),
        turn,
        phase: raw.hook_event_name,
    })
}

// Version, phase, turn-present flag, two big-endian IDs. No variable fields.
impl Event {
    fn encode(self) -> [u8; SIZE] {
        let mut packet = [0; SIZE];
        packet[0] = 1;
        packet[1] = self.phase as u8;
        packet[2] = u8::from(self.turn.is_some());
        packet[3..11].copy_from_slice(&self.id.to_be_bytes());
        packet[11..].copy_from_slice(&self.turn.unwrap_or(0).to_be_bytes());
        packet
    }

    fn decode(packet: &[u8]) -> Option<Self> {
        if packet.len() != SIZE || packet[0] != 1 {
            return None;
        }
        let phase = match packet[1] {
            1 => Phase::Prompt,
            2 => Phase::Permission,
            3 => Phase::ToolStart,
            4 => Phase::ToolDone,
            5 => Phase::Stop,
            6 => Phase::Interrupt,
            7 => Phase::End,
            _ => return None,
        };
        let id = u64::from_be_bytes(packet[3..11].try_into().ok()?);
        let raw = u64::from_be_bytes(packet[11..].try_into().ok()?);
        let turn = match packet[2] {
            0 if raw == 0 => None,
            1 => Some(raw),
            _ => return None,
        };
        Some(Self { id, turn, phase })
    }
}

fn private(info: &fs::Metadata) -> bool {
    info.uid() == rustix::process::geteuid().as_raw() && info.mode() & 0o077 == 0
}

fn address(dir: &Path) -> io::Result<PathBuf> {
    let info = dir.symlink_metadata()?;
    if !info.is_dir() || !private(&info) || dir.canonicalize()? != std::path::absolute(dir)? {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(dir.join(SOCKET))
}

fn private_socket(path: &Path) -> io::Result<fs::Metadata> {
    let info = path.symlink_metadata()?;
    if !info.file_type().is_socket() || info.nlink() != 1 || !private(&info) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(info)
}

fn send_from(dir: &Path, input: impl Read + Send + 'static) {
    let Ok(path) = address(dir) else { return };
    if private_socket(&path).is_err() {
        return;
    }
    let Ok(socket) = UnixDatagram::unbound() else {
        return;
    };
    if socket.set_nonblocking(true).is_err() || socket.connect(&path).is_err() {
        return;
    }
    // This process handles a single hook and exits. Do not hold Codex if
    // stdin stalls. Only this thread can write the packet, never a late reader.
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    if thread::Builder::new()
        .spawn(move || {
            let _ = tx.send(read_event(input));
        })
        .is_err()
    {
        return;
    }
    if let Ok(Some(event)) = rx.recv_timeout(Duration::from_millis(250)) {
        let _ = socket.send(&event.encode());
    }
}

pub(crate) fn forward(dir: &Path) {
    send_from(dir, io::stdin());
}

fn remove_if_same(path: &Path, original: &fs::Metadata) -> io::Result<()> {
    let current = path.symlink_metadata()?;
    if !current.file_type().is_socket()
        || current.dev() != original.dev()
        || current.ino() != original.ino()
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    fs::remove_file(path)
}

// Own only this socket, including on partial startup failures. A replacement
// after an unlink belongs to somebody else and must survive this listener.
struct Binding {
    path: PathBuf,
    node: fs::Metadata,
}

impl Binding {
    fn bind(dir: &Path) -> io::Result<(Self, UnixDatagram)> {
        let path = address(dir)?;
        match private_socket(&path) {
            Ok(old) => {
                let probe = UnixDatagram::unbound()?;
                probe.set_nonblocking(true)?;
                match probe.connect(&path) {
                    Ok(()) => return Err(io::ErrorKind::AddrInUse.into()),
                    Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => {
                        remove_if_same(&path, &old)?
                    }
                    Err(e) => return Err(e),
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        let socket = UnixDatagram::bind(&path)?;
        let node = path.symlink_metadata()?;
        if !node.file_type().is_socket()
            || node.nlink() != 1
            || node.uid() != rustix::process::geteuid().as_raw()
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let binding = Self { path, node };
        fs::set_permissions(&binding.path, fs::Permissions::from_mode(0o600))?;
        Ok((binding, socket))
    }
}

impl Drop for Binding {
    fn drop(&mut self) {
        let _ = remove_if_same(&self.path, &self.node);
    }
}

pub(crate) struct Listener {
    _binding: Binding,
    closing: Arc<AtomicBool>,
    stop: UnixDatagram,
    pending: Arc<Mutex<VecDeque<Event>>>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Listener {
    pub(crate) fn start(dir: &Path, wake: cpui::Waker) -> io::Result<Self> {
        let (binding, socket) = Binding::bind(dir)?;
        // The connected stop sender still addresses this socket after an
        // unlink. The timeout is only a backup if the OS rejects that wakeup.
        socket.set_read_timeout(Some(Duration::from_secs(60)))?;
        let stop = UnixDatagram::unbound()?;
        stop.set_nonblocking(true)?;
        stop.connect(&binding.path)?;
        let closing = Arc::new(AtomicBool::new(false));
        let pending = Arc::new(Mutex::new(VecDeque::new()));
        let done = closing.clone();
        let inbox = pending.clone();
        let worker = thread::Builder::new()
            .name("chime-codex-hooks".into())
            .spawn(move || {
                let mut packet = [0; SIZE + 1];
                while !done.load(Ordering::Acquire) {
                    let n = match socket.recv(&mut packet) {
                        Ok(n) => n,
                        Err(e)
                            if matches!(
                                e.kind(),
                                io::ErrorKind::Interrupted
                                    | io::ErrorKind::TimedOut
                                    | io::ErrorKind::WouldBlock
                            ) =>
                        {
                            continue
                        }
                        Err(_) => break,
                    };
                    let Some(event) = Event::decode(&packet[..n]) else {
                        continue;
                    };
                    let Ok(mut queue) = inbox.lock() else { break };
                    let first = queue.is_empty();
                    if queue.len() == QUEUE_LIMIT {
                        queue.pop_front();
                    }
                    queue.push_back(event);
                    drop(queue);
                    if first {
                        wake.wake();
                    }
                }
            })?;
        Ok(Self {
            _binding: binding,
            closing,
            stop,
            pending,
            worker: Some(worker),
        })
    }

    pub(crate) fn drain(&self) -> Vec<Event> {
        self.pending
            .lock()
            .map(|mut pending| pending.drain(..).collect())
            .unwrap_or_default()
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.closing.store(true, Ordering::Release);
        if self.stop.send(&[0]).is_err() {
            return;
        }
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs::{self, Permissions},
        os::unix::fs::PermissionsExt,
        os::unix::net::UnixDatagram,
        time::Duration,
    };

    fn profile() -> tempfile::TempDir {
        tempfile::Builder::new()
            .permissions(Permissions::from_mode(0o700))
            .tempdir_in(".")
            .unwrap()
    }

    // Relative for short sockaddr_un paths, even in nested worktrees.
    fn dir(root: &tempfile::TempDir) -> &Path {
        Path::new(root.path().file_name().unwrap())
    }

    #[test]
    fn only_phase_and_normalized_hashes_cross_the_socket() {
        let temp = profile();
        let home = dir(&temp);
        let path = home.join(".codex-hook.sock");
        let receiver = UnixDatagram::bind(&path).unwrap();
        fs::set_permissions(&path, Permissions::from_mode(0o600)).unwrap();
        receiver
            .set_read_timeout(Some(Duration::from_millis(250)))
            .unwrap();
        let input = br#"{
            "hook_event_name":"PermissionRequest",
            "session_id":"01234567-89ab-cdef-0123-456789abcdef",
            "turn_id":"DEADBEEF-DEAD-BEEF-DEAD-BEEFDEADBEEF",
            "prompt":"do not forward","cwd":"/private/work",
            "tool_input":{"cmd":"sensitive"},"tool_response":{"content":["private"]},
            "transcript_path":"/some/transcript.jsonl"
        }"#;
        send_from(home, input.as_slice());
        let mut buf = [0; 1024];
        let len = receiver.recv(&mut buf).unwrap();
        assert_eq!(
            &buf[..len],
            &[
                1, 2, 1, 0x22, 0x3e, 0x0a, 0x16, 0x0a, 0xf9, 0xda, 0x0a, 0xfd, 0x16, 0x79, 0xfa,
                0xb7, 0x95, 0x76, 0xa8
            ]
        );
        assert_eq!(fs::read_dir(home).unwrap().count(), 1);
    }

    fn listener(home: &Path) -> (Listener, std::sync::mpsc::Receiver<()>) {
        let (tx, rx) = std::sync::mpsc::channel();
        let wake = cpui::Waker::new(move || {
            let _ = tx.send(());
        });
        (Listener::start(home, wake).unwrap(), rx)
    }

    #[test]
    fn phases_unrelated_input_and_late_turns_are_distinguishable() {
        let temp = profile();
        let home = dir(&temp);
        let (app, rx) = listener(home);
        for (label, phase, turn, expected) in [
            ("UserPromptSubmit", Phase::Prompt, "", None),
            (
                "PermissionRequest",
                Phase::Permission,
                "turn-2",
                Some(0xff33c94032d9f014),
            ),
            (
                "PreToolUse",
                Phase::ToolStart,
                "DEADBEEFDEADBEEFDEADBEEFDEADBEEF",
                Some(0xfd1679fab79576a8),
            ),
            (
                "PostToolUse",
                Phase::ToolDone,
                "deadbeef-dead-beef-dead-beefdeadbeef",
                Some(0xfd1679fab79576a8),
            ),
            ("Stop", Phase::Stop, "回合-二", Some(0x71f01386a8ef6882)),
            (
                "Interrupt",
                Phase::Interrupt,
                "turn-2",
                Some(0xff33c94032d9f014),
            ),
            ("SessionEnd", Phase::End, "", None),
        ] {
            let mut hook = serde_json::json!({"hook_event_name":label,"session_id":"0123456789ABCDEF0123456789ABCDEF","tool_response":{"hook_event_name":"Stop"}});
            if !turn.is_empty() {
                hook["turn_id"] = turn.into();
            }
            send_from(home, std::io::Cursor::new(hook.to_string()));
            rx.recv_timeout(Duration::from_secs(2)).unwrap();
            assert_eq!(
                app.drain(),
                [Event {
                    id: 0x223e0a160af9da0a,
                    turn: expected,
                    phase
                }]
            );
            assert!(app.drain().is_empty());
        }
    }

    #[derive(Clone, Default)]
    struct Unread(Arc<AtomicBool>);
    impl Read for Unread {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            self.0.store(true, Ordering::SeqCst);
            Ok(0)
        }
    }

    #[test]
    fn missing_insecure_and_linked_destinations_are_inert() {
        use std::os::unix::fs::symlink;
        let root = profile();
        let private = dir(&root);
        let probe = Unread::default();
        let missing = private.join("nonexistent");
        send_from(&missing, probe.clone());
        assert!(!missing.exists());
        send_from(private, probe.clone());
        let addr = private.join(".codex-hook.sock");
        let another = private.join("target");
        let _endpoint = UnixDatagram::bind(&another).unwrap();
        fs::set_permissions(&another, Permissions::from_mode(0o600)).unwrap();
        symlink("target", &addr).unwrap();
        send_from(private, probe.clone());
        assert!(Listener::start(private, cpui::Waker::new(|| {})).is_err());
        assert!(addr.is_symlink());
        fs::remove_file(&addr).unwrap();
        fs::write(&addr, b"existing").unwrap();
        assert!(Listener::start(private, cpui::Waker::new(|| {})).is_err());
        assert_eq!(fs::read(&addr).unwrap(), b"existing");
        fs::remove_file(&addr).unwrap();
        fs::set_permissions(private, Permissions::from_mode(0o750)).unwrap();
        assert!(Listener::start(private, cpui::Waker::new(|| {})).is_err());
        assert!(!addr.exists());
        fs::set_permissions(private, Permissions::from_mode(0o700)).unwrap();
        let (app, _rx) = listener(private);
        let alias = private.join("link");
        symlink(".", &alias).unwrap();
        send_from(&alias, probe.clone());
        assert!(Listener::start(&alias, cpui::Waker::new(|| {})).is_err());
        fs::set_permissions(&addr, Permissions::from_mode(0o660)).unwrap();
        send_from(private, probe.clone());
        fs::set_permissions(&addr, Permissions::from_mode(0o600)).unwrap();
        fs::set_permissions(private, Permissions::from_mode(0o755)).unwrap();
        send_from(private, probe.clone());
        assert!(!probe.0.load(Ordering::SeqCst));
        assert!(app.drain().is_empty());
    }

    #[test]
    fn reclaims_a_private_stale_socket_but_never_a_live_or_replaced_one() {
        let root = profile();
        let home = dir(&root);
        let path = home.join(".codex-hook.sock");
        let abandoned = UnixDatagram::bind(&path).unwrap();
        fs::set_permissions(&path, Permissions::from_mode(0o600)).unwrap();
        drop(abandoned);
        let (first, _) = listener(home);
        assert_eq!(
            fs::symlink_metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(Listener::start(home, cpui::Waker::new(|| {})).is_err());
        let then = std::time::Instant::now();
        drop(first);
        assert!(then.elapsed() < Duration::from_secs(1));
        assert!(!path.exists());
        let (second, _) = listener(home);
        fs::remove_file(&path).unwrap();
        fs::write(&path, b"untouched").unwrap();
        drop(second);
        assert_eq!(fs::read(path).unwrap(), b"untouched");
    }

    #[test]
    fn malformed_inputs_or_oversized_prompt_do_not_generate_events() {
        let root = profile();
        let home = dir(&root);
        let (app, rx) = listener(home);
        let good =
            r#"{"session_id":"01234567-89ab-cdef-0123-456789abcdef","hook_event_name":"Stop"}"#;
        for bad in [
            "{".into(),
            "{}".into(),
            format!("{good}{good}"),
            good.replace("Stop", "Unknown"),
            r#"["Stop","01234567-89ab-cdef-0123-456789abcdef",null]"#.into(),
            good.replace(r#""Stop""#, r#"{"Stop":null}"#),
            good.replace("01234567-89ab-cdef-0123-456789abcdef", "not-a-session-id"),
            good.replace(
                r#""session_id""#,
                r#""hook_event_name":"Stop","session_id""#,
            ),
            good.replace(r#""session_id""#, r#""turn_id":42,"session_id""#),
            good.replace(
                r#""session_id""#,
                &format!(r#""prompt":"{}","session_id""#, "x".repeat(512 * 1024)),
            ),
        ] {
            send_from(home, io::Cursor::new(bad));
        }
        assert!(rx.recv_timeout(Duration::from_millis(100)).is_err());
        assert!(app.drain().is_empty());
        send_from(home, io::Cursor::new(good));
        rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(app.drain().len(), 1);
    }

    #[test]
    fn an_unfinished_hook_cannot_hold_up_the_caller_or_send_late() {
        struct Stalled(std::sync::mpsc::Receiver<()>);
        impl Read for Stalled {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                let _ = self.0.recv_timeout(Duration::from_secs(2));
                Ok(0)
            }
        }
        let root = profile();
        let home = dir(&root);
        let (app, rx) = listener(home);
        let (release, wait) = std::sync::mpsc::channel();
        let data =
            br#"{"session_id":"01234567-89ab-cdef-0123-456789abcdef","hook_event_name":"Stop"}"#;
        let start = std::time::Instant::now();
        send_from(home, data.as_slice().chain(Stalled(wait)));
        assert!(start.elapsed() < Duration::from_secs(1));
        let _ = release.send(());
        assert!(rx.recv_timeout(Duration::from_millis(100)).is_err());
        assert!(app.drain().is_empty());
    }

    #[test]
    fn corrupt_or_oversized_frames_do_not_disable_the_listener_and_bursts_are_bounded() {
        let root = profile();
        let home = dir(&root);
        let (app, rx) = listener(home);
        let client = UnixDatagram::unbound().unwrap();
        client
            .set_write_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        client.connect(home.join(".codex-hook.sock")).unwrap();
        for payload in [vec![], vec![0; 19], vec![1; 20], vec![1; 1024]] {
            client.send(&payload).unwrap();
        }
        for (i, byte) in [(0, 2), (1, 8), (2, 3), (2, 0)] {
            let mut malformed = [1; 19];
            malformed[i] = byte;
            client.send(&malformed).unwrap();
        }
        assert!(rx.recv_timeout(Duration::from_millis(80)).is_err());
        assert!(app.drain().is_empty());
        // A deliberately slow consumer should retain the most recent events
        // and only need a wakeup on the empty-to-nonempty transition.
        for id in 1u64..=250 {
            let mut bytes = [0; 19];
            bytes[0] = 1;
            bytes[1] = 7;
            bytes[3..11].copy_from_slice(&id.to_be_bytes());
            let end = std::time::Instant::now() + Duration::from_secs(2);
            while let Err(err) = client.send(&bytes) {
                // Darwin may report ENOBUFS instead of waiting for a busy
                // datagram socket. Pace this synthetic producer only.
                assert_eq!(
                    err.raw_os_error(),
                    Some(rustix::io::Errno::NOBUFS.raw_os_error())
                );
                assert!(std::time::Instant::now() < end);
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(rx.recv_timeout(Duration::from_millis(80)).is_err());
        let events = app.drain();
        assert_eq!(events.len(), 128);
        assert_eq!(events[0].id, 123);
        assert_eq!(events[127].id, 250);
        assert!(events
            .iter()
            .all(|e| e.turn.is_none() && e.phase == Phase::End));
    }
}
