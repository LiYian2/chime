use chime_core::tasks::*;

fn monday() -> TaskStamp {
    TaskStamp {
        at_ms: 1_798_472_700_000,
        day: "2026-12-28".into(),
        offset_seconds: 8 * 3600,
        device_id: "mac".into(),
    }
}

fn tuesday() -> TaskStamp {
    TaskStamp {
        at_ms: 1_798_474_500_000,
        day: "2026-12-29".into(),
        device_id: "ubuntu".into(),
        ..monday()
    }
}

fn note(text: &str) -> Progress {
    Progress {
        note: text.into(),
        ..Progress::default()
    }
}

fn position(text: &str) -> Progress {
    Progress {
        position: text.into(),
        ..Progress::default()
    }
}

fn ask(text: &str) -> Progress {
    Progress {
        question: text.into(),
        ..Progress::default()
    }
}

#[test]
fn edits_preserve_task_identity_but_deletion_hides_it() {
    let mut book = TaskBook::default();
    let id = book.create("  读论文 ", &monday()).unwrap();
    let second = book.create("读论文", &monday()).unwrap();
    assert_ne!(id, second);
    assert_eq!(book.get(&id).unwrap().title, "读论文");
    let deadline = Some(1_798_546_000_000);
    book.edit(&id, "精读论文", "带附录", deadline, &monday())
        .unwrap();
    let task = book.get(&id).unwrap();
    assert_eq!(
        (task.title.as_str(), task.notes.as_str(), task.deadline_ms),
        ("精读论文", "带附录", deadline)
    );
    book.delete(&id, &monday()).unwrap();
    assert!(book.get(&id).is_none());
    assert_eq!(book.get(&second).unwrap().title, "读论文");
}

#[test]
fn completion_and_reopen_are_logged_once_on_their_local_days() {
    let mut book = TaskBook::default();
    let id = book.create("读论文", &monday()).unwrap();
    book.set_completed(&id, true, &monday()).unwrap();
    let before = book.clone();
    book.set_completed(&id, true, &tuesday()).unwrap();
    assert_eq!(book, before);
    assert!(book.get(&id).unwrap().is_completed);
    book.edit(&id, "复读论文", "", None, &tuesday()).unwrap();
    book.set_completed(&id, false, &tuesday()).unwrap();
    assert!(!book.get(&id).unwrap().is_completed);

    // Both actions happened on the same UTC date. They fall on two local days.
    let finished = book.for_day("2026-12-28").next().unwrap();
    assert_eq!(finished.todo_title, "读论文");
    assert_eq!(finished.kind, Activity::TodoCompleted(true));
    let reopened = book.for_day("2026-12-29").next().unwrap();
    assert_eq!(reopened.todo_title, "复读论文");
    assert_eq!(reopened.kind, Activity::TodoCompleted(false));
    assert_eq!(reopened.stamp, tuesday());
    assert_ne!(finished.id, reopened.id);
    assert_eq!(
        book.for_task(&id).collect::<Vec<_>>(),
        vec![reopened, finished]
    );
}

#[test]
fn step_history_survives_undo_renaming_and_removal() {
    let mut book = TaskBook::default();
    let id = book.create("读论文", &monday()).unwrap();
    let step = book.add_step(&id, "方法", &monday()).unwrap();
    let next = book.add_step(&id, "附录", &monday()).unwrap();
    book.set_step_done(&id, &step, true, &monday()).unwrap();
    book.set_step_done(&id, &step, true, &monday()).unwrap();
    assert!(book.get(&id).unwrap().steps[0].is_done);
    book.rename_step(&id, &step, "复查方法", &tuesday())
        .unwrap();
    book.set_step_done(&id, &step, false, &tuesday()).unwrap();
    book.set_step_done(&id, &step, false, &tuesday()).unwrap();
    assert!(!book.get(&id).unwrap().steps[0].is_done);
    book.remove_step(&id, &step, &tuesday()).unwrap();
    let remaining: Vec<_> = book
        .get(&id)
        .unwrap()
        .steps
        .iter()
        .filter(|s| !s.deleted)
        .map(|s| &s.id)
        .collect();
    assert_eq!(remaining, vec![&next]);
    book.delete(&id, &tuesday()).unwrap();

    let history: Vec<_> = book.for_task(&id).collect();
    assert_eq!(history.len(), 2);
    assert_eq!(history[0].step_title.as_deref(), Some("复查方法"));
    assert_eq!(history[0].kind, Activity::StepCompleted(false));
    assert_eq!(history[1].step_title.as_deref(), Some("方法"));
    assert_eq!(history[1].kind, Activity::StepCompleted(true));
    assert!(history
        .iter()
        .all(|entry| entry.step_id.as_ref() == Some(&step)));
}

#[test]
fn isolated_progress_fields_resume_independently_across_sessions() {
    let mut book = TaskBook::default();
    let id = book.create("论文", &monday()).unwrap();
    let step = book.add_step(&id, "方法", &monday()).unwrap();
    let other = book.create("教材", &monday()).unwrap();
    assert_eq!(book.resume(&id), Resume::default());
    book.record(&id, Some(&step), position(" 第 12 页 "), &monday())
        .unwrap();
    book.record(
        &id,
        None,
        Progress {
            next_action: "看附录 B".into(),
            ..Progress::default()
        },
        &monday(),
    )
    .unwrap();
    book.record(&id, None, note("附录在补充材料中"), &monday())
        .unwrap();
    book.record(&other, None, position("第 5 章"), &monday())
        .unwrap();
    book.set_step_done(&id, &step, true, &tuesday()).unwrap();
    let json = serde_json::to_vec(&book).unwrap();
    let mut reopened: TaskBook = serde_json::from_slice(&json).unwrap();
    assert_eq!(book, reopened);
    assert_eq!(
        reopened.resume(&id),
        Resume {
            position: Some("第 12 页"),
            next_action: Some("看附录 B"),
            note: Some("附录在补充材料中"),
        }
    );
    assert_eq!(
        reopened.for_task(&id).last().unwrap().step_title.as_deref(),
        Some("方法")
    );
    reopened
        .record(&id, None, position("第 14 页"), &tuesday())
        .unwrap();
    assert_eq!(reopened.resume(&id).position, Some("第 14 页"));
    assert_eq!(reopened.resume(&id).next_action, Some("看附录 B"));
}

#[test]
fn the_next_day_can_answer_a_specific_question_without_rewriting_yesterday() {
    let mut book = TaskBook::default();
    let id = book.create("读论文", &monday()).unwrap();
    let step = book.add_step(&id, "方法", &monday()).unwrap();
    let question = book
        .record(
            &id,
            Some(&step),
            Progress {
                position: "第 12 页".into(),
                question: "式 4 的边界条件？".into(),
                next_action: "看附录 B".into(),
                ..Progress::default()
            },
            &monday(),
        )
        .unwrap();
    let second = book
        .record(&id, None, ask("还有其他假设吗？"), &monday())
        .unwrap();
    let yesterday = book.entries.clone();

    let mut book: TaskBook = serde_json::from_slice(&serde_json::to_vec(&book).unwrap()).unwrap();
    assert_eq!(book.open_questions(&id).len(), 2);
    assert_eq!(
        book.open_questions(&id)[1].question(),
        Some("式 4 的边界条件？")
    );
    book.answer(&id, &question, "  零边界条件 ", &tuesday())
        .unwrap();
    assert_eq!(&book.entries[..2], yesterday);
    let pending = book.open_questions(&id);
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].id, second);
    let answered = book.for_day("2026-12-29").next().unwrap();
    assert_eq!(
        answered.kind,
        Activity::Answer {
            question_id: question,
            answer: "零边界条件".into()
        }
    );
    assert_eq!(answered.step_id, Some(step));
    assert_eq!(book.resume(&id).position, Some("第 12 页"));
}

#[test]
fn invalid_input_or_stale_references_never_mutate_history_or_current_state() {
    let mut book = TaskBook::default();
    let id = book.create("读论文", &monday()).unwrap();
    let other = book.create("写程序", &monday()).unwrap();
    let step = book.add_step(&id, "方法", &monday()).unwrap();
    let removed = book.add_step(&id, "参考", &monday()).unwrap();
    let question = book
        .record(&id, Some(&removed), ask("原文在哪？"), &monday())
        .unwrap();
    book.remove_step(&id, &removed, &monday()).unwrap();
    let before = book.clone();
    assert!(book.create("   ", &tuesday()).is_err());
    assert!(book.edit(&id, "", "覆盖", Some(42), &tuesday()).is_err());
    assert!(book.add_step(&id, " ", &tuesday()).is_err());
    assert!(book.rename_step(&id, &step, " ", &tuesday()).is_err());
    assert!(book.set_step_done(&id, &removed, true, &tuesday()).is_err());
    assert!(book.remove_step(&other, &step, &tuesday()).is_err());
    assert!(book.set_completed("missing", true, &tuesday()).is_err());
    let text = note("待查");
    assert!(book
        .record(&id, Some(&removed), text.clone(), &tuesday())
        .is_err());
    assert!(book
        .record(&id, Some(&step), note("  "), &tuesday())
        .is_err());
    assert!(book.answer(&other, &question, "错题", &tuesday()).is_err());
    assert!(book.answer(&id, &question, "  ", &tuesday()).is_err());
    assert_eq!(book, before);

    book.answer(&id, &question, "附录", &tuesday()).unwrap();
    let before = book.clone();
    assert!(book.answer(&id, &question, "覆盖", &tuesday()).is_err());
    assert_eq!(book, before);
    book.delete(&id, &tuesday()).unwrap();
    let before = book.clone();
    assert!(book.add_step(&id, "附录", &tuesday()).is_err());
    assert!(book.record(&id, None, text, &tuesday()).is_err());
    assert_eq!(book, before);
}

#[test]
fn entries_cannot_lose_day_or_source_information() {
    let mut book = TaskBook::default();
    let id = book.create("读论文", &monday()).unwrap();
    let before = book.clone();
    for bad in [
        TaskStamp {
            day: String::new(),
            ..monday()
        },
        TaskStamp {
            device_id: "  ".into(),
            ..monday()
        },
        TaskStamp {
            offset_seconds: 86_400,
            ..monday()
        },
    ] {
        assert!(book.create("新任务", &bad).is_err());
        assert!(book.set_completed(&id, true, &bad).is_err());
        assert!(book.record(&id, None, note("进展"), &bad).is_err());
    }
    assert_eq!(book, before);
}

#[test]
fn earlier_and_same_time_progress_is_ordered_without_overwriting_other_entries() {
    let mut book = TaskBook::default();
    let id = book.create("分析", &monday()).unwrap();
    let first = book.record(&id, None, note("今早"), &tuesday()).unwrap();
    let second = book.record(&id, None, note("刚刚"), &tuesday()).unwrap();
    let earlier = book.record(&id, None, note("昨晚"), &monday()).unwrap();
    let order: Vec<_> = book.for_task(&id).map(|e| &e.id).collect();
    assert_eq!(order, vec![&second, &first, &earlier]);
    assert_eq!(book.resume(&id).note, Some("刚刚"));
}
