use super::*;
use crate::{
    calendar::{DAY, MINUTE},
    market::Role,
};
use chrono::Datelike;

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Focus {
    #[default]
    Off,
    At1450,
    At1455,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Settings {
    pub morning: bool,
    pub focus: Focus,
    pub close: bool,
    warned_year: Option<i32>,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            morning: true,
            focus: Focus::Off,
            close: true,
            warned_year: None,
        }
    }
}

pub(crate) struct Message {
    pub slot: Slot,
    pub calendar_year: Option<i32>,
    pub body: String,
}

impl Report {
    fn summary(&self, slot: Slot) -> Option<Message> {
        let body = match slot {
            Slot::Close if !self.touched.is_empty() || !self.work.is_empty() => format!(
                "触及 {} 档 · 推进 {} 件待办",
                self.touched.len(),
                self.work.len()
            ),
            Slot::Morning
                if !self.near.is_empty()
                    || !self.expiring.is_empty()
                    || !self.pending.is_empty() =>
            {
                format!(
                    "{} 档接近 · {} 档快到期 · {} 档待确认",
                    self.near.len(),
                    self.expiring.len(),
                    self.pending.len()
                )
            }
            Slot::Focus if !self.near.is_empty() || !self.pending.is_empty() => format!(
                "{} 档接近 · {} 档待确认",
                self.near.len(),
                self.pending.len()
            ),
            _ => return None,
        };
        Some(Message {
            slot,
            body,
            calendar_year: None,
        })
    }
}

#[derive(Default)]
pub(crate) struct Plan {
    pub next: Option<i64>,
    pub message: Option<Message>,
    pub fetch_reference: bool,
    pub request_sync: bool,
}
impl Plan {
    fn wake(&mut self, at: i64) {
        self.next = Some(self.next.map_or(at, |t| t.min(at)));
    }
}

// Return the last deadline unchanged on animation frames. Rebuild it on
// activity, preference changes, a clock correction or a role transition.
#[derive(PartialEq)]
struct Key {
    revision: usize,
    paused: bool,
    settings: Settings,
    role: Role,
}

#[derive(Default)]
pub(crate) struct Schedule {
    attempted: Option<(i32, i64)>,
    waiting: Option<(i32, Slot, i64)>,
    cached: Option<(Key, i64, Option<i64>)>,
}

impl Schedule {
    pub fn tick(&mut self, d: &mut Desk, m: &Market, role: Role, now: i64) -> Result<Plan, String> {
        let w = d.data();
        let key = Key {
            revision: w.journal.len(),
            paused: w.preferences.market_paused,
            settings: w.preferences.brief,
            role,
        };
        if let Some((old, from, next)) = &self.cached {
            if old == &key && now >= *from && next.is_none_or(|t| t > now) {
                return Ok(Plan {
                    next: *next,
                    ..Default::default()
                });
            }
        }
        let plan = self.evaluate(d, m, role, now)?;
        self.cached = Some((key, now, plan.next));
        Ok(plan)
    }

    fn evaluate(&mut self, d: &mut Desk, m: &Market, role: Role, now: i64) -> Result<Plan, String> {
        let mut plan = Plan::default();
        let Some(date) = day_at(now) else {
            return Ok(plan);
        };
        let Ok(cal) = m.session.as_ref() else {
            return Ok(plan);
        };
        let day = trading_date(now);
        let w = d.data();
        let settings = w.preferences.brief;
        let watch = !w.preferences.market_paused && w.alerts.iter().any(|r| r.active_at(now));
        let start = now - (now + 8 * HOUR).rem_euclid(DAY);
        if watch {
            if let Some(year) = cal
                .needs_update(date)
                .filter(|year| Some(*year) != settings.warned_year)
            {
                // Avoid a late-night calendar prompt. It is local because the two
                // computers can have different user-installed holiday files.
                if now < start + 9 * HOUR || now >= start + 20 * HOUR {
                    plan.wake(start + 9 * HOUR + if now < start + 9 * HOUR { 0 } else { DAY });
                } else {
                    d.update_at("briefing", now, |w| {
                        w.preferences.brief.warned_year = Some(year);
                        Ok(())
                    })?;
                    plan.message = Some(Message {
                        slot: Slot::Morning,
                        calendar_year: Some(year),
                        body: format!("请补齐 {year} 年休市表，缺少日历的年份会暂停盯盘"),
                    });
                    plan.wake(now + 16_000);
                    return Ok(plan);
                }
            } else {
                let y = date.year() + i32::from(date.month() == 12);
                if let Some(dec) = NaiveDate::from_ymd_opt(y, 12, 1) {
                    plan.wake(start + (dec - date).num_days() * DAY + 9 * HOUR);
                }
            }
        }
        let morning = start + 9 * HOUR + 10 * MINUTE;
        let close = start + 15 * HOUR + 5 * MINUTE;
        let focus = start
            + 14 * HOUR
            + match settings.focus {
                Focus::At1450 => 50,
                _ => 55,
            } * MINUTE;
        let auction = start + 14 * HOUR + 57 * MINUTE;
        let recap = watch
            || (w.daily.day == day && !w.daily.reached.is_empty())
            || w.tasks
                .entries
                .iter()
                .any(|entry| trading_date(entry.stamp.at_ms) == day);
        let windows = [
            (
                Slot::Morning,
                settings.morning && watch,
                morning - MINUTE,
                morning + 15 * MINUTE,
            ),
            (
                Slot::Focus,
                settings.focus != Focus::Off && watch,
                focus,
                auction,
            ),
            (
                Slot::Close,
                settings.close && recap,
                close,
                start + 17 * HOUR,
            ),
        ];
        let mut due = None;
        for (slot, on, beg, end) in windows {
            if !on {
                continue;
            }
            if cal.trading_day(date)
                && now < end
                && (day > w.daily.day || day == w.daily.day && !w.daily.delivered.contains(&slot))
            {
                if now < beg {
                    plan.wake(beg)
                } else {
                    due = Some((slot, end))
                }
            }
            if let Some(open) = cal.next_open_ms(start + DAY - 1) {
                plan.wake(open - 9 * HOUR - 30 * MINUTE + (beg - start))
            }
        }
        let Some((slot, end)) = due else {
            self.waiting = None;
            return Ok(plan);
        };
        let digest = report(d, m, slot, now)?;
        if slot == Slot::Morning {
            if digest.missing > 0 && digest.reference_day.is_some() {
                if self.attempted.is_none_or(|(old, _)| old != day) {
                    self.attempted = Some((day, now));
                    plan.fetch_reference = true;
                }
                if let Some((_, at)) = self.attempted {
                    let ready = (at + 10_000).max(morning);
                    if now < ready {
                        plan.wake(ready.min(end));
                        return Ok(plan);
                    }
                }
            }
            if now < morning {
                plan.wake(morning);
                return Ok(plan);
            }
        }
        let Some(msg) = digest.summary(slot) else {
            // A first current price may still be on its way at 14:55.
            if slot == Slot::Focus && digest.missing > 0 {
                plan.wake((now + 10_000).min(end));
            }
            return Ok(plan);
        };
        let grace = match role {
            Role::Backup => 24_000,
            Role::Connecting => 4_000,
            _ => 0,
        };
        if grace > 0 {
            let since = match self.waiting {
                Some((date, s, t)) if date == day && s == slot && t <= now => t,
                _ => {
                    self.waiting = Some((day, slot, now));
                    plan.request_sync = true;
                    now
                }
            };
            let at = (since + grace).min(end - 1_000);
            if now < at {
                plan.wake(at);
                return Ok(plan);
            }
        }
        d.update_at("briefing", now, |w| {
            w.daily.advance(day);
            w.daily.delivered.insert(slot);
            Ok(())
        })?;
        plan.message = Some(msg);
        self.waiting = None;
        Ok(plan)
    }
}
