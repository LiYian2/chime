use chime_core::{
    price_delta::PriceDelta, AlertDirection, AlertRepeatPolicy, PriceStage, StockAlertRecord,
};
const NOW: i64 = 1_800_000_000_000;
const DAY: i64 = 86_400_000;

fn level() -> StockAlertRecord {
    serde_json::from_value(serde_json::json!({
        "id":"A","code":"510300","market_symbol":"sh510300","direction":"buy_below",
        "target_price":3.95,"buffer_percent":1.0,"updated_at_ms":NOW-5000,"updated_by":"research"
    }))
    .unwrap()
}

#[test]
fn dropping_out_disarms_the_watch_without_clearing_the_pending_alert() {
    let mut active = level();
    active.auto_selected = Some(true);
    let signal = active.next_signal(3.95, NOW, "tencent", NOW).unwrap();
    active.trigger(signal, NOW);
    let mut out = active.clone();
    out.auto_selected = Some(false);
    out.updated_at_ms = NOW + 1;
    let removal =
        PriceDelta::between(std::slice::from_ref(&active), std::slice::from_ref(&out)).unwrap();
    let mut book = vec![active];
    removal.apply(&mut book).unwrap();
    assert_eq!(book[0], out);
    assert!(!out.active_at(NOW + 1));
    assert!(out.outstanding(NOW + 1));
    assert!(out
        .next_signal(3.94, NOW + DAY, "sina", NOW + DAY)
        .is_none());
    out.acknowledged_at_ms = Some(NOW + 2);
    out.auto_selected = Some(true);
    assert!(out.active_at(NOW + 3));
    assert!(!out.outstanding(NOW + 3));
    assert!(out.next_signal(3.94, NOW + 3, "sina", NOW + 3).is_none());
    assert!(out
        .next_signal(3.94, NOW + DAY, "sina", NOW + DAY)
        .is_some());
}

#[test]
fn approach_then_cross_stays_quiet_until_the_next_shanghai_day() {
    let mut r = level();
    assert_eq!(r.repeat_policy, AlertRepeatPolicy::DailyOnce);
    assert_eq!(r.stage_for(4.02), None);
    assert_eq!(r.stage_for(3.9895), Some(PriceStage::Near));
    let q = r.next_signal(3.98, NOW, "tencent", NOW).unwrap();
    assert_eq!(q.stage, PriceStage::Near);
    r.trigger(q, NOW);
    assert!(r
        .next_signal(3.976, NOW + 15000, "tencent", NOW + 15000)
        .is_none());
    assert!(r
        .next_signal(3.95, NOW + 30000, "sina", NOW + 30000)
        .is_none());
    let q = r.next_signal(3.94, NOW + DAY, "sina", NOW + DAY).unwrap();
    assert_eq!(q.stage, PriceStage::Reached);
    assert_eq!(q.round, 0);
}

#[test]
fn both_directions_exact_hits_invalid_prices_expiry_and_opt_in_escalation() {
    let mut r = level();
    r.direction = AlertDirection::SellAbove;
    for p in [3.90, f64::NAN, f64::INFINITY, -1.0, 0.0] {
        assert!(r.stage_for(p).is_none());
    }
    assert_eq!(r.stage_for(3.9105), Some(PriceStage::Near));
    r.notify_on_target = true;
    let q = r.next_signal(3.94, NOW, "sina", NOW).unwrap();
    r.trigger(q, NOW);
    r.acknowledged_at_ms = Some(NOW + 5);
    let hit = r.next_signal(3.95, NOW + 10, "sina", NOW + 15).unwrap();
    assert_eq!(hit.stage, PriceStage::Reached);
    r.trigger(hit, NOW + 15);
    assert!(r.acknowledged_at_ms.is_none());
    assert!(r.next_signal(3.96, NOW + 60, "sina", NOW + 60).is_none());
    r.expires_at_ms = Some(NOW + DAY);
    assert!(r.next_signal(3.97, NOW + DAY, "sina", NOW + DAY).is_none());
    assert!(!r.outstanding(NOW + DAY));
}

#[test]
fn an_offline_receipt_survives_different_sampling_times_and_a_new_day_resets_it() {
    let seed = level();
    let mut first = seed.clone();
    let mut second = seed.clone();
    first.trigger(first.next_signal(3.98, NOW, "sina", NOW).unwrap(), NOW);
    second.trigger(
        second
            .next_signal(3.94, NOW + 25_000, "tencent", NOW + 26_000)
            .unwrap(),
        NOW + 26_000,
    );
    first.acknowledged_at_ms = Some(NOW + 5_000);
    let a = PriceDelta::between(std::slice::from_ref(&seed), &[first]).unwrap();
    let b = PriceDelta::between(std::slice::from_ref(&seed), &[second]).unwrap();
    let mut results = vec![];
    for (x, y) in [(&a, &b), (&b, &a)] {
        let mut book = vec![seed.clone()];
        x.apply(&mut book).unwrap();
        y.apply(&mut book).unwrap();
        let mut r = book.remove(0);
        assert_eq!(r.acknowledged_at_ms, Some(NOW + 5_000));
        results.push(r.clone());
        r.trigger(
            r.next_signal(3.90, NOW + DAY, "tencent", NOW + DAY)
                .unwrap(),
            NOW + DAY,
        );
        let mut replay = vec![r];
        a.apply(&mut replay).unwrap();
        assert!(replay[0].acknowledged_at_ms.is_none());
        assert_eq!(replay[0].signal.as_ref().unwrap().price, 3.90);
    }
    assert_eq!(results[0], results[1]);
}

#[test]
fn optional_repeat_still_requires_a_new_in_range_quote_and_stops_on_ack() {
    let mut r = level();
    r.repeat_policy = AlertRepeatPolicy::Every30Min;
    r.trigger(r.next_signal(3.98, NOW, "tencent", NOW).unwrap(), NOW);
    let t = NOW + 1_800_000;
    assert!(r.next_signal(3.98, NOW, "tencent", t).is_none());
    assert!(r.next_signal(3.98, t - 1, "sina", t - 1).is_none());
    assert!(r.next_signal(4.12, t, "sina", t).is_none());
    assert_eq!(r.next_signal(3.97, t, "sina", t).unwrap().round, 1);
    r.acknowledged_at_ms = Some(NOW + 15);
    assert!(r.next_signal(3.98, t, "sina", t).is_none());
    r.repeat_policy = AlertRepeatPolicy::Once;
    assert!(r.next_signal(3.92, t + DAY, "sina", t + DAY).is_none());
}
