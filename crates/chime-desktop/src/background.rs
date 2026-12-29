//! No file transfers on the UI thread. The worker only gets the shared journal.
//! Every inbound batch still commits through the desktop's single writer.
use crate::{
    bridge::{Report, Session},
    calendar::now_ms,
    replica::{Batch, Journal, SyncConfig},
    workspace::Desk,
};
use chime_core::reminders::{ReminderKind, ReminderStatus};
use cpui::Waker;
use std::{
    sync::{
        atomic::{AtomicBool, AtomicI64, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
        Arc,
    },
    thread,
    time::Duration,
};

const IDLE: u64 = 4;
const GRACE: i64 = 8_000;

type Outcome = Result<(Batch, Report), String>;
enum Command {
    Refresh,
    Update(Journal),
}
struct Worker {
    commands: Sender<Command>,
    results: Receiver<Outcome>,
    last_check: Arc<AtomicI64>,
    queued: usize,
    cancelled: Arc<AtomicBool>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}
impl Worker {
    fn start(mut session: Session, log: Journal, wake: Waker) -> Result<Self, String> {
        let (commands, rx) = mpsc::channel();
        let (tx, results) = mpsc::sync_channel(1);
        let last_check = Arc::new(AtomicI64::new(0));
        let checked = last_check.clone();
        let queued = log.len();
        let cancelled = session.cancelled.clone();
        thread::Builder::new()
            .name("chime-sync".into())
            .spawn(move || {
                let mut log = log;
                let mut failures = 0_u32;
                let mut last = None;
                let mut force = true;
                loop {
                    if session.cancelled.load(Ordering::Acquire) {
                        break;
                    }
                    let r = session.run(&log);
                    let summary = match &r {
                        Ok((batch, report)) => {
                            checked.store(now_ms(), Ordering::Relaxed);
                            failures = 0;
                            force |= !batch.is_empty() || report.sent > 0;
                            Ok((report.peer.clone(), report.online, report.confirmed))
                        }
                        Err(e) => {
                            failures = (failures + 1).min(5);
                            Err(e.clone())
                        }
                    };
                    if force || last.as_ref() != Some(&summary) {
                        if tx.send(r).is_err() {
                            break;
                        }
                        wake.wake();
                        last = Some(summary);
                    }
                    force = false;
                    let delay = if failures == 0 {
                        IDLE
                    } else {
                        (IDLE << (failures - 1)).min(60)
                    };
                    match rx.recv_timeout(Duration::from_secs(delay)) {
                        Ok(c) => {
                            force = true;
                            // A burst of edits needs one transfer of the latest journal.
                            for cmd in std::iter::once(c).chain(rx.try_iter()) {
                                if let Command::Update(next) = cmd {
                                    log = next;
                                }
                            }
                        }
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                }
            })
            .map_err(|_| "无法启动同步线程，请重新打开 Chime")?;
        Ok(Self {
            commands,
            results,
            last_check,
            queued,
            cancelled,
        })
    }
}

#[derive(Default)]
pub struct Background {
    mode: SyncConfig,
    worker: Option<Worker>,
    pub report: Option<Report>,
    pub error: Option<String>,
    pub checking: bool,
    first_check_until: i64,
    waiting_for: Option<(String, i64)>,
}

impl Background {
    /// Owner-local progress, without host aliases, peer IDs or raw error text.
    #[cfg(unix)]
    pub(crate) fn status(&self, desk: &Desk, now: i64) -> serde_json::Value {
        let checked = self.checked_at();
        let report = self.report.as_ref();
        let state = if desk.data().sync == SyncConfig::Off {
            if desk.data().preferences.paused.is_some() {
                "paused"
            } else {
                "off"
            }
        } else if self.error.is_some() {
            "error"
        } else if checked.is_none() || report.is_none() {
            "connecting"
        } else if checked.is_some_and(|t| !(0..=15_000).contains(&now.saturating_sub(t))) {
            "stale"
        } else {
            "active"
        };
        let current = state == "active";
        let pending = self.checking
            || self
                .worker
                .as_ref()
                .is_some_and(|w| w.queued != desk.data().journal.len());
        serde_json::json!({
            "state":state, "checked_at_ms":checked, "checking":pending,
            "online":current && report.is_some_and(|r| r.online),
            "confirmed":current && !pending && report.is_some_and(|r| r.confirmed),
        })
    }

    pub fn market_role(&self, desk: &Desk, now: i64) -> crate::market::Role {
        use crate::market::Role;
        if desk.data().sync == SyncConfig::Off || self.error.is_some() {
            return Role::Local;
        }
        if now < self.first_check_until || self.report.is_none() {
            return Role::Connecting;
        }
        if (desk.data().sync.is_backup() && !self.report.as_ref().is_some_and(|r| r.online))
            || self
                .checked_at()
                .is_some_and(|t| now.saturating_sub(t) > 15_000)
        {
            // An offline report may predate the other desktop waking. Request
            // a fresh exchange and allow a short grace before acting alone.
            return Role::Connecting;
        }
        if desk.data().sync.is_backup() {
            Role::Backup
        } else {
            Role::Primary
        }
    }
    pub fn checked_at(&self) -> Option<i64> {
        self.worker
            .as_ref()
            .map(|w| w.last_check.load(Ordering::Relaxed))
            .filter(|t| *t > 0)
    }

    pub fn refresh(&mut self) {
        if let Some(worker) = &self.worker {
            self.checking = worker.commands.send(Command::Refresh).is_ok();
        }
    }
    pub fn update(&mut self, desk: &mut Desk, waker: Waker, now: i64) {
        if self.mode != desk.data().sync {
            *self = Self {
                mode: desk.data().sync.clone(),
                ..Default::default()
            };
            if self.mode != SyncConfig::Off {
                self.first_check_until = now + 2500;
                match Session::new(self.mode.clone(), desk.device_id())
                    .and_then(|session| Worker::start(session, desk.data().journal.clone(), waker))
                {
                    Ok(worker) => {
                        self.worker = Some(worker);
                        self.checking = true;
                    }
                    Err(e) => self.error = Some(e),
                }
            }
        }
        let Some(worker) = &self.worker else {
            return;
        };
        while let Ok(outcome) = worker.results.try_recv() {
            self.checking = false;
            self.first_check_until = 0;
            match outcome.and_then(|(batch, mut r)| {
                r.received = desk.receive(&batch)?;
                Ok(r)
            }) {
                Ok(report) => {
                    self.error = None;
                    self.report = Some(report);
                }
                Err(e) => self.error = Some(e),
            }
        }
    }
    pub fn publish(&mut self, desk: &Desk) {
        let Some(worker) = &mut self.worker else {
            return;
        };
        let log = &desk.data().journal;
        if worker.queued != log.len() {
            if worker.commands.send(Command::Update(log.clone())).is_ok() {
                self.checking = true;
                worker.queued = log.len();
            } else {
                self.error = Some("同步线程已退出，请重新打开 Chime".into());
            }
        }
    }
    /// The SSH client alerts promptly. Ubuntu waits for its fired receipt only
    /// while the session is live. This is a bounded wait even after a crash.
    pub fn deadline(&mut self, desk: &Desk, now: i64) -> Option<i64> {
        let book = &desk.data().reminders;
        let next = book.next_wake_ms();
        let Some(due) = next.filter(|t| *t <= now) else {
            self.waiting_for = None;
            return next;
        };
        let backup = desk.data().sync.is_backup()
            && self.error.is_none()
            && self.report.as_ref().is_some_and(|r| r.online);
        let mut at = due;
        if backup {
            // Start the bounded grace on observation, not at the scheduled
            // wall time. Both machines may resume after the same long sleep.
            let Some(pending) = book.occurrences.iter().find(|o| {
                o.status == chime_core::reminders::OccurrenceStatus::Pending && o.due_ms == due
            }) else {
                self.waiting_for = None;
                return Some(due);
            };
            if self
                .waiting_for
                .as_ref()
                .is_none_or(|(id, _)| id != &pending.id)
            {
                self.waiting_for = Some((pending.id.clone(), now.saturating_add(GRACE)));
            }
            at = self.waiting_for.as_ref().unwrap().1;
        } else {
            self.waiting_for = None;
        }
        if self.error.is_none() && self.first_check_until > now {
            at = at.max(self.first_check_until);
        }
        if at > now {
            for r in &book.reminders {
                if let (ReminderStatus::Active, ReminderKind::HpcAllocation { expires_at_ms, .. }) =
                    (r.status, &r.kind)
                {
                    if *expires_at_ms <= now || *expires_at_ms <= at.saturating_add(1000) {
                        return Some(due);
                    }
                }
            }
        }
        Some(at)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::Profile;
    #[test]
    fn online_backup_waits_briefly_and_resumes_if_the_primary_disappears() {
        let tmp = tempfile::tempdir().unwrap();
        let mut desk = Profile::local(tmp.path().into()).open(0).unwrap();
        desk.configure(SyncConfig::host("test")).unwrap();
        desk.add_once("喝水", None, 5000, 0).unwrap();
        let mut bg = Background::default();
        assert_eq!(bg.deadline(&desk, 5000), Some(5000));
        bg.report = Some(Report {
            online: true,
            ..Default::default()
        });
        let backup = bg.deadline(&desk, 5000).unwrap();
        assert!(backup > 5000 && backup <= 15_000);
        assert_eq!(bg.deadline(&desk, backup), Some(backup));
        bg.error = Some("断网".into());
        assert!(bg.deadline(&desk, 5800).unwrap() <= 5800);
        bg.error = None;
        desk.configure(SyncConfig::ssh("my-ubuntu", "test"))
            .unwrap();
        assert_eq!(bg.deadline(&desk, 5000), Some(5000));
    }
    #[test]
    fn waking_late_gives_the_primary_time_to_report_a_delivery() {
        let tmp = tempfile::tempdir().unwrap();
        let mut backup = Profile::local(tmp.path().join("linux")).open(0).unwrap();
        let mut primary = Profile::local(tmp.path().join("mac")).open(0).unwrap();
        backup.configure(SyncConfig::host("pair")).unwrap();
        primary
            .configure(SyncConfig::ssh("my-ubuntu", "pair"))
            .unwrap();
        primary.add_once("queue", None, 5000, 0).unwrap();
        backup
            .receive(&primary.data().journal.since(&Default::default()).unwrap())
            .unwrap();
        let mut bg = Background {
            report: Some(Report {
                online: true,
                ..Default::default()
            }),
            ..Default::default()
        };
        let due = bg.deadline(&backup, 65_000).unwrap();
        assert!((66_000..=73_000).contains(&due));
        assert_eq!(bg.deadline(&backup, 66_000), Some(due));
        assert_eq!(primary.poll(66_000).unwrap().len(), 1);
        backup
            .receive(
                &primary
                    .data()
                    .journal
                    .since(&backup.data().journal.heads())
                    .unwrap(),
            )
            .unwrap();
        assert_eq!(bg.deadline(&backup, 66_100), None);
        assert!(backup.poll(73_000).unwrap().is_empty());
    }
}
