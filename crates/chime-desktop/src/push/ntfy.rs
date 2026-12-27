//! The entire provider boundary, including private local configuration.
//! No URLs or credentials originate from the shared workspace.
use rustix::{
    fs::{open, Mode, OFlags},
    io::Errno,
    process::geteuid,
};
use serde::{de::DeserializeOwned, Deserialize};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Read, Write},
    os::unix::fs::MetadataExt,
    path::Path,
    process::{Command, Stdio},
    sync::Arc,
};

pub(super) fn private_file<T: DeserializeOwned>(path: &Path, limit: u64) -> Result<Option<T>, ()> {
    let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
    let file = match open(path, flags, Mode::empty()) {
        Ok(fd) => File::from(fd),
        Err(Errno::NOENT) => return Ok(None),
        Err(_) => return Err(()),
    };
    let dir = path
        .parent()
        .ok_or(())?
        .symlink_metadata()
        .map_err(|_| ())?;
    let m = file.metadata().map_err(|_| ())?;
    let uid = geteuid().as_raw();
    if !dir.is_dir()
        || dir.uid() != uid
        || dir.mode() & 0o022 != 0
        || !m.is_file()
        || m.uid() != uid
        || m.mode() & 0o7777 != 0o600
        || m.nlink() != 1
        || m.len() > limit
    {
        return Err(());
    }
    let mut content = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut content)
        .map_err(|_| ())?;
    // Reject positional arrays. Opt-in must explicitly name "enabled".
    if content.len() as u64 > limit || !content.trim_ascii_start().starts_with(b"{") {
        return Err(());
    }
    serde_json::from_slice(&content).map(Some).map_err(|_| ())
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Config {
    enabled: bool,
    topic: String,
    token: Option<String>,
    sequence_key: String,
}
impl Config {
    pub(super) fn read(dir: &Path) -> Result<Option<Self>, ()> {
        let Some(c) = private_file::<Self>(&dir.join("push.json"), 4096)? else {
            return Ok(None);
        };
        if !c.enabled {
            return Ok(None);
        }
        let slug = |s: &str| {
            s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        };
        if !(22..=64).contains(&c.topic.len())
            || !slug(&c.topic)
            || c.sequence_key.len() != 32
            || !c.sequence_key.bytes().all(|b| b.is_ascii_hexdigit())
            || c.topic.eq_ignore_ascii_case(&c.sequence_key)
            || c.token.as_ref().is_some_and(|t| {
                !t.starts_with("tk_")
                    || !(12..=256).contains(&t.len())
                    || !slug(t)
                    || t == &c.topic
                    || t == &c.sequence_key
            })
        {
            return Err(());
        }
        Ok(Some(c))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Packet {
    Alarms(usize),
    Prices(usize),
    Clear,
}

pub(super) enum Failure {
    Temporary,
    Stop(&'static str),
}
impl From<&'static str> for Failure {
    fn from(message: &'static str) -> Self {
        Self::Stop(message)
    }
}

pub(super) type Transport = Arc<dyn Fn(&str) -> Result<(u16, Vec<u8>), ()> + Send + Sync>;
impl Config {
    /// Derive IDs locally. The independent random namespace never goes to
    /// ntfy. Neither user-chosen IDs nor low-entropy symbols are sent.
    pub(super) fn key(&self, tag: &str, value: impl serde::Serialize) -> String {
        let digest = Sha256::digest(
            serde_json::to_vec(&(&self.sequence_key, &self.topic, tag, value))
                .expect("string tuple"),
        );
        format!("{digest:x}")[..32].to_string()
    }

    pub(super) fn send(&self, http: &Transport, seq: &str, packet: Packet) -> Result<(), Failure> {
        let (suffix, method, event) = if packet == Packet::Clear {
            ("/clear", "PUT", "message_clear")
        } else {
            ("", "POST", "message")
        };
        let mut request = format!(
            "url = \"https://ntfy.sh/{}/{seq}{suffix}\"\nrequest = \"{method}\"\n",
            self.topic
        );
        if let Some(token) = &self.token {
            request.push_str(&format!("header = \"Authorization: Bearer {token}\"\n"));
        }
        let text = match packet {
            Packet::Alarms(n) => Some(format!("{n} 条提醒待确认")),
            Packet::Prices(n) => Some(format!("{n} 档价位待确认")),
            Packet::Clear => None,
        };
        if let Some(text) = text {
            request.push_str(&format!(
                "header = \"Title: Chime\"\nheader = \"Priority: 4\"\ndata-binary = \"{text}\"\n"
            ));
        }
        let (code, bytes) = http(&request).map_err(|_| Failure::Temporary)?;
        match code {
            200 => {}
            408 | 429 | 500..=599 => return Err(Failure::Temporary),
            401 | 403 => return Err(Failure::Stop("推送未授权，请检查主题访问权限和令牌")),
            _ => return Err(Failure::Stop("推送请求未获接受，请检查配置")),
        }
        let invalid = || Failure::Stop("推送回执不匹配，请检查服务");
        let body: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
        if body["event"] == event && body["topic"] == self.topic && body["sequence_id"] == seq {
            Ok(())
        } else {
            Err(invalid())
        }
    }
}

/// All access credentials and paths travel on stdin, never argv. Use only
/// the system trust store, ignore curlrc, and never follow redirects.
pub(super) fn curl(stdin: &str) -> Result<(u16, Vec<u8>), ()> {
    const MAX: usize = 16 * 1024;
    let mut child = Command::new("/usr/bin/curl")
        .env_clear()
        .args([
            "-q",
            "--silent",
            "--proto",
            "=https",
            "--connect-timeout",
            "3",
            "--max-time",
            "6",
            "--max-filesize",
            &MAX.to_string(),
            "--write-out",
            "%{http_code}",
            "--config",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| ())?;
    let sent = child.stdin.take().unwrap().write_all(stdin.as_bytes());
    let mut bytes = Vec::new();
    let read = child
        .stdout
        .take()
        .unwrap()
        .take((MAX + 4) as u64)
        .read_to_end(&mut bytes);
    if sent.is_err() || read.is_err() || !(3..=MAX + 3).contains(&bytes.len()) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(());
    }
    if !child.wait().map_err(|_| ())?.success() {
        return Err(());
    }
    let idx = bytes.len() - 3;
    let code = std::str::from_utf8(&bytes[idx..])
        .map_err(|_| ())?
        .parse()
        .map_err(|_| ())?;
    bytes.truncate(idx);
    Ok((code, bytes))
}
