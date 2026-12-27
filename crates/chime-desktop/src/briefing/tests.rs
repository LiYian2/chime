use super::*;
use crate::{
    agent::prices,
    calendar::{DAY, MINUTE},
    market::Role,
    workspace::Profile,
};

fn time(date: &str, hm: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(&format!("{date}T{hm}:00+08:00"))
        .unwrap()
        .timestamp_millis()
}
fn watched(dir: &std::path::Path, now: i64) -> (Desk, Market) {
    let mut d = Profile::local(dir.to_owned()).open(now).unwrap();
    d.save(now - DAY, |w, s| {
        prices::write(
            "price.add",
            json!({"code":"510300", "target_price":3.95,
            "direction":"buy_below","expires_at_ms":now+DAY}),
            w,
            s,
        )?;
        Ok(())
    })
    .unwrap();
    (d, Market::new(dir))
}

#[test]
fn morning_runs_only_in_its_exchange_window_waits_for_one_reference_and_survives_restart() {
    let dir = tempfile::tempdir().unwrap();
    let now = time("2026-12-28", "09:10");
    let (mut d, m) = watched(dir.path(), now);
    let mut s = Schedule::default();
    let mut tick = |t| s.tick(&mut d, &m, Role::Local, t).unwrap();
    let p = tick(now - 2 * MINUTE);
    assert_eq!(p.next, Some(now - MINUTE));
    assert!(!p.fetch_reference);
    let pre = tick(now - MINUTE);
    assert!(pre.fetch_reference && pre.message.is_none());
    assert!(!tick(now - 10_000).fetch_reference);
    let msg = tick(now).message.unwrap();
    assert_eq!(msg.slot, Slot::Morning);
    assert!(msg.body.contains("1 档快到期") && !msg.body.contains("510300"));
    let mut d = Profile::local(dir.path().to_owned()).open(now).unwrap();
    let replay = Schedule::default()
        .tick(&mut d, &m, Role::Local, now + 1)
        .unwrap();
    assert!(replay.message.is_none() && !replay.fetch_reference);
    for t in [now - 2 * DAY, now + 15 * MINUTE] {
        let temp = tempfile::tempdir().unwrap();
        let (mut desk, market) = watched(temp.path(), t);
        let p = Schedule::default()
            .tick(&mut desk, &market, Role::Local, t)
            .unwrap();
        assert!(p.message.is_none() && !p.fetch_reference);
    }
}

fn priced(d: &mut Desk, now: i64) {
    d.quotes.insert(
        "sh510300".into(),
        crate::quotes::Quote {
            symbol: "sh510300".into(),
            name: "样例".into(),
            price: 3.96,
            open: 4.,
            previous_close: Some(4.),
            at_ms: now,
            source: "tencent".into(),
        },
    );
}

#[test]
fn focus_is_opt_in_uses_current_prices_and_stops_at_the_auction() {
    let date = "2026-12-28";
    for (choice, minute) in [(Focus::At1450, "14:50"), (Focus::At1455, "14:55")] {
        let now = time(date, minute);
        let dir = tempfile::tempdir().unwrap();
        let (mut d, mut m) = watched(dir.path(), now);
        priced(&mut d, now);
        let mut s = Schedule::default();
        assert!(s
            .tick(&mut d, &m, Role::Local, now)
            .unwrap()
            .message
            .is_none());
        d.update(|w| {
            w.preferences.brief.focus = choice;
            Ok(())
        })
        .unwrap();
        assert!(report(&d, &m, Slot::Focus, now).unwrap().near.len() == 1);
        m.missing.insert("sh510300".into());
        assert!(report(&d, &m, Slot::Focus, now).unwrap().near.is_empty());
        m.missing.clear();
        d.update(|w| {
            w.preferences.market_paused = true;
            Ok(())
        })
        .unwrap();
        assert!(report(&d, &m, Slot::Focus, now).unwrap().near.is_empty());
        assert!(s
            .tick(&mut d, &m, Role::Local, now)
            .unwrap()
            .message
            .is_none());
        d.update(|w| {
            w.preferences.market_paused = false;
            Ok(())
        })
        .unwrap();
        assert_eq!(
            s.tick(&mut d, &m, Role::Local, now - 1).unwrap().next,
            Some(now)
        );
        let msg = s
            .tick(&mut d, &m, Role::Local, now)
            .unwrap()
            .message
            .unwrap();
        assert_eq!(msg.slot, Slot::Focus);
        assert!(msg.body.contains("1 档接近"));
        let next = time("2026-12-29", "14:57");
        priced(&mut d, next);
        assert!(s
            .tick(&mut d, &m, Role::Local, next)
            .unwrap()
            .message
            .is_none());
    }
}

#[test]
fn primary_recap_after_close_cancels_the_backup_and_late_wakes_stay_quiet() {
    let dir = tempfile::tempdir().unwrap();
    let now = time("2026-12-28", "15:05");
    let (mut a, m) = watched(&dir.path().join("a"), now);
    let mut b = Profile::local(dir.path().join("b")).open(now).unwrap();
    a.update(|w| {
        w.daily.advance(trading_date(now));
        w.daily.reached.insert("510300 ≤ 3.950".into(), true);
        Ok(())
    })
    .unwrap();
    let sync = |a: &Desk, b: &mut Desk| {
        b.receive(&a.data().journal.since(&b.data().journal.heads()).unwrap())
            .unwrap();
    };
    sync(&a, &mut b);
    let mut primary = Schedule::default();
    let mut backup = Schedule::default();
    let before = primary.tick(&mut a, &m, Role::Primary, now - 1).unwrap();
    assert_eq!(before.next, Some(now));
    assert!(before.message.is_none());
    let wait = backup.tick(&mut b, &m, Role::Backup, now).unwrap();
    assert!(wait.message.is_none() && wait.request_sync);
    assert_eq!(wait.next, Some(now + 24_000));
    let recap = primary
        .tick(&mut a, &m, Role::Primary, now)
        .unwrap()
        .message
        .unwrap();
    assert_eq!(recap.slot, Slot::Close);
    assert!(recap.body.contains("触及 1 档") && !recap.body.contains("510300"));
    sync(&a, &mut b);
    let later = backup.tick(&mut b, &m, Role::Backup, now + 24_000).unwrap();
    assert!(later.message.is_none() && later.next.unwrap() > now + 24_000);
    let (mut lone, _) = watched(&dir.path().join("lone"), now);
    lone.update(|w| {
        w.daily.reached = a.data().daily.reached.clone();
        w.daily.day = trading_date(now);
        Ok(())
    })
    .unwrap();
    let mut grace = Schedule::default();
    assert!(grace
        .tick(&mut lone, &m, Role::Local, now + 2 * HOUR)
        .unwrap()
        .message
        .is_none());
    assert_eq!(
        grace
            .tick(&mut lone, &m, Role::Connecting, now)
            .unwrap()
            .next,
        Some(now + 4_000)
    );
    assert!(grace
        .tick(&mut lone, &m, Role::Connecting, now + 4_000)
        .unwrap()
        .message
        .is_some());
}

#[test]
fn missing_next_year_prompts_once_locally_and_new_calendar_silences_it() {
    let dir = tempfile::tempdir().unwrap();
    let now = time("2027-12-01", "09:00");
    let (mut d, m) = watched(dir.path(), now);
    let mut s = Schedule::default();
    assert_eq!(
        s.tick(&mut d, &m, Role::Local, now - 1).unwrap().next,
        Some(now)
    );
    let before = d.data().journal.clone();
    let alert = s
        .tick(&mut d, &m, Role::Local, now)
        .unwrap()
        .message
        .unwrap();
    assert_eq!(alert.slot, Slot::Morning);
    assert_eq!(alert.calendar_year, Some(2028));
    assert_eq!(before, d.data().journal);
    let mut d = Profile::local(dir.path().to_owned()).open(now).unwrap();
    assert!(Schedule::default()
        .tick(&mut d, &m, Role::Local, now + 1)
        .unwrap()
        .message
        .is_none());

    let covered = tempfile::tempdir().unwrap();
    std::fs::write(
        covered.path().join("exchange-calendar.json"),
        r#"{"complete_years":[2028],"closed":["2028-01-03"]}"#,
    )
    .unwrap();
    let (mut d, ms) = watched(covered.path(), now);
    assert!(Schedule::default()
        .tick(&mut d, &ms, Role::Local, now)
        .unwrap()
        .message
        .is_none());
    let y = time("2028-01-03", "10:30");
    let (mut unpatched, mc) = watched(&dir.path().join("c"), y);
    assert_eq!(
        Schedule::default()
            .tick(&mut unpatched, &mc, Role::Local, y)
            .unwrap()
            .message
            .unwrap()
            .calendar_year,
        Some(2028)
    );
}

#[test]
fn quiet_windows_rearm_for_tomorrow_and_empty_profiles_need_no_timer() {
    let dir = tempfile::tempdir().unwrap();
    let now = time("2026-12-28", "15:05");
    let mut d = Profile::local(dir.path().to_owned()).open(now).unwrap();
    let m = Market::new(dir.path());
    let mut s = Schedule::default();
    assert!(s.tick(&mut d, &m, Role::Local, now).unwrap().next.is_none());
    let (mut d, m) = watched(&dir.path().join("b"), now);
    d.update(|w| {
        w.preferences.brief.morning = false;
        w.alerts[0].expires_at_ms = None;
        Ok(())
    })
    .unwrap();
    let p = s.tick(&mut d, &m, Role::Local, now).unwrap();
    assert!(p.message.is_none());
    assert_eq!(p.next, Some(now + DAY));
}
