//! Deltas contain only changed rule IDs. Rules sharing a symbol and direction
//! can have different targets and independent notification acknowledgments.

use crate::StockAlertRecord as Rule;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PriceDelta {
    changes: Vec<Change>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    kind: Kind,
    rule: Rule,
}

fn validate<'a>(rules: impl Iterator<Item = &'a Rule>) -> Result<(), String> {
    let mut ids = HashSet::new();
    for rule in rules {
        if rule.id.trim().is_empty() || !ids.insert(&rule.id) {
            return Err("价位规则的 ID 为空或重复".into());
        }
        let exchange = rule.market_symbol.strip_suffix(&rule.code);
        if !rule.code.bytes().all(|c| c.is_ascii_digit())
            || !match exchange {
                Some("sh" | "sz" | "bj") => rule.code.len() == 6,
                Some("hk") => crate::stock::is_hk_code(&rule.code),
                _ => false,
            }
        {
            return Err("价位规则的证券代码或市场标识无效".into());
        }
        if !rule.target_price.is_finite()
            || rule.target_price <= 0.0
            || !rule.buffer_percent.is_finite()
            || rule.buffer_percent < 0.0
            || rule.last_price.is_some_and(|p| !p.is_finite() || p <= 0.0)
        {
            return Err("价位规则的目标、接近范围或报价无效".into());
        }
        if rule.acknowledged_at_ms.is_some() && rule.triggered_at_ms.is_none() {
            return Err("确认价位提醒时缺少原始触发时间".into());
        }
        if rule
            .target_version
            .as_ref()
            .is_some_and(|id| uuid::Uuid::parse_str(id).is_err())
        {
            return Err("目标价版本格式无效".into());
        }
        if rule.signal.as_ref().is_some_and(|s| {
            rule.triggered_at_ms.is_none()
                || !s.price.is_finite()
                || s.price <= 0.0
                || s.source.trim().is_empty()
                || s.source.len() > 64
                || s.source.chars().any(char::is_control)
        }) {
            return Err("行情事件缺少有效的触发记录、价格或来源".into());
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Snapshot,
    Retarget,
    Edit,
    Observation,
}

pub fn same_target(left: &Rule, right: &Rule) -> bool {
    left.code == right.code
        && left.market_symbol == right.market_symbol
        && left.direction == right.direction
        && left.target_price == right.target_price
}

fn same_details(left: &Rule, right: &Rule) -> bool {
    left.name == right.name
        && left.thesis == right.thesis
        && left.analysis_source == right.analysis_source
        && left.planned_qty == right.planned_qty
        && left.buffer_percent == right.buffer_percent
        && left.expires_at_ms == right.expires_at_ms
        && left.repeat_policy == right.repeat_policy
        && left.notify_on_target == right.notify_on_target
        && left.is_enabled == right.is_enabled
        && left.auto_selected == right.auto_selected
        && left.tags == right.tags
        && left.deleted == right.deleted
}

fn discard_copied_event(previous: &Rule, next: &mut Rule) {
    if !same_target(previous, next) && previous.triggered_at_ms == next.triggered_at_ms {
        next.triggered_at_ms = None;
        next.acknowledged_at_ms = None;
        next.signal = None;
    } else if previous.triggered_at_ms != next.triggered_at_ms
        && previous.acknowledged_at_ms == next.acknowledged_at_ms
    {
        next.acknowledged_at_ms = None;
    }
}

impl Change {
    fn new(previous: Option<&Rule>, mut rule: Rule) -> Self {
        let kind = match previous {
            None => Kind::Snapshot,
            Some(old) if !same_target(old, &rule) => Kind::Retarget,
            Some(old) if !same_details(old, &rule) => Kind::Edit,
            Some(_) => Kind::Observation,
        };
        if let Some(old) = previous {
            discard_copied_event(old, &mut rule);
        }
        Self { kind, rule }
    }

    fn obsolete_event(&self, current: &Rule) -> bool {
        // An empty A revision after A → B → A must reject triggers predating
        // its return. An observation made against that exact revision still
        // qualifies even when the observing machine runs a slow clock.
        let next = &self.rule;
        if self.kind != Kind::Snapshot
            && current.target_version == next.target_version
            && (current.target_version.is_some() || next.signal.is_some())
        {
            return false;
        }
        let observes_current = self.kind == Kind::Observation
            && current.updated_at_ms == next.updated_at_ms
            && current.updated_by == next.updated_by;
        !observes_current
            && current.triggered_at_ms.is_none()
            && same_target(current, next)
            && next
                .triggered_at_ms
                .is_some_and(|t| t < current.updated_at_ms)
    }
}

fn merge(current: &mut Rule, change: &Change) {
    let next = &change.rule;
    // Offline devices can independently allocate the same ID. A managed
    // snapshot, edit, or tombstone may never take over a manual rule.
    if current.auto_selected.is_some() != next.auto_selected.is_some() {
        if next.auto_selected.is_none() && change.kind == Kind::Snapshot {
            *current = next.clone();
        }
        return;
    }
    // Rule IDs are never recycled. A fresh rule needs a new ID.
    if current.deleted {
        return;
    }
    if next.deleted {
        *current = next.clone();
        return;
    }
    if matches!(change.kind, Kind::Observation | Kind::Edit)
        && current.target_version != next.target_version
    {
        return;
    }
    // An acknowledgment is not an edit to the rule definition, even if an
    // older client also stamped it with a newer updated_at_ms.
    let newer =
        (next.updated_at_ms, &next.updated_by) > (current.updated_at_ms, &current.updated_by);
    let obsolete_event = change.obsolete_event(current);
    let replace = match change.kind {
        Kind::Snapshot => newer && !(obsolete_event && same_details(current, next)),
        Kind::Retarget => true,
        Kind::Edit => same_target(current, next),
        Kind::Observation => {
            !obsolete_event && newer && same_target(current, next) && same_details(current, next)
        }
    };
    let (mut merged, other) = if replace {
        (next.clone(), &*current)
    } else {
        (current.clone(), next)
    };
    if other.market_symbol == merged.market_symbol
        && other.last_quote_at_ms > merged.last_quote_at_ms
    {
        merged.last_quote_at_ms = other.last_quote_at_ms;
        merged.last_price = other.last_price;
    }
    // Two sources may sample a crossing at different instants. Match native
    // events by trading day, stage and repeat number before comparing stamps.
    // A v1 producer with no signal still uses the trigger time as identity.
    if obsolete_event {
        merged.triggered_at_ms = None;
        merged.acknowledged_at_ms = None;
        merged.signal = None;
    } else if same_target(other, &merged) && other.target_version == merged.target_version {
        let (newer, same) = match (&merged.signal, &other.signal) {
            (Some(a), Some(b)) => {
                let x = merged.signal_key(a);
                let y = merged.signal_key(b);
                // On concurrent, equivalent alerts retain the first delivery.
                // An acknowledgment of either copy silences the other.
                (
                    y > x
                        || (x == y
                            && (other.triggered_at_ms, b.quote_at_ms, &b.source)
                                < (merged.triggered_at_ms, a.quote_at_ms, &a.source)),
                    // A half-hour repeat is still the same alert. Acknowledging
                    // any reminder in that series silences the whole series.
                    (x.0, x.1) == (y.0, y.1),
                )
            }
            _ => (
                other.triggered_at_ms > merged.triggered_at_ms
                    || (other.triggered_at_ms == merged.triggered_at_ms
                        && merged.signal.is_none()
                        && other.signal.is_some()),
                other.triggered_at_ms == merged.triggered_at_ms,
            ),
        };
        let ack = merged.acknowledged_at_ms.max(other.acknowledged_at_ms);
        // Either observer may hold the previous close. Preserve that warning
        // without changing the canonical notification or its acknowledgment.
        let review = merged
            .signal
            .iter()
            .chain(&other.signal)
            .filter_map(|s| s.review)
            .max();
        if newer {
            merged.triggered_at_ms = other.triggered_at_ms;
            merged.acknowledged_at_ms = other.acknowledged_at_ms;
            merged.signal.clone_from(&other.signal);
        }
        if same {
            merged.acknowledged_at_ms = ack;
            if let Some(signal) = &mut merged.signal {
                signal.review = review;
            }
        }
    }
    if change.kind == Kind::Snapshot {
        discard_copied_event(current, &mut merged);
    }
    *current = merged;
}

/// Merge a v1 snapshot without interpreting absent rules as deletions.
/// Only the rule definition uses its writer stamp. Event acknowledgments and
/// observations have their own timestamps.
pub fn merge_import(local: &[Rule], incoming: &[Rule]) -> Result<Vec<Rule>, String> {
    let existing: HashMap<_, _> = local.iter().map(|r| (&r.id, r)).collect();
    if incoming.iter().any(|r| {
        r.auto_selected.is_some()
            || existing
                .get(&r.id)
                .is_some_and(|old| old.auto_selected.is_some())
    }) {
        return Err("旧版文件不能创建或修改自动盯盘".into());
    }
    let mut book = local.to_vec();
    let changes = incoming
        .iter()
        .cloned()
        .map(|mut r| {
            if let Some(prev) = existing.get(&r.id) {
                if r.target_version.is_none() && same_target(prev, &r) {
                    r.target_version.clone_from(&prev.target_version);
                }
            }
            // Legacy producers can accidentally copy a previous receipt. A
            // v1 import must date its acknowledgment at or after its trigger.
            // The native journal carries the acknowledgment on a causal edit.
            if r.acknowledged_at_ms < r.triggered_at_ms {
                r.acknowledged_at_ms = None;
            }
            Change::new(None, r)
        })
        .collect();
    PriceDelta { changes }.apply(&mut book)?;
    Ok(book)
}

// A manual rule, even a paused one, owns the target. Resolve this during
// replay as well: either peer may have added the manual rule while offline.
fn prefer_manual(book: &mut [Rule], first_new: usize, changes: &[Change]) {
    let manual: Vec<_> = book
        .iter()
        .enumerate()
        .filter_map(|(i, r)| (!r.deleted && r.auto_selected.is_none()).then_some(i))
        .collect();
    if manual.is_empty() {
        return;
    }
    for i in 0..book.len() {
        let auto = &book[i];
        if auto.deleted || auto.auto_selected.is_none() {
            continue;
        }
        let Some(j) = manual
            .iter()
            .copied()
            .find(|&j| same_target(auto, &book[j]))
        else {
            continue;
        };
        let [auto, pinned] = book
            .get_disjoint_mut([i, j])
            .expect("manual and automatic are distinct");
        // The pin and the delivery may have raced offline. Transfer the
        // receipt at handoff, or if that actual delivery replays later.
        // A rank update alone can never alter an existing manual rule.
        let pin = j >= first_new && auto.is_enabled;
        let late_delivery = !auto.is_enabled
            && changes.iter().any(|change| {
                change.kind == Kind::Observation
                    && change.rule.id == auto.id
                    && change.rule.signal.is_some()
                    && change.rule.triggered_at_ms == auto.triggered_at_ms
            });
        if (pin || late_delivery)
            && pinned.triggered_at_ms.is_none()
            && auto.triggered_at_ms.is_some()
        {
            pinned.triggered_at_ms = auto.triggered_at_ms;
            pinned.acknowledged_at_ms = auto.acknowledged_at_ms;
            pinned.signal.clone_from(&auto.signal);
            pinned.last_price = auto.last_price;
            pinned.last_quote_at_ms = auto.last_quote_at_ms;
        }
        // A receipt on either peer can race the handoff. Only the exact
        // transferred event shares its acknowledgment across the two IDs.
        if auto.signal.is_some()
            && auto.signal == pinned.signal
            && auto.triggered_at_ms == pinned.triggered_at_ms
        {
            let ack = auto.acknowledged_at_ms.max(pinned.acknowledged_at_ms);
            auto.acknowledged_at_ms = ack;
            pinned.acknowledged_at_ms = ack;
        }
        auto.auto_selected = Some(false);
        auto.is_enabled = false;
    }
}

impl PriceDelta {
    pub fn between(before: &[Rule], after: &[Rule]) -> Option<Self> {
        let mut old: HashMap<_, _> = before.iter().map(|r| (&r.id, r)).collect();
        let mut changes = Vec::new();
        for rule in after {
            let previous = old.remove(&rule.id);
            if previous != Some(rule) {
                changes.push(Change::new(previous, rule.clone()));
            }
        }
        for removed in before
            .iter()
            .filter(|r| !r.deleted && old.contains_key(&r.id))
        {
            let mut tombstone = removed.clone();
            tombstone.deleted = true;
            changes.push(Change::new(Some(removed), tombstone));
        }
        (!changes.is_empty()).then_some(Self { changes })
    }

    pub fn apply(&self, book: &mut Vec<Rule>) -> Result<(), String> {
        validate(book.iter())?;
        validate(self.changes.iter().map(|c| &c.rule))?;
        let first_new = book.len();
        let positions: HashMap<_, _> = book
            .iter()
            .enumerate()
            .map(|(i, r)| (r.id.clone(), i))
            .collect();
        for change in &self.changes {
            let next = &change.rule;
            if let Some(&i) = positions.get(&next.id) {
                merge(&mut book[i], change);
            } else {
                book.push(next.clone());
            }
        }
        prefer_manual(book, first_new, &self.changes);
        Ok(())
    }
}
