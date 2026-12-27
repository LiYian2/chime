//! Replay journal entries in causal order, using the original occurrence IDs,
//! dates and receipts. Re-running the local commands would mint fresh IDs.
use crate::reminders::{
    preview_hpc, Occurrence, OccurrenceStatus as Delivery, Reminder, ReminderBook, ReminderKind,
    ReminderStatus as Plan,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AlarmDelta {
    plans: Vec<Reminder>,
    occurrences: Vec<Occurrence>,
}

impl AlarmDelta {
    /// The book is append-only except for plan edits and occurrence state transitions.
    pub fn between(before: &ReminderBook, after: &ReminderBook) -> Option<Self> {
        if before == after {
            return None;
        }
        let old: HashMap<_, _> = before.occurrences.iter().map(|o| (&o.id, o)).collect();
        let occurrences: Vec<_> = after
            .occurrences
            .iter()
            .filter(|o| old.get(&o.id) != Some(o))
            .cloned()
            .collect();
        // A new schedule also changes the plan when its title, duration etc.
        // happen to match. A snooze retains the original scheduled instant.
        let snoozed: HashSet<_> = occurrences
            .iter()
            .filter(|o| old.contains_key(&o.id) && o.status == Delivery::Snoozed)
            .map(|o| (&o.reminder_id, o.scheduled_ms))
            .collect();
        let scheduled: HashSet<_> = occurrences
            .iter()
            .filter(|o| {
                !old.contains_key(&o.id) && !snoozed.contains(&(&o.reminder_id, o.scheduled_ms))
            })
            .map(|o| &o.reminder_id)
            .collect();
        let old: HashMap<_, _> = before.reminders.iter().map(|r| (&r.id, r)).collect();
        let plans = after
            .reminders
            .iter()
            .filter(|r| old.get(&r.id) != Some(r) || scheduled.contains(&r.id))
            .cloned()
            .collect();
        Some(Self { plans, occurrences })
    }

    /// Validate the entire patch before touching the caller's book. State may
    /// differ on another branch; only check structural invariants and immutable IDs.
    fn validate(&self, book: &ReminderBook) -> Result<(), String> {
        if self.plans.is_empty() && self.occurrences.is_empty() {
            return Err("空的提醒变更".into());
        }
        let mut plans = HashMap::new();
        let mut registrations = HashSet::new();
        for r in &self.plans {
            if r.id.trim().is_empty()
                || r.title.trim().is_empty()
                || r.todo_id.as_ref().is_some_and(|id| id.trim().is_empty())
                || (r.status == Plan::Active) != r.ended_at_ms.is_none()
                || plans.insert(r.id.as_str(), r).is_some()
            {
                return Err("提醒计划或标识无效".into());
            }
            if let Some(old) = book.get(&r.id) {
                if old.todo_id != r.todo_id
                    || (old.kind == ReminderKind::Once) != (r.kind == ReminderKind::Once)
                {
                    return Err("提醒关联发生变化".into());
                }
            } else {
                registrations.insert(&r.id);
            }
            if let ReminderKind::HpcAllocation {
                start_ms,
                expires_at_ms,
                leads_ms,
            } = &r.kind
            {
                preview_hpc(*start_ms, *expires_at_ms, leads_ms, *start_ms)
                    .map_err(|e| e.to_string())?;
            }
            match r.status {
                Plan::Completed if r.kind != ReminderKind::Once => {
                    return Err("仅单次提醒可标记完成".into())
                }
                Plan::Released if expiry(r) <= r.ended_at_ms => return Err("无效的释放时间".into()),
                Plan::Expired if expiry(r) != r.ended_at_ms => return Err("无效的回收时间".into()),
                _ => {}
            }
        }
        let mut seen = HashSet::new();
        let mut snoozed = HashSet::new();
        for o in &self.occurrences {
            let fired = o.fired_at_ms.is_some();
            let closed = o.resolved_at_ms.is_some();
            let valid = match o.status {
                Delivery::Pending => !fired && !closed,
                Delivery::Fired => fired && !closed,
                Delivery::Snoozed | Delivery::Acknowledged => fired && closed,
                Delivery::Missed => closed,
                // An unseen schedule superseded by an offline edit may have
                // no source cancellation time. Don't invent a wall clock.
                Delivery::Cancelled => true,
            };
            if !valid
                || o.fired_at_ms.is_some_and(|t| t < o.due_ms)
                || o.id.trim().is_empty()
                || o.title.trim().is_empty()
                || !seen.insert(&o.id)
            {
                return Err("提醒记录或标识无效".into());
            }
            registrations.remove(&o.reminder_id);
            if let Some(r) = plans.get(o.reminder_id.as_str()).filter(|_| open(o)) {
                if r.status != Plan::Active || r.title != o.title {
                    return Err("提醒记录与计划不符".into());
                }
                if let ReminderKind::HpcAllocation {
                    start_ms,
                    expires_at_ms,
                    ..
                } = r.kind
                {
                    if o.scheduled_ms <= start_ms
                        || o.scheduled_ms >= expires_at_ms
                        || o.due_ms >= expires_at_ms
                    {
                        return Err("提醒超出资源可用时段".into());
                    }
                }
            }
            if let Some(old) = book.occurrences.iter().find(|old| old.id == o.id) {
                if old.reminder_id != o.reminder_id
                    || old.title != o.title
                    || old.due_ms != o.due_ms
                    || old.scheduled_ms != o.scheduled_ms
                {
                    return Err("提醒记录的原始安排发生变化".into());
                }
                // A new follow-up without a schedule change must be backed
                // by an existing occurrence, not by a self-referencing ID.
                if o.status == Delivery::Snoozed {
                    snoozed.insert((&o.reminder_id, o.scheduled_ms));
                }
            } else if !plans.contains_key(o.reminder_id.as_str())
                && (!snoozed.contains(&(&o.reminder_id, o.scheduled_ms))
                    || book.get(&o.reminder_id).is_none())
            {
                return Err("提醒记录没有对应计划".into());
            }
        }
        if !registrations.is_empty() {
            return Err("缺少提醒计划的首次安排".into());
        }
        Ok(())
    }

    /// Apply one operation after its causal predecessors. Replay the union in
    /// the same order on all devices. The last replacement schedule wins, but
    /// explicit cancellation, release and one-off completion stop later edits.
    /// Acknowledgment retires competing snoozes of that warning only.
    pub fn apply(&self, book: &mut ReminderBook) -> Result<(), String> {
        self.validate(book)?;
        let initial_plans = book.reminders.len();
        let old_len = book.occurrences.len();
        let mut replaced = HashMap::new();
        let mut ended = HashMap::new();
        for r in &self.plans {
            let current: &Reminder = if let Some(old) = book.reminders[..initial_plans]
                .iter_mut()
                .find(|old| old.id == r.id)
            {
                let accepted = accepts(old, r);
                if r.status == Plan::Active {
                    let new_schedule = self.occurrences.iter().any(|o| {
                        o.reminder_id == r.id && !book.occurrences.iter().any(|old| old.id == o.id)
                    });
                    if !new_schedule {
                        continue;
                    }
                    // Last replacement in journal order wins. Cancel even
                    // a concurrent schedule that the editor couldn't see.
                    let at = self
                        .occurrences
                        .iter()
                        .find(|o| o.reminder_id == r.id && o.status == Delivery::Cancelled)
                        .and_then(|o| o.resolved_at_ms);
                    replaced.insert(r.id.as_str(), (accepted, at));
                }
                if accepted {
                    old.clone_from(r);
                }
                old
            } else {
                book.reminders.push(r.clone());
                r
            };
            if let Some(at) = current.ended_at_ms {
                let status = if current.status == Plan::Expired {
                    Delivery::Missed
                } else {
                    Delivery::Cancelled
                };
                ended.insert(r.id.as_str(), (status, at));
            }
        }
        let mut final_slots = HashMap::new();
        let mut blocked = HashMap::new();
        for o in &self.occurrences {
            // A snooze creates a new occurrence ID, but the original schedule
            // still identifies this warning within its plan.
            let slot = (o.reminder_id.as_str(), o.scheduled_ms);
            if let Some(old) = book.occurrences[..old_len]
                .iter_mut()
                .find(|old| old.id == o.id)
            {
                // Either desktop can acknowledge its own follow-up, including
                // a follow-up already retired by a concurrent snooze here.
                if (old.status == Delivery::Snoozed
                    || (old.status == Delivery::Cancelled && old.scheduled_ms != old.due_ms))
                    && matches!(o.status, Delivery::Acknowledged | Delivery::Missed)
                {
                    let status = if o.status == Delivery::Missed {
                        Delivery::Missed
                    } else {
                        Delivery::Cancelled
                    };
                    final_slots.insert(slot, (status, o.resolved_at_ms));
                } else if !open(old) && o.status == Delivery::Snoozed {
                    // Both machines may have created a follow-up. Keep only
                    // the first in journal order, even if it already fired.
                    blocked.insert(slot, old.resolved_at_ms);
                }
                if (open(old) && o.status != Delivery::Pending)
                    || o.status == Delivery::Acknowledged
                {
                    old.clone_from(o);
                }
            } else {
                let mut next = o.clone();
                if let Some(at) = blocked.get(&slot).filter(|_| open(o)) {
                    next.status = Delivery::Cancelled;
                    next.resolved_at_ms = *at;
                }
                book.occurrences.push(next);
            }
        }
        if ended.is_empty() && replaced.is_empty() && final_slots.is_empty() {
            return Ok(());
        }
        for (i, o) in book
            .occurrences
            .iter_mut()
            .enumerate()
            .filter(|(_, o)| open(o))
        {
            let plan = o.reminder_id.as_str();
            let prior = replaced
                .get(plan)
                .filter(|(drop_old, _)| *drop_old == (i < old_len))
                .map(|(_, at)| at);
            if let Some((status, at)) = ended.get(plan) {
                o.status = *status;
                o.resolved_at_ms = Some(*at);
            } else if let Some(at) = prior {
                o.status = Delivery::Cancelled;
                o.resolved_at_ms = *at;
            } else if let Some((status, at)) = final_slots
                .get(&(plan, o.scheduled_ms))
                .filter(|_| o.scheduled_ms != o.due_ms)
            {
                o.status = *status;
                o.resolved_at_ms = *at;
            }
        }
        Ok(())
    }
}

fn open(o: &Occurrence) -> bool {
    matches!(o.status, Delivery::Pending | Delivery::Fired)
}

fn expiry(r: &Reminder) -> Option<i64> {
    match r.kind {
        ReminderKind::HpcAllocation { expires_at_ms, .. } => Some(expires_at_ms),
        _ => None,
    }
}

fn accepts(old: &Reminder, new: &Reminder) -> bool {
    match (old.status, new.status) {
        (Plan::Released | Plan::Cancelled, _) => false,
        (_, Plan::Released | Plan::Cancelled) => true,
        (Plan::Completed, _) => false,
        // Expiry is a machine observation of one allocation's end time.
        // A user may already have extended that allocation on another device.
        (Plan::Expired, Plan::Active) => expiry(new) > expiry(old),
        (_, Plan::Expired) => expiry(old) == expiry(new),
        // A queue check can be repeated but cannot un-grant resources.
        (_, Plan::Active) if expiry(old).is_some() => new.kind != ReminderKind::HpcQueue,
        _ => true,
    }
}
