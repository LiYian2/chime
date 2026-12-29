//! Volatile projection of Verre's ThreadSummary. Do not add title, preview,
//! project paths or a Serialize implementation to the source snapshots.
use serde::{de::IgnoredAny, Deserialize, Deserializer};
use std::{collections::BTreeMap, fmt};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum VerreAgentPhase {
    NeedsAttention,
    Question,
    Failed,
    Running,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Running,
    AwaitingInput,
    Error,
    Idle,
}

fn non_null<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    Ok(Option::<IgnoredAny>::deserialize(d)?.is_some())
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Agent {
    Codex,
    Claude,
    Gemini,
    OpenCode,
    #[serde(other)]
    Other,
}

impl Agent {
    fn label(&self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Claude => "Claude",
            Self::Gemini => "Gemini",
            Self::OpenCode => "OpenCode",
            Self::Other => "Agent",
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerreThreadSnapshot {
    id: String,
    agent_id: Agent,
    status: Status,
    #[serde(deserialize_with = "non_null")]
    parent: bool,
    archived: bool,
    internal: bool,
    #[serde(deserialize_with = "non_null")]
    unseen_failure_id: bool,
    open_question: bool,
}

impl VerreThreadSnapshot {
    pub fn visible_root(&self) -> bool {
        !self.id.is_empty() && !self.parent && !self.archived && !self.internal
    }

    fn phase(&self) -> Option<VerreAgentPhase> {
        use VerreAgentPhase::*;
        match self.status {
            Status::Error if self.unseen_failure_id => Some(Failed),
            // A nonblocking question survives the turn's transition to idle.
            _ if self.open_question => Some(Question),
            // A request body would be required to safely call this an approval.
            Status::AwaitingInput => Some(NeedsAttention),
            Status::Running => Some(Running),
            Status::Idle | Status::Error => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ThreadState {
    agent: &'static str,
    phase: VerreAgentPhase,
    running: bool,
}

#[derive(Default, Clone, PartialEq, Eq)]
pub struct VerreStatusSummary {
    /// A running thread with a nonblocking question contributes to both counts.
    pub running_count: usize,
    pub pending_count: usize,
    pub question_count: usize,
    pub failed_count: usize,
    threads: BTreeMap<String, ThreadState>,
}

/// Safe to render locally. The original thread ID never leaves this module.
pub struct VerreSession {
    pub agent: &'static str,
    pub number: usize,
    pub phase: VerreAgentPhase,
    pub running: bool,
}

/// Kept only for the lifetime of one monitor. A thread may become idle,
/// disappear from the active list and later resume under the same number.
#[derive(Default)]
pub struct VerreNumbers(BTreeMap<String, usize>);

impl VerreNumbers {
    pub fn rows(&mut self, summary: &VerreStatusSummary) -> Vec<VerreSession> {
        let mut rows = Vec::with_capacity(summary.threads.len());
        for (id, state) in &summary.threads {
            let number = self.0.get(id).copied().unwrap_or_else(|| {
                let next = self.0.len() + 1;
                self.0.insert(id.clone(), next);
                next
            });
            rows.push(VerreSession {
                agent: state.agent,
                number,
                phase: state.phase,
                running: state.running,
            });
        }
        rows.sort_unstable_by_key(|row| (row.phase, row.number));
        rows
    }
}

impl fmt::Debug for VerreStatusSummary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VerreStatusSummary")
            .field("running", &self.running_count)
            .field("pending", &self.pending_count)
            .field("questions", &self.question_count)
            .field("failed", &self.failed_count)
            .finish()
    }
}

impl VerreStatusSummary {
    pub fn active(threads: Vec<VerreThreadSnapshot>) -> Self {
        let mut result = Self::default();
        for thread in threads.into_iter().filter(|t| t.visible_root()) {
            if let Some(phase) = thread.phase() {
                result.threads.insert(
                    thread.id,
                    ThreadState {
                        agent: thread.agent_id.label(),
                        phase,
                        running: matches!(thread.status, Status::Running),
                    },
                );
            }
        }
        for state in result.threads.values() {
            result.running_count += usize::from(state.running);
            match state.phase {
                VerreAgentPhase::Running => (),
                VerreAgentPhase::NeedsAttention => result.pending_count += 1,
                VerreAgentPhase::Question => result.question_count += 1,
                VerreAgentPhase::Failed => result.failed_count += 1,
            }
        }
        result
    }

    pub fn needs_notice_since(&self, previous: &Self) -> bool {
        self.threads.iter().any(|(id, state)| {
            state.phase != VerreAgentPhase::Running
                && previous.threads.get(id).map(|old| old.phase) != Some(state.phase)
        })
    }

    /// Actionable states first. Only the fixed agent labels leave this module.
    pub fn groups(&self) -> Vec<(VerreAgentPhase, &'static str, usize)> {
        let mut counts = BTreeMap::new();
        for state in self.threads.values() {
            *counts.entry((state.phase, state.agent)).or_default() += 1;
            if state.running && state.phase != VerreAgentPhase::Running {
                *counts
                    .entry((VerreAgentPhase::Running, state.agent))
                    .or_default() += 1;
            }
        }
        counts
            .into_iter()
            .map(|((phase, name), n)| (phase, name, n))
            .collect()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn thread(id: &str, status: &str, flags: serde_json::Value) -> VerreThreadSnapshot {
        let mut summary = json!({
            "id": id, "agentId": "codex", "status": status, "live": true,
            "title": "private-title", "preview": "private-text", "cwd": "private-dir",
            "parent": null, "archived": false, "internal": false,
            "unseenFailureId": null, "openQuestion": false
        });
        for (key, value) in flags.as_object().unwrap() {
            summary[key] = value.clone();
        }
        serde_json::from_value(summary).unwrap()
    }

    #[test]
    fn active_counts_root_threads_without_guessing_approval_or_collecting_previews() {
        let summary = VerreStatusSummary::active(vec![
            thread("private-running", "running", json!({})),
            thread("private-running", "running", json!({})),
            thread("private-blocked", "awaiting_input", json!({})),
            thread("private-question", "idle", json!({"openQuestion":true})),
            thread(
                "private-error",
                "error",
                json!({"unseenFailureId":"private-failure"}),
            ),
            thread("private-idle", "idle", json!({})),
            thread("private-archived", "running", json!({"archived":true})),
            thread("private-internal", "running", json!({"internal":true})),
            thread(
                "private-child",
                "running",
                json!({"parent":{"id":"private-running"}}),
            ),
        ]);
        assert_eq!(summary.running_count, 1);
        assert_eq!(summary.pending_count, 1);
        assert_eq!(summary.question_count, 1);
        assert_eq!(summary.failed_count, 1);
        assert!(!format!("{summary:?}").contains("private-"));
    }

    #[test]
    fn a_nonblocking_question_stays_actionable_when_its_turn_ends_without_a_second_notice() {
        use VerreAgentPhase::{Failed, NeedsAttention, Question};
        let snapshot = |status| {
            VerreStatusSummary::active(vec![
                thread("asked", status, json!({"openQuestion":true})),
                thread("ambiguous", "awaiting_input", json!({})),
                thread(
                    "failed",
                    "error",
                    json!({"openQuestion":true,"unseenFailureId":"recent"}),
                ),
            ])
        };
        let waiting = snapshot("awaiting_input");
        let idle = snapshot("idle");
        let expected = vec![
            (NeedsAttention, "Codex", 1),
            (Question, "Codex", 1),
            (Failed, "Codex", 1),
        ];
        assert_eq!(waiting.groups(), expected);
        assert_eq!(idle.groups(), expected);
        assert!(!idle.needs_notice_since(&waiting));
    }

    #[test]
    fn a_stale_failure_marker_or_an_already_reviewed_error_is_not_an_actionable_failure() {
        let summary = VerreStatusSummary::active(vec![
            thread("running", "running", json!({"unseenFailureId":"old"})),
            thread("seen", "error", json!({})),
            thread("reviewed", "error", json!({"openQuestion":true})),
        ]);
        assert_eq!(summary.failed_count, 0);
        assert_eq!(summary.question_count, 1);
        assert_eq!(summary.running_count, 1);
    }

    #[test]
    fn alert_only_on_a_new_actionable_phase_even_if_totals_stay_constant() {
        let snapshot = |id, status| VerreStatusSummary::active(vec![thread(id, status, json!({}))]);
        let initial = VerreStatusSummary::default();
        let running = snapshot("a", "running");
        let waiting = snapshot("a", "awaiting_input");
        let other = snapshot("b", "awaiting_input");
        let failed = VerreStatusSummary::active(vec![thread(
            "b",
            "error",
            json!({"unseenFailureId":"new"}),
        )]);
        let question = VerreStatusSummary::active(vec![thread(
            "b",
            "idle",
            json!({"openQuestion":true,"agentId":"unknown-private-agent"}),
        )]);
        assert!(!running.needs_notice_since(&initial));
        assert!(waiting.needs_notice_since(&running));
        assert!(!waiting.needs_notice_since(&waiting));
        assert!(other.needs_notice_since(&waiting));
        assert!(failed.needs_notice_since(&other));
        assert!(question.needs_notice_since(&failed));
        assert!(!initial.needs_notice_since(&failed));
        assert_eq!(
            question.groups(),
            vec![(VerreAgentPhase::Question, "Agent", 1)]
        );
    }
}
