//! Opt-in push for already committed local deliveries. Never infer a new
//! notification just because an incoming sync changed an unread count.
mod ntfy;
#[cfg(test)]
mod tests;

use crate::{
    market::Delivery,
    workspace::{Profile, Workspace},
};
use chime_core::reminders::{Occurrence, ReminderKind};
use chime_core::StockAlertRecord as Rule;
use cpui::Waker;
use ntfy::{Config, Failure, Packet, Transport};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        mpsc::{self, Receiver, TryRecvError},
        Arc,
    },
    thread,
};

const STORAGE_ERROR: &str = "请检查 push-state.json 的内容和文件权限";
const CONFIG_ERROR: &str = "请检查 push.json 的内容、文件权限和工作区目录权限";

pub struct Push {
    status: &'static str,
    service: Option<Service>,
}

// Store only what is needed to dismiss still-visible notifications after
// a restart. Never restore a POST from disk, even after an uncertain exit.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    id: String,
    members: Vec<String>,
    // Immutable observation → original member. The provider sees only the
    // batch ID, computed from members using the policy in force at delivery.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    observations: HashMap<String, Observation>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Observation {
    member: String,
    triggered_at_ms: i64,
}

struct PriceKeys {
    exact: String,
    grouped: String,
    original: Observation,
}

impl PriceKeys {
    fn matches<'a>(
        &self,
        existing: impl Fn(&String) -> Option<&'a Observation>,
    ) -> Option<&'a str> {
        // Sync keeps the earlier delivery of two equivalent observations.
        // A real subsequent escalation must have a later trigger, even if its
        // quote was captured before the earlier notification was delivered.
        [&self.exact, &self.grouped]
            .into_iter()
            .filter_map(existing)
            .find(|o| self.original.triggered_at_ms <= o.triggered_at_ms)
            .map(|o| o.member.as_str())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct State {
    scope: String,
    receipts: Vec<Receipt>,
}

impl State {
    fn load(dir: &Path, config: &Config) -> Result<Vec<Receipt>, &'static str> {
        let Some(state) = ntfy::private_file::<Self>(&dir.join("push-state.json"), 4 * 1024 * 1024)
            .map_err(|_| STORAGE_ERROR)?
        else {
            return Ok(vec![]);
        };
        if state.scope != config.key("topic", ()) {
            return Ok(vec![]);
        }
        if state.receipts.iter().any(|r| {
            r.members.is_empty()
                || r.id != config.key("batch", &r.members)
                || r.observations.iter().any(|(key, o)| {
                    key.len() != 32
                        || !key.bytes().all(|b| b.is_ascii_hexdigit())
                        || r.members.binary_search(&o.member).is_err()
                })
        }) {
            return Err(STORAGE_ERROR);
        }
        Ok(state.receipts)
    }

    fn deliver(
        mut self,
        s: &Config,
        transport: &Transport,
        dir: &Path,
        id: &str,
        packet: Packet,
    ) -> Result<(), Failure> {
        if Config::read(dir).map_err(|_| CONFIG_ERROR)?.as_ref() != Some(s) {
            return Err(Failure::Stop("本机推送配置已更改，请重启 Chime"));
        }
        // Reject a file replacement or relaxed permissions since startup.
        Self::load(dir, s)?;
        let path = dir.join("push-state.json");
        if packet != Packet::Clear {
            chime_core::local::write_json(&path, &self).map_err(|_| STORAGE_ERROR)?;
        }
        s.send(transport, id, packet)?;
        if packet == Packet::Clear {
            self.receipts.retain(|r| r.id != id);
            chime_core::local::write_json(&path, &self).map_err(|_| STORAGE_ERROR)?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Alarm,
    Price,
}

struct Attempt {
    at: i64,
    until: i64,
    retries: usize,
}
impl Attempt {
    fn first(now: i64) -> Self {
        Self {
            at: now,
            until: now.saturating_add(180_000),
            retries: 0,
        }
    }
    fn retry(mut self, now: i64) -> Option<Self> {
        let delay = [15_000, 60_000].get(self.retries)?;
        self.at = now.saturating_add(*delay);
        self.retries += 1;
        (self.at < self.until).then_some(self)
    }
}
struct Item {
    kind: Kind,
    receipt: Receipt,
    posted: bool,
    clearing: bool,
    next: Option<Attempt>,
}
struct Job {
    index: usize,
    result: Receiver<Result<(), Failure>>,
}
struct Service {
    config: Arc<Config>,
    transport: Transport,
    dir: PathBuf,
    items: Vec<Item>,
    job: Option<Job>,
    checked: Option<(usize, Option<i64>)>,
}
impl Service {
    fn open(profile: &Profile, transport: Transport) -> Result<Option<Self>, &'static str> {
        if profile.is_demo() {
            return Ok(None);
        }
        let Some(config) = Config::read(&profile.dir).map_err(|_| CONFIG_ERROR)? else {
            return Ok(None);
        };
        let items = State::load(&profile.dir, &config)?
            .into_iter()
            .map(|receipt| Item {
                receipt,
                posted: true,
                kind: Kind::Alarm,
                clearing: false,
                next: None,
            })
            .collect();
        Ok(Some(Self {
            config: Arc::new(config),
            transport,
            dir: profile.dir.clone(),
            items,
            job: None,
            checked: None,
        }))
    }

    fn price_keys(&self, r: &Rule) -> Option<PriceKeys> {
        let signal = r.signal.as_ref()?;
        let target = (&r.id, &r.target_version);
        // Once-only peers can first observe the same event on different
        // days. A subsequent day's actual delivery has a later trigger.
        let exact = self
            .config
            .key("observation", (target, signal.stage, signal.round));
        // A receipt created with escalation disabled can also match a peer
        // that observed a different stage in the same group.
        let grouped = self.config.key("group", (target, signal.round));
        let member = self
            .config
            .key("price", (target.0, target.1, r.signal_key(signal)));
        Some(PriceKeys {
            exact,
            grouped,
            original: Observation {
                member,
                triggered_at_ms: r.triggered_at_ms?,
            },
        })
    }

    fn enqueue(
        &mut self,
        kind: Kind,
        mut members: Vec<String>,
        mut observations: HashMap<String, Observation>,
        now: i64,
    ) {
        members.sort_unstable();
        members.dedup();
        members.retain(|key| {
            !self
                .items
                .iter()
                .any(|i| i.receipt.members.binary_search(key).is_ok())
        });
        if members.is_empty() {
            return;
        }
        observations.retain(|_, o| members.binary_search(&o.member).is_ok());
        let id = self.config.key("batch", &members);
        self.items.push(Item {
            receipt: Receipt {
                id,
                members,
                observations,
            },
            kind,
            posted: false,
            clearing: false,
            next: Some(Attempt::first(now)),
        });
        self.checked = None;
    }

    fn start(&mut self, index: usize, count: usize, waker: Waker) -> &'static str {
        let packet = match (count, self.items[index].kind) {
            (0, _) => Packet::Clear,
            (_, Kind::Alarm) => Packet::Alarms(count),
            (_, Kind::Price) => Packet::Prices(count),
        };
        self.items[index].posted = true;
        let id = self.items[index].receipt.id.clone();
        let state = State {
            scope: self.config.key("topic", ()),
            receipts: self
                .items
                .iter()
                .filter(|i| i.posted)
                .map(|i| i.receipt.clone())
                .collect(),
        };
        let config = Arc::clone(&self.config);
        let transport = Arc::clone(&self.transport);
        let dir = self.dir.clone();
        let (tx, rx) = mpsc::channel();
        let job = thread::Builder::new()
            .name("chime-push".into())
            .spawn(move || {
                let result = state.deliver(&config, &transport, &dir, &id, packet);
                if tx.send(result).is_ok() {
                    waker.wake();
                }
            });
        if job.is_err() {
            self.items[index].next = None;
            return "推送线程未能启动";
        }
        self.job = Some(Job { index, result: rx });
        if count == 0 {
            "正在撤销"
        } else {
            "正在发送"
        }
    }
    fn finish(&mut self, index: usize, result: Result<(), Failure>, now: i64) -> &'static str {
        self.checked = None;
        let item = &mut self.items[index];
        let attempt = item.next.take();
        match result {
            Ok(()) if item.clearing => {
                self.items.remove(index);
                "撤销已送达服务"
            }
            Ok(()) => "摘要已送达服务",
            Err(Failure::Stop(message)) => message,
            Err(Failure::Temporary) => {
                item.next = attempt.and_then(|a| a.retry(now));
                if item.next.is_some() {
                    "推送服务暂时不可用，等待重试"
                } else {
                    "推送服务不可用，已停止重试"
                }
            }
        }
    }
}

impl Push {
    pub fn load(profile: &Profile) -> Self {
        Self::with_transport(profile, Arc::new(ntfy::curl))
    }

    fn with_transport(profile: &Profile, transport: Transport) -> Self {
        match Service::open(profile, transport) {
            Ok(service) => Self {
                status: if service.is_some() {
                    "已启用"
                } else {
                    "未启用"
                },
                service,
            },
            Err(status) => Self {
                status,
                service: None,
            },
        }
    }

    pub fn status(&self) -> &'static str {
        self.status
    }

    pub fn reminders(&mut self, newly: &[Occurrence], now: i64) {
        let Some(s) = self.service.as_mut().filter(|_| !newly.is_empty()) else {
            return;
        };
        s.enqueue(
            Kind::Alarm,
            newly.iter().map(|o| s.config.key("alarm", &o.id)).collect(),
            HashMap::new(),
            now,
        );
    }

    pub fn prices(&mut self, w: &Workspace, delivery: &Delivery, now: i64) {
        let Some(s) = self.service.as_mut() else {
            return;
        };
        let ids: HashSet<_> = delivery.ids.iter().collect();
        let mut observations = HashMap::new();
        let mut members = Vec::new();
        for r in w
            .alerts
            .iter()
            .filter(|r| ids.contains(&r.id) && r.outstanding(now))
        {
            let Some(keys) = s.price_keys(r) else {
                continue;
            };
            if s.items
                .iter()
                .any(|i| keys.matches(|k| i.receipt.observations.get(k)).is_some())
            {
                continue;
            }
            members.push(keys.original.member.clone());
            let alias = if r.notify_on_target {
                keys.exact
            } else {
                keys.grouped
            };
            observations.insert(alias, keys.original);
        }
        s.enqueue(Kind::Price, members, observations, now);
    }
    pub fn tick(&mut self, w: &Workspace, now: i64, waker: Waker) -> Option<i64> {
        let s = self.service.as_mut()?;
        if let Some(job) = &s.job {
            let result = match job.result.try_recv() {
                Err(TryRecvError::Empty) => return None,
                Ok(result) => result,
                Err(TryRecvError::Disconnected) => Err(Failure::Stop("推送线程意外结束")),
            };
            self.status = s.finish(job.index, result, now);
            s.job = None;
        }
        if s.items.is_empty() {
            return None;
        }
        let revision = w.journal.len();
        if let Some((checked, next)) = s.checked {
            if checked == revision && next.is_none_or(|at| at > now) {
                return next;
            }
        }
        let mut active = HashMap::new();
        for o in w.reminders.unacknowledged() {
            let expiry = match w.reminders.get(&o.reminder_id).map(|r| &r.kind) {
                Some(ReminderKind::HpcAllocation { expires_at_ms, .. }) => Some(*expires_at_ms),
                None => continue,
                _ => None,
            };
            if expiry.is_none_or(|end| end > now) {
                active.insert(s.config.key("alarm", &o.id), expiry);
            }
        }
        let original: HashMap<_, _> = s
            .items
            .iter()
            .flat_map(|i| &i.receipt.observations)
            .collect();
        for r in w.alerts.iter().filter(|r| r.outstanding(now)) {
            if let Some(keys) = s.price_keys(r) {
                let key = keys
                    .matches(|k| original.get(k).copied())
                    .map(String::from)
                    .unwrap_or(keys.original.member);
                active.insert(key, r.expires_at_ms);
            }
        }
        let count = |i: &Item| {
            i.receipt
                .members
                .iter()
                .filter(|k| active.contains_key(*k))
                .count()
        };
        s.items.retain_mut(|item| {
            let cleared = count(item) == 0;
            if cleared && !item.posted {
                return false;
            }
            if cleared != item.clearing {
                item.clearing = cleared;
                item.next = cleared.then(|| Attempt::first(now));
            }
            if item.next.as_ref().is_some_and(|a| now >= a.until) {
                item.next = None;
                self.status = "重试期限已过";
            }
            item.posted || item.next.is_some()
        });
        if let Some((index, item)) = s
            .items
            .iter()
            .enumerate()
            .filter(|(_, i)| i.next.as_ref().is_some_and(|a| a.at <= now))
            // A backlog of stale clears after a long shutdown must not delay
            // the latest alert. The IDs keep older clears independent.
            .min_by_key(|(_, i)| (i.clearing, i.posted))
        {
            self.status = s.start(index, count(item), waker);
            return None;
        }
        let expiries = s
            .items
            .iter()
            .flat_map(|i| &i.receipt.members)
            .filter_map(|k| active.get(k).copied().flatten());
        let next = s
            .items
            .iter()
            .filter_map(|i| i.next.as_ref().map(|a| a.at))
            .chain(expiries)
            .min();
        s.checked = Some((revision, next));
        next
    }
}
