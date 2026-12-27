use super::Bookmark;
use percent_encoding::{percent_decode_str, utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use std::path::{Path, PathBuf};

const SEGMENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');
pub const DEFAULT_VERRE_PORT: u16 = 47600;
const INVALID: &str = "请填文件或目录的绝对路径、网址、arXiv 编号或 Verre 会话 ID";
const BAD_URL: &str = "仅支持没有凭据的 HTTP 或 HTTPS 网址";
const SECRET: &str = "书签中不能包含令牌、登录链接或其他凭据";

#[derive(Debug, PartialEq, Eq)]
pub enum Destination {
    Web(String),
    Local { path: PathBuf, page: Option<u32> },
}

fn arxiv_id(id: &str) -> bool {
    let digits = |s: &str| {
        !s.is_empty()
            && s.bytes().all(|b| b.is_ascii_digit())
            && s.contains(['1', '2', '3', '4', '5', '6', '7', '8', '9'])
    };
    let stem = match id.rsplit_once('v') {
        Some((stem, v)) if v.bytes().all(|b| b.is_ascii_digit()) => {
            if !digits(v) {
                return false;
            }
            stem
        }
        _ => id,
    };
    if let Some((archive, no)) = stem.split_once('/') {
        return !archive.is_empty()
            && archive
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && no.len() == 7
            && digits(no);
    }
    let Some((ym, no)) = stem.split_once('.') else {
        return false;
    };
    if ym.len() != 4 || !digits(ym) || !digits(no) {
        return false;
    }
    let date = ym.parse::<u16>().unwrap();
    date >= 704 && (1..=12).contains(&(date % 100)) && no.len() == if date >= 1501 { 5 } else { 4 }
}

// Validate both the source and encoded forms, including token-bearing fragments
// used by local web apps. Do not echo the rejected value in errors.
fn check_secrets(input: &str) -> Result<(), String> {
    let mut text = input.to_owned();
    for _ in 0..4 {
        if text.contains('@') || text.chars().any(char::is_control) {
            return Err(SECRET.into());
        }
        for part in text.split(['?', '#', '&', ';', '/']) {
            if let Some((name, _)) = part.split_once('=') {
                let key = name.to_ascii_lowercase().replace(['_', '-'], "");
                if matches!(
                    key.as_str(),
                    "key"
                        | "code"
                        | "sig"
                        | "pwd"
                        | "jwt"
                        | "pass"
                        | "session"
                        | "sessionid"
                        | "auth"
                ) || [
                    "token",
                    "password",
                    "secret",
                    "signature",
                    "apikey",
                    "authorization",
                    "credential",
                    "accesskey",
                ]
                .iter()
                .any(|word| key.contains(word))
                {
                    return Err(SECRET.into());
                }
            }
        }
        let decoded = percent_decode_str(&text)
            .decode_utf8()
            .map_err(|_| SECRET)?;
        if decoded == text {
            return Ok(());
        }
        text = decoded.into_owned();
    }
    Err(SECRET.into())
}

fn website(text: &str) -> Result<Destination, String> {
    let uri = text.parse::<http::Uri>().map_err(|_| BAD_URL)?;
    let authority = uri.authority().ok_or(BAD_URL)?;
    let host = authority.host();
    if !matches!(uri.scheme_str(), Some("http" | "https"))
        || host.is_empty()
        || host.contains(['%', '\\'])
        || (authority.as_str() != host && authority.port_u16().is_none_or(|p| p == 0))
    {
        return Err(BAD_URL.into());
    }
    Ok(Destination::Web(text.to_owned()))
}

impl Bookmark {
    pub fn destination(&self, port: u16) -> Result<Destination, String> {
        let target = self.target.as_str();
        if target.is_empty() || target.len() > 4096 || target.chars().any(char::is_control) {
            return Err(INVALID.into());
        }
        if Path::new(target).is_absolute() {
            return local(Path::new(target), self.page);
        }
        if self.page.is_some() {
            return Err("页码只能用于本机 PDF".into());
        }
        if target.contains('\\') || target.chars().any(char::is_whitespace) {
            return Err(INVALID.into());
        }
        check_secrets(target)?;
        if target.contains("://") {
            return website(target);
        }
        let id = target
            .get(..6)
            .filter(|s| s.eq_ignore_ascii_case("arxiv:"))
            .map_or(target, |_| &target[6..]);
        if arxiv_id(id) {
            return Ok(Destination::Web(format!("https://arxiv.org/abs/{id}")));
        }
        let explicit = target.strip_prefix("verre:");
        let thread = explicit.unwrap_or(target);
        let (agent, native) = thread.split_once(':').ok_or(INVALID)?;
        if agent.is_empty()
            || !agent
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            || (explicit.is_none() && !matches!(agent, "codex" | "claude" | "opencode" | "gemini"))
            || native.is_empty()
            || port == 0
        {
            return Err(INVALID.into());
        }
        Ok(Destination::Web(format!(
            "http://127.0.0.1:{port}/t/{}",
            utf8_percent_encode(thread, SEGMENT)
        )))
    }
}

const BAD_FILE: &str = "只支持普通文档、图片、音视频和目录，不能打开程序或脚本";
const MISSING: &str = "找不到文件或目录，请重新选择";

#[cfg(windows)]
fn local_drive(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    matches!(path.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_)|Prefix::VerbatimDisk(_)))
}

fn local(input: &Path, page: Option<u32>) -> Result<Destination, String> {
    #[cfg(windows)]
    if !local_drive(input) {
        return Err(BAD_FILE.into());
    }
    let path = input.canonicalize().map_err(|_| MISSING)?;
    #[cfg(windows)]
    if !local_drive(&path) {
        return Err(BAD_FILE.into());
    }
    if path.components().any(|part| {
        let name = part.as_os_str().to_string_lossy().to_ascii_lowercase();
        [
            ".app",
            ".bundle",
            ".workflow",
            ".prefpane",
            ".plugin",
            ".pkg",
            ".action",
            ".kext",
            ".framework",
            ".scptd",
        ]
        .iter()
        .any(|s| name.ends_with(s))
    }) {
        return Err(BAD_FILE.into());
    }
    let meta = path.metadata().map_err(|_| MISSING)?;
    if meta.is_file() {
        validate_document(&path)?;
    } else if !meta.is_dir() {
        return Err(BAD_FILE.into());
    }
    if let Some(number) = page {
        if !meta.is_file()
            || !path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
        {
            return Err("页码只能用于本机 PDF".into());
        }
        if !(1..=999999).contains(&number) {
            return Err("页码需要在 1 到 999999 之间".into());
        }
    }
    Ok(Destination::Local { path, page })
}

fn validate_document(path: &Path) -> Result<(), String> {
    use std::io::Read;
    let ext = path
        .extension()
        .and_then(|v| v.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if !matches!(
        ext.as_str(),
        "pdf"
            | "epub"
            | "txt"
            | "md"
            | "rst"
            | "tex"
            | "bib"
            | "log"
            | "csv"
            | "tsv"
            | "json"
            | "yaml"
            | "toml"
            | "rtf"
            | "docx"
            | "xlsx"
            | "pptx"
            | "odt"
            | "ods"
            | "odp"
            | "pages"
            | "numbers"
            | "key"
            | "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "webp"
            | "tif"
            | "tiff"
            | "heic"
            | "bmp"
            | "mp3"
            | "wav"
            | "m4a"
            | "flac"
            | "mp4"
            | "mkv"
            | "mov"
            | "webm"
            | "m4v"
    ) {
        return Err(BAD_FILE.into());
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use rustix::fs::OFlags;
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32);
    }
    let mut file = options.open(path).map_err(|_| MISSING)?;
    let meta = file.metadata().map_err(|_| MISSING)?;
    if !meta.is_file() {
        return Err(BAD_FILE.into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o111 != 0 {
            return Err(BAD_FILE.into());
        }
    }
    let mut header = [0u8; 32];
    let n = file.read(&mut header).map_err(|_| MISSING)?;
    let h = &header[..n];
    if h.starts_with(b"#!")
        || h.starts_with(b"MZ")
        || h.starts_with(b"\x7fELF")
        || h.starts_with(b"\xcf\xfa\xed\xfe")
        || h.starts_with(b"\xca\xfe\xba\xbe")
        || h.starts_with(b"[Desktop Entry]")
    {
        return Err(BAD_FILE.into());
    }
    if ext == "pdf" && !h.starts_with(b"%PDF-") {
        return Err("文件不是有效的 PDF".into());
    }
    Ok(())
}
