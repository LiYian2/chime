use super::parse;
use crate::{
    market::Market,
    workspace::{Desk, Workspace},
};
use chime_core::{price_delta::PriceDelta, tasks::TaskStamp, StockAlertRecord as Rule};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

pub(super) const OPS: &[(&str, bool, &str)] = &[
    ("price.quote", false, "联网查询至多 50 个六位代码，传入 codes 数组。只读，不会触发提醒"),
    ("price.refresh", false, "请求运行中的桌面端刷新启用的价位报价，合并在途查询。无参数"),
    ("price.list", false, "列出价位规则，可选 code"),
    ("price.get", false, "读取一条价位规则，传入 id"),
    ("price.add", true, "新增价位，传入 code、direction、target_price，可选 id 和更新支持的字段"),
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
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Acknowledge {
    id: String,
    expected_triggered_at_ms: i64,
}

fn symbol(code: &str) -> Result<String, String> {
    if code.len() != 6 || !code.bytes().all(|b| b.is_ascii_digit()) {
        return Err("code 需要是六位数字字符串".into());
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
            let Filter { code } = parse(params)?;
            Ok(json!(w
                .alerts
                .iter()
                .filter(|r| !r.deleted && code.as_ref().is_none_or(|c| r.code == *c))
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
            (Some(previous), definition(params, Some(previous), at)?)
        }
        "price.delete" => {
            let Id { id } = parse(params)?;
            let previous = find(w, &id)?;
            let mut rule = previous.clone();
            rule.deleted = true;
            rule.updated_at_ms = at.at_ms;
            rule.updated_by.clone_from(&at.device_id);
            (Some(previous), rule)
        }
        "price.ack" => {
            let event: Acknowledge = parse(params)?;
            let previous = find(w, &event.id)?;
            if !previous.active_at(at.at_ms)
                || previous.triggered_at_ms != Some(event.expected_triggered_at_ms)
                || previous.acknowledged_at_ms.is_some()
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
    let state = if data.preferences.market_paused {
        "paused"
    } else if !data.alerts.iter().any(|r| r.active_at(now)) {
        "idle"
    } else if let Ok(calendar) = &market.session {
        if calendar.open(now) {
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
            .and_then(|c| c.next_open_ms(now))
    } else {
        None
    };
    json!({
        "state": state, "loading": market.loading(), "market": market.status(now), "checked_at_ms": market.checked,
        "next_open_ms": next, "server_ms": now,
        "missing": market.missing, "error": market.error.is_some(),
    })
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
    let start = crate::calendar::now_ms();
    let quotes = crate::quotes::fetch(&symbols, |t| {
        !cal.open(start) || cal.fresh(crate::calendar::now_ms(), t)
    })
    .map_err(|e| Error::new("quotes", e))?;
    let now = crate::calendar::now_ms();
    let missing = symbols
        .iter()
        .filter(|s| !quotes.iter().any(|q| q.symbol == **s))
        .collect::<Vec<_>>();
    let results = quotes
        .iter()
        .map(|q| {
            let mut row = json!(q);
            row["fresh"] = json!(cal.fresh(now, q.at_ms));
            row["trading_date"] = json!(crate::exchange::trading_date(q.at_ms));
            row
        })
        .collect::<Vec<_>>();
    Ok(
        json!({"ok":true,"action":"price.quote","result":results,"version":null,
        "changed":false,"audit_id":null,"replayed":false,"sync":{"state":"local"},
        "checked_at_ms":now,"market":cal.status(now),"missing":missing}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::stamp;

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
