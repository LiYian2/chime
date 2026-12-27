use chime_core::{
    task_delta::TaskDelta,
    tasks::{TaskBook, TaskStamp},
};
fn at(device: &str, ms: i64) -> TaskStamp {
    TaskStamp {
        at_ms: ms,
        day: "2026-12-27".into(),
        device_id: device.into(),
        offset_seconds: 28800,
    }
}
fn change(before: &TaskBook, after: &TaskBook) -> TaskDelta {
    let delta = TaskDelta::between(before, after).unwrap();
    serde_json::from_slice(&serde_json::to_vec(&delta).unwrap()).unwrap()
}
#[test]
fn independent_edits_of_the_same_todo_and_step_merge_in_either_order() {
    let mut base = TaskBook::default();
    let mac = at("mac", 1);
    let id = base.create("继续阅读", &mac).unwrap();
    let s = base.add_step(&id, "摘要", &mac).unwrap();
    let mut a = base.clone();
    a.edit(&id, "读论文", "", None, &at("mac", 90)).unwrap();
    a.rename_step(&id, &s, "方法", &at("mac", 90)).unwrap();
    let mut b = base.clone();
    b.edit(&id, "继续阅读", "看附录", Some(500), &at("ubuntu", 10))
        .unwrap();
    b.set_step_done(&id, &s, true, &at("ubuntu", 11)).unwrap();
    for (first, last) in [(&a, &b), (&b, &a)] {
        let mut merged = TaskBook::default();
        change(&TaskBook::default(), &base)
            .apply(&mut merged)
            .unwrap();
        change(&base, first).apply(&mut merged).unwrap();
        change(&base, last).apply(&mut merged).unwrap();
        let t = merged.get(&id).unwrap();
        assert_eq!(t.title, "读论文");
        assert_eq!(t.notes, "看附录");
        assert_eq!(t.deadline_ms, Some(500));
        assert_eq!(t.steps[0].title, "方法");
        assert!(t.steps[0].is_done);
        assert_eq!(merged.for_task(&id).count(), 1);
    }
}

#[test]
fn removed_tasks_and_steps_stay_removed_but_both_offline_notes_survive_replay() {
    use chime_core::tasks::Progress;
    let mut original = TaskBook::default();
    let id = original.create("研究", &at("mac", 1)).unwrap();
    let step = original.add_step(&id, "问题", &at("mac", 2)).unwrap();
    let mut a = original.clone();
    let mut b = original.clone();
    a.record(
        &id,
        Some(&step),
        Progress {
            question: "为什么？".into(),
            ..Default::default()
        },
        &at("mac", 4),
    )
    .unwrap();
    a.remove_step(&id, &step, &at("mac", 5)).unwrap();
    a.delete(&id, &at("mac", 6)).unwrap();
    b.rename_step(&id, &step, "改名", &at("ubuntu", 9)).unwrap();
    b.record(
        &id,
        None,
        Progress {
            position: "p.17".into(),
            ..Default::default()
        },
        &at("ubuntu", 8),
    )
    .unwrap();
    let mut out = original.clone();
    change(&original, &a).apply(&mut out).unwrap();
    change(&original, &b).apply(&mut out).unwrap();
    change(&original, &b).apply(&mut out).unwrap();
    assert!(out.get(&id).is_none());
    assert!(out.todos[0].steps[0].deleted);
    assert_eq!(out.for_task(&id).count(), 2);
    assert_eq!(out.resume(&id).position, Some("p.17"));
    assert_eq!(out.entries[0].step_title.as_deref(), Some("问题"));
}

#[test]
fn two_initial_copies_of_an_imported_task_keep_both_branches_and_tombstones() {
    use chime_core::{merge_envelopes, SyncEnvelope};
    let mut base = TaskBook::default();
    let id = base.create("同一件事", &at("initial", 10)).unwrap();
    let shared = base
        .add_step(&id, "要删除的步骤", &at("initial", 11))
        .unwrap();
    let mut a = base.clone();
    let mut b = base.clone();
    a.add_step(&id, "mac step", &at("mac", 80)).unwrap();
    let bs = b.add_step(&id, "ubuntu step", &at("linux", 70)).unwrap();
    b.remove_step(&id, &shared, &at("linux", 71)).unwrap();
    a.rename_step(&id, &shared, "stale", &at("mac", 95))
        .unwrap();
    let mut after = b.clone();
    after
        .set_step_done(&id, &bs, true, &at("linux", 82))
        .unwrap();
    for (first, second) in [(&a, &b), (&b, &a)] {
        let mut out = TaskBook::default();
        change(&TaskBook::default(), first).apply(&mut out).unwrap();
        change(&TaskBook::default(), second)
            .apply(&mut out)
            .unwrap();
        change(&b, &after).apply(&mut out).unwrap();
        let t = out.get(&id).unwrap();
        assert_eq!(t.steps.iter().filter(|s| !s.deleted).count(), 2);
        assert!(t.steps.iter().any(|s| s.id == bs && s.is_done));
        assert!(t.steps.iter().any(|s| s.id == shared && s.deleted));
    }
    b.delete(&id, &at("linux", 73)).unwrap();
    a.edit(&id, "旧副本改名", "", None, &at("mac", 120))
        .unwrap();
    let mut aa = SyncEnvelope::new("mac", 200);
    aa.todos = a.todos;
    let mut bb = SyncEnvelope::new("ubuntu", 200);
    bb.todos = b.todos;
    for (l, r) in [(&aa, &bb), (&bb, &aa)] {
        let merged = merge_envelopes(l, r, "other", 210).0;
        assert!(merged.todos[0].deleted);
        assert!(merged.todos[0]
            .steps
            .iter()
            .any(|s| s.id == shared && s.deleted));
    }
}
