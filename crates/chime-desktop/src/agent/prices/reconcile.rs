//! Atomically reconcile the host's research list via the normal desktop writer.
use super::{definition, parse, PriceDelta, Rule, TaskStamp, Workspace};
use chime_core::price_delta::same_target;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashSet;
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    rules: Vec<Value>,
}

fn identifier(value: &str, prefix: &str) -> bool {
    value
        .strip_prefix(prefix)
        .is_some_and(|suffix| Uuid::parse_str(suffix).is_ok_and(|id| id.to_string() == suffix))
}

fn candidate(row: Value, at: &TaskStamp) -> Result<Rule, String> {
    // Require the same narrow set of inputs for new and returning members.
    // In particular, the host cannot supply signals, receipts or editing stamps.
    const REQUIRED: [&str; 8] = [
        "id",
        "analysis_source",
        "code",
        "market_symbol",
        "direction",
        "target_price",
        "buffer_percent",
        "expires_at_ms",
    ];
    let fields = row.as_object().ok_or("需要主档参数")?;
    if !REQUIRED.iter().all(|key| fields.contains_key(*key))
        || fields.len() != REQUIRED.len() + usize::from(fields.contains_key("name"))
    {
        return Err("自动盯盘仅接受完整的主档参数".into());
    }
    let mut rule = definition(row, None, at)?;
    let code = &rule.code;
    let supported = code != "000000"
        && (chime_core::stock::is_hk_code(code)
            || chime_core::is_fund_or_etf(code)
            || ["60", "68", "00", "30", "83", "87", "88", "920"]
                .iter()
                .any(|p| code.starts_with(p)));
    if !identifier(&rule.id, "auto-")
        || !identifier(&rule.analysis_source, "research:")
        || !supported
        || rule.target_price <= 0.0
        || chime_core::format_price(rule.target_price, code).parse::<f64>() != Ok(rule.target_price)
        || rule.name.chars().any(char::is_control)
        || rule.name.len() > 512
        || rule.buffer_percent != 0.0
        || rule.expires_at_ms.is_some_and(|end| end <= at.at_ms)
    {
        return Err("主档标识、证券、目标价或有效期无效".into());
    }
    rule.auto_selected = Some(true);
    Ok(rule)
}

fn update_stamp(rule: &mut Rule, at: &TaskStamp) {
    rule.updated_at_ms = at.at_ms;
    rule.updated_by.clone_from(&at.device_id);
}

pub(super) fn apply(params: Value, w: &mut Workspace, at: &TaskStamp) -> Result<Value, String> {
    let Selection { rules } = parse(params)?;
    if rules.len() > 10 {
        return Err("自动盯盘最多 10 档".into());
    }
    let mut ids = Vec::new();
    let mut skipped = Vec::new();
    let mut seen = HashSet::new();
    let mut symbols = HashSet::new();
    let mut next = w.alerts.clone();
    for row in rules {
        let rule = candidate(row, at)?;
        if !seen.insert(rule.id.clone()) || !symbols.insert(rule.market_symbol.clone()) {
            return Err("主档标识或证券重复".into());
        }
        // A paused manual rule is still a deliberate choice. Never re-enable
        // it by creating an independent subscription to the same target.
        if w.alerts
            .iter()
            .any(|r| !r.deleted && r.auto_selected.is_none() && same_target(r, &rule))
        {
            skipped.push(rule.id);
            continue;
        }
        if let Some(previous) = next.iter_mut().find(|r| r.id == rule.id) {
            if previous.deleted || previous.auto_selected.is_none() || !same_target(previous, &rule)
            {
                skipped.push(rule.id);
                continue;
            }
            // Keep the original version and its event receipt across re-entry.
            if previous.auto_selected != Some(true)
                || previous.analysis_source != rule.analysis_source
                || previous.expires_at_ms != rule.expires_at_ms
                || previous.name != rule.name
            {
                previous.auto_selected = Some(true);
                previous.is_enabled = true;
                previous.analysis_source = rule.analysis_source;
                previous.expires_at_ms = rule.expires_at_ms;
                previous.name = rule.name;
                update_stamp(previous, at);
            }
            ids.push(rule.id);
        } else {
            ids.push(rule.id.clone());
            next.push(rule);
        }
    }
    for previous in &mut next {
        if !previous.deleted && previous.auto_selected == Some(true) && !ids.contains(&previous.id)
        {
            previous.auto_selected = Some(false);
            update_stamp(previous, at);
        }
    }
    if let Some(delta) = PriceDelta::between(&w.alerts, &next) {
        delta.apply(&mut w.alerts)?;
    }
    Ok(json!({"ids":ids,"skipped":skipped}))
}
