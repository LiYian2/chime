//! Snapshot endpoints may keep updating well after 15:00. Fill missing
//! premarket references from dated daily bars on a separate worker. This
//! path has no access to Book::observe, pending alerts, or the live cache.
use super::*;
use crate::exchange::shanghai;
use chrono::{NaiveDate, Timelike};
use std::time::{Duration, Instant};

pub(super) struct Job {
    day: NaiveDate,
    result: Receiver<Vec<(String, f64)>>,
    // Dropping the sender cancels the worker between requests.
    _cancel: mpsc::Sender<()>,
    revision: usize,
}

impl Market {
    fn reference_day(&self, d: &Desk, now: i64) -> Option<NaiveDate> {
        let prefs = &d.data().preferences;
        let cal = self.session.as_ref().ok()?;
        let t = shanghai(now)?;
        if !prefs.brief.morning
            || prefs.market_paused
            || t.hour() != 9
            || !(9..25).contains(&t.minute())
            || !cal.trading_day(t.date())
        {
            return None;
        }
        cal.previous_day(t.date())
    }

    pub(super) fn reference_request(&self, d: &Desk, now: i64) -> Option<(NaiveDate, Vec<String>)> {
        let day = self.reference_day(d, now)?;
        let mut pending = symbols(d.data(), now);
        pending.retain(|symbol| !symbol.starts_with("hk") && self.close_on(symbol, day).is_none());
        (!pending.is_empty()).then_some((day, pending))
    }

    pub(crate) fn request_reference(&mut self, d: &Desk, now: i64, wake: Waker) {
        let Some((day, pending)) = self.reference_request(d, now) else {
            return;
        };
        let (tx, result) = mpsc::channel();
        let (stop, cancel) = mpsc::channel();
        // One bounded pass per session. Start at 09:09 normally, or wait
        // up to ten seconds if the computer woke during the digest window.
        let limit = if shanghai(now).is_some_and(|t| t.minute() == 9) {
            (60_000 - now.rem_euclid(MINUTE)).clamp(10_000, 50_000)
        } else {
            10_000
        };
        // Reserve the last five seconds for the final in-flight HTTP timeout.
        let deadline = Instant::now() + Duration::from_millis(limit as u64 - 5_000);
        let task = thread::Builder::new()
            .name("chime-daily-close".into())
            .spawn(move || {
                let mut values = Vec::new();
                for (index, symbol) in pending.into_iter().enumerate() {
                    let pause = if index == 0 {
                        Duration::ZERO
                    } else {
                        Duration::from_millis(150)
                    };
                    if !matches!(
                        cancel.recv_timeout(pause),
                        Err(mpsc::RecvTimeoutError::Timeout)
                    ) || Instant::now() >= deadline
                    {
                        break;
                    }
                    if let Some(price) = quotes::fetch_close(&symbol, day) {
                        values.push((symbol, price))
                    }
                }
                if tx.send(values).is_ok() {
                    wake.wake();
                }
            });
        if task.is_ok() {
            self.reference = Some(Job {
                day,
                result,
                _cancel: stop,
                revision: d.data().journal.len(),
            });
        } else {
            self.error = Some("盘前收盘参考未能补查".into());
        }
    }

    pub(crate) fn poll_reference(&mut self, d: &Desk, now: i64) -> Result<(), String> {
        let Some(job) = self.reference.as_ref() else {
            return Ok(());
        };
        let day = job.day;
        if self.reference_day(d, now) != Some(day) {
            self.reference = None;
            return Ok(());
        }
        let changed = job.revision != d.data().journal.len();
        match job.result.try_recv() {
            Ok(bars) => {
                self.reference = None;
                self.save_references(d, now, day, bars)
                    .map_err(|_| "本机收盘参考未能保存".to_owned())?;
            }
            Err(TryRecvError::Empty) if !changed || self.watch == symbols(d.data(), now) => {
                if let Some(active) = self.reference.as_mut() {
                    active.revision = d.data().journal.len()
                }
            }
            _ => self.reference = None,
        }
        Ok(())
    }

    pub(super) fn save_references(
        &mut self,
        d: &Desk,
        now: i64,
        day: NaiveDate,
        bars: Vec<(String, f64)>,
    ) -> std::io::Result<()> {
        let Some((prior, missing)) = self.reference_request(d, now) else {
            return Ok(());
        };
        if day != prior {
            return Ok(());
        }
        for (symbol, price) in bars {
            if price.is_finite() && price > 0. && missing.binary_search(&symbol).is_ok() {
                self.book.closes.store(symbol, day, price);
            }
        }
        self.book.closes.save()
    }
}
