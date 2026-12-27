//! Exchange-clock digests. Reading one cannot change a rule, initiate a fetch
//! or acknowledge a pending alert. Only the desktop schedules deliveries.
mod schedule;
pub(crate) use schedule::{Focus, Message, Schedule, Settings};
#[cfg(test)]
mod tests;
use crate::exchange::trading_date;
use crate::{calendar::HOUR, exchange::shanghai, market::Market, workspace::Desk};
use chime_core::tasks::{Activity, TaskBook};
use chime_core::{format_price, AlertDirection, StockAlertRecord as Rule};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

// These slots and references use the mainland calendar. In particular
// 15:05 is not a Hong Kong market close. HK signals still go to the normal
// notification and acknowledgment ledger throughout their own session.
fn in_digest(rule: &Rule) -> bool {
    !rule.market_symbol.starts_with("hk")
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, PartialOrd, Ord, Hash)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Slot {
    Morning,
    Focus,
    Close,
}

/// Grow-only within the trading day. A near notification can silence an
/// eventual target crossing, so keep the latter independently of delivery.
/// Only the rule's level and review flag cross the wire, never a price stream.
#[derive(Clone, Default, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Daily {
    pub day: i32,
    pub reached: BTreeMap<String, bool>,
    pub delivered: BTreeSet<Slot>,
}
impl Daily {
    pub fn advance(&mut self, day: i32) {
        if self.day < day {
            *self = Self {
                day,
                ..Default::default()
            };
        }
    }
    pub fn difference(&self, before: &Self) -> Option<Self> {
        if self.day != before.day {
            return Some(self.clone());
        }
        if self == before {
            return None;
        }
        let mut next = self.clone();
        next.reached.retain(|k, v| before.reached.get(k) != Some(v));
        next.delivered
            .retain(|slot| !before.delivered.contains(slot));
        Some(next)
    }
    pub fn merge(&mut self, new: &Self) -> Result<(), String> {
        if NaiveDate::from_ymd_opt(
            new.day / 10000,
            ((new.day / 100) % 100) as u32,
            (new.day % 100) as u32,
        )
        .is_none()
            || new
                .reached
                .keys()
                .any(|s| s.is_empty() || s.len() > 512 || s.chars().any(char::is_control))
        {
            return Err("微简报日期或档位无效".into());
        }
        self.advance(new.day);
        if self.day == new.day {
            for (key, flag) in &new.reached {
                *self.reached.entry(key.clone()).or_default() |= flag;
            }
            self.delivered.extend(&new.delivered);
        }
        Ok(())
    }
    pub fn observe(&mut self, previous: &Self, day: i32, rule: &Rule, suspect: bool) {
        if !in_digest(rule) {
            return;
        }
        let label = level(rule);
        if previous.day == day
            && previous
                .reached
                .get(&label)
                .is_some_and(|old| *old || !suspect)
        {
            return;
        }
        self.advance(day);
        if self.day == day {
            *self.reached.entry(label).or_default() |= suspect;
        }
    }
}

#[derive(Default, Debug, Serialize)]
pub(crate) struct Report {
    pub day: String,
    pub reference_day: Option<String>,
    pub trading_day: bool,
    pub near: Vec<String>,
    pub expiring: Vec<String>,
    pub pending: Vec<String>,
    pub missing: usize,
    pub touched: Vec<String>,
    pub work: Vec<String>,
}

fn progress(book: &TaskBook, day: i32, now: i64) -> Vec<String> {
    #[derive(Default)]
    struct Task<'a> {
        title: &'a str,
        done: bool,
        steps: BTreeMap<&'a str, &'a str>,
        position: Option<&'a str>,
        answered: bool,
    }
    let mut tasks = BTreeMap::<&str, Task>::new();
    for entry in book
        .entries
        .iter()
        .filter(|e| e.stamp.at_ms <= now && trading_date(e.stamp.at_ms) == day)
    {
        let t = tasks.entry(&entry.todo_id).or_default();
        t.title = &entry.todo_title;
        match &entry.kind {
            Activity::TodoCompleted(done) => t.done = *done,
            Activity::StepCompleted(done) => {
                if let Some(id) = entry.step_id.as_deref() {
                    if *done {
                        t.steps
                            .insert(id, entry.step_title.as_deref().unwrap_or("完成步骤"));
                    } else {
                        t.steps.remove(id);
                    }
                }
            }
            Activity::Progress(p) => {
                if !p.position.is_empty() {
                    t.position = Some(&p.position)
                } else {
                    t.position.get_or_insert("已记进度");
                }
            }
            Activity::Answer { .. } => t.answered = true,
        }
    }
    tasks
        .into_values()
        .filter_map(|t| {
            let mut facts = Vec::new();
            if t.done {
                facts.push("已完成".to_owned());
            }
            facts.extend(t.steps.values().map(|name| format!("✓ {name}")));
            if let Some(place) = t.position {
                facts.push(place.to_owned());
            }
            if t.answered {
                facts.push("已解答问题".into())
            }
            (!facts.is_empty()).then(|| format!("{}   ·   {}", t.title, facts.join("、")))
        })
        .collect()
}

fn level(rule: &Rule) -> String {
    let direction = match rule.direction {
        AlertDirection::BuyBelow => "≤",
        AlertDirection::SellAbove => "≥",
    };
    format!(
        "{} {} {}",
        rule.code,
        direction,
        format_price(rule.target_price, &rule.code)
    )
}

fn day_at(ms: i64) -> Option<NaiveDate> {
    Some(shanghai(ms)?.date())
}
fn clock(ms: i64) -> String {
    shanghai(ms)
        .map(|t| t.format("%m-%d %H:%M").to_string())
        .unwrap_or_else(|| "时间未知".into())
}

pub(crate) fn report(desk: &Desk, market: &Market, slot: Slot, now: i64) -> Result<Report, String> {
    let cal = market.session.as_ref().map_err(Clone::clone)?;
    let day = day_at(now).ok_or("本机时间异常")?;
    let previous = cal.previous_day(day);
    let mut result = Report {
        day: day.to_string(),
        reference_day: previous.map(|d| d.to_string()),
        trading_day: cal.trading_day(day),
        ..Default::default()
    };
    let mut near = Vec::new();
    let w = desk.data();
    if slot == Slot::Close {
        let today = trading_date(now);
        result.work = progress(&w.tasks, today, now);
        let mut touched = BTreeMap::new();
        if w.daily.day == today {
            touched.clone_from(&w.daily.reached);
        }
        for r in w.alerts.iter().filter(|r| in_digest(r)) {
            if let Some(s) = r.signal.as_ref().filter(|s| {
                s.stage == chime_core::PriceStage::Reached
                    && trading_date(s.quote_at_ms) == today
                    && s.quote_at_ms <= now
            }) {
                *touched.entry(level(r)).or_default() |= s.review.is_some();
            }
        }
        result.touched = touched
            .into_iter()
            .map(|(label, review)| {
                if review {
                    format!("{label}   ·   请核对目标价")
                } else {
                    label
                }
            })
            .collect();
        return Ok(result);
    }
    for r in w.alerts.iter().filter(|r| r.active_at(now) && in_digest(r)) {
        let price = match slot {
            Slot::Morning => previous.and_then(|d| market.close_on(&r.market_symbol, d)),
            Slot::Focus => desk
                .quotes
                .get(&r.market_symbol)
                .filter(|q| {
                    !w.preferences.market_paused
                        && !market.missing.contains(&r.market_symbol)
                        && market.fresh_for(&r.market_symbol, now, q.at_ms)
                })
                .map(|q| q.price),
            Slot::Close => continue,
        };
        if let Some(price) = price {
            let gap = (price - r.target_price).abs() / r.target_price;
            if gap + 4. * f64::EPSILON < 0.03 {
                near.push((
                    gap,
                    format!(
                        "{}   ·   {}   ·   距目标 {:.2}%",
                        level(r),
                        format_price(price, &r.code),
                        gap * 100.
                    ),
                ));
            }
        } else {
            result.missing += 1;
        }
        if let Some(end) = r
            .expires_at_ms
            .filter(|ms| ms.saturating_sub(now) <= 72 * HOUR)
        {
            result
                .expiring
                .push(format!("{}   ·   {} 到期", level(r), clock(end)));
        }
        if let Some(fired) = r.triggered_at_ms.filter(|_| r.outstanding(now)) {
            let quote_day = day_at(r.signal.as_ref().map_or(fired, |s| s.quote_at_ms));
            if slot == Slot::Focus || previous.is_some() && previous == quote_day {
                result
                    .pending
                    .push(format!("{}   ·   {} 触发", level(r), clock(fired)));
            }
        }
    }
    near.sort_by(|a, b| a.0.total_cmp(&b.0));
    result.near = near.into_iter().map(|(_, text)| text).collect();
    Ok(result)
}

pub(crate) fn read(desk: &Desk, params: Value, now: i64) -> Result<Value, String> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Query {
        slot: Slot,
    }
    let query: Query =
        serde_json::from_value(params).map_err(|_| "请用 slot 指定 morning、focus 或 close")?;
    let market = Market::new(desk.path().parent().ok_or("无法读取行情目录")?);
    Ok(json!(report(desk, &market, query.slot, now)?))
}
