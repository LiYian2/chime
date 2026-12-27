use chime_core::{alarm_delta::AlarmDelta, reminders::*};

fn delta(before: &ReminderBook, after: &ReminderBook) -> AlarmDelta {
    let change = AlarmDelta::between(before, after).unwrap();
    serde_json::from_slice(&serde_json::to_vec(&change).unwrap()).unwrap()
}

fn replay(base: &ReminderBook, changes: &[&AlarmDelta]) -> ReminderBook {
    let mut book = base.clone();
    for change in changes {
        change.apply(&mut book).unwrap();
    }
    book
}

#[test]
fn bootstrap_and_one_poll_keep_the_original_history_and_transport_only_changes() {
    let fresh = ReminderBook::default();
    let mut mac = fresh.clone();
    mac.add_once("先喝水", Some("todo"), 10, 0).unwrap();
    let queue = mac.queue_hpc("排队", 90, 0).unwrap();
    mac.allocate_hpc(None, "GPU", 0, 100, &[10, 70], 0).unwrap();
    let fired = mac.poll(10).remove(0);
    mac.snooze(&fired.id, 20, 11).unwrap();
    let fired = mac.poll(20).remove(0);
    mac.acknowledge(&fired.id, 21).unwrap();
    let seed = delta(&fresh, &mac);
    let ubuntu = replay(&fresh, &[&seed, &seed]);
    assert_eq!(ubuntu, mac);
    assert!(AlarmDelta::between(&ubuntu, &mac).is_none());
    mac.poll(30);
    let delivery = delta(&ubuntu, &mac);
    assert!(!serde_json::to_string(&delivery).unwrap().contains(&queue));
    assert_eq!(replay(&ubuntu, &[&delivery, &delivery]), mac);
}

#[test]
fn acknowledging_one_grant_warning_suppresses_a_concurrent_snooze_and_stale_fire() {
    let mut book = ReminderBook::default();
    book.allocate_hpc(None, "GPU", 0, 100, &[50, 10], 0)
        .unwrap();
    let plan = book.clone();
    let first = book.poll(50).remove(0);
    let fire = delta(&plan, &book);
    let mut mac = book.clone();
    mac.acknowledge(&first.id, 53).unwrap();
    let ack = delta(&book, &mac);
    let mut ubuntu = book.clone();
    ubuntu.snooze(&first.id, 70, 51).unwrap();
    let snooze = delta(&book, &ubuntu);
    let before_late_delivery = ubuntu.clone();
    ubuntu.poll(70);
    let late = delta(&before_late_delivery, &ubuntu);
    for changes in [
        [&ack, &snooze, &late, &fire],
        [&snooze, &ack, &late, &fire],
        [&snooze, &late, &ack, &fire],
    ] {
        let mut merged = replay(&book, &changes);
        assert_eq!(merged.occurrences[0].status, OccurrenceStatus::Acknowledged);
        assert_eq!(merged.occurrences[0].resolved_at_ms, Some(53));
        assert_eq!(merged.next_wake_ms(), Some(90));
        assert!(merged.unacknowledged().is_empty());
        assert!(merged.poll(75).is_empty());
        assert_eq!(merged.poll(90).len(), 1);
    }
}

#[test]
fn competing_queue_snoozes_leave_exactly_one_check_and_an_ack_can_retire_it() {
    let mut source = ReminderBook::default();
    let id = source.queue_hpc("等分配", 100, 0).unwrap();
    let delivery = source.poll(100).remove(0);
    let mut mac = source.clone();
    mac.snooze(&delivery.id, 140, 110).unwrap();
    let first = delta(&source, &mac);
    let mut ubuntu = source.clone();
    ubuntu.snooze(&delivery.id, 160, 112).unwrap();
    let second = delta(&source, &ubuntu);
    for changes in [[&first, &second], [&second, &first]] {
        let mut merged = replay(&source, &changes);
        assert_eq!(merged.upcoming().len(), 1);
        assert_eq!(merged.get(&id).unwrap().status, ReminderStatus::Active);
        let revived = merged.poll(165);
        assert_eq!(revived.len(), 1);
        merged.acknowledge(&revived[0].id, 166).unwrap();
        assert!(merged.unacknowledged().is_empty());
        assert_eq!(merged.get(&id).unwrap().status, ReminderStatus::Active);
    }
}

#[test]
fn duplicate_delivery_after_a_newer_decision_cannot_reopen_an_old_slot() {
    let mut source = ReminderBook::default();
    let id = source.add_once("复习", None, 100, 0).unwrap();
    let seed = delta(&ReminderBook::default(), &source);
    let mut mac = source.clone();
    let first = mac.poll(105).remove(0);
    let first_delivery = delta(&source, &mac);
    let mut ubuntu = source.clone();
    ubuntu.poll(110);
    let duplicate_delivery = delta(&source, &ubuntu);
    let waiting = ubuntu.clone();
    ubuntu.acknowledge(&first.id, 115).unwrap();
    let ack = delta(&waiting, &ubuntu);
    for changes in [
        [&first_delivery, &duplicate_delivery, &ack],
        [&duplicate_delivery, &ack, &first_delivery],
    ] {
        let merged = replay(&source, &changes);
        let merged = replay(&merged, &[&seed]);
        assert!(merged.unacknowledged().is_empty());
        assert!(merged.upcoming().is_empty());
        assert_eq!(merged.get(&id).unwrap().status, ReminderStatus::Completed);
    }
}

#[test]
fn concurrent_reschedules_even_under_the_same_title_keep_one_set_of_warnings() {
    let mut base = ReminderBook::default();
    let id = base.add_once("别忘了", Some("task"), 30, 1).unwrap();
    let mut mac = base.clone();
    mac.reschedule(&id, "新标题", 60, 12).unwrap();
    let mut ubuntu = base.clone();
    ubuntu.reschedule(&id, "别忘了", 90, 13).unwrap();
    let first = delta(&base, &mac);
    let second = delta(&base, &ubuntu);
    for (changes, title, due) in [
        ([&first, &second], "别忘了", 90),
        ([&second, &first], "新标题", 60),
    ] {
        let mut merged = replay(&base, &changes);
        assert_eq!(merged.upcoming().len(), 1);
        assert_eq!(merged.get(&id).unwrap().title, title);
        assert_eq!(merged.next_wake_ms(), Some(due));
        assert_eq!(merged.poll(100).len(), 1);
        assert_eq!(merged.unacknowledged()[0].title, title);
    }
}

#[test]
fn linked_cancellation_survives_another_desktops_edit_but_only_for_its_own_task() {
    let mut book = ReminderBook::default();
    let a = book.add_once("读论文", Some("essay"), 100, 0).unwrap();
    let b = book.add_once("写笔记", Some("essay"), 120, 0).unwrap();
    book.add_once("独立", None, 200, 0).unwrap();
    let mut mac = book.clone();
    mac.cancel_todo("essay", 20);
    let cancelled = delta(&book, &mac);
    let mut ubuntu = book.clone();
    ubuntu.reschedule(&a, "明天继续", 150, 50).unwrap();
    let changed = delta(&book, &ubuntu);
    for changes in [[&changed, &cancelled], [&cancelled, &changed]] {
        let merged = replay(&book, &changes);
        assert_eq!(merged.get(&a).unwrap().status, ReminderStatus::Cancelled);
        assert_eq!(merged.get(&b).unwrap().status, ReminderStatus::Cancelled);
        assert_eq!(merged.next_wake_ms(), Some(200));
        assert_eq!(merged.upcoming().len(), 1);
    }
}

#[test]
fn renewal_supersedes_an_old_expiry_but_never_an_explicit_release() {
    let mut base = ReminderBook::default();
    let id = base
        .allocate_hpc(None, "GPU", 0, 100, &[50, 10], 0)
        .unwrap();
    let mut mac = base.clone();
    mac.allocate_hpc(Some(&id), "GPU +7", 0, 200, &[50, 10], 42)
        .unwrap();
    let renewal = delta(&base, &mac);
    let mut ubuntu = base.clone();
    ubuntu.poll(110);
    let expiry = delta(&base, &ubuntu);
    let mut cancelled = base.clone();
    cancelled.release(&id, 80).unwrap();
    let release = delta(&base, &cancelled);
    for changes in [[&renewal, &expiry], [&expiry, &renewal]] {
        let mut merged = replay(&base, &changes);
        assert_eq!(merged.get(&id).unwrap().status, ReminderStatus::Active);
        assert_eq!(merged.get(&id).unwrap().title, "GPU +7");
        assert_eq!(merged.upcoming().len(), 2);
        assert_eq!(merged.poll(150).len(), 1);
        assert_eq!(merged.poll(190).len(), 1);
        assert!(merged.poll(203).is_empty());
        assert_eq!(merged.get(&id).unwrap().ended_at_ms, Some(200));
    }
    for changes in [
        [&renewal, &release, &expiry],
        [&expiry, &release, &renewal],
        [&release, &renewal, &expiry],
    ] {
        let merged = replay(&base, &changes);
        assert_eq!(merged.get(&id).unwrap().status, ReminderStatus::Released);
        assert_eq!(merged.get(&id).unwrap().ended_at_ms, Some(80));
        assert_eq!(merged.next_wake_ms(), None);
    }
}

#[test]
fn rechecking_an_offline_queue_cannot_undo_a_grant_on_the_other_machine() {
    let mut base = ReminderBook::default();
    let id = base.queue_hpc("等分配", 100, 0).unwrap();
    let mut mac = base.clone();
    mac.allocate_hpc(Some(&id), "A100", 80, 300, &[50, 10], 80)
        .unwrap();
    let grant = delta(&base, &mac);
    let mut ubuntu = base.clone();
    ubuntu.reschedule(&id, "等分配", 150, 90).unwrap();
    let check = delta(&base, &ubuntu);
    for changes in [[&check, &grant], [&grant, &check]] {
        let merged = replay(&base, &changes);
        assert_eq!(merged.get(&id).unwrap().title, "A100");
        assert_eq!(merged.upcoming().len(), 2);
        assert_eq!(merged.next_wake_ms(), Some(250));
    }
}

#[test]
fn the_last_warning_also_supersedes_snoozes_created_on_an_offline_machine() {
    let mut base = ReminderBook::default();
    base.allocate_hpc(None, "GPU", 0, 100, &[50, 10], 0)
        .unwrap();
    let old = base.poll(50).remove(0);
    let mut mac = base.clone();
    mac.snooze(&old.id, 95, 60).unwrap();
    let snooze = delta(&base, &mac);
    let mut ubuntu = base.clone();
    ubuntu.poll(90);
    let final_notice = delta(&base, &ubuntu);
    for changes in [[&snooze, &final_notice], [&final_notice, &snooze]] {
        let mut merged = replay(&base, &changes);
        assert_eq!(merged.unacknowledged().len(), 1);
        assert_eq!(merged.unacknowledged()[0].scheduled_ms, 90);
        assert!(merged.upcoming().is_empty());
        assert!(merged.poll(96).is_empty());
    }
}

#[test]
fn reject_invalid_grants_duplicate_ids_and_orphaned_or_retargeted_receipts_atomically() {
    let mut base = ReminderBook::default();
    base.add_once("读", Some("essay"), 50, 0).unwrap();
    base.add_once("写", None, 60, 0).unwrap();
    let mut fired = base.clone();
    fired.poll(70);
    let mut malformed = fired.clone();
    malformed.occurrences[1].reminder_id = "no-plan".into();
    let mut duplicate = fired.clone();
    duplicate.occurrences[1].id = duplicate.occurrences[0].id.clone();
    let mut changed = fired.clone();
    changed.occurrences[1].due_ms = 55;
    let mut invalid_time = fired.clone();
    invalid_time.occurrences[0].fired_at_ms = None;
    let mut invalid_grant = fired.clone();
    invalid_grant
        .allocate_hpc(None, "HPC", 0, 100, &[10], 0)
        .unwrap();
    invalid_grant.reminders[2].kind = ReminderKind::HpcAllocation {
        start_ms: 120,
        expires_at_ms: 100,
        leads_ms: vec![10],
    };
    for bad in [malformed, duplicate, changed, invalid_time, invalid_grant] {
        let mut target = base.clone();
        assert!(delta(&base, &bad).apply(&mut target).is_err());
        assert_eq!(target, base);
    }
}

#[test]
fn acknowledging_either_offline_follow_up_closes_both_competing_checks() {
    let mut base = ReminderBook::default();
    base.queue_hpc("查队列", 100, 0).unwrap();
    let first = base.poll(100).remove(0);
    let mut mac = base.clone();
    mac.snooze(&first.id, 170, 110).unwrap();
    let one = delta(&base, &mac);
    let mut ubuntu = base.clone();
    ubuntu.snooze(&first.id, 150, 110).unwrap();
    let two = delta(&base, &ubuntu);
    let before = ubuntu.clone();
    let due = ubuntu.poll(150).remove(0);
    let fire = delta(&before, &ubuntu);
    let before = ubuntu.clone();
    ubuntu.acknowledge(&due.id, 151).unwrap();
    let ack = delta(&before, &ubuntu);
    for changes in [
        [&one, &two, &fire, &ack],
        [&two, &one, &fire, &ack],
        [&two, &fire, &ack, &one],
    ] {
        let mut merged = replay(&base, &changes);
        assert!(merged.unacknowledged().is_empty());
        assert_eq!(merged.next_wake_ms(), None);
        assert!(merged.poll(171).is_empty());
    }
}

#[test]
fn malformed_new_plans_cannot_create_ghost_or_out_of_window_notifications() {
    let fresh = ReminderBook::default();
    let mut plan = ReminderBook::default();
    plan.allocate_hpc(None, "GPU", 10, 100, &[10], 10).unwrap();
    let mut missing = plan.clone();
    missing.occurrences.clear();
    let mut outside = plan.clone();
    outside.occurrences[0].due_ms = 110;
    outside.occurrences[0].scheduled_ms = 110;
    let mut changed_title = plan.clone();
    changed_title.occurrences[0].title = "wrong title".into();
    for bad in [missing, outside, changed_title] {
        let mut target = fresh.clone();
        assert!(delta(&fresh, &bad).apply(&mut target).is_err());
        assert_eq!(target, fresh);
    }
}

#[test]
fn all_causal_interleavings_of_an_offline_renewal_and_expired_snoozes_are_replayable() {
    fn interleave(book: ReminderBook, left: &[AlarmDelta], right: &[AlarmDelta]) {
        if left.is_empty() && right.is_empty() {
            assert!(book.unacknowledged().is_empty());
            assert_eq!(book.upcoming().len(), 1);
            assert_eq!(book.next_wake_ms(), Some(190));
            assert_eq!(book.reminders[0].status, ReminderStatus::Active);
            let fresh = ReminderBook::default();
            assert_eq!(replay(&fresh, &[&delta(&fresh, &book)]), book);
        }
        if let Some((first, rest)) = left.split_first() {
            interleave(replay(&book, &[first]), rest, right);
        }
        if let Some((first, rest)) = right.split_first() {
            interleave(replay(&book, &[first]), left, rest);
        }
    }
    let mut base = ReminderBook::default();
    let id = base
        .allocate_hpc(None, "GPU", 0, 100, &[80, 10], 0)
        .unwrap();
    let mut mac = base.clone();
    let mut left = vec![];
    let mut ubuntu = base.clone();
    let mut right = vec![];
    macro_rules! record {
        ($log:ident, $book:ident.$action:ident($($param:expr),*)) => {{
            let before = $book.clone();
            let result = $book.$action($($param),*);
            $log.push(delta(&before, &$book));
            result
        }};
    }
    let first = record!(left, mac.poll(22)).remove(0);
    record!(left, mac.snooze(&first.id, 45, 25)).unwrap();
    let follow = record!(left, mac.poll(46)).remove(0);
    record!(left, mac.acknowledge(&follow.id, 47)).unwrap();
    record!(
        left,
        mac.allocate_hpc(Some(&id), "GPU +", 0, 200, &[70, 10], 50)
    )
    .unwrap();
    let extended = record!(left, mac.poll(130)).remove(0);
    record!(left, mac.acknowledge(&extended.id, 135)).unwrap();
    let warning = record!(right, ubuntu.poll(90)).remove(0);
    record!(right, ubuntu.snooze(&warning.id, 95, 91)).unwrap();
    record!(right, ubuntu.poll(95));
    record!(right, ubuntu.poll(100));
    interleave(base, &left, &right);
}
