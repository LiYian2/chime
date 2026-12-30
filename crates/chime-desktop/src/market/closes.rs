//! Only the two latest verified daily closes per watched symbol. This file
//! never enters the journal. Missing prices or calendar years fail closed.
use super::{Calendar, Quote, Workspace};
use crate::{
    calendar::{DAY, HOUR},
    exchange::shanghai,
};
use chrono::NaiveDate;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

#[derive(Default)]
pub(super) struct Closes {
    path: Option<PathBuf>,
    prices: BTreeMap<String, BTreeMap<String, f64>>,
    dirty: bool,
    prune_at: Option<i64>,
}

impl Closes {
    pub(super) fn needs_prune(&self, now: i64) -> bool {
        self.prune_at.is_some_and(|deadline| now >= deadline)
    }
    pub(super) fn load(dir: &Path) -> Self {
        let path = dir.join("market-state.json");
        let prices = std::fs::read(&path)
            .ok()
            .and_then(|raw| serde_json::from_slice(&raw).ok())
            .unwrap_or_default();
        Self {
            path: Some(path),
            prices,
            ..Self::default()
        }
    }
    pub(super) fn retain(
        &mut self,
        workspace: &Workspace,
        active: &[String],
        cal: Option<&Calendar>,
        now: i64,
    ) {
        self.prune_at = None;
        if self.prices.is_empty() {
            return;
        }
        // A Hong Kong-only rotation or an empty list may immediately follow
        // the mainland closing print. Keep it available for a returning rule.
        let mut dormant = BTreeSet::new();
        for rule in &workspace.alerts {
            if rule.auto_selected != Some(false)
                || !rule.enabled_at(now)
                || !self.prices.contains_key(&rule.market_symbol)
            {
                continue;
            }
            dormant.insert(rule.market_symbol.as_str());
            if let Some(end) = rule.expires_at_ms {
                self.prune_at = Some(self.prune_at.map_or(end, |t| t.min(end)));
            }
        }
        let days = if dormant.is_empty() {
            None
        } else {
            let midnight = now.saturating_add(DAY - now.saturating_add(8 * HOUR).rem_euclid(DAY));
            self.prune_at = Some(self.prune_at.map_or(midnight, |t| t.min(midnight)));
            // With an incomplete calendar, never substitute a guessed date.
            shanghai(now).and_then(|t| {
                Some((
                    t.date().to_string(),
                    cal?.previous_day(t.date())?.to_string(),
                ))
            })
        };
        let old = self.prices.len();
        self.prices.retain(|symbol, series| {
            if active.binary_search(symbol).is_ok() {
                return true;
            }
            if !dormant.contains(symbol.as_str()) {
                return false;
            }
            if let Some((today, prior)) = &days {
                let count = series.len();
                series.retain(|day, _| day == today || day == prior);
                self.dirty |= count != series.len();
            }
            !series.is_empty()
        });
        self.dirty |= self.prices.len() != old;
    }
    pub(super) fn remember(&mut self, q: &Quote) {
        let Some(at) = shanghai(q.at_ms) else { return };
        self.store(q.symbol.clone(), at.date(), q.price);
    }
    pub(super) fn store(&mut self, symbol: String, day: NaiveDate, price: f64) {
        let series = self.prices.entry(symbol).or_default();
        self.dirty |= series.insert(day.to_string(), price) != Some(price);
        while series.len() > 2 {
            series.pop_first();
        }
    }
    pub(super) fn previous(&self, cal: &Calendar, symbol: &str, now: i64) -> Option<f64> {
        let day = cal.previous_day(shanghai(now)?.date())?;
        self.get(symbol, day)
    }
    pub(super) fn get(&self, symbol: &str, day: NaiveDate) -> Option<f64> {
        self.prices
            .get(symbol)?
            .get(&day.to_string())
            .copied()
            .filter(|p| p.is_finite() && *p > 0.)
    }
    pub(super) fn save(&mut self) -> std::io::Result<()> {
        if self.dirty {
            if let Some(path) = &self.path {
                chime_core::local::write_json(path, &self.prices)?;
            }
            self.dirty = false;
        }
        Ok(())
    }
}
