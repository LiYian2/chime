mod auth;
mod wire;

use auth::Access;
use chime_core::VerreStatusSummary;
use cpui::Waker;
use std::{
    path::Path,
    sync::{
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
        Arc,
    },
    thread,
    time::Duration,
};
use wire::{Event, Fault};

// tungstenite's trace output contains raw WebSocket frames.
const _: () = assert!(!matches!(
    log::STATIC_MAX_LEVEL,
    log::LevelFilter::Debug | log::LevelFilter::Trace
));

pub(crate) const SYSTEM_ID: &str = "chime-verre";

enum Update {
    Event(Result<Event, Fault>),
    #[cfg(unix)]
    Remember(auth::Session),
}

struct Worker {
    port: u16,
    link: Arc<wire::Link>,
    stop: Sender<()>,
    updates: Receiver<Update>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        self.link.stop();
    }
}

impl Worker {
    fn start(mut access: Access, remember: bool, wake: Waker) -> std::io::Result<Self> {
        let port = access.port();
        let link = Arc::new(wire::Link::default());
        let socket = link.clone();
        let (stop, cancel) = mpsc::channel();
        let (tx, updates) = mpsc::sync_channel(8);
        thread::Builder::new()
            .name("chime-verre".into())
            .spawn(move || {
                let mut delay = 2;
                #[cfg(unix)]
                let mut save = remember;
                #[cfg(not(unix))]
                let _ = remember;
                loop {
                    let mut previous = None;
                    let connection = wire::listen(&mut access, &socket, |event, _session| {
                        match &event {
                            Event::State(summary) => {
                                delay = 2;
                                if previous.as_ref() == Some(summary) {
                                    return;
                                }
                                previous = Some(summary.clone());
                                #[cfg(unix)]
                                if std::mem::take(&mut save) {
                                    let _ = tx.send(Update::Remember(_session.clone()));
                                }
                            }
                            Event::Resync => previous = None,
                            Event::Completed => (),
                        }
                        if tx.send(Update::Event(Ok(event))).is_ok() {
                            wake.wake();
                        }
                    });
                    let fault = connection.err().unwrap_or(Fault::Offline);
                    if tx.send(Update::Event(Err(fault))).is_err() {
                        break;
                    }
                    wake.wake();
                    if fault != Fault::Offline
                        || cancel.recv_timeout(Duration::from_secs(delay))
                            != Err(RecvTimeoutError::Timeout)
                    {
                        break;
                    }
                    delay = (delay * 2).min(60);
                }
            })?;
        Ok(Self {
            port,
            link,
            stop,
            updates,
        })
    }
}

#[derive(Default)]
enum Status {
    #[default]
    Off,
    Connecting,
    Online(VerreStatusSummary),
    Lost(Fault),
}

#[derive(Default)]
pub(crate) struct Monitor {
    state: Status,
    worker: Option<Worker>,
    pub warning: Option<&'static str>,
    pub completed: usize,
    notified: bool,
}

impl crate::Chime {
    pub(crate) fn update_verre(&mut self) {
        let changed = self.verre.poll(&self.profile.dir);
        let Some(platform) = &self.platform else {
            return;
        };
        let allowed = self.desk.data().preferences.notifications;
        if self.verre.notified
            && (!allowed || self.verre.summary().is_none() || self.verre.pet_label().is_none())
        {
            platform.clear(SYSTEM_ID);
            self.verre.notified = false;
        }
        if changed && allowed {
            if let Some(s) = self.verre.summary() {
                let text = format!(
                    "待处理 {} · 待回答 {} · 失败 {}",
                    s.pending_count, s.question_count, s.failed_count
                );
                self.verre.notified = platform
                    .notify(SYSTEM_ID, "Verre 需要你查看", &text)
                    .is_ok();
            }
        }
    }
}

impl Monitor {
    pub fn restore(&mut self, _dir: &Path, _wake: Waker) {
        #[cfg(unix)]
        match auth::load(_dir) {
            Ok(Some(session)) => self.start(Access::Local(session), false, _wake),
            Ok(None) => (),
            Err(_) => {
                self.state = Status::Lost(Fault::Stopped);
                self.warning = Some("本机授权文件不安全或无效，未连接。请检查文件权限或忘记授权。");
            }
        }
    }

    pub fn connect(&mut self, input: &str, remember: bool, wake: Waker) {
        match Access::parse(input) {
            Ok(access) => self.start(access, remember, wake),
            Err(()) => self.warning = Some("请提供本机 Verre 启动链接或有效的本机会话。"),
        }
    }

    fn start(&mut self, access: Access, remember: bool, wake: Waker) {
        match Worker::start(access, remember, wake) {
            Ok(worker) => {
                self.state = Status::Connecting;
                self.warning = None;
                self.worker = Some(worker);
            }
            Err(_) => self.warning = Some("无法启动本机监测线程。"),
        }
    }

    pub fn disconnect(&mut self, _dir: &Path) {
        *self = Self::default();
        #[cfg(unix)]
        if auth::forget(_dir).is_err() {
            self.warning = Some("连接已停止，未能安全删除本机授权文件。请检查文件和目录权限。");
            self.state = Status::Lost(Fault::Stopped);
        }
    }

    pub fn poll(&mut self, _dir: &Path) -> bool {
        let mut notify = false;
        while let Some(msg) = self.worker.as_ref().and_then(|w| w.updates.try_recv().ok()) {
            match msg {
                Update::Event(event) => notify |= self.observe(event),
                #[cfg(unix)]
                Update::Remember(session) => {
                    if auth::save(_dir, &session).is_err() {
                        self.warning = Some("无法安全保存授权，仅本次连接有效。");
                    }
                }
            }
        }
        notify && self.summary().is_some() && self.pet_label().is_some()
    }

    pub fn enabled(&self) -> bool {
        !matches!(self.state, Status::Off)
    }

    /// Bookmarks can reuse the verified loopback port, never the session.
    pub fn online_port(&self) -> Option<u16> {
        self.summary()?;
        Some(self.worker.as_ref()?.port)
    }

    pub fn summary(&self) -> Option<&VerreStatusSummary> {
        match &self.state {
            Status::Online(summary) => Some(summary),
            _ => None,
        }
    }

    pub fn status(&self) -> String {
        match &self.state {
            Status::Off => "未连接".to_owned(),
            Status::Connecting => "正在获取本机状态…".to_owned(),
            Status::Lost(Fault::Offline) => "连接已断开，稍后重试".to_owned(),
            Status::Lost(Fault::Denied) => "授权未通过，请重新连接".to_owned(),
            Status::Lost(Fault::Incompatible) => "版本或协议不兼容".to_owned(),
            Status::Lost(Fault::Stopped) => "监测已停止".to_owned(),
            Status::Online(summary) => {
                let mut text =
                    format!("运行 {} · 新完成 {}", summary.running_count, self.completed);
                if let Some(note) = self.pet_label() {
                    text.push_str(" · ");
                    text.push_str(&note);
                }
                text
            }
        }
    }

    pub fn pet_label(&self) -> Option<String> {
        if matches!(self.state, Status::Lost(_)) {
            return Some("Verre 断连".into());
        }
        let s = self.summary()?;
        let count = s.pending_count + s.question_count + s.failed_count;
        if count == 0 {
            return None;
        }
        let label = if count == s.failed_count {
            "失败"
        } else if count == s.question_count {
            "待回答"
        } else {
            "待处理"
        };
        Some(format!("{label} {count}"))
    }

    pub fn mark_seen(&mut self) {
        self.completed = 0;
    }

    // A lost connection invalidates the current totals. A new baseline must
    // never replay old requests or infer that the missing threads completed.
    fn observe(&mut self, event: Result<Event, Fault>) -> bool {
        match event {
            Ok(Event::State(summary)) => {
                let notify = self
                    .summary()
                    .is_some_and(|old| summary.needs_notice_since(old));
                self.state = Status::Online(summary);
                return notify;
            }
            Ok(Event::Completed) => self.completed = self.completed.saturating_add(1),
            Ok(Event::Resync) => self.state = Status::Connecting,
            Err(fault) => self.state = Status::Lost(fault),
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(status: &str) -> Event {
        let rows = serde_json::json!([{
            "id":"fixture", "agentId":"codex","status":status,"openQuestion":false,
            "parent":null,"archived":false,"internal":false,
            "unseenFailureId":(status == "error").then_some("fixture")
        }]);
        Event::State(VerreStatusSummary::active(
            serde_json::from_value(rows).unwrap(),
        ))
    }

    #[test]
    fn silent_baseline_and_reconnect_never_infer_success_and_only_new_attention_alerts() {
        let mut monitor = Monitor::default();
        assert!(!monitor.enabled());
        assert!(!monitor.observe(Ok(state("running"))));
        assert!(!monitor.observe(Ok(state("idle"))));
        assert_eq!(monitor.completed, 0);
        assert!(monitor.observe(Ok(state("awaiting_input"))));
        assert!(!monitor.observe(Ok(state("awaiting_input"))));
        assert!(monitor.observe(Ok(state("error"))));
        assert!(!monitor.observe(Ok(Event::Completed)));
        assert_eq!(monitor.completed, 1);
        assert!(!monitor.observe(Err(Fault::Offline)));
        assert!(monitor.status().contains("断开"));
        assert!(monitor.summary().is_none());
        assert_eq!(monitor.completed, 1);
        assert!(!monitor.observe(Ok(state("error"))));
        assert_eq!(monitor.pet_label().as_deref(), Some("失败 1"));
        assert!(!monitor.observe(Ok(Event::Resync)));
        assert!(monitor.summary().is_none());
        assert!(!monitor.observe(Ok(state("running"))));
        monitor.mark_seen();
        assert_eq!(monitor.completed, 0);
    }
}
