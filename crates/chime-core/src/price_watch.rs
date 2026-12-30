//! Alert policy for fresh trade prices. The platform checks the exchange
//! calendar and source timestamps before passing a tick to this module.
use crate::{AlertDirection, AlertRepeatPolicy, PriceSignal, PriceStage, StockAlertRecord};

const HALF_HOUR: i64 = 1_800_000;
fn shanghai_day(t: i64) -> i64 {
    t.saturating_add(28_800_000).div_euclid(86_400_000)
}

impl StockAlertRecord {
    /// A rule can still own a local reference while off the automatic list.
    /// Use active_at for polling and alerting.
    pub fn enabled_at(&self, now: i64) -> bool {
        !self.deleted && self.is_enabled && self.expires_at_ms.is_none_or(|t| now < t)
    }

    pub fn active_at(&self, now: i64) -> bool {
        self.auto_selected != Some(false) && self.enabled_at(now)
    }

    pub fn outstanding(&self, now: i64) -> bool {
        // Falling out of the list stops new signals, but never acknowledges one.
        self.enabled_at(now) && self.triggered_at_ms.is_some() && self.acknowledged_at_ms.is_none()
    }

    pub fn stage_for(&self, price: f64) -> Option<PriceStage> {
        if !price.is_finite()
            || price <= 0.0
            || !self.target_price.is_finite()
            || self.target_price <= 0.0
            || !self.buffer_percent.is_finite()
            || self.buffer_percent < 0.0
        {
            return None;
        }
        let gap = match self.direction {
            AlertDirection::BuyBelow => price - self.target_price,
            AlertDirection::SellAbove => self.target_price - price,
        };
        if gap <= 0.0 {
            return Some(PriceStage::Reached);
        }
        // Include exact decimal boundaries even after conversion to f64.
        let fraction = self.buffer_percent / 100.0;
        (fraction > 0.0 && gap / self.target_price <= fraction + 4.0 * f64::EPSILON)
            .then_some(PriceStage::Near)
    }

    /// A candidate is not a receipt. The backup can hold it during arbitration
    /// and evaluate it again against the newly merged rule before committing.
    pub fn next_signal(&self, price: f64, at: i64, source: &str, now: i64) -> Option<PriceSignal> {
        if !self.active_at(now)
            || !self.active_at(at)
            || at > now.saturating_add(5_000)
            || now.saturating_sub(at) > 90_000
            || source.is_empty()
        {
            return None;
        }
        let stage = self.stage_for(price)?;
        let mut round = 0;
        if let Some(fired) = self.triggered_at_ms {
            let previous = self.signal.as_ref();
            let observed = previous.map_or(fired, |s| s.quote_at_ms);
            if at <= observed || now <= fired {
                return None;
            }
            if self.repeat_policy == AlertRepeatPolicy::Once
                || shanghai_day(at) == shanghai_day(observed)
            {
                let escalate = self.notify_on_target
                    && stage == PriceStage::Reached
                    && previous.is_some_and(|s| s.stage == PriceStage::Near);
                if !escalate {
                    if self.repeat_policy != AlertRepeatPolicy::Every30Min
                        || self.acknowledged_at_ms.is_some()
                        || at.saturating_sub(observed) < HALF_HOUR
                        || now.saturating_sub(fired) < HALF_HOUR
                        || previous.is_some_and(|s| s.stage > stage)
                    {
                        return None;
                    }
                    round = previous.map_or(0, |s| s.round).checked_add(1)?;
                }
            }
        }
        Some(PriceSignal {
            stage,
            price,
            source: source.into(),
            quote_at_ms: at,
            round,
            review: None,
        })
    }

    pub fn trigger(&mut self, signal: PriceSignal, now: i64) {
        self.triggered_at_ms = Some(now);
        self.acknowledged_at_ms = None;
        // A backup can deliver a witnessed crossing after its peer has
        // observed a later rebound. Keep the last quote in time order, as
        // the replicated rule merge does, and the actual crossing in signal.
        if self
            .last_quote_at_ms
            .is_none_or(|last| signal.quote_at_ms > last)
        {
            self.last_price = Some(signal.price);
            self.last_quote_at_ms = Some(signal.quote_at_ms);
        }
        self.signal = Some(signal);
    }

    /// The two machines normally see different ticks and have different wall
    /// clocks. Their receipts still refer to the same logical notification.
    pub fn signal_key(&self, s: &PriceSignal) -> (i64, bool, u16) {
        let day = if self.repeat_policy == AlertRepeatPolicy::Once {
            0
        } else {
            shanghai_day(s.quote_at_ms)
        };
        (
            day,
            self.notify_on_target && s.stage == PriceStage::Reached,
            s.round,
        )
    }
}
