//! Local reminder state machine. All instants are Unix milliseconds supplied by
//! the caller. Persist changes (including a poll) before dispatching notifications.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fmt;
use uuid::Uuid;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReminderBook {
    pub reminders: Vec<Reminder>,
    pub occurrences: Vec<Occurrence>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reminder {
    pub id: String,
    pub title: String,
    pub todo_id: Option<String>,
    pub kind: ReminderKind,
    pub status: ReminderStatus,
    /// A resource can end after all of its warnings were acknowledged.
    pub ended_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReminderKind {
    Once,
    HpcQueue,
    HpcAllocation {
        start_ms: i64,
        expires_at_ms: i64,
        leads_ms: Vec<i64>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReminderStatus {
    Active,
    Completed,
    Cancelled,
    Released,
    Expired,
}

impl Reminder {
    fn finish(&mut self, status: ReminderStatus, at_ms: i64) {
        self.status = status;
        self.ended_at_ms = Some(at_ms);
    }

    fn expiry(&self) -> Option<i64> {
        match self.kind {
            ReminderKind::HpcAllocation { expires_at_ms, .. } => Some(expires_at_ms),
            _ => None,
        }
    }
}

/// One scheduled delivery. Keep the original title and scheduled time even
/// after the reminder is edited, so history describes what actually happened.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Occurrence {
    pub id: String,
    pub reminder_id: String,
    pub title: String,
    pub scheduled_ms: i64,
    pub due_ms: i64,
    pub fired_at_ms: Option<i64>,
    pub resolved_at_ms: Option<i64>,
    pub status: OccurrenceStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OccurrenceStatus {
    Pending,
    Fired,
    Acknowledged,
    Snoozed,
    Cancelled,
    Missed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReminderError(&'static str);

impl fmt::Display for ReminderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for ReminderError {}

type Result<T> = std::result::Result<T, ReminderError>;

/// The same absolute instants used to save the plan. Skip leads that have
/// already passed or would fire before (or exactly at) the grant.
pub fn preview_hpc(
    start_ms: i64,
    expires_at_ms: i64,
    leads_ms: &[i64],
    now_ms: i64,
) -> Result<Vec<i64>> {
    if expires_at_ms <= start_ms.max(now_ms) {
        return Err(ReminderError("回收时间必须晚于开始时间和当前时间"));
    }
    if leads_ms.iter().any(|&lead| lead <= 0) {
        return Err(ReminderError("请设置大于零的提前量"));
    }
    let mut times: Vec<_> = leads_ms
        .iter()
        .filter_map(|&lead| expires_at_ms.checked_sub(lead))
        .filter(|&t| t > start_ms.max(now_ms))
        .collect();
    if times.is_empty() {
        return Err(ReminderError(
            "请至少选择一个在可用时段内且尚未过去的提醒时间",
        ));
    }
    times.sort_unstable();
    times.dedup();
    Ok(times)
}

fn valid_schedule(title: &str, due_ms: i64, now_ms: i64) -> Result<()> {
    if title.trim().is_empty() || due_ms <= now_ms {
        return Err(ReminderError("请填写标题并选择未来的提醒时间"));
    }
    Ok(())
}

impl Occurrence {
    fn open(&self) -> bool {
        matches!(
            self.status,
            OccurrenceStatus::Pending | OccurrenceStatus::Fired
        )
    }

    fn new(reminder: &Reminder, due_ms: i64) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            reminder_id: reminder.id.clone(),
            title: reminder.title.clone(),
            scheduled_ms: due_ms,
            due_ms,
            fired_at_ms: None,
            resolved_at_ms: None,
            status: OccurrenceStatus::Pending,
        }
    }

    fn resolve(&mut self, status: OccurrenceStatus, now_ms: i64) {
        self.status = status;
        self.resolved_at_ms = Some(now_ms);
    }
}

impl ReminderBook {
    pub fn get(&self, id: &str) -> Option<&Reminder> {
        self.reminders.iter().find(|r| r.id == id)
    }

    pub fn add_once(
        &mut self,
        title: &str,
        todo_id: Option<&str>,
        due_ms: i64,
        now_ms: i64,
    ) -> Result<String> {
        valid_schedule(title, due_ms, now_ms)?;
        if todo_id.is_some_and(|id| id.trim().is_empty()) {
            return Err(ReminderError("关联的待办编号不能为空"));
        }
        Ok(self.insert(title, ReminderKind::Once, todo_id, &[due_ms]))
    }

    /// Acknowledging a check leaves the queue active for another check or a grant.
    pub fn queue_hpc(&mut self, title: &str, due_ms: i64, now_ms: i64) -> Result<String> {
        valid_schedule(title, due_ms, now_ms)?;
        Ok(self.insert(title, ReminderKind::HpcQueue, None, &[due_ms]))
    }

    fn insert(
        &mut self,
        title: &str,
        kind: ReminderKind,
        todo_id: Option<&str>,
        times: &[i64],
    ) -> String {
        let reminder = Reminder {
            id: Uuid::new_v4().to_string(),
            title: title.trim().to_owned(),
            todo_id: todo_id.map(str::to_owned),
            kind,
            status: ReminderStatus::Active,
            ended_at_ms: None,
        };
        let id = reminder.id.clone();
        self.occurrences
            .extend(times.iter().map(|&t| Occurrence::new(&reminder, t)));
        self.reminders.push(reminder);
        id
    }

    /// Grant a queued request, revise an existing allocation, or create
    /// one directly. Validate first so a bad edit never drops a valid alarm.
    pub fn allocate_hpc(
        &mut self,
        id: Option<&str>,
        title: &str,
        start_ms: i64,
        expires_at_ms: i64,
        leads_ms: &[i64],
        now_ms: i64,
    ) -> Result<String> {
        let times = preview_hpc(start_ms, expires_at_ms, leads_ms, now_ms)?;
        if title.trim().is_empty() {
            return Err(ReminderError("请填写资源名称"));
        }
        let mut leads_ms = leads_ms.to_vec();
        leads_ms.sort_unstable_by(|a, b| b.cmp(a));
        leads_ms.dedup();
        let kind = ReminderKind::HpcAllocation {
            start_ms,
            expires_at_ms,
            leads_ms,
        };
        let Some(id) = id else {
            return Ok(self.insert(title, kind, None, &times));
        };
        let index = self.active_index(id)?;
        if self.reminders[index].kind == ReminderKind::Once {
            return Err(ReminderError("请选择 HPC 申请"));
        }
        self.cancel_open(id, now_ms);
        let reminder = &mut self.reminders[index];
        reminder.title = title.trim().to_owned();
        reminder.kind = kind;
        self.occurrences
            .extend(times.into_iter().map(|t| Occurrence::new(reminder, t)));
        Ok(id.to_owned())
    }

    fn active_index(&self, id: &str) -> Result<usize> {
        self.reminders
            .iter()
            .position(|r| r.id == id && r.status == ReminderStatus::Active)
            .ok_or(ReminderError("提醒已结束或不存在"))
    }

    fn cancel_open(&mut self, id: &str, now_ms: i64) {
        for o in &mut self.occurrences {
            if o.reminder_id == id && o.open() {
                o.resolve(OccurrenceStatus::Cancelled, now_ms);
            }
        }
    }

    pub fn reschedule(&mut self, id: &str, title: &str, due_ms: i64, now_ms: i64) -> Result<()> {
        let index = self.active_index(id)?;
        valid_schedule(title, due_ms, now_ms)?;
        if self.reminders[index].expiry().is_some() {
            return Err(ReminderError("请修改 HPC 回收时间"));
        }
        self.cancel_open(id, now_ms);
        let reminder = &mut self.reminders[index];
        reminder.title = title.trim().to_owned();
        self.occurrences.push(Occurrence::new(reminder, due_ms));
        Ok(())
    }

    pub fn cancel(&mut self, id: &str, now_ms: i64) -> Result<()> {
        let index = self.active_index(id)?;
        self.cancel_open(id, now_ms);
        self.reminders[index].finish(ReminderStatus::Cancelled, now_ms);
        Ok(())
    }

    pub fn release(&mut self, id: &str, now_ms: i64) -> Result<()> {
        let index = self.active_index(id)?;
        if self.reminders[index].expiry().is_none_or(|t| t <= now_ms) {
            return Err(ReminderError("只能释放尚未回收的 HPC 资源"));
        }
        self.cancel_open(id, now_ms);
        self.reminders[index].finish(ReminderStatus::Released, now_ms);
        Ok(())
    }

    pub fn cancel_todo(&mut self, todo_id: &str, now_ms: i64) -> bool {
        let mut ids = HashSet::new();
        for r in &mut self.reminders {
            if r.status == ReminderStatus::Active && r.todo_id.as_deref() == Some(todo_id) {
                r.finish(ReminderStatus::Cancelled, now_ms);
                ids.insert(r.id.as_str());
            }
        }
        if ids.is_empty() {
            return false;
        }
        for o in &mut self.occurrences {
            if o.open() && ids.contains(o.reminder_id.as_str()) {
                o.resolve(OccurrenceStatus::Cancelled, now_ms);
            }
        }
        true
    }

    fn fired(&mut self, id: &str) -> Result<(&mut Occurrence, &mut Reminder)> {
        let occurrence = self
            .occurrences
            .iter_mut()
            .find(|o| o.id == id && o.status == OccurrenceStatus::Fired)
            .ok_or(ReminderError("提醒已处理或不存在"))?;
        let reminder = self
            .reminders
            .iter_mut()
            .find(|r| r.id == occurrence.reminder_id)
            .ok_or(ReminderError("未找到提醒"))?;
        Ok((occurrence, reminder))
    }

    pub fn snooze(&mut self, id: &str, until_ms: i64, now_ms: i64) -> Result<()> {
        let (occurrence, reminder) = self.fired(id)?;
        if until_ms <= now_ms {
            return Err(ReminderError("延后时间必须晚于当前时间"));
        }
        if reminder.expiry().is_some_and(|t| until_ms >= t) {
            return Err(ReminderError("不能延后到 HPC 回收时间或之后"));
        }
        let mut next = Occurrence::new(reminder, until_ms);
        next.scheduled_ms = occurrence.scheduled_ms;
        occurrence.resolve(OccurrenceStatus::Snoozed, now_ms);
        self.occurrences.push(next);
        Ok(())
    }

    pub fn acknowledge(&mut self, id: &str, now_ms: i64) -> Result<()> {
        let (occurrence, reminder) = self.fired(id)?;
        occurrence.resolve(OccurrenceStatus::Acknowledged, now_ms);
        if reminder.kind == ReminderKind::Once {
            reminder.finish(ReminderStatus::Completed, now_ms);
        }
        Ok(())
    }

    pub fn upcoming(&self) -> Vec<&Occurrence> {
        let mut pending: Vec<_> = self
            .occurrences
            .iter()
            .filter(|o| o.status == OccurrenceStatus::Pending)
            .collect();
        pending.sort_by_key(|o| o.due_ms);
        pending
    }

    pub fn unacknowledged(&self) -> Vec<&Occurrence> {
        self.occurrences
            .iter()
            .filter(|o| o.status == OccurrenceStatus::Fired)
            .collect()
    }

    /// Earliest pending delivery or expiry. The host may sleep until then
    /// and should also check on launch, resume and system clock changes.
    pub fn next_wake_ms(&self) -> Option<i64> {
        let expiries = self
            .reminders
            .iter()
            .filter(|r| r.status == ReminderStatus::Active)
            .filter_map(Reminder::expiry);
        self.occurrences
            .iter()
            .filter(|o| o.status == OccurrenceStatus::Pending)
            .map(|o| o.due_ms)
            .chain(expiries)
            .min()
    }

    /// Returns only *new* notifications. Also retires expired allocations, even
    /// when nothing fired. On resume, a later scheduled warning supersedes all
    /// earlier outstanding warnings (including snoozes) for that allocation.
    pub fn poll(&mut self, now_ms: i64) -> Vec<Occurrence> {
        if self.next_wake_ms().is_none_or(|t| t > now_ms) {
            return Vec::new();
        }
        let mut latest = HashMap::new();
        for reminder in &mut self.reminders {
            if reminder.status != ReminderStatus::Active {
                continue;
            }
            if let Some(end) = reminder.expiry().filter(|&t| t <= now_ms) {
                reminder.finish(ReminderStatus::Expired, end);
            } else {
                latest.insert(reminder.id.as_str(), i64::MIN);
            }
        }
        for o in &self.occurrences {
            if o.status == OccurrenceStatus::Pending && o.due_ms <= now_ms {
                if let Some(t) = latest.get_mut(o.reminder_id.as_str()) {
                    *t = (*t).max(o.scheduled_ms);
                }
            }
        }
        let mut fired = Vec::new();
        for o in self.occurrences.iter_mut().filter(|o| o.open()) {
            if latest
                .get(o.reminder_id.as_str())
                .is_none_or(|&t| t > o.scheduled_ms)
            {
                o.resolve(OccurrenceStatus::Missed, now_ms);
            } else if o.status == OccurrenceStatus::Pending && o.due_ms <= now_ms {
                o.status = OccurrenceStatus::Fired;
                o.fired_at_ms = Some(now_ms);
                fired.push(o.clone());
            }
        }
        fired.sort_by_key(|o| o.due_ms);
        fired
    }
}
