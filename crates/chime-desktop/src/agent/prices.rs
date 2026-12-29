use super::parse;
use crate::{
    market::Market,
    workspace::{Desk, Workspace},
};
use chime_core::{price_delta::PriceDelta, tasks::TaskStamp, StockAlertRecord as Rule};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

mod reconcile;

pub(super) const OPS: &[(&str, bool, &str)] = &[
    ("price.sessions", false, "只读查询沪深北和香港的交易时段及下次开市，不启动同步。无参数"),
    ("price.quote", false, "联网查询至多 50 个沪深北六位或港股五位代码，传入 codes 数组。只读，不会触发提醒"),
    ("price.refresh", false, "请求运行中的桌面端刷新启用的价位报价，合并在途查询。无参数"),
    ("price.list", false, "列出价位规则。可选 code、include_dormant（含离榜记录）、include_deleted（含离榜及已删除记录）"),
    ("price.get", false, "读取一条价位规则，传入 id"),
    ("price.add", true, "新增价位，传入 code、direction、target_price，可选 id 和更新支持的字段"),
    ("price.add_many", true, "一次新增 1 至 24 个档位，rules 数组中每项为 price.add 的参数。任一冲突则全部取消"),
    ("price.reconcile", true, "主机按最新研究主档更新 0 至 10 档自动盯盘。传入 rules，手动档位优先"),
    ("price.delete", true, "删除价位规则，传入 id，保留删除记录"),
    ("price.ack", true, "确认提醒，传入 id 和 expected_triggered_at_ms，取自当前 triggered_at_ms"),
    ("price.update", true, "传入 id，按需更新 code、market_symbol、direction、target_price、name、buffer_percent、planned_qty、thesis、tags、analysis_source、expires_at_ms、repeat_policy、notify_on_target、is_enabled"),
];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Id {
    id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Filter {
    code: Option<String>,
    #[serde(default)]
    include_deleted: bool,
    #[serde(default)]
    include_dormant: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Acknowledge {
    id: String,
    expected_triggered_at_ms: i64,
}

fn symbol(code: &str) -> Result<String, String> {
    if !chime_core::stock::is_hk_code(code)
        && (code.len() != 6 || !code.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err("code 需要沪深北六位代码或以 0 开头的五位港股代码".into());
    }
    Ok(chime_core::normalize_symbol(code))
}

fn find<'a>(w: &'a Workspace, id: &str) -> Result<&'a Rule, String> {
    w.alerts
        .iter()
        .find(|r| !r.deleted && r.id == id)
        .ok_or_else(|| "价位规则不存在或已删除".into())
}

pub(super) fn read(action: &str, params: Value, w: &Workspace) -> Result<Value, String> {
    if !params.is_object() {
        return Err("请输入价位参数对象".into());
    }
    match action {
        "price.list" => {
            if let Some(code) = params.get("code") {
                symbol(code.as_str().ok_or("请使用证券代码字符串")?)?;
            }
            let Filter {
                code,
                include_deleted,
                include_dormant,
            } = parse(params)?;
            let now = crate::calendar::now_ms();
            Ok(json!(w
                .alerts
                .iter()
                .filter(|r| (include_deleted || !r.deleted)
                    && (include_deleted
                        || include_dormant
                        || r.auto_selected != Some(false)
                        || r.outstanding(now))
                    && code.as_ref().is_none_or(|c| r.code == *c))
                .collect::<Vec<_>>()))
        }
        "price.get" => {
            let Id { id } = parse(params)?;
            Ok(json!(find(w, &id)?))
        }
        _ => Err("未知价位查询".into()),
    }
}

// Native serde defaults on create. A patch may clear expires_at_ms with null,
// but cannot change receipts, observations, or authorship.
fn definition(params: Value, old: Option<&Rule>, at: &TaskStamp) -> Result<Rule, String> {
    let Value::Object(mut fields) = params else {
        return Err("请输入价位参数对象".into());
    };
    for key in fields.keys() {
        if !matches!(
            key.as_str(),
            "id" | "code"
                | "market_symbol"
                | "direction"
                | "target_price"
                | "name"
                | "buffer_percent"
                | "planned_qty"
                | "thesis"
                | "tags"
                | "analysis_source"
                | "expires_at_ms"
                | "repeat_policy"
                | "notify_on_target"
                | "is_enabled"
        ) {
            return Err(format!("价位参数不支持写入 {key}"));
        }
    }
    for key in ["direction", "repeat_policy"] {
        if fields.get(key).is_some_and(|v| !v.is_string()) {
            return Err(format!("{key} 必须是字符串"));
        }
    }
    if old.is_some() && fields.len() == 1 {
        return Err("请指定至少一项要修改的字段".into());
    }
    if let Some(code) = fields.get("code") {
        let market = symbol(code.as_str().ok_or("请使用证券代码字符串")?)?;
        fields.entry("market_symbol").or_insert(json!(market));
    }
    let changes_market = fields.contains_key("market_symbol");
    let mut candidate = old.map_or_else(
        || {
            json!({
                "id": Uuid::new_v4().to_string(),
                "updated_at_ms": at.at_ms,
                "updated_by": at.device_id
            })
        },
        |r| json!(r),
    );
    for (key, value) in fields {
        candidate[key] = value;
    }
    let mut rule: Rule = parse(candidate)?;
    if changes_market && rule.market_symbol != symbol(&rule.code)? {
        return Err("market_symbol 与证券代码不匹配".into());
    }
    if rule
        .expires_at_ms
        .is_some_and(|t| chrono::DateTime::from_timestamp_millis(t).is_none())
    {
        return Err("expires_at_ms 超出日期范围".into());
    }
    if let Some(previous) = old.filter(|r| **r != rule) {
        rule.updated_at_ms = at.at_ms;
        rule.updated_by.clone_from(&at.device_id);
        if rule.market_symbol != previous.market_symbol {
            rule.last_quote_at_ms = None;
            rule.last_price = None;
        }
    }
    Ok(rule)
}

pub(crate) fn write(
    action: &str,
    params: Value,
    w: &mut Workspace,
    at: &TaskStamp,
) -> Result<Value, String> {
    if !params.is_object() {
        return Err("请输入价位参数对象".into());
    }
    if action == "price.reconcile" {
        return reconcile::apply(params, w, at);
    }
    if action == "price.add_many" {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Batch {
            rules: Vec<Value>,
        }
        let Batch { rules } = parse(params)?;
        if !(1..=24).contains(&rules.len()) {
            return Err("请一次选择 1 至 24 个档位".into());
        }
        let mut additions = Vec::with_capacity(rules.len());
        for row in rules {
            let rule = definition(row, None, at)?;
            if rule.id.trim().is_empty()
                || rule.id.chars().any(char::is_control)
                || w.alerts.iter().chain(&additions).any(|r| r.id == rule.id)
            {
                return Err("价位规则 ID 无效或已被使用".into());
            }
            if w.alerts.iter().chain(&additions).any(|r| {
                !r.deleted
                    && r.auto_selected.is_none()
                    && chime_core::price_delta::same_target(r, &rule)
            }) {
                return Err("已有同证券、方向和目标价的档位，请核对后重选".into());
            }
            additions.push(rule);
        }
        // Publish one delta, never a series of individually visible writes.
        let ids: Vec<_> = additions.iter().map(|r| &r.id).collect();
        PriceDelta::between(&[], &additions)
            .ok_or("缺少新增档位")?
            .apply(&mut w.alerts)?;
        return Ok(json!({"ids":ids}));
    }
    let (old, rule) = match action {
        "price.add" => {
            let rule = definition(params, None, at)?;
            if rule.id.trim().is_empty()
                || rule.id.chars().any(char::is_control)
                || w.alerts.iter().any(|r| r.id == rule.id)
            {
                return Err("价位规则 ID 无效或已被使用".into());
            }
            (None, rule)
        }
        "price.update" => {
            let id = params
                .get("id")
                .and_then(Value::as_str)
                .ok_or("请传入价位规则 id")?;
            let previous = find(w, id)?;
            if previous.auto_selected.is_some() {
                return Err("自动盯盘由研究主档维护，请另加手动档位或删除自动档".into());
            }
            (Some(previous), definition(params, Some(previous), at)?)
        }
        "price.delete" => {
            let Id { id } = parse(params)?;
            let previous = find(w, &id)?;
            let mut rule = previous.clone();
            rule.deleted = true;
            if rule.auto_selected.is_some() {
                rule.auto_selected = Some(false);
            }
            rule.updated_at_ms = at.at_ms;
            rule.updated_by.clone_from(&at.device_id);
            (Some(previous), rule)
        }
        "price.ack" => {
            let event: Acknowledge = parse(params)?;
            let previous = find(w, &event.id)?;
            if !previous.outstanding(at.at_ms)
                || previous.triggered_at_ms != Some(event.expected_triggered_at_ms)
            {
                return Err("没有匹配的待确认提醒，请重新读取价位规则".into());
            }
            let mut rule = previous.clone();
            rule.acknowledged_at_ms = Some(at.at_ms);
            (Some(previous), rule)
        }
        _ => return Err("未知价位操作".into()),
    };
    let id = rule.id.clone();
    // Apply the same native delta locally as on the peer, in particular when
    // changing a target must invalidate its copied trigger and receipt.
    let before = old.map(std::slice::from_ref).unwrap_or_default();
    if let Some(delta) = PriceDelta::between(before, &[rule]) {
        delta.apply(&mut w.alerts)?;
    }
    Ok(json!({"id":id}))
}

/// Overlay a volatile, timestamped observation without changing the price
/// that produced the last alert (kept in signal).
pub(super) fn overlay(
    out: &mut Value,
    quotes: &std::collections::BTreeMap<String, crate::quotes::Quote>,
) {
    let one = |r: &mut Value| {
        if let Some(q) = r["market_symbol"].as_str().and_then(|s| quotes.get(s)) {
            if r["last_quote_at_ms"]
                .as_i64()
                .is_none_or(|old| q.at_ms >= old)
            {
                r["last_price"] = json!(q.price);
                r["last_quote_at_ms"] = json!(q.at_ms);
                r["quote_source"] = json!(q.source);
                if r["name"] == "" {
                    r["name"] = json!(q.name);
                }
            }
        }
    };
    match out.as_array_mut() {
        Some(rows) => rows.iter_mut().for_each(one),
        None => one(out),
    }
}

/// Only the owner of the desktop session has an active quote worker. A
/// standalone CLI can still return the last receipt, even in trading hours.
pub(crate) fn monitor(desk: &Desk, session: Option<&Market>, now: i64) -> Value {
    let Some(market) = session else {
        return json!({"state":"stopped"});
    };
    let data = desk.data();
    let symbols = || {
        data.alerts
            .iter()
            .filter(|r| r.active_at(now))
            .map(|r| r.market_symbol.as_str())
    };
    let state = if data.preferences.market_paused {
        "paused"
    } else if !data.alerts.iter().any(|r| r.active_at(now)) {
        "idle"
    } else if let Ok(calendar) = &market.session {
        if calendar.any_open(symbols(), now) {
            "active"
        } else {
            "closed"
        }
    } else {
        "unavailable"
    };
    let next = if state == "closed" {
        market
            .session
            .as_ref()
            .ok()
            .and_then(|c| c.next_open_for(symbols(), now))
    } else {
        None
    };
    let mut observations = serde_json::Map::new();
    if matches!(state, "active" | "closed") {
        if let Ok(calendar) = &market.session {
            for (symbol, q) in &desk.quotes {
                if !market.missing.contains(symbol) {
                    let status = quote_state(calendar.for_symbol(symbol), now, q.at_ms);
                    observations.insert(symbol.clone(), json!(status));
                }
            }
        }
    }
    json!({
        "state": state, "loading": market.loading(), "market": market.status(now), "checked_at_ms": market.checked,
        "quote_states": observations,
        "next_open_ms": next, "server_ms": now,
        "missing": market.missing, "error": market.error.is_some(),
    })
}

// Derive the public state from the same venue calendar that admits an alert.
// A timestamp outside this session can be informative without being actionable.
pub(crate) fn quote_state(cal: &crate::exchange::Calendar, now: i64, tick: i64) -> &'static str {
    if cal.fresh(now, tick) {
        return "live";
    }
    if cal.open(now) {
        return if (90_001..=20 * crate::calendar::MINUTE).contains(&now.saturating_sub(tick))
            && cal.fresh(tick, tick)
        {
            "delayed"
        } else {
            "stale"
        };
    }
    if cal.recent_close(now, tick) {
        "closed"
    } else {
        "stale"
    }
}

/// Invoked by the requesting CLI process, never by the desktop writer.
pub(super) fn lookup(params: Value, dir: &std::path::Path) -> Result<Value, super::Error> {
    use super::Error;
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Query {
        codes: Vec<String>,
    }
    let input: Query = parse(params).map_err(Error::invalid)?;
    if !(1..=50).contains(&input.codes.len()) {
        return Err(Error::invalid("请提供 1 至 50 个证券代码"));
    }
    let symbols = input
        .codes
        .iter()
        .map(|c| symbol(c))
        .collect::<Result<Vec<_>, _>>()
        .map_err(Error::invalid)?;
    let cal = crate::market::calendar(dir).map_err(|e| Error::new("calendar", e))?;
    let quotes = crate::quotes::fetch(&symbols, &cal).map_err(|e| Error::new("quotes", e))?;
    let now = crate::calendar::now_ms();
    let missing = symbols
        .iter()
        .filter(|s| !quotes.iter().any(|q| q.symbol == **s))
        .collect::<Vec<_>>();
    let results = quotes
        .iter()
        .map(|q| {
            let mut row = json!(q);
            let venue = cal.for_symbol(&q.symbol);
            let fresh = venue.fresh(now, q.at_ms);
            row["fresh"] = json!(fresh);
            row["market"] = json!(venue.status(now));
            row["currency"] = json!(if q.symbol.starts_with("hk") {
                "HKD"
            } else {
                "CNY"
            });
            row["state"] = json!(quote_state(venue, now, q.at_ms));
            row["valid_until_ms"] = json!(fresh.then(|| venue.last_valid_ms(q.at_ms)));
            row["next_open_ms"] = json!((!venue.open(now))
                .then(|| venue.next_open_ms(now))
                .flatten());
            row["trading_date"] = json!(crate::exchange::trading_date(q.at_ms));
            row
        })
        .collect::<Vec<_>>();
    let hk = symbols.iter().any(|s| s.starts_with("hk"));
    let mainland = symbols.iter().any(|s| !s.starts_with("hk"));
    let market = if hk && mainland {
        format!(
            "沪深北 {} · 港股 {}",
            cal.status(now),
            cal.for_symbol("hk").status(now)
        )
    } else {
        cal.for_symbol(&symbols[0]).status(now).to_owned()
    };
    Ok(
        json!({"ok":true,"action":"price.quote","result":results,"version":null,
        "changed":false,"audit_id":null,"replayed":false,"sync":{"state":"local"},
        "checked_at_ms":now,"market":market,"missing":missing}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::stamp;

    fn local(time: &str) -> i64 {
        chrono::DateTime::parse_from_rfc3339(&format!("{time}+08:00"))
            .unwrap()
            .timestamp_millis()
    }

    #[test]
    fn lunch_snapshot_must_belong_to_the_recent_morning_close() {
        let calendar = crate::exchange::Calendar::default();
        let now = local("2026-12-28T12:20:00");
        for (symbol, close) in [("sh510300", "11:30:00"), ("hk00700", "12:00:00")] {
            let venue = calendar.for_symbol(symbol);
            let close = local(&format!("2026-12-28T{close}"));
            for at in [close - 90_000, close - 1000, close, close + 3000] {
                assert_eq!(quote_state(venue, now, at), "closed", "{symbol} {at}");
            }
            for at in [
                local("2026-12-28T09:31:00"),
                close - 90_001,
                close + 10 * 60_000,
                local("2026-12-28T12:20:01"),
            ] {
                assert_eq!(quote_state(venue, now, at), "stale", "{symbol} {at}");
            }
        }
    }

    #[test]
    fn mainland_snapshot_accepts_recent_close_publication_but_rejects_early_or_unrelated_ticks() {
        let cal = crate::exchange::Calendar::default();
        for now in [
            "2026-12-25T17:00:00",
            "2026-12-26T10:00:00",
            "2026-12-28T09:29:59",
        ] {
            for time in ["15:00:00", "15:01:00", "15:10:00", "17:00:00"] {
                let tick = local(&format!("2026-12-25T{time}"));
                assert_eq!(
                    quote_state(&cal, local(now), tick),
                    "closed",
                    "{now} {time}"
                );
                assert!(!cal.fresh(local(now), tick));
            }
            for time in ["09:31:00", "11:30:00", "14:56:59", "14:59:59", "17:00:01"] {
                let tick = local(&format!("2026-12-25T{time}"));
                assert_eq!(quote_state(&cal, local(now), tick), "stale", "{now} {time}");
            }
        }
        for (now, tick) in [
            ("2027-01-01T10:10:00", "2026-12-30T15:00:00"),
            ("2026-12-28T09:29:59", "2026-12-28T09:20:00"),
            ("2028-01-01T12:00:00", "2027-12-31T15:00:00"),
            ("2026-12-25T15:01:00", "2026-12-25T15:01:01"),
            ("2026-12-25T16:14:59", "2026-12-25T16:15:00"),
            ("2026-12-28T17:00:00", "2026-12-25T16:15:00"),
        ] {
            assert_eq!(
                quote_state(&cal, local(now), local(tick)),
                "stale",
                "{now} {tick}"
            );
        }
        assert_eq!(
            quote_state(
                &cal,
                local("2027-01-01T10:00:00"),
                local("2026-12-31T15:10:00")
            ),
            "closed"
        );
    }

    #[test]
    fn mainland_provider_publication_times_are_display_only_even_on_the_next_market_morning() {
        let cal = crate::exchange::Calendar::default();
        let before_open = local("2026-12-28T09:29:59");
        let open = local("2026-12-28T09:30:00");
        let preferred = crate::quotes::quote_preference(&cal, || before_open);
        // Rounded to the minute, these are publication times seen on the
        // two mainland feeds. Late publication is not another live trade.
        for (symbol, times) in [
            ("bj920001", ["15:30:00", "15:32:00"]),
            ("sh510300", ["15:34:00", "16:14:00"]),
            ("sz000001", ["15:36:00", "16:15:00"]),
        ] {
            let venue = cal.for_symbol(symbol);
            for time in times {
                let tick = local(&format!("2026-12-25T{time}"));
                assert_eq!(quote_state(venue, tick, tick), "closed", "{symbol} {time}");
                assert!(!venue.fresh(tick, tick));
                assert!(!venue.final_print(tick));
                assert!(preferred(symbol, tick));
                assert_eq!(quote_state(venue, before_open, tick), "closed");
                assert_eq!(quote_state(venue, open, tick), "stale");
            }
        }
    }

    #[test]
    fn hong_kong_snapshot_checks_the_half_or_full_trading_day_of_the_observation() {
        let calendar = crate::exchange::Calendar::default();
        let hk = calendar.for_symbol("hk00700");
        let minute = crate::calendar::MINUTE;
        for (end, next) in [
            ("2026-12-24T12:00:00", "2026-12-28T09:18:00"),
            ("2026-12-28T16:00:00", "2026-12-29T09:18:00"),
        ] {
            let cutoff = local(end);
            for now in [cutoff + 12 * minute, local(next)] {
                for at in [
                    cutoff - 1000,
                    cutoff,
                    cutoff + 8 * minute + 50_000,
                    cutoff + 10 * minute,
                ] {
                    assert_eq!(quote_state(hk, now, at), "closed", "{end} {now} {at}");
                    assert!(!hk.fresh(now, at));
                }
                for at in [
                    cutoff - 15 * minute,
                    cutoff + 5 * minute,
                    cutoff + 12 * minute,
                ] {
                    assert_eq!(quote_state(hk, now, at), "stale", "{end} {now} {at}");
                }
            }
        }
        for (now, tick) in [
            ("2026-12-24T17:00:00", "2026-12-24T16:08:50"),
            ("2026-12-25T17:00:00", "2026-12-25T16:08:50"),
            ("2026-12-28T16:30:00", "2026-12-28T11:59:59"),
            ("2026-12-28T16:03:00", "2026-12-28T16:03:00"),
            ("2028-01-01T12:00:00", "2027-12-31T12:08:50"),
        ] {
            assert_eq!(
                quote_state(hk, local(now), local(tick)),
                "stale",
                "{now} {tick}"
            );
        }
    }

    #[test]
    fn a_request_crossing_the_open_does_not_skip_the_backup_based_on_yesterdays_price() {
        let cal = crate::exchange::Calendar::default();
        let clock = std::cell::Cell::new(local("2026-12-28T09:29:59"));
        let usable = crate::quotes::quote_preference(&cal, || clock.get());
        let close = local("2026-12-25T15:10:00");
        assert!(usable("sz000001", close));
        assert!(!usable("bj920001", local("2026-12-25T09:31:00")));
        assert!(!usable("sh510300", local("2026-12-28T09:20:00")));
        assert!(!usable("hk00700", local("2026-12-24T11:59:59")));
        clock.set(local("2026-12-28T09:30:02"));
        assert!(!usable("sz000001", close));
        for symbol in ["sh510300", "hk00700"] {
            assert!(usable(symbol, clock.get() - 1000));
        }
        clock.set(local("2026-12-28T10:00:00"));
        let delayed = clock.get() - 15 * crate::calendar::MINUTE;
        assert!(!usable("hk00700", delayed));
        assert_eq!(
            quote_state(cal.for_symbol("hk00700"), clock.get(), delayed),
            "delayed"
        );
    }

    fn level() -> Value {
        json!({"id":"A","code":"510300","direction":"buy_below","target_price":3.99})
    }

    fn assert_replay(replay: &mut Vec<Rule>, w: &Workspace) {
        PriceDelta::between(replay, &w.alerts)
            .unwrap()
            .apply(replay)
            .unwrap();
        assert_eq!(*replay, w.alerts);
    }

    #[test]
    fn a_code_can_have_multiple_levels_with_distinct_ids() {
        let mut w = Workspace::default();
        let at = stamp(100, "mac");
        assert_eq!(write("price.add", level(), &mut w, &at).unwrap()["id"], "A");
        let second = write(
            "price.add",
            json!({"code":"510300","direction":"buy_below","target_price":3.85}),
            &mut w,
            &at,
        )
        .unwrap();
        assert!(Uuid::parse_str(second["id"].as_str().unwrap()).is_ok());
        let prices = read("price.list", json!({"code":"510300"}), &w).unwrap();
        assert_eq!(prices.as_array().unwrap().len(), 2);
        let item = read("price.get", second, &w).unwrap();
        assert_eq!(item["market_symbol"], "sh510300");
        assert_eq!(item["target_price"], 3.85);
        assert_eq!(item["updated_at_ms"], 100);
        assert_eq!(item["updated_by"], "mac");
    }

    #[test]
    fn requests_reject_unknown_fields_invalid_codes_and_synthetic_observations() {
        let mut w = Workspace::default();
        let at = stamp(100, "mac");
        for invalid in [
            json!({"id":" "}),
            json!({"code":159000}),
            json!({"code":"123"}),
            json!({"market_symbol":"sz510300"}),
            json!({"market_symbol":"sh510310"}),
            json!({"direction":"up"}),
            json!({"direction":{"buy_below":null}}),
            json!({"repeat_policy":{"once":null}}),
            json!({"buffer_percent":-1}),
            json!({"target_price":0}),
            json!({"is_enabled":"true"}),
            json!({"updated_by":"other"}),
            json!({"triggered_at_ms":1}),
            json!({"last_price":4}),
            json!({"deleted":true}),
            json!({"oops":true}),
        ] {
            let mut args = level();
            args.as_object_mut()
                .unwrap()
                .extend(invalid.as_object().unwrap().clone());
            assert!(
                write("price.add", args.clone(), &mut w, &at).is_err(),
                "{args}"
            );
        }
        assert!(w.alerts.is_empty());
        write("price.add", level(), &mut w, &at).unwrap();
        assert!(write("price.add", level(), &mut w, &at).is_err());
        for invalid in [
            json!({"code":null}),
            json!({"code":"sh510300"}),
            json!({"typo":true}),
            json!([]),
        ] {
            assert!(read("price.list", invalid, &w).is_err());
        }
        assert!(read("price.get", json!({"id":"A","typo":true}), &w).is_err());
    }

    #[test]
    fn patch_is_partial_preserves_event_on_note_and_clears_it_on_retarget() {
        let mut w = Workspace::default();
        write("price.add", level(), &mut w, &stamp(100, "mac")).unwrap();
        let a = &mut w.alerts[0];
        a.last_price = Some(4.);
        a.last_quote_at_ms = Some(110);
        a.triggered_at_ms = Some(110);
        a.acknowledged_at_ms = Some(120);
        let mut replay = w.alerts.clone();
        let at = stamp(130, "linux");
        for invalid in [
            json!({"id":"A"}),
            json!({"id":"A","code":"159915","market_symbol":"sh510300"}),
            json!({"id":"A","target_price":-1}),
            json!({"id":"A","last_price":42}),
            json!({"id":"A","expires_at_ms":i64::MAX}),
        ] {
            assert!(write("price.update", invalid, &mut w, &at).is_err());
        }
        assert_eq!(w.alerts, replay);
        let edit = json!({"id":"A","name":"示例","expires_at_ms":500});
        write("price.update", edit.clone(), &mut w, &at).unwrap();
        assert_eq!(w.alerts[0].acknowledged_at_ms, Some(120));
        assert_eq!(w.alerts[0].updated_by, "linux");
        assert_replay(&mut replay, &w);
        write("price.update", edit, &mut w, &stamp(140, "mac")).unwrap();
        assert_eq!(w.alerts, replay);
        write(
            "price.update",
            json!({"id":"A","target_price":3.80,"expires_at_ms":null}),
            &mut w,
            &stamp(150, "mac"),
        )
        .unwrap();
        assert_eq!(w.alerts[0].expires_at_ms, None);
        assert_eq!(w.alerts[0].triggered_at_ms, None);
        assert_eq!(w.alerts[0].acknowledged_at_ms, None);
        assert_eq!(w.alerts[0].last_price, Some(4.));
        assert_replay(&mut replay, &w);
        write(
            "price.update",
            json!({"id":"A","code":"159915"}),
            &mut w,
            &stamp(160, "mac"),
        )
        .unwrap();
        assert_eq!(w.alerts[0].last_price, None);
        assert_eq!(w.alerts[0].last_quote_at_ms, None);
        assert_eq!(w.alerts[0].market_symbol, "sz159915");
        assert_replay(&mut replay, &w);
    }

    #[test]
    fn acknowledgments_match_one_pending_event_and_leave_the_rule_stamp_alone() {
        let mut w = Workspace::default();
        write("price.add", level(), &mut w, &stamp(100, "mac")).unwrap();
        let at = stamp(150, "linux");
        let event = json!({"id":"A","expected_triggered_at_ms":110});
        assert!(write("price.ack", event.clone(), &mut w, &at).is_err());
        w.alerts[0].triggered_at_ms = Some(110);
        let mut replay = w.alerts.clone();
        for params in [
            json!({"id":"A"}),
            json!({"id":"A","expected_triggered_at_ms":100}),
            json!({"id":"A","expected_triggered_at_ms":110,"triggered_at_ms":111}),
        ] {
            assert!(write("price.ack", params, &mut w, &at).is_err());
        }
        assert_eq!(w.alerts, replay);
        write("price.ack", event.clone(), &mut w, &at).unwrap();
        assert_eq!(w.alerts[0].acknowledged_at_ms, Some(150));
        assert_eq!(w.alerts[0].updated_at_ms, 100);
        assert!(write("price.ack", event.clone(), &mut w, &stamp(170, "mac")).is_err());
        assert_replay(&mut replay, &w);
        w.alerts[0].triggered_at_ms = Some(200);
        w.alerts[0].acknowledged_at_ms = None;
        assert!(write("price.ack", event, &mut w, &stamp(210, "mac")).is_err());
        assert_eq!(w.alerts[0].acknowledged_at_ms, None);
    }

    #[test]
    fn deleting_removes_the_rule_from_reads_but_replays_a_permanent_tombstone() {
        let mut w = Workspace::default();
        write("price.add", level(), &mut w, &stamp(100, "mac")).unwrap();
        let mut replay = w.alerts.clone();
        let at = stamp(130, "linux");
        let key = json!({"id":"A"});
        assert!(write("price.delete", json!({"id":"A","force":true}), &mut w, &at).is_err());
        assert_eq!(
            write("price.delete", key.clone(), &mut w, &at).unwrap(),
            key
        );
        assert!(read("price.get", key, &w).is_err());
        assert_eq!(read("price.list", json!({}), &w).unwrap(), json!([]));
        assert!(write("price.add", level(), &mut w, &at).is_err());
        assert!(write("price.update", level(), &mut w, &at).is_err());
        assert_replay(&mut replay, &w);
        assert!(replay[0].deleted);
        assert_eq!(replay[0].updated_at_ms, 130);
        assert_eq!(replay[0].updated_by, "linux");
    }
}
