use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// A progress update from any long-running operation. The app forwards these
/// to the UI as events, so they must stay cheap and serializable.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Progress {
    /// Stable id of the operation (download id, install id, ...).
    pub op: String,
    /// Short human-readable stage, e.g. "Extracting", "Linking files".
    pub stage: String,
    pub done: u64,
    /// `None` when the total is unknown.
    pub total: Option<u64>,
    /// Optional current item, e.g. the file being processed.
    pub detail: Option<String>,
}

/// Callback for progress. Implementations must be cheap; callers should
/// throttle to a few updates per second.
pub type ProgressSink = Arc<dyn Fn(Progress) + Send + Sync>;

pub fn noop_sink() -> ProgressSink {
    Arc::new(|_| {})
}
