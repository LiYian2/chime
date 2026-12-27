//! Opt-in, foreground phone access. Package the same assets as the standalone
//! script without relying on a checkout path or a writable app bundle.
use cpui::Waker;
use serde::Deserialize;
use std::{
    env, fs,
    io::{BufRead, BufReader, Read},
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
};
use tempfile::TempDir;

const FAIL: &str = "手机连接未启动。请检查系统 Python 3.9 以上版本，并确认端口没有被占用。";
const PORT: u16 = 8765;

fn command(dir: &Path, port: u16) -> Result<(TempDir, Command), String> {
    let tmp = tempfile::Builder::new()
        .prefix("chime-phone-")
        .tempdir()
        .map_err(|e| e.to_string())?;
    let root = tmp.path();
    let script = root.join("chime_phone.py");
    fs::write(&script, include_bytes!("../../../scripts/chime_phone.py"))
        .map_err(|e| e.to_string())?;
    let assets = root.join("mobile");
    fs::create_dir(&assets).map_err(|e| e.to_string())?;
    macro_rules! files {
        ($($file:literal),+) => {
            $(
                fs::write(assets.join($file), include_bytes!(concat!("../../../mobile/", $file)))
                    .map_err(|e| e.to_string())?;
            )+
        };
    }
    files!(
        "index.html",
        "app.js",
        "style.css",
        "sw.js",
        "manifest.webmanifest",
        "icon.svg",
        "icon-192.png",
        "icon-512.png"
    );
    let mut cmd = Command::new("/usr/bin/python3");
    cmd.arg("-IB")
        .arg(script)
        .arg("--bin")
        .arg(env::current_exe().map_err(|e| e.to_string())?)
        .arg("--data-dir")
        .arg(dir)
        .arg("--port")
        .arg(port.to_string());
    Ok((tmp, cmd))
}

#[derive(Deserialize)]
pub struct Session {
    pub port: u16,
    pub token: String,
}
pub struct Phone {
    // The temporary directory holds only embedded, public, static assets.
    files: Option<TempDir>,
    child: Child,
    receiver: Receiver<Session>,
    pub session: Option<Session>,
    pub reveal: bool,
}
impl Phone {
    pub fn start(dir: &Path, wake: Waker) -> Result<Self, String> {
        Self::open(dir, PORT, wake)
    }
    fn open(dir: &Path, port: u16, wake: Waker) -> Result<Self, String> {
        let (tmp, mut cmd) = command(dir, port)?;
        let mut child = cmd
            .arg("--desktop-session")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| FAIL)?;
        let out = child.stdout.take().expect("piped phone startup");
        let (tx, receiver) = mpsc::channel();
        let phone = Self {
            files: Some(tmp),
            child,
            receiver,
            session: None,
            reveal: false,
        };
        thread::Builder::new()
            .name("chime-phone".into())
            .spawn(move || {
                let mut reader = BufReader::new(out);
                let mut line = Vec::new();
                if reader
                    .by_ref()
                    .take(1024)
                    .read_until(b'\n', &mut line)
                    .is_ok()
                {
                    if let Ok(s) = serde_json::from_slice::<Session>(&line) {
                        if s.token.len() == 43 && s.port != 0 && tx.send(s).is_ok() {
                            wake.wake();
                            // EOF on the private control channel also reports an
                            // unexpected helper exit while the panel is hidden.
                            let _ = reader.read(&mut [0]);
                        }
                    }
                }
                drop(tx);
                wake.wake();
            })
            .map_err(|_| FAIL)?;
        Ok(phone)
    }
    pub fn poll(&mut self) -> Result<(), String> {
        match self.receiver.try_recv() {
            Ok(session) => {
                self.files = None;
                self.session = Some(session);
                Ok(())
            }
            Err(TryRecvError::Empty) => Ok(()),
            Err(TryRecvError::Disconnected) => Err(if self.session.is_none() {
                FAIL
            } else {
                "手机连接已结束，需要时请重新开启。"
            }
            .into()),
        }
    }
}

impl Drop for Phone {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn foreground(dir: &Path) -> Result<(), String> {
    // The pipe closes even if only the Rust process is terminated, so an
    // interrupted CLI invocation cannot leave an unattended HTTP server.
    let mut phone = Phone::start(dir, Waker::new(|| {}))?;
    let session = phone
        .receiver
        .recv_timeout(std::time::Duration::from_secs(10))
        .map_err(|_| FAIL)?;
    phone.files = None;
    println!("Chime 仅在本机监听 http://127.0.0.1:{}/", session.port);
    println!("请使用 SSH 转发本机端口。按 Ctrl+C 停止。");
    println!("本次连接码 {}", session.token);
    // Child::wait would otherwise close this pipe immediately.
    let _control = phone.child.stdin.take();
    let status = phone.child.wait().map_err(|_| FAIL)?;
    if status.success() {
        Ok(())
    } else {
        Err(FAIL.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Write, net::TcpStream, time::Duration};
    #[test]
    fn desktop_gateway_serves_the_shell_then_invalidates_access_on_drop() {
        let root = tempfile::tempdir().unwrap();
        let (tx, rx) = mpsc::channel();
        let mut p = Phone::open(
            root.path(),
            0,
            Waker::new(move || {
                let _ = tx.send(());
            }),
        )
        .unwrap();
        rx.recv_timeout(Duration::from_secs(8)).unwrap();
        p.poll().unwrap();
        let session = p.session.as_ref().unwrap();
        let port = session.port;
        let mut conn = TcpStream::connect(("127.0.0.1", port)).unwrap();
        conn.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        write!(
            &mut conn,
            "GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        let mut page = String::new();
        conn.read_to_string(&mut page).unwrap();
        assert!(page.contains("连接桌面工作区"));
        assert!(!page.contains(&session.token));
        assert!(!root.path().join("workspace.json").exists());
        drop(p);
        assert!(TcpStream::connect(("127.0.0.1", port)).is_err());
    }
}
