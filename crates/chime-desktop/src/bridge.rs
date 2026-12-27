//! Ubuntu keeps a private exchange journal. Only the desktop app writes its
//! workspace. The SSH helper never opens that workspace or a listening socket.
use crate::{
    replica::{valid_device, validate_room, Batch, Heads, Journal, SyncConfig},
    ssh_link::{self, Link},
    workspace::{home, Desk},
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions, TryLockError},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::SystemTime,
};

const PROTOCOL: u32 = 2;
const MISMATCH: &str = "同步组已绑定另一台设备，请检查设备标识或换一个新的同步组";
const INVALID: &str = "同步文件无效或版本不一致，原文件已保留";
const FILE_ERROR: &str = "无法访问同步目录，请检查路径、权限和可用空间";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    version: u32,
    room: String,
    device: String,
    heads: Heads,
    batch: Batch,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    version: u32,
    other: Option<String>,
    online: bool,
    confirmed: bool,
    heads: Heads,
    batch: Batch,
}
#[derive(Clone, Debug, Default)]
pub struct Report {
    pub sent: usize,
    pub received: usize,
    pub peer: Option<String>,
    pub online: bool,
    pub confirmed: bool,
}
impl Report {
    pub fn description(&self) -> &'static str {
        match (self.peer.is_some(), self.online, self.confirmed) {
            (false, ..) => "正在等另一台设备加入",
            (true, true, true) => "对端在线，双方已同步",
            (true, true, false) => "对端在线，等待对端读入",
            (true, false, true) => "对端离线，上次已同步",
            (true, false, false) => "变更已存入中转，等待对端读入",
        }
    }
}
/// Ask for cursors first. An idle session sends only a few hundred bytes.
/// On a write, send only missing revisions and get a fresh, locked response
/// in case the other computer made another edit during the round-trip.
fn exchange(
    room: &str,
    device: &str,
    log: &Journal,
    mut call: impl FnMut(Request) -> Result<Reply, String>,
) -> Result<(Batch, Report), String> {
    let ask = |batch| Request {
        version: PROTOCOL,
        room: room.into(),
        device: device.into(),
        heads: log.heads(),
        batch,
    };
    let mut r = call(ask(vec![]))?;
    if r.version != PROTOCOL || r.other.as_deref() == Some(device) {
        return Err(INVALID.into());
    }
    let changes = log.since(&r.heads)?;
    let sent = changes.len();
    if sent > 0 {
        r = call(ask(changes))?;
        if r.version != PROTOCOL || !log.since(&r.heads)?.is_empty() {
            return Err(INVALID.into());
        }
    }
    let merged = if r.batch.is_empty() {
        log.heads()
    } else {
        log.joined(&r.batch)?.heads()
    };
    if merged != r.heads {
        return Err(INVALID.into());
    }
    Ok((
        r.batch,
        Report {
            sent,
            received: 0,
            peer: r.other,
            online: r.online,
            confirmed: r.confirmed,
        },
    ))
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Member {
    id: String,
    seen: Heads,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct State {
    version: u32,
    host: Member,
    guest: Option<Member>,
    log: Journal,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Host,
    Guest,
}
impl Role {
    fn filename(self) -> &'static str {
        if self == Self::Host {
            "host.lock"
        } else {
            "guest.lock"
        }
    }
    fn other(self) -> Self {
        if self == Self::Host {
            Self::Guest
        } else {
            Self::Host
        }
    }
}
fn root() -> Result<PathBuf, String> {
    // SSH login shells and GUI sessions need not share XDG_DATA_HOME.
    home()
        .map(|h| h.join(".local/share/chime/links"))
        .ok_or_else(|| FILE_ERROR.into())
}
fn file_for_lock(path: &Path) -> Result<File, String> {
    OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)
        .map_err(|_| FILE_ERROR.into())
}
fn claim(file: &File) -> Result<bool, String> {
    match file.try_lock() {
        Ok(()) => Ok(true),
        Err(TryLockError::WouldBlock) => Ok(false),
        Err(_) => Err(FILE_ERROR.into()),
    }
}
#[derive(PartialEq, Eq)]
struct FileRevision {
    len: u64,
    mtime: SystemTime,
    #[cfg(unix)]
    inode: u64,
}
fn revision(path: &Path) -> Result<Option<FileRevision>, String> {
    let m = match path.symlink_metadata() {
        Ok(m) if m.is_file() => m,
        Ok(_) => return Err(INVALID.into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(FILE_ERROR.into()),
    };
    Ok(Some(FileRevision {
        len: m.len(),
        mtime: m.modified().map_err(|_| FILE_ERROR)?,
        #[cfg(unix)]
        inode: std::os::unix::fs::MetadataExt::ino(&m),
    }))
}

struct Connection {
    name: String,
    id: String,
    _live: File,
    cached: Option<(FileRevision, State)>,
}
struct Room {
    root: PathBuf,
    role: Role,
    connection: Option<Connection>,
}
impl Room {
    fn new(root: PathBuf, role: Role) -> Self {
        Self {
            root,
            role,
            connection: None,
        }
    }
    fn respond(&mut self, req: Request) -> Result<Reply, String> {
        if req.version != PROTOCOL || !valid_device(&req.device) {
            return Err(INVALID.into());
        }
        validate_room(&req.room)?;
        let dir = self.root.join(&req.room);
        if self.role == Role::Host {
            let mut dirs = fs::DirBuilder::new();
            dirs.recursive(true);
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(&mut dirs, 0o700);
            dirs.create(&dir).map_err(|_| FILE_ERROR)?;
        } else if !dir.join("relay.json").is_file() {
            return Err("请先在 Ubuntu 启用相同的同步组".into());
        }
        if self.connection.is_none() {
            let live = file_for_lock(&dir.join(self.role.filename()))?;
            if !claim(&live)? {
                return Err("同步组正在使用中，请稍后重试".into());
            }
            self.connection = Some(Connection {
                name: req.room.clone(),
                id: req.device.clone(),
                _live: live,
                cached: None,
            });
        }
        let connection = self.connection.as_mut().unwrap();
        if connection.name != req.room || connection.id != req.device {
            return Err(MISMATCH.into());
        }
        let lock = file_for_lock(&dir.join("write.lock"))?;
        lock.lock().map_err(|_| FILE_ERROR)?;
        let path = dir.join("relay.json");
        let rev = revision(&path)?;
        let cached = connection
            .cached
            .take()
            .filter(|(version, _)| Some(version) == rev.as_ref());
        let mut dirty = false;
        let mut state = if let Some((_, s)) = cached {
            s
        } else if rev.is_some() {
            let state: State = serde_json::from_slice(&fs::read(&path).map_err(|_| FILE_ERROR)?)
                .map_err(|_| INVALID)?;
            if state.version != PROTOCOL {
                return Err(INVALID.into());
            }
            state.log.replay()?;
            state
        } else if self.role == Role::Host {
            dirty = true;
            State {
                version: PROTOCOL,
                host: Member {
                    id: req.device.clone(),
                    seen: Heads::new(),
                },
                guest: None,
                log: Journal::default(),
            }
        } else {
            return Err(INVALID.into());
        };
        if self.role == Role::Guest && state.guest.is_none() {
            if state.host.id == req.device {
                return Err("两台设备需要不同的设备标识".into());
            }
            state.guest = Some(Member {
                id: req.device.clone(),
                seen: Heads::new(),
            });
            dirty = true;
        }
        let (me, peer) = if self.role == Role::Host {
            (&mut state.host, state.guest.as_ref())
        } else {
            (state.guest.as_mut().ok_or(INVALID)?, Some(&state.host))
        };
        if me.id != req.device {
            return Err(MISMATCH.into());
        }
        if !req.batch.is_empty() {
            let trial = state.log.joined(&req.batch)?;
            if trial.len() != state.log.len() {
                trial.replay()?;
                state.log = trial;
                dirty = true;
            }
        }
        let batch = state.log.since(&req.heads)?;
        let heads = state.log.heads();
        if me.seen != req.heads {
            me.seen = req.heads;
            dirty = true;
        }
        let online =
            peer.is_some() && !claim(&file_for_lock(&dir.join(self.role.other().filename()))?)?;
        let r = Reply {
            version: PROTOCOL,
            other: peer.map(|p| p.id.clone()),
            online,
            confirmed: peer.is_some_and(|p| p.seen == heads),
            heads,
            batch,
        };
        let stamp = if dirty {
            chime_core::local::write_json(&path, &state).map_err(|_| FILE_ERROR)?;
            revision(&path)?
        } else {
            rev
        };
        connection.cached = Some((stamp.ok_or(FILE_ERROR)?, state));
        Ok(r)
    }
}

pub fn serve() -> Result<(), String> {
    let mut room = Room::new(root()?, Role::Guest);
    ssh_link::serve(move |raw| {
        let response = room.respond(serde_json::from_slice(raw).map_err(|_| INVALID)?)?;
        serde_json::to_vec(&response).map_err(|_| INVALID.into())
    })
}

// Check again between the metadata probe and the separate data upload.
// Closing the UI's worker channel alone cannot interrupt a probe in progress.
fn guarded<'a>(
    cancelled: &'a AtomicBool,
    mut call: impl FnMut(Request) -> Result<Reply, String> + 'a,
) -> impl FnMut(Request) -> Result<Reply, String> + 'a {
    move |req| {
        if cancelled.load(Ordering::Acquire) {
            return Err("已暂停同步".into());
        }
        call(req)
    }
}

pub struct Session {
    pub cancelled: Arc<AtomicBool>,
    mode: SyncConfig,
    device: String,
    relay: Room,
    link: Option<Link>,
}
impl Session {
    pub fn new(mode: SyncConfig, device: &str) -> Result<Self, String> {
        mode.validate()?;
        Ok(Self {
            mode,
            cancelled: Arc::new(AtomicBool::new(false)),
            device: device.into(),
            relay: Room::new(root()?, Role::Host),
            link: None,
        })
    }
    pub fn run(&mut self, log: &Journal) -> Result<(Batch, Report), String> {
        if self.cancelled.load(Ordering::Acquire) {
            return Err("已暂停同步".into());
        }
        match &self.mode {
            SyncConfig::Off => Err("本机尚未启用同步".into()),
            SyncConfig::Host { room } => exchange(
                room,
                &self.device,
                log,
                guarded(&self.cancelled, |q| self.relay.respond(q)),
            ),
            SyncConfig::Ssh { alias, room } | SyncConfig::Relay { alias, room } => {
                if self.link.is_none() {
                    self.link = Some(Link::connect(
                        alias,
                        matches!(self.mode, SyncConfig::Relay { .. }),
                    )?);
                }
                let link = self.link.as_mut().unwrap();
                let result = exchange(
                    room,
                    &self.device,
                    log,
                    guarded(&self.cancelled, |req| {
                        let raw = serde_json::to_vec(&req).map_err(|_| INVALID)?;
                        let reply = link.request(&raw)?;
                        serde_json::from_slice(&reply).map_err(|_| INVALID.into())
                    }),
                );
                if result.is_err() {
                    self.link = None;
                }
                result
            }
        }
    }
}

pub fn once(desk: &mut Desk) -> Result<Report, String> {
    let mut session = Session::new(desk.data().sync.clone(), desk.device_id())?;
    let (batch, mut report) = session.run(&desk.data().journal)?;
    report.received = desk.receive(&batch)?;
    if report.received > 0 {
        session.run(&desk.data().journal)?;
    }
    Ok(report)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::Profile;

    #[test]
    fn receiving_does_not_need_a_live_ubuntu_window_or_a_continuous_ssh_session() {
        let tmp = tempfile::tempdir().unwrap();
        let mut a = Profile::local(tmp.path().join("mac")).open(1).unwrap();
        let mut b = Profile::local(tmp.path().join("linux")).open(1).unwrap();
        a.configure(SyncConfig::ssh("my-ubuntu", "pair")).unwrap();
        b.configure(SyncConfig::host("pair")).unwrap();
        let host = || Room::new(tmp.path().into(), Role::Host);
        let guest = || Room::new(tmp.path().into(), Role::Guest);
        let mut g = guest();
        assert!(sync(&mut a, &mut g).is_err());
        let report = sync(&mut b, &mut host()).unwrap();
        assert!(!report.online);
        let t = a.save(2, |w, s| Ok(w.tasks.create("读书", s)?)).unwrap();
        let r = sync(&mut a, &mut g).unwrap();
        assert!(!r.online);
        assert_eq!(r.sent, 1);
        assert_eq!(sync(&mut a, &mut g).unwrap().sent, 0);
        drop(g);
        assert!(b.data().tasks.get(&t).is_none());
        let mut h = host();
        assert_eq!(sync(&mut b, &mut h).unwrap().received, 1);
        b.complete(&t, true, 3).unwrap();
        assert_eq!(sync(&mut b, &mut h).unwrap().sent, 1);
        let mut g = guest();
        assert!(sync(&mut a, &mut g).unwrap().online);
        assert!(sync(&mut b, &mut h).unwrap().online);
        assert!(a.data().tasks.get(&t).unwrap().is_completed);
        assert_eq!(a.data().journal, b.data().journal);
    }

    fn sync(desk: &mut Desk, room: &mut Room) -> Result<Report, String> {
        let (batch, mut report) = exchange(
            desk.data().sync.room().unwrap(),
            desk.device_id(),
            &desk.data().journal,
            |req| room.respond(req),
        )?;
        report.received = desk.receive(&batch)?;
        Ok(report)
    }
    #[test]
    fn malformed_or_foreign_relay_files_and_a_third_device_are_never_adopted() {
        let tmp = tempfile::tempdir().unwrap();
        let mut host = Profile::local(tmp.path().join("linux")).open(1).unwrap();
        host.configure(SyncConfig::host("pair")).unwrap();
        let mut room = Room::new(tmp.path().into(), Role::Host);
        sync(&mut host, &mut room).unwrap();
        let path = tmp.path().join("pair/relay.json");
        let guest = || Room::new(tmp.path().into(), Role::Guest);
        let mut a = Profile::local(tmp.path().join("a")).open(1).unwrap();
        let mut b = Profile::local(tmp.path().join("b")).open(1).unwrap();
        a.configure(SyncConfig::ssh("my-ubuntu", "pair")).unwrap();
        b.configure(SyncConfig::ssh("my-ubuntu", "pair")).unwrap();
        sync(&mut a, &mut guest()).unwrap();
        let saved = std::fs::read(&path).unwrap();
        assert!(sync(&mut b, &mut guest()).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), saved);
        let mut newer: serde_json::Value = serde_json::from_slice(&saved).unwrap();
        newer["version"] = serde_json::json!(PROTOCOL + 1);
        for bad in [b"{".to_vec(), serde_json::to_vec(&newer).unwrap()] {
            std::fs::write(&path, &bad).unwrap();
            assert!(sync(&mut host, &mut room).is_err());
            assert!(sync(&mut a, &mut guest()).is_err());
            assert_eq!(std::fs::read(&path).unwrap(), bad);
        }
    }

    #[test]
    fn a_failed_inbound_commit_does_not_advance_the_receipt() {
        let tmp = tempfile::tempdir().unwrap();
        let mut mac = Profile::local(tmp.path().join("a")).open(1).unwrap();
        let mut linux = Profile::local(tmp.path().join("b")).open(1).unwrap();
        mac.configure(SyncConfig::ssh("my-ubuntu", "pair")).unwrap();
        linux.configure(SyncConfig::host("pair")).unwrap();
        let mut h = Room::new(tmp.path().into(), Role::Host);
        let mut g = Room::new(tmp.path().into(), Role::Guest);
        sync(&mut linux, &mut h).unwrap();
        mac.save(1, |w, s| Ok(w.tasks.create("新待办", s)?))
            .unwrap();
        assert_eq!(sync(&mut mac, &mut g).unwrap().sent, 1);
        let old = tmp.path().join("old");
        std::fs::rename(linux.path(), &old).unwrap();
        std::fs::create_dir(linux.path()).unwrap();
        assert!(sync(&mut linux, &mut h).is_err());
        assert!(!sync(&mut mac, &mut g).unwrap().confirmed);
        assert!(linux.data().tasks.todos.is_empty());
        std::fs::remove_dir(linux.path()).unwrap();
        std::fs::rename(old, linux.path()).unwrap();
        assert_eq!(sync(&mut linux, &mut h).unwrap().received, 1);
        assert_eq!(sync(&mut linux, &mut h).unwrap().received, 0);
        assert!(sync(&mut mac, &mut g).unwrap().confirmed);
        assert_eq!(mac.data().journal, linux.data().journal);
    }

    #[test]
    fn a_pause_during_the_first_round_trip_prevents_the_following_upload() {
        let tmp = tempfile::tempdir().unwrap();
        let mut desk = Profile::local(tmp.path().join("a")).open(0).unwrap();
        desk.configure(SyncConfig::host("test")).unwrap();
        desk.save(2, |w, s| Ok(w.tasks.create("private", s)?))
            .unwrap();
        let cancelled = std::sync::atomic::AtomicBool::new(false);
        let mut sends = 0;
        let r = exchange(
            "test",
            desk.device_id(),
            &desk.data().journal,
            guarded(&cancelled, |req| {
                if !req.batch.is_empty() {
                    sends += 1;
                }
                cancelled.store(true, std::sync::atomic::Ordering::Release);
                Ok(Reply {
                    version: PROTOCOL,
                    other: None,
                    online: false,
                    confirmed: false,
                    heads: Heads::new(),
                    batch: vec![],
                })
            }),
        );
        assert!(r.is_err());
        assert_eq!(sends, 0);
    }
}

#[cfg(test)]
mod journey;
