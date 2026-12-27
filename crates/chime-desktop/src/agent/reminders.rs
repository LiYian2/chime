//! Commands run inside the caller's workspace transaction. Only the desktop
//! scheduler may fire an occurrence or deliver a notification.

use crate::{
    calendar::{DAY, HOUR},
    workspace::Workspace,
};
use chime_core::{
    reminders::{OccurrenceStatus, ReminderError, ReminderKind, ReminderStatus},
    tasks::TaskStamp,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;

pub(super) const OPS: &[(&str, bool, &str)] = &[
    (
        "reminder.list",
        false,
        "查询当前计划和未处理的提醒，可选 todo_id、include_history",
    ),
    ("reminder.get", false, "按 id 查询计划和所有触发记录"),
    (
        "reminder.add",
        true,
        "新建定时提醒，填 title、due_ms，可选 todo_id",
    ),
    (
        "reminder.update",
        true,
        "修改定时或排队提醒，填 id 和 title 或 due_ms",
    ),
    ("reminder.delete", true, "按 id 取消提醒，历史保留"),
    ("reminder.ack", true, "确认已触发的提醒，填 occurrence_id"),
    (
        "reminder.snooze",
        true,
        "延后已触发的提醒，填 occurrence_id、until_ms",
    ),
    ("hpc.get", false, "读取默认时长和提前量，无参数"),
    (
        "hpc.update",
        true,
        "设置模板，可选 days、hours、leads_ms（1 天、2 小时、15 分钟或 1 分钟）",
    ),
    ("hpc.queue", true, "添加排队提醒，填 due_ms，可选 title"),
    (
        "hpc.allocate",
        true,
        "新增或修改资源，可选 id、title、start_ms、expires_at_ms、leads_ms",
    ),
    ("hpc.release", true, "按 id 提前释放资源"),
];

// CPUI dates stop at year 9999. Check computed expiry as well as input
// instants so the desktop can always reopen the schedule for editing.
fn instant(ms: i64) -> Result<i64, String> {
    if !(0..=253_402_300_799_999).contains(&ms) {
        return Err("时间应为 1970 至 9999 年之间的 Unix 毫秒值".into());
    }
    Ok(ms)
}

fn parse<T: serde::de::DeserializeOwned>(params: Value) -> Result<T, String> {
    let fields = params.as_object().ok_or("请传入 JSON 对象")?;
    if fields.values().any(Value::is_null) {
        return Err("可选参数请省略，勿填 null".into());
    }
    super::parse(params)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Id {
    id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Filter {
    #[serde(default)]
    include_history: bool,
    todo_id: Option<String>,
}

pub(super) fn read(action: &str, params: Value, w: &Workspace) -> Result<Value, String> {
    let book = &w.reminders;
    let filter: Filter = match action {
        "reminder.get" => {
            let Id { id } = parse(params)?;
            let mut plan = json!(book.get(&id).ok_or("未找到提醒")?);
            plan["occurrences"] = Value::Array(
                book.occurrences
                    .iter()
                    .filter(|o| o.reminder_id == id)
                    .map(|o| json!(o))
                    .collect(),
            );
            return Ok(plan);
        }
        "hpc.get" => {
            if params != json!({}) {
                return Err("hpc.get 无需参数".into());
            }
            return Ok(json!({"days":w.hpc.days,"hours":w.hpc.hours,"leads_ms":w.hpc.leads}));
        }
        "reminder.list" => parse(params)?,
        _ => return Err("未知查询".into()),
    };
    let mut grouped = HashMap::<_, Vec<_>>::new();
    for o in &book.occurrences {
        if filter.include_history
            || matches!(
                o.status,
                OccurrenceStatus::Pending | OccurrenceStatus::Fired
            )
        {
            grouped.entry(o.reminder_id.as_str()).or_default().push(o);
        }
    }
    let plans = book
        .reminders
        .iter()
        .filter(|r| {
            (filter.include_history || r.status == ReminderStatus::Active)
                && filter
                    .todo_id
                    .as_ref()
                    .is_none_or(|id| r.todo_id.as_ref() == Some(id))
        })
        .map(|r| {
            let mut value = json!(r);
            value["occurrences"] = json!(grouped.remove(r.id.as_str()).unwrap_or_default());
            value
        })
        .collect();
    Ok(Value::Array(plans))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Once {
    title: String,
    due_ms: i64,
    todo_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    id: String,
    title: Option<String>,
    due_ms: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ack {
    occurrence_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Snooze {
    occurrence_id: String,
    until_ms: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Preset {
    days: Option<i32>,
    hours: Option<i32>,
    leads_ms: Option<Vec<i64>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Queue {
    due_ms: i64,
    title: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Allocation {
    id: Option<String>,
    title: Option<String>,
    start_ms: Option<i64>,
    expires_at_ms: Option<i64>,
    leads_ms: Option<Vec<i64>>,
}

fn reason(e: ReminderError) -> String {
    e.to_string()
}

// A queued grant inherits the template. An edited grant keeps its own
// timing and lead times, even if the template has changed since approval.
fn allocate(mut p: Allocation, w: &mut Workspace, now: i64) -> Result<String, String> {
    let book = &mut w.reminders;
    if let Some(id) = p.id.as_deref() {
        let r = book
            .get(id)
            .filter(|r| r.status == ReminderStatus::Active)
            .ok_or("HPC 申请已结束或不存在")?;
        if !matches!(r.kind, ReminderKind::HpcQueue) || r.title != "HPC 排队" {
            p.title.get_or_insert_with(|| r.title.clone());
        }
        if let ReminderKind::HpcAllocation {
            start_ms,
            expires_at_ms,
            leads_ms,
        } = &r.kind
        {
            if *expires_at_ms <= now {
                return Err("资源已回收".into());
            }
            p.start_ms.get_or_insert(*start_ms);
            p.expires_at_ms.get_or_insert(*expires_at_ms);
            let leads = p.leads_ms.get_or_insert_with(|| leads_ms.clone());
            leads.sort_unstable_by(|a, b| b.cmp(a));
            leads.dedup();
            if p.start_ms == Some(*start_ms)
                && p.expires_at_ms == Some(*expires_at_ms)
                && leads == leads_ms
                && p.title.as_deref().map(str::trim) == Some(&r.title)
            {
                return Ok(id.to_owned());
            }
        }
    }
    let title = p.title.as_deref().unwrap_or("HPC 资源");
    let start = instant(p.start_ms.unwrap_or(now))?;
    let expiry =
        instant(p.expires_at_ms.unwrap_or_else(|| {
            start + i64::from(w.hpc.days) * DAY + i64::from(w.hpc.hours) * HOUR
        }))?;
    let leads = p.leads_ms.as_deref().unwrap_or(&w.hpc.leads);
    book.allocate_hpc(p.id.as_deref(), title, start, expiry, leads, now)
        .map_err(reason)
}

pub(super) fn write(
    action: &str,
    params: Value,
    w: &mut Workspace,
    at: &TaskStamp,
) -> Result<Value, String> {
    let now = at.at_ms;
    let book = &mut w.reminders;
    let id = match action {
        "reminder.add" => {
            let p: Once = parse(params)?;
            if p.todo_id
                .as_deref()
                .is_some_and(|id| w.tasks.get(id).is_none_or(|t| t.is_completed))
            {
                return Err("请选择未完成的待办".into());
            }
            book.add_once(&p.title, p.todo_id.as_deref(), instant(p.due_ms)?, now)
                .map_err(reason)?
        }
        "reminder.update" => {
            let p: Update = parse(params)?;
            if p.title.is_none() && p.due_ms.is_none() {
                return Err("请填写 title 或 due_ms".into());
            }
            let r = book
                .get(&p.id)
                .filter(|r| r.status == ReminderStatus::Active)
                .ok_or("提醒已结束或不存在")?;
            if matches!(r.kind, ReminderKind::HpcAllocation { .. }) {
                return Err("请用 hpc.allocate 修改 HPC 资源".into());
            }
            let next = book
                .occurrences
                .iter()
                .find(|o| o.reminder_id == p.id && o.status == OccurrenceStatus::Pending)
                .map(|o| o.due_ms);
            let due = p.due_ms.or(next).ok_or("请填写下次提醒的 due_ms")?;
            let title = p.title.as_deref().unwrap_or(&r.title).trim().to_owned();
            if r.title != title || next != Some(due) {
                book.reschedule(&p.id, &title, instant(due)?, now)
                    .map_err(reason)?;
            }
            p.id
        }
        "reminder.delete" => {
            let Id { id } = parse(params)?;
            book.cancel(&id, now).map_err(reason)?;
            id
        }
        "reminder.ack" => {
            let Ack { occurrence_id } = parse(params)?;
            book.acknowledge(&occurrence_id, now).map_err(reason)?;
            occurrence_id
        }
        "reminder.snooze" => {
            let p: Snooze = parse(params)?;
            book.snooze(&p.occurrence_id, instant(p.until_ms)?, now)
                .map_err(reason)?;
            p.occurrence_id
        }
        "hpc.update" => {
            let p: Preset = parse(params)?;
            if p.days.is_none() && p.hours.is_none() && p.leads_ms.is_none() {
                return Err("请填写 days、hours 或 leads_ms".into());
            }
            // Desk::update validates the merged preset using the desktop rules.
            if let Some(mut leads) = p.leads_ms {
                leads.sort_unstable_by(|a, b| b.cmp(a));
                if leads.windows(2).any(|pair| pair[0] == pair[1]) {
                    return Err("请勿重复设置相同的提前量".into());
                }
                w.hpc.leads = leads;
            }
            w.hpc.days = p.days.unwrap_or(w.hpc.days);
            w.hpc.hours = p.hours.unwrap_or(w.hpc.hours);
            "hpc".into()
        }
        "hpc.queue" => {
            let p: Queue = parse(params)?;
            book.queue_hpc(
                p.title.as_deref().unwrap_or("HPC 排队"),
                instant(p.due_ms)?,
                now,
            )
            .map_err(reason)?
        }
        "hpc.allocate" => allocate(parse(params)?, w, now)?,
        "hpc.release" => {
            let Id { id } = parse(params)?;
            book.release(&id, now).map_err(reason)?;
            id
        }
        _ => return Err("未知操作".into()),
    };
    Ok(json!({"id":id}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::{stamp, HOUR};
    const NOW: i64 = 1_800_000_000_000;

    #[test]
    fn linked_reminders_are_retrievable_and_need_an_open_todo() {
        let mut w = Workspace::default();
        let at = stamp(NOW, "desktop");
        let task = w.tasks.create("读论文", &at).unwrap();
        let params = json!({"title":"读附录","due_ms":NOW+HOUR,"todo_id":task});
        let id = write("reminder.add", params.clone(), &mut w, &at).unwrap();
        let plan = read("reminder.get", id, &w).unwrap();
        assert_eq!(plan["todo_id"], task);
        assert!(plan["occurrences"][0]["id"].is_string());
        assert_eq!(plan["occurrences"][0]["status"], "pending");
        assert_eq!(read("reminder.list", json!({}), &w).unwrap(), json!([plan]));

        w.tasks.set_completed(&task, true, &at).unwrap();
        assert!(write("reminder.add", params, &mut w, &at).is_err());
        assert!(write(
            "reminder.add",
            json!({"title":"读附录","due_ms":NOW+HOUR,"todo_id":"missing"}),
            &mut w,
            &at
        )
        .is_err());
    }

    #[test]
    fn rescheduling_then_cancelling_preserves_history_without_duplicate_deliveries() {
        let mut w = Workspace::default();
        let at = stamp(NOW, "test");
        let key = write(
            "reminder.add",
            json!({"title":"旧","due_ms":NOW+HOUR}),
            &mut w,
            &at,
        )
        .unwrap();
        let changed = json!({"id":key["id"],"title":"新"});
        for _ in 0..2 {
            write("reminder.update", changed.clone(), &mut w, &at).unwrap();
        }
        let plans = read("reminder.list", json!({}), &w).unwrap();
        assert_eq!(plans[0]["occurrences"].as_array().unwrap().len(), 1);
        assert_eq!(plans[0]["occurrences"][0]["due_ms"], NOW + HOUR);
        write("reminder.delete", key.clone(), &mut w, &at).unwrap();
        assert_eq!(read("reminder.list", json!({}), &w).unwrap(), json!([]));
        let history = read("reminder.get", key, &w).unwrap();
        assert_eq!(history["status"], "cancelled");
        let events = history["occurrences"].as_array().unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0]["title"], "旧");
        assert_eq!(events[1]["title"], "新");
        assert_eq!(
            read("reminder.list", json!({"include_history":true}), &w).unwrap(),
            json!([history])
        );
    }

    #[test]
    fn snoozing_then_acknowledging_uses_the_distinct_fired_occurrences() {
        let mut w = Workspace::default();
        let key = write(
            "reminder.add",
            json!({"title":"复习","due_ms":NOW+1}),
            &mut w,
            &stamp(NOW, "test"),
        )
        .unwrap();
        // Simulate two deliveries by the desktop scheduler.
        let first = w.reminders.poll(NOW + 1).remove(0);
        let later = stamp(NOW + 2, "test");
        write(
            "reminder.snooze",
            json!({"occurrence_id":first.id,"until_ms":NOW+2}),
            &mut w,
            &stamp(NOW + 1, "test"),
        )
        .unwrap();
        let second = w.reminders.poll(NOW + 2).remove(0);
        assert!(write(
            "reminder.ack",
            json!({"occurrence_id":first.id}),
            &mut w,
            &later
        )
        .is_err());
        write(
            "reminder.ack",
            json!({"occurrence_id":second.id}),
            &mut w,
            &later,
        )
        .unwrap();
        let plan = read("reminder.get", key, &w).unwrap();
        assert_eq!(plan["status"], "completed");
        assert_eq!(plan["occurrences"][0]["status"], "snoozed");
        assert_eq!(plan["occurrences"][1]["status"], "acknowledged");
    }

    #[test]
    fn granting_a_queued_request_applies_the_template_then_releases_it() {
        let mut w = Workspace::default();
        let at = stamp(NOW, "test");
        assert_eq!(read("hpc.get", json!({}), &w).unwrap()["days"], 7);
        let preset = json!({"days":0,"hours":3,"leads_ms":[7_200_000]});
        write("hpc.update", preset.clone(), &mut w, &at).unwrap();
        assert_eq!(read("hpc.get", json!({}), &w).unwrap(), preset);
        let key = write(
            "hpc.queue",
            json!({"title":"GPU","due_ms":NOW+HOUR}),
            &mut w,
            &at,
        )
        .unwrap();
        let plan = read("reminder.get", key.clone(), &w).unwrap();
        assert_eq!(plan["kind"], "hpc_queue");
        let granted = write("hpc.allocate", key.clone(), &mut w, &at).unwrap();
        assert_eq!(granted, key);
        let plan = read("reminder.get", key.clone(), &w).unwrap();
        assert_eq!(plan["title"], "GPU");
        assert_eq!(plan["occurrences"][0]["status"], "cancelled");
        assert_eq!(plan["occurrences"][1]["due_ms"], 1_800_003_600_000_i64);
        assert_eq!(
            plan["kind"]["hpc_allocation"]["expires_at_ms"],
            1_800_010_800_000_i64
        );
        write("hpc.release", key.clone(), &mut w, &at).unwrap();
        assert_eq!(read("reminder.get", key, &w).unwrap()["status"], "released");
    }

    #[test]
    fn editing_an_existing_grant_keeps_unspecified_fields_and_skips_unchanged_schedules() {
        let mut w = Workspace::default();
        let key = write(
            "hpc.allocate",
            json!({"title":"训练","start_ms":NOW,"expires_at_ms":NOW+HOUR,"leads_ms":[60_000]}),
            &mut w,
            &stamp(NOW, "test"),
        )
        .unwrap();
        let later = stamp(NOW + 1, "test");
        let renamed = json!({"id":key["id"],"title":"评估"});
        for _ in 0..2 {
            write("hpc.allocate", renamed.clone(), &mut w, &later).unwrap();
        }
        let grant = read("reminder.get", key, &w).unwrap();
        assert_eq!(grant["kind"]["hpc_allocation"]["start_ms"], NOW);
        assert_eq!(grant["occurrences"].as_array().unwrap().len(), 2);
        assert_eq!(grant["occurrences"][1]["due_ms"], 1_800_003_540_000_i64);
    }

    #[test]
    fn malformed_requests_and_unrepresentable_timestamps_leave_no_changes() {
        let mut w = Workspace::default();
        let at = stamp(NOW, "test");
        for &(op, mutation, _) in OPS {
            let params = json!({"typo":true});
            let result = if mutation {
                write(op, params, &mut w, &at)
            } else {
                read(op, params, &w)
            };
            assert!(result.is_err(), "{op}");
        }
        for (op, params) in [
            (
                "reminder.add",
                json!({"title":"A","due_ms":NOW+HOUR,"todo":"typo"}),
            ),
            ("reminder.add", json!({"title":"B","due_ms":NOW})),
            ("reminder.add", json!({"title":"C","due_ms":i64::MAX})),
            ("hpc.queue", json!({"due_ms":i64::MAX})),
            ("hpc.allocate", json!({"start_ms":i64::MAX})),
            ("hpc.allocate", json!({"expires_at_ms":i64::MAX})),
            (
                "hpc.allocate",
                json!({"start_ms":i64::MIN,"expires_at_ms":NOW+DAY}),
            ),
            ("hpc.allocate", json!({"leads_ms":[-1]})),
            ("hpc.allocate", json!({"id":null})),
            ("hpc.allocate", json!([])),
        ] {
            assert!(
                write(op, params.clone(), &mut w, &at).is_err(),
                "{op} {params}"
            );
        }
        assert!(read("reminder.list", json!([]), &w).is_err());
        assert_eq!(w, Workspace::default());
    }

    #[test]
    fn malformed_presets_are_rejected_by_the_workspace_transaction() {
        let temp = tempfile::tempdir().unwrap();
        let mut desk = crate::workspace::Profile::local(temp.path().into())
            .open(NOW)
            .unwrap();
        let initial = read("hpc.get", json!({}), desk.data()).unwrap();
        for params in [
            json!({"days":-1}),
            json!({"hours":24}),
            json!({"days":0,"hours":1,"leads_ms":[7_200_000]}),
            json!({"leads_ms":[60_000,60_000]}),
            json!({"leads_ms":[4_000]}),
        ] {
            let result = desk.save(NOW, |w, at| write("hpc.update", params.clone(), w, at));
            assert!(result.is_err(), "{params}");
            assert_eq!(read("hpc.get", json!({}), desk.data()).unwrap(), initial);
        }
    }

    #[test]
    fn the_default_queue_label_is_replaced_after_grant() {
        let mut w = Workspace::default();
        let at = stamp(NOW, "test");
        let key = write("hpc.queue", json!({"due_ms":NOW+HOUR}), &mut w, &at).unwrap();
        write("hpc.allocate", key.clone(), &mut w, &at).unwrap();
        let plan = read("reminder.get", key, &w).unwrap();
        assert_eq!(plan["title"], "HPC 资源");
        assert_eq!(plan["occurrences"][0]["title"], "HPC 排队");
    }
}
