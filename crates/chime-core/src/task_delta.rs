//! Replay task fields independently. A checkbox must not overwrite an offline
//! rename, and changing the title must not restore a cleared deadline.
use crate::{
    tasks::{JournalEntry, TaskBook},
    TodoPriority, TodoRecord, TodoSource, TodoStepRecord,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskDelta {
    edits: Vec<Edit>,
    entries: Vec<JournalEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Edit {
    Add(Box<TodoRecord>),
    Update {
        id: String,
        at: i64,
        by: String,
        fields: Vec<Field>,
    },
    AddStep {
        task: String,
        step: TodoStepRecord,
    },
    Step {
        task: String,
        id: String,
        at: i64,
        by: String,
        title: Option<String>,
        note: Option<String>,
        done: Option<bool>,
        delete: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Field {
    Title(String),
    Notes(String),
    Deadline(Option<i64>),
    Remind(Option<i64>),
    Priority(TodoPriority),
    Pinned(bool),
    Completed(bool),
    Snoozes(u32),
    Source(TodoSource),
    Linked(Option<String>),
    Delete,
}

fn fields(a: &TodoRecord, b: &TodoRecord) -> Vec<Field> {
    let mut changes = Vec::new();
    macro_rules! compare {
        ($($field:ident => $kind:ident),+) => {
            $(if a.$field != b.$field {
                changes.push(Field::$kind(b.$field.clone()));
            })+
        };
    }
    compare!(title => Title, notes => Notes, deadline_ms => Deadline, remind_at_ms => Remind,
        priority => Priority, is_pinned => Pinned, is_completed => Completed, snoozed_count => Snoozes,
        source => Source, linked_alert_id => Linked);
    if b.deleted && !a.deleted {
        changes.push(Field::Delete);
    }
    changes
}

impl TaskDelta {
    pub fn closes_tasks(&self) -> bool {
        self.edits.iter().any(|e| match e {
            Edit::Add(t) => t.deleted || t.is_completed,
            Edit::Update { fields, .. } => fields
                .iter()
                .any(|f| matches!(f, Field::Completed(true) | Field::Delete)),
            _ => false,
        })
    }

    pub fn between(before: &TaskBook, after: &TaskBook) -> Option<Self> {
        let old: HashMap<_, _> = before.todos.iter().map(|t| (&t.id, t)).collect();
        let mut edits = Vec::new();
        for t in after.todos.iter().rev() {
            let Some(previous) = old.get(&t.id) else {
                edits.push(Edit::Add(Box::new(t.clone())));
                continue;
            };
            let fields = fields(previous, t);
            if !fields.is_empty()
                || t.updated_at_ms != previous.updated_at_ms
                || t.updated_by != previous.updated_by
            {
                edits.push(Edit::Update {
                    id: t.id.clone(),
                    at: t.updated_at_ms,
                    by: t.updated_by.clone(),
                    fields,
                });
            }
            if previous.steps == t.steps {
                continue;
            }
            let steps: HashMap<_, _> = previous.steps.iter().map(|s| (&s.id, s)).collect();
            for step in &t.steps {
                match steps.get(&step.id) {
                    None => edits.push(Edit::AddStep {
                        task: t.id.clone(),
                        step: step.clone(),
                    }),
                    Some(p) if *p != step => edits.push(Edit::Step {
                        task: t.id.clone(),
                        id: step.id.clone(),
                        at: step.updated_at_ms,
                        by: step.updated_by.clone(),
                        title: (p.title != step.title).then(|| step.title.clone()),
                        note: (p.note != step.note).then(|| step.note.clone()),
                        done: (p.is_done != step.is_done).then_some(step.is_done),
                        delete: step.deleted,
                    }),
                    _ => {}
                }
            }
        }
        let known: HashSet<_> = before.entries.iter().map(|e| &e.id).collect();
        let entries: Vec<_> = after
            .entries
            .iter()
            .filter(|e| !known.contains(&e.id))
            .cloned()
            .collect();
        (!edits.is_empty() || !entries.is_empty()).then_some(Self { edits, entries })
    }

    /// Replay in the enclosing journal's total order, on a disposable working copy.
    pub fn apply(&self, book: &mut TaskBook) -> Result<(), String> {
        for edit in &self.edits {
            match edit {
                Edit::Add(new) => {
                    if new.id.trim().is_empty() || new.title.trim().is_empty() {
                        return Err("同步待办缺少标识或标题".into());
                    }
                    if let Some(old) = book.todos.iter_mut().find(|t| t.id == new.id) {
                        crate::schema::merge_initial_task(old, new);
                    } else {
                        book.todos.insert(0, (**new).clone());
                    }
                }
                Edit::Update { id, at, by, fields } => {
                    let t = find(book, id)?;
                    for f in fields {
                        match f {
                            Field::Title(v) => t.title.clone_from(v),
                            Field::Notes(v) => t.notes.clone_from(v),
                            Field::Deadline(v) => t.deadline_ms = *v,
                            Field::Remind(v) => t.remind_at_ms = *v,
                            Field::Priority(v) => t.priority = *v,
                            Field::Pinned(v) => t.is_pinned = *v,
                            Field::Completed(v) => t.is_completed = *v,
                            Field::Snoozes(v) => t.snoozed_count = *v,
                            Field::Source(v) => t.source = *v,
                            Field::Linked(v) => t.linked_alert_id.clone_from(v),
                            Field::Delete => t.deleted = true,
                        }
                    }
                    t.updated_at_ms = *at;
                    t.updated_by.clone_from(by);
                }
                Edit::AddStep { task, step } => {
                    let t = find(book, task)?;
                    crate::schema::merge_step(&mut t.steps, step);
                }
                Edit::Step {
                    task,
                    id,
                    at,
                    by,
                    title,
                    note,
                    done,
                    delete,
                } => {
                    let s = find(book, task)?
                        .steps
                        .iter_mut()
                        .find(|s| s.id == *id)
                        .ok_or("同步记录缺少对应步骤")?;
                    if let Some(v) = title {
                        s.title.clone_from(v);
                    }
                    if let Some(v) = note {
                        s.note.clone_from(v);
                    }
                    if let Some(v) = done {
                        s.is_done = *v;
                    }
                    s.deleted |= delete;
                    s.updated_at_ms = *at;
                    s.updated_by.clone_from(by);
                }
            }
        }
        for e in &self.entries {
            if e.id.trim().is_empty()
                || e.stamp.day.is_empty()
                || e.stamp.offset_seconds.unsigned_abs() >= 86_400
                || e.stamp.device_id.trim().is_empty()
            {
                return Err("同步进度的日期或来源无效".into());
            }
            let start = book
                .entries
                .partition_point(|old| old.stamp.at_ms < e.stamp.at_ms);
            let previous = book.entries[start..]
                .iter()
                .take_while(|old| old.stamp.at_ms == e.stamp.at_ms)
                .find(|old| old.id == e.id);
            match previous {
                Some(old) if old != e => return Err("进度标识重复且内容不一致".into()),
                Some(_) => continue,
                None => book.log(e.clone()),
            }
        }
        Ok(())
    }
}
fn find<'a>(book: &'a mut TaskBook, id: &str) -> Result<&'a mut TodoRecord, String> {
    book.todos
        .iter_mut()
        .find(|t| t.id == id)
        .ok_or_else(|| "同步记录缺少对应待办".into())
}
