mod model;
mod orphan;
mod recorder;
mod store;
mod summary_txt;
#[cfg(test)]
mod tests;

use std::time::Duration;

pub use model::{
    aggregate_current, classify_session_phase, effective_currents, effective_power_w,
    effective_voltages, format_duration, is_charging_state, is_connected_state, is_domestic_state,
    is_drawing_current, is_immediate_termination_state, is_session_start_state,
    is_valid_session_id, ActiveSession, ActiveSessionSummary, SessionSummary,
};
pub use store::SessionStore;
pub use summary_txt::parse_session_summary_from_txt;

/// Does nothing when `max_sessions <= 0` (unlimited).
pub fn spawn_session_cleanup_task(max_sessions: i64) {
    if max_sessions <= 0 {
        return;
    }

    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(24 * 3600)).await;
            SessionStore::global().enforce_max_sessions(max_sessions);
        }
    });
}
