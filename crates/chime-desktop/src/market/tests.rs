use super::*;
use crate::{
    agent::prices,
    calendar::{stamp, DAY, HOUR},
    workspace::Profile,
};
use serde_json::json;

#[test]
fn delayed_or_lost_hong_kong_quotes_never_trigger_or_refresh_until_a_new_trade_arrives() {
    let root = tempfile::tempdir().unwrap();
    let mut desk = Profile::local(root.path().to_owned()).open(at()).unwrap();
    let mut market = Market::new(root.path());
    let mut background = Background::default();
    hk_rule(&mut desk);
    let now = at() + 5 * HOUR + 20 * MINUTE;
    let old = now - 15 * MINUTE;
    let mut feed = |m: &mut Market, d: &mut Desk, time| {
        m.tick_with(
            d,
            &mut background,
            Waker::new(|| {}),
            time,
            |symbols, _, _| {
                let (tx, rx) = mpsc::channel();
                let result = match time - now {
                    0 => Ok(vec![hk_quote(old)]),
                    PERIOD => Err("行情连接失败".into()),
                    _ => Ok(vec![hk_quote(time)]),
                };
                tx.send(Batch { symbols, result }).unwrap();
                Ok(rx)
            },
        )
    };
    for t in [now, now + 1, now + PERIOD] {
        assert!(feed(&mut market, &mut desk, t).0.is_none());
    }
    let (alert, retry) = feed(&mut market, &mut desk, now + PERIOD + 1);
    assert!(alert.is_none());
    let retry = retry.unwrap();
    assert!(retry > now + PERIOD * 2);
    assert_eq!(desk.quotes["hk00700"].at_ms, old);
    assert!(!market.fresh_for("hk00700", retry, old));
    assert!(market.missing.contains("hk00700") && market.error.is_some());
    assert!(feed(&mut market, &mut desk, retry).0.is_none());
    assert!(market.loading() && market.missing.contains("hk00700"));
    assert!(desk.data().alerts[0].triggered_at_ms.is_none());
    let alert = feed(&mut market, &mut desk, retry + 1).0.unwrap();
    assert_eq!(alert.ids, ["HK"]);
    assert!(market.missing.is_empty() && market.error.is_none());
    assert_eq!(desk.quotes["hk00700"].at_ms, retry);
}

#[test]
fn a_slow_mainland_response_does_not_delay_hong_kong_or_query_a_closed_venue() {
    let root = tempfile::tempdir().unwrap();
    let mut desk = Profile::local(root.path().to_owned()).open(at()).unwrap();
    let mut market = Market::new(root.path());
    let mut sync = Background::default();
    seed(&mut desk).unwrap();
    hk_rule(&mut desk);
    let (tx, mainland) = mpsc::channel();
    let mut mainland = Some(mainland);
    // Replace the external feed only. Keep mainland waiting while a real
    // monitor receives and commits the other market's current trade.
    let mut tick = |now| {
        market.tick_with(
            &mut desk,
            &mut sync,
            Waker::new(|| {}),
            now,
            |symbols, _, _| {
                if symbols == ["sh510300"] {
                    return Ok(mainland.take().expect("mainland is closed after three"));
                }
                assert_eq!(symbols, ["hk00700"]);
                let (tx, rx) = mpsc::channel();
                tx.send(Batch {
                    symbols,
                    result: Ok(vec![hk_quote(now)]),
                })
                .unwrap();
                Ok(rx)
            },
        )
    };
    let t = at();
    assert!(tick(t).0.is_none());
    assert_eq!(tick(t + 1).0.unwrap().ids, ["HK"]);
    tx.send(Batch {
        symbols: vec!["sh510300".into()],
        result: Ok(vec![quote(t + 2, 3.95)]),
    })
    .unwrap();
    drop(tx);
    assert_eq!(tick(t + 2).0.unwrap().ids, ["A"]);
    let late = t + 5 * HOUR + 30 * MINUTE;
    assert!(tick(late).0.is_none());
    assert!(tick(late + 1).0.is_none());
    assert_eq!(desk.quotes["hk00700"].at_ms, late);
    assert_eq!(desk.quotes["sh510300"].at_ms, t + 2);
}

#[test]
fn hong_kong_only_wake_skips_the_mainland_friday_while_mixed_watches_do_not() {
    let root = tempfile::tempdir().unwrap();
    let mut desk = Profile::local(root.path().to_owned()).open(at()).unwrap();
    let mut market = Market::new(root.path());
    let mut sync = Background::default();
    let after_hk_half_day = at() - 4 * DAY + 6 * HOUR;
    hk_rule(&mut desk);
    assert_eq!(
        market.tick(&mut desk, &mut sync, Waker::new(|| {}), after_hk_half_day),
        (None, Some(at() - 30 * MINUTE))
    );
    assert!(!market.loading());
    seed(&mut desk).unwrap();
    assert_eq!(
        market.tick(&mut desk, &mut sync, Waker::new(|| {}), after_hk_half_day),
        (None, Some(at() - 3 * DAY - 30 * MINUTE))
    );
    assert!(!market.loading());
}

#[test]
fn monitor_separates_active_hong_kong_from_closed_mainland_symbols() {
    let path = tempfile::tempdir().unwrap();
    let mut desk = Profile::local(path.path().into()).open(at()).unwrap();
    let mut market = Market::new(path.path());
    seed(&mut desk).unwrap();
    hk_rule(&mut desk);
    let mut sync = Background::default();
    // Sunday populates the watch list without performing network work.
    market.tick(&mut desk, &mut sync, Waker::new(|| {}), at() - DAY);
    let hk_only = at() + 5 * HOUR + 30 * MINUTE;
    desk.quotes
        .insert("hk00700".into(), hk_quote(hk_only - 15 * MINUTE));
    desk.quotes
        .insert("sh510300".into(), quote(hk_only - 30 * MINUTE, 3.95));
    let report = prices::monitor(&desk, Some(&market), hk_only);
    assert_eq!(report["quote_states"]["hk00700"], "delayed");
    assert_eq!(report["quote_states"]["sh510300"], "closed");
    assert_eq!(
        prices::monitor(&desk, Some(&market), hk_only + 6 * MINUTE)["quote_states"]["hk00700"],
        "stale"
    );
    assert!(market.fresh_for("hk00700", hk_only, hk_only));
    assert!(!market.fresh_for("sh510300", hk_only, hk_only));
    assert_eq!(market.status(hk_only), "港股交易中");
    let mainland_only = at() - 3 * DAY;
    assert!(!market.fresh_for("hk00700", mainland_only, mainland_only));
    assert!(market.fresh_for("sh510300", mainland_only, mainland_only));
    assert_eq!(market.status(mainland_only), "内地交易中");
    assert!(!market.loading());
}

#[test]
fn mainland_digests_and_previous_close_requests_exclude_ongoing_hong_kong_trading() {
    use crate::briefing::{report, Slot};
    let root = tempfile::tempdir().unwrap();
    let mut desk = Profile::local(root.path().to_owned()).open(at()).unwrap();
    seed(&mut desk).unwrap();
    hk_rule(&mut desk);
    let mut market = Market::new(root.path());
    let morning = at() - 50 * MINUTE;
    assert_eq!(
        market.reference_request(&desk, morning).unwrap().1,
        ["sh510300"]
    );
    assert_eq!(
        report(&desk, &market, Slot::Morning, morning)
            .unwrap()
            .missing,
        2
    );
    let t = at() + 5 * HOUR - 5 * MINUTE;
    let tick = hk_quote(t);
    market
        .book
        .observe(desk.data(), &Calendar::default(), &tick, t);
    let notice = market
        .book
        .settle(&mut desk, &Calendar::default(), Role::Local, t)
        .unwrap()
        .0
        .unwrap();
    assert_eq!(notice.ids, ["HK"]);
    desk.quotes.insert(tick.symbol.clone(), tick);
    let focus = report(&desk, &market, Slot::Focus, t).unwrap();
    assert!(focus.near.is_empty() && focus.pending.is_empty());
    assert!(report(&desk, &market, Slot::Close, t + 10 * MINUTE)
        .unwrap()
        .touched
        .is_empty());
    assert!(desk
        .data()
        .alerts
        .last()
        .unwrap()
        .outstanding(t + 10 * MINUTE));
}

#[test]
fn hk_backup_near_noon_mentions_hkd_and_does_not_wait_into_lunch() {
    let root = tempfile::tempdir().unwrap();
    let mut desk = Profile::local(root.path().to_owned()).open(at()).unwrap();
    hk_rule(&mut desk);
    let calendars = Calendar::default();
    let mut book = Book::default();
    let noon = at() + 2 * HOUR;
    let tick = noon - 9_000;
    book.observe(desk.data(), &calendars, &hk_quote(tick), tick);
    let (msg, due) = book
        .settle(&mut desk, &calendars, Role::Backup, tick)
        .unwrap();
    assert_eq!(msg, None);
    let due = due.unwrap();
    assert!(tick < due && due < noon);
    let msg = book
        .settle(&mut desk, &calendars, Role::Backup, due)
        .unwrap()
        .0
        .unwrap();
    assert!(msg.title.contains("HKD"));
    assert!(msg.body.contains("HKD"));
}

fn hk_rule(d: &mut Desk) {
    d.save(at() - 1000, |w, s| {
        prices::write(
            "price.add",
            json!({"code":"00700","id":"HK","direction":"buy_below","target_price":354.125,"buffer_percent":0}),
            w,
            s,
        )?;
        Ok(())
    }).unwrap();
}

fn hk_quote(t: i64) -> Quote {
    Quote {
        symbol: "hk00700".into(),
        name: "港股示例".into(),
        ..quote(t, 354.125)
    }
}

#[test]
fn hk_after_three_delivery_has_independent_ack_and_stale_or_auction_prices_never_notify() {
    let dir = tempfile::tempdir().unwrap();
    let mut a = Profile::local(dir.path().join("a")).open(at()).unwrap();
    let mut b = Profile::local(dir.path().join("b")).open(at()).unwrap();
    seed(&mut a).unwrap();
    hk_rule(&mut a);
    sync(&a, &mut b);
    let calendars = Calendar::default();
    let mut main = Book::default();
    let mut backup = Book::default();
    let t = at() + 5 * HOUR + 30 * MINUTE;
    for (now, tick) in [
        (at() - 3 * DAY, at() - 3 * DAY), // public holiday only in Hong Kong
        (at() - 4 * DAY + 3 * HOUR, at() - 4 * DAY + 3 * HOUR), // half day
        (t, t - 15 * MINUTE),
        (t, t + 5001),
        (t + 30 * MINUTE, t + 30 * MINUTE),
    ] {
        main.observe(a.data(), &calendars, &hk_quote(tick), now);
        assert_eq!(
            main.settle(&mut a, &calendars, Role::Local, now).unwrap(),
            (None, None)
        );
    }
    main.observe(a.data(), &calendars, &quote(t, 3.80), t);
    main.observe(a.data(), &calendars, &hk_quote(t), t);
    backup.observe(b.data(), &calendars, &hk_quote(t), t);
    assert_eq!(
        backup.settle(&mut b, &calendars, Role::Backup, t).unwrap(),
        (None, Some(t + GRACE))
    );
    let delivered = main
        .settle(&mut a, &calendars, Role::Primary, t)
        .unwrap()
        .0
        .unwrap();
    assert_eq!(delivered.ids, ["HK"]);
    assert!(delivered.body.contains("354.125"));
    sync(&a, &mut b);
    assert_eq!(
        backup
            .settle(&mut b, &calendars, Role::Backup, t + GRACE)
            .unwrap(),
        (None, None)
    );
    b.save(t + GRACE + 1, |w, s| {
        prices::write(
            "price.ack",
            json!({"id":"HK","expected_triggered_at_ms":t}),
            w,
            s,
        )?;
        Ok(())
    })
    .unwrap();
    sync(&b, &mut a);
    assert_eq!(a.data().alerts, b.data().alerts);
    assert!(!a.data().alerts.iter().any(|r| r.outstanding(t + GRACE + 2)));
}

fn at() -> i64 {
    chrono::DateTime::parse_from_rfc3339("2026-12-28T10:00:00+08:00")
        .unwrap()
        .timestamp_millis()
}
fn quote(t: i64, p: f64) -> Quote {
    Quote {
        symbol: "sh510300".into(),
        name: "示例".into(),
        price: p,
        open: p,
        previous_close: None,
        at_ms: t,
        source: "tencent".into(),
    }
}
fn seed(d: &mut Desk) -> Result<(), String> {
    d.save(at() - 1000, |w, s| {
        for (id, target) in [("A", 3.95), ("B", 3.85)] {
            let rule = json!({
                "id":id, "target_price":target, "code":"510300",
                "buffer_percent":1.0, "direction":"buy_below"
            });
            prices::write("price.add", rule, w, s)?;
        }
        Ok(())
    })
}
fn sync(from: &Desk, to: &mut Desk) {
    to.receive(
        &from
            .data()
            .journal
            .since(&to.data().journal.heads())
            .unwrap(),
    )
    .unwrap();
}

#[test]
fn morning_report_uses_friday_close_strict_distance_active_expiry_and_pending_ack() {
    let temp = tempfile::tempdir().unwrap();
    let profile = Profile::local(temp.path().to_owned());
    let now = at() - 50 * MINUTE;
    let fri = at() - 3 * DAY + 5 * HOUR;
    let mut desk = profile.open(now).unwrap();
    desk.save(fri - 10_000, |w, s| {
        for (code, target, hours, enabled) in [
            ("510300", 4., 72, true),
            ("510300", 3.99, 73, true),
            ("510300", 4.1, 1, false),
            ("159915", 3., 1, true),
            ("600519", 4., -1, true),
        ] {
            prices::write(
                "price.add",
                json!({"code":code,"target_price":target,
                "is_enabled":enabled,"direction":"sell_above","expires_at_ms":now+hours*HOUR}),
                w,
                s,
            )?;
        }
        Ok(())
    })
    .unwrap();
    let mut m = Market::new(&profile.dir);
    let c = Calendar::default();
    m.book.observe(desk.data(), &c, &quote(fri, 4.12), fri);
    m.book.closes.save().unwrap();
    m.book.settle(&mut desk, &c, Role::Local, fri).unwrap();
    let id = desk.data().alerts[0].id.clone();
    desk.save(fri + 1000, |w, s| {
        prices::write(
            "price.ack",
            json!({"id":id,"expected_triggered_at_ms":fri}),
            w,
            s,
        )?;
        Ok(())
    })
    .unwrap();
    let before = std::fs::read(desk.path()).unwrap();
    let read = |d: &mut Desk| {
        crate::agent::execute(
            d,
            crate::agent::Request {
                action: "brief.get".into(),
                params: json!({"slot":"morning"}),
                ..Default::default()
            },
            now,
        )
        .unwrap()["result"]
            .clone()
    };
    let report = read(&mut desk);
    assert_eq!(report["day"], "2026-12-28");
    assert_eq!(report["reference_day"], "2026-12-25");
    assert_eq!(report["near"], json!([]), "3.00% is outside the window");
    assert_eq!(report["expiring"].as_array().unwrap().len(), 2);
    assert_eq!(report["pending"].as_array().unwrap().len(), 1);
    assert_eq!(report["missing"], 1);
    m.book
        .observe(desk.data(), &c, &quote(fri + 1000, 4.119), fri + 1000);
    m.book.closes.save().unwrap();
    let newer = read(&mut desk);
    assert_eq!(newer["near"].as_array().unwrap().len(), 1);
    assert!(newer["near"][0].as_str().unwrap().contains("510300"));
    assert_eq!(std::fs::read(desk.path()).unwrap(), before);
}

#[test]
fn closing_brief_keeps_actual_touch_after_the_near_notice_and_summarizes_real_progress() {
    let tmp = tempfile::tempdir().unwrap();
    let t = at();
    let mut a = Profile::local(tmp.path().join("a")).open(t).unwrap();
    seed(&mut a).unwrap();
    let mut book = Book::default();
    let c = Calendar::default();
    book.observe(a.data(), &c, &quote(t, 3.98), t);
    assert!(book.settle(&mut a, &c, Role::Local, t).unwrap().0.is_some());
    book.observe(a.data(), &c, &quote(t + 1, 3.94), t + 1);
    assert!(book
        .settle(&mut a, &c, Role::Local, t + 1)
        .unwrap()
        .0
        .is_none());
    let saved = std::fs::read(a.path()).unwrap();
    book.observe(a.data(), &c, &quote(t + 2, 3.91), t + 2);
    assert!(book
        .settle(&mut a, &c, Role::Local, t + 2)
        .unwrap()
        .0
        .is_none());
    assert_eq!(
        saved,
        std::fs::read(a.path()).unwrap(),
        "do not journal subsequent ticks"
    );
    a.save(t + 500, |w, s| {
        let id = w.tasks.create("读论文", s)?;
        let step = w.tasks.add_step(&id, "核对式 4", s)?;
        w.tasks.set_step_done(&id, &step, true, s)?;
        w.tasks.record(
            &id,
            None,
            chime_core::tasks::Progress {
                position: "第 12 页".into(),
                note: "不应进入摘要的原文".into(),
                ..Default::default()
            },
            s,
        )?;
        w.tasks.create("只有标题，无实际进度", s)?;
        let previous = stamp(t - DAY, "clock");
        let earlier = w.tasks.create("昨天的进度", &previous)?;
        w.tasks.set_completed(&earlier, true, &previous)?;
        Ok(())
    })
    .unwrap();
    let mut b = Profile::local(tmp.path().join("b")).open(t).unwrap();
    sync(&a, &mut b);
    let mut read = |now| {
        crate::agent::execute(
            &mut b,
            crate::agent::Request {
                action: "brief.get".into(),
                params: json!({"slot":"close"}),
                ..Default::default()
            },
            now,
        )
        .unwrap()["result"]
            .clone()
    };
    let report = read(t + 5 * HOUR + 5 * MINUTE);
    assert_eq!(report["touched"].as_array().unwrap().len(), 1);
    assert!(report["touched"][0].as_str().unwrap().contains("3.950"));
    assert_eq!(report["work"].as_array().unwrap().len(), 1);
    let progress = report["work"][0].as_str().unwrap();
    assert!(
        progress.contains("读论文")
            && progress.contains("核对式 4")
            && progress.contains("第 12 页")
    );
    assert!(!progress.contains("原文"));
    let tomorrow = read(t + DAY);
    assert_eq!(tomorrow["touched"], json!([]));
    assert_eq!(tomorrow["work"], json!([]));
}

#[test]
fn backup_corroborates_a_receipt_before_or_after_sync_without_another_notification() {
    let root = tempfile::tempdir().unwrap();
    let t = at();
    let c = Calendar::default();
    for scenario in ["before", "after", "cached"] {
        let mut a = Profile::local(root.path().join(format!("a-{scenario}")))
            .open(t)
            .unwrap();
        let mut b = Profile::local(root.path().join(format!("b-{scenario}")))
            .open(t)
            .unwrap();
        seed(&mut a).unwrap();
        sync(&a, &mut b);
        let mut primary = Book::default();
        let mut backup = Book::default();
        let fri = t - 3 * DAY + 5 * HOUR;
        backup.observe(b.data(), &c, &quote(fri, 4.05), fri);
        let mut q = quote(t, 3.97);
        q.previous_close = Some(3.97);
        if scenario != "after" {
            if scenario == "cached" {
                q.previous_close = Some(4.05);
            }
            backup.observe(b.data(), &c, &q, t);
            assert!(backup
                .settle(&mut b, &c, Role::Backup, t)
                .unwrap()
                .0
                .is_none());
            q.previous_close = Some(3.97);
        }
        let fired = t + 1000;
        q.at_ms = fired;
        primary.observe(a.data(), &c, &q, fired);
        let normal = primary
            .settle(&mut a, &c, Role::Primary, fired)
            .unwrap()
            .0
            .unwrap();
        assert!(!normal.title.contains("核对目标价"));
        let ack = fired + 1000;
        a.save(ack, |w, s| {
            prices::write(
                "price.ack",
                json!({"id":"A","expected_triggered_at_ms":fired}),
                w,
                s,
            )
        })
        .unwrap();
        sync(&a, &mut b);
        if scenario != "before" {
            q.at_ms = ack + 1000;
            backup.observe(b.data(), &c, &q, q.at_ms);
        }
        assert_eq!(
            backup.settle(&mut b, &c, Role::Backup, ack + 1000).unwrap(),
            (None, None)
        );
        sync(&b, &mut a);
        sync(&a, &mut b);
        assert_eq!(a.data().alerts, b.data().alerts);
        let r = &a.data().alerts[0];
        let s = r.signal.as_ref().unwrap();
        assert_eq!(s.review, Some(PriceReview::ReferenceShift), "{scenario}");
        assert_eq!(
            (r.triggered_at_ms, r.acknowledged_at_ms, s.quote_at_ms),
            (Some(fired), Some(ack), fired)
        );
        let saved = std::fs::read(b.path()).unwrap();
        q.at_ms = t + GRACE;
        backup.observe(b.data(), &c, &q, q.at_ms);
        assert_eq!(
            backup.settle(&mut b, &c, Role::Backup, q.at_ms).unwrap(),
            (None, None)
        );
        assert_eq!(std::fs::read(b.path()).unwrap(), saved);
    }
}

#[test]
fn concurrent_review_survives_an_earlier_normal_copy_and_acknowledgment() {
    let root = tempfile::tempdir().unwrap();
    let t = at();
    let c = Calendar::default();
    let mut a = Profile::local(root.path().join("a")).open(t).unwrap();
    let mut b = Profile::local(root.path().join("b")).open(t).unwrap();
    seed(&mut a).unwrap();
    sync(&a, &mut b);
    for (d, when, gap) in [(&mut a, t, false), (&mut b, t + 1, true)] {
        let mut book = Book::default();
        let mut q = quote(when, 3.92);
        q.previous_close = Some(if gap { 4.2 } else { 3.95 });
        book.observe(d.data(), &c, &q, when);
        book.settle(d, &c, Role::Local, when).unwrap();
    }
    a.save(t + 10, |w, stamp| {
        prices::write(
            "price.ack",
            json!({"id":"A","expected_triggered_at_ms":t}),
            w,
            stamp,
        )?;
        Ok(())
    })
    .unwrap();
    sync(&a, &mut b);
    sync(&b, &mut a);
    assert_eq!(a.data().alerts, b.data().alerts);
    let r = &a.data().alerts[0];
    assert!(r.signal.as_ref().unwrap().review.is_some());
    assert!(!r.outstanding(t + 11));
}

fn auto_mainland() -> serde_json::Value {
    json!({
        "id":"auto-aa036003-3c87-48dd-b865-73bcf7183831",
        "code":"510300","market_symbol":"sh510300",
        "analysis_source":"research:172f9cc6-7770-465a-bff2-4337793b51d1",
        "direction":"buy_below","target_price":3.95,"buffer_percent":0,"expires_at_ms":null
    })
}

fn rotate(desk: &mut Desk, at: i64, rules: serde_json::Value) {
    desk.save(at, |w, stamp| {
        prices::write("price.reconcile", json!({"rules":rules}), w, stamp)
    })
    .unwrap();
}

// Replace only the external quote feed. Drive the normal polling, persistence
// and notification paths, including a second tick to collect the response.
fn trade(m: &mut Market, d: &mut Desk, q: Quote) -> Option<Delivery> {
    let mut bg = Background::default();
    let mut result = None;
    for now in [q.at_ms, q.at_ms + 1] {
        let (delivery, _) = m.tick_with(d, &mut bg, Waker::new(|| {}), now, |symbols, _, _| {
            assert_eq!(symbols, std::slice::from_ref(&q.symbol));
            let (tx, rx) = mpsc::channel();
            tx.send(Batch {
                symbols,
                result: Ok(vec![q.clone()]),
            })
            .unwrap();
            Ok(rx)
        });
        result = result.or(delivery);
    }
    result
}

#[test]
fn returning_auto_watch_checks_last_close_after_hong_kong_rotation_and_restart() {
    let root = tempfile::tempdir().unwrap();
    let profile = Profile::local(root.path().to_owned());
    let close = at() + 5 * HOUR;
    let mut d = profile.open(close - MINUTE).unwrap();
    let mut m = Market::new(&profile.dir);
    rotate(&mut d, close - MINUTE, json!([auto_mainland()]));
    assert!(trade(&mut m, &mut d, quote(close, 4.)).is_none());
    let mut hk = auto_mainland();
    hk["id"] = json!("auto-aa036003-3c87-48dd-b865-73bcf7183832");
    hk["code"] = json!("00700");
    hk["market_symbol"] = json!("hk00700");
    rotate(&mut d, close + MINUTE, json!([hk]));
    assert!(trade(&mut m, &mut d, hk_quote(close + MINUTE)).is_none());
    assert!(!d.quotes.contains_key("sh510300"));
    drop((d, m));

    let next = at() + DAY;
    let mut d = profile.open(next).unwrap();
    let mut m = Market::new(&profile.dir);
    rotate(&mut d, next - 1, json!([auto_mainland()]));
    let mut q = quote(next, 3.91);
    q.previous_close = Some(3.91);
    let alert = trade(&mut m, &mut d, q).unwrap();
    assert!(
        alert.title.contains("核对目标价"),
        "adjusted prior close needs a warning"
    );
}

#[test]
fn empty_rotation_stops_quotes_but_keeps_friday_close_until_dormant_rule_expires() {
    let root = tempfile::tempdir().unwrap();
    let profile = Profile::local(root.path().to_owned());
    let close = at() - 3 * DAY + 5 * HOUR;
    let day = crate::exchange::shanghai(close).unwrap().date();
    let mut d = profile.open(close - MINUTE).unwrap();
    let mut m = Market::new(&profile.dir);
    let mut auto = auto_mainland();
    auto["expires_at_ms"] = json!(at() + MINUTE);
    rotate(&mut d, close - MINUTE, json!([auto]));
    assert!(trade(&mut m, &mut d, quote(close, 4.)).is_none());
    rotate(&mut d, close + MINUTE, json!([]));
    let mut bg = Background::default();
    for now in [close + MINUTE, at(), at() + MINUTE] {
        let idle = m.tick_with(&mut d, &mut bg, Waker::new(|| {}), now, |_, _, _| {
            panic!("retired watches must not fetch quotes")
        });
        assert_eq!(idle, (None, None));
        assert!(d.quotes.is_empty());
        let expected = (now < at() + MINUTE).then_some(4.);
        assert_eq!(m.close_on("sh510300", day), expected);
        assert_eq!(
            Market::new(&profile.dir).close_on("sh510300", day),
            expected
        );
    }
}

#[test]
fn dormant_close_is_discarded_when_no_longer_the_prior_trading_day() {
    let root = tempfile::tempdir().unwrap();
    let mut d = Profile::local(root.path().to_owned()).open(at()).unwrap();
    let mut m = Market::new(root.path());
    let close = at() + 5 * HOUR;
    let day = crate::exchange::shanghai(close).unwrap().date();
    rotate(&mut d, close - MINUTE, json!([auto_mainland()]));
    assert!(trade(&mut m, &mut d, quote(close, 4.)).is_none());
    rotate(&mut d, close + MINUTE, json!([]));
    for now in [close + MINUTE, at() + DAY, at() + 2 * DAY] {
        let idle = m.tick(&mut d, &mut Background::default(), Waker::new(|| {}), now);
        assert_eq!(idle, (None, None));
        let expected = (now < at() + 2 * DAY).then_some(4.);
        assert_eq!(Market::new(root.path()).close_on("sh510300", day), expected);
    }
}

#[test]
fn deleting_a_dormant_rule_releases_only_unshared_closing_references() {
    let close = at() + 5 * HOUR;
    let day = crate::exchange::shanghai(close).unwrap().date();
    for manual in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let mut d = Profile::local(root.path().to_owned()).open(at()).unwrap();
        let mut m = Market::new(root.path());
        if manual {
            d.save(at(), |w, s| {
                prices::write(
                    "price.add",
                    json!({
                        "id":"manual", "code":"510300","target_price":3.50,"direction":"buy_below"
                    }),
                    w,
                    s,
                )
            })
            .unwrap();
        }
        rotate(&mut d, close - MINUTE, json!([auto_mainland()]));
        assert!(trade(&mut m, &mut d, quote(close, 4.)).is_none());
        rotate(&mut d, close + MINUTE, json!([]));
        let mut bg = Background::default();
        let mut tick = |d: &mut Desk, now| {
            m.tick_with(d, &mut bg, Waker::new(|| {}), now, |_, _, _| {
                panic!("no fresh request after the mainland close")
            });
            Market::new(root.path()).close_on("sh510300", day)
        };
        assert_eq!(tick(&mut d, close + MINUTE), Some(4.));
        d.save(close + 2 * MINUTE, |w, s| {
            prices::write("price.delete", json!({"id":auto_mainland()["id"]}), w, s)
        })
        .unwrap();
        assert_eq!(tick(&mut d, close + 2 * MINUTE), manual.then_some(4.));
    }
}

#[test]
fn an_adjusted_reference_is_compared_only_with_the_last_session_close_after_restart() {
    let root = tempfile::tempdir().unwrap();
    let t = at(); // Monday, 10:00 in Shanghai.
    let friday = t - 3 * DAY + 5 * HOUR;
    let c = Calendar::default();
    for (i, (when, closing, expected)) in [
        (friday, 4., true),
        (friday, 3.953, true),
        (friday, 3.93, false),
        (friday - DAY, 4., false),
        (friday - 1, 4., false),
        (friday + DAY, 4., false),
        (t, 4., false),
    ]
    .into_iter()
    .enumerate()
    {
        let profile = Profile::local(root.path().join(format!("local-{i}")));
        let mut d = profile.open(t).unwrap();
        seed(&mut d).unwrap();
        let mut m = Market::new(&profile.dir);
        m.book.observe(d.data(), &c, &quote(when, closing), when);
        m.book.closes.save().unwrap();
        let mut m = Market::new(&profile.dir);
        let mut q = quote(t, 3.91);
        q.previous_close = Some(3.91);
        m.book.observe(d.data(), &c, &q, t);
        let notice = m
            .book
            .settle(&mut d, &c, Role::Local, t)
            .unwrap()
            .0
            .unwrap();
        assert_eq!(notice.title.contains("核对目标价"), expected, "{i}");
        assert_eq!(
            json!(&d.data().alerts[0].signal)["review"] == "reference_shift",
            expected
        );
        let exported =
            serde_json::to_string(&d.data().journal.since(&Default::default()).unwrap()).unwrap();
        assert!(!exported.contains(&friday.to_string()));
    }
}

#[test]
fn anomalous_gaps_are_labeled_for_review_on_both_desktops_before_delivery() {
    let root = tempfile::tempdir().unwrap();
    let c = Calendar::default();
    let t = at();
    for (index, (open, last, previous, expected)) in [
        (3.8, 3.94, Some(4.), "opening_gap"),
        (4., 3.79, Some(4.), "large_move"),
        (4.02, 3.97, Some(4.), ""),
        (3.9, 3.95, None, ""),
    ]
    .into_iter()
    .enumerate()
    {
        let mut d = Profile::local(root.path().join(format!("left-{index}")))
            .open(t)
            .unwrap();
        seed(&mut d).unwrap();
        let mut b = Book::default();
        let mut q = quote(t, last);
        q.open = open;
        q.previous_close = previous;
        b.observe(d.data(), &c, &q, t);
        let n = b.settle(&mut d, &c, Role::Local, t).unwrap().0.unwrap();
        assert_eq!(
            n.title.contains("疑似除权/异常波动，请核对目标价"),
            !expected.is_empty()
        );
        if !expected.is_empty() {
            assert!(!n.body.contains("越过"));
        }
        let mut peer = Profile::local(root.path().join(format!("right-{index}")))
            .open(t)
            .unwrap();
        sync(&d, &mut peer);
        let r = &peer.data().alerts[0];
        assert!(r.outstanding(t));
        assert_eq!(
            json!(r.signal)["review"].as_str().unwrap_or_default(),
            expected
        );
        assert!(r.next_signal(last, t + 1000, "sina", t + 1000).is_none());
    }
}

#[test]
fn witnessed_target_survives_a_later_near_quote_on_the_other_desktop() {
    for (advance, last) in [(-500, 3.94), (0, 3.98), (10_000, 3.98)] {
        let root = tempfile::tempdir().unwrap();
        let t = at();
        let c = Calendar::default();
        let mut a = Profile::local(root.path().join("a")).open(t).unwrap();
        let mut b = Profile::local(root.path().join("b")).open(t).unwrap();
        seed(&mut a).unwrap();
        edit(&mut a, t - 1, json!({"id":"A","notify_on_target":true}));
        sync(&a, &mut b);
        let mut primary = Book::default();
        let mut backup = Book::default();
        backup.observe(b.data(), &c, &quote(t, 3.94), t);
        let (notice, due) = backup.settle(&mut b, &c, Role::Backup, t).unwrap();
        assert!(notice.is_none());
        let bounce = t + 10_000;
        primary.observe(a.data(), &c, &quote(t + advance, 3.98), bounce);
        let near = primary
            .settle(&mut a, &c, Role::Primary, bounce)
            .unwrap()
            .0
            .unwrap();
        assert!(near.body.contains("接近"));
        if advance == 0 {
            a.save(bounce, |w, s| {
                prices::write(
                    "price.ack",
                    json!({"id":"A","expected_triggered_at_ms":bounce}),
                    w,
                    s,
                )
            })
            .unwrap();
        }
        sync(&a, &mut b);
        // A sync wake can run at the peer's trigger timestamp, before the
        // arbitration deadline. This must not discard the witnessed crossing.
        assert_eq!(
            backup.settle(&mut b, &c, Role::Backup, bounce).unwrap(),
            (None, due)
        );
        let due = due.unwrap();
        let (once, next) = backup.settle(&mut b, &c, Role::Backup, due).unwrap();
        assert_eq!(
            once.expect("The other desktop missed the crossing").ids,
            ["A"]
        );
        assert!(next.is_none());
        sync(&b, &mut a);
        sync(&a, &mut b);
        assert_eq!(a.data().alerts, b.data().alerts);
        let signal = a.data().alerts[0].signal.as_ref().unwrap();
        assert_eq!(
            (signal.stage, signal.quote_at_ms, signal.price),
            (PriceStage::Reached, t, 3.94)
        );
        assert!(a.data().alerts[0].outstanding(due));
        assert_eq!(a.data().alerts[0].last_price, Some(last));
        backup.observe(b.data(), &c, &quote(due + 1, 3.92), due + 1);
        assert_eq!(
            backup.settle(&mut b, &c, Role::Backup, due + 1).unwrap(),
            (None, None)
        );
    }
}

#[test]
fn a_peer_receipt_cannot_upgrade_a_late_or_invalid_crossing() {
    let root = tempfile::tempdir().unwrap();
    let t = at();
    let c = Calendar::default();
    for case in [
        "late", "daily", "expired", "changed", "stale", "disabled", "next-day",
    ] {
        let mut a = Profile::local(root.path().join(format!("a-{case}")))
            .open(t)
            .unwrap();
        let mut b = Profile::local(root.path().join(format!("b-{case}")))
            .open(t)
            .unwrap();
        seed(&mut a).unwrap();
        edit(
            &mut a,
            t - 1,
            json!({"id":"A","notify_on_target":case != "daily"}),
        );
        sync(&a, &mut b);
        let mut primary = Book::default();
        let mut backup = Book::default();
        if case != "late" {
            backup.observe(b.data(), &c, &quote(t, 3.94), t);
            assert!(backup
                .settle(&mut b, &c, Role::Backup, t)
                .unwrap()
                .0
                .is_none());
        }
        let bounce = t + 10_000;
        primary.observe(a.data(), &c, &quote(bounce, 3.98), bounce);
        primary.settle(&mut a, &c, Role::Primary, bounce).unwrap();
        sync(&a, &mut b);
        let now = match case {
            "late" => {
                let mut late = quote(t, 3.94);
                late.previous_close = Some(4.2);
                backup.observe(b.data(), &c, &late, bounce + 1);
                t + GRACE + 10_001
            }
            "expired" => {
                edit(
                    &mut b,
                    bounce + 1,
                    json!({"id":"A","expires_at_ms":bounce+1000}),
                );
                t + GRACE
            }
            "changed" => {
                edit(&mut b, bounce + 1, json!({"id":"A","target_price":3.85}));
                edit(&mut b, bounce + 2, json!({"id":"A","target_price":3.95}));
                t + GRACE
            }
            "disabled" => {
                edit(&mut b, bounce + 1, json!({"id":"A","is_enabled":false}));
                t + GRACE
            }
            "stale" => t + 90_001,
            "next-day" => t + DAY,
            _ => t + GRACE,
        };
        let before = b.data().alerts.clone();
        assert_eq!(
            backup.settle(&mut b, &c, Role::Backup, now).unwrap(),
            (None, None),
            "{case}"
        );
        assert_eq!(before, b.data().alerts, "{case}");
    }
}

#[test]
fn online_pair_one_delivery_two_levels_and_independent_acknowledgment() {
    let root = tempfile::tempdir().unwrap();
    let mut a = Profile::local(root.path().join("a")).open(at()).unwrap();
    let b = Profile::local(root.path().join("b"));
    let mut other = b.open(at()).unwrap();
    seed(&mut a).unwrap();
    sync(&a, &mut other);
    let c = Calendar::default();
    let mut primary = Book::default();
    let mut backup = Book::default();
    let t = at();
    backup.observe(other.data(), &c, &quote(t, 3.88), t);
    let (first, wait) = backup.settle(&mut other, &c, Role::Backup, t).unwrap();
    assert_eq!(first, None);
    assert_eq!(wait, Some(t + GRACE));
    primary.observe(a.data(), &c, &quote(t + 10_000, 3.87), t + 10_100);
    let delivery = primary
        .settle(&mut a, &c, Role::Primary, t + 10_100)
        .unwrap()
        .0
        .unwrap();
    assert_eq!(delivery.ids, ["A", "B"]);
    assert!(delivery.body.contains("3.950") && delivery.body.contains("3.850"));
    sync(&a, &mut other);
    assert_eq!(
        backup
            .settle(&mut other, &c, Role::Backup, t + GRACE)
            .unwrap(),
        (None, None)
    );
    other
        .save(t + GRACE, |w, _| {
            prices::write(
                "price.ack",
                json!({"id":"A","expected_triggered_at_ms":t+10_100}),
                w,
                &stamp(t + GRACE, "b"),
            )?;
            Ok(())
        })
        .unwrap();
    sync(&other, &mut a);
    assert!(!a.data().alerts[0].outstanding(t + GRACE));
    assert!(a.data().alerts[1].outstanding(t + GRACE));
    assert_eq!(
        a.data()
            .history()
            .iter()
            .filter(|r| r.audit.source == "market")
            .count(),
        1
    );
    drop(other);
    let mut other = b.open(t + GRACE).unwrap();
    backup.observe(other.data(), &c, &quote(t + 50_000, 3.83), t + 50_000);
    assert_eq!(
        backup
            .settle(&mut other, &c, Role::Local, t + 50_000)
            .unwrap(),
        (None, None)
    );
    assert_eq!(a.data().alerts, other.data().alerts);
}

fn edit(d: &mut Desk, t: i64, params: serde_json::Value) {
    d.save(t, |w, s| prices::write("price.update", params, w, s))
        .unwrap();
}

#[test]
fn failed_primary_hands_off_even_at_the_end_of_the_morning_or_closing_session() {
    let c = Calendar::default();
    for (offset, age, cutoff) in [
        (0, 0, GRACE),
        (0, 70_000, 20_000),
        (89 * MINUTE + 50_000, 0, 11_000),
        (5 * HOUR + 30_000, 0, 15_000),
    ] {
        let root = tempfile::tempdir().unwrap();
        let mut d = Profile::local(root.path().into()).open(at()).unwrap();
        seed(&mut d).unwrap();
        let mut b = Book::default();
        let t = at() + offset;
        b.observe(d.data(), &c, &quote(t - age, 3.96), t);
        let (result, next) = b.settle(&mut d, &c, Role::Backup, t).unwrap();
        assert!(result.is_none());
        let wake = next.unwrap();
        assert!(wake > t && wake <= t + cutoff);
        let (sent, _) = b.settle(&mut d, &c, Role::Backup, wake).unwrap();
        assert_eq!(sent.unwrap().ids, ["A"]);
        assert!(b
            .settle(&mut d, &c, Role::Local, wake + 10)
            .unwrap()
            .0
            .is_none());
    }
}

#[test]
fn no_current_session_no_event_and_no_writes_for_routine_ticks() {
    let c = Calendar::default();
    let root = tempfile::tempdir().unwrap();
    let mut d = Profile::local(root.path().into()).open(at()).unwrap();
    seed(&mut d).unwrap();
    let initial = std::fs::read(d.path()).unwrap();
    let t = at();
    for (now, tick, price) in [
        (t, t - 90_001, 3.88),
        (t, t + 5001, 3.7),
        (t, t, 4.02),
        (t - DAY, t - DAY, 3.9),
        (t + 2 * HOUR, t + 2 * HOUR, 3.95),
        (t + 5 * HOUR, t + 5 * HOUR - 1000, 3.85),
    ] {
        let mut b = Book::default();
        b.observe(d.data(), &c, &quote(tick, price), now);
        assert_eq!(
            b.settle(&mut d, &c, Role::Local, now).unwrap(),
            (None, None)
        );
    }
    assert_eq!(initial, std::fs::read(d.path()).unwrap());
}

#[test]
fn a_changed_target_and_a_stale_ack_cannot_consume_a_new_event() {
    let c = Calendar::default();
    let root = tempfile::tempdir().unwrap();
    let mut a = Profile::local(root.path().join("a")).open(at()).unwrap();
    let mut b = Profile::local(root.path().join("b")).open(at()).unwrap();
    seed(&mut a).unwrap();
    let t = at();
    let mut p = Book::default();
    p.observe(a.data(), &c, &quote(t, 3.98), t);
    p.settle(&mut a, &c, Role::Local, t).unwrap();
    sync(&a, &mut b);
    let initial = a.data().alerts[0].target_version.clone();
    edit(&mut a, t + 2, json!({"id":"A","target_price":3.86}));
    edit(&mut a, t + 3, json!({"id":"A","target_price":3.95}));
    assert_ne!(initial, a.data().alerts[0].target_version);
    p.observe(a.data(), &c, &quote(t + 10, 3.95), t + 10);
    assert!(p
        .settle(&mut a, &c, Role::Local, t + 10)
        .unwrap()
        .0
        .is_some());
    for n in 0..4 {
        edit(
            &mut b,
            t + 5 + n,
            json!({"id":"B","thesis":format!("备注 {n}")}),
        );
    }
    b.save(t + 30, |w, s| {
        prices::write(
            "price.ack",
            json!({"id":"A","expected_triggered_at_ms":t}),
            w,
            s,
        )
    })
    .unwrap();
    sync(&b, &mut a);
    sync(&a, &mut b);
    assert_eq!(a.data().alerts, b.data().alerts);
    let latest = &a.data().alerts[0];
    assert_eq!(latest.triggered_at_ms, Some(t + 10));
    assert!(latest.outstanding(t + 35));
}

#[test]
fn delayed_delivery_rechecks_deletion_expiry_rule_changes_and_live_price() {
    let c = Calendar::default();
    let root = tempfile::tempdir().unwrap();
    let t = at();
    for (n, update) in [
        json!({"id":"A","target_price":3.83}),
        json!({"id":"A","is_enabled":false}),
        json!({"id":"A","expires_at_ms":t+3000}),
        json!({"id":"A","buffer_percent":0}),
    ]
    .into_iter()
    .enumerate()
    {
        let mut a = Profile::local(root.path().join(n.to_string()))
            .open(at())
            .unwrap();
        seed(&mut a).unwrap();
        let mut p = Book::default();
        p.observe(a.data(), &c, &quote(t, 3.98), t);
        assert!(p.settle(&mut a, &c, Role::Backup, t).unwrap().1.is_some());
        edit(&mut a, t + 1, update);
        assert_eq!(
            p.settle(&mut a, &c, Role::Backup, t + GRACE).unwrap(),
            (None, None)
        );
    }
}

#[test]
fn an_unconfirmed_repeat_is_cancelled_if_price_moves_away_or_the_peer_acknowledges() {
    let root = tempfile::tempdir().unwrap();
    let mut a = Profile::local(root.path().join("a")).open(at()).unwrap();
    let mut b = Profile::local(root.path().join("b")).open(at()).unwrap();
    seed(&mut a).unwrap();
    let c = Calendar::default();
    let t = at();
    let later = t + 30 * MINUTE;
    edit(
        &mut a,
        t - 100,
        json!({"id":"A","repeat_policy":"every30_min"}),
    );
    let mut p = Book::default();
    p.observe(a.data(), &c, &quote(t, 3.98), t);
    p.settle(&mut a, &c, Role::Local, t).unwrap();
    sync(&a, &mut b);
    b.save(t + 10, |w, s| {
        prices::write(
            "price.ack",
            json!({"id":"A","expected_triggered_at_ms":t}),
            w,
            s,
        )
    })
    .unwrap();
    p.observe(a.data(), &c, &quote(later, 3.98), later);
    assert!(p
        .settle(&mut a, &c, Role::Backup, later)
        .unwrap()
        .1
        .is_some());
    p.observe(a.data(), &c, &quote(later + 2, 4.02), later + 2);
    assert_eq!(
        p.settle(&mut a, &c, Role::Backup, later + GRACE).unwrap(),
        (None, None)
    );
    p.observe(a.data(), &c, &quote(later + GRACE, 3.98), later + GRACE);
    assert!(p
        .settle(&mut a, &c, Role::Local, later + GRACE)
        .unwrap()
        .0
        .is_some());
    sync(&b, &mut a);
    sync(&a, &mut b);
    assert_eq!(a.data().alerts, b.data().alerts);
    assert_eq!(a.data().alerts[0].acknowledged_at_ms, Some(t + 10));
    assert_eq!(a.data().alerts[0].signal.as_ref().unwrap().round, 1);
    p.observe(
        a.data(),
        &c,
        &quote(t + HOUR + GRACE, 3.98),
        t + HOUR + GRACE,
    );
    assert_eq!(
        p.settle(&mut a, &c, Role::Local, t + HOUR + GRACE).unwrap(),
        (None, None)
    );
}

#[test]
fn a_thesis_edit_does_not_invalidate_a_concurrent_receipt_even_with_a_later_timestamp() {
    let root = tempfile::tempdir().unwrap();
    let mut a = Profile::local(root.path().join("a")).open(at()).unwrap();
    let mut b = Profile::local(root.path().join("b")).open(at()).unwrap();
    seed(&mut a).unwrap();
    sync(&a, &mut b);
    let t = at();
    let c = Calendar::default();
    let mut p = Book::default();
    edit(&mut a, t + 5, json!({"id":"A","thesis":"补充理由"}));
    edit(&mut b, t - 10, json!({"id":"B","thesis":"另一档"}));
    p.observe(b.data(), &c, &quote(t, 3.98), t);
    p.settle(&mut b, &c, Role::Local, t).unwrap();
    sync(&b, &mut a);
    sync(&a, &mut b);
    assert_eq!(a.data().alerts, b.data().alerts);
    assert!(a.data().alerts[0].outstanding(t + 10));
    assert_eq!(a.data().alerts[0].thesis, "补充理由");
}

#[test]
fn cli_exposes_monitor_state_without_starting_network_work_or_writing_to_disk() {
    let path = tempfile::tempdir().unwrap();
    let mut desk = Profile::local(path.path().into()).open(at()).unwrap();
    let mut monitor = Market::new(path.path());
    let status = |d: &Desk, m: Option<&Market>, t| prices::monitor(d, m, t);
    assert_eq!(status(&desk, None, at())["state"], "stopped");
    assert_eq!(status(&desk, Some(&monitor), at())["state"], "idle");
    seed(&mut desk).unwrap();
    let before = std::fs::read(desk.path()).unwrap();
    assert_eq!(status(&desk, Some(&monitor), at() - DAY)["state"], "closed");
    assert_eq!(
        status(&desk, Some(&monitor), at() - DAY)["next_open_ms"],
        at() - 30 * MINUTE
    );
    assert_eq!(status(&desk, Some(&monitor), at())["state"], "active");
    assert!(!monitor.loading());
    monitor.checked = Some(at());
    assert_eq!(status(&desk, Some(&monitor), at())["checked_at_ms"], at());
    assert_eq!(before, std::fs::read(desk.path()).unwrap());
    desk.save(at(), |w, _| {
        w.preferences.market_paused = true;
        Ok(())
    })
    .unwrap();
    assert_eq!(status(&desk, Some(&monitor), at())["state"], "paused");
}

#[test]
fn scheduler_cancels_pending_work_on_pause_and_does_not_poll_during_closure() {
    let path = tempfile::tempdir().unwrap();
    let mut desk = Profile::local(path.path().into()).open(at()).unwrap();
    let mut monitor = Market::new(path.path());
    let mut sync = Background::default();
    let mut tick =
        |m: &mut Market, d: &mut Desk, time| m.tick(d, &mut sync, Waker::new(|| {}), time);
    assert_eq!(tick(&mut monitor, &mut desk, at()), (None, None));
    seed(&mut desk).unwrap();
    let closed = at() - DAY;
    let (delivery, next) = tick(&mut monitor, &mut desk, closed);
    assert!(delivery.is_none() && next.unwrap() > closed);
    assert_eq!(next, Some(at() - 30 * MINUTE));
    assert_eq!(monitor.watch, ["sh510300"]);
    assert!(!monitor.loading());
    let (tx, rx) = mpsc::channel();
    monitor.mainland.worker = Some(rx);
    tx.send(Batch {
        symbols: monitor.watch.clone(),
        result: Ok(vec![quote(at(), 3.95)]),
    })
    .unwrap();
    desk.save(at(), |w, _| {
        w.preferences.market_paused = true;
        Ok(())
    })
    .unwrap();
    monitor.refresh();
    assert_eq!(tick(&mut monitor, &mut desk, at()), (None, None));
    assert!(desk.quotes.is_empty() && !monitor.loading());
    desk.save(at(), |w, _| {
        w.preferences.market_paused = false;
        Ok(())
    })
    .unwrap();
    for id in ["A", "B"] {
        edit(&mut desk, at(), json!({"id":id,"expires_at_ms":at()+1000}));
    }
    assert_eq!(tick(&mut monitor, &mut desk, at() + 1000), (None, None));
    assert!(monitor.watch.is_empty());
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn paired_trial(t: i64) -> Result<(Desk, bool, &'static str), String> {
    use crate::replica::{validate_room, SyncConfig};
    let env = |k: &str| std::env::var(k).map_err(|_| format!("missing {k}"));
    let alias = env("CHIME_TRIAL_ALIAS")?;
    let room = env("CHIME_TRIAL_GROUP")?;
    validate_room(&room)?;
    assert!(room.starts_with("trial-") && room.len() >= 12);
    let primary = cfg!(target_os = "macos");
    let side = if primary { "mac" } else { "ubuntu" };
    let base = std::path::PathBuf::from(env("CHIME_TRIAL_ROOT")?);
    assert!(base.is_absolute());
    let profile = Profile::local(base.join(&room).join(side));
    assert!(!profile.dir.exists(), "expected a fresh trial profile");
    let mut d = profile.open(t)?;
    d.configure(SyncConfig::relay(&alias, &room))?;
    Ok((d, primary, side))
}

// Real transport, two real OS processes, reproducible prices during a session.
// No quote injection path is compiled into a production binary.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
#[ignore = "Run concurrently on macOS and Linux against the same fresh private trial group"]
fn real_relay_failover() -> Result<(), String> {
    use crate::bridge::Session;
    use std::time::{Duration, Instant};
    let t = at();
    let (mut d, primary, side) = paired_trial(t)?;
    let mut s = Session::new(d.data().sync.clone(), d.device_id())?;
    let c = Calendar::default();
    let mut b = Book::default();
    let mut bg = Background::default();
    let mut sent = Vec::new();
    let mut armed = false;
    let mut second = None;
    let mut third = None;
    let started = Instant::now();
    if primary {
        seed(&mut d)?;
        d.save(t, |w, s| {
            prices::write(
                "price.add",
                json!({"id":"C","code":"510300","direction":"buy_below","target_price":3.50}),
                w,
                s,
            )
        })?;
    }
    loop {
        assert!(
            started.elapsed() < Duration::from_secs(125),
            "timed out: {side} {sent:?}"
        );
        let (batch, report) = s.run(&d.data().journal)?;
        d.receive(&batch)?;
        bg.report = Some(report);
        let now = t + started.elapsed().as_millis() as i64;
        let role = bg.market_role(&d, now);
        if d.data().alerts.len() == 3 {
            let rules = d.data().alerts.clone();
            if primary {
                if !armed && rules[1].thesis == "armed" {
                    assert_eq!(role, Role::Primary);
                    b.observe(d.data(), &c, &quote(now, 3.97), now);
                    armed = true;
                }
                if rules[1].outstanding(now) {
                    assert!(rules[0].acknowledged_at_ms.is_some());
                    d.save(now, |w, s| {
                        prices::write(
                            "price.ack",
                            json!({"id":"B","expected_triggered_at_ms":rules[1].triggered_at_ms}),
                            w,
                            s,
                        )
                    })?;
                }
                if rules[2].thesis == "ready" {
                    assert_eq!(sent, ["A"]);
                    assert_eq!(rules[1].signal.as_ref().unwrap().price, 3.86);
                    println!("macOS delivered A only, Ubuntu delivered B with Mac online. Disconnecting.");
                    break;
                }
            } else {
                if !armed && role == Role::Backup {
                    b.observe(d.data(), &c, &quote(now, 3.98), now);
                    edit(&mut d, now, json!({"id":"B","thesis":"armed"}));
                    armed = true;
                }
                if rules[0].outstanding(now) {
                    assert!(armed && sent.is_empty());
                    d.save(now, |w, s| {
                        prices::write(
                            "price.ack",
                            json!({"id":"A","expected_triggered_at_ms":rules[0].triggered_at_ms}),
                            w,
                            s,
                        )
                    })?;
                    second = Some(now);
                    b.observe(d.data(), &c, &quote(now, 3.86), now);
                }
                if rules[1].acknowledged_at_ms.is_some() && rules[2].thesis.is_empty() {
                    edit(&mut d, now, json!({"id":"C","thesis":"ready"}));
                }
                if rules[2].thesis == "ready" && role == Role::Connecting && third.is_none() {
                    third = Some(now);
                    b.observe(d.data(), &c, &quote(now, 3.50), now);
                }
            }
            if let Some(delivery) = b.settle(&mut d, &c, role, now)?.0 {
                assert_eq!(delivery.ids.len(), 1);
                let id = delivery.ids[0].clone();
                match id.as_str() {
                    "A" => assert!(primary),
                    "B" => {
                        assert!(!primary);
                        assert_eq!(role, Role::Backup);
                        assert!(now - second.unwrap() >= GRACE);
                    }
                    "C" => {
                        assert!(!primary);
                        assert!(third.is_some());
                    }
                    _ => unreachable!(),
                }
                println!("{side} delivered {id} as {role:?} at +{} ms", now - t);
                sent.push(id);
            }
            if third.is_some() && sent.len() >= 2 {
                assert_eq!(sent, ["B", "C"]);
                let history = d.data().history();
                assert_eq!(
                    history
                        .iter()
                        .filter(|r| r.audit.source == "market")
                        .count(),
                    3
                );
                let (_, last) = s.run(&d.data().journal)?;
                assert!(last.sent > 0);
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    Ok(())
}

// Uses the same workers and ordering as Chime's event loop. Collect the
// notification instead of opening a window on either user's real desktop.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
#[ignore = "Requires a fresh two-device trial, real network and CHIME_EXPECT_LIVE=0 or 1"]
fn real_market_pair() -> Result<(), String> {
    live_pair_for("sh510300")
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
#[ignore = "Requires a separate fresh paired trial and a live or closed Hong Kong feed"]
fn real_hong_kong_pair() -> Result<(), String> {
    live_pair_for("hk00700")
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn live_pair_for(symbol: &str) -> Result<(), String> {
    use crate::calendar::now_ms;
    use std::time::{Duration, Instant};

    let live = match std::env::var("CHIME_EXPECT_LIVE").as_deref() {
        Ok("0") => false,
        Ok("1") => true,
        _ => return Err("choose CHIME_EXPECT_LIVE=0 (closed) or 1 (live)".into()),
    };
    let (mut d, primary, side) = paired_trial(now_ms())?;
    let mut market = Market::new(d.path().parent().unwrap());
    assert_eq!(
        market
            .session
            .as_ref()
            .unwrap()
            .for_symbol(symbol)
            .open(now_ms()),
        live
    );
    let mut bg = Background::default();
    let (tx, rx) = mpsc::channel();
    let wake = Waker::new(move || {
        let _ = tx.send(());
    });
    let started = Instant::now();
    let mut prints = BTreeSet::new();
    let mut delivered = 0;
    let mut observed = None;
    let mut manual = false;
    loop {
        let now = now_ms();
        assert!(started.elapsed() < Duration::from_secs(125),
            "{side} timed out, prints={prints:?}, deliveries={delivered}, market={:?}, sync={:?} {:?}",
            market.error, bg.error, bg.report);
        bg.update(&mut d, wake.clone(), now);
        if primary && d.data().alerts.is_empty() && bg.report.as_ref().is_some_and(|r| r.online) {
            // A test-only level below the instrument's usual prints exercises the
            // real signal path without a simulated tick or a brokerage API.
            d.save(now, |w, s| {
                let rule = json!({"id":"trial","code":&symbol[2..],"direction":"sell_above","target_price":0.001});
                prices::write("price.add",rule,w,s)
            })?;
        }
        if !live && !manual && !d.data().alerts.is_empty() {
            assert!(!market.loading());
            market.refresh();
            manual = true;
        }
        let (notice, _) = market.tick(&mut d, &mut bg, wake.clone(), now);
        if let Some(n) = notice {
            assert!(primary && live);
            assert_eq!(n.ids, ["trial"]);
            delivered += 1;
        }
        if let Some(q) = d.quotes.get(symbol) {
            let fresh = market.fresh_for(symbol, now, q.at_ms);
            if !live || fresh {
                assert_eq!(fresh, live);
                if prints.insert(q.at_ms) {
                    println!(
                        "{side} independently read {symbol} {} {} fresh={fresh} lag_ms={}",
                        q.source,
                        q.at_ms,
                        now - q.at_ms
                    );
                }
                observed.get_or_insert(now);
            }
        }
        if !primary && live && observed.is_some() {
            if let Some(rule) = d.data().alerts.first().filter(|r| r.outstanding(now)) {
                let ack = json!({"id":"trial","expected_triggered_at_ms":rule.triggered_at_ms});
                d.save(now, |w, s| prices::write("price.ack", ack, w, s))?;
            }
        }
        bg.publish(&d);
        let done = if live {
            prints.len() >= 2
                && observed.is_some_and(|start| now - start > GRACE + 1_000)
                && d.data().alerts[0].acknowledged_at_ms.is_some()
        } else {
            !prints.is_empty() && !market.loading()
        };
        if done && !bg.checking && bg.report.as_ref().is_some_and(|r| r.confirmed) {
            let history = d.data().history();
            assert_eq!(
                history
                    .iter()
                    .filter(|h| h.audit.source == "market")
                    .count(),
                usize::from(live)
            );
            assert_eq!(delivered, usize::from(primary && live));
            assert_eq!(d.data().alerts[0].signal.is_some(), live);
            assert_eq!(history.len(), if live { 3 } else { 1 });
            println!(
                "{side} verified {delivered} local deliveries and {} shared changes",
                history.len()
            );
            break;
        }
        let _ = rx.recv_timeout(Duration::from_millis(250));
    }
    Ok(())
}

#[test]
fn failed_batches_still_retry_within_the_final_print_window() {
    let dir = tempfile::tempdir().unwrap();
    let mut d = Profile::local(dir.path().to_owned()).open(at()).unwrap();
    seed(&mut d).unwrap();
    let mut m = Market::new(dir.path());
    let mut bg = Background::default();
    let close = at() + 5 * HOUR;
    m.tick(&mut d, &mut bg, Waker::new(|| {}), at() - HOUR);
    for t in [close - 10_000, close + 1000] {
        let (tx, rx) = mpsc::channel();
        drop(tx);
        m.mainland.worker = Some(rx);
        m.mainland.failures = 2;
        m.missing.insert("sh510300".to_owned());
        let (notice, next) = m.tick(&mut d, &mut bg, Waker::new(|| {}), t);
        assert!(notice.is_none() && !m.loading());
        assert_eq!(next, Some(if t < close { close } else { t + PERIOD }));
        assert_eq!(next, Some(m.mainland.next));
    }
}

#[test]
fn premarket_history_is_deduplicated_local_only_and_never_creates_a_live_price() {
    use crate::briefing::{report, Slot};
    let dir = tempfile::tempdir().unwrap();
    let now = at() - 50 * MINUTE;
    let mut d = Profile::local(dir.path().to_owned()).open(now).unwrap();
    seed(&mut d).unwrap();
    let mut m = Market::new(dir.path());
    let previous = crate::exchange::shanghai(now - 3 * DAY).unwrap().date();
    let (day, missing) = m.reference_request(&d, now).unwrap();
    assert_eq!(day, previous);
    assert_eq!(missing, ["sh510300"]);
    let data = d.data().clone();
    m.save_references(
        &d,
        now,
        day,
        vec![("sh510300".into(), 3.91), ("sz000001".into(), 9.)],
    )
    .unwrap();
    assert_eq!(d.data(), &data);
    assert!(d.quotes.is_empty());
    assert!(m.book.pending.is_empty());
    assert_eq!(m.close_on("sz000001", day), None);
    assert!(m.reference_request(&d, now).is_none());
    let mut reopened = Market::new(dir.path());
    assert_eq!(
        report(&d, &reopened, Slot::Morning, now)
            .unwrap()
            .near
            .len(),
        2
    );
    assert_eq!(reopened.close_on("sh510300", day), Some(3.91));
    // Unexpected data must not overwrite the saved reference for this day.
    reopened
        .save_references(&d, now, day, vec![("sh510300".into(), 4.3)])
        .unwrap();
    assert_eq!(reopened.close_on("sh510300", day), Some(3.91));
    let mut fresh = Market::new(&dir.path().join("other"));
    d.update(|w| {
        w.preferences.market_paused = true;
        Ok(())
    })
    .unwrap();
    assert!(fresh.reference_request(&d, now).is_none());
    fresh
        .save_references(&d, now, day, vec![("sh510300".into(), 3.91)])
        .unwrap();
    assert!(fresh.close_on("sh510300", day).is_none());
    d.update(|w| {
        w.preferences.market_paused = false;
        Ok(())
    })
    .unwrap();
    fresh
        .save_references(
            &d,
            now,
            day.pred_opt().unwrap(),
            vec![("sh510300".into(), 3.91)],
        )
        .unwrap();
    assert!(fresh
        .close_on("sh510300", day.pred_opt().unwrap())
        .is_none());
    assert!(fresh.reference_request(&d, at()).is_none());
}

#[test]
#[ignore = "One public historical ETF daily bar over HTTPS, temporary workspace only"]
fn historical_reference_from_provider() {
    use crate::briefing::{report, Slot};
    let dir = tempfile::tempdir().unwrap();
    let now = at() - 51 * MINUTE;
    let mut d = Profile::local(dir.path().to_owned()).open(now).unwrap();
    seed(&mut d).unwrap();
    let before = std::fs::read(d.path()).unwrap();
    let mut m = Market::new(dir.path());
    let (tx, rx) = mpsc::channel();
    m.request_reference(
        &d,
        now,
        Waker::new(move || {
            let _ = tx.send(());
        }),
    );
    rx.recv_timeout(std::time::Duration::from_secs(8)).unwrap();
    m.poll_reference(&d, now + 5_000).unwrap();
    let prior = chrono::NaiveDate::from_ymd_opt(2026, 12, 25).unwrap();
    assert!((m.close_on("sh510300", prior).expect("actual daily bar") - 3.978).abs() < 1e-6);
    let digest = report(&d, &m, Slot::Morning, now + MINUTE).unwrap();
    assert_eq!(digest.missing, 0);
    assert_eq!(digest.near.len(), 1);
    assert!(d.quotes.is_empty() && m.book.pending.is_empty());
    assert_eq!(std::fs::read(d.path()).unwrap(), before);
}
