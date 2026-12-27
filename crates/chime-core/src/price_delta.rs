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
        if rule.code.len() != 6
            || !rule.code.bytes().all(|c| c.is_ascii_digit())
            || !matches!(
                rule.market_symbol.strip_suffix(&rule.code),
                Some("sh" | "sz" | "bj")
            )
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

fn same_target(left: &Rule, right: &Rule) -> bool {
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
        && left.is_enabled == right.is_enabled
        && left.tags == right.tags
        && left.deleted == right.deleted
}

fn discard_copied_event(previous: &Rule, next: &mut Rule) {
    if !same_target(previous, next) && previous.triggered_at_ms == next.triggered_at_ms {
        next.triggered_at_ms = None;
        next.acknowledged_at_ms = None;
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
    // Rule IDs are never recycled. A fresh rule needs a new ID.
    if current.deleted {
        return;
    }
    if next.deleted {
        *current = next.clone();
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
    // Trigger time identifies the event within one target. Compare triggers
    // before looking at acknowledgment times, which may come from a slow clock.
    if obsolete_event {
        merged.triggered_at_ms = None;
        merged.acknowledged_at_ms = None;
    } else if same_target(other, &merged) {
        if other.triggered_at_ms > merged.triggered_at_ms {
            merged.triggered_at_ms = other.triggered_at_ms;
            merged.acknowledged_at_ms = other.acknowledged_at_ms;
        } else if other.triggered_at_ms == merged.triggered_at_ms {
            merged.acknowledged_at_ms = merged.acknowledged_at_ms.max(other.acknowledged_at_ms);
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
    let mut book = local.to_vec();
    let changes = incoming
        .iter()
        .cloned()
        .map(|mut r| {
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
        Ok(())
    }
}
