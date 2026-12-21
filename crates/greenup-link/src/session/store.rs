use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use greenup_driver::logger;

use super::model::{
    aggregate_current, classify_session_phase, effective_currents, effective_power_w,
    is_valid_session_id, ActiveSession, ActiveSessionSummary, SessionSummary,
};
use super::summary_txt::parse_session_summary_from_txt;
use crate::telemetry::Telemetry;

/// Isolated session storage and lifecycle manager.
///
/// Production uses [`SessionStore::global()`], while tests can construct
/// independent instances via [`SessionStore::new_isolated`].
pub struct SessionStore {
    custom_dir: Mutex<Option<PathBuf>>,
    files_enabled: AtomicBool,
    lifetime_energy_lock: Mutex<()>,
    pub(crate) active_sessions: Mutex<[Option<ActiveSession>; 2]>,
    pub(crate) last_closed_sessions: Mutex<[Option<(PathBuf, Instant)>; 2]>,
}

impl Default for SessionStore {
    fn default() -> Self {
        Self::new()
    }
}

impl SessionStore {
    pub fn new() -> Self {
        Self {
            custom_dir: Mutex::new(None),
            files_enabled: AtomicBool::new(true),
            lifetime_energy_lock: Mutex::new(()),
            active_sessions: Mutex::new([None, None]),
            last_closed_sessions: Mutex::new([None, None]),
        }
    }

    pub fn new_isolated(dir: PathBuf, files_enabled: bool) -> Arc<Self> {
        Arc::new(Self {
            custom_dir: Mutex::new(Some(dir)),
            files_enabled: AtomicBool::new(files_enabled),
            lifetime_energy_lock: Mutex::new(()),
            active_sessions: Mutex::new([None, None]),
            last_closed_sessions: Mutex::new([None, None]),
        })
    }

    pub fn global() -> &'static Arc<Self> {
        static GLOBAL_SESSION_STORE: OnceLock<Arc<SessionStore>> = OnceLock::new();
        GLOBAL_SESSION_STORE.get_or_init(|| Arc::new(SessionStore::new()))
    }

    /// Enables or disables writing session CSV/TXT files to disk (`false` when `max_sessions == 0`).
    /// Live in-memory session tracking remains active for Web UI and MQTT telemetry.
    pub fn set_session_files_enabled(&self, enabled: bool) {
        self.files_enabled.store(enabled, Ordering::Relaxed);
    }

    /// Returns true if session file recording to disk is enabled.
    pub fn are_session_files_enabled(&self) -> bool {
        self.files_enabled.load(Ordering::Relaxed)
    }

    /// Overrides the sessions directory (primarily for testing or custom configuration).
    pub fn set_custom_sessions_dir(&self, dir: Option<PathBuf>) {
        *self.custom_dir.lock().unwrap_or_else(|e| e.into_inner()) = dir;
    }

    /// Returns the configured sessions directory path.
    /// Checks custom override, `/opt/greenup-link/sessions`, or local `sessions/`.
    pub fn get_sessions_dir(&self) -> PathBuf {
        if let Some(ref dir) = *self.custom_dir.lock().unwrap_or_else(|e| e.into_inner()) {
            return dir.clone();
        }
        if Path::new("/opt/greenup-link/sessions").exists() {
            return PathBuf::from("/opt/greenup-link/sessions");
        }
        if Path::new("/opt/greenup-link").exists() {
            return PathBuf::from("/opt/greenup-link/sessions");
        }
        PathBuf::from("sessions")
    }

    /// Loads the persisted cumulative lifetime energy (in Wh) for the given side (`1` or `2`).
    /// Returns `0.0` when disk recording is disabled (`max_sessions == 0`).
    /// If `lifetime_energy.json` does not exist yet, scans all saved session summaries (after
    /// reconciling any orphan CSVs), computes totals for both sides, persists the initialized
    /// file atomically when at least one session is found, and returns the requested side's total.
    pub fn load_lifetime_energy_wh(&self, side: u8) -> f64 {
        if !self.are_session_files_enabled() {
            return 0.0;
        }
        let dir = self.get_sessions_dir();
        let path = dir.join(LIFETIME_ENERGY_FILENAME);
        if !path.exists() {
            let _ = self.reconcile_orphan_sessions();
        }
        let _guard = self
            .lifetime_energy_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let store = if path.exists() {
            read_lifetime_energy_store(&path)
        } else {
            let (side_1_wh, side_2_wh, count) = sum_saved_sessions_energy_wh(&dir);
            let store = LifetimeEnergyStore {
                side_1_wh,
                side_2_wh,
            };
            if count > 0 {
                let _ = write_lifetime_energy_store(&dir, &store);
                logger::info(
                    "SESSION",
                    &format!(
                        "Initialized lifetime energy from {} saved session(s): side 1 = {:.2} kWh, side 2 = {:.2} kWh",
                        count,
                        side_1_wh / 1000.0,
                        side_2_wh / 1000.0,
                    ),
                );
            }
            store
        };
        if side == 2 {
            store.side_2_wh
        } else {
            store.side_1_wh
        }
    }

    /// Persists the cumulative lifetime energy (in Wh) for the given side (`1` or `2`) atomically.
    /// Preserves the other side's counter, enforces monotonicity (never decreases on disk),
    /// and is a no-op when disk recording is disabled (`max_sessions == 0`).
    pub fn save_lifetime_energy_wh(&self, side: u8, wh: f64) -> bool {
        self.set_lifetime_energy_wh(side, wh, false)
    }

    /// Sets and persists the cumulative lifetime energy (in Wh) for the given side (`1` or `2`) atomically.
    /// When `force` is `false`, enforces monotonicity (`max(existing, wh)`); when `force` is `true`,
    /// overwrites the stored counter directly (allowing decreases or resets to `0.0`).
    /// Preserves the other side's counter and is a no-op returning `false` when disk recording is disabled (`max_sessions == 0`).
    pub fn set_lifetime_energy_wh(&self, side: u8, wh: f64, force: bool) -> bool {
        if !self.are_session_files_enabled() || !wh.is_finite() || wh < 0.0 {
            return false;
        }
        let _guard = self
            .lifetime_energy_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = self.get_sessions_dir();
        let path = dir.join(LIFETIME_ENERGY_FILENAME);
        let mut store = read_lifetime_energy_store(&path);
        if side == 2 {
            store.side_2_wh = if force { wh } else { store.side_2_wh.max(wh) };
        } else {
            store.side_1_wh = if force { wh } else { store.side_1_wh.max(wh) };
        }

        write_lifetime_energy_store(&dir, &store)
    }
}

pub(super) fn side_to_idx(side: u8) -> usize {
    if side == 2 {
        1
    } else {
        0
    }
}

pub(super) const LIFETIME_ENERGY_FILENAME: &str = "lifetime_energy.json";

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
struct LifetimeEnergyStore {
    #[serde(default)]
    side_1_wh: f64,
    #[serde(default)]
    side_2_wh: f64,
}

fn write_lifetime_energy_store(dir: &Path, store: &LifetimeEnergyStore) -> bool {
    if let Err(e) = fs::create_dir_all(dir) {
        logger::warn(
            "SESSION",
            &format!(
                "Failed to create sessions dir '{}' for lifetime energy: {}",
                dir.display(),
                e
            ),
        );
        return false;
    }

    let path = dir.join(LIFETIME_ENERGY_FILENAME);
    let Ok(payload) = serde_json::to_string_pretty(store) else {
        return false;
    };

    let tmp_path = dir.join(format!("{}.tmp", LIFETIME_ENERGY_FILENAME));
    if let Err(e) = fs::write(&tmp_path, payload.as_bytes()) {
        logger::warn(
            "SESSION",
            &format!(
                "Failed to write temp lifetime energy file '{}': {}",
                tmp_path.display(),
                e
            ),
        );
        return false;
    }
    if let Err(e) = fs::rename(&tmp_path, &path) {
        logger::warn(
            "SESSION",
            &format!(
                "Failed to rename '{}' -> '{}': {}",
                tmp_path.display(),
                path.display(),
                e
            ),
        );
        let _ = fs::remove_file(&tmp_path);
        return false;
    }
    true
}

fn sum_saved_sessions_energy_wh(dir: &Path) -> (f64, f64, usize) {
    let mut side_1_wh = 0.0;
    let mut side_2_wh = 0.0;
    let mut count = 0usize;

    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if let Some(file_name) = path.file_name().and_then(|f| f.to_str()) {
                if file_name.starts_with("session_") && file_name.ends_with(".txt") {
                    if let Some(summary) = parse_session_summary_from_txt(&path) {
                        count += 1;
                        if summary.total_energy_kwh.is_finite() && summary.total_energy_kwh > 0.0 {
                            let wh = summary.total_energy_kwh * 1000.0;
                            if summary.side == 2 {
                                side_2_wh += wh;
                            } else {
                                side_1_wh += wh;
                            }
                        }
                    }
                }
            }
        }
    }

    let side_1_wh = (side_1_wh * 10.0).round() / 10.0;
    let side_2_wh = (side_2_wh * 10.0).round() / 10.0;
    (side_1_wh, side_2_wh, count)
}

fn read_lifetime_energy_store(path: &Path) -> LifetimeEnergyStore {
    let Ok(raw) = fs::read_to_string(path) else {
        return LifetimeEnergyStore::default();
    };
    match serde_json::from_str::<LifetimeEnergyStore>(&raw) {
        Ok(mut store) => {
            if !store.side_1_wh.is_finite() || store.side_1_wh < 0.0 {
                store.side_1_wh = 0.0;
            }
            if !store.side_2_wh.is_finite() || store.side_2_wh < 0.0 {
                store.side_2_wh = 0.0;
            }
            store
        }
        Err(e) => {
            logger::warn(
                "SESSION",
                &format!(
                    "Failed to parse '{}': {} (starting from 0 Wh)",
                    path.display(),
                    e
                ),
            );
            LifetimeEnergyStore::default()
        }
    }
}

impl SessionStore {
    /// Lists all saved sessions from disk, optionally filtered by side.
    pub fn list_saved_sessions_filtered(&self, side_filter: Option<u8>) -> Vec<SessionSummary> {
        let mut summaries = self.list_saved_sessions();
        if let Some(filter) = side_filter {
            summaries.retain(|s| s.side == filter);
        }
        summaries
    }

    /// Lists all saved sessions from disk, sorted in reverse chronological order (newest first).
    pub fn list_saved_sessions(&self) -> Vec<SessionSummary> {
        let _ = self.reconcile_orphan_sessions();
        let sessions_dir = self.get_sessions_dir();
        let mut summaries = Vec::new();

        if let Ok(entries) = fs::read_dir(&sessions_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if let Some(file_name) = path.file_name().and_then(|f| f.to_str()) {
                    if file_name.starts_with("session_") && file_name.ends_with(".txt") {
                        if let Some(summary) = parse_session_summary_from_txt(&path) {
                            summaries.push(summary);
                        }
                    }
                }
            }
        }

        summaries.sort_by(|a, b| {
            b.start_time
                .cmp(&a.start_time)
                .then_with(|| b.id.cmp(&a.id))
        });
        summaries
    }

    /// Returns live summary metrics of the currently active session on the given side, if any.
    pub fn get_active_session_summary_for_side(
        &self,
        side: u8,
        tel: &Telemetry,
    ) -> Option<ActiveSessionSummary> {
        let idx = side_to_idx(side);
        let lock = self
            .active_sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        lock[idx].as_ref().map(|s| {
            let elapsed = s.start_instant.elapsed().as_secs();
            let charging = s.active_charging_duration_secs_f64.round() as u64;
            let energy_kwh = s.get_total_energy_kwh(tel);

            let currents = effective_currents(tel);
            let live_power = effective_power_w(tel);

            let avg_power = if charging > 0 && energy_kwh > 0.0 {
                ((energy_kwh * 1000.0) / (charging as f64 / 3600.0)) as f32
            } else {
                0.0
            };
            let avg_current = if s.active_charging_duration_secs_f64 > 0.0 {
                (s.cumulative_current_a_secs / s.active_charging_duration_secs_f64) as f32
            } else {
                0.0
            };

            let plug_type_str = if s.plug_type.is_empty() {
                "Type 2"
            } else {
                &s.plug_type
            };
            let phase_str = classify_session_phase(plug_type_str, s.active_phases_seen, &s.phase);
            let max_currents_a = if phase_str != "1-phase" {
                Some(s.max_currents)
            } else {
                None
            };
            let avg_currents_a = if phase_str != "1-phase"
                && s.active_charging_duration_secs_f64 > 0.0
            {
                Some([
                    (s.cumulative_currents_a_secs[0] / s.active_charging_duration_secs_f64) as f32,
                    (s.cumulative_currents_a_secs[1] / s.active_charging_duration_secs_f64) as f32,
                    (s.cumulative_currents_a_secs[2] / s.active_charging_duration_secs_f64) as f32,
                ])
            } else {
                None
            };

            ActiveSessionSummary {
                session_id: s.session_id.clone(),
                side: s.side,
                start_time: s.start_time.format("%Y-%m-%d %H:%M:%S").to_string(),
                elapsed_seconds: elapsed,
                charging_duration_seconds: charging,
                total_energy_kwh: energy_kwh,
                current_a: aggregate_current(currents),
                power_w: live_power,
                max_current_a: s.max_current,
                avg_current_a: avg_current,
                max_currents_a,
                avg_currents_a,
                max_power_w: s.max_power,
                avg_power_w: avg_power,
                state: tel.greenup_state.clone(),
                iec_state: tel.iec_state.clone(),
                phase: phase_str.to_string(),
                plug_type: plug_type_str.to_string(),
                has_csv: s.csv_writer.is_some(),
            }
        })
    }

    /// Returns live summary metrics of the currently active session on Side 1 (backward compatible).
    pub fn get_active_session_summary(&self, tel: &Telemetry) -> Option<ActiveSessionSummary> {
        self.get_active_session_summary_for_side(1, tel)
    }

    /// Deletes the session files (`.csv` and `.txt`) for the given session ID.
    /// Returns `Ok(true)` if files were removed, `Ok(false)` if session didn't exist,
    /// or `Err(...)` if the session is currently active or ID is invalid.
    pub fn delete_session(&self, session_id: &str) -> Result<bool, &'static str> {
        if session_id.eq_ignore_ascii_case("active") {
            return Err("Cannot delete currently active charging session");
        }

        if !is_valid_session_id(session_id) {
            return Err("Invalid session ID");
        }

        let sessions_dir = self.get_sessions_dir();
        let csv_path = sessions_dir.join(format!("{}.csv", session_id));
        let txt_path = sessions_dir.join(format!("{}.txt", session_id));

        // Acquire lock on active_sessions to prevent race condition with active recording
        {
            let active_lock = self
                .active_sessions
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            for active_opt in active_lock.iter() {
                if let Some(ref active) = *active_opt {
                    if active.session_id == session_id {
                        return Err("Cannot delete currently active charging session");
                    }
                    if csv_path == active.csv_path || txt_path == active.txt_path {
                        return Err("Cannot delete currently active charging session");
                    }
                }
            }
        }

        let mut deleted = false;
        if csv_path.exists() {
            if let Err(e) = fs::remove_file(&csv_path) {
                logger::error(
                    "SESSION",
                    &format!("Failed to delete CSV {:?}: {}", csv_path, e),
                );
            } else {
                deleted = true;
            }
        }

        if txt_path.exists() {
            if let Err(e) = fs::remove_file(&txt_path) {
                logger::error(
                    "SESSION",
                    &format!("Failed to delete TXT {:?}: {}", txt_path, e),
                );
            } else {
                deleted = true;
            }
        }

        if deleted {
            logger::info(
                "SESSION",
                &format!("Deleted session files for {}", session_id),
            );
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// Deletes the oldest saved sessions when the total number of saved sessions exceeds `max_sessions`.
    /// If `max_sessions <= 0` (e.g. `-1`), all sessions are preserved and nothing is deleted.
    /// Returns the number of deleted sessions.
    pub fn enforce_max_sessions(&self, max_sessions: i64) -> usize {
        if max_sessions <= 0 {
            return 0;
        }

        let limit = max_sessions as usize;
        let sessions = self.list_saved_sessions();
        let total = sessions.len();
        if total <= limit {
            return 0;
        }

        let excess = total - limit;
        let mut deleted = 0usize;

        // `list_saved_sessions()` returns newest first, so iterating in reverse deletes oldest first.
        for summary in sessions.iter().rev().take(excess) {
            logger::warn(
                "SESSION",
                &format!(
                    "Session limit ({}) exceeded ({} saved): deleting oldest session '{}'",
                    limit, total, summary.id
                ),
            );
            match self.delete_session(&summary.id) {
                Ok(true) => deleted += 1,
                Ok(false) => {}
                Err(e) => logger::warn(
                    "SESSION",
                    &format!("Could not delete old session '{}': {}", summary.id, e),
                ),
            }
        }

        deleted
    }
}
