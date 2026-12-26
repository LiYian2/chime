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
    #[serde(default = "default_true")]
    pub is_enabled: bool,
    #[serde(default)]
    pub triggered_at_ms: Option<i64>,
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
    AlertRepeatPolicy::Every30Min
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

fn merge_steps(local: &[TodoStepRecord], remote: &[TodoStepRecord]) -> Vec<TodoStepRecord> {
    let mut map: BTreeMap<String, TodoStepRecord> = BTreeMap::new();
    for s in local {
        map.insert(s.id.clone(), s.clone());
    }
    for rs in remote {
        match map.get(&rs.id) {
            None => {
                map.insert(rs.id.clone(), rs.clone());
            }
            Some(ls) => {
                if wins_lww(
                    rs.updated_at_ms,
                    &rs.updated_by,
                    ls.updated_at_ms,
                    &ls.updated_by,
                ) {
                    map.insert(rs.id.clone(), rs.clone());
                }
            }
        }
    }
    let mut out: Vec<TodoStepRecord> = map.into_values().collect();
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

/// Conflict-free deterministic merge suitable for offline multi-device sync
/// (file sync / iCloud Drive / Syncthing / WebDAV / HTTP REST / mobile PWA).
pub fn merge_envelopes(
    local: &SyncEnvelope,
    remote: &SyncEnvelope,
    local_device_id: &str,
    now_ms: i64,
) -> (SyncEnvelope, MergeStats) {
    let mut stats = MergeStats::default();

    // Merge Todos (+ per-step LWW)
    let mut todo_map: BTreeMap<String, TodoRecord> = BTreeMap::new();
    for t in &local.todos {
        todo_map.insert(t.id.clone(), t.clone());
    }
    for rt in &remote.todos {
        match todo_map.get(&rt.id) {
            None => {
                todo_map.insert(rt.id.clone(), rt.clone());
                stats.todos_added += 1;
            }
            Some(lt) => {
                let merged_steps = merge_steps(&lt.steps, &rt.steps);
                let steps_changed = merged_steps != lt.steps;
                let remote_wins = wins_lww(
                    rt.updated_at_ms,
                    &rt.updated_by,
                    lt.updated_at_ms,
                    &lt.updated_by,
                );

                let mut next = if remote_wins { rt.clone() } else { lt.clone() };
                next.steps = merged_steps;
                if remote_wins || steps_changed {
                    stats.todos_updated += 1;
                }
                todo_map.insert(next.id.clone(), next);
            }
        }
    }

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

    let mut todos: Vec<TodoRecord> = todo_map.into_values().collect();
    todos.sort_by_key(|a| std::cmp::Reverse(a.updated_at_ms));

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
        if !self.path.exists() {
            return Ok(None);
        }
        let text = fs::read_to_string(&self.path)?;
        let env: SyncEnvelope = serde_json::from_str(&text)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        Ok(Some(env))
    }

    fn push(&self, envelope: &SyncEnvelope) -> io::Result<()> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = self.path.with_extension("json.tmp");
        let bytes = serde_json::to_vec_pretty(envelope)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        fs::write(&tmp, bytes)?;
        fs::rename(&tmp, &self.path)?;
        Ok(())
    }
}
