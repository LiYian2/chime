use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub const SYNC_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TodoPriority {
    Normal,
    High,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TodoSource {
    Manual,
    Inbox,
    StockAlert,
    Clipboard,
    ExternalSync,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TodoStepRecord {
    pub id: String,
    pub title: String,
    pub is_done: bool,
    #[serde(default)]
    pub note: String,
    pub updated_at_ms: i64,
    #[serde(default)]
    pub updated_by: String,
    #[serde(default)]
    pub deleted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TodoRecord {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub deadline_ms: Option<i64>,
    #[serde(default)]
    pub remind_at_ms: Option<i64>,
    #[serde(default = "default_priority")]
    pub priority: TodoPriority,
    #[serde(default)]
    pub is_pinned: bool,
    #[serde(default)]
    pub is_completed: bool,
    #[serde(default)]
    pub snoozed_count: u32,
    #[serde(default = "default_source")]
    pub source: TodoSource,
    #[serde(default)]
    pub linked_alert_id: Option<String>,
    #[serde(default)]
    pub steps: Vec<TodoStepRecord>,
    pub updated_at_ms: i64,
    #[serde(default)]
    pub updated_by: String,
    #[serde(default)]
    pub deleted: bool,
}

fn default_priority() -> TodoPriority {
    TodoPriority::Normal
}

fn default_source() -> TodoSource {
    TodoSource::Manual
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlertDirection {
    BuyBelow,
    SellAbove,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlertRepeatPolicy {
    Once,
    DailyOnce,
    Every30Min,
}

/// Evidence for an actual notification. Routine market ticks never enter
/// the shared journal. A legacy/imported trigger can lack this information.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PriceStage {
    Near,
    Reached,
}

/// A reason to review a target, never a claim that an issuer took action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PriceReview {
    LargeMove,
    OpeningGap,
    ReferenceShift,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PriceSignal {
    pub stage: PriceStage,
    pub source: String,
    pub quote_at_ms: i64,
    pub price: f64,
    pub round: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<PriceReview>,
}

/// Shared cross-device target-price alert produced by either the desktop app
/// or an external analysis machine (e.g. a Python quant/research script).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StockAlertRecord {
    pub id: String,
    /// 6-digit A-share / ETF code, e.g. "510300" or "600519".
    pub code: String,
    /// Normalized exchange prefix symbol, e.g. "sh510300", "sz159915".
    pub market_symbol: String,
    #[serde(default)]
    pub name: String,
    pub direction: AlertDirection,
    pub target_price: f64,
    #[serde(default = "default_buffer")]
    pub buffer_percent: f64,
    #[serde(default)]
    pub planned_qty: String,
    /// Short thesis / reasoning pushed from the analysis device.
    #[serde(default)]
    pub thesis: String,
    #[serde(default)]
    pub tags: Vec<String>,
    /// Originating device / script identifier, e.g. "analysis-mac-mini".
    #[serde(default)]
    pub analysis_source: String,
    #[serde(default)]
    pub expires_at_ms: Option<i64>,
    #[serde(default = "default_repeat_policy")]
    pub repeat_policy: AlertRepeatPolicy,
    /// Created by the editing desktop when a price is retargeted. A later
    /// return to the same numeric price must not inherit an old receipt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_version: Option<String>,
    /// Separately notify at the target after first approaching it.
    #[serde(default)]
    pub notify_on_target: bool,
    #[serde(default = "default_true")]
    pub is_enabled: bool,
    /// Only the host's research list can set this. None denotes manual rules.
    /// A demoted rule keeps its identity, signal, and acknowledgment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_selected: Option<bool>,
    #[serde(default)]
    pub triggered_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signal: Option<PriceSignal>,
    #[serde(default)]
    pub acknowledged_at_ms: Option<i64>,
    #[serde(default)]
    pub last_price: Option<f64>,
    #[serde(default)]
    pub last_quote_at_ms: Option<i64>,
    pub updated_at_ms: i64,
    #[serde(default)]
    pub updated_by: String,
    #[serde(default)]
    pub deleted: bool,
}

fn default_buffer() -> f64 {
    1.5
}

fn default_repeat_policy() -> AlertRepeatPolicy {
    AlertRepeatPolicy::DailyOnce
}

fn default_true() -> bool {
    true
}

/// Top-level JSON snapshot exchanged across desktop, analysis device, and mobile PWA.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncEnvelope {
    pub schema_version: u32,
    pub device_id: String,
    pub exported_at_ms: i64,
    #[serde(default)]
    pub todos: Vec<TodoRecord>,
    #[serde(default)]
    pub stock_alerts: Vec<StockAlertRecord>,
}

impl SyncEnvelope {
    pub fn new(device_id: impl Into<String>, exported_at_ms: i64) -> Self {
        Self {
            schema_version: SYNC_SCHEMA_VERSION,
            device_id: device_id.into(),
            exported_at_ms,
            todos: Vec::new(),
            stock_alerts: Vec::new(),
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct MergeStats {
    pub todos_updated: usize,
    pub todos_added: usize,
    pub alerts_updated: usize,
    pub alerts_added: usize,
}

/// Deterministic Last-Write-Wins (LWW) ordering: higher `updated_at_ms` wins,
/// tie-broken lexicographically by `updated_by` (`device_id`).
fn wins_lww(candidate_ts: i64, candidate_by: &str, current_ts: i64, current_by: &str) -> bool {
    (candidate_ts, candidate_by) > (current_ts, current_by)
}

/// Without a common change journal, merge by record ID and retain both
/// ordered step lists. A deleted ID is never implicitly reused.
pub(crate) fn merge_step(steps: &mut Vec<TodoStepRecord>, incoming: &TodoStepRecord) {
    if let Some(old) = steps.iter_mut().find(|s| s.id == incoming.id) {
        if (
            incoming.deleted,
            incoming.updated_at_ms,
            &incoming.updated_by,
        ) > (old.deleted, old.updated_at_ms, &old.updated_by)
        {
            old.clone_from(incoming);
        }
    } else {
        steps.push(incoming.clone());
    }
}

pub(crate) fn merge_initial_task(local: &mut TodoRecord, incoming: &TodoRecord) {
    let mut steps = std::mem::take(&mut local.steps);
    for step in &incoming.steps {
        merge_step(&mut steps, step);
    }
    if (
        incoming.deleted,
        incoming.updated_at_ms,
        &incoming.updated_by,
    ) > (local.deleted, local.updated_at_ms, &local.updated_by)
    {
        local.clone_from(incoming);
    }
    local.steps = steps;
}

/// Legacy v1 snapshots only. Native desktop sync uses the per-writer journal.
pub fn merge_envelopes(
    local: &SyncEnvelope,
    remote: &SyncEnvelope,
    local_device_id: &str,
    now_ms: i64,
) -> (SyncEnvelope, MergeStats) {
    let mut stats = MergeStats::default();

    let mut todos = local.todos.clone();
    let mut added: Vec<TodoRecord> = Vec::new();
    for rt in &remote.todos {
        if let Some(lt) = todos.iter_mut().find(|t| t.id == rt.id) {
            let before = lt.clone();
            merge_initial_task(lt, rt);
            stats.todos_updated += usize::from(before != *lt);
        } else if let Some(lt) = added.iter_mut().find(|t| t.id == rt.id) {
            merge_initial_task(lt, rt);
        } else {
            added.push(rt.clone());
            stats.todos_added += 1;
        }
    }
    added.append(&mut todos);
    let todos = added;

    // Merge Stock Alerts
    let mut alert_map: BTreeMap<String, StockAlertRecord> = BTreeMap::new();
    for a in &local.stock_alerts {
        alert_map.insert(a.id.clone(), a.clone());
    }
    for ra in &remote.stock_alerts {
        match alert_map.get(&ra.id) {
            None => {
                alert_map.insert(ra.id.clone(), ra.clone());
                stats.alerts_added += 1;
            }
            Some(la) => {
                if wins_lww(
                    ra.updated_at_ms,
                    &ra.updated_by,
                    la.updated_at_ms,
                    &la.updated_by,
                ) {
                    alert_map.insert(ra.id.clone(), ra.clone());
                    stats.alerts_updated += 1;
                }
            }
        }
    }

    let mut stock_alerts: Vec<StockAlertRecord> = alert_map.into_values().collect();
    stock_alerts.sort_by_key(|a| std::cmp::Reverse(a.updated_at_ms));

    let merged = SyncEnvelope {
        schema_version: SYNC_SCHEMA_VERSION,
        device_id: local_device_id.to_string(),
        exported_at_ms: now_ms,
        todos,
        stock_alerts,
    };
    (merged, stats)
}

/// Pluggable transport abstraction so file sync, WebDAV, or HTTP API share the exact same merge engine.
pub trait SyncTransport {
    fn pull(&self) -> io::Result<Option<SyncEnvelope>>;
    fn push(&self, envelope: &SyncEnvelope) -> io::Result<()>;
}

/// Zero-server sync transport backed by a single JSON file in a shared folder
/// (iCloud Drive, Syncthing, Dropbox, OneDrive, or local SMB share).
pub struct LocalFileSyncTransport {
    path: PathBuf,
}

impl LocalFileSyncTransport {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl SyncTransport for LocalFileSyncTransport {
    fn pull(&self) -> io::Result<Option<SyncEnvelope>> {
        let text = match fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let env: SyncEnvelope = serde_json::from_str(&text)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        if env.schema_version != SYNC_SCHEMA_VERSION {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "不支持的共享文件版本",
            ));
        }
        Ok(Some(env))
    }

    fn push(&self, envelope: &SyncEnvelope) -> io::Result<()> {
        // v1 imports are manual-only. A legacy round trip must not claim
        // ownership of an automatic target, or activate a retired one.
        if envelope
            .stock_alerts
            .iter()
            .any(|r| r.auto_selected.is_some())
        {
            let mut portable = envelope.clone();
            portable.stock_alerts.retain(|r| r.auto_selected.is_none());
            return crate::local::write_json(&self.path, &portable);
        }
        crate::local::write_json(&self.path, envelope)
    }
}
