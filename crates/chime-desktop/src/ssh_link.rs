//! Binary request/reply transport over an existing, trusted SSH configuration.

use std::{
    io::{self, BufRead, BufReader, Read, Write},
    process::{Child, Command, Stdio},
    sync::mpsc::{self, RecvTimeoutError},
    thread,
    time::Duration,
};

// The remote side greets us before receiving any application data. Each
// following frame has one status byte, a big-endian u32 length, then exactly
// that many bytes. Requests and successful replies use 0, UTF-8 errors use 1.
const HELLO: &[u8] = b"CHIME/2\n";
const MAX_PAYLOAD: usize = 32 * 1024 * 1024;
const MAX_ERROR: usize = 4096;
const TOO_LARGE: &str = "单次同步数据超过 32 MiB";
const BAD_FRAME: &str = "同步数据不完整或格式错误";
const BROKEN: &str = "同步连接已断开";
type Reply = Result<Vec<u8>, String>;

/// Only a host alias is user-supplied. Identity, port, proxy and keys all come
/// from OpenSSH itself. Reject options, user names, paths and shell syntax.
pub fn valid_alias(alias: &str) -> bool {
    alias.len() <= 253
        && alias
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && alias
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
}

/// Own exactly one foreground SSH child and exchange one request at a time.
/// The caller should run this on its sync worker, never the UI thread.
pub struct Link {
    child: Child,
    requests: Option<mpsc::Sender<Vec<u8>>>,
    replies: mpsc::Receiver<Reply>,
}

impl Link {
    pub fn connect(alias: &str, relay: bool) -> Result<Self, String> {
        Self::start(&mut ssh_command(alias, relay)?, Duration::from_secs(12))
    }

    pub fn request(&mut self, payload: &[u8]) -> Reply {
        self.request_with_timeout(payload, Duration::from_secs(25))
    }

    fn start(command: &mut Command, timeout: Duration) -> Result<Self, String> {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "无法启动系统 SSH 客户端")?;
        let mut input = BufReader::new(child.stdout.take().expect("piped stdout"));
        let mut output = child.stdin.take().expect("piped stdin");
        let (send, requests) = mpsc::channel();
        let (replies, receive) = mpsc::channel();
        let link = Self {
            child,
            requests: Some(send),
            replies: receive,
        };
        // Keep blocking reads AND writes off the timeout-owning thread. This
        // includes large payloads that fill the pipe before the peer responds.
        thread::Builder::new()
            .name("chime-ssh".into())
            .spawn(move || {
                let mut greeting = [0; HELLO.len()];
                if input.read_exact(&mut greeting).is_err() || greeting != HELLO {
                    return;
                }
                if replies.send(Ok(Vec::new())).is_err() {
                    return;
                }
                for payload in requests {
                    if write_frame(&mut output, Ok(payload)).is_err() {
                        break;
                    }
                    let Ok(Some(reply)) = read_frame(&mut input) else {
                        break;
                    };
                    if replies.send(reply).is_err() {
                        break;
                    }
                }
            })
            .map_err(|_| "无法启动 SSH 通信线程")?;
        link.replies
            .recv_timeout(timeout)
            .map_err(|error| match error {
                RecvTimeoutError::Timeout => "SSH 连接超时",
                RecvTimeoutError::Disconnected => {
                    "无法连接同步端，请检查 SSH 别名、主机信任与远端 Chime 版本"
                }
            })??;
        Ok(link)
    }

    fn request_with_timeout(&mut self, payload: &[u8], timeout: Duration) -> Reply {
        if payload.len() > MAX_PAYLOAD {
            return Err(TOO_LARGE.into());
        }
        if self
            .requests
            .as_ref()
            .ok_or(BROKEN)?
            .send(payload.to_vec())
            .is_err()
        {
            self.stop();
            return Err(BROKEN.into());
        }
        match self.replies.recv_timeout(timeout) {
            Ok(reply) => reply,
            Err(error) => {
                // A late reply must never be consumed by a subsequent request.
                self.stop();
                Err(match error {
                    RecvTimeoutError::Timeout => "同步请求超时",
                    RecvTimeoutError::Disconnected => BROKEN,
                }
                .into())
            }
        }
    }

    fn stop(&mut self) {
        if self.requests.take().is_some() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.stop();
    }
}

fn ssh_command(alias: &str, relay: bool) -> Result<Command, String> {
    if !valid_alias(alias) {
        return Err("请输入 SSH 主机别名".into());
    }
    let mut command = Command::new(if cfg!(unix) {
        "/usr/bin/ssh"
    } else {
        "ssh.exe"
    });
    // Do not inherit multiplexing or forwarding or create trust entries. A
    // fixed remote command keeps workspace names, paths and data out of argv.
    command.args(["-T", "-a", "-x", "-S", "none"]);
    for option in [
        "BatchMode=yes",
        "StrictHostKeyChecking=yes",
        "UpdateHostKeys=no",
        "ClearAllForwardings=yes",
        "PermitLocalCommand=no",
        "ControlMaster=no",
        "ControlPersist=no",
        "ForkAfterAuthentication=no",
        "ConnectionAttempts=1",
        "ConnectTimeout=8",
        "ServerAliveInterval=10",
        "ServerAliveCountMax=2",
    ] {
        command.args(["-o", option]);
    }
    command.args([
        "--",
        alias,
        if relay {
            r#"exec python3 -I "$HOME/.local/lib/chime/chime_relay.py""#
        } else {
            r#"exec "$HOME/.local/lib/chime/chime-desktop" --sync-stdio"#
        },
    ]);
    Ok(command)
}

/// Dedicated --sync-stdio process only. The handler must return display-safe
/// messages without user content. Application errors leave the stream usable.
pub fn serve(handler: impl FnMut(&[u8]) -> Reply) -> Result<(), String> {
    serve_stream(
        BufReader::new(io::stdin()),
        io::stdout().lock(),
        Duration::from_secs(300),
        handler,
    )
}

fn serve_stream(
    mut input: impl BufRead + Send + 'static,
    mut output: impl Write,
    idle: Duration,
    mut handler: impl FnMut(&[u8]) -> Reply,
) -> Result<(), String> {
    output
        .write_all(HELLO)
        .and_then(|_| output.flush())
        .map_err(|_| BROKEN)?;
    // A network partition can leave sshd holding the pipe open. A watchdog
    // lets the dedicated server process exit even during a partial frame.
    let (tx, rx) = mpsc::sync_channel(0);
    thread::Builder::new()
        .name("chime-stdin".into())
        .spawn(move || loop {
            match read_frame(&mut input) {
                Ok(Some(Ok(request))) => {
                    if tx.send(Some(request)).is_err() {
                        break;
                    }
                }
                Ok(None) => {
                    let _ = tx.send(None);
                    break;
                }
                _ => break,
            }
        })
        .map_err(|_| "无法启动同步读取线程")?;

    while let Some(request) = rx.recv_timeout(idle).map_err(|error| match error {
        RecvTimeoutError::Timeout => "同步连接已空闲超时",
        RecvTimeoutError::Disconnected => BAD_FRAME,
    })? {
        write_frame(&mut output, handler(&request)).map_err(|_| BROKEN)?;
    }
    Ok(())
}

// Only EOF between complete frames is a clean disconnect. Bound the allocation
// before reading a body, and never include input bytes in decoding errors.
fn read_frame(input: &mut impl BufRead) -> io::Result<Option<Reply>> {
    if input.fill_buf()?.is_empty() {
        return Ok(None);
    }
    let mut tag = [0];
    let mut size = [0; 4];
    input.read_exact(&mut tag)?;
    input.read_exact(&mut size)?;
    let len = u32::from_be_bytes(size) as usize;
    let error = || io::Error::from(io::ErrorKind::InvalidData);
    match tag[0] {
        0 if len <= MAX_PAYLOAD => {}
        1 if len <= MAX_ERROR => {}
        _ => return Err(error()),
    }
    let mut data = vec![0; len];
    input.read_exact(&mut data)?;
    Ok(Some(if tag[0] == 0 {
        Ok(data)
    } else {
        Err(String::from_utf8(data).map_err(|_| error())?)
    }))
}

fn write_frame(output: &mut impl Write, packet: Reply) -> io::Result<()> {
    let (tag, data) = match packet {
        Ok(data) if data.len() <= MAX_PAYLOAD => (0, data),
        Ok(_) => (1, TOO_LARGE.as_bytes().to_vec()),
        Err(message) if message.len() <= MAX_ERROR => (1, message.into_bytes()),
        Err(_) => (1, "远端同步失败".as_bytes().to_vec()),
    };
    output.write_all(&[tag])?;
    output.write_all(&(data.len() as u32).to_be_bytes())?;
    output.write_all(&data)?;
    output.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_uses_an_existing_trusted_alias_and_only_the_fixed_helper() {
        assert!(ssh_command("agent;echo x", false).is_err());
        let cloud = ssh_command("my-relay", true).unwrap();
        assert_eq!(
            cloud.get_args().last().unwrap(),
            r#"exec python3 -I "$HOME/.local/lib/chime/chime_relay.py""#
        );
        let command = ssh_command("my-ubuntu", false).unwrap();
        let args = command
            .get_args()
            .map(|s| s.to_str().unwrap())
            .collect::<Vec<_>>();
        for flag in [
            "-T",
            "-a",
            "-x",
            "BatchMode=yes",
            "StrictHostKeyChecking=yes",
            "ClearAllForwardings=yes",
        ] {
            assert!(args.contains(&flag), "{flag} missing");
        }
        assert!(args.ends_with(&[
            "--",
            "my-ubuntu",
            r#"exec "$HOME/.local/lib/chime/chime-desktop" --sync-stdio"#
        ]));
    }

    #[test]
    fn partial_header_body_and_oversize_are_not_clean_eof() {
        for bad in [
            &b"\0\0"[..],
            b"\0\0\0\0\x08secret",
            b"\0\x02\0\0\x01",
            b"\x01\0\0\0\x06secret",
            b"\xff\0\0\0\0",
        ] {
            let mut output = Vec::new();
            let error = serve_stream(
                std::io::Cursor::new(bad),
                &mut output,
                Duration::from_secs(2),
                |_| panic!("invalid request dispatched"),
            )
            .unwrap_err();
            assert!(!error.contains("secret"));
            assert_eq!(output, HELLO);
        }
    }

    #[test]
    fn oversized_replies_are_framed_as_bounded_errors() {
        for response in [Ok(vec![0; MAX_PAYLOAD + 1]), Err("x".repeat(MAX_ERROR + 1))] {
            let mut bytes = Vec::new();
            write_frame(&mut bytes, response).unwrap();
            assert!(bytes.len() <= MAX_ERROR + 5);
            assert!(read_frame(&mut bytes.as_slice()).unwrap().unwrap().is_err());
        }
        for bad in [b"\x01\0\0\x10\x01".as_slice(), b"\x01\0\0\0\x01\xff"] {
            assert!(read_frame(&mut &bad[..]).is_err());
        }
    }

    #[test]
    #[cfg(unix)]
    fn idle_watchdog_covers_half_written_frames() {
        use std::os::unix::net::UnixStream;
        let (input, mut emitter) = UnixStream::pair().unwrap();
        input
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        emitter.write_all(b"\0\0\0\0\x07x").unwrap();
        let error = serve_stream(
            BufReader::new(input),
            io::sink(),
            Duration::from_millis(50),
            |_| panic!("incomplete payload"),
        )
        .unwrap_err();
        assert!(error.contains("超时"));
    }

    #[cfg(unix)]
    #[test]
    fn handshake_and_blocked_pipe_writes_time_out_and_invalidate_the_link() {
        let mut silent = Command::new("/bin/sleep");
        silent.arg("5");
        let start = std::time::Instant::now();
        assert!(matches!(
            Link::start(&mut silent, Duration::from_millis(50)),
            Err(e) if e.contains("超时")
        ));
        assert!(start.elapsed() < Duration::from_secs(4));

        let mut peer = Command::new("/bin/sh");
        peer.args(["-c", "printf 'CHIME/2\\n'; exec /bin/sleep 5"]);
        let mut link = Link::start(&mut peer, Duration::from_secs(2)).unwrap();
        let error = link
            .request_with_timeout(&vec![1; 1024 * 1024], Duration::from_millis(50))
            .unwrap_err();
        assert!(error.contains("超时"));
        assert!(link.child.try_wait().unwrap().is_some());
        assert!(link.request(b"another request").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn eof_after_hello_does_not_deliver_an_empty_response() {
        let mut peer = Command::new("/bin/sh");
        peer.args(["-c", "printf 'CHIME/2\\n'"]);
        let mut link = Link::start(&mut peer, Duration::from_secs(2)).unwrap();
        assert!(link.request(b"hello").is_err());
        assert!(link.child.try_wait().unwrap().is_some());
    }

    #[cfg(unix)]
    #[test]
    fn one_child_handles_consecutive_requests_and_oversize_is_local() {
        let mut peer = std::process::Command::new("/bin/sh");
        peer.args(["-c", "printf 'CHIME/2\\n'; exec /bin/cat"]);
        let mut link = Link::start(&mut peer, Duration::from_secs(2)).unwrap();
        assert_eq!(link.request(b"hello").unwrap(), b"hello");
        assert!(link.request(&vec![0; MAX_PAYLOAD + 1]).is_err());
        assert_eq!(link.request(b"second\n\0").unwrap(), b"second\n\0");
    }

    #[test]
    fn one_stream_carries_binary_data_empty_bodies_and_handler_errors() {
        let mut output = Vec::new();
        let input = b"\0\0\0\0\x03a\n\xff\0\0\0\0\0\0\0\0\0\x01x";
        let mut calls = 0;
        serve_stream(
            std::io::Cursor::new(input),
            &mut output,
            Duration::from_secs(2),
            |request| {
                calls += 1;
                if request.is_empty() {
                    Err("retry".to_owned())
                } else {
                    Ok(request.iter().rev().copied().collect())
                }
            },
        )
        .unwrap();
        assert_eq!(calls, 3);
        assert_eq!(
            output,
            b"CHIME/2\n\0\0\0\0\x03\xff\na\x01\0\0\0\x05retry\0\0\0\0\x01x"
        );
    }

    #[test]
    fn accepts_ssh_host_aliases_only() {
        for alias in ["my-ubuntu", "ubuntu2", "my_pc.local", "192.168.1.8"] {
            assert!(valid_alias(alias), "{alias:?}");
        }
        for alias in [
            "",
            " ",
            " agent",
            "-oProxyCommand=x",
            "host/sub",
            "other@host",
            "host:port",
            "host;ls",
            "host\n",
            "a b",
            "/etc/hosts",
            "host\0",
            "x$HOME",
            &"a".repeat(254),
        ] {
            assert!(!valid_alias(alias), "{alias:?}");
        }
    }
}
