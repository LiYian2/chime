use chime_core::price_delta::PriceDelta;
use chime_core::StockAlertRecord;

fn rule(id: &str, price: f64) -> StockAlertRecord {
    serde_json::from_value(serde_json::json!({
        "id": id, "code": "510300", "market_symbol": "sh510300",
        "direction": "buy_below", "target_price": price,
        "triggered_at_ms": 100, "last_price": 4.01, "last_quote_at_ms": 98,
        "updated_at_ms": 100, "updated_by": "seed"
    }))
    .unwrap()
}

#[test]
fn hong_kong_rules_replay_alongside_mainland_codes_without_aliases() {
    let mut original = rule("mainland", 7.15);
    original.code = "000700".into();
    original.market_symbol = "sz000700".into();
    let mut hk = rule("hong-kong", 6.735);
    hk.code = "00700".into();
    hk.market_symbol = "hk00700".into();
    let mut book = vec![original.clone()];
    let batch = PriceDelta::between(&[], &[hk.clone()]).unwrap();
    batch.apply(&mut book).unwrap();
    batch.apply(&mut book).unwrap();
    assert_eq!(book, [original, hk.clone()]);
    for (code, symbol) in [
        ("00700", "sz00700"),
        ("000700", "hk000700"),
        ("00700", "hk00005"),
        ("00000", "hk00000"),
        ("80700", "hk80700"),
        ("90001", "hk90001"),
        ("7O000", "hk7O000"),
    ] {
        let mut malformed = hk.clone();
        malformed.id = "invalid".into();
        malformed.code = code.into();
        malformed.market_symbol = symbol.into();
        let unchanged = book.clone();
        assert!(PriceDelta::between(&[], &[malformed])
            .unwrap()
            .apply(&mut book)
            .is_err());
        assert_eq!(book, unchanged);
    }
}

#[test]
fn bootstrap_and_replay_independent_levels_with_a_small_delta() {
    let initial = [rule("first", 3.95), rule("second", 3.85)];
    let mut book = Vec::new();
    let bootstrap = PriceDelta::between(&[], &initial).unwrap();
    bootstrap.apply(&mut book).unwrap();
    assert_eq!(book, initial);
    let mut next = initial.clone();
    next[1].acknowledged_at_ms = Some(120);
    let bytes = serde_json::to_string(&PriceDelta::between(&initial, &next).unwrap()).unwrap();
    assert!(!bytes.contains("first"));
    let change: PriceDelta = serde_json::from_str(&bytes).unwrap();
    change.apply(&mut book).unwrap();
    change.apply(&mut book).unwrap();
    assert_eq!(book, next);
    assert!(PriceDelta::between(&book, &next).is_none());
}

fn concurrently(
    initial: &StockAlertRecord,
    left: &StockAlertRecord,
    right: &StockAlertRecord,
) -> [StockAlertRecord; 2] {
    let initial = std::slice::from_ref(initial);
    let left = PriceDelta::between(initial, std::slice::from_ref(left)).unwrap();
    let right = PriceDelta::between(initial, std::slice::from_ref(right)).unwrap();
    [(&left, &right), (&right, &left)].map(|(first, second)| {
        let mut book = initial.to_vec();
        first.apply(&mut book).unwrap();
        second.apply(&mut book).unwrap();
        assert_eq!(book.len(), 1);
        book.pop().unwrap()
    })
}

#[test]
fn legacy_exchange_does_not_publish_managed_levels_or_poison_the_next_import() {
    use chime_core::{LocalFileSyncTransport, SyncEnvelope, SyncTransport};
    let dir = tempfile::tempdir().unwrap();
    let file = LocalFileSyncTransport::new(dir.path().join("rules.json"));
    let mut packet = SyncEnvelope::new("host", 100);
    let mut auto = rule("auto-a", 3.95);
    auto.auto_selected = Some(true);
    let manual = rule("user", 3.98);
    packet.stock_alerts = vec![auto, manual.clone()];
    file.push(&packet).unwrap();
    let recovered = file.pull().unwrap().unwrap();
    assert_eq!(recovered.stock_alerts, [manual]);
    let restored =
        chime_core::price_delta::merge_import(&packet.stock_alerts, &recovered.stock_alerts)
            .unwrap();
    assert_eq!(restored, packet.stock_alerts);
}

#[test]
fn legacy_import_cannot_claim_or_rewrite_an_automatic_rule() {
    use chime_core::price_delta::merge_import;
    let mut auto = rule("auto-dce05453-b692-51e7-9577-86b87f3789e1", 3.95);
    auto.auto_selected = Some(true);
    assert!(merge_import(&[], std::slice::from_ref(&auto)).is_err());
    let mut spoof = auto.clone();
    spoof.auto_selected = None;
    spoof.deleted = true;
    assert!(merge_import(std::slice::from_ref(&auto), &[spoof]).is_err());
    let other = rule("manual", 4.20);
    let merged = merge_import(std::slice::from_ref(&auto), std::slice::from_ref(&other)).unwrap();
    assert_eq!(merged, [auto, other]);
}

#[test]
fn an_old_manual_id_that_looks_automatic_stays_manual_in_either_replay_order() {
    let mut old = rule("auto-a1b2c3d4-1111-4111-8111-000000000042", 3.91);
    old.thesis = "user choice".into();
    let mut auto = rule(&old.id, 3.95);
    auto.updated_at_ms = 200;
    auto.auto_selected = Some(true);
    let manual = PriceDelta::between(&[], std::slice::from_ref(&old)).unwrap();
    let managed = PriceDelta::between(&[], std::slice::from_ref(&auto)).unwrap();
    let mut later = auto.clone();
    later.deleted = true;
    let deletion = PriceDelta::between(&[auto], &[later]).unwrap();
    for (left, right) in [(&manual, &managed), (&managed, &manual)] {
        let mut merged = vec![];
        left.apply(&mut merged).unwrap();
        right.apply(&mut merged).unwrap();
        deletion.apply(&mut merged).unwrap();
        assert_eq!(merged, std::slice::from_ref(&old));
    }
}

#[test]
fn automatic_membership_is_an_edit_even_when_both_stamps_share_a_millisecond() {
    let mut initial = rule("a", 3.95);
    initial.auto_selected = Some(true);
    let mut removed = initial.clone();
    removed.auto_selected = Some(false);
    let mut ack = initial.clone();
    ack.acknowledged_at_ms = Some(110);
    for merged in concurrently(&initial, &removed, &ack) {
        assert_eq!(merged.auto_selected, Some(false));
        assert_eq!(merged.acknowledged_at_ms, Some(110));
    }
}

#[test]
fn new_quotes_and_thesis_edits_preserve_confirmation_in_either_replay_order() {
    let initial = rule("one", 3.95);
    let mut acknowledged = initial.clone();
    acknowledged.acknowledged_at_ms = Some(130);
    acknowledged.updated_at_ms = 130;
    acknowledged.updated_by = "mac".into();
    let mut revised = initial.clone();
    revised.thesis = "新备注".into();
    revised.updated_at_ms = 110;
    revised.updated_by = "ubuntu".into();
    revised.last_quote_at_ms = Some(105);
    revised.last_price = Some(4.02);
    for merged in concurrently(&initial, &acknowledged, &revised) {
        assert_eq!(merged.acknowledged_at_ms, Some(130));
        assert_eq!(merged.last_price, Some(4.02));
        assert_eq!(merged.thesis, "新备注");
    }
    let mut fresher = initial.clone();
    fresher.last_price = Some(4.03);
    fresher.last_quote_at_ms = Some(110);
    for merged in concurrently(&initial, &fresher, &revised) {
        assert_eq!(merged.last_price, Some(4.03));
        assert_eq!(merged.thesis, "新备注");
    }
}

#[test]
fn an_old_confirmation_cannot_silence_a_later_event_or_a_retarget() {
    let initial = rule("one", 3.95);
    let mut acknowledged = initial.clone();
    acknowledged.acknowledged_at_ms = Some(150);
    let mut new_event = initial.clone();
    new_event.triggered_at_ms = Some(120);
    for merged in concurrently(&initial, &acknowledged, &new_event) {
        assert_eq!(merged.triggered_at_ms, Some(120));
        assert_eq!(merged.acknowledged_at_ms, None);
    }
    let mut retargeted = initial.clone();
    retargeted.target_price = 3.90;
    for merged in concurrently(&initial, &acknowledged, &retargeted) {
        assert_eq!(merged.target_price, 3.90);
        assert_eq!(merged.triggered_at_ms, None);
        assert_eq!(merged.acknowledged_at_ms, None);
    }
    let mut update = acknowledged.clone();
    update.triggered_at_ms = Some(160);
    let mut book = vec![acknowledged.clone()];
    PriceDelta::between(&book, &[update])
        .unwrap()
        .apply(&mut book)
        .unwrap();
    assert_eq!(book[0].triggered_at_ms, Some(160));
    assert_eq!(book[0].acknowledged_at_ms, None);
}

#[test]
fn deleted_rules_stay_deleted_after_concurrent_edits_and_stale_snapshots() {
    let initial = rule("one", 3.95);
    let mut deleted = initial.clone();
    deleted.deleted = true;
    let mut edit = initial.clone();
    edit.target_price = 3.90;
    edit.updated_at_ms = 160;
    for merged in concurrently(&initial, &deleted, &edit) {
        assert!(merged.deleted);
    }
    let mut book = vec![initial.clone()];
    PriceDelta::between(&book, &[])
        .unwrap()
        .apply(&mut book)
        .unwrap();
    PriceDelta::between(&[], &[edit])
        .unwrap()
        .apply(&mut book)
        .unwrap();
    assert_eq!(book.len(), 1);
    assert!(book[0].deleted);
}

#[test]
fn explicit_import_is_additive_and_compares_quotes_events_and_rules_separately() {
    use chime_core::price_delta::merge_import;
    let mut first = rule("one", 3.95);
    first.acknowledged_at_ms = Some(115);
    let second = rule("two", 3.85);
    let local = [first.clone(), second.clone()];
    let mut fresh = first.clone();
    fresh.acknowledged_at_ms = None;
    fresh.last_price = Some(3.99);
    fresh.last_quote_at_ms = Some(140);
    fresh.updated_at_ms = 141;
    fresh.thesis = "新备注".into();
    let mut expected = fresh.clone();
    expected.acknowledged_at_ms = Some(115);
    let merged = merge_import(&local, &[fresh.clone()]).unwrap();
    assert_eq!(merged, [expected, second.clone()]);
    assert_eq!(merge_import(&[fresh], &local).unwrap(), merged);
    assert_eq!(merge_import(&merged, &local).unwrap(), merged);

    let mut changed = first;
    changed.updated_at_ms = 142;
    changed.target_price = 4.00;
    let retargeted = merge_import(&merged, std::slice::from_ref(&changed)).unwrap();
    assert_eq!(retargeted[0].target_price, 4.00);
    assert_eq!(retargeted[0].triggered_at_ms, None);
    assert_eq!(retargeted[0].acknowledged_at_ms, None);
    assert_eq!(retargeted[0].last_price, Some(3.99));
    assert_eq!(merge_import(&retargeted, &local).unwrap(), retargeted);
    assert_eq!(merge_import(&retargeted, &[changed]).unwrap(), retargeted);
}

#[test]
fn invalid_changes_do_not_partially_modify_the_book_or_accept_duplicate_ids() {
    use chime_core::price_delta::merge_import;
    let local = [rule("one", 3.95)];
    let extra = rule("two", 3.85);
    let mut invalid_event = rule("late", 3.50);
    invalid_event.triggered_at_ms = None;
    invalid_event.acknowledged_at_ms = Some(170);
    let mut nonfinite = rule("x", 4.0);
    nonfinite.target_price = f64::NAN;
    for broken in [
        rule(" ", 4.0),
        nonfinite,
        rule("x", 0.0),
        invalid_event,
        extra.clone(),
    ] {
        let changes = [extra.clone(), broken];
        assert!(merge_import(&local, &changes).is_err());
        let mut book = local.to_vec();
        let delta = PriceDelta::between(&[], &changes).unwrap();
        assert!(delta.apply(&mut book).is_err());
        assert_eq!(book, local);
    }
}

#[test]
fn a_new_trigger_beats_a_newer_note_without_inheriting_its_acknowledgment() {
    use chime_core::price_delta::merge_import;
    let mut note = rule("one", 3.95);
    note.acknowledged_at_ms = Some(115);
    note.updated_at_ms = 150;
    note.thesis = "新备注".into();
    let mut event = note.clone();
    event.triggered_at_ms = Some(130);
    event.updated_at_ms = 130;
    event.thesis.clear();
    let received = merge_import(&[note.clone()], std::slice::from_ref(&event)).unwrap();
    assert_eq!(received[0].thesis, note.thesis);
    assert_eq!(received[0].triggered_at_ms, Some(130));
    assert_eq!(received[0].acknowledged_at_ms, None);
    assert_eq!(merge_import(&received, &[event]).unwrap(), received);
}

fn target_history() -> [StockAlertRecord; 3] {
    let first = rule("level", 3.95);
    let mut alternate = first.clone();
    alternate.target_price = 3.85;
    alternate.updated_at_ms = 200;
    alternate.triggered_at_ms = None;
    let mut returned = alternate.clone();
    returned.target_price = 3.95;
    returned.updated_at_ms = 300;
    [first, alternate, returned]
}

#[test]
fn an_old_import_cannot_restore_a_trigger_when_a_level_returns_to_its_original_price() {
    use chime_core::price_delta::merge_import;
    let [mut first, alternate, returned] = target_history();
    first.acknowledged_at_ms = Some(120);
    let book = merge_import(std::slice::from_ref(&first), &[alternate]).unwrap();
    let book = merge_import(&book, std::slice::from_ref(&returned)).unwrap();
    assert_eq!(book, [returned]);
    assert_eq!(
        merge_import(&book, std::slice::from_ref(&first)).unwrap(),
        book
    );

    // The trigger's own time wins even if a fresh observation kept its old rule stamp.
    first.triggered_at_ms = Some(310);
    first.acknowledged_at_ms = None;
    let received = merge_import(&book, &[first]).unwrap();
    assert_eq!(received[0].triggered_at_ms, Some(310));
    assert_eq!(received[0].updated_at_ms, 300);
}

#[test]
fn a_concurrent_native_receipt_cannot_revive_the_old_event_after_a_round_trip() {
    let [first, alternate, returned] = target_history();
    let mut book = vec![first.clone()];
    for next in [alternate, returned.clone()] {
        PriceDelta::between(&book, &[next])
            .unwrap()
            .apply(&mut book)
            .unwrap();
    }

    let mut acknowledgment = first.clone();
    acknowledgment.acknowledged_at_ms = Some(410);
    acknowledgment.last_quote_at_ms = Some(405);
    acknowledgment.last_price = Some(4.05);
    let stale = PriceDelta::between(std::slice::from_ref(&first), &[acknowledgment]).unwrap();
    stale.apply(&mut book).unwrap();
    assert_eq!(book[0].last_price, Some(4.05));
    assert_eq!(book[0].triggered_at_ms, None);
    assert_eq!(book[0].acknowledged_at_ms, None);

    let mut fresh = returned.clone();
    fresh.triggered_at_ms = Some(420);
    let fresh_event = PriceDelta::between(
        std::slice::from_ref(&returned),
        std::slice::from_ref(&fresh),
    )
    .unwrap();
    fresh_event.apply(&mut book).unwrap();
    stale.apply(&mut book).unwrap();
    assert_eq!(book[0].triggered_at_ms, Some(420));
    assert_eq!(book[0].acknowledged_at_ms, None);
    let mut early_clock = fresh.clone();
    early_clock.acknowledged_at_ms = Some(390);
    PriceDelta::between(&[fresh], &[early_clock])
        .unwrap()
        .apply(&mut book)
        .unwrap();
    assert_eq!(book[0].acknowledged_at_ms, Some(390));
}

#[test]
fn a_stale_receipt_does_not_advance_the_definition_clock_or_suppress_current_observations() {
    let [first, _, returned] = target_history();
    let mut book = vec![returned.clone()];
    let mut legacy_receipt = first.clone();
    legacy_receipt.updated_at_ms = 500;
    legacy_receipt.acknowledged_at_ms = Some(500);
    PriceDelta::between(&[first], &[legacy_receipt])
        .unwrap()
        .apply(&mut book)
        .unwrap();
    assert_eq!(book[0], returned);

    // A slow observer of the latest definition may use an earlier wall time.
    let mut observed = returned.clone();
    observed.triggered_at_ms = Some(295);
    PriceDelta::between(&[returned], &[observed.clone()])
        .unwrap()
        .apply(&mut book)
        .unwrap();
    assert_eq!(book[0], observed);
}
