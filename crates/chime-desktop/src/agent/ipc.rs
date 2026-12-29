//! Only one writer owns a profile, including when different launchers provide
//! different TMPDIR or XDG_RUNTIME_DIR values. A live desktop or monitor runs
//! commands on its own event loop through the same private Unix socket.
use super::{Error, Request};
use crate::{
    bridge,
    calendar::now_ms,
    market::Market,
    replica::SyncConfig,
    workspace::{Desk, Profile},
};
use serde_json::{json, Value};
use std::{
    fs::{File, OpenOptions, TryLockError},
    io::{self, Read},
    path::Path,
    thread,
    time::{Duration, Instant},
};

pub(super) const LIMIT: u64 = 256 * 1024;
const WAIT: Duration = Duration::from_secs(15);
const LOCK: &str = ".chime-writer.lock";
fn failed(e: io::Error) -> String {
    format!("无法访问工作区的写入锁。{e}")
}
fn lock_file(dir: &Path, name: &str) -> Result<File, String> {
    crate::workspace::create_profile_dir(dir).map_err(failed)?;
    let path = dir.join(name);
    let mut opts = OpenOptions::new();
    opts.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use rustix::fs::OFlags;
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600)
            .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32);
    }
    if path.symlink_metadata().is_ok_and(|s| !s.is_file()) {
        return Err("工作区的写入锁无效".into());
    }
    let f = opts.open(path).map_err(failed)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let m = f.metadata().map_err(failed)?;
        if !m.is_file()
            || m.nlink() != 1
            || m.uid() != rustix::process::geteuid().as_raw()
            || m.mode() & 0o077 != 0
        {
            return Err("工作区写入锁必须是本账户独有的普通文件".into());
        }
    }
    Ok(f)
}

pub fn claim(dir: &Path) -> Result<Option<File>, String> {
    let f = lock_file(dir, LOCK)?;
    match f.try_lock() {
        Ok(()) => {
            f.set_len(0).map_err(failed)?;
            Ok(Some(f))
        }
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => Err(failed(e)),
    }
}

/// The desktop and explicit foreground management commands take priority.
/// Drop the writer first so the service only resumes after the old session ends.
pub struct Foreground {
    #[cfg_attr(not(unix), allow(dead_code))]
    pub writer: File,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    _intent: File,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn service_lease(dir: &Path) -> Result<File, String> {
    let lease = lock_file(dir, ".chime-monitor.lock")?;
    match lease.try_lock() {
        Ok(()) => Ok(lease),
        Err(TryLockError::WouldBlock) => Err("此工作区已有后台盯盘服务。".into()),
        Err(TryLockError::Error(e)) => Err(failed(e)),
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn intent_file(dir: &Path) -> Result<File, String> {
    lock_file(dir, ".chime-foreground.lock")
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn foreground_requested(intent: &File) -> Result<bool, String> {
    match intent.try_lock() {
        Ok(()) => {
            intent.unlock().map_err(failed)?;
            Ok(false)
        }
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(e)) => Err(failed(e)),
    }
}

pub fn wait_for_owner(dir: &Path) -> Result<Foreground, String> {
    let start = Instant::now();
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let intent = {
        let intent = intent_file(dir)?;
        // Let an overlapping service probe finish, but never wait indefinitely
        // on an already active GUI when called by a management command.
        loop {
            match intent.try_lock() {
                Ok(()) => break intent,
                Err(TryLockError::WouldBlock) if start.elapsed() < Duration::from_millis(180) => {
                    thread::sleep(Duration::from_millis(20))
                }
                Err(TryLockError::WouldBlock) => {
                    return Err("该工作区正在使用。请在设置里同步，或退出 Chime 后再操作。".into())
                }
                Err(TryLockError::Error(e)) => return Err(failed(e)),
            }
        }
    };
    loop {
        if let Some(f) = claim(dir)? {
            return Ok(Foreground {
                writer: f,
                #[cfg(any(target_os = "linux", target_os = "macos"))]
                _intent: intent,
            });
        }
        if start.elapsed() >= WAIT {
            return Err("工作区正在使用中。请等待命令结束后重新打开。".into());
        }
        thread::sleep(Duration::from_millis(40));
    }
}

pub fn read_input(input: impl Read) -> Result<Vec<u8>, Error> {
    let mut buf = Vec::new();
    input
        .take(LIMIT + 1)
        .read_to_end(&mut buf)
        .map_err(|_| Error::invalid("读取 CLI 请求失败"))?;
    if buf.len() as u64 > LIMIT {
        return Err(Error::invalid("单次 CLI 请求不能超过 256 KiB"));
    }
    Ok(buf)
}

fn run(
    desk: &mut Desk,
    req: Request,
    mut market: Option<&mut Market>,
    local: bool,
) -> Result<Value, Error> {
    let has_key = req.request_id.is_some();
    let price_read = matches!(
        req.action.as_str(),
        "price.list" | "price.get" | "price.refresh"
    );
    let now = now_ms();
    let mut out = if req.action == "price.refresh" {
        req.validate()?;
        if req.params != json!({}) {
            return Err(Error::invalid("刷新当前启用的价位无需参数"));
        }
        let m = market.as_deref_mut().ok_or_else(|| {
            Error::new(
                "desktop_required",
                "请先打开 Chime 桌面端或后台盯盘服务，或用 price.quote 单独查询",
            )
        })?;
        if desk.data().preferences.market_paused
            || !desk.data().alerts.iter().any(|r| r.active_at(now))
        {
            return Err(Error::new("inactive", "盯盘已暂停或没有启用的档位"));
        }
        if let Err(e) = &m.session {
            return Err(Error::new("calendar", e.clone()));
        }
        let coalesced = m.loading();
        if !coalesced {
            m.refresh()
        }
        json!({"ok":true,"action":req.action,"result":{"coalesced":coalesced},
          "changed":false,"audit_id":null,"replayed":false})
    } else {
        super::execute(desk, req, now)?
    };
    if price_read {
        out["monitor"] = super::prices::monitor(desk, market.as_deref(), now);
    }
    out["sync"] = if desk.data().sync == SyncConfig::Off {
        json!({"state":if desk.data().preferences.paused.is_some() {"paused"}else{"off"}})
    } else if market.is_some() {
        json!({"state":"background"})
    } else if local || (!has_key && out["audit_id"].is_null()) {
        json!({"state":"local"})
    } else {
        // A network failure must never make a committed write look like a
        // failed create. The journal is durable before attempting delivery.
        match bridge::once(desk) {
            Ok(report) => json!({"state":if report.confirmed {"confirmed"} else {"waiting"},
                    "sent":report.sent,"received":report.received}),
            Err(e) => json!({"state":"pending","message":e}),
        }
    };
    out["version"] = json!(desk.data().journal.version());
    Ok(out)
}

pub fn submit(profile: &Profile, req: Request, local: bool) -> Result<Value, Error> {
    req.validate()?;
    if profile.is_demo() {
        return Err(Error::invalid("演示工作区不接受外部命令"));
    }
    let start = Instant::now();
    loop {
        if let Some(_owner) = claim(&profile.dir).map_err(|e| Error::new("workspace", e))? {
            let mut desk = profile
                .open(now_ms())
                .map_err(|e| Error::new("workspace", e))?;
            return run(&mut desk, req, None, local);
        }
        #[cfg(unix)]
        if let Some(stream) = unix::connect(&profile.dir) {
            return unix::send(stream, &req);
        }
        if start.elapsed() >= WAIT {
            return Err(Error::new("busy", "工作区正在使用中，请稍后重试"));
        }
        thread::sleep(Duration::from_millis(25));
    }
}

#[cfg(unix)]
pub use unix::{Owner, Server};
#[cfg(unix)]
mod unix {
    use super::*;
    use crate::background::Background;
    use std::{
        fs,
        io::Write,
        net::Shutdown,
        os::unix::{
            fs::{MetadataExt, PermissionsExt},
            net::{UnixListener, UnixStream},
        },
        sync::{
            atomic::{AtomicBool, Ordering},
            mpsc, Arc,
        },
    };
    const SOCKET: &str = "channel";
    #[derive(Clone, Copy, serde::Serialize)]
    #[serde(rename_all = "lowercase")]
    pub enum Owner {
        Desktop,
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        Headless,
    }
    const PREFIX: &str = "chime-";
    const ERR: &str = "未收到桌面端回执。请检查修改记录，或使用原 request_id 重试。";
    pub(super) fn connect(dir: &Path) -> Option<UnixStream> {
        let p = dir.join(LOCK);
        let mut tag = String::new();
        File::open(&p)
            .ok()?
            .take(80)
            .read_to_string(&mut tag)
            .ok()?;
        let key = tag.strip_prefix(PREFIX)?;
        if key.len() != 24 || !key.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return None;
        }
        let root = Path::new("/tmp").join(tag);
        let info = root.symlink_metadata().ok()?;
        if info.uid() != rustix::process::geteuid().as_raw()
            || !info.is_dir()
            || info.mode() & 0o077 != 0
            || info.uid() != p.symlink_metadata().ok()?.uid()
        {
            return None;
        }
        UnixStream::connect(root.join(SOCKET)).ok()
    }
    pub(super) fn send(mut stream: UnixStream, req: &Request) -> Result<Value, Error> {
        let send = || -> io::Result<Value> {
            stream.set_write_timeout(Some(WAIT))?;
            stream.set_read_timeout(Some(WAIT))?;
            stream.write_all(&serde_json::to_vec(req)?)?;
            stream.shutdown(Shutdown::Write)?;
            Ok(serde_json::from_reader(io::BufReader::new(stream))?)
        };
        send().map_err(|_| Error::new("unconfirmed", ERR))
    }
    struct Job {
        req: Request,
        answer: mpsc::Sender<Value>,
        expires: Instant,
    }
    pub struct Server {
        jobs: mpsc::Receiver<Job>,
        closing: Arc<AtomicBool>,
        root: tempfile::TempDir,
    }
    impl Server {
        pub fn start(mut owner: &File, wake: cpui::Waker) -> io::Result<Self> {
            // A random private directory keeps the socket within the Unix
            // path limit, including workspaces nested under long directories.
            let root = tempfile::Builder::new()
                .prefix(PREFIX)
                .rand_bytes(24)
                .permissions(fs::Permissions::from_mode(0o700))
                .tempdir_in("/tmp")?;
            let socket = UnixListener::bind(root.path().join(SOCKET))?;
            let closing = Arc::new(AtomicBool::new(false));
            let done = closing.clone();
            let (tx, jobs) = mpsc::channel();
            thread::Builder::new()
                .name("chime-cli".into())
                .spawn(move || {
                    for stream in socket.incoming() {
                        if done.load(Ordering::Acquire) {
                            break;
                        }
                        let Ok(mut stream) = stream else { break };
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
                        let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
                        let response = match read_input(&stream).and_then(|bytes| {
                            serde_json::from_slice::<Request>(&bytes)
                                .map_err(|_| Error::invalid("请求格式不正确"))
                        }) {
                            Ok(req) => {
                                let (answer, rx) = mpsc::channel();
                                if tx
                                    .send(Job {
                                        req,
                                        answer,
                                        expires: Instant::now() + WAIT,
                                    })
                                    .is_err()
                                {
                                    break;
                                }
                                wake.wake();
                                rx.recv_timeout(WAIT)
                                    .unwrap_or_else(|_| Error::new("unconfirmed", ERR).json())
                            }
                            Err(e) => e.json(),
                        };
                        if let Ok(bytes) = serde_json::to_vec(&response) {
                            let _ = stream.write_all(&bytes);
                        }
                    }
                })?;
            let server = Self {
                jobs,
                closing,
                root,
            };
            owner.write_all(server.root.path().file_name().unwrap().as_encoded_bytes())?;
            Ok(server)
        }
        pub fn drain(
            &self,
            desk: &mut Desk,
            market: &mut Market,
            sync: &Background,
            owner: Owner,
        ) -> Result<(), String> {
            loop {
                let Job {
                    req,
                    answer,
                    expires,
                } = match self.jobs.try_recv() {
                    Ok(job) => job,
                    Err(mpsc::TryRecvError::Empty) => return Ok(()),
                    Err(mpsc::TryRecvError::Disconnected) => {
                        return Err("本机 CLI 监听已退出。请重启 Chime。".into())
                    }
                };
                if Instant::now() < expires {
                    let mut result =
                        run(desk, req, Some(market), false).unwrap_or_else(Error::json);
                    if let Some(monitor) = result.get_mut("monitor") {
                        monitor["owner"] = json!(owner);
                        monitor["sync"] = sync.status(desk, now_ms());
                    }
                    let _ = answer.send(result);
                }
            }
        }
    }
    impl Drop for Server {
        fn drop(&mut self) {
            self.closing.store(true, Ordering::Release);
            let _ = UnixStream::connect(self.root.path().join(SOCKET));
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn aliases_to_another_file_cannot_be_truncated_as_a_lock() {
        for symlink in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let target = root.path().join("important");
            fs::write(&target, "leave this intact").unwrap();
            let lock = root.path().join(LOCK);
            if symlink {
                std::os::unix::fs::symlink(&target, lock).unwrap();
            } else {
                fs::hard_link(&target, lock).unwrap();
            }
            assert!(claim(root.path()).is_err());
            assert_eq!(fs::read_to_string(target).unwrap(), "leave this intact");
        }
    }
    #[test]
    fn explicit_desktop_refresh_coalesces_never_unpauses_and_does_not_mutate_rules() {
        let root = tempfile::tempdir().unwrap();
        let mut desk = Profile::local(root.path().to_owned())
            .open(now_ms())
            .unwrap();
        let req = || Request {
            action: "price.refresh".into(),
            params: json!({}),
            ..Default::default()
        };
        let mut market = Market::new(root.path());
        assert_eq!(
            run(&mut desk, req(), None, false).unwrap_err().code,
            "desktop_required"
        );
        assert!(run(&mut desk, req(), Some(&mut market), false).is_err());
        desk.save(now_ms(), |w, at| {
            super::super::prices::write(
                "price.add",
                json!({"code":"510300","target_price":3.92,"direction":"buy_below"}),
                w,
                at,
            )?;
            w.preferences.market_paused = true;
            Ok(())
        })
        .unwrap();
        assert!(run(&mut desk, req(), Some(&mut market), false).is_err());
        assert!(!market.loading());
        desk.update(|w| {
            w.preferences.market_paused = false;
            Ok(())
        })
        .unwrap();
        let before = desk.data().clone();
        let mut unsafe_input = req();
        unsafe_input.params = json!({"code":"600000"});
        assert!(run(&mut desk, unsafe_input, Some(&mut market), false).is_err());
        assert!(!market.loading());
        for coalesced in [false, true] {
            let result = run(&mut desk, req(), Some(&mut market), false).unwrap();
            assert!(market.loading());
            assert_eq!(result["monitor"]["loading"], true);
            assert_eq!(result["result"]["coalesced"], coalesced);
            assert_eq!(result["changed"], false);
        }
        assert_eq!(&before, desk.data());
    }

    #[test]
    fn a_queued_research_confirmation_cannot_execute_when_the_desktop_wakes_late() {
        let root = tempfile::tempdir().unwrap();
        let profile = Profile::local(root.path().to_owned());
        let owner = claim(&profile.dir).unwrap().unwrap();
        let mut desk = profile.open(now_ms()).unwrap();
        let before = fs::read(desk.path()).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let server = Server::start(
            &owner,
            cpui::Waker::new(move || {
                let _ = tx.send(());
            }),
        )
        .unwrap();
        let version = desk.data().journal.version();
        let path = profile.dir.clone();
        let end = now_ms() + 120;
        let t = thread::spawn(move || {
            let req = Request {
                action: "price.add_many".into(),
                params: json!({"rules":[{"id":"trial","code":"00700","direction":"buy_below","target_price":301.1}]}),
                actor: Some("research-watch:test-device".into()),
                request_id: Some("example".into()),
                if_version: Some(version),
                deadline_ms: Some(end),
            };
            submit(&Profile::local(path), req, true).unwrap()
        });
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        thread::sleep(Duration::from_millis(150));
        server
            .drain(
                &mut desk,
                &mut Market::new(&profile.dir),
                &crate::background::Background::default(),
                Owner::Desktop,
            )
            .unwrap();
        assert_eq!(t.join().unwrap()["error"]["code"], "deadline_elapsed");
        assert!(desk.data().alerts.is_empty());
        assert_eq!(before, fs::read(desk.path()).unwrap());
    }

    #[test]
    fn headless_cli_without_a_display_and_gui_share_one_writer() {
        let root = tempfile::tempdir().unwrap();
        let profile = Profile::local(root.path().join("subdirectory".repeat(12)));
        let owner = claim(&profile.dir).unwrap().unwrap();
        assert!(claim(&profile.dir).unwrap().is_none());
        let mut desk = profile.open(0).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let s = Server::start(
            &owner,
            cpui::Waker::new(move || {
                let _ = tx.send(());
            }),
        )
        .unwrap();
        let path = profile.dir.clone();
        let t = thread::spawn(move || {
            let req = Request {
                action: "todo.add".into(),
                params: json!({"title":"live"}),
                actor: Some("test".into()),
                ..Default::default()
            };
            submit(&Profile::local(path), req, true).unwrap()
        });
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(desk.data().tasks.todos.is_empty());
        s.drain(
            &mut desk,
            &mut Market::new(&profile.dir),
            &crate::background::Background::default(),
            Owner::Desktop,
        )
        .unwrap();
        assert_eq!(t.join().unwrap()["ok"], true);
        assert_eq!(desk.data().tasks.todos[0].title, "live");
        assert_eq!(desk.data().history()[0].audit.actor, "test");
        drop(s);
        drop(owner);
        assert_eq!(profile.open(0).unwrap().data(), desk.data());
    }
}
