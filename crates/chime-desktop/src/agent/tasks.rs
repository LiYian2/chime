//! The caller commits each successful write and its audit record together.
use crate::workspace::Workspace;
use chime_core::tasks::{Activity, Progress, TaskStamp};
use serde::Deserialize;
use serde_json::{json, Value};

pub(super) const OPS: &[(&str, bool, &str)] = &[
    (
        "todo.list",
        false,
        "列出待办，可选 is_completed、include_deleted",
    ),
    (
        "todo.get",
        false,
        "读取待办、上次进度和未解决的问题，需要 id，可选 include_deleted",
    ),
    (
        "todo.add",
        true,
        "新建待办，需要 title，可选 notes、deadline_ms",
    ),
    (
        "todo.update",
        true,
        "修改 id 对应的待办，可选 title、notes、deadline_ms（用 null 清空）、is_completed",
    ),
    ("todo.delete", true, "删除 id 对应的待办并取消关联提醒"),
    ("step.add", true, "添加步骤，需要 todo_id、title"),
    (
        "step.update",
        true,
        "修改步骤，需要 todo_id、id，可选 title、is_done",
    ),
    ("step.delete", true, "删除步骤，需要 todo_id、id"),
    (
        "progress.list",
        false,
        "查看进度，按时间倒序，可选 todo_id、day（YYYY-MM-DD）",
    ),
    (
        "progress.add",
        true,
        "记录进度，需要 todo_id 和 position、next_action、question、note 中至少一项，可选 step_id",
    ),
    (
        "progress.answer",
        true,
        "回答问题，需要 todo_id、id（提问记录）、answer",
    ),
];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Id {
    id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    title: String,
    #[serde(default)]
    notes: String,
    deadline_ms: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    id: String,
    title: Option<String>,
    notes: Option<String>,
    deadline_ms: Option<i64>,
    is_completed: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct List {
    is_completed: Option<bool>,
    #[serde(default)]
    include_deleted: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Get {
    id: String,
    #[serde(default)]
    include_deleted: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewStep {
    todo_id: String,
    title: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChangeStep {
    todo_id: String,
    id: String,
    title: Option<String>,
    is_done: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StepId {
    todo_id: String,
    id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct History {
    todo_id: Option<String>,
    day: Option<String>,
}

// Serde accepts positional arrays for structs and null for Option<T>. Do not
// let those shorthand forms trigger a deletion or bypass a requested filter.
fn parse<T: serde::de::DeserializeOwned>(params: Value) -> Result<T, String> {
    let fields = params.as_object().ok_or("请使用 JSON 对象传入参数")?;
    for (key, value) in fields {
        if value.is_null() && key != "deadline_ms" {
            return Err(format!("参数 {key} 不接受 null"));
        }
        if matches!(key.as_str(), "id" | "todo_id" | "step_id")
            && value.as_str().is_some_and(|v| v.trim().is_empty())
        {
            return Err(format!("参数 {key} 不能为空"));
        }
    }
    if params
        .get("deadline_ms")
        .and_then(Value::as_i64)
        .is_some_and(|ms| !(0..=253_402_300_799_999).contains(&ms))
    {
        return Err("截止时间超出有效范围".into());
    }
    super::parse(params)
}

fn visible(task: &chime_core::TodoRecord, include_deleted: bool) -> Value {
    let mut record = json!(task);
    if !include_deleted {
        if let Some(steps) = record["steps"].as_array_mut() {
            steps.retain(|step| step["deleted"] != true);
        }
    }
    record
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Log {
    todo_id: String,
    step_id: Option<String>,
    #[serde(default)]
    position: String,
    #[serde(default)]
    next_action: String,
    #[serde(default)]
    question: String,
    #[serde(default)]
    note: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Answer {
    todo_id: String,
    id: String,
    answer: String,
}

pub(super) fn read(action: &str, params: Value, w: &Workspace) -> Result<Value, String> {
    match action {
        "todo.list" => {
            let p: List = parse(params)?;
            let items = w
                .tasks
                .todos
                .iter()
                .filter(|t| p.include_deleted || !t.deleted)
                .filter(|t| p.is_completed.is_none_or(|done| done == t.is_completed))
                .map(|t| visible(t, p.include_deleted))
                .collect();
            Ok(Value::Array(items))
        }
        "todo.get" => {
            let p: Get = parse(params)?;
            let t = w
                .tasks
                .todos
                .iter()
                .find(|t| t.id == p.id && (p.include_deleted || !t.deleted))
                .ok_or("待办不存在或已删除")?;
            let mut item = visible(t, p.include_deleted);
            let resume = w.tasks.resume(&p.id);
            item["resume"] = json!({
                "position": resume.position,
                "next_action": resume.next_action,
                "note": resume.note
            });
            item["open_questions"] = json!(w.tasks.open_questions(&p.id));
            Ok(item)
        }
        "progress.list" => {
            let p: History = parse(params)?;
            if let Some(day) = &p.day {
                if day.len() != 10
                    || !day
                        .parse::<chrono::NaiveDate>()
                        .is_ok_and(|d| d.to_string() == *day)
                {
                    return Err("请按 YYYY-MM-DD 填写有效日期".into());
                }
            }
            let entries = w
                .tasks
                .entries
                .iter()
                .rev()
                .filter(|e| p.todo_id.as_ref().is_none_or(|id| id == &e.todo_id))
                .filter(|e| p.day.as_ref().is_none_or(|day| day == &e.stamp.day))
                .collect::<Vec<_>>();
            Ok(json!(entries))
        }
        _ => Err("不支持此查询".into()),
    }
}

pub(super) fn write(
    action: &str,
    params: Value,
    w: &mut Workspace,
    at: &TaskStamp,
) -> Result<Value, String> {
    match action {
        "todo.add" => {
            let p: Create = parse(params)?;
            let id = w.tasks.create(&p.title, at)?;
            if !p.notes.is_empty() || p.deadline_ms.is_some() {
                w.tasks.edit(&id, &p.title, &p.notes, p.deadline_ms, at)?;
            }
            Ok(json!({"id":id}))
        }
        "todo.update" => {
            let set_deadline = params.get("deadline_ms").is_some();
            let p: Edit = parse(params)?;
            if p.title.is_none() && p.notes.is_none() && p.is_completed.is_none() && !set_deadline {
                return Err("请填写要修改的待办字段".into());
            }
            let old = w.tasks.get(&p.id).ok_or("待办不存在或已删除")?;
            let title = p.title.as_deref().map(str::trim).unwrap_or(&old.title);
            let notes = p.notes.as_deref().map(str::trim).unwrap_or(&old.notes);
            let deadline = if set_deadline {
                p.deadline_ms
            } else {
                old.deadline_ms
            };
            if (title, notes, deadline) != (old.title.as_str(), old.notes.as_str(), old.deadline_ms)
            {
                // Release the borrowed task before editing the book.
                let (title, notes) = (title.to_owned(), notes.to_owned());
                w.tasks.edit(&p.id, &title, &notes, deadline, at)?;
            }
            if let Some(done) = p.is_completed {
                w.tasks.set_completed(&p.id, done, at)?;
                if done {
                    w.reminders.cancel_todo(&p.id, at.at_ms);
                }
            }
            Ok(json!({"id":p.id}))
        }
        "todo.delete" => {
            let p: Id = parse(params)?;
            w.tasks.delete(&p.id, at)?;
            w.reminders.cancel_todo(&p.id, at.at_ms);
            Ok(json!({"id":p.id}))
        }
        "step.add" => {
            let p: NewStep = parse(params)?;
            let id = w.tasks.add_step(&p.todo_id, &p.title, at)?;
            Ok(json!({"id":id,"todo_id":p.todo_id}))
        }
        "step.update" => {
            let p: ChangeStep = parse(params)?;
            if p.title.is_none() && p.is_done.is_none() {
                return Err("请填写要修改的步骤字段".into());
            }
            if let Some(title) = p.title {
                let step = w
                    .tasks
                    .get(&p.todo_id)
                    .and_then(|t| t.steps.iter().find(|s| s.id == p.id && !s.deleted))
                    .ok_or("步骤不存在或已删除")?;
                if title.trim() != step.title {
                    w.tasks.rename_step(&p.todo_id, &p.id, &title, at)?;
                }
            }
            if let Some(done) = p.is_done {
                w.tasks.set_step_done(&p.todo_id, &p.id, done, at)?;
            }
            Ok(json!({"id":p.id,"todo_id":p.todo_id}))
        }
        "step.delete" => {
            let p: StepId = parse(params)?;
            w.tasks.remove_step(&p.todo_id, &p.id, at)?;
            Ok(json!({"id":p.id,"todo_id":p.todo_id}))
        }
        "progress.add" => {
            let p: Log = parse(params)?;
            let progress = Progress {
                position: p.position,
                next_action: p.next_action,
                question: p.question,
                note: p.note,
            };
            let id = w
                .tasks
                .record(&p.todo_id, p.step_id.as_deref(), progress, at)?;
            Ok(json!({"id":id,"todo_id":p.todo_id}))
        }
        "progress.answer" => {
            let p: Answer = parse(params)?;
            w.tasks.answer(&p.todo_id, &p.id, &p.answer, at)?;
            let reply = w.tasks.for_task(&p.todo_id)
                .find(|entry| {
                    matches!(&entry.kind, Activity::Answer { question_id, .. } if question_id == &p.id)
                })
                .ok_or("未找到新建的回答记录")?;
            Ok(json!({"id":reply.id,"todo_id":p.todo_id,"question_id":p.id}))
        }
        _ => Err("不支持此操作".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::stamp;
    const NOW: i64 = 1_800_000_000_000;

    fn add(w: &mut Workspace) -> Value {
        write(
            "todo.add",
            json!({"title":" 读论文 ", "notes":"方法部分","deadline_ms":NOW+5000}),
            w,
            &stamp(NOW, "mac"),
        )
        .unwrap()["id"]
            .clone()
    }

    #[test]
    fn created_todo_is_retrievable_by_id() {
        let mut w = Workspace::default();
        let id = add(&mut w);
        let list = read("todo.list", json!({}), &w).unwrap();
        assert_eq!(list[0]["id"], id);
        let todo = read("todo.get", json!({"id":id}), &w).unwrap();
        assert_eq!(todo["title"], "读论文");
        assert_eq!(todo["notes"], "方法部分");
        assert_eq!(todo["deadline_ms"], NOW + 5000);
    }

    #[test]
    fn patches_distinguish_omitted_fields_from_a_cleared_deadline_and_skip_noops() {
        let mut w = Workspace::default();
        let id = add(&mut w);
        let at = stamp(NOW + 1, "ubuntu");
        write(
            "todo.update",
            json!({"id":id,"title":"读论文"}),
            &mut w,
            &at,
        )
        .unwrap();
        let current = read("todo.get", json!({"id":id}), &w).unwrap();
        assert_eq!(current["updated_at_ms"], NOW);
        write("todo.update", json!({"id":id,"title":"附录"}), &mut w, &at).unwrap();
        let renamed = read("todo.get", json!({"id":id}), &w).unwrap();
        assert_eq!(renamed["deadline_ms"], NOW + 5000);
        assert_eq!(renamed["updated_by"], "ubuntu");
        write(
            "todo.update",
            json!({"id":id,"deadline_ms":null}),
            &mut w,
            &at,
        )
        .unwrap();
        let cleared = read("todo.get", json!({"id":id}), &w).unwrap();
        assert_eq!(cleared["title"], "附录");
        assert_eq!(cleared["notes"], "方法部分");
        assert!(cleared["deadline_ms"].is_null());
    }

    #[test]
    fn closing_and_deleting_cancel_linked_plans_but_keep_the_task_in_history() {
        let mut w = Workspace::default();
        let id = add(&mut w);
        let at = stamp(NOW + 1, "ubuntu");
        w.reminders
            .add_once("提醒", id.as_str(), NOW + 500, NOW)
            .unwrap();
        write(
            "todo.update",
            json!({"id":id,"is_completed":true}),
            &mut w,
            &at,
        )
        .unwrap();
        assert!(w.reminders.upcoming().is_empty());
        assert_eq!(
            read("todo.list", json!({"is_completed":false}), &w).unwrap(),
            json!([])
        );
        write(
            "todo.update",
            json!({"id":id,"is_completed":false}),
            &mut w,
            &at,
        )
        .unwrap();
        w.reminders
            .add_once("再次提醒", id.as_str(), NOW + 600, NOW)
            .unwrap();
        write("todo.delete", json!({"id":id}), &mut w, &at).unwrap();
        assert!(w.reminders.upcoming().is_empty());
        assert!(read("todo.get", json!({"id":id}), &w).is_err());
        assert_eq!(read("todo.list", json!({}), &w).unwrap(), json!([]));
        let deleted = read("todo.get", json!({"id":id,"include_deleted":true}), &w).unwrap();
        assert_eq!(deleted["deleted"], true);
        assert_eq!(deleted["title"], "读论文");
    }

    #[test]
    fn removed_steps_are_hidden_but_their_progress_survives_a_rename_and_delete() {
        let mut w = Workspace::default();
        let todo_id = add(&mut w);
        let at = stamp(NOW + 1, "mac");
        let step = write(
            "step.add",
            json!({"todo_id":todo_id,"title":"读正文"}),
            &mut w,
            &at,
        )
        .unwrap();
        let id = &step["id"];
        write(
            "step.update",
            json!({"todo_id":todo_id,"id":id,"title":"读第 12 页","is_done":true}),
            &mut w,
            &at,
        )
        .unwrap();
        let t = read("todo.get", json!({"id":todo_id}), &w).unwrap();
        assert_eq!(t["steps"][0]["is_done"], true);
        assert_eq!(t["steps"][0]["title"], "读第 12 页");
        write("step.delete", step, &mut w, &at).unwrap();
        assert_eq!(
            read("todo.list", json!({}), &w).unwrap()[0]["steps"],
            json!([])
        );
        assert_eq!(
            read("todo.get", json!({"id":todo_id}), &w).unwrap()["steps"],
            json!([])
        );
        let history = read("progress.list", json!({"todo_id":todo_id,"day":at.day}), &w).unwrap();
        assert_eq!(history[0]["step_title"], "读第 12 页");
        assert_eq!(history[0]["kind"]["step_completed"], true);
    }

    #[test]
    fn progress_resume_and_answers_survive_completion_and_deletion() {
        let mut w = Workspace::default();
        let todo_id = add(&mut w);
        let at = stamp(NOW + 1, "mac");
        let item = write(
            "progress.add",
            json!({
                "todo_id": todo_id,
                "position": "第 12 页",
                "question": "式 4？",
                "next_action": "看附录"
            }),
            &mut w,
            &at,
        )
        .unwrap();
        let q = &item["id"];
        write(
            "progress.add",
            json!({"todo_id":todo_id,"note":"书签"}),
            &mut w,
            &at,
        )
        .unwrap();
        let t = read("todo.get", json!({"id":todo_id}), &w).unwrap();
        assert_eq!(t["resume"]["position"], "第 12 页");
        assert_eq!(t["resume"]["note"], "书签");
        assert_eq!(t["resume"]["next_action"], "看附录");
        assert_eq!(t["open_questions"][0]["id"], *q);
        let reply = json!({"todo_id":todo_id,"id":q,"answer":"见附录 B"});
        let answered = write("progress.answer", reply.clone(), &mut w, &at).unwrap();
        assert_eq!(answered["question_id"], *q);
        assert!(write("progress.answer", reply, &mut w, &at).is_err());
        assert_eq!(
            read("todo.get", json!({"id":todo_id}), &w).unwrap()["open_questions"],
            json!([])
        );
        write(
            "todo.update",
            json!({"id":todo_id,"is_completed":true}),
            &mut w,
            &at,
        )
        .unwrap();
        write("todo.delete", json!({"id":todo_id}), &mut w, &at).unwrap();
        let history = read("progress.list", json!({"todo_id":todo_id}), &w).unwrap();
        assert_eq!(history[1]["id"], answered["id"]);
        assert_eq!(history[1]["kind"]["answer"]["answer"], "见附录 B");
        assert_eq!(history[3]["id"], *q);
    }

    #[test]
    fn malformed_requests_are_rejected_without_changing_the_record() {
        let mut w = Workspace::default();
        let id = add(&mut w);
        let later = stamp(NOW + 500, "ubuntu");
        let before = read("todo.get", json!({"id":id}), &w).unwrap();
        for (action, params) in [
            ("todo.list", json!({"unknown":true})),
            ("todo.get", json!({"id":id,"unused":0})),
            ("progress.list", json!({"todo_id":" "})),
            ("progress.list", json!({"day":"2026-02-30"})),
            ("progress.list", json!({"day":"2026-2-1"})),
            ("todo.list", json!({"is_completed":null})),
        ] {
            assert!(read(action, params, &w).is_err(), "{action}");
        }
        for (action, params) in [
            ("todo.update", json!({"id":id})),
            ("todo.update", json!({"id":id,"title":" "})),
            ("todo.update", json!({"id":id,"notes":null,"title":"改变"})),
            ("todo.update", json!({"id":id,"deadline_ms":-1})),
            (
                "todo.add",
                json!({"title":"越界","deadline_ms":253_402_300_800_000_i64}),
            ),
            ("todo.update", json!({"id":id,"is_completed":"yes"})),
            ("todo.delete", json!({"id":id,"title":"其他字段"})),
            ("todo.delete", json!([id])),
            ("step.add", json!({"todo_id":id,"title":" "})),
            ("progress.add", json!({"todo_id":id,"note":" "})),
            (
                "progress.add",
                json!({"todo_id":id,"note":"进度","at_ms":0}),
            ),
            (
                "progress.answer",
                json!({"todo_id":id,"id":"missing","answer":"答案"}),
            ),
        ] {
            assert!(write(action, params, &mut w, &later).is_err(), "{action}");
        }
        assert_eq!(read("todo.get", json!({"id":id}), &w).unwrap(), before);
    }
}
