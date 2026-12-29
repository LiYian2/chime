//! Mainland and Hong Kong exchange sessions. See docs/CALENDAR.md for sources.
use chrono::{DateTime, Datelike, NaiveDate, NaiveDateTime, Timelike, Utc};
use serde::Deserialize;
use std::{collections::BTreeSet, path::Path, sync::LazyLock};

// Shift the instant before extracting date/time. Never rely on the host's TZ.
pub(crate) fn shanghai(ms: i64) -> Option<NaiveDateTime> {
    let local = DateTime::<Utc>::from_timestamp_millis(ms.checked_add(8 * 3_600_000)?)?;
    (1..=9999)
        .contains(&local.year())
        .then_some(local.naive_utc())
}

/// The exchange's YYYYMMDD key, including on closed days. Zero for invalid dates.
pub fn trading_date(ms: i64) -> i32 {
    shanghai(ms).map_or(0, |t| {
        t.year() * 10_000 + (t.month() * 100 + t.day()) as i32
    })
}

#[derive(Clone, Debug)]
pub struct Calendar {
    years: BTreeSet<i32>,
    closed: BTreeSet<NaiveDate>,
    venue: Venue,
}

#[derive(Clone, Debug)]
enum Venue {
    Mainland,
    HongKong { half_days: BTreeSet<NaiveDate> },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    #[serde(default)]
    complete_years: Vec<i32>,
    closed: Vec<String>,
}

// HKEX circulars CT/075/25 and CT/077/26. Keep the bundled HK calendar
// independent of local mainland extensions and out of mainland-only polling.
static HONG_KONG: LazyLock<Calendar> = LazyLock::new(|| {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct HkCalendar {
        complete_years: Vec<i32>,
        closed: Vec<String>,
        half_days: Vec<String>,
    }
    let hk: HkCalendar = serde_json::from_str(include_str!("exchange-hk-calendar.json"))
        .expect("bundled Hong Kong exchange calendar");
    let mut cal = Calendar::empty()
        .with_dates(Update {
            complete_years: hk.complete_years,
            closed: hk.closed,
        })
        .expect("Hong Kong exchange closures");
    let mut half_days = BTreeSet::new();
    for raw in hk.half_days {
        let day = raw.parse::<NaiveDate>().expect("Hong Kong half day");
        assert!(raw == day.to_string() && cal.trading_day(day));
        half_days.insert(day);
    }
    cal.venue = Venue::HongKong { half_days };
    cal
});

impl Calendar {
    fn empty() -> Self {
        Self {
            years: BTreeSet::new(),
            closed: BTreeSet::new(),
            venue: Venue::Mainland,
        }
    }
}

impl Default for Calendar {
    fn default() -> Self {
        Self::empty()
            .extend(include_str!("exchange-calendar.json"))
            .expect("bundled exchange calendar")
    }
}

#[derive(Clone, Copy)]
enum Phase {
    Invalid,
    Missing,
    Closed,
    Lunch,
    Morning,
    Afternoon,
    ClosingAuction,
    HongKongAuction,
    Final,
}

impl Calendar {
    pub fn for_symbol(&self, symbol: &str) -> &Calendar {
        if symbol.starts_with("hk") {
            &HONG_KONG
        } else {
            self
        }
    }

    fn held<'a>(&self, symbols: impl IntoIterator<Item = &'a str>) -> impl Iterator<Item = &Self> {
        let mut venues = [None, None];
        for symbol in symbols {
            venues[usize::from(symbol.starts_with("hk"))] = Some(self.for_symbol(symbol));
            if venues[0].is_some() && venues[1].is_some() {
                break;
            }
        }
        venues.into_iter().flatten()
    }

    pub fn any_open<'a>(&self, symbols: impl IntoIterator<Item = &'a str>, now: i64) -> bool {
        self.held(symbols).any(|cal| cal.open(now))
    }

    pub fn next_open_for<'a>(
        &self,
        symbols: impl IntoIterator<Item = &'a str>,
        now: i64,
    ) -> Option<i64> {
        self.held(symbols)
            .filter_map(|cal| cal.next_open_ms(now))
            .min()
    }

    /// Only absence selects defaults. Do not silently ignore a broken update.
    pub fn load(path: &Path) -> Result<Self, String> {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::default().extend(&text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(format!("无法读取交易日历，{e}")),
        }
    }

    fn extend(self, text: &str) -> Result<Self, String> {
        let update: Update =
            serde_json::from_str(text).map_err(|e| format!("交易日历格式错误，{e}"))?;
        self.with_dates(update)
    }

    fn with_dates(mut self, update: Update) -> Result<Self, String> {
        self.years.extend(&update.complete_years);
        for raw in update.closed {
            let day = raw
                .parse::<NaiveDate>()
                .map_err(|_| "交易日历包含无效日期")?;
            if day.to_string() != raw || !self.years.contains(&day.year()) {
                return Err("休市日期须为 YYYY-MM-DD，新增年份须列入 complete_years".into());
            }
            self.closed.insert(day);
        }
        for year in update.complete_years {
            if !(1900..=9999).contains(&year)
                || !self
                    .closed
                    .iter()
                    .any(|d| d.year() == year && d.weekday().number_from_monday() <= 5)
            {
                return Err("每个完整年份都须包含工作日休市日期".into());
            }
        }
        Ok(self)
    }

    /// A partial or missing calendar never counts as a tradable year.
    pub(crate) fn needs_update(&self, day: NaiveDate) -> Option<i32> {
        let year = day.year();
        if !self.years.contains(&year) {
            Some(year)
        } else if day.month() == 12 && !self.years.contains(&(year + 1)) {
            Some(year + 1)
        } else {
            None
        }
    }

    pub(crate) fn trading_day(&self, day: NaiveDate) -> bool {
        self.years.contains(&day.year())
            && day.weekday().number_from_monday() <= 5
            && !self.closed.contains(&day)
    }

    pub(crate) fn previous_day(&self, mut day: NaiveDate) -> Option<NaiveDate> {
        loop {
            day = day.pred_opt()?;
            if !self.years.contains(&day.year()) {
                return None;
            }
            if self.trading_day(day) {
                return Some(day);
            }
        }
    }

    pub(crate) fn final_print(&self, ms: i64) -> bool {
        matches!(self.phase(ms), Phase::Final)
    }

    /// A display-only observation from the most recently ended session.
    /// Never extend the live window used by alerts.
    pub(crate) fn recent_close(&self, now: i64, tick: i64) -> bool {
        use crate::calendar::{DAY, HOUR, MINUTE};
        let (Some(local), Some(at)) = (shanghai(now), shanghai(tick)) else {
            return false;
        };
        if tick > now || !self.trading_day(at.date()) {
            return false;
        }
        let time = (tick + 8 * HOUR).rem_euclid(DAY);
        let before_open = (local.hour(), local.minute()) < (9, 30);
        let expected = match self.phase(now) {
            Phase::Lunch => {
                let close = match self.venue {
                    Venue::Mainland => 11 * HOUR + 30 * MINUTE,
                    Venue::HongKong { .. } => 12 * HOUR,
                };
                // Allow one feed freshness interval on either side of lunch.
                return at.date() == local.date() && (time - close).abs() <= 90_000;
            }
            Phase::Closed if before_open || !self.trading_day(local.date()) => {
                self.previous_day(local.date())
            }
            Phase::Closed | Phase::HongKongAuction => Some(local.date()),
            _ => return false,
        };
        if expected != Some(at.date()) {
            return false;
        }
        match &self.venue {
            // Mainland feeds can stamp their post-close publication as late
            // as 16:15. Allow up to two hours for display, never for alerts.
            Venue::Mainland => (15 * HOUR..=17 * HOUR).contains(&time),
            Venue::HongKong { half_days } => {
                // One feed may stop at the end of continuous trading, another
                // may publish the random match 8–10 minutes later. Exclude
                // indicative prices in between, including on half days.
                let close = if half_days.contains(&at.date()) {
                    12 * HOUR
                } else {
                    16 * HOUR
                };
                let offset = time - close;
                (-90_000..=0).contains(&offset) || (8 * MINUTE..11 * MINUTE).contains(&offset)
            }
        }
    }

    fn phase(&self, ms: i64) -> Phase {
        let Some(t) = shanghai(ms) else {
            return Phase::Invalid;
        };
        if !self.years.contains(&t.year()) {
            return Phase::Missing;
        }
        if !self.trading_day(t.date()) {
            return Phase::Closed;
        }
        if let Venue::HongKong { half_days } = &self.venue {
            // Ordinary shares only. No extended morning trading. The snapshot
            // fields do not distinguish indicative prices from the random
            // auction's actual match, so stop eligibility at its start.
            let half = half_days.contains(&t.date());
            return match (t.hour(), t.minute()) {
                (9, 30..=59) | (10..=11, _) => Phase::Morning,
                (12, 0..=9) if half => Phase::HongKongAuction,
                (12, _) if !half => Phase::Lunch,
                (13..=15, _) if !half => Phase::Afternoon,
                (16, 0..=9) if !half => Phase::HongKongAuction,
                _ => Phase::Closed,
            };
        }
        match (t.hour(), t.minute(), t.second()) {
            (9, 30..=59, _) | (10, _, _) | (11, 0..=29, _) | (11, 30, 0) => Phase::Morning,
            (11..=12, _, _) => Phase::Lunch,
            (13, _, _) | (14, 0..=56, _) => Phase::Afternoon,
            (14, 57..=59, _) => Phase::ClosingAuction,
            (15, 0, 0..=44) => Phase::Final,
            _ => Phase::Closed,
        }
    }

    // A minute of exponential backoff during the closing auction could
    // otherwise skip all 45 seconds for which a final print is accepted.
    pub(crate) fn retry_deadline(&self, now: i64, delay: i64, period: i64) -> i64 {
        use crate::calendar::{DAY, HOUR};
        match self.phase(now) {
            Phase::ClosingAuction => {
                let midnight = now - (now + 8 * HOUR).rem_euclid(DAY);
                (now + delay).min(midnight + 15 * HOUR)
            }
            Phase::Final => now + period,
            _ => now.saturating_add(delay),
        }
    }

    /// New rankings need continuous trading. Already watched targets can
    /// separately qualify for the final traded print.
    pub fn continuous(&self, now_ms: i64) -> bool {
        matches!(self.phase(now_ms), Phase::Morning | Phase::Afternoon)
    }

    pub fn open(&self, now_ms: i64) -> bool {
        matches!(
            self.phase(now_ms),
            Phase::Morning | Phase::Afternoon | Phase::ClosingAuction | Phase::Final
        )
    }

    /// Next morning or afternoon opening, in absolute milliseconds. Never
    /// infer a session beyond the last complete exchange calendar.
    pub fn next_open_ms(&self, now: i64) -> Option<i64> {
        use crate::calendar::{DAY, HOUR, MINUTE};
        let mut day = now.checked_sub(now.checked_add(8 * HOUR)?.rem_euclid(DAY))?;
        loop {
            for start in [9 * HOUR + 30 * MINUTE, 13 * HOUR] {
                let at = day.checked_add(start)?;
                match self.phase(at) {
                    Phase::Missing | Phase::Invalid => return None,
                    Phase::Morning | Phase::Afternoon if at > now => return Some(at),
                    _ => {}
                }
            }
            day = day.checked_add(DAY)?;
        }
    }

    /// Only recent exchange prices can trigger an alert. During the closing
    /// auction the displayed indicative price can still change. Wait for the
    /// 15:00 print, while allowing any just-finished continuous trade to arrive.
    pub fn fresh(&self, now_ms: i64, quote_ms: i64) -> bool {
        use Phase::*;
        (-5_000..=90_000).contains(&now_ms.saturating_sub(quote_ms))
            && matches!(
                (self.phase(now_ms), self.phase(quote_ms)),
                (Morning, Morning) | (Afternoon | ClosingAuction, Afternoon) | (Final, Final)
            )
    }

    pub fn last_valid_ms(&self, quote_ms: i64) -> i64 {
        use crate::calendar::{DAY, HOUR, MINUTE};
        let end = match self.phase(quote_ms) {
            Phase::Morning if matches!(self.venue, Venue::HongKong { .. }) => 12 * HOUR,
            Phase::Afternoon if matches!(self.venue, Venue::HongKong { .. }) => 16 * HOUR,
            Phase::Morning => 11 * HOUR + 30 * MINUTE + 1000,
            Phase::Afternoon => 15 * HOUR,
            Phase::Final => 15 * HOUR + 45_000,
            _ => return quote_ms,
        };
        let elapsed = quote_ms.saturating_add(8 * HOUR).rem_euclid(DAY);
        quote_ms.saturating_add((end - elapsed - 1).min(90_000))
    }

    pub fn status(&self, now_ms: i64) -> &'static str {
        match self.phase(now_ms) {
            Phase::Invalid => "时钟异常",
            Phase::Missing => "缺少交易日历",
            Phase::Closed => "休市",
            Phase::Lunch => "午间休市",
            Phase::Morning | Phase::Afternoon => "交易中",
            Phase::ClosingAuction | Phase::HongKongAuction => "收盘集合竞价",
            Phase::Final => "核对收盘价",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mainland_override_cannot_replace_or_extend_hong_kong_calendar() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("exchange-calendar.json");
        std::fs::write(
            &path,
            r#"{"closed":["2026-12-28","2028-01-03"],"complete_years":[2028]}"#,
        )
        .unwrap();
        let c = Calendar::load(&path).unwrap();
        let hk = c.for_symbol("hk00700");
        assert!(!c.open(clock("15:00:00")));
        assert!(hk.open(clock("15:00:00")));
        assert!(c.open(ms("2028-01-04T11:09:00")));
        assert_eq!(hk.status(ms("2028-01-04T11:09:00")), "缺少交易日历");
        for bad in [
            r#"{"closed":[],"half_days":null}"#,
            r#"{"closed":[],"half_days":["2026-12-28"]}"#,
        ] {
            std::fs::write(&path, bad).unwrap();
            assert!(Calendar::load(&path).is_err());
        }
    }

    #[test]
    fn mixed_watch_next_open_uses_only_held_exchanges_and_their_independent_holidays() {
        let cal = Calendar::default();
        let mainland = "sz000001";
        let hk = "hk00001";
        let both = [mainland, hk];
        let holiday = ms("2026-10-02T10:00:00");
        assert!(cal.any_open(both, holiday));
        assert!(!cal.any_open([mainland], holiday));
        let day = ms("2026-12-25T10:00:00");
        assert!(cal.any_open(both, day));
        assert!(!cal.any_open([hk], day));
        let eve = ms("2026-12-24T16:15:00");
        assert_eq!(
            cal.next_open_for(both, eve),
            Some(ms("2026-12-25T09:30:00"))
        );
        assert_eq!(
            cal.next_open_for([hk], eve),
            Some(ms("2026-12-28T09:30:00"))
        );
        assert_eq!(cal.next_open_for([], eve), None);
        assert!(!cal.any_open(both, ms("2027-10-08T15:45:00")));
        assert!(cal.any_open(both, ms("2027-09-15T15:45:00")));
        assert!(!cal.any_open(both, ms("2028-05-11T10:23:00")));
    }

    #[test]
    fn hong_kong_grace_ends_at_noon_and_four_and_rejects_stale_quotes() {
        let calendars = Calendar::default();
        let hk = calendars.for_symbol("hk00001");
        for cutoff in [clock("12:00:00"), clock("16:00:00")] {
            assert_eq!(hk.last_valid_ms(cutoff - 10_000), cutoff - 1);
            assert!(hk.fresh(cutoff - 1, cutoff - 10_000));
            assert!(!hk.fresh(cutoff, cutoff - 10_000));
            assert!(!hk.fresh(cutoff - 1, cutoff));
            assert!(!hk.fresh(cutoff - 1, cutoff - 900_000));
        }
        let tick = clock("15:20:00");
        assert_eq!(hk.last_valid_ms(tick), tick + 90_000);
        assert!(!hk.fresh(tick, tick + 5001));
        assert!(hk.fresh(tick + 90_000, tick));
        assert!(!hk.fresh(tick + 90_001, tick));
    }

    #[test]
    fn hong_kong_half_days_never_reopen_in_the_afternoon_or_trigger_on_auction_prices() {
        let calendars = Calendar::default();
        let hk = calendars.for_symbol("hk00700");
        for day in [
            "2026-02-16",
            "2026-12-24",
            "2026-12-31",
            "2027-02-05",
            "2027-12-24",
            "2027-12-31",
        ] {
            let noon = ms(&format!("{day}T12:00:00"));
            assert!(hk.open(noon - 1));
            assert_eq!(hk.status(noon), "收盘集合竞价");
            assert_eq!(hk.status(noon + 10 * 60_000), "休市");
            assert!(!hk.fresh(noon, noon - 1));
            assert!(!hk.fresh(noon, noon));
            assert!(!hk.open(noon + 3_600_000));
        }
        assert_eq!(
            hk.next_open_ms(ms("2027-02-05T12:00:00")),
            Some(ms("2027-02-10T09:30:00"))
        );
        assert_eq!(hk.next_open_ms(ms("2027-12-31T12:00:00")), None);
        let close = clock("16:00:00");
        assert!(!hk.fresh(close, close));
        assert!(!hk.fresh(close, close - 1));
        assert_eq!(hk.status(close), "收盘集合竞价");
        assert_eq!(hk.status(close + 10 * 60_000), "休市");
    }

    #[test]
    fn quote_freshness_observes_the_requested_market_at_lunch_and_after_three() {
        let calendars = Calendar::default();
        let hk = calendars.for_symbol("hk00700");
        let mainland = calendars.for_symbol("sh600000");
        for clock in ["2026-12-28T11:40:00", "2026-12-28T15:30:00"] {
            let now = ms(clock);
            assert!(hk.fresh(now, now - 10_000));
            assert!(!mainland.fresh(now, now - 10_000));
        }
    }

    fn ms(s: &str) -> i64 {
        DateTime::parse_from_rfc3339(&format!("{s}+08:00"))
            .unwrap()
            .timestamp_millis()
    }

    #[test]
    fn trading_date_rolls_over_at_1600_utc_even_if_desktop_uses_another_zone() {
        let utc = DateTime::parse_from_rfc3339("2026-12-31T16:00:00Z")
            .unwrap()
            .timestamp_millis();
        assert_eq!(trading_date(utc - 1), 20261231);
        assert_eq!(trading_date(utc), 20270101);
        assert_eq!(trading_date(i64::MAX), 0);
        assert_eq!(trading_date(i64::MIN), 0);
    }

    #[test]
    fn advertised_closures_make_up_weekends_and_reopenings_are_respected() {
        let cal = Calendar::default();
        for (last_closed, first_open) in [
            ("2026-01-04", "2026-01-05"),
            ("2026-02-23", "2026-02-24"),
            ("2026-04-06", "2026-04-07"),
            ("2026-05-05", "2026-05-06"),
            ("2026-06-21", "2026-06-22"),
            ("2026-09-27", "2026-09-28"),
            ("2026-10-07", "2026-10-08"),
            ("2027-01-03", "2027-01-04"),
            ("2027-02-14", "2027-02-15"),
            ("2027-04-05", "2027-04-06"),
            ("2027-05-05", "2027-05-06"),
            ("2027-06-09", "2027-06-10"),
            ("2027-09-15", "2027-09-16"),
            ("2027-10-07", "2027-10-08"),
        ] {
            assert!(
                !cal.open(ms(&format!("{last_closed}T10:30:00"))),
                "{last_closed}"
            );
            assert!(
                cal.open(ms(&format!("{first_open}T10:30:00"))),
                "{first_open}"
            );
        }
        for day in [
            "2026-01-02",
            "2026-02-14",
            "2026-06-19",
            "2026-09-25",
            "2026-10-10",
            "2027-01-01",
            "2027-02-05",
            "2027-02-12",
            "2027-05-08",
            "2027-10-09",
        ] {
            assert!(!cal.open(ms(&format!("{day}T13:00:00"))), "{day}");
        }
        assert!(!cal.open(ms("2028-06-01T10:00:00")));
        assert_eq!(cal.status(ms("2028-06-01T10:00:00")), "缺少交易日历");
        assert!(!cal.open(i64::MAX));
    }

    #[test]
    fn local_calendar_adds_closures_and_new_years_without_reopening_holidays() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("exchange-calendar.json");
        let known = ms("2026-12-31T10:00:00");
        assert!(Calendar::load(&path).unwrap().open(known));
        // Synthetic extension for testing the format, not a published calendar.
        std::fs::write(
            &path,
            r#"{"complete_years":[2030],"closed":["2026-12-31","2030-01-01"]}"#,
        )
        .unwrap();
        let extended = Calendar::load(&path).unwrap();
        assert!(!extended.open(known));
        assert!(!extended.open(ms("2026-01-01T10:00:00")));
        assert!(!extended.open(ms("2030-01-01T10:00:00")));
        assert!(extended.open(ms("2030-01-02T10:00:00")));
        assert!(!extended.open(ms("2030-01-05T10:00:00")));
        for bad in [
            "",
            "{}",
            r#"{"unknown":[],"closed":[]}"#,
            r#"{"closed":["2027-02-29"]}"#,
            r#"{"closed":["2026-2-01"]}"#,
            r#"{"complete_years":[2030],"closed":[]}"#,
            r#"{"closed":["2030-01-01"]}"#,
            r#"{"complete_years":[2030],"closed":["2030-01-05"]}"#,
            r#"{"closed":["2026-12-31"],"closed":[]}"#,
        ] {
            std::fs::write(&path, bad).unwrap();
            assert!(Calendar::load(&path).is_err(), "{bad}");
        }
        assert!(Calendar::load(dir.path()).is_err());
    }

    fn clock(hms: &str) -> i64 {
        ms(&format!("2026-12-28T{hms}"))
    }

    #[test]
    fn scheduled_wake_skips_lunch_weekends_holidays_and_unknown_years() {
        let c = Calendar::default();
        for (now, next) in [
            ("2026-12-28T09:29:59", "2026-12-28T09:30:00"),
            ("2026-12-28T11:30:01", "2026-12-28T13:00:00"),
            ("2026-12-25T15:00:45", "2026-12-28T09:30:00"),
            ("2026-12-31T15:00:45", "2027-01-04T09:30:00"),
            ("2027-02-04T17:00:00", "2027-02-15T09:30:00"),
        ] {
            assert_eq!(c.next_open_ms(ms(now)), Some(ms(next)));
        }
        assert_eq!(c.next_open_ms(ms("2027-12-31T15:10:00")), None);
        assert_eq!(c.next_open_ms(i64::MAX), None);
    }

    #[test]
    fn preopen_lunch_and_indicative_auction_prices_cannot_trigger() {
        let cal = Calendar::default();
        for (time, poll, usable, status) in [
            ("09:25:00", false, false, "休市"),
            ("09:29:59", false, false, "休市"),
            ("09:30:00", true, true, "交易中"),
            ("11:30:00", true, true, "交易中"),
            ("11:30:01", false, false, "午间休市"),
            ("12:59:59", false, false, "午间休市"),
            ("13:00:00", true, true, "交易中"),
            ("14:56:59", true, true, "交易中"),
            ("14:57:00", true, false, "收盘集合竞价"),
            ("14:59:59", true, false, "收盘集合竞价"),
            ("15:00:00", true, true, "核对收盘价"),
            ("15:00:44", true, true, "核对收盘价"),
            ("15:00:45", false, false, "休市"),
        ] {
            let t = clock(time);
            assert_eq!(cal.status(t), status, "{time}");
            assert_eq!(cal.open(t), poll, "{time}");
            assert_eq!(cal.fresh(t, t), usable, "{time}");
        }
        for (now, tick) in [
            ("09:30:00", "09:29:59"),
            ("11:30:01", "11:30:00"),
            ("13:00:00", "12:59:59"),
            ("13:00:01", "11:30:00"),
            ("14:59:59", "15:00:00"),
            ("15:00:03", "14:59:59"),
            ("15:00:45", "15:00:00"),
        ] {
            assert!(!cal.fresh(clock(now), clock(tick)), "{now} ← {tick}");
        }
        assert!(cal.fresh(clock("15:00:44"), clock("15:00:00")));
    }

    #[test]
    fn old_future_invalid_and_closed_market_quotes_are_rejected() {
        let cal = Calendar::default();
        let t = clock("10:23:00");
        assert!(cal.fresh(t, t - 90_000));
        assert!(!cal.fresh(t, t - 90_001));
        assert!(cal.fresh(t, t + 5_000));
        assert!(!cal.fresh(t, t + 5_001));
        assert!(!cal.fresh(t, ms("2026-12-25T15:00:00")));
        assert!(!cal.fresh(i64::MAX, i64::MIN));
        assert!(!cal.fresh(i64::MIN, i64::MAX));
        for day in ["2026-12-27", "2026-10-01", "2027-06-09", "2028-06-01"] {
            let t = ms(&format!("{day}T10:23:00"));
            assert!(!cal.fresh(t, t), "{day}");
        }
    }
}
