//! Only previews and explicitly labelled security codes reach the view.
//! Neither the raw text nor the history is serializable or debuggable.
use std::time::{Duration, SystemTime};

pub(super) const MAX_BYTES: usize = 64 * 1024;

#[derive(Default)]
pub(crate) struct History {
    entries: Vec<Entry>,
    next: u64,
}

pub(crate) struct Entry {
    pub id: u64,
    pub copied: SystemTime,
    original: String,
    preview: Preview,
}

enum Preview {
    Hidden,
    Prose,
    Stock(String),
}

impl Entry {
    pub fn preview(&self) -> &str {
        match &self.preview {
            Preview::Hidden => "••••••  已打码",
            Preview::Prose | Preview::Stock(_) => self.original.trim(),
        }
    }

    pub fn masked(&self) -> bool {
        matches!(self.preview, Preview::Hidden)
    }

    pub fn code(&self) -> Option<&str> {
        match &self.preview {
            Preview::Stock(code) => Some(code),
            _ => None,
        }
    }
}

impl History {
    pub fn expire(&mut self, now: SystemTime) -> bool {
        let before = self.entries.len();
        self.entries.retain(|entry| {
            let ttl = if entry.masked() { 60 } else { 600 };
            now.duration_since(entry.copied)
                .is_ok_and(|age| age < Duration::from_secs(ttl))
        });
        self.entries.len() != before
    }

    pub fn record(&mut self, now: SystemTime, text: String) -> bool {
        if text.len() > MAX_BYTES
            || text.trim().is_empty()
            || text.contains('\0')
            || carries_credential(&text)
            || self.entries.iter().any(|e| e.original == text)
        {
            return false;
        }
        self.next += 1;
        self.entries.insert(
            0,
            Entry {
                id: self.next,
                copied: now,
                preview: classify(text.trim()),
                original: text,
            },
        );
        self.entries.truncate(30);
        true
    }

    pub fn find<'a>(&'a self, search: &'a str) -> impl Iterator<Item = &'a Entry> {
        self.entries
            .iter()
            .filter(move |item| item.preview().contains(search.trim()))
    }

    pub fn original(&self, id: u64) -> Option<&str> {
        self.entries
            .iter()
            .find(|item| item.id == id)
            .map(|item| item.original.as_str())
    }
}

// A replayable link or mobile pairing code may arrive inside a larger message.
// Skip the whole copy so even a masked entry cannot restore the credential.
fn carries_credential(text: &str) -> bool {
    // The phone server emits 32 random bytes as 43 unpadded URL-safe characters.
    if text.contains("\"sequence_key\"")
        || text
            .split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_'))
            .any(|part| part.len() == 43 || (part.starts_with("tk_") && part.len() >= 12))
    {
        return true;
    }
    text.as_bytes().windows(7).any(|part| {
        matches!(part[0], b'#' | b'?' | b'&') && part[1..].eq_ignore_ascii_case(b"token=")
    }) || text
        .split(|c: char| !c.is_ascii_alphanumeric() && !"-_+/=".contains(c))
        .any(|part| part.len() >= 64)
}

fn classify(text: &str) -> Preview {
    // A deny-list alone is unsafe for mixed content. Require the *entire* entry
    // to match a small grammar before passing any digits to the stock parser.
    if text.len() > 192 || text.chars().any(char::is_control) {
        return Preview::Hidden;
    }
    let lower = text.to_ascii_lowercase();
    if [
        "验证码",
        "动态码",
        "校验码",
        "口令",
        "密码",
        "令牌",
        "私钥",
        "密钥",
        "账号",
        "帐号",
        "银行卡",
        "证件",
        "身份证",
        "机密",
        "秘密",
        "助记词",
        "授权",
        "pass",
        "pwd",
        "token",
        "secret",
        "key",
        "otp",
        "pin",
        "auth",
        "bearer",
        "code",
        "credential",
        "login",
        "cookie",
        "session",
        "seed",
        "mnemonic",
        "recover",
        "private",
        "verification",
    ]
    .iter()
    .any(|hint| lower.contains(hint))
    {
        return Preview::Hidden;
    }

    let digits = [
        "股票",
        "证券",
        "股票代码",
        "证券代码",
        "基金",
        "基金代码",
        "etf",
        "sh",
        "sz",
        "bj",
    ]
    .iter()
    .find_map(|label| {
        lower
            .strip_prefix(label)
            .map(str::trim_start)
            .filter(|tail| tail.len() == 6 && tail.bytes().all(|c| c.is_ascii_digit()))
    })
    .or_else(|| {
        [".sh", ".sz", ".bj"].iter().find_map(|label| {
            lower
                .strip_suffix(label)
                .filter(|head| head.len() == 6 && head.bytes().all(|c| c.is_ascii_digit()))
        })
    });
    if let Some(digits) = digits {
        if let Some(code) = chime_core::extract_candidate_codes(digits).pop() {
            return Preview::Stock(code);
        }
    }
    // Avoid showing opaque strings, identifiers, numbers, addresses or links.
    let han = |c: char| matches!(c, '\u{4e00}'..='\u{9fff}');
    let prose = text
        .chars()
        .all(|c| han(c) || c.is_ascii_lowercase() || " ，。！？、".contains(c))
        && (text.chars().any(han) || text.split_whitespace().count() > 1)
        && text.split_whitespace().count() < 10
        && !text
            .split(|c: char| !c.is_ascii_alphabetic())
            .any(|word| word.len() > 12);
    if prose {
        Preview::Prose
    } else {
        Preview::Hidden
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phone_pairing_codes_are_skipped_even_inside_messages() {
        let mut history = History::default();
        let code = format!("{}-9_", "Chime".repeat(8));
        let now = SystemTime::now();
        for text in [
            code.clone(),
            format!("  {code}\n"),
            format!("Authorization: Bearer {code}"),
            format!("本次连接码{code}，请复制"),
            format!("phone={code}&next=1"),
        ] {
            assert!(!history.record(now, text));
        }
        assert_eq!(history.find("").count(), 0);
    }

    #[test]
    fn push_settings_and_ntfy_credentials_are_never_replayable() {
        let mut history = History::default();
        let now = SystemTime::now();
        let config = serde_json::json!({
            "enabled": true,
            "topic": "example-only".repeat(2),
            "sequence_key": "01234567".repeat(4),
        });
        for text in [
            config.to_string(),
            format!("配置\n{}", serde_json::to_string_pretty(&config).unwrap()),
            "tk_test-ONLY_test".to_owned(),
            "Bearer tk_test-ONLY_test".to_owned(),
        ] {
            assert!(!history.record(now, text));
        }
        assert_eq!(history.find("").count(), 0);
    }

    #[test]
    fn authorization_urls_and_bearer_values_never_enter_history_even_masked() {
        let mut history = History::default();
        let now = SystemTime::now();
        let hex = "0123456789abcdef".repeat(4);
        let link = format!("http://127.0.0.1:59608/#token={hex}");
        for credential in [
            link.clone(),
            format!("连接本机\n{link}\nETF 510300"),
            "HTTP://LOCALHOST:8899/#TOKEN=short".to_owned(),
            "http://[::1]:9911/?token=short".to_owned(),
            "https://127.0.0.1:443/?v=1&token=short".to_owned(),
            hex.clone(),
            format!("  {hex}\n"),
            "R2-hB_7z".repeat(8),
            format!("Bearer {hex}"),
        ] {
            assert!(!history.record(now, credential));
        }
        assert_eq!(history.find("").count(), 0);
    }

    #[test]
    fn history_is_bounded_and_duplicates_never_renew_secrets() {
        let mut history = History::default();
        let now = SystemTime::now();
        history.record(now, "510300".into());
        let id = history.find("").next().unwrap().id;
        history.record(now + Duration::from_secs(40), "510300".into());
        history.record(now, "x".repeat(65_537));
        history.record(now, "  ".into());
        history.record(now, "bad\0data".into());
        assert_eq!(history.find("").count(), 1);
        history.expire(now + Duration::from_secs(60));
        assert!(history.original(id).is_none());
        for i in 0..40 {
            history.record(now, format!("条目 {i}"));
        }
        assert_eq!(history.find("").count(), 30);
        history.record(now, "开会前读完论文".into());
        history.expire(now + Duration::from_secs(60));
        assert_eq!(history.find("").count(), 1);
        history.expire(now + Duration::from_secs(600));
        assert_eq!(history.find("").count(), 0);
    }

    #[test]
    fn masking_precedes_stock_detection_and_search_cannot_probe_originals() {
        let mut history = History::default();
        let now = SystemTime::now();
        for secret in [
            "510300",
            "验证码为 510300，5 分钟内有效",
            "OTP 510300",
            "密码: sh510300",
            "密码：ETF 510300",
            "authorization: Bearer token510300",
            "136 510300 88",
            "4111 1111 510300 11",
            "https://example.invalid/t?code=510300",
            "otpauth://totp/account?secret=sh510300",
            "股票 510300\n秘密在这里",
            "token = 510300.SH",
            "sh510300@test.invalid",
            "API-KEY 51\u{200b}0300",
            "  51 03 00  ",
        ] {
            history.record(now, secret.into());
            let entry = history.find("").next().unwrap();
            assert!(entry.masked());
            assert_eq!(entry.code(), None);
            assert!(history.find("510300").next().is_none());
            assert_eq!(history.original(entry.id), Some(secret));
        }
        history.record(now, "ETF 510300".into());
        assert_eq!(
            history.find("510300").next().unwrap().code(),
            Some("510300")
        );
        history.record(now, "开会前读完论文".into());
        let note = history.find("论文").next().unwrap();
        assert_eq!(note.code(), None);
        assert_eq!(note.preview(), "开会前读完论文");
    }
}
