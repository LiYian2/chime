//! Each desktop observes the exchange. Only actual price alerts cross the wire.
//! The UI is the sole journal writer. HTTPS and timeouts run on a worker.
use crate::{
    background::Background,
    calendar::MINUTE,
    exchange::Calendar,
    quotes::{self, Quote},
    workspace::{Desk, Workspace},
};
use chime_core::{format_price, PriceReview, PriceSignal, PriceStage, StockAlertRecord as Rule};
mod closes;
mod reference;
use closes::Closes;
use cpui::Waker;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
};

const PERIOD: i64 = 10_000;
// One whole polling period, a provider fallback, and a sync round trip.
const GRACE: i64 = 24_000;
pub const SYSTEM_ID: &str = "chime-price";
pub const REVIEW: &str = "疑似除权/异常波动，请核对目标价";

fn review(q: &Quote, close: Option<f64>) -> Option<PriceReview> {
    let changed = |a: f64, b: f64, tolerance: f64| (a - b).abs() / b + 1e-12 >= tolerance;
    if let (Some(previous), Some(close)) = (q.previous_close, close) {
        if changed(previous, close, 0.01) {
            return Some(PriceReview::ReferenceShift);
        }
    }
    let previous = q.previous_close.or(close)?;
    if changed(q.open, previous, 0.05) {
        Some(PriceReview::OpeningGap)
    } else if changed(q.price, previous, 0.05) {
        Some(PriceReview::LargeMove)
    } else {
        None
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Role {
    Local,
    Connecting,
    Primary,
    Backup,
}

#[derive(Clone)]
struct Candidate {
    symbol: String,
    direction: chime_core::AlertDirection,
    target: f64,
    version: Option<String>,
    witnessed: PriceSignal,
    review_only: bool,
    seen: i64,
}
impl Candidate {
    fn eligible(&self, rule: &Rule, session: &Calendar, now: i64) -> bool {
        rule.market_symbol == self.symbol
            && self.version == rule.target_version
            && self.direction == rule.direction
            && self.target == rule.target_price
            && session.fresh(now, self.witnessed.quote_at_ms)
            && rule.active_at(now)
            && rule.active_at(self.witnessed.quote_at_ms)
    }

    // A stronger warning can arrive while waiting for the peer or just
    // after its receipt. Only corroborate the same live notification.
    fn supplement(&self, rule: &Rule, session: &Calendar, now: i64) -> Option<PriceReview> {
        let old = rule.signal.as_ref()?;
        let q = &self.witnessed;
        let reason = q.review?;
        (q.review > old.review
            && self.eligible(rule, session, now)
            && session.fresh(now, old.quote_at_ms)
            && rule.stage_for(q.price) == Some(q.stage)
            && rule.signal_key(q) == rule.signal_key(old))
        .then_some(reason)
    }

    fn valid(&self, rule: &Rule, session: &Calendar, now: i64) -> Option<PriceSignal> {
        let q = &self.witnessed;
        if self.review_only || !self.eligible(rule, session, now) {
            return None;
        }
        if let Some(mut signal) = rule.next_signal(q.price, q.quote_at_ms, &q.source, now) {
            signal.review = q.review;
            return Some(signal);
        }
        // A pending crossing can predate the peer's first observation of
        // the rebound. Only upgrade a crossing witnessed before that receipt
        // arrived. A newly received out-of-order quote cannot enter pending.
        let previous = rule.signal.as_ref()?;
        (rule.notify_on_target
            && previous.stage == PriceStage::Near
            && q.stage == PriceStage::Reached
            && q.round == 0
            && crate::exchange::trading_date(q.quote_at_ms)
                == crate::exchange::trading_date(previous.quote_at_ms)
            && rule.triggered_at_ms.is_some())
        .then(|| q.clone())
    }
    fn due(&self, rule: &Rule, session: &Calendar, role: Role, now: i64) -> i64 {
        let target = match role {
            Role::Local | Role::Primary => now,
            Role::Connecting => self.seen.saturating_add(4_000),
            Role::Backup => self.seen.saturating_add(GRACE),
        };
        // Shorten arbitration near lunch, expiry, market close or the end
        // of a quote's lifetime. Revalidate after waking in every case.
        let last = session
            .last_valid_ms(self.witnessed.quote_at_ms)
            .min(rule.expires_at_ms.unwrap_or(i64::MAX));
        // A near receipt arriving at this very millisecond must not share
        // its acknowledgment key with a pending upgrade.
        target.min(last.saturating_sub(1_000)).max(
            rule.triggered_at_ms
                .map_or(i64::MIN, |fired| fired.saturating_add(1)),
        )
    }
}

#[derive(Default)]
struct Book {
    pending: BTreeMap<String, Candidate>,
    closes: Closes,
    seen: crate::briefing::Daily,
}

/// One notification represents all levels in a batch, but each price level
/// keeps an independent acknowledgment in the panel and in the journal.
#[derive(Debug, Clone, PartialEq)]
pub struct Delivery {
    pub ids: Vec<String>,
    pub title: String,
    pub body: String,
}
impl Delivery {
    fn new(hits: &[(&Rule, PriceSignal)]) -> Self {
        let amount = |r: &Rule, price| {
            let value = format_price(price, &r.code);
            if r.market_symbol.starts_with("hk") {
                format!("HKD {value}")
            } else {
                value
            }
        };
        let mut labels = Vec::new();
        let mut ids = Vec::new();
        for (r, s) in hits {
            ids.push(r.id.clone());
            if s.review.is_some() {
                labels.push(format!(
                    "{} 现价 {} · 目标 {}",
                    r.code,
                    amount(r, s.price),
                    amount(r, r.target_price)
                ));
                continue;
            }
            let stage = match s.stage {
                PriceStage::Near => "接近",
                PriceStage::Reached if s.price == r.target_price => "已到",
                PriceStage::Reached => "越过",
            };
            labels.push(format!(
                "{} {} {}",
                r.code,
                stage,
                amount(r, r.target_price)
            ));
        }
        let title = if hits.iter().any(|(_, s)| s.review.is_some()) {
            REVIEW.into()
        } else if labels.len() == 1 {
            let (r, s) = &hits[0];
            format!(
                "{}  ·  {}",
                if r.name.is_empty() { &r.code } else { &r.name },
                amount(r, s.price)
            )
        } else {
            format!("{} 档价位提醒", labels.len())
        };
        let mut body = labels
            .iter()
            .take(3)
            .cloned()
            .collect::<Vec<_>>()
            .join("  ·  ");
        if labels.len() > 3 {
            body.push_str(&format!("  另有 {} 档", labels.len() - 3));
        }
        Self { ids, title, body }
    }
}

impl Book {
    fn observe(&mut self, w: &Workspace, session: &Calendar, q: &Quote, now: i64) {
        let session = session.for_symbol(&q.symbol);
        if session.final_print(q.at_ms) && q.at_ms <= now.saturating_add(5000) {
            self.closes.remember(q);
        }
        if !session.fresh(now, q.at_ms) {
            return;
        }
        let reason = review(q, self.closes.previous(session, &q.symbol, now));
        for r in w.alerts.iter().filter(|r| r.market_symbol == q.symbol) {
            if r.active_at(now)
                && r.active_at(q.at_ms)
                && r.stage_for(q.price) == Some(PriceStage::Reached)
            {
                self.seen.observe(
                    &w.daily,
                    crate::exchange::trading_date(q.at_ms),
                    r,
                    reason.is_some(),
                );
            }
            let candidate = |witnessed, review_only| Candidate {
                symbol: q.symbol.clone(),
                target: r.target_price,
                version: r.target_version.clone(),
                direction: r.direction,
                witnessed,
                review_only,
                seen: now,
            };
            let Some(signal) = r.next_signal(q.price, q.at_ms, &q.source, now) else {
                // Retain a witnessed first crossing even if it was brief.
                // A repeat, on the other hand, needs continued proximity.
                if self.pending.get(&r.id).is_some_and(|p| {
                    q.at_ms >= p.witnessed.quote_at_ms
                        && p.valid(r, session, now).is_some_and(|s| s.round > 0)
                }) {
                    self.pending.remove(&r.id);
                }
                if let Some(old) = r.signal.as_ref().filter(|s| reason > s.review) {
                    if let Some(stage) = r.stage_for(q.price) {
                        let evidence = candidate(
                            PriceSignal {
                                stage,
                                price: q.price,
                                source: q.source.clone(),
                                quote_at_ms: q.at_ms,
                                round: old.round,
                                review: reason,
                            },
                            true,
                        );
                        let priority = self.pending.get(&r.id).is_some_and(|p| {
                            p.valid(r, session, now).is_some()
                                || p.supplement(r, session, now) >= reason
                        });
                        if !priority && evidence.supplement(r, session, now).is_some() {
                            self.pending.insert(r.id.clone(), evidence);
                        }
                    }
                }
                continue;
            };
            let mut next = candidate(
                PriceSignal {
                    review: reason,
                    ..signal
                },
                false,
            );
            if let Some(prev) = self.pending.get(&r.id) {
                if let Some(older) = prev.valid(r, session, now) {
                    if older.stage > next.witnessed.stage || q.at_ms <= prev.witnessed.quote_at_ms {
                        continue;
                    }
                    next.seen = prev.seen;
                    next.witnessed.review = reason.max(prev.witnessed.review);
                }
            }
            self.pending.insert(r.id.clone(), next);
        }
    }
    fn settle(
        &mut self,
        desk: &mut Desk,
        session: &Calendar,
        role: Role,
        now: i64,
    ) -> Result<(Option<Delivery>, Option<i64>), String> {
        let marks = !self.seen.reached.is_empty();
        if self.pending.is_empty() && !marks {
            return Ok((None, None));
        }
        let mut wake = None;
        let mut ready = Vec::new();
        let mut reviews = BTreeMap::new();
        let lookup: BTreeMap<_, _> = desk
            .data()
            .alerts
            .iter()
            .map(|r| (r.id.as_str(), r))
            .collect();
        self.pending.retain(|id, p| {
            let session = session.for_symbol(&p.symbol);
            let Some(&r) = lookup.get(id.as_str()) else {
                return false;
            };
            let Some(signal) = p.valid(r, session, now) else {
                if let Some(reason) = p.supplement(r, session, now) {
                    reviews.insert(id.clone(), reason);
                    return true;
                }
                return false;
            };
            let at = p.due(r, session, role, now);
            if at <= now {
                ready.push((r, signal));
            } else {
                wake = Some(wake.map_or(at, |a: i64| a.min(at)));
            }
            true
        });
        if ready.is_empty() && reviews.is_empty() && !marks {
            return Ok((None, wake));
        }
        let notice = (!ready.is_empty()).then(|| Delivery::new(&ready));
        let mut fired: BTreeMap<_, _> = ready.into_iter().map(|(r, s)| (r.id.clone(), s)).collect();
        desk.update_at("market", now, |w| {
            if marks {
                w.daily.merge(&self.seen)?;
            }
            for r in &mut w.alerts {
                if let Some(signal) = fired.remove(&r.id) {
                    r.trigger(signal, now);
                } else if let (Some(reason), Some(signal)) = (reviews.get(&r.id), &mut r.signal) {
                    signal.review = Some(*reason);
                }
            }
            Ok(())
        })?;
        self.seen = Default::default();
        for id in reviews.keys() {
            self.pending.remove(id);
        }
        if let Some(n) = &notice {
            for id in &n.ids {
                self.pending.remove(id);
            }
        }
        Ok((notice, wake))
    }
}

struct Batch {
    symbols: Vec<String>,
    result: Result<Vec<Quote>, String>,
}
type Mailbox = Receiver<Batch>;

fn fetch_async(symbols: Vec<String>, session: Calendar, wake: Waker) -> Result<Mailbox, String> {
    let (tx, rx) = mpsc::channel();
    thread::Builder::new()
        .name("chime-quotes".into())
        .spawn(move || {
            // A dropped receiver cancels further batches. One slow source cannot
            // block the event loop or the synchronization/CLI worker.
            for batch in symbols.chunks(50) {
                let msg = Batch {
                    symbols: batch.to_vec(),
                    result: quotes::fetch(batch, &session),
                };
                if tx.send(msg).is_err() {
                    return;
                }
                wake.wake();
            }
            drop(tx);
            wake.wake();
        })
        .map_err(|_| "行情线程无法启动")?;
    Ok(rx)
}

pub fn calendar(dir: &Path) -> Result<Calendar, String> {
    Calendar::load(&dir.join("exchange-calendar.json"))
}
fn symbols(w: &Workspace, now: i64) -> Vec<String> {
    w.alerts
        .iter()
        .filter(|r| r.active_at(now))
        .map(|r| r.market_symbol.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// A slow feed or a backoff in one market must not miss a crossing in
/// the other. Only nonempty groups ever start a worker.
#[derive(Default)]
struct Poll {
    symbols: Vec<String>,
    worker: Option<Mailbox>,
    next: i64,
    failures: u32,
    error: Option<String>,
}

impl Poll {
    fn set_symbols(&mut self, symbols: Vec<String>, missing: &mut BTreeSet<String>) {
        if self.symbols != symbols {
            for symbol in &self.symbols {
                missing.remove(symbol);
            }
            *self = Self {
                symbols,
                ..Default::default()
            };
        }
    }

    fn pause(&mut self) {
        self.worker = None;
        self.next = 0;
        self.failures = 0;
        self.error = None;
    }

    fn receive(
        &mut self,
        cal: &Calendar,
        now: i64,
        missing: &mut BTreeSet<String>,
        mut accept: impl FnMut(Quote),
    ) -> bool {
        let mut received = false;
        while let Some(rx) = &self.worker {
            match rx.try_recv() {
                Ok(reply) => {
                    received = true;
                    missing.extend(reply.symbols);
                    match reply.result {
                        Err(e) => self.error = Some(e),
                        Ok(quotes) => {
                            for q in quotes {
                                if self.symbols.binary_search(&q.symbol).is_ok() {
                                    missing.remove(&q.symbol);
                                    accept(q);
                                }
                            }
                        }
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.worker = None;
                    if self.symbols.iter().all(|s| missing.contains(s)) {
                        self.failures = (self.failures + 1).min(3);
                        self.next =
                            cal.retry_deadline(now, (PERIOD << self.failures).min(MINUTE), PERIOD);
                    } else {
                        self.failures = 0;
                    }
                }
            }
        }
        received
    }
}

pub struct Market {
    pub session: Result<Calendar, String>,
    book: Book,
    mainland: Poll,
    hong_kong: Poll,
    reference: Option<reference::Job>,
    watch: Vec<String>,
    known_revision: Option<usize>,
    expires: Option<i64>,
    retry: i64,
    pub missing: BTreeSet<String>,
    pub error: Option<String>,
    pub checked: Option<i64>,
    manual: bool,
    pub notice: Option<Delivery>,
}
impl Market {
    pub fn new(dir: &Path) -> Self {
        Self {
            session: calendar(dir),
            book: Book {
                closes: Closes::load(dir),
                ..Default::default()
            },
            mainland: Poll::default(),
            hong_kong: Poll::default(),
            reference: None,
            watch: Vec::new(),
            known_revision: None,
            expires: None,
            retry: 0,
            error: None,
            checked: None,
            missing: BTreeSet::new(),
            manual: false,
            notice: None,
        }
    }
    pub fn loading(&self) -> bool {
        self.mainland.worker.is_some() || self.hong_kong.worker.is_some() || self.manual
    }

    pub(crate) fn close_on(&self, symbol: &str, day: chrono::NaiveDate) -> Option<f64> {
        self.book.closes.get(symbol, day)
    }
    pub fn refresh(&mut self) {
        self.manual = self.session.is_ok();
    }
    pub fn status(&self, now: i64) -> &'static str {
        let Ok(session) = self.session.as_ref() else {
            return "日历异常";
        };
        let Some(symbol) = self.hong_kong.symbols.first() else {
            return session.status(now);
        };
        let hk = session.for_symbol(symbol);
        if self.mainland.symbols.is_empty() {
            return hk.status(now);
        }
        match (session.open(now), hk.open(now)) {
            (false, true) => "港股交易中",
            (true, false) if session.status(now) == "交易中" => "内地交易中",
            (true, true) if session.status(now) == "收盘集合竞价" => "内地竞价 · 港股交易中",
            _ => session.status(now),
        }
    }
    pub fn fresh(&self, now: i64, at: i64) -> bool {
        self.session.as_ref().is_ok_and(|c| c.fresh(now, at))
    }
    pub fn fresh_for(&self, symbol: &str, now: i64, at: i64) -> bool {
        if symbol.starts_with("hk") {
            self.session
                .as_ref()
                .is_ok_and(|c| c.for_symbol(symbol).fresh(now, at))
        } else {
            self.fresh(now, at)
        }
    }

    /// Returns the next wakeup even when the pet and the main window are hidden.
    pub fn tick(
        &mut self,
        desk: &mut Desk,
        sync: &mut Background,
        wake: Waker,
        now: i64,
    ) -> (Option<Delivery>, Option<i64>) {
        self.tick_with(desk, sync, wake, now, fetch_async)
    }

    fn tick_with(
        &mut self,
        desk: &mut Desk,
        sync: &mut Background,
        wake: Waker,
        now: i64,
        mut request: impl FnMut(Vec<String>, Calendar, Waker) -> Result<Mailbox, String>,
    ) -> (Option<Delivery>, Option<i64>) {
        let paused = desk.data().preferences.market_paused;
        // UI frames are much more frequent than changes to the watch list.
        // Avoid cloning and sorting all symbols while typing or dragging.
        let revision = desk.data().journal.len();
        let revised =
            self.known_revision != Some(revision) || self.expires.is_some_and(|t| t <= now);
        if revised {
            let symbols = symbols(desk.data(), now);
            self.known_revision = Some(revision);
            self.expires = desk
                .data()
                .alerts
                .iter()
                .filter(|r| r.active_at(now))
                .filter_map(|r| r.expires_at_ms)
                .min();
            if self.watch != symbols {
                self.watch = symbols;
                let (hk, mainland) = self
                    .watch
                    .iter()
                    .cloned()
                    .partition(|s| s.starts_with("hk"));
                self.mainland.set_symbols(mainland, &mut self.missing);
                self.hong_kong.set_symbols(hk, &mut self.missing);
                self.error = None;
                self.checked = None;
                desk.quotes
                    .retain(|s, _| self.watch.binary_search(s).is_ok());
            }
        }
        // Recheck local references on an ordinary tick. A dormant rule must
        // never schedule a quote, a wake-up or a premarket request.
        if revised || self.book.closes.needs_prune(now) {
            self.book
                .closes
                .retain(desk.data(), &self.watch, self.session.as_ref().ok(), now);
            if self.book.closes.save().is_err() {
                self.error = Some("本机收盘参考未能保存".into());
            }
        }
        if paused || self.watch.is_empty() {
            self.mainland.pause();
            self.hong_kong.pause();
            self.book.pending.clear();
            self.manual = false;
            self.error = None;
            self.missing.clear();
            return (None, None);
        }
        let Ok(session) = self.session.as_ref() else {
            return (None, None);
        };
        let was_waiting = !self.book.pending.is_empty();
        let manual = std::mem::take(&mut self.manual);
        let mut next = self.expires.unwrap_or(i64::MAX);
        let mut open = false;
        let mut changed = false;
        for poll in [&mut self.mainland, &mut self.hong_kong] {
            let Some(symbol) = poll.symbols.first() else {
                continue;
            };
            let cal = session.for_symbol(symbol);
            let trading = cal.open(now);
            open |= trading;
            if poll.receive(cal, now, &mut self.missing, |q| {
                if desk.quotes.get(&q.symbol).is_some_and(|old| {
                    old.at_ms > q.at_ms && (cal.fresh(now, old.at_ms) || !cal.fresh(now, q.at_ms))
                }) {
                    return;
                }
                self.book.observe(desk.data(), session, &q, now);
                desk.quotes.insert(q.symbol.clone(), q);
            }) {
                self.checked = Some(now);
                changed = true;
            }
            if poll.worker.is_none() && (manual || (trading && poll.next <= now)) {
                changed = true;
                poll.error = None;
                // A retry isn't a quote. Clear a missing flag only when that
                // symbol is actually returned, never on request initiation.
                poll.next = now + PERIOD;
                match request(poll.symbols.clone(), cal.clone(), wake.clone()) {
                    Ok(rx) => poll.worker = Some(rx),
                    Err(e) => {
                        poll.error = Some(e);
                        poll.next = cal.retry_deadline(now, MINUTE, PERIOD);
                    }
                }
            }
            if trading {
                next = next.min(if poll.worker.is_some() && poll.next <= now {
                    now + PERIOD
                } else {
                    poll.next
                });
            }
        }
        if changed {
            self.error = self
                .mainland
                .error
                .as_ref()
                .or(self.hong_kong.error.as_ref())
                .cloned();
            if self.book.closes.save().is_err() {
                self.error = Some("本机收盘参考未能保存".into());
            }
        }
        if !open {
            self.book.pending.clear();
            let next = session
                .next_open_for(self.watch.iter().map(String::as_str), now)
                .into_iter()
                .chain(self.expires)
                .min();
            return (None, next);
        }
        let role = sync.market_role(desk, now);
        if !was_waiting
            && !self.book.pending.is_empty()
            && matches!(role, Role::Backup | Role::Connecting)
        {
            sync.refresh();
        }
        if self.retry > now {
            return (None, Some(next.min(self.retry)));
        }
        match self.book.settle(desk, session, role, now) {
            Ok((notice, deadline)) => (notice, Some(deadline.map_or(next, |d| next.min(d)))),
            Err(e) => {
                self.error = Some(format!("价位提醒未保存，将重试。{e}"));
                self.retry = now + 5_000;
                (None, Some(self.retry))
            }
        }
    }
}

#[cfg(test)]
mod tests;
