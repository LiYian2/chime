//! A preview and a save always use the same local calendar and command grammar.
use super::{parse, prices, reminders};
use crate::workspace::Workspace;
use chime_core::tasks::TaskStamp;
use chrono::{Days, Local, NaiveDate, NaiveTime};
use serde::Deserialize;
use serde_json::{json, Value};

pub(super) const OPS: &[super::Op] = &[(
    "quick.add", true, "一行速记，传入 text，例如 明天14:00 检查实验 #论文 或 510300 <= 3.920 回踩前低。其他内容存入待办收件箱",
)];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    text: String,
}

pub(crate) enum Capture<'a> {
    Inbox(&'a str),
    Reminder {
        due_ms: i64,
        title: &'a str,
    },
    Price {
        code: &'a str,
        below: bool,
        target: &'a str,
        thesis: &'a str,
    },
}

fn price(text: &str) -> Option<Capture<'_>> {
    let (code, rest) = text.split_at_checked(6)?;
    if !code.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let rest = rest.trim_start();
    let (below, rest) = if let Some(s) = rest.strip_prefix("<=").or_else(|| rest.strip_prefix('≤'))
    {
        (true, s)
    } else {
        (
            false,
            rest.strip_prefix(">=").or_else(|| rest.strip_prefix('≥'))?,
        )
    };
    let rest = rest.trim_start();
    let (target, thesis) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    let (whole, fraction) = target.split_once('.').unwrap_or((target, ""));
    if whole.is_empty()
        || whole.len() > 9
        || target.ends_with('.')
        || fraction.len() > 6
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|b| b.is_ascii_digit())
        || target.parse::<f64>().ok()? <= 0.
    {
        return None;
    }
    Some(Capture::Price {
        code,
        below,
        target,
        thesis: thesis.trim_start(),
    })
}

fn reminder<'a>(text: &'a str, at: &TaskStamp) -> Option<Capture<'a>> {
    let day = NaiveDate::parse_from_str(&at.day, "%Y-%m-%d").ok()?;
    let (day, rest) = if let Some(s) = text.strip_prefix("明天") {
        (day.succ_opt()?, s)
    } else if let Some(s) = text.strip_prefix("后天") {
        (day.checked_add_days(Days::new(2))?, s)
    } else if let Some(s) = text.strip_prefix("今天") {
        (day, s)
    } else if text.as_bytes().get(4) == Some(&b'-') {
        let (day, rest) = text.split_once(char::is_whitespace)?;
        (NaiveDate::parse_from_str(day, "%Y-%m-%d").ok()?, rest)
    } else {
        (day, text)
    };
    let (hm, title) = rest.trim_start().split_once(char::is_whitespace)?;
    let title = title.trim_start();
    let (h, m) = hm.split_once([':', '：'])?;
    if title.is_empty()
        || !(1..=2).contains(&h.len())
        || m.len() != 2
        || !h.bytes().chain(m.bytes()).all(|c| c.is_ascii_digit())
    {
        return None;
    }
    let time = NaiveTime::from_hms_opt(h.parse().ok()?, m.parse().ok()?, 0)?;
    // Reject skipped and ambiguous local times, including DST transitions.
    let due_ms = day
        .and_time(time)
        .and_local_timezone(Local)
        .single()?
        .timestamp_millis();
    (due_ms > at.at_ms).then_some(Capture::Reminder { due_ms, title })
}

pub(crate) fn classify<'a>(text: &'a str, at: &TaskStamp) -> Result<Capture<'a>, String> {
    if text.trim().is_empty() || text.chars().any(char::is_control) {
        return Err("请填写一行内容".into());
    }
    Ok(price(text.trim())
        .or_else(|| reminder(text.trim(), at))
        .unwrap_or(Capture::Inbox(text)))
}

impl Capture<'_> {
    pub(crate) fn save(self, w: &mut Workspace, at: &TaskStamp) -> Result<Value, String> {
        match self {
            Capture::Inbox(text) => Ok(json!({"kind":"inbox","id":w.tasks.capture(text,at)?})),
            Capture::Price {
                code,
                below,
                target,
                thesis,
            } => {
                let direction = if below { "buy_below" } else { "sell_above" };
                let target = target.parse::<f64>().map_err(|_| "目标价格式不正确")?;
                let mut result = prices::write(
                    "price.add",
                    json!({"code":code,"direction":direction,
                    "target_price":target,"buffer_percent":0.0,"thesis":thesis}),
                    w,
                    at,
                )?;
                result["kind"] = json!("price");
                Ok(result)
            }
            Capture::Reminder { due_ms, title } => {
                let mut result = reminders::write(
                    "reminder.add",
                    json!({"title":title,"due_ms":due_ms}),
                    w,
                    at,
                )?;
                result["due_ms"] = json!(due_ms);
                result["kind"] = json!("reminder");
                Ok(result)
            }
        }
    }
}

pub(super) fn write(params: Value, w: &mut Workspace, at: &TaskStamp) -> Result<Value, String> {
    let Input { text } = parse(params)?;
    classify(&text, at)?.save(w, at)
}
