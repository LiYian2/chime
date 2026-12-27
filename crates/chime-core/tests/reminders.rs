use chime_core::reminders::*;

fn restart(book: &ReminderBook) -> ReminderBook {
    serde_json::from_slice(&serde_json::to_vec(book).unwrap()).unwrap()
}

#[test]
fn one_time_reminders_fire_once_and_keep_their_own_receipts_across_restart() {
    let mut book = ReminderBook::default();
    assert_eq!(book.next_wake_ms(), None);
    let id = book.add_once("  取快递 ", None, 300, 100).unwrap();
    let second = book.add_once("核对附录", Some("todo-7"), 200, 100).unwrap();
    assert_ne!(id, second);
    assert_eq!(book.get(&id).unwrap().title, "取快递");
    assert_eq!(
        book.get(&second).unwrap().todo_id.as_deref(),
        Some("todo-7")
    );
    assert_eq!(book.next_wake_ms(), Some(200));
    let pending_id = book.upcoming()[0].id.clone();
    assert!(book.poll(199).is_empty());
    let notifications = book.poll(200);
    assert_eq!(notifications.len(), 1);
    let first = &notifications[0];
    assert_eq!(first.id, pending_id);
    assert_eq!(first.reminder_id, second);
    assert_eq!(first.title, "核对附录");
    assert_eq!(first.fired_at_ms, Some(200));
    assert_eq!(first.status, OccurrenceStatus::Fired);
    let mut book = restart(&book);
    assert_eq!(book.unacknowledged(), [first]);
    assert_eq!(book.next_wake_ms(), Some(300));
    assert!(book.poll(210).is_empty());
    book.acknowledge(&first.id, 211).unwrap();
    assert!(book.unacknowledged().is_empty());
    assert_eq!(book.get(&second).unwrap().status, ReminderStatus::Completed);
    let receipt = book.occurrences.iter().find(|o| o.id == first.id).unwrap();
    assert_eq!(receipt.status, OccurrenceStatus::Acknowledged);
    assert_eq!(receipt.resolved_at_ms, Some(211));
    let late = book.poll(305);
    assert_eq!(late.len(), 1);
    assert_eq!(late[0].reminder_id, id);
    assert_eq!(late[0].fired_at_ms, Some(305));
    assert_eq!(book.next_wake_ms(), None);
    assert!(restart(&book).poll(900).is_empty());
}

#[test]
fn snooze_resolves_one_delivery_and_leaves_the_original_schedule_untouched() {
    let mut book = ReminderBook::default();
    let id = book.add_once("交报告", Some("r1"), 100, 0).unwrap();
    let first = book.poll(100).remove(0);
    let before = book.clone();
    assert!(book.snooze(&first.id, 105, 110).is_err());
    assert_eq!(book, before);
    book.snooze(&first.id, 160, 110).unwrap();
    assert_eq!(book.next_wake_ms(), Some(160));
    assert!(book.acknowledge(&first.id, 112).is_err());
    assert!(book.snooze(&first.id, 170, 113).is_err());
    let mut book = restart(&book);
    assert!(book.unacknowledged().is_empty());
    assert_eq!(book.occurrences[0].status, OccurrenceStatus::Snoozed);
    assert_eq!(book.occurrences[0].resolved_at_ms, Some(110));
    assert!(book.poll(159).is_empty());
    let next = book.poll(160).remove(0);
    assert_ne!(first.id, next.id);
    assert_eq!(next.reminder_id, id);
    assert_eq!(next.scheduled_ms, 100);
    assert_eq!(next.due_ms, 160);
    book.acknowledge(&next.id, 161).unwrap();
    assert!(book.poll(500).is_empty());
}

#[test]
fn edits_replace_future_notifications_and_task_completion_only_affects_its_own_reminders() {
    let mut book = ReminderBook::default();
    let id = book.add_once("旧标题", Some("essay"), 100, 0).unwrap();
    let other = book.add_once("看文献", Some("essay"), 150, 0).unwrap();
    let independent = book.add_once("喝水", None, 120, 0).unwrap();
    book.reschedule(&id, "新标题", 105, 90).unwrap();
    assert_eq!(book.occurrences[0].title, "旧标题");
    assert_eq!(book.occurrences[0].status, OccurrenceStatus::Cancelled);
    assert!(book.poll(100).is_empty());
    assert_eq!(book.poll(105)[0].title, "新标题");
    assert!(book.cancel_todo("essay", 110));
    assert!(!book.cancel_todo("essay", 111));
    assert_eq!(book.get(&id).unwrap().status, ReminderStatus::Cancelled);
    assert_eq!(book.get(&other).unwrap().status, ReminderStatus::Cancelled);
    assert!(book.unacknowledged().is_empty());
    assert_eq!(book.next_wake_ms(), Some(120));
    book.cancel(&independent, 119).unwrap();
    assert!(book.upcoming().is_empty());
    assert!(restart(&book).poll(151).is_empty());
}

const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;

#[test]
fn queue_does_not_start_a_countdown_and_grant_uses_the_previewed_times() {
    let mut book = ReminderBook::default();
    let queue = book.queue_hpc("A100 排队", 2 * HOUR, 0).unwrap();
    assert_eq!(book.get(&queue).unwrap().kind, ReminderKind::HpcQueue);
    let check = book.poll(3 * HOUR).remove(0);
    book.acknowledge(&check.id, 3 * HOUR).unwrap();
    assert_eq!(book.next_wake_ms(), None);
    assert_eq!(book.get(&queue).unwrap().status, ReminderStatus::Active);
    book.reschedule(&queue, "HPC 队列", 50 * HOUR, 4 * HOUR)
        .unwrap();
    let leads = [2 * HOUR, DAY, DAY, 8 * DAY];
    let preview = preview_hpc(2 * DAY, 9 * DAY, &leads, 2 * DAY).unwrap();
    assert_eq!(preview, [192 * HOUR, 214 * HOUR]);
    let id = book
        .allocate_hpc(Some(&queue), "训练", 2 * DAY, 9 * DAY, &leads, 2 * DAY)
        .unwrap();
    assert_eq!(id, queue);
    assert!(matches!(
        book.get(&id).unwrap().kind,
        ReminderKind::HpcAllocation { .. }
    ));
    assert_eq!(book.occurrences[0].status, OccurrenceStatus::Acknowledged);
    assert_eq!(book.occurrences[1].status, OccurrenceStatus::Cancelled);
    assert_eq!(
        book.upcoming().iter().map(|o| o.due_ms).collect::<Vec<_>>(),
        preview
    );
    assert!(book.poll(50 * HOUR).is_empty());
    let first = book.poll(192 * HOUR).remove(0);
    assert_eq!(first.title, "训练");
    book.acknowledge(&first.id, 192 * HOUR).unwrap();
    assert_eq!(book.get(&id).unwrap().status, ReminderStatus::Active);
    assert_eq!(book.next_wake_ms(), Some(214 * HOUR));
    assert_eq!(book.poll(214 * HOUR).len(), 1);
}

#[test]
fn waking_after_multiple_alarms_only_surfaces_the_latest_useful_notice_per_allocation() {
    let mut book = ReminderBook::default();
    let a = book
        .allocate_hpc(None, "GPU", 0, 7 * DAY, &[DAY, 2 * HOUR], 0)
        .unwrap();
    let b = book
        .allocate_hpc(None, "CPU", 0, 3 * DAY, &[DAY, HOUR], 0)
        .unwrap();
    let c = book
        .allocate_hpc(None, "V100", 0, 7 * DAY, &[3 * HOUR], 0)
        .unwrap();
    let mut book = restart(&book);
    let wake = 167 * HOUR;
    let fired = book.poll(wake);
    assert_eq!(fired.len(), 2);
    assert_eq!(fired[0].reminder_id, c);
    assert_eq!(fired[1].reminder_id, a);
    assert_eq!(fired[1].scheduled_ms, 166 * HOUR);
    assert_eq!(book.get(&b).unwrap().status, ReminderStatus::Expired);
    assert!(book
        .occurrences
        .iter()
        .filter(|o| o.scheduled_ms < 165 * HOUR)
        .all(|o| {
            o.status == OccurrenceStatus::Missed
                && o.resolved_at_ms == Some(wake)
                && o.fired_at_ms.is_none()
        }));
    assert_eq!(book.next_wake_ms(), Some(7 * DAY));
    assert!(book.poll(wake - HOUR).is_empty());
    assert!(book.poll(7 * DAY).is_empty());
    assert_eq!(book.get(&a).unwrap().status, ReminderStatus::Expired);
    assert!(book.unacknowledged().is_empty());
    assert!(book.upcoming().is_empty());
    assert_eq!(book.next_wake_ms(), None);
}

#[test]
fn renewing_replaces_old_alerts_then_releasing_revokes_all_remaining_alerts() {
    let mut book = ReminderBook::default();
    let id = book
        .allocate_hpc(None, "GPU", 0, 7 * DAY, &[DAY, 2 * HOUR], 0)
        .unwrap();
    let old_fired = book.poll(6 * DAY).remove(0);
    assert_eq!(
        book.allocate_hpc(
            Some(&id),
            "GPU 延期",
            0,
            14 * DAY,
            &[DAY, 2 * HOUR],
            6 * DAY
        )
        .unwrap(),
        id
    );
    assert!(book.unacknowledged().is_empty());
    assert_eq!(book.occurrences[0].status, OccurrenceStatus::Cancelled);
    assert_eq!(book.occurrences[1].status, OccurrenceStatus::Cancelled);
    assert_eq!(book.occurrences[0].title, "GPU");
    assert_eq!(book.next_wake_ms(), Some(13 * DAY));
    assert!(book.poll(7 * DAY).is_empty());
    assert!(book.acknowledge(&old_fired.id, 7 * DAY).is_err());
    assert_eq!(book.poll(13 * DAY)[0].title, "GPU 延期");
    book.release(&id, 13 * DAY).unwrap();
    assert_eq!(book.get(&id).unwrap().status, ReminderStatus::Released);
    assert_eq!(book.next_wake_ms(), None);
    assert!(book.upcoming().is_empty());
    assert!(book.unacknowledged().is_empty());
    let mut book = restart(&book);
    assert!(book.poll(14 * DAY).is_empty());
    assert_eq!(book.get(&id).unwrap().status, ReminderStatus::Released);
}

#[test]
fn a_snooze_cannot_outlive_an_allocation_or_supersede_a_later_warning() {
    let mut book = ReminderBook::default();
    let id = book
        .allocate_hpc(None, "HPC", 0, 7 * DAY, &[DAY, 2 * HOUR], 0)
        .unwrap();
    let first = book.poll(6 * DAY).remove(0);
    let before = book.clone();
    assert!(book.snooze(&first.id, 7 * DAY, 6 * DAY).is_err());
    assert_eq!(book, before);
    book.snooze(&first.id, 167 * HOUR, 6 * DAY).unwrap();
    let final_notice = book.poll(166 * HOUR).remove(0);
    assert_eq!(book.unacknowledged(), [&final_notice]);
    assert_eq!(book.next_wake_ms(), Some(7 * DAY));
    assert_eq!(book.get(&id), before.get(&id));
    book.acknowledge(&final_notice.id, 166 * HOUR).unwrap();
    assert!(book.poll(167 * HOUR).is_empty());
}

#[test]
fn bad_inputs_and_wrong_state_transitions_leave_the_previous_plan_intact() {
    let mut book = ReminderBook::default();
    let id = book.queue_hpc("排队", 100, 0).unwrap();
    let once = book.add_once("喝水", None, 200, 0).unwrap();
    let allocation = book.allocate_hpc(None, "A100", 100, 300, &[30], 0).unwrap();
    let before = book.clone();
    assert!(book.add_once("  ", None, 100, 0).is_err());
    assert!(book.add_once("无关联", Some(" "), 100, 0).is_err());
    assert!(book.reschedule(&id, "排队", 1, 2).is_err());
    assert!(book.reschedule(&allocation, "A100", 210, 2).is_err());
    assert!(book
        .allocate_hpc(Some(&id), "训练", 100, 100, &[1], 0)
        .is_err());
    assert!(book
        .allocate_hpc(Some(&id), "训练", 100, 200, &[100], 0)
        .is_err());
    assert!(book
        .allocate_hpc(Some(&id), "训练", 100, 200, &[1, 0], 0)
        .is_err());
    assert!(book
        .allocate_hpc(Some(&id), "训练", 100, 200, &[], 0)
        .is_err());
    assert!(book
        .allocate_hpc(Some(&id), "训练", 0, 50, &[10], 40)
        .is_err());
    assert!(book
        .allocate_hpc(Some(&once), "训练", 100, 200, &[10], 0)
        .is_err());
    assert!(book
        .allocate_hpc(Some("未知"), "训练", 100, 200, &[10], 0)
        .is_err());
    assert!(book.release(&id, 50).is_err());
    assert!(book.release(&once, 50).is_err());
    assert!(book.acknowledge(&id, 20).is_err());
    assert!(book.snooze(&allocation, 200, 101).is_err());
    assert_eq!(book, before);
}

#[test]
fn allocation_history_keeps_the_actual_end_even_after_every_warning_was_acknowledged() {
    let mut book = ReminderBook::default();
    let early = book
        .allocate_hpc(None, "短任务", 0, DAY, &[HOUR], 0)
        .unwrap();
    let auto = book
        .allocate_hpc(None, "完整任务", 0, DAY, &[HOUR], 0)
        .unwrap();
    for occurrence in book.poll(DAY - HOUR) {
        book.acknowledge(&occurrence.id, DAY - HOUR + 1).unwrap();
    }
    book.release(&early, DAY - 10).unwrap();
    assert!(book.poll(DAY + 2 * HOUR).is_empty());
    let restored = restart(&book);
    assert_eq!(restored.get(&early).unwrap().ended_at_ms, Some(DAY - 10));
    assert_eq!(restored.get(&auto).unwrap().ended_at_ms, Some(DAY));
    assert!(restored
        .occurrences
        .iter()
        .all(|o| o.status == OccurrenceStatus::Acknowledged));
}
