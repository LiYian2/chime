use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VerreAgentPhase {
    NeedsAttention,
    Failed,
    Running,
    Idle,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerreThreadSnapshot {
    pub id: String,
    pub agent_id: String,
    pub title: String,
    pub phase: VerreAgentPhase,
    pub updated_at_ms: i64,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerreStatusSummary {
    pub installed: bool,
    pub running_count: usize,
    pub needs_attention_count: usize,
    pub failed_count: usize,
    pub active_threads: Vec<VerreThreadSnapshot>,
}
