//! The local file is authoritative. Each submitted action is one atomic replacement.
use crate::{
    calendar::stamp,
    replica::{HpcPreset, Journal, SyncConfig},
};
use chime_core::{
    local::LocalStore,
    merge_envelopes,
    reminders::{Occurrence, ReminderBook, ReminderError},
    tasks::{Activity, TaskBook, TaskStamp},
    LocalFileSyncTransport, StockAlertRecord, SyncEnvelope, SyncTransport, TodoRecord,
};
use serde::{Deserialize, Serialize};
use std::{
    env,
    path::{Path, PathBuf},
};

pub fn env_path(key: &str) -> Option<PathBuf> {
    env::var_os(key)
        .filter(|s| !s.to_string_lossy().trim().is_empty())
        .map(PathBuf::from)
}
pub fn home() -> Option<PathBuf> {
    env_path("HOME").or_else(|| env_path("USERPROFILE"))
}

/// Limit access at creation, even with a shared-group umask. Leave the
/// permissions of existing, possibly user-managed directories untouched.
pub(crate) fn create_profile_dir(path: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.recursive(true).create(path)
}

fn data_home() -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        home().map(|p| p.join("Library/Application Support"))
    } else if cfg!(windows) {
        env_path("APPDATA")
    } else {
        env_path("XDG_DATA_HOME").or_else(|| home().map(|p| p.join(".local/share")))
    }
}

pub struct Profile {
    pub dir: PathBuf,
    pub exchange: Option<PathBuf>,
    initial_device: Option<String>,
    temporary: Option<tempfile::TempDir>,
}

impl Profile {
    pub fn load() -> Result<Self, String> {
        let mut args = env::args_os().skip(1);
        let mut dir = env_path("CHIME_DATA_DIR");
        while let Some(arg) = args.next() {
            if arg == "--demo" {
                return Self::demo();
            }
            if arg == "--data-dir" {
                dir = Some(
                    args.next()
                        .filter(|d| !d.is_empty())
                        .ok_or("--data-dir 需要目录路径")?
                        .into(),
                );
            }
        }
        let mut profile = Self::local(
            dir.or_else(|| data_home().map(|p| p.join("chime")))
                .ok_or("找不到本机存储目录，请设置 CHIME_DATA_DIR")?,
        );
        profile.exchange = env_path("CHIME_SYNC_PATH");
        profile.initial_device = env::var("CHIME_DEVICE_ID").ok();
        Ok(profile)
    }

    pub fn demo() -> Result<Self, String> {
        let temporary = tempfile::Builder::new()
            .prefix("chime-demo-")
            .tempdir()
            .map_err(|e| e.to_string())?;
        let mut profile = Self::local(temporary.path().to_owned());
        profile.temporary = Some(temporary);
        Ok(profile)
    }

    pub fn is_demo(&self) -> bool {
        self.temporary.is_some()
    }

    pub fn local(dir: PathBuf) -> Self {
        Self {
            dir,
            exchange: None,
            initial_device: None,
            temporary: None,
        }
    }

    pub fn open(&self, now: i64) -> Result<Desk, String> {
        create_profile_dir(&self.dir).map_err(|e| format!("无法创建本机工作区。{e}"))?;
        let file = self.dir.join("workspace.json");
        let store = LocalStore::open(&file, self.initial_device.as_deref())
            .map_err(|e| format!("无法读取或创建本机记录。{}\n{e}", file.display()))?;
        let mut desk = Desk {
            store,
            quotes: Default::default(),
        };
        desk.data().sync.validate()?;
        if desk.data().journal.len() > 0 {
            desk.data().journal.replay()?;
        }
        if self.is_demo() && desk.data().tasks.todos.is_empty() {
            desk.seed_demo(now)?;
        }
        Ok(desk)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Workspace {
    pub tasks: TaskBook,
    pub reminders: ReminderBook,
    pub alerts: Vec<StockAlertRecord>,
    #[serde(default)]
    pub daily: crate::briefing::Daily,
    pub preferences: Preferences,
    #[serde(default)]
    pub hpc: HpcPreset,
    #[serde(default)]
    pub sync: SyncConfig,
    #[serde(default)]
    pub journal: Journal,
    // Rebuilt on each merge. Never edit the original writer's audit metadata
    // to make them appear responsible for an offline conflict resolution.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub automatic: std::collections::BTreeMap<String, Vec<crate::replica::audit::Change>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Preferences {
    pub show_pet: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pet_pack: Option<String>,
    #[serde(default)]
    pub pet_paused: bool,
    pub notifications: bool,
    #[serde(default)]
    pub quick_shortcut: bool,
    #[serde(default)]
    pub market_paused: bool,
    #[serde(default)]
    pub brief: crate::briefing::Settings,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused: Option<SyncConfig>,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            show_pet: true,
            pet_pack: None,
            pet_paused: false,
            notifications: false,
            quick_shortcut: false,
            market_paused: false,
            brief: crate::briefing::Settings::default(),
            paused: None,
        }
    }
}

impl Workspace {
    /// Continue the last active project with a progress note or step.
    pub fn continue_task(&self) -> Option<&TodoRecord> {
        self.tasks
            .entries
            .iter()
            .rev()
            .filter(|e| !matches!(e.kind, Activity::TodoCompleted(true)))
            .find_map(|e| self.tasks.get(&e.todo_id).filter(|t| !t.is_completed))
    }
}

pub struct Desk {
    pub(crate) store: LocalStore<Workspace>,
    // Last observations belong to this process only. CLI clients can read the
    // same prices as the panel without creating journal entries for every tick.
    pub quotes: std::collections::BTreeMap<String, crate::quotes::Quote>,
}
impl Desk {
    pub fn data(&self) -> &Workspace {
        self.store.data()
    }

    pub fn path(&self) -> &Path {
        self.store.path()
    }

    pub fn device_id(&self) -> &str {
        self.store.device_id()
    }

    pub fn save<R>(
        &mut self,
        now: i64,
        f: impl FnOnce(&mut Workspace, &TaskStamp) -> Result<R, String>,
    ) -> Result<R, String> {
        let at = stamp(now, self.device_id());
        self.update_at("desktop", now, |w| f(w, &at))
    }

    pub fn complete(&mut self, id: &str, done: bool, now: i64) -> Result<(), String> {
        self.save(now, |w, at| {
            w.tasks.set_completed(id, done, at)?;
            if done {
                w.reminders.cancel_todo(id, now);
            }
            Ok(())
        })
    }

    pub fn delete(&mut self, id: &str, now: i64) -> Result<(), String> {
        self.save(now, |w, at| {
            w.tasks.delete(id, at)?;
            w.reminders.cancel_todo(id, now);
            Ok(())
        })
    }

    pub fn add_once(
        &mut self,
        title: &str,
        task: Option<&str>,
        due: i64,
        now: i64,
    ) -> Result<String, String> {
        self.save(now, |w, _| {
            if task.is_some_and(|id| w.tasks.get(id).is_none_or(|t| t.is_completed)) {
                return Err("请选择未完成的待办".into());
            }
            w.reminders
                .add_once(title, task, due, now)
                .map_err(|e| e.to_string())
        })
    }

    pub fn plan<R>(
        &mut self,
        f: impl FnOnce(&mut ReminderBook) -> Result<R, ReminderError>,
    ) -> Result<R, String> {
        self.update(|w| f(&mut w.reminders).map_err(|e| e.to_string()))
    }

    pub fn poll(&mut self, now: i64) -> Result<Vec<Occurrence>, String> {
        if self.data().reminders.next_wake_ms().is_none_or(|t| t > now) {
            return Ok(Vec::new());
        }
        self.update_at("timer", now, |w| Ok(w.reminders.poll(now)))
    }

    pub fn import_rules(&mut self, path: &Path) -> Result<(), String> {
        let source = LocalFileSyncTransport::new(path)
            .pull()
            .map_err(|_| "无法读取 v1 价位文件")?
            .ok_or("没有找到价位文件")?;
        self.update_at("import", crate::calendar::now_ms(), |w| {
            w.alerts = chime_core::price_delta::merge_import(&w.alerts, &source.stock_alerts)?;
            Ok(())
        })
    }

    /// Only the legacy todo and stock fields participate in explicit v1 exchange.
    pub fn exchange(&mut self, path: &Path, now: i64) -> Result<(), String> {
        if path == self.path()
            || path
                .canonicalize()
                .is_ok_and(|p| self.path().canonicalize().is_ok_and(|local| local == p))
        {
            return Err("共享文件和本机记录必须使用不同路径".into());
        }
        let transport = LocalFileSyncTransport::new(path);
        let remote = transport
            .pull()
            .map_err(|e| format!("共享文件读取失败，已暂停交换。{e}"))?;
        let mut local = SyncEnvelope::new(self.device_id(), now);
        local.todos = self.data().tasks.todos.clone();
        local.stock_alerts = self.data().alerts.clone();
        let snapshot = if let Some(remote) = remote {
            let (mut merged, _) = merge_envelopes(&local, &remote, self.device_id(), now);
            merged.stock_alerts =
                chime_core::price_delta::merge_import(&local.stock_alerts, &remote.stock_alerts)?;
            self.update_at("import", now, |w| {
                w.tasks.todos.clone_from(&merged.todos);
                w.alerts.clone_from(&merged.stock_alerts);
                for t in w.tasks.todos.iter().filter(|t| t.deleted || t.is_completed) {
                    w.reminders.cancel_todo(&t.id, now);
                }
                Ok(())
            })?;
            merged
        } else {
            local
        };
        transport
            .push(&snapshot)
            .map_err(|e| format!("本机记录已保存，共享文件写入失败。{e}"))
    }

    fn seed_demo(&mut self, now: i64) -> Result<(), String> {
        use crate::calendar::{DAY, HOUR};
        use chime_core::{tasks::Progress, AlertDirection, AlertRepeatPolicy};
        self.save(now - DAY, |w, at| {
            w.tasks.create("整理本周实验结果", at)?;
            let id = w.tasks.create("读论文 · 注意力机制", at)?;
            w.tasks.edit(
                &id,
                "读论文 · 注意力机制",
                "对照附录，梳理公式里的假设。",
                Some(now + 3 * DAY),
                at,
            )?;
            let step = w.tasks.add_step(&id, "读完方法部分", at)?;
            w.tasks.add_step(&id, "核对推导和实验", at)?;
            w.tasks.set_step_done(&id, &step, true, at)?;
            w.tasks.record(
                &id,
                Some(&step),
                Progress {
                    position: "第 12 页".into(),
                    question: "式 4 的边界条件是什么？".into(),
                    next_action: "先看附录 B，再核对推导".into(),
                    ..Default::default()
                },
                at,
            )?;
            w.reminders
                .queue_hpc("HPC · 训练队列", now + HOUR, now)
                .map_err(|e| e.to_string())?;
            w.alerts.push(StockAlertRecord {
                id: "demo-only".into(),
                code: "159915".into(),
                market_symbol: "sz159915".into(),
                name: "示例 ETF".into(),
                direction: AlertDirection::BuyBelow,
                target_price: 2.15,
                buffer_percent: 1.0,
                planned_qty: String::new(),
                thesis: "虚构报价".into(),
                tags: vec![],
                analysis_source: "demo".into(),
                expires_at_ms: None,
                target_version: None,
                notify_on_target: false,
                signal: None,
                repeat_policy: AlertRepeatPolicy::DailyOnce,
                is_enabled: true,
                auto_selected: None,
                triggered_at_ms: Some(now),
                acknowledged_at_ms: None,
                last_price: Some(2.148),
                last_quote_at_ms: Some(now),
                updated_at_ms: now,
                updated_by: at.device_id.clone(),
                deleted: false,
            });
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    #[test]
    fn new_profiles_are_private_even_when_the_default_umask_allows_group_writes() {
        use std::os::unix::fs::MetadataExt;
        let tmp = tempfile::tempdir().unwrap();
        let gui = tmp.path().join("gui");
        let cli = tmp.path().join("cli");
        let existing = tmp.path().metadata().unwrap().mode();
        Profile::local(gui.clone()).open(0).unwrap();
        let _lock = crate::agent::ipc::claim(&cli).unwrap().unwrap();
        for dir in [gui, cli] {
            assert_eq!(dir.metadata().unwrap().mode() & 0o777, 0o700);
        }
        assert_eq!(tmp.path().metadata().unwrap().mode(), existing);
    }
    #[test]
    fn a_failed_delivery_commit_is_retried_exactly_once_after_the_disk_recovers() {
        let tmp = tempfile::tempdir().unwrap();
        let profile = Profile::local(tmp.path().to_owned());
        let mut desk = profile.open(NOW).unwrap();
        desk.add_once("回来看一下", None, NOW + 1, NOW).unwrap();
        let backup = tmp.path().join("temporary.json");
        std::fs::rename(desk.path(), &backup).unwrap();
        std::fs::create_dir(desk.path()).unwrap();
        assert!(desk.poll(NOW + 2).is_err());
        assert_eq!(desk.data().reminders.next_wake_ms(), Some(NOW + 1));
        assert!(desk.data().reminders.unacknowledged().is_empty());
        std::fs::remove_dir(desk.path()).unwrap();
        std::fs::rename(&backup, desk.path()).unwrap();
        assert_eq!(desk.poll(NOW + 3).unwrap().len(), 1);
        assert!(profile
            .open(NOW + 4)
            .unwrap()
            .poll(NOW + 4)
            .unwrap()
            .is_empty());
    }
    #[test]
    fn demo_always_uses_its_own_disposable_profile() {
        let demo = Profile::demo().unwrap();
        let dir = demo.dir.clone();
        assert!(demo.exchange.is_none());
        assert!(demo.is_demo());
        let data = demo.open(NOW).unwrap();
        assert!(data.data().continue_task().is_some());
        assert!(!data.data().preferences.notifications);
        assert_eq!(data.data().alerts.len(), 1);
        drop(data);
        drop(demo);
        assert!(!dir.exists());
    }

    #[test]
    fn malformed_or_newer_exchange_files_cannot_replace_local_or_shared_content() {
        let tmp = tempfile::tempdir().unwrap();
        let profile = Profile::local(tmp.path().to_owned());
        let mut desk = profile.open(NOW).unwrap();
        desk.save(NOW, |w, at| Ok(w.tasks.create("个人记录", at)?))
            .unwrap();
        let before = std::fs::read(desk.path()).unwrap();
        let other = tmp.path().join("shared.json");
        for raw in [
            "{",
            r#"{"schema_version":2,"device_id":"test","exported_at_ms":123}"#,
        ] {
            std::fs::write(&other, raw).unwrap();
            assert!(desk.exchange(&other, NOW + 1).is_err());
            assert_eq!(std::fs::read_to_string(&other).unwrap(), raw);
            assert_eq!(std::fs::read(desk.path()).unwrap(), before);
        }
        assert!(desk
            .exchange(&tmp.path().join("workspace.json"), NOW + 2)
            .is_err());
        assert_eq!(std::fs::read(desk.path()).unwrap(), before);
    }

    #[test]
    fn an_invalid_legacy_task_cannot_poison_the_private_journal() {
        let dir = tempfile::tempdir().unwrap();
        let p = Profile::local(dir.path().into());
        let mut d = p.open(NOW).unwrap();
        d.save(NOW, |w, at| Ok(w.tasks.create("保存", at)?))
            .unwrap();
        let mut from = SyncEnvelope::new("external", NOW);
        let mut task = d.data().tasks.todos[0].clone();
        task.id = "bad".into();
        task.title = "  ".into();
        from.todos.push(task);
        let file = dir.path().join("legacy.json");
        chime_core::local::write_json(&file, &from).unwrap();
        let bytes = std::fs::read(d.path()).unwrap();
        assert!(d.exchange(&file, NOW + 1).is_err());
        assert_eq!(std::fs::read(d.path()).unwrap(), bytes);
        assert_eq!(p.open(NOW + 2).unwrap().data().tasks.todos.len(), 1);
    }
    #[test]
    fn explicitly_exporting_v1_does_not_share_the_private_journal_or_alarm_log() {
        let tmp = tempfile::tempdir().unwrap();
        let profile = Profile::local(tmp.path().to_owned());
        let mut desk = profile.open(NOW).unwrap();
        let id = desk
            .save(NOW, |w, at| {
                let id = w.tasks.create("可交换的任务", at)?;
                w.tasks.record(
                    &id,
                    None,
                    Progress {
                        note: "个人笔记".into(),
                        ..Default::default()
                    },
                    at,
                )?;
                Ok(id)
            })
            .unwrap();
        desk.add_once("未到时间", Some(&id), NOW + 500, NOW)
            .unwrap();
        let file = tmp.path().join("shared.json");
        desk.exchange(&file, NOW + 1).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("可交换的任务"));
        assert!(!text.contains("个人笔记"));
        assert!(!text.contains("未到时间"));
        let another = Profile::local(tmp.path().join("other"));
        let mut b = another.open(NOW + 10).unwrap();
        b.exchange(&file, NOW + 11).unwrap();
        b.complete(&id, true, NOW + 12).unwrap();
        b.exchange(&file, NOW + 13).unwrap();
        desk.exchange(&file, NOW + 14).unwrap();
        assert_eq!(desk.data().tasks.resume(&id).note, Some("个人笔记"));
        assert!(desk.data().reminders.upcoming().is_empty());
    }
    #[test]
    fn finishing_or_deleting_a_todo_clears_its_alarms_in_the_same_write() {
        let tmp = tempfile::tempdir().unwrap();
        let profile = Profile::local(tmp.path().to_owned());
        let mut desk = profile.open(NOW).unwrap();
        let (a, b) = desk
            .save(NOW, |w, at| {
                let a = w.tasks.create("第一篇", at)?;
                let b = w.tasks.create("第二篇", at)?;
                Ok((a, b))
            })
            .unwrap();
        for task in [Some(a.as_str()), Some(b.as_str()), None] {
            desk.add_once("查看", task, NOW + 1, NOW).unwrap();
        }
        assert_eq!(desk.poll(NOW + 2).unwrap().len(), 3);
        let mut desk = profile.open(NOW + 3).unwrap();
        assert!(desk.poll(NOW + 3).unwrap().is_empty());
        assert_eq!(desk.data().reminders.unacknowledged().len(), 3);
        desk.complete(&a, true, NOW + 3).unwrap();
        desk.delete(&b, NOW + 4).unwrap();
        assert!(desk.add_once("查看", Some(&a), NOW + 100, NOW + 5).is_err());
        let desk = profile.open(NOW + 5).unwrap();
        let left = desk.data().reminders.unacknowledged();
        assert_eq!(left.len(), 1);
        assert!(desk
            .data()
            .reminders
            .get(&left[0].reminder_id)
            .unwrap()
            .todo_id
            .is_none());
    }

    #[test]
    fn expiry_is_saved_even_if_there_is_no_notification_to_send() {
        use chime_core::reminders::ReminderStatus;
        let tmp = tempfile::tempdir().unwrap();
        let profile = Profile::local(tmp.path().to_owned());
        let mut desk = profile.open(NOW).unwrap();
        let id = desk
            .plan(|r| r.allocate_hpc(None, "GPU", NOW, NOW + 50, &[30, 10], NOW))
            .unwrap();
        assert!(desk.poll(NOW + 55).unwrap().is_empty());
        let reopened = profile.open(NOW + 60).unwrap();
        assert_eq!(
            reopened.data().reminders.get(&id).unwrap().status,
            ReminderStatus::Expired
        );
        assert_eq!(reopened.data().reminders.next_wake_ms(), None);
    }
    use super::*;
    use crate::calendar::DAY;
    use chime_core::tasks::Progress;

    const NOW: i64 = 1_800_000_000_000;

    #[test]
    fn two_days_of_reading_survive_restart_without_a_shared_file() {
        let tmp = tempfile::tempdir().unwrap();
        let profile = Profile::local(tmp.path().to_owned());
        let mut desk = profile.open(NOW).unwrap();
        assert!(desk.data().tasks.todos.is_empty());
        let (id, question) = desk
            .save(NOW, |w, at| {
                let id = w.tasks.create("读论文", at)?;
                let step = w.tasks.add_step(&id, "方法", at)?;
                w.tasks.set_step_done(&id, &step, true, at)?;
                let question = w.tasks.record(
                    &id,
                    Some(&step),
                    Progress {
                        position: "第 12 页".into(),
                        question: "公式 4？".into(),
                        next_action: "查附录 B".into(),
                        ..Default::default()
                    },
                    at,
                )?;
                Ok((id, question))
            })
            .unwrap();
        let device = desk.device_id().to_owned();
        drop(desk);
        let mut day2 = profile.open(NOW + DAY).unwrap();
        assert_eq!(day2.device_id(), device);
        let w = day2.data();
        assert_eq!(w.continue_task().unwrap().id, id);
        assert_eq!(w.tasks.resume(&id).position, Some("第 12 页"));
        assert_eq!(w.tasks.open_questions(&id)[0].id, question);
        day2.save(NOW + DAY, |w, at| {
            w.tasks.answer(&id, &question, "见引理 2", at)?;
            Ok(())
        })
        .unwrap();
        let saved = profile.open(NOW + DAY).unwrap();
        let book = &saved.data().tasks;
        assert_eq!(book.for_day(&stamp(NOW, &device).day).count(), 2);
        assert_eq!(book.for_day(&stamp(NOW + DAY, &device).day).count(), 1);
        assert!(book.open_questions(&id).is_empty());
        assert!(!tmp.path().join("sync_state.json").exists());
    }
}
