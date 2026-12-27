//! Audit information travels with the immutable revision. The values here are
//! what the writer saw, even if a concurrent change later wins during replay.
use super::Workspace;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    pub kind: String,
    pub op: String,
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    pub title: String,
    pub before: Value,
    pub after: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Audit {
    pub source: String,
    pub actor: String,
    pub at_ms: i64,
    pub action: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    pub changes: Vec<Change>,
}

#[derive(Serialize)]
pub struct Record<'a> {
    pub id: &'a str,
    pub device_id: &'a str,
    pub seq: usize,
    #[serde(flatten)]
    pub audit: &'a Audit,
    #[serde(skip_serializing_if = "<[Change]>::is_empty")]
    pub automatic: &'a [Change],
}

impl Workspace {
    pub fn history(&self) -> Vec<Record<'_>> {
        let mut items: Vec<_> = self
            .journal
            .0
            .values()
            .flatten()
            .filter_map(|r| {
                r.delta
                    .audit
                    .as_ref()
                    .filter(|a| !a.changes.is_empty())
                    .map(|audit| (r, audit))
            })
            .collect();
        items.sort_unstable_by(|(a, _), (b, _)| (b.clock, &b.writer).cmp(&(a.clock, &a.writer)));
        items
            .into_iter()
            .map(|(r, audit)| Record {
                id: &r.id,
                device_id: &r.writer,
                seq: r.seq,
                automatic: self.automatic.get(&r.id).map_or(&[], Vec::as_slice),
                audit,
            })
            .collect()
    }
}

impl Audit {
    pub fn local(source: &str, now: i64) -> Self {
        Self {
            at_ms: now,
            source: source.into(),
            actor: source.into(),
            action: String::new(),
            request_id: None,
            changes: Vec::new(),
        }
    }

    /// Only visit the domain records. Preferences, SSH aliases, paths and
    /// credentials never become inputs to the audit log.
    pub(super) fn capture(&mut self, a: &Workspace, b: &Workspace) {
        macro_rules! changed {
            ($from:expr, $to:expr, |$old:ident, $item:ident| $body:block) => {{
                let previous: HashMap<_,_> = $from.iter().map(|v| (&v.id, v)).collect();
                for $item in &$to {
                    let $old = previous.get(&$item.id).copied();
                    if $old != Some($item) $body
                }
            }};
        }
        if a.tasks.todos != b.tasks.todos {
            changed!(a.tasks.todos, b.tasks.todos, |old, t| {
                self.note("todo", &t.id, None, &t.title, old, t, t.deleted);
                let empty = Vec::new();
                let prior = old.map_or(&empty, |o| &o.steps);
                changed!(prior, t.steps, |s, step| {
                    self.note(
                        "step",
                        &step.id,
                        Some(&t.id),
                        &step.title,
                        s,
                        step,
                        step.deleted,
                    );
                });
            });
        }
        if a.tasks.entries != b.tasks.entries {
            changed!(a.tasks.entries, b.tasks.entries, |old, e| {
                self.note(
                    "progress",
                    &e.id,
                    Some(&e.todo_id),
                    &e.todo_title,
                    old,
                    e,
                    false,
                );
            });
        }
        if a.reminders.reminders != b.reminders.reminders {
            changed!(a.reminders.reminders, b.reminders.reminders, |old, r| {
                let removed = r.status == chime_core::reminders::ReminderStatus::Cancelled;
                self.note(
                    "reminder",
                    &r.id,
                    r.todo_id.as_deref(),
                    &r.title,
                    old,
                    r,
                    removed,
                );
            });
        }
        if a.reminders.occurrences != b.reminders.occurrences {
            changed!(
                a.reminders.occurrences,
                b.reminders.occurrences,
                |old, o| {
                    self.note(
                        "occurrence",
                        &o.id,
                        Some(&o.reminder_id),
                        &o.title,
                        old,
                        o,
                        false,
                    );
                }
            );
        }
        if a.alerts != b.alerts {
            changed!(a.alerts, b.alerts, |old, rule| {
                self.note(
                    "price",
                    &rule.id,
                    None,
                    &format!("{} {}", rule.code, rule.name),
                    old,
                    rule,
                    rule.deleted,
                );
            });
        }
        if a.hpc != b.hpc {
            self.note(
                "hpc",
                "hpc",
                None,
                "HPC 提醒模板",
                Some(&a.hpc),
                &b.hpc,
                false,
            );
        }
        if self.action.is_empty() {
            if let Some(first) = self.changes.first() {
                self.action = format!("{}.{}", first.kind, first.op);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn note<T: Serialize>(
        &mut self,
        kind: &str,
        id: &str,
        parent_id: Option<&str>,
        title: &str,
        old: Option<&T>,
        new: &T,
        removed: bool,
    ) {
        let view = |v: &T| {
            let mut val = json!(v);
            let obj = val.as_object_mut().expect("record types are objects");
            for field in ["id", "updated_by", "updated_at_ms", "steps"] {
                obj.remove(field);
            }
            val
        };
        let mut after = view(new);
        let mut before = old.map_or(Value::Null, view);
        let op = if old.is_none() {
            "add"
        } else if removed {
            "delete"
        } else {
            "update"
        };
        if let (Some(a), Some(b)) = (before.as_object_mut(), after.as_object_mut()) {
            b.retain(|k, v| a.get(k) != Some(v));
            if b.is_empty() {
                return;
            }
            if !removed {
                a.retain(|k, _| b.contains_key(k));
            }
        }
        self.changes.push(Change {
            kind: kind.into(),
            id: id.into(),
            parent_id: parent_id.map(str::to_owned),
            op: op.into(),
            title: title.into(),
            before,
            after,
        });
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        replica::{Heads, SyncConfig},
        workspace::Profile,
    };

    #[test]
    fn a_local_only_task_has_an_audit_trail_even_after_deletion_and_late_pairing() {
        let root = tempfile::tempdir().unwrap();
        let p = Profile::local(root.path().join("a"));
        let mut d = p.open(0).unwrap();
        let id = d.save(10, |w, s| Ok(w.tasks.create("读论文", s)?)).unwrap();
        d.save(20, |w, s| Ok(w.tasks.edit(&id, "读附录", "", None, s)?))
            .unwrap();
        d.add_once("明天继续", Some(&id), 1000, 25).unwrap();
        d.delete(&id, 30).unwrap();
        assert_eq!(d.data().journal.len(), 4);
        let mut d = p.open(31).unwrap();
        let all = d.data().history();
        let edits: Vec<_> = all
            .iter()
            .flat_map(|r| &r.audit.changes)
            .filter(|c| c.id == id)
            .collect();
        assert_eq!(edits.len(), 3);
        assert_eq!(edits[0].op, "delete");
        assert_eq!(edits[0].before["title"], "读附录");
        assert_eq!(edits[1].before["title"], "读论文");
        assert_eq!(edits[1].after["title"], "读附录");
        assert_eq!(edits[2].op, "add");
        assert_eq!(all[0].audit.at_ms, 30);
        assert_eq!(all[0].audit.source, "desktop");
        assert!(all[0]
            .audit
            .changes
            .iter()
            .any(|c| c.kind == "reminder" && c.op == "delete"));
        d.configure(SyncConfig::host("books")).unwrap();
        let mut other = Profile::local(root.path().join("b")).open(0).unwrap();
        other
            .receive(&d.data().journal.since(&Heads::new()).unwrap())
            .unwrap();
        assert_eq!(d.data().journal, other.data().journal);
        assert_eq!(other.data().history().len(), 4);
        assert!(other.data().tasks.get(&id).is_none());
    }

    #[test]
    fn uncommitted_and_private_changes_do_not_appear_in_shared_history() {
        let root = tempfile::tempdir().unwrap();
        let mut d = Profile::local(root.path().into()).open(0).unwrap();
        d.save(1, |w, _| {
            w.preferences.show_pet = false;
            Ok(())
        })
        .unwrap();
        d.configure(SyncConfig::ssh("my-ubuntu", "books")).unwrap();
        let before = std::fs::read(d.path()).unwrap();
        let failed: Result<(), String> = d.save(2, |w, s| {
            w.tasks.create("not saved", s)?;
            Err("cancel".into())
        });
        assert!(failed.is_err());
        assert_eq!(d.data().journal.len(), 0);
        assert_eq!(std::fs::read(d.path()).unwrap(), before);
    }
}
