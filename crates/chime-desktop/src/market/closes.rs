//! Only the two latest verified daily closes per watched symbol. This file
//! never enters the journal. Missing prices or calendar years fail closed.
use super::{Calendar, Quote};
use crate::exchange::shanghai;
use chrono::NaiveDate;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

#[derive(Default)]
pub(super) struct Closes {
    path: Option<PathBuf>,
    prices: BTreeMap<String, BTreeMap<String, f64>>,
    dirty: bool,
}

impl Closes {
    pub(super) fn has_data(&self) -> bool {
        !self.prices.is_empty()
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
            dirty: false,
        }
    }
    pub(super) fn retain(&mut self, symbols: &[String]) {
        let old = self.prices.len();
        self.prices
            .retain(|symbol, _| symbols.binary_search(symbol).is_ok());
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
