//! Local, opt-in Codex activity. No transcript, approvals or journal writes.
use crate::codex_hook::{Event as Hook, Phase};
use crate::codex_live::Event as Live;
use crate::{codex_hook, codex_live, workspace};
use std::collections::BTreeMap;
use std::{
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};
pub(crate) const SYSTEM_ID: &str = "chime-codex";
const ENABLED: &str = "codex.enabled";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Activity {
    Active { approval: bool, input: bool },
    Request,
    Failed,
    Unknown,
    Idle,
}

impl Activity {
    fn label(self) -> &'static str {
        match self {
            Self::Active {
                approval: true,
                input: true,
            } => "待批准 · 待回答",
            Self::Active { approval: true, .. } => "待批准",
            Self::Active { input: true, .. } => "待回答",
            Self::Active { .. } => "运行中",
            Self::Request => "收到审批请求",
            Self::Failed => "失败",
            Self::Unknown => "状态未知",
            Self::Idle => "空闲",
        }
    }
    fn urgent(self) -> bool {
        matches!(
            self,
            Self::Failed
                | Self::Request
                | Self::Active { approval: true, .. }
                | Self::Active { input: true, .. }
        )
    }
}

struct Seen {
    serial: u64,
    changed: i64,
    state: Activity,
    from_live: bool,
    turn: Option<u64>,
}
#[derive(Default)]
pub(crate) struct Monitor {
    data: BTreeMap<u64, Seen>,
    next: u64,
    online: bool,
    hook_observed: bool,
    hooks: Option<codex_hook::Listener>,
    stream: Option<codex_live::Listener>,
    notified: bool,
    pub(crate) warning: Option<&'static str>,
    #[cfg(test)]
    pub(crate) test_socket: Option<PathBuf>,
}
impl Monitor {
    fn seen(&mut self, id: u64, now: i64) -> &mut Seen {
        if self.data.len() >= 128 && !self.data.contains_key(&id) {
            if let Some((&key, _)) = self
                .data
                .iter()
                .min_by_key(|(_, r)| (r.state != Activity::Idle, r.state.urgent(), r.changed))
            {
                self.data.remove(&key);
            }
        }
        self.data.entry(id).or_insert_with(|| {
            self.next += 1;
            Seen {
                serial: self.next,
                changed: now,
                state: Activity::Idle,
                from_live: false,
                turn: None,
            }
        })
    }
    fn hook(&mut self, event: Hook, now: i64) -> bool {
        self.hook_observed = true;
        let row = self.seen(event.id, now);
        if event.phase != Phase::Prompt
            && event.phase != Phase::End
            && row.turn.zip(event.turn).is_some_and(|(a, b)| a != b)
        {
            return false;
        }
        if event.phase == Phase::Prompt || row.turn.is_none() {
            row.turn = event.turn;
        }
        // The app-server is authoritative when it has seen this turn.
        if row.from_live
            && !matches!(
                row.state,
                Activity::Unknown | Activity::Idle | Activity::Failed
            )
        {
            return false;
        }
        let state = match event.phase {
            Phase::End | Phase::Stop | Phase::Interrupt => Activity::Idle,
            Phase::Permission => Activity::Request,
            Phase::ToolStart if row.state == Activity::Request => return false,
            Phase::Prompt | Phase::ToolDone | Phase::ToolStart => Activity::Active {
                approval: false,
                input: false,
            },
        };
        let notify = state.urgent() && row.state != state;
        row.state = state;
        row.from_live = false;
        row.changed = now;
        notify
    }
    // Command hooks do not include a reliable approval-resolution event.
    // Bound their lifetime in case a terminal was closed or a hook was lost.
    fn expire(&mut self, now: i64) -> Option<i64> {
        let mut next = None;
        for row in self.data.values_mut() {
            if row.state == Activity::Idle || (row.from_live && row.state != Activity::Unknown) {
                continue;
            }
            let age = now.saturating_sub(row.changed);
            if !(0..3_600_000).contains(&age) {
                row.state = Activity::Idle;
                continue;
            }
            if age >= 300_000 {
                row.state = Activity::Unknown;
            }
            let t = row
                .changed
                .saturating_add(if row.state == Activity::Unknown {
                    3_600_000
                } else {
                    300_000
                });
            next = Some(next.map_or(t, |old: i64| old.min(t)));
        }
        next
    }
    pub(crate) fn live(&mut self, event: Live, now: i64) -> bool {
        let (id, state) = match event {
            Live::Connected => {
                self.online = true;
                return false;
            }
            Live::Disconnected => {
                self.online = false;
                for row in self
                    .data
                    .values_mut()
                    .filter(|r| r.from_live && r.state != Activity::Idle)
                {
                    row.state = Activity::Unknown;
                    row.changed = now;
                }
                return false;
            }
            Live::Active {
                id,
                approval,
                input,
            } => (id, Activity::Active { approval, input }),
            Live::Idle { id } => (id, Activity::Idle),
            Live::Failed { id } => (id, Activity::Failed),
        };
        if state == Activity::Idle && !self.data.contains_key(&id) {
            return false;
        }
        let row = self.seen(id, now);
        let notify = match state {
            Activity::Active { approval, input } => {
                let had_approval = matches!(
                    row.state,
                    Activity::Request | Activity::Active { approval: true, .. }
                );
                let had_input = matches!(row.state, Activity::Active { input: true, .. });
                (approval && !had_approval) || (input && !had_input)
            }
            _ => state.urgent() && state != row.state,
        };
        row.state = state;
        row.from_live = true;
        row.changed = now;
        notify
    }
    pub(crate) fn summary(&self) -> String {
        let mut running = 0;
        let mut approvals = 0;
        let mut questions = 0;
        let mut failures = 0;
        let mut requests = 0;
        let mut unknown = 0;
        for row in self.data.values() {
            match row.state {
                Activity::Active {
                    approval: false,
                    input: false,
                } => running += 1,
                Activity::Active { approval, input } => {
                    approvals += usize::from(approval);
                    questions += usize::from(input);
                }
                Activity::Failed => failures += 1,
                Activity::Request => requests += 1,
                Activity::Unknown => unknown += 1,
                Activity::Idle => {}
            }
        }
        let parts = [
            ("待批准", approvals),
            ("待回答", questions),
            ("审批请求", requests),
            ("失败", failures),
            ("运行", running),
            ("未知", unknown),
        ];
        let labels = parts
            .iter()
            .filter(|(_, n)| *n > 0)
            .map(|(label, n)| format!("{label} {n}"))
            .collect::<Vec<_>>();
        if labels.is_empty() {
            return if self.online {
                "已连接 · 等待活动"
            } else {
                "尚未收到状态"
            }
            .into();
        }
        labels.join(" · ")
    }
    pub(crate) fn rows(&self) -> Vec<String> {
        let mut entries: Vec<_> = self
            .data
            .values()
            .filter(|r| r.state != Activity::Idle)
            .collect();
        entries.sort_unstable_by_key(|r| (!r.state.urgent(), r.serial));
        entries
            .into_iter()
            .map(|r| {
                let time = chrono::DateTime::from_timestamp_millis(r.changed)
                    .map(|t| {
                        t.with_timezone(&chrono::Local)
                            .format("%H:%M:%S")
                            .to_string()
                    })
                    .unwrap_or_default();
                format!("{}　Codex #{}　{}", r.state.label(), r.serial, time)
            })
            .collect()
    }
    pub(crate) fn pending(&self) -> Option<String> {
        let count = self.data.values().filter(|r| r.state.urgent()).count();
        (count > 0).then(|| format!("Codex 待看 {count}"))
    }
}

fn socket_path() -> Option<PathBuf> {
    workspace::env_path("CHIME_CODEX_SOCKET").or_else(|| {
        workspace::env_path("CODEX_HOME")
            .or_else(|| workspace::home().map(|v| v.join(".codex")))
            .map(|p| p.join("app-server-control/app-server-control.sock"))
    })
}

fn enabled(dir: &Path) -> io::Result<bool> {
    let meta = match dir.join(ENABLED).symlink_metadata() {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    if !meta.is_file()
        || meta.len() != 0
        || meta.nlink() != 1
        || meta.mode() & 0o077 != 0
        || meta.uid() != rustix::process::geteuid().as_raw()
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(true)
}

impl Monitor {
    fn start(&mut self, dir: &Path, wake: cpui::Waker) -> io::Result<()> {
        let path = socket_path();
        #[cfg(test)]
        let path = self.test_socket.clone().or(path);
        let hooks = codex_hook::Listener::start(dir, wake.clone())?;
        let stream = path
            .map(|p| codex_live::Listener::start(p, wake))
            .transpose()?;
        if !enabled(dir)? {
            tempfile::NamedTempFile::new_in(dir)?
                .persist_noclobber(dir.join(ENABLED))
                .map_err(|e| e.error)?;
        }
        self.hooks = Some(hooks);
        self.stream = stream;
        self.warning = None;
        Ok(())
    }
    pub(crate) fn enable(&mut self, dir: &Path, wake: cpui::Waker) {
        if !self.enabled() && self.start(dir, wake).is_err() {
            self.warning = Some("无法接收状态，请检查本机用户目录权限和套接字路径。");
        }
    }
    pub(crate) fn restore(&mut self, dir: &Path, wake: cpui::Waker) {
        match enabled(dir) {
            Ok(true) => self.enable(dir, wake),
            Ok(false) => {}
            Err(_) => self.warning = Some("本机 Codex 接收设置无效，请核对文件权限。"),
        }
    }
    pub(crate) fn disable(&mut self, dir: &Path) {
        let result = enabled(dir).and_then(|exists| {
            if exists {
                fs::remove_file(dir.join(ENABLED))
            } else {
                Ok(())
            }
        });
        *self = Self::default();
        if result.is_err() {
            self.warning = Some("接收已停止。本机设置未能清除，请核对目录权限。")
        }
    }
    pub(crate) fn enabled(&self) -> bool {
        self.hooks.is_some()
    }
    pub(crate) fn connection(&self) -> String {
        let hooks = if self.hook_observed {
            "已收到 Hooks"
        } else {
            "等待 Hooks"
        };
        let server = if self.online {
            "共享服务已连接"
        } else {
            "共享服务未连接"
        };
        format!("{hooks} · {server}")
    }
    fn poll(&mut self, now: i64) -> (bool, Option<i64>) {
        let mut notify = false;
        if let Some(stream) = &self.stream {
            for event in stream.drain() {
                notify |= self.live(event, now);
            }
        }
        if let Some(hooks) = &self.hooks {
            for event in hooks.drain() {
                notify |= self.hook(event, now);
            }
        }
        (notify, self.expire(now))
    }
}
impl crate::Chime {
    pub(crate) fn update_codex(&mut self, now: i64) -> Option<i64> {
        let (changed, wake) = self.codex.poll(now);
        if let Some(platform) = self.platform.as_ref() {
            let attention =
                self.desk.data().preferences.notifications && self.codex.pending().is_some();
            if !attention && self.codex.notified {
                platform.clear(SYSTEM_ID);
                self.codex.notified = false;
            }
            if changed && attention {
                self.codex.notified = platform
                    .notify(SYSTEM_ID, "Codex 需要你查看", &self.codex.summary())
                    .is_ok();
            }
        }
        wake
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hook_and_service_signals_share_one_attention_notice_and_disconnection_is_local() {
        let mut m = Monitor::default();
        let hook = |id, phase| Hook {
            id,
            turn: Some(7),
            phase,
        };
        let live = |approval, input| Live::Active {
            id: 100,
            approval,
            input,
        };
        assert!(m.hook(hook(100, Phase::Permission), 1));
        m.live(Live::Connected, 2);
        assert!(!m.live(live(true, false), 3));
        assert!(!m.hook(hook(100, Phase::ToolDone), 4));
        assert_eq!(m.summary(), "待批准 1");
        assert!(m.live(live(true, true), 5));
        assert!(
            !m.live(live(false, true), 6),
            "resolving one flag is not a new request"
        );
        m.hook(hook(200, Phase::Prompt), 7);
        m.live(Live::Disconnected, 8);
        assert_eq!(m.summary(), "运行 1 · 未知 1");
        m.live(Live::Connected, 9);
        m.live(Live::Idle { id: 100 }, 10);
        m.hook(hook(200, Phase::Stop), 11);
        assert!(m.rows().is_empty());
    }

    #[test]
    #[ignore = "requires an isolated app-server and one controlled approval turn"]
    fn isolated_server_approval_flow() {
        use std::time::{Duration, Instant};
        let file = PathBuf::from(std::env::var_os("CHIME_TEST_CODEX_SOCKET").unwrap());
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let watcher = codex_live::Listener::start(
            file,
            cpui::Waker::new(move || {
                let _ = tx.try_send(());
            }),
        )
        .unwrap();
        let mut state = Monitor::default();
        let deadline = Instant::now() + Duration::from_secs(100);
        let mut seen = 0;
        loop {
            rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap();
            for event in watcher.drain() {
                state.live(event, crate::calendar::now_ms());
                if seen == 0 && state.online {
                    println!("observer ready");
                    seen = 1;
                }
                if seen == 1 && state.summary() == "运行 1" {
                    seen = 2;
                }
                if seen == 2 && state.summary() == "待批准 1" && state.rows().len() == 1 {
                    seen = 3;
                }
                if seen == 3 && state.online && state.rows().is_empty() {
                    return;
                }
            }
        }
    }
    #[test]
    fn approval_hook_is_a_hint_and_old_turns_cannot_clear_new_work() {
        let mut status = Monitor::default();
        let tick = 1_800_000_000_000;
        let event = |turn, phase| Hook {
            id: 90210,
            turn: Some(turn),
            phase,
        };
        assert!(!status.hook(event(1, Phase::Prompt), tick));
        assert!(status.summary().contains("运行 1"));
        assert!(status.hook(event(1, Phase::Permission), tick + 1));
        assert!(status.summary().contains("审批请求 1") && !status.summary().contains("待批准"));
        assert!(!status.hook(event(1, Phase::Permission), tick + 2));
        assert!(!status.hook(event(1, Phase::ToolDone), tick + 3));
        assert!(status.pending().is_none());
        status.hook(event(2, Phase::Prompt), tick + 4);
        status.hook(event(1, Phase::Interrupt), tick + 5);
        status.hook(event(1, Phase::Permission), tick + 6);
        assert_eq!(status.summary(), "运行 1");
        assert_eq!(status.rows().len(), 1);
        assert!(!status.hook(event(2, Phase::Stop), tick + 7));
        assert!(status.rows().is_empty() && status.pending().is_none());
        status.hook(event(3, Phase::Prompt), tick + 8);
        status.hook(event(3, Phase::Permission), tick + 9);
        assert!(status.expire(tick + 10).is_some());
        status.expire(tick + 301000);
        assert!(status.pending().is_none() && status.summary().contains("未知"));
        status.expire(tick + 3601000);
        assert!(status.rows().is_empty());
    }

    #[test]
    fn one_session_can_wait_for_both_actions_and_idling_is_not_a_completion() {
        let mut status = Monitor::default();
        let now = 1_800_000_000_000;
        status.live(Live::Connected, now);
        let waiting = || Live::Active {
            id: 5163163,
            approval: true,
            input: true,
        };
        assert!(status.live(waiting(), now));
        let line = status.summary();
        assert!(
            line.contains("待批准 1") && line.contains("待回答 1"),
            "{line}"
        );
        let details = status.rows();
        assert_eq!(details.len(), 1);
        assert!(details[0].contains("Codex #1") && !details[0].contains("5163163"));
        assert!(!status.live(waiting(), now + 1));
        assert!(status.pending().is_some());
        assert!(!status.live(Live::Idle { id: 5163163 }, now + 2));
        assert!(status.rows().is_empty() && status.pending().is_none());
        assert!(!status.summary().contains("完成"));
        assert!(!status.live(
            Live::Active {
                id: 5163163,
                approval: false,
                input: false
            },
            now + 3
        ));
        assert!(status.rows()[0].contains("#1"));
        status.live(Live::Disconnected, now + 4);
        assert!(status.summary().contains("未知") && !status.summary().contains("运行 1"));
    }
}
