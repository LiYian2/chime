//! Each installation appends immutable revisions to its own stream. Only
//! shared domain changes go on the wire. Local settings and credentials do not.
pub(crate) mod audit;
use crate::{
    calendar::{DAY, HOUR, MINUTE},
    ssh_link,
    workspace::{Desk, Workspace},
};
use chime_core::{alarm_delta::AlarmDelta, price_delta::PriceDelta, task_delta::TaskDelta};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use uuid::Uuid;

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "mode", deny_unknown_fields)]
pub(crate) enum SyncConfig {
    #[default]
    Off,
    Host {
        room: String,
    },
    Relay {
        alias: String,
        room: String,
    },
    Ssh {
        alias: String,
        room: String,
    },
}
impl SyncConfig {
    pub fn relay(alias: &str, room: &str) -> Self {
        Self::Relay {
            alias: alias.trim().into(),
            room: room.trim().into(),
        }
    }
    pub fn description(&self) -> String {
        match self {
            Self::Ssh { alias, room } => format!("{alias}  ·  {room}"),
            Self::Relay { alias, room } => format!("独立中转  ·  {alias}  ·  {room}"),
            Self::Host { room } => format!("本机接收  ·  {room}"),
            Self::Off => String::from("尚未连接"),
        }
    }
    pub fn is_backup(&self) -> bool {
        matches!(self, Self::Host { .. })
            || (matches!(self, Self::Relay { .. }) && cfg!(target_os = "linux"))
    }
    pub fn ssh(alias: &str, room: &str) -> Self {
        Self::Ssh {
            alias: alias.trim().into(),
            room: room.trim().into(),
        }
    }
    pub fn host(room: &str) -> Self {
        Self::Host {
            room: room.trim().into(),
        }
    }
    pub fn room(&self) -> Option<&str> {
        match self {
            Self::Off => None,
            Self::Host { room } | Self::Ssh { room, .. } | Self::Relay { room, .. } => Some(room),
        }
    }
    pub fn validate(&self) -> Result<(), String> {
        if let Self::Ssh { alias, .. } | Self::Relay { alias, .. } = self {
            if !ssh_link::valid_alias(alias) {
                return Err("请填写已有的 SSH 主机别名".into());
            }
        }
        if let Some(room) = self.room() {
            validate_room(room)?;
        }
        Ok(())
    }
}
pub fn validate_room(room: &str) -> Result<(), String> {
    if room.is_empty()
        || room.len() > 48
        || !room
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
    {
        return Err("同步组名仅支持 1 至 48 位英文字母、数字、短横线和下划线".into());
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HpcPreset {
    pub days: i32,
    pub hours: i32,
    pub leads: Vec<i64>,
}
impl Default for HpcPreset {
    fn default() -> Self {
        Self {
            days: 7,
            hours: 0,
            leads: vec![DAY, 2 * HOUR],
        }
    }
}
impl HpcPreset {
    fn valid(&self) -> bool {
        (0..=3650).contains(&self.days)
            && (0..24).contains(&self.hours)
            && !self.leads.is_empty()
            && self.leads.len() <= 4
            && self
                .leads
                .iter()
                .all(|d| [DAY, 2 * HOUR, 15 * MINUTE, MINUTE].contains(d))
            && self
                .leads
                .iter()
                .any(|d| *d < self.days as i64 * DAY + self.hours as i64 * HOUR)
    }
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Delta {
    #[serde(skip_serializing_if = "Option::is_none")]
    audit: Option<audit::Audit>,
    #[serde(skip_serializing_if = "Option::is_none")]
    retry: Option<Retry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tasks: Option<TaskDelta>,
    #[serde(skip_serializing_if = "Option::is_none")]
    alarms: Option<AlarmDelta>,
    #[serde(skip_serializing_if = "Option::is_none")]
    prices: Option<PriceDelta>,
    #[serde(skip_serializing_if = "Option::is_none")]
    daily: Option<crate::briefing::Daily>,
    #[serde(skip_serializing_if = "Option::is_none")]
    hpc: Option<HpcPreset>,
}
impl Delta {
    fn between(a: &Workspace, b: &Workspace) -> Option<Self> {
        let value = Self {
            audit: None,
            retry: None,
            tasks: TaskDelta::between(&a.tasks, &b.tasks),
            alarms: AlarmDelta::between(&a.reminders, &b.reminders),
            prices: PriceDelta::between(&a.alerts, &b.alerts),
            daily: b.daily.difference(&a.daily),
            hpc: (a.hpc != b.hpc).then(|| b.hpc.clone()),
        };
        (value.tasks.is_some()
            || value.alarms.is_some()
            || value.prices.is_some()
            || value.daily.is_some()
            || value.hpc.is_some())
        .then_some(value)
    }
    fn apply(&self, w: &mut Workspace) -> Result<(), String> {
        if let Some(change) = &self.tasks {
            change.apply(&mut w.tasks)?;
        }
        if let Some(change) = &self.alarms {
            change.apply(&mut w.reminders)?;
        }
        if let Some(change) = &self.prices {
            change.apply(&mut w.alerts)?;
        }
        if let Some(change) = &self.daily {
            w.daily.merge(change)?;
        }
        if let Some(hpc) = &self.hpc {
            if !hpc.valid() {
                return Err("HPC 默认时长或提前量无效".into());
            }
            w.hpc.clone_from(hpc);
        }
        Ok(())
    }
}

/// Retry payloads are retained only for explicit CLI idempotency keys.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Retry {
    pub params: serde_json::Value,
    pub result: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Revision {
    writer: String,
    seq: usize,
    id: String,
    prev: Option<String>,
    clock: u64,
    delta: Delta,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tip {
    seq: usize,
    id: String,
}
pub type Heads = BTreeMap<String, Tip>;
pub type Batch = Vec<Revision>;

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Journal(BTreeMap<String, Vec<Revision>>);

const FORK: &str = "检测到同一设备有两份不同的记录。请保留两份原文件并检查设备标识。";
const GAP: &str = "同步记录次序不完整，请重新同步";
pub fn valid_device(id: &str) -> bool {
    !id.trim().is_empty() && id.len() <= 192 && !id.chars().any(char::is_control)
}
impl Journal {
    pub fn len(&self) -> usize {
        self.0.values().map(Vec::len).sum()
    }
    pub fn version(&self) -> String {
        let mut version = String::from("v2");
        for tip in self.0.values().filter_map(|list| list.last()) {
            version.push('.');
            version.push_str(&tip.id);
        }
        version
    }
    pub fn receipts<'a>(
        &'a self,
        actor: &'a str,
        key: &'a str,
    ) -> impl Iterator<Item = (Option<&'a str>, &'a str, &'a Retry)> {
        self.0.values().flatten().filter_map(move |r| {
            let a = r.delta.audit.as_ref()?;
            if a.actor != actor || a.request_id.as_deref() != Some(key) {
                return None;
            }
            Some((
                (!a.changes.is_empty()).then_some(r.id.as_str()),
                a.action.as_str(),
                r.delta.retry.as_ref()?,
            ))
        })
    }
    pub fn heads(&self) -> Heads {
        self.0
            .iter()
            .filter_map(|(id, list)| {
                list.last().map(|last| {
                    (
                        id.clone(),
                        Tip {
                            seq: list.len(),
                            id: last.id.clone(),
                        },
                    )
                })
            })
            .collect()
    }
    pub fn since(&self, heads: &Heads) -> Result<Batch, String> {
        let mut batch = vec![];
        for (id, list) in &self.0 {
            let skip = if let Some(tip) = heads.get(id) {
                if tip.seq == 0 || (tip.seq <= list.len() && list[tip.seq - 1].id != tip.id) {
                    return Err(FORK.into());
                }
                tip.seq.min(list.len())
            } else {
                0
            };
            batch.extend_from_slice(&list[skip..]);
        }
        Ok(batch)
    }
    fn append(&mut self, writer: &str, delta: Delta) -> Result<(), String> {
        if !valid_device(writer) {
            return Err("设备标识无效".into());
        }
        let clock = self
            .0
            .values()
            .filter_map(|list| list.last().map(|e| e.clock))
            .max()
            .unwrap_or(0)
            .checked_add(1)
            .ok_or("同步序列已超出范围")?;
        let list = self.0.entry(writer.into()).or_default();
        list.push(Revision {
            writer: writer.into(),
            seq: list.len() + 1,
            id: Uuid::new_v4().to_string(),
            prev: list.last().map(|e| e.id.clone()),
            clock,
            delta,
        });
        Ok(())
    }
    fn verify(list: &[Revision], edit: &Revision) -> Result<(), String> {
        if !valid_device(&edit.writer)
            || Uuid::parse_str(&edit.id).is_err()
            || edit.seq != list.len() + 1
            || edit.prev.as_deref() != list.last().map(|e| e.id.as_str())
            || edit.clock <= list.last().map_or(0, |e| e.clock)
            || edit.clock == u64::MAX
        {
            return Err(GAP.into());
        }
        Ok(())
    }
    /// Merge into a trial copy. Never replace a local file on a gap, fork or
    /// semantic error. A reply racing a new local edit cannot remove that edit.
    pub fn joined(&self, batch: &[Revision]) -> Result<Self, String> {
        let mut trial = self.clone();
        for edit in batch {
            let list = trial.0.entry(edit.writer.clone()).or_default();
            if let Some(old) = edit.seq.checked_sub(1).and_then(|i| list.get(i)) {
                if old != edit {
                    return Err(FORK.into());
                }
            } else {
                Self::verify(list, edit)?;
                list.push(edit.clone());
            }
        }
        Ok(trial)
    }
    pub fn replay(&self) -> Result<Workspace, String> {
        let mut ordered = Vec::with_capacity(self.len());
        for (writer, list) in &self.0 {
            if list.is_empty() {
                return Err(GAP.into());
            }
            for (i, edit) in list.iter().enumerate() {
                if &edit.writer != writer {
                    return Err(GAP.into());
                }
                Self::verify(&list[..i], edit)?;
                ordered.push(edit);
            }
        }
        // Lamport order preserves causality even when the UTC clocks disagree.
        ordered.sort_unstable_by_key(|e| (e.clock, &e.writer));
        let mut w = Workspace::default();
        for e in ordered {
            e.delta.apply(&mut w)?;
            // A linked plan created offline may never have been seen by the
            // device closing its task. Cancel during replay, before a subsequent
            // reopen, so a superseded plan cannot silently become active again.
            if e.delta.alarms.is_some()
                || e.delta.tasks.as_ref().is_some_and(TaskDelta::closes_tasks)
            {
                let mut cancel = BTreeMap::new();
                for reminder in &w.reminders.reminders {
                    if reminder.status != chime_core::reminders::ReminderStatus::Active {
                        continue;
                    }
                    let Some(id) = &reminder.todo_id else {
                        continue;
                    };
                    if let Some(t) = w
                        .tasks
                        .todos
                        .iter()
                        .find(|t| t.id == *id && (t.deleted || t.is_completed))
                    {
                        cancel.insert(&t.id, t.updated_at_ms);
                    }
                }
                if !cancel.is_empty() {
                    let before = Workspace {
                        reminders: w.reminders.clone(),
                        ..Default::default()
                    };
                    for (id, when) in cancel {
                        w.reminders.cancel_todo(id, when);
                    }
                    let after = Workspace {
                        reminders: std::mem::take(&mut w.reminders),
                        ..Default::default()
                    };
                    let mut effects = audit::Audit::local("merge", 0);
                    effects.capture(&before, &after);
                    w.reminders = after.reminders;
                    w.automatic.insert(e.id.clone(), effects.changes);
                }
            }
        }
        validate_links(&w)?;
        Ok(w)
    }
}

fn validate_links(w: &Workspace) -> Result<(), String> {
    let mut seen = HashSet::new();
    for t in &w.tasks.todos {
        if t.id.trim().is_empty() || t.title.trim().is_empty() || !seen.insert(&t.id) {
            return Err("待办为空或标识重复".into());
        }
        let mut steps = HashSet::new();
        if t.steps
            .iter()
            .any(|s| s.title.trim().is_empty() || s.id.trim().is_empty() || !steps.insert(&s.id))
        {
            return Err("待办步骤为空或标识重复".into());
        }
    }
    let mut entries = HashSet::new();
    if w.tasks
        .entries
        .iter()
        .any(|e| !seen.contains(&e.todo_id) || !entries.insert(&e.id))
        || w.reminders
            .reminders
            .iter()
            .filter_map(|r| r.todo_id.as_ref())
            .any(|id| !seen.contains(id))
    {
        return Err("记录存在重复标识或缺少关联待办".into());
    }
    Ok(())
}

impl Desk {
    pub fn configure(&mut self, sync: SyncConfig) -> Result<(), String> {
        sync.validate()?;
        self.update(|w| {
            if sync == SyncConfig::Off {
                if w.sync != SyncConfig::Off {
                    w.preferences.paused = Some(w.sync.clone());
                }
            } else {
                w.preferences.paused = None;
            }
            w.sync = sync;
            Ok(())
        })
    }
    pub fn receive(&mut self, batch: &[Revision]) -> Result<usize, String> {
        if batch.is_empty() {
            return Ok(0);
        }
        let current = &self.data().journal;
        let journal = current.joined(batch)?;
        let count = journal.len() - current.len();
        if count > 0 {
            let mut shared = journal.replay()?;
            self.store.edit(|w| {
                shared.preferences.clone_from(&w.preferences);
                shared.sync.clone_from(&w.sync);
                shared.journal = journal;
                *w = shared;
                Ok(())
            })?;
        }
        Ok(count)
    }
    pub(crate) fn update<T>(
        &mut self,
        f: impl FnOnce(&mut Workspace) -> Result<T, String>,
    ) -> Result<T, String> {
        self.update_at("desktop", crate::calendar::now_ms(), f)
    }
    pub(crate) fn update_at<T>(
        &mut self,
        source: &str,
        now: i64,
        f: impl FnOnce(&mut Workspace) -> Result<T, String>,
    ) -> Result<T, String> {
        self.write_as(audit::Audit::local(source, now), |w| Ok((f(w)?, None)))
            .map(|(result, _)| result)
    }
    pub(crate) fn write_as<T>(
        &mut self,
        mut audit: audit::Audit,
        f: impl FnOnce(&mut Workspace) -> Result<(T, Option<Retry>), String>,
    ) -> Result<(T, Option<String>), String> {
        let device = self.device_id().to_owned();
        self.store.edit_with_previous(|before, w| {
            let (result, retry) = f(w)?;
            if before.alerts != w.alerts {
                // Allocate once at the writer, never on replay. A price moving
                // from A to B and back to A is a new version even on the same day.
                let previous: BTreeMap<_, _> = before.alerts.iter().map(|a| (&a.id, a)).collect();
                for r in &mut w.alerts {
                    match previous.get(&r.id) {
                        Some(old) if !chime_core::price_delta::same_target(old, r) => {
                            if r.target_version.is_none() || r.target_version == old.target_version
                            {
                                r.target_version = Some(Uuid::new_v4().to_string());
                            }
                        }
                        None if r.target_version.is_none() => {
                            r.target_version = Some(Uuid::new_v4().to_string())
                        }
                        _ => {}
                    }
                }
            }
            if !w.hpc.valid() {
                return Err("HPC 默认时长或提前量无效".into());
            }
            // Preserve the initial contents of an older, unjournaled local file
            // without misattributing that snapshot to the first CLI writer.
            if w.journal.len() == 0 {
                if let Some(delta) = Delta::between(&Workspace::default(), before) {
                    w.journal.append(&device, delta)?;
                }
            }
            if audit.source == "import" {
                validate_links(w)?;
            }
            let mut id = None;
            // Persist a keyed no-op receipt as well. A retry after someone
            // else's later change must not turn a no-op into an overwrite.
            if let Some(mut delta) =
                Delta::between(before, w).or_else(|| retry.as_ref().map(|_| Delta::default()))
            {
                audit.capture(before, w);
                let changed = !audit.changes.is_empty();
                if changed || retry.is_some() {
                    delta.audit = Some(audit);
                }
                delta.retry = retry;
                w.journal.append(&device, delta)?;
                if changed {
                    id = Some(w.journal.0[&device].last().unwrap().id.clone());
                }
            }
            Ok((result, id))
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::Profile;
    use chime_core::tasks::Progress;

    #[test]
    fn offline_changes_reach_both_devices_once_after_restart_and_preferences_stay_local() {
        let temp = tempfile::tempdir().unwrap();
        let a = Profile::local(temp.path().join("a"));
        let b = Profile::local(temp.path().join("b"));
        let mut mac = a.open(1).unwrap();
        let mut linux = b.open(1).unwrap();
        let t = mac.save(10, |w, s| Ok(w.tasks.create("论文", s)?)).unwrap();
        mac.save(11, |w, _| {
            w.preferences.show_pet = false;
            Ok(())
        })
        .unwrap();
        mac.configure(SyncConfig::ssh("my-ubuntu", "reading"))
            .unwrap();
        linux.configure(SyncConfig::host("reading")).unwrap();
        let first = mac.data().journal.since(&Heads::new()).unwrap();
        let bytes = serde_json::to_string(&first).unwrap();
        for private in [
            "my-ubuntu",
            "notifications",
            "show_pet",
            "preferences",
            "workspace.json",
        ] {
            assert!(!bytes.contains(private));
        }
        linux.receive(&first).unwrap();
        linux.receive(&first).unwrap();
        assert!(linux.data().preferences.show_pet);
        for (desk, body) in [(&mut mac, "查看式 3"), (&mut linux, "复现实验")] {
            desk.save(20, |w, s| {
                Ok(w.tasks.record(
                    &t,
                    None,
                    Progress {
                        note: body.into(),
                        ..Default::default()
                    },
                    s,
                )?)
            })
            .unwrap();
        }
        drop(mac);
        let mut mac = a.open(30).unwrap();
        let x = mac
            .data()
            .journal
            .since(&linux.data().journal.heads())
            .unwrap();
        let y = linux
            .data()
            .journal
            .since(&mac.data().journal.heads())
            .unwrap();
        assert_eq!(x.len(), 1);
        mac.receive(&y).unwrap();
        linux.receive(&x).unwrap();
        assert_eq!(linux.data().tasks, mac.data().tasks);
        assert_eq!(linux.data().tasks.entries.len(), 2);
        assert_eq!(mac.data().journal, linux.data().journal);
        assert_eq!(
            mac.data()
                .journal
                .since(&linux.data().journal.heads())
                .unwrap()
                .len(),
            0
        );
        assert!(!mac.data().preferences.show_pet);
        assert_eq!(linux.data().tasks, b.open(50).unwrap().data().tasks);
        assert_eq!(
            a.open(50).unwrap().data().sync,
            SyncConfig::ssh("my-ubuntu", "reading")
        );
    }
}

#[cfg(test)]
mod intermittent {
    use super::*;
    use crate::workspace::Profile;
    fn deliver(source: &Desk, dest: &mut Desk) -> Result<usize, String> {
        let changes = source.data().journal.since(&dest.data().journal.heads())?;
        dest.receive(&changes)
    }
    fn pair() -> (tempfile::TempDir, Desk, Desk) {
        let tmp = tempfile::tempdir().unwrap();
        let mut a = Profile::local(tmp.path().join("a")).open(0).unwrap();
        let mut b = Profile::local(tmp.path().join("b")).open(0).unwrap();
        a.configure(SyncConfig::ssh("my-ubuntu", "main")).unwrap();
        b.configure(SyncConfig::host("main")).unwrap();
        (tmp, a, b)
    }
    const TOP: &str = "auto-aa036003-3c87-48dd-b865-73bcf718383e";
    fn level() -> serde_json::Value {
        serde_json::json!({
            "id":TOP,"analysis_source":"research:69106346-d19e-42cf-a20b-36ea6bca02fe",
            "code":"00386","market_symbol":"hk00386","direction":"buy_below",
            "target_price":4.645,"buffer_percent":0,"expires_at_ms":null})
    }
    fn select(d: &mut Desk, at: i64, enabled: bool) {
        let rules = if enabled { vec![level()] } else { vec![] };
        let request = serde_json::from_value(serde_json::json!({
            "action":"price.reconcile","actor":"research-top10","deadline_ms":at+5000,
            "if_version":d.data().journal.version(),"params":{"rules":rules}
        }))
        .unwrap();
        crate::agent::execute(d, request, at).unwrap();
    }
    fn hit(d: &mut Desk, at: i64) {
        d.update_at("market", at, |w| {
            let r = w.alerts.iter_mut().find(|r| r.id == TOP).unwrap();
            let signal = r.next_signal(4.640, at, "sina", at).unwrap();
            r.trigger(signal, at);
            Ok(())
        })
        .unwrap();
    }
    fn acknowledge(d: &mut Desk, actor: &str) {
        let ack = serde_json::from_value(serde_json::json!({
            "action":"price.ack", "actor":actor,
            "params":{"id":TOP,"expected_triggered_at_ms":101}
        }))
        .unwrap();
        crate::agent::execute(d, ack, 103).unwrap();
    }

    #[test]
    fn out_of_rank_signal_can_be_acknowledged_and_survives_reentry_on_both_peers() {
        let (_tmp, mut mac, mut host) = pair();
        select(&mut host, 100, true);
        hit(&mut host, 101);
        select(&mut host, 102, false);
        deliver(&host, &mut mac).unwrap();
        assert!(mac.data().alerts[0].outstanding(103));
        acknowledge(&mut mac, "mac");
        select(&mut host, 103, true);
        deliver(&mac, &mut host).unwrap();
        deliver(&host, &mut mac).unwrap();
        assert_eq!(mac.data().alerts, host.data().alerts);
        let r = &host.data().alerts[0];
        assert_eq!(r.acknowledged_at_ms, Some(103));
        assert_eq!(r.auto_selected, Some(true));
        assert!(r.active_at(104));
        assert!(r.next_signal(4.640, 104, "sina", 104).is_none());
        assert!(r.next_signal(4.640, 104 + DAY, "sina", 104 + DAY).is_some());
    }

    fn pin(d: &mut Desk, at: i64, batch: bool) {
        let mut manual = level();
        manual["id"] = serde_json::json!("mine");
        let (op, params) = if batch {
            ("price.add_many", serde_json::json!({"rules":[manual]}))
        } else {
            ("price.add", manual)
        };
        let req =
            serde_json::from_value(serde_json::json!({"action":op,"actor":"user","params":params}))
                .unwrap();
        crate::agent::execute(d, req, at).unwrap();
    }
    #[test]
    fn pinning_an_automatic_level_preserves_one_pending_event_and_does_not_send_it_again() {
        for batch in [false, true] {
            for drop_first in [false, true] {
                let (_tmp, mut mac, mut host) = pair();
                select(&mut host, 100, true);
                hit(&mut host, 101);
                if drop_first {
                    select(&mut host, 102, false);
                }
                deliver(&host, &mut mac).unwrap();
                pin(&mut mac, 103, batch);
                deliver(&mac, &mut host).unwrap();
                select(&mut host, 104, true);
                deliver(&host, &mut mac).unwrap();
                assert_eq!(mac.data().alerts, host.data().alerts);
                let rules = &mac.data().alerts;
                assert_eq!(rules.len(), 2);
                let automated = &rules[0];
                let mine = &rules[1];
                assert_eq!(automated.auto_selected, Some(false));
                assert!(!automated.active_at(105));
                assert!(!automated.outstanding(105));
                assert_eq!(mine.id, "mine");
                assert_eq!(mine.auto_selected, None);
                assert!(mine.active_at(105));
                assert!(mine.outstanding(105));
                assert_eq!(mine.triggered_at_ms, Some(101));
                assert!(mine.next_signal(4.640, 105, "sina", 105).is_none());
                assert!(mine
                    .next_signal(4.640, 105 + DAY, "sina", 105 + DAY)
                    .is_some());
            }
        }
    }

    #[test]
    fn a_concurrent_ack_of_the_original_alert_also_silences_a_new_manual_pin() {
        let (_tmp, mut mac, mut host) = pair();
        select(&mut host, 100, true);
        hit(&mut host, 101);
        deliver(&host, &mut mac).unwrap();
        pin(&mut mac, 102, true);
        acknowledge(&mut host, "ubuntu");
        deliver(&mac, &mut host).unwrap();
        deliver(&host, &mut mac).unwrap();
        assert_eq!(mac.data().alerts, host.data().alerts);
        assert_eq!(host.data().alerts[1].acknowledged_at_ms, Some(103));
        assert!(!host.data().alerts.iter().any(|r| r.outstanding(104)));
    }

    #[test]
    fn offline_pin_and_late_signal_converge_on_one_delivery() {
        let (_tmp, mut mac, mut host) = pair();
        select(&mut host, 100, true);
        deliver(&host, &mut mac).unwrap();
        pin(&mut mac, 101, false);
        // Force the host's independent crossing to replay after the manual
        // pin, even if its device ID sorts ahead of the Mac.
        host.save(102, |w, stamp| Ok(w.tasks.create("offline", stamp)?))
            .unwrap();
        hit(&mut host, 103);
        deliver(&mac, &mut host).unwrap();
        deliver(&host, &mut mac).unwrap();
        assert_eq!(mac.data().alerts, host.data().alerts);
        let auto = &mac.data().alerts[0];
        let manual = &mac.data().alerts[1];
        assert!(!auto.active_at(104));
        assert!(!auto.outstanding(104));
        assert!(manual.active_at(104));
        assert!(manual.outstanding(104));
        assert!(manual.next_signal(4.630, 104, "sina", 104).is_none());
    }

    #[test]
    fn a_fork_gap_or_a_corrupted_log_is_rejected_before_overwriting_any_local_state() {
        let (tmp, mut a, mut b) = pair();
        let id = a.save(1, |w, s| Ok(w.tasks.create("one", s)?)).unwrap();
        a.complete(&id, true, 5).unwrap();
        let events = a.data().journal.since(&Default::default()).unwrap();
        assert_eq!(events.len(), 2);
        assert!(b.receive(&events[1..]).is_err());
        assert!(b.data().tasks.todos.is_empty());
        b.receive(&events[..1]).unwrap();
        let before = std::fs::read(b.path()).unwrap();
        for mode in 0..4 {
            let mut bad = events.clone();
            match mode {
                0 => bad[0].id = Uuid::new_v4().to_string(),
                1 => bad[1].prev = None,
                2 => bad[1].clock = 1,
                _ => bad[1].seq = 0,
            }
            assert!(b.receive(&bad).is_err());
            assert_eq!(std::fs::read(b.path()).unwrap(), before);
        }
        assert_eq!(b.receive(&events).unwrap(), 1);
        assert_eq!(b.data().journal, a.data().journal);
        let mut damaged: serde_json::Value =
            serde_json::from_slice(&std::fs::read(b.path()).unwrap()).unwrap();
        damaged["data"]["journal"][a.device_id()][1]["prev"] = serde_json::Value::Null;
        let raw = serde_json::to_vec(&damaged).unwrap();
        std::fs::write(b.path(), &raw).unwrap();
        assert!(Profile::local(tmp.path().join("b")).open(10).is_err());
        assert_eq!(std::fs::read(b.path()).unwrap(), raw);
    }

    #[test]
    fn completion_cancels_a_concurrent_alarm_even_after_reopening_and_replaying_the_log() {
        let (_tmp, mut a, mut b) = pair();
        let id = a.save(50, |w, s| Ok(w.tasks.create("报告", s)?)).unwrap();
        deliver(&a, &mut b).unwrap();
        a.complete(&id, true, 55).unwrap();
        let rid = b.add_once("迟到的提醒", Some(&id), 120, 51).unwrap();
        deliver(&b, &mut a).unwrap();
        assert!(a.data().reminders.upcoming().is_empty());
        a.complete(&id, false, 65).unwrap();
        deliver(&a, &mut b).unwrap();
        assert!(!b.data().tasks.get(&id).unwrap().is_completed);
        assert!(b.data().reminders.upcoming().is_empty());
        assert_eq!(a.data().reminders, b.data().reminders);
        for d in [&mut a, &mut b] {
            let req = crate::agent::Request {
                action: "audit.list".into(),
                params: serde_json::json!({"record_id":rid}),
                ..Default::default()
            };
            let history = crate::agent::execute(d, req, 77).unwrap();
            assert!(history["result"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v["automatic"][0]["id"] == rid
                    && v["automatic"][0]["after"]["status"] == "cancelled"));
        }
    }
}
