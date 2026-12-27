//! Input and display use the local calendar. Journal days are fixed at creation.
use chime_core::tasks::TaskStamp;
use chrono::{DateTime, Datelike, FixedOffset, Local, LocalResult, TimeZone, Timelike, Utc};
use cpui::{Date, Time};

pub const MINUTE: i64 = 60_000;
pub const HOUR: i64 = 60 * MINUTE;
pub const DAY: i64 = 24 * HOUR;

pub fn now_ms() -> i64 {
    Utc::now().timestamp_millis()
}

fn local(ms: i64) -> DateTime<Local> {
    DateTime::<Utc>::from_timestamp_millis(ms)
        .unwrap_or(DateTime::UNIX_EPOCH)
        .with_timezone(&Local)
}

pub fn stamp(ms: i64, device: &str) -> TaskStamp {
    let at = local(ms);
    TaskStamp {
        at_ms: ms,
        day: at.format("%Y-%m-%d").to_string(),
        offset_seconds: at.offset().local_minus_utc(),
        device_id: device.to_owned(),
    }
}

pub fn record_time(stamp: &TaskStamp) -> String {
    let Some(offset) = FixedOffset::east_opt(stamp.offset_seconds) else {
        return "––:––".into();
    };
    local(stamp.at_ms)
        .with_timezone(&offset)
        .format("%H:%M")
        .to_string()
}

pub fn short(ms: i64) -> String {
    local(ms).format("%m 月 %d 日 %H:%M").to_string()
}

pub fn full(ms: i64) -> String {
    local(ms).format("%Y-%m-%d %H:%M").to_string()
}

pub fn day_key(date: Date) -> String {
    format!("{:04}-{:02}-{:02}", date.year(), date.month(), date.day())
}

pub fn date_at(ms: i64) -> Date {
    let at = local(ms);
    Date::new(at.year(), at.month() as u8, at.day() as u8)
        .unwrap_or_else(|| Date::new(1970, 1, 1).unwrap())
}

pub fn heading(ms: i64) -> String {
    let at = local(ms);
    let week =
        ["一", "二", "三", "四", "五", "六", "日"][at.weekday().num_days_from_monday() as usize];
    format!("{} 月 {} 日  ·  周{}", at.month(), at.day(), week)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Moment {
    pub date: Option<Date>,
    pub time: Option<Time>,
}

impl Moment {
    pub fn from_ms(ms: i64) -> Self {
        let at = local(ms);
        Self {
            date: Some(date_at(ms)),
            time: Time::new(at.hour() as u8, at.minute() as u8),
        }
    }

    pub fn to_ms(self) -> Result<i64, String> {
        let (Some(d), Some(t)) = (self.date, self.time) else {
            return Err("请选好日期和时间".into());
        };
        match Local.with_ymd_and_hms(
            d.year(),
            d.month().into(),
            d.day().into(),
            t.hour().into(),
            t.minute().into(),
            0,
        ) {
            LocalResult::Single(at) => Ok(at.timestamp_millis()),
            LocalResult::Ambiguous(..) => Err("当地时钟会经过这个时间两次，请换一个时间".into()),
            LocalResult::None => Err("当地时区没有这个时间，请重新选择".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_fields_roundtrip_and_historical_clocks_keep_their_original_offset() {
        let now = 1_800_000_000_000;
        let mut date = Moment::from_ms(now);
        assert_eq!(date.to_ms().unwrap(), now);
        date.time = None;
        assert!(date.to_ms().is_err());
        let mut origin = stamp(0, "mac");
        origin.offset_seconds = 8 * 3600;
        assert_eq!(record_time(&origin), "08:00");
        origin.offset_seconds = -5 * 3600;
        assert_eq!(record_time(&origin), "19:00");
    }
}
