pub mod alarm_delta;
pub mod local;
pub mod petdex;
pub mod price_delta;
pub mod price_watch;
pub mod reminders;
pub mod schema;
pub mod stock;
pub mod task_delta;
pub mod tasks;
pub mod verre;

pub use petdex::{discover_petdex_packs, PetAction, PetPack, PetdexManifest};
pub use schema::{
    merge_envelopes, AlertDirection, AlertRepeatPolicy, LocalFileSyncTransport, MergeStats,
    PriceReview, PriceSignal, PriceStage, StockAlertRecord, SyncEnvelope, SyncTransport,
    TodoPriority, TodoRecord, TodoSource, TodoStepRecord, SYNC_SCHEMA_VERSION,
};
pub use stock::{extract_candidate_codes, format_price, is_fund_or_etf, normalize_symbol};
pub use verre::{VerreAgentPhase, VerreStatusSummary, VerreThreadSnapshot};
