use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::telemetry::Telemetry;
use greenup_driver::logger;

/// Returns true if the state indicates an immediate session termination
/// (unlatched, fault, power outage, or sleep/production mode).
pub fn is_immediate_termination_state(state: &str) -> bool {
    matches!(state, "L" | "R" | "S" | "T" | "U" | "V" | "X" | "Y" | "Z")
}

/// Returns true if the Legrand state indicates an eligible charging session start state.
/// Sessions can ONLY start in:
/// - Type 2: B (waiting station), C (waiting vehicle), D/E (charging), I/J (suspended with EV plugged)
/// - Domestic 2P+T (Schuko): F (waiting station), G/H (charging)
pub fn is_session_start_state(state: &str) -> bool {
    matches!(state, "B" | "C" | "D" | "E" | "F" | "G" | "H" | "I" | "J")
}

/// Returns true if the state indicates a connected vehicle / plug on the station
/// according to `STATE_MACHINE.md` (active charge, waiting, decelerating, or suspended with cable plugged in).
pub fn is_connected_state(state: &str) -> bool {
    matches!(
        state,
        "B" | "C" | "D" | "E" | "F" | "G" | "H" | "I" | "J" | "K" | "M" | "N" | "O" | "P" | "W"
    )
}

/// Returns true if the Legrand state corresponds to the domestic / Schuko 2P+T socket (F, G, H, O).
pub fn is_domestic_state(state: &str) -> bool {
    matches!(state, "F" | "G" | "H" | "O")
}

/// Returns true if the Legrand state corresponds to active power delivery (Type 2: D/E, Schuko: G/H).
pub fn is_charging_state(state: &str) -> bool {
    matches!(state, "D" | "E" | "G" | "H")
}

/// Formats duration in seconds into a human-readable string (e.g. "2h 10m 18s" or "45m 12s" or "32s").
pub fn format_duration(seconds: u64) -> String {
    let hours = seconds / 3600;
    let minutes = (seconds % 3600) / 60;
    let secs = seconds % 60;
    if hours > 0 {
        format!("{}h {:02}m {:02}s", hours, minutes, secs)
    } else if minutes > 0 {
        format!("{}m {:02}s", minutes, secs)
    } else {
        format!("{}s", secs)
    }
}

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
    /// Returns `0.0` when disk recording is disabled (`max_sessions == 0`) or if no file exists yet.
    pub fn load_lifetime_energy_wh(&self, side: u8) -> f64 {
        if !self.are_session_files_enabled() {
            return 0.0;
        }
        let _guard = self
            .lifetime_energy_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let path = self.get_sessions_dir().join(LIFETIME_ENERGY_FILENAME);
        let store = read_lifetime_energy_store(&path);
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
        if !self.are_session_files_enabled() || !wh.is_finite() || wh < 0.0 {
            return false;
        }
        let _guard = self
            .lifetime_energy_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = self.get_sessions_dir();
        if let Err(e) = fs::create_dir_all(&dir) {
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
        let mut store = read_lifetime_energy_store(&path);
        if side == 2 {
            store.side_2_wh = store.side_2_wh.max(wh);
        } else {
            store.side_1_wh = store.side_1_wh.max(wh);
        }

        let Ok(payload) = serde_json::to_string_pretty(&store) else {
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
}

fn side_to_idx(side: u8) -> usize {
    if side == 2 {
        1
    } else {
        0
    }
}

const LIFETIME_ENERGY_FILENAME: &str = "lifetime_energy.json";

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
struct LifetimeEnergyStore {
    #[serde(default)]
    side_1_wh: f64,
    #[serde(default)]
    side_2_wh: f64,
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

fn default_side() -> u8 {
    1
}

/// Tracks the active charging session and manages adaptive CSV logging.
pub struct ActiveSession {
    pub side: u8,
    pub session_id: String,
    pub start_time: DateTime<Local>,
    pub start_instant: Instant,
    pub last_sample_instant: Option<Instant>,
    pub last_sample_current: f32,
    pub last_sample_state: String,
    pub max_current: f32,
    pub max_power: f32,
    pub cumulative_energy_wh: f64,
    pub active_charging_duration_secs_f64: f64,
    pub cumulative_current_a_secs: f64,
    pub last_tick_instant: Instant,
    pub phase: String,
    pub plug_type: String,
    pub legrand_ticket: Option<String>,
    pub csv_path: PathBuf,
    pub txt_path: PathBuf,
    pub csv_writer: Option<File>,
    pub sample_count: usize,
    pub pending_state_a_since: Option<Instant>,
}

impl ActiveSession {
    /// Determines whether a new sample should be recorded to CSV.
    ///
    /// Adaptive high-fidelity rules:
    /// - Immediate sampling on `State` change.
    /// - 1 sample per second during transitions (measured current variation > 0.8A).
    /// - 1 sample every 60 seconds during steady state (variation <= 0.8A or idle/waiting).
    pub fn should_sample(&self, state: &str, current: f32, now: Instant) -> bool {
        let state_changed = state != self.last_sample_state;
        let current_diff = (current - self.last_sample_current).abs();
        let current_changed = current_diff > 0.8;

        match self.last_sample_instant {
            None => true,
            Some(last) => {
                let elapsed = now.duration_since(last);
                if state_changed {
                    true
                } else if current_changed {
                    elapsed >= Duration::from_millis(900)
                } else {
                    elapsed >= Duration::from_secs(60)
                }
            }
        }
    }

    /// Computes total energy in kWh from the highest available source
    /// (local integration or telemetry totalizer).
    pub fn get_total_energy_kwh(&self, tel: &Telemetry) -> f64 {
        let session_kwh = self.cumulative_energy_wh / 1000.0;
        let tel_kwh = tel.energy as f64 / 1000.0;
        f64::max(session_kwh, tel_kwh)
    }

    /// Records a single CSV data row and flushes to disk.
    pub fn record_sample(
        &mut self,
        tel: &Telemetry,
        now_instant: Instant,
        now_local: DateTime<Local>,
    ) {
        let elapsed_s = now_instant.duration_since(self.start_instant).as_secs();
        let energy_kwh = self.get_total_energy_kwh(tel);
        let effective_voltage = if tel.voltage > 50.0 {
            tel.voltage
        } else {
            230.0
        };
        let sample_power = if tel.power > 0.0 {
            tel.power
        } else if is_charging_state(&tel.greenup_state) {
            effective_voltage * tel.current
        } else {
            0.0
        };

        if let Some(ref mut writer) = self.csv_writer {
            let line = format!(
                "{},{},{},{:.2},{},{:.1},{:.0},{:.3}\n",
                now_local.to_rfc3339(),
                elapsed_s,
                tel.greenup_state,
                tel.current,
                tel.limit_amps,
                effective_voltage,
                sample_power,
                energy_kwh
            );
            if let Err(e) = writer.write_all(line.as_bytes()) {
                logger::error("SESSION", &format!("Failed to write CSV record: {}", e));
            } else {
                let _ = writer.flush();
            }
        }

        self.last_sample_instant = Some(now_instant);
        self.last_sample_current = tel.current;
        self.last_sample_state = tel.greenup_state.clone();
        self.sample_count += 1;
    }
}

impl SessionStore {
    /// Returns true if a charging session is currently active for the given side (1 or 2).
    pub fn is_active_for_side(&self, side: u8) -> bool {
        let idx = side_to_idx(side);
        self.active_sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())[idx]
            .is_some()
    }

    /// Returns true if a charging session is currently active on Side 1 (backward compatible).
    pub fn is_active(&self) -> bool {
        self.is_active_for_side(1)
    }

    /// Returns the current active session ID for the given side, if any.
    pub fn get_active_session_id_for_side(&self, side: u8) -> Option<String> {
        let idx = side_to_idx(side);
        self.active_sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())[idx]
            .as_ref()
            .map(|s| s.session_id.clone())
    }

    /// Returns the current active session ID on Side 1, if any.
    pub fn get_active_session_id(&self) -> Option<String> {
        self.get_active_session_id_for_side(1)
    }

    /// Starts a new session on the specified side when vehicle is plugged in.
    /// A session can ONLY start in states B, C, D, E, F, G, or H.
    pub fn start_session_for_side(&self, side: u8, initial_state: &str, tel: &Telemetry) {
        if !is_session_start_state(initial_state) {
            logger::warn(
            "SESSION",
            &format!(
                "Side {}: Ignoring start_session request in state '{}' (sessions can only start in B, C, D, E, F, G, H)",
                side, initial_state
            ),
        );
            return;
        }

        let idx = side_to_idx(side);
        let mut lock = self
            .active_sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner());

        if lock[idx].is_some() {
            logger::warn(
            "SESSION",
            &format!("Previous session for Side {} was still open, closing it before starting new session", side),
        );
            drop(lock);
            self.end_session_for_side(side, "Previous session superseded by new plug event", tel);
            lock = self
                .active_sessions
                .lock()
                .unwrap_or_else(|e| e.into_inner());
        }

        let sessions_dir = self.get_sessions_dir();
        let files_enabled = self.are_session_files_enabled();

        let now_local = Local::now();
        let now_instant = Instant::now();
        let session_id = format!(
            "session_side{}_{}",
            side,
            now_local.format("%Y-%m-%d_%H-%M-%S")
        );
        let csv_path = sessions_dir.join(format!("{}.csv", session_id));
        let txt_path = sessions_dir.join(format!("{}.txt", session_id));

        let writer = if files_enabled {
            if let Err(e) = fs::create_dir_all(&sessions_dir) {
                logger::error(
                    "SESSION",
                    &format!(
                        "Failed to create sessions directory {:?}: {}",
                        sessions_dir, e
                    ),
                );
                return;
            }

            let mut file_writer = match OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&csv_path)
            {
                Ok(file) => Some(file),
                Err(e) => {
                    logger::error(
                        "SESSION",
                        &format!("Failed to create CSV file {:?}: {}", csv_path, e),
                    );
                    None
                }
            };

            // Write standard CSV header (strictly numerical and time data, no metadata header)
            if let Some(ref mut f) = file_writer {
                let header =
                    "timestamp,elapsed_s,state,current_a,limit_a,voltage_v,power_w,energy_kwh\n";
                let _ = f.write_all(header.as_bytes());
                let _ = f.flush();
            }
            file_writer
        } else {
            None
        };

        if files_enabled {
            logger::info(
                "SESSION",
                &format!(
                    "Started charging session {} on Side {} (initial state: {})",
                    session_id, side, initial_state
                ),
            );
        } else {
            logger::info(
            "SESSION",
            &format!(
                "Started in-memory charging session {} on Side {} (initial state: {}, file recording disabled)",
                session_id, side, initial_state
            ),
        );
        }

        let initial_plug_type = if is_domestic_state(initial_state) {
            "Schuko"
        } else {
            "Type 2"
        };

        let mut session = ActiveSession {
            side,
            session_id,
            start_time: now_local,
            start_instant: now_instant,
            last_sample_instant: None,
            last_sample_current: tel.current,
            last_sample_state: initial_state.to_string(),
            max_current: tel.current,
            max_power: tel.power,
            cumulative_energy_wh: 0.0,
            active_charging_duration_secs_f64: 0.0,
            cumulative_current_a_secs: 0.0,
            last_tick_instant: now_instant,
            phase: "Mono".to_string(),
            plug_type: initial_plug_type.to_string(),
            legrand_ticket: None,
            csv_path,
            txt_path,
            csv_writer: writer,
            sample_count: 0,
            pending_state_a_since: None,
        };

        // Record initial point (t = 0)
        session.record_sample(tel, now_instant, now_local);

        lock[idx] = Some(session);
    }

    /// Starts a new session on Side 1 (backward compatible).
    pub fn start_session(&self, initial_state: &str, tel: &Telemetry) {
        self.start_session_for_side(1, initial_state, tel);
    }

    /// Called when `State:` changes for the given side while session is active.
    pub fn on_state_change_for_side(&self, side: u8, new_state: &str, tel: &Telemetry) {
        let idx = side_to_idx(side);
        let mut lock = self
            .active_sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(ref mut session) = lock[idx] {
            let now_instant = Instant::now();
            let now_local = Local::now();

            if is_domestic_state(new_state) {
                session.plug_type = "Schuko".to_string();
            }

            // If transitioning away from an active charge state, integrate the remaining fraction
            let was_charging = is_charging_state(&session.last_sample_state);
            if was_charging && session.last_sample_current > 0.05 {
                let dt = now_instant
                    .duration_since(session.last_tick_instant)
                    .as_secs_f64()
                    .min(2.0);
                session.active_charging_duration_secs_f64 += dt;
                session.cumulative_current_a_secs += (session.last_sample_current as f64) * dt;
                let effective_voltage = if tel.voltage > 50.0 {
                    tel.voltage as f64
                } else {
                    230.0
                };
                let phase_mult = if !is_domestic_state(&session.last_sample_state)
                    && matches!(session.phase.as_str(), "Tri" | "3-phase" | "3")
                {
                    3.0
                } else {
                    1.0
                };
                session.cumulative_energy_wh += effective_voltage
                    * (session.last_sample_current as f64)
                    * phase_mult
                    * (dt / 3600.0);
            }
            session.last_tick_instant = now_instant;

            if new_state == "A" {
                if session.pending_state_a_since.is_none() {
                    session.pending_state_a_since = Some(now_instant);
                    logger::info(
                        "SESSION",
                        &format!(
                            "Side {}: Entered State:A, waiting up to 60s before stopping session",
                            side
                        ),
                    );
                }
            } else if let Some(since) = session.pending_state_a_since.take() {
                let elapsed_secs = since.elapsed().as_secs();
                logger::info(
                    "SESSION",
                    &format!(
                        "Side {}: State:A ended after {}s, continuing session in State:{}",
                        side, elapsed_secs, new_state
                    ),
                );
            }

            session.record_sample(tel, now_instant, now_local);
            session.last_sample_state = new_state.to_string();
        }
    }

    /// Called when `State:` changes on Side 1 (backward compatible).
    pub fn on_state_change(&self, new_state: &str, tel: &Telemetry) {
        self.on_state_change_for_side(1, new_state, tel);
    }

    /// Checks if an active session on the given side has been in State A for more than 60 seconds.
    pub fn check_state_a_timeout_for_side(&self, side: u8, tel: &Telemetry) -> bool {
        let idx = side_to_idx(side);
        let should_terminate = {
            let lock = self
                .active_sessions
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(ref session) = lock[idx] {
                if let Some(since) = session.pending_state_a_since {
                    since.elapsed() >= Duration::from_secs(60)
                } else {
                    false
                }
            } else {
                false
            }
        };

        if should_terminate {
            logger::info(
                "SESSION",
                &format!(
                    "Side {}: State:A persisted for > 60s, stopping session",
                    side
                ),
            );
            self.end_session_for_side(side, "Session stopped (State: A > 60s)", tel);
            true
        } else {
            false
        }
    }

    /// Checks if an active session on Side 1 has been in State A for > 60s (backward compatible).
    pub fn check_state_a_timeout(&self, tel: &Telemetry) -> bool {
        self.check_state_a_timeout_for_side(1, tel)
    }

    /// Called on every telemetry tick for the given side to update metrics and write samples adaptively.
    pub fn on_telemetry_tick_for_side(&self, side: u8, tel: &Telemetry) {
        if self.check_state_a_timeout_for_side(side, tel) {
            return;
        }

        let idx = side_to_idx(side);
        let mut lock = self
            .active_sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(ref mut session) = lock[idx] {
            let now_instant = Instant::now();
            let now_local = Local::now();

            // 1. Durations and energy integration
            let dt = now_instant
                .duration_since(session.last_tick_instant)
                .as_secs_f64();
            session.last_tick_instant = now_instant;
            let dt = dt.min(2.0);

            if is_domestic_state(&tel.greenup_state) {
                session.plug_type = "Schuko".to_string();
            }

            let is_charging = is_charging_state(&tel.greenup_state);
            let effective_voltage = if tel.voltage > 50.0 {
                tel.voltage
            } else {
                230.0
            };
            let live_power = if tel.power > 0.0 {
                tel.power
            } else if is_charging {
                effective_voltage * tel.current
            } else {
                0.0
            };

            if is_charging && tel.current > 0.05 {
                session.active_charging_duration_secs_f64 += dt;
                session.cumulative_current_a_secs += (tel.current as f64) * dt;
                let wh = (live_power as f64) * (dt / 3600.0);
                session.cumulative_energy_wh += wh;
            }

            // 2. Track peak metrics
            if tel.current > session.max_current {
                session.max_current = tel.current;
            }
            if live_power > session.max_power {
                session.max_power = live_power;
            }

            // 3. Adaptive sampling check
            if session.should_sample(&tel.greenup_state, tel.current, now_instant) {
                session.record_sample(tel, now_instant, now_local);
            }
        }
    }

    /// Called on every telemetry tick on Side 1 (backward compatible).
    pub fn on_telemetry_tick(&self, tel: &Telemetry) {
        self.on_telemetry_tick_for_side(1, tel);
    }

    /// Updates the detected electrical phase ("Mono" or "Tri") for the given side.
    pub fn update_phase_for_side(&self, side: u8, phase: &str) {
        let idx = side_to_idx(side);
        let mut lock = self
            .active_sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(ref mut session) = lock[idx] {
            session.phase = phase.to_string();
        }
    }

    /// Updates the detected electrical phase on Side 1 (backward compatible).
    pub fn update_phase(&self, phase: &str) {
        self.update_phase_for_side(1, phase);
    }

    /// Records a raw Legrand session ticket for the given side (`WT:...:CT:...:EVplug:...`).
    pub fn record_ticket_for_side(&self, side: u8, ticket: &str) {
        let idx = side_to_idx(side);
        let mut lock = self
            .active_sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(ref mut session) = lock[idx] {
            session.legrand_ticket = Some(ticket.to_string());
        } else {
            // Late arrival tolerance: check if a session closed on this side in the last 10 seconds
            let closed = self
                .last_closed_sessions
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some((ref path, instant)) = closed[idx] {
                if instant.elapsed() < Duration::from_secs(10) && path.exists() {
                    if let Ok(content) = fs::read_to_string(path) {
                        if content.contains("N/A (Ticket not emitted)") {
                            let updated = content.replace("N/A (Ticket not emitted)", ticket);
                            let _ = fs::write(path, updated);
                            logger::info(
                                "SESSION",
                                &format!("Attached late Legrand ticket to {:?}", path),
                            );
                        }
                    }
                }
            }
        }
    }

    /// Records a raw Legrand session ticket on Side 1 (backward compatible).
    pub fn record_ticket(&self, ticket: &str) {
        self.record_ticket_for_side(1, ticket);
    }

    /// Ends the active session on the specified side and creates the companion TXT summary.
    /// If no charge actually took place (< 0.02 kWh and < 15s charge), discards the session files.
    pub fn end_session_for_side(&self, side: u8, reason: &str, tel: &Telemetry) {
        let idx = side_to_idx(side);
        let mut session = match self
            .active_sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())[idx]
            .take()
        {
            Some(s) => s,
            None => return,
        };

        let now_instant = Instant::now();
        let now_local = Local::now();
        let final_energy_kwh = session.get_total_energy_kwh(tel);

        // Record final data point
        session.record_sample(tel, now_instant, now_local);

        // Flush and close CSV file
        if let Some(mut writer) = session.csv_writer.take() {
            let _ = writer.flush();
        }

        let active_duration_secs = session.active_charging_duration_secs_f64.round() as u64;
        let total_duration_secs = now_instant.duration_since(session.start_instant).as_secs();

        if !self.are_session_files_enabled() {
            logger::info(
                "SESSION",
                &format!(
                    "Ended in-memory charging session {} ({:.3} kWh, {}) — file recording disabled",
                    session.session_id,
                    final_energy_kwh,
                    format_duration(total_duration_secs)
                ),
            );
            return;
        }

        // Check discard threshold (< 0.02 kWh and < 15s active charge)
        let is_negligible = final_energy_kwh < 0.02 && active_duration_secs < 15;

        if is_negligible {
            if session.csv_path.exists() {
                let _ = fs::remove_file(&session.csv_path);
            }
            logger::info(
                "SESSION",
                &format!(
                    "Discarded negligible charging session {} (< 0.02 kWh and < 15s charge)",
                    session.session_id
                ),
            );
            return;
        }

        let idle_duration_secs = total_duration_secs.saturating_sub(active_duration_secs);

        let plug_type_str = if session.plug_type.is_empty() {
            "Type 2"
        } else {
            &session.plug_type
        };

        let phase_str = if plug_type_str == "Domestique" || plug_type_str == "Schuko" {
            "1-phase"
        } else {
            match session.phase.as_str() {
                "3-phase" | "Tri" | "3" => "3-phase",
                _ => "1-phase",
            }
        };

        let avg_active_power_w = if active_duration_secs > 0 && final_energy_kwh > 0.0 {
            (final_energy_kwh * 1000.0) / (active_duration_secs as f64 / 3600.0)
        } else {
            0.0
        };

        let avg_active_current_a =
            if active_duration_secs > 0 && session.cumulative_current_a_secs > 0.0 {
                (session.cumulative_current_a_secs / active_duration_secs as f64) as f32
            } else {
                0.0
            };

        let ticket_str = session
            .legrand_ticket
            .as_deref()
            .unwrap_or("N/A (Ticket not emitted)");
        let side_label = if session.side == 2 {
            "Side 2 (Left)"
        } else {
            "Side 1 (Right)"
        };

        let summary_content = format!(
            "================================================================================
GREENUP-LINK CHARGING SESSION SUMMARY
================================================================================
Session ID:           {}
Charge Point:         {}
Start Time:           {}
End Time:             {}
Termination Reason:   {}

--------------------------------------------------------------------------------
DURATIONS
--------------------------------------------------------------------------------
Total Connected:      {} ({} s)
Active Charging:      {} ({} s)
Idle / Waiting:       {} ({} s)

--------------------------------------------------------------------------------
ENERGY & ELECTRICAL METRICS
--------------------------------------------------------------------------------
Total Energy:         {:.3} kWh
Phase Detection:      {}
Plug Type:            {}
Max Current:          {:.2} A
Average Current:      {:.2} A
Max Power:            {:.0} W
Average Active Power: {:.0} W

--------------------------------------------------------------------------------
RAW LEGRAND TICKET
--------------------------------------------------------------------------------
{}
================================================================================
",
            session.session_id,
            side_label,
            session.start_time.format("%Y-%m-%d %H:%M:%S"),
            now_local.format("%Y-%m-%d %H:%M:%S"),
            reason,
            format_duration(total_duration_secs),
            total_duration_secs,
            format_duration(active_duration_secs),
            active_duration_secs,
            format_duration(idle_duration_secs),
            idle_duration_secs,
            final_energy_kwh,
            phase_str,
            plug_type_str,
            session.max_current,
            avg_active_current_a,
            session.max_power,
            avg_active_power_w,
            ticket_str
        );

        if let Err(e) = fs::write(&session.txt_path, summary_content) {
            logger::error(
                "SESSION",
                &format!(
                    "Failed to write session summary TXT {:?}: {}",
                    session.txt_path, e
                ),
            );
        } else {
            logger::info(
                "SESSION",
                &format!(
                    "Saved charging session {} ({:.3} kWh, {})",
                    session.session_id,
                    final_energy_kwh,
                    format_duration(total_duration_secs)
                ),
            );
            self.last_closed_sessions
                .lock()
                .unwrap_or_else(|e| e.into_inner())[idx] =
                Some((session.txt_path.clone(), Instant::now()));
        }
    }

    /// Ends the active session on Side 1 (backward compatible).
    pub fn end_session(&self, reason: &str, tel: &Telemetry) {
        self.end_session_for_side(1, reason, tel);
    }

    /// Closes all active sessions gracefully with a specific reason.
    pub fn close_all_active_sessions_with_reason(&self, reason: &str, tel: &Telemetry) {
        for side in [1, 2] {
            if self.is_active_for_side(side) {
                self.end_session_for_side(side, reason, tel);
            }
        }
    }

    /// Closes all active sessions gracefully across all available charge points of the station.
    pub fn close_all_active_sessions(
        &self,
        reason: &str,
        station: &crate::station::StationManager,
    ) {
        for side in station.available_points() {
            if self.is_active_for_side(side) {
                let point = station.get_point(Some(side));
                let tel = point
                    .telemetry
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                logger::info(
                    "SESSION",
                    &format!("Closing active session on Side {} ({})", side, reason),
                );
                self.end_session_for_side(side, reason, &tel);
            }
        }
    }
}

/// Validates session identifier to prevent path traversal or malformed requests.
pub fn is_valid_session_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && !id.eq_ignore_ascii_case("active")
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn default_plug_type() -> String {
    "Type 2".to_string()
}

/// Structured summary of a saved session.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct SessionSummary {
    pub id: String,
    #[serde(default = "default_side")]
    pub side: u8,
    pub start_time: String,
    pub end_time: String,
    pub termination_reason: String,
    pub total_duration_seconds: u64,
    pub charging_duration_seconds: u64,
    pub idle_duration_seconds: u64,
    pub total_energy_kwh: f64,
    pub phase: String,
    #[serde(default = "default_plug_type")]
    pub plug_type: String,
    pub max_current_a: f32,
    #[serde(default)]
    pub avg_current_a: f32,
    pub max_power_w: f32,
    pub avg_power_w: f32,
    pub has_csv: bool,
    pub has_txt: bool,
    pub csv_size_bytes: u64,
}

/// Structured summary of an ongoing active session.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ActiveSessionSummary {
    pub session_id: String,
    #[serde(default = "default_side")]
    pub side: u8,
    pub start_time: String,
    pub elapsed_seconds: u64,
    pub charging_duration_seconds: u64,
    pub total_energy_kwh: f64,
    pub current_a: f32,
    pub power_w: f32,
    pub max_current_a: f32,
    #[serde(default)]
    pub avg_current_a: f32,
    pub max_power_w: f32,
    #[serde(default)]
    pub avg_power_w: f32,
    pub state: String,
    #[serde(default)]
    pub iec_state: Option<String>,
    pub phase: String,
    #[serde(default = "default_plug_type")]
    pub plug_type: String,
    #[serde(default)]
    pub has_csv: bool,
}

fn extract_seconds_in_parens(s: &str) -> u64 {
    if let Some(open) = s.rfind('(') {
        if let Some(close) = s[open..].find('s') {
            let num_str = s[open + 1..open + close].trim();
            return num_str.parse::<u64>().unwrap_or(0);
        }
    }
    0
}

fn extract_first_float(s: &str) -> f64 {
    let mut num_str = String::new();
    for c in s.chars() {
        if c.is_ascii_digit() || c == '.' {
            num_str.push(c);
        } else if !num_str.is_empty() {
            break;
        }
    }
    num_str.parse::<f64>().unwrap_or(0.0)
}

/// Parses a companion `.txt` summary file into a structured `SessionSummary`.
pub fn parse_session_summary_from_txt(txt_path: &Path) -> Option<SessionSummary> {
    let content = fs::read_to_string(txt_path).ok()?;
    let mut id = String::new();
    let mut side = 1u8;
    let mut start_time = String::new();
    let mut end_time = String::new();
    let mut termination_reason = String::new();
    let mut total_duration_seconds = 0;
    let mut charging_duration_seconds = 0;
    let mut idle_duration_seconds = 0;
    let mut total_energy_kwh = 0.0;
    let mut phase = "1-phase".to_string();
    let mut plug_type = "Type 2".to_string();
    let mut max_current_a = 0.0f32;
    let mut avg_current_a = 0.0f32;
    let mut max_power_w = 0.0f32;
    let mut avg_power_w = 0.0f32;

    for line in content.lines() {
        if let Some((key, val)) = line.split_once(':') {
            let key = key.trim();
            let val = val.trim();
            match key {
                "Session ID" => id = val.to_string(),
                "Charge Point" | "Point de charge" => {
                    if val.contains('2') {
                        side = 2;
                    } else {
                        side = 1;
                    }
                }
                "Start Time" => start_time = val.to_string(),
                "End Time" => end_time = val.to_string(),
                "Termination Reason" => termination_reason = val.to_string(),
                "Total Connected" => total_duration_seconds = extract_seconds_in_parens(val),
                "Active Charging" => charging_duration_seconds = extract_seconds_in_parens(val),
                "Idle / Waiting" => idle_duration_seconds = extract_seconds_in_parens(val),
                "Total Energy" => total_energy_kwh = extract_first_float(val),
                "Phase Detection" => {
                    let p = val.to_lowercase();
                    phase = if p.contains('3') {
                        "3-phase".to_string()
                    } else {
                        "1-phase".to_string()
                    };
                }
                "Plug Type" | "Type de prise" => plug_type = val.to_string(),
                "Max Current" => max_current_a = extract_first_float(val) as f32,
                "Average Current" | "Courant moyen" => {
                    avg_current_a = extract_first_float(val) as f32
                }
                "Max Power" => max_power_w = extract_first_float(val) as f32,
                "Average Active Power" => avg_power_w = extract_first_float(val) as f32,
                _ => {}
            }
        }
    }

    if id.is_empty() {
        if let Some(stem) = txt_path.file_stem().and_then(|s| s.to_str()) {
            id = stem.to_string();
        }
    }

    // Secondary fallback for side detection if not parsed from TXT
    if side == 1 && (id.contains("_side2_") || id.starts_with("session_side2_")) {
        side = 2;
    }

    let parent = txt_path.parent().unwrap_or_else(|| Path::new("."));
    let csv_path = parent.join(format!("{}.csv", id));
    let has_csv = csv_path.exists();
    let csv_size_bytes = if has_csv {
        fs::metadata(&csv_path).map(|m| m.len()).unwrap_or(0)
    } else {
        0
    };

    Some(SessionSummary {
        id,
        side,
        start_time,
        end_time,
        termination_reason,
        total_duration_seconds,
        charging_duration_seconds,
        idle_duration_seconds,
        total_energy_kwh,
        phase,
        plug_type,
        max_current_a,
        avg_current_a,
        max_power_w,
        avg_power_w,
        has_csv,
        has_txt: true,
        csv_size_bytes,
    })
}

struct CsvSample {
    timestamp_str: String,
    elapsed_s: u64,
    state: String,
    current_a: f32,
    #[allow(dead_code)]
    limit_a: u32,
    #[allow(dead_code)]
    voltage_v: f32,
    power_w: f32,
    energy_kwh: f64,
}

fn parse_csv_line(line: &str) -> Option<CsvSample> {
    let parts: Vec<&str> = line.split(',').map(|s| s.trim()).collect();
    if parts.len() < 8 {
        return None;
    }
    let timestamp_str = parts[0].to_string();
    let elapsed_s = parts[1].parse::<u64>().ok()?;
    let state = parts[2].to_string();
    let current_a = parts[3].parse::<f32>().ok()?;
    let limit_a = parts[4].parse::<u32>().unwrap_or(0);
    let voltage_v = parts[5].parse::<f32>().unwrap_or(230.0);
    let power_w = parts[6].parse::<f32>().unwrap_or(0.0);
    let energy_kwh = parts[7].parse::<f64>().ok()?;

    Some(CsvSample {
        timestamp_str,
        elapsed_s,
        state,
        current_a,
        limit_a,
        voltage_v,
        power_w,
        energy_kwh,
    })
}

fn format_csv_timestamp_for_summary(
    raw_ts: &str,
    session_id: &str,
    fallback_offset_s: u64,
) -> String {
    if let Ok(dt) = DateTime::parse_from_rfc3339(raw_ts) {
        return dt.format("%Y-%m-%d %H:%M:%S").to_string();
    }
    if let Ok(naive) = chrono::NaiveDateTime::parse_from_str(raw_ts, "%Y-%m-%d %H:%M:%S") {
        return naive.format("%Y-%m-%d %H:%M:%S").to_string();
    }
    // Fallback: extract date and time from session_id (e.g. session_side1_2026-11-05_14-30-00)
    let parts: Vec<&str> = session_id.split('_').collect();
    for i in 0..parts.len() {
        if parts[i].len() == 10 && parts[i].chars().filter(|c| *c == '-').count() == 2 {
            let date_part = parts[i];
            if i + 1 < parts.len() {
                let time_part = parts[i + 1].replace('-', ":");
                let combined = format!("{} {}", date_part, time_part);
                if let Ok(naive) =
                    chrono::NaiveDateTime::parse_from_str(&combined, "%Y-%m-%d %H:%M:%S")
                {
                    let final_dt = naive + chrono::Duration::seconds(fallback_offset_s as i64);
                    return final_dt.format("%Y-%m-%d %H:%M:%S").to_string();
                }
                return combined;
            }
        }
    }
    raw_ts.to_string()
}

/// Scans the sessions directory for orphan CSV files (sessions interrupted without a companion `.txt` summary).
/// - If the CSV is empty, unparseable, or negligible (< 0.02 kWh and < 15s charge), discards it.
/// - If the CSV contains a valid charge, recalculates metrics and generates the companion `.txt` summary
///   with termination reason "Session interrupted (unexpected stop / power loss)".
///
impl SessionStore {
    /// Scans the sessions directory for orphan CSV files that do not have a companion TXT file
    /// and are not currently active, and synthesizes their missing TXT summary cleanly.
    /// Returns the number of orphan sessions successfully recovered.
    pub fn reconcile_orphan_sessions(&self) -> usize {
        if !self.are_session_files_enabled() {
            return 0;
        }
        let sessions_dir = self.get_sessions_dir();
        if !sessions_dir.exists() {
            return 0;
        }

        let active_csv_paths: Vec<PathBuf> = {
            let lock = self
                .active_sessions
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            lock.iter()
                .filter_map(|s| s.as_ref().map(|sess| sess.csv_path.clone()))
                .collect()
        };

        let entries = match fs::read_dir(&sessions_dir) {
            Ok(e) => e,
            Err(e) => {
                logger::error(
                    "SESSION",
                    &format!("Failed to read sessions dir {:?}: {}", sessions_dir, e),
                );
                return 0;
            }
        };

        let mut recovered_count = 0;

        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("csv") {
                continue;
            }
            let file_name = match path.file_name().and_then(|f| f.to_str()) {
                Some(f) => f,
                None => continue,
            };
            if !file_name.starts_with("session_") {
                continue;
            }

            // Skip currently recording active sessions
            if active_csv_paths.contains(&path) {
                continue;
            }

            let txt_path = path.with_extension("txt");
            if txt_path.exists() {
                // Already has companion TXT
                continue;
            }

            let session_id = match path.file_stem().and_then(|s| s.to_str()) {
                Some(s) => s.to_string(),
                None => continue,
            };

            let content = match fs::read_to_string(&path) {
                Ok(c) => c,
                Err(e) => {
                    logger::warn(
                        "SESSION",
                        &format!("Could not read orphan session CSV {:?}: {}", path, e),
                    );
                    continue;
                }
            };

            let mut samples = Vec::new();
            for line in content.lines() {
                let trimmed = line.trim();
                if trimmed.is_empty() || trimmed.starts_with("timestamp") {
                    continue;
                }
                if let Some(sample) = parse_csv_line(trimmed) {
                    samples.push(sample);
                }
            }

            if samples.is_empty() {
                logger::info(
                    "SESSION",
                    &format!(
                        "Discarded empty or corrupt orphan session CSV: {}",
                        file_name
                    ),
                );
                let _ = fs::remove_file(&path);
                continue;
            }

            let first_sample = &samples[0];
            let last_sample = &samples[samples.len() - 1];

            let start_time_str =
                format_csv_timestamp_for_summary(&first_sample.timestamp_str, &session_id, 0);
            let end_time_str = format_csv_timestamp_for_summary(
                &last_sample.timestamp_str,
                &session_id,
                last_sample.elapsed_s,
            );
            let total_duration_secs = last_sample.elapsed_s;

            let mut active_charging_duration_secs = 0u64;
            let mut cumulative_current_a_secs = 0.0f64;
            let mut max_current = 0.0f32;
            let mut max_power = 0.0f32;
            let mut final_energy_kwh = 0.0f64;
            let mut is_domestic = false;

            for i in 0..samples.len() {
                let s = &samples[i];
                if s.current_a > max_current {
                    max_current = s.current_a;
                }
                if s.power_w > max_power {
                    max_power = s.power_w;
                }
                if s.energy_kwh > final_energy_kwh {
                    final_energy_kwh = s.energy_kwh;
                }
                if is_domestic_state(&s.state) {
                    is_domestic = true;
                }

                if is_charging_state(&s.state) && s.current_a > 0.05 {
                    let dt = if i + 1 < samples.len() {
                        samples[i + 1].elapsed_s.saturating_sub(s.elapsed_s)
                    } else {
                        1
                    };
                    active_charging_duration_secs += dt;
                    cumulative_current_a_secs += (s.current_a as f64) * (dt as f64);
                }
            }

            let is_negligible = final_energy_kwh < 0.02 && active_charging_duration_secs < 15;
            if is_negligible {
                logger::info(
                    "SESSION",
                    &format!(
                        "Discarded negligible orphan session {} (< 0.02 kWh and < 15s charge)",
                        session_id
                    ),
                );
                let _ = fs::remove_file(&path);
                continue;
            }

            let idle_duration_secs =
                total_duration_secs.saturating_sub(active_charging_duration_secs);
            let avg_active_current_a =
                if active_charging_duration_secs > 0 && cumulative_current_a_secs > 0.0 {
                    (cumulative_current_a_secs / active_charging_duration_secs as f64) as f32
                } else {
                    0.0
                };
            let avg_active_power_w = if active_charging_duration_secs > 0 && final_energy_kwh > 0.0
            {
                (final_energy_kwh * 1000.0) / (active_charging_duration_secs as f64 / 3600.0)
            } else {
                0.0
            };

            let side = if session_id.contains("_side2_") || session_id.starts_with("session_side2_")
            {
                2
            } else {
                1
            };
            let side_label = if side == 2 {
                "Side 2 (Left)"
            } else {
                "Side 1 (Right)"
            };
            let plug_type_str = if is_domestic { "Schuko" } else { "Type 2" };
            let phase_str = "1-phase";
            let reason = "Session interrupted (unexpected stop / power loss)";
            let ticket_str = "N/A (Ticket not emitted)";

            let summary_content = format!(
                "================================================================================
GREENUP-LINK CHARGING SESSION SUMMARY
================================================================================
Session ID:           {}
Charge Point:         {}
Start Time:           {}
End Time:             {}
Termination Reason:   {}

--------------------------------------------------------------------------------
DURATIONS
--------------------------------------------------------------------------------
Total Connected:      {} ({} s)
Active Charging:      {} ({} s)
Idle / Waiting:       {} ({} s)

--------------------------------------------------------------------------------
ENERGY & ELECTRICAL METRICS
--------------------------------------------------------------------------------
Total Energy:         {:.3} kWh
Phase Detection:      {}
Plug Type:            {}
Max Current:          {:.2} A
Average Current:      {:.2} A
Max Power:            {:.0} W
Average Active Power: {:.0} W

--------------------------------------------------------------------------------
RAW LEGRAND TICKET
--------------------------------------------------------------------------------
{}
================================================================================
",
                session_id,
                side_label,
                start_time_str,
                end_time_str,
                reason,
                format_duration(total_duration_secs),
                total_duration_secs,
                format_duration(active_charging_duration_secs),
                active_charging_duration_secs,
                format_duration(idle_duration_secs),
                idle_duration_secs,
                final_energy_kwh,
                phase_str,
                plug_type_str,
                max_current,
                avg_active_current_a,
                max_power,
                avg_active_power_w,
                ticket_str
            );

            if let Err(e) = fs::write(&txt_path, summary_content) {
                logger::error(
                    "SESSION",
                    &format!(
                        "Failed to write recovered TXT summary {:?}: {}",
                        txt_path, e
                    ),
                );
            } else {
                logger::info(
                "SESSION",
                &format!(
                    "Recovered orphan charging session {} ({:.3} kWh, {}) -> generated companion TXT",
                    session_id,
                    final_energy_kwh,
                    format_duration(total_duration_secs)
                ),
            );
                recovered_count += 1;
            }
        }

        recovered_count
    }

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

            let effective_voltage = if tel.voltage > 50.0 {
                tel.voltage
            } else {
                230.0
            };
            let live_power = if tel.power > 0.0 {
                tel.power
            } else if is_charging_state(&tel.greenup_state) {
                effective_voltage * tel.current
            } else {
                0.0
            };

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

            ActiveSessionSummary {
                session_id: s.session_id.clone(),
                side: s.side,
                start_time: s.start_time.format("%Y-%m-%d %H:%M:%S").to_string(),
                elapsed_seconds: elapsed,
                charging_duration_seconds: charging,
                total_energy_kwh: energy_kwh,
                current_a: tel.current,
                power_w: live_power,
                max_current_a: s.max_current,
                avg_current_a: avg_current,
                max_power_w: s.max_power,
                avg_power_w: avg_power,
                state: tel.greenup_state.clone(),
                iec_state: tel.iec_state.clone(),
                phase: if s.plug_type == "Domestique" || s.plug_type == "Schuko" {
                    "1-phase".to_string()
                } else {
                    match s.phase.as_str() {
                        "3-phase" | "Tri" | "3" => "3-phase".to_string(),
                        _ => "1-phase".to_string(),
                    }
                },
                plug_type: if s.plug_type.is_empty() {
                    "Type 2".to_string()
                } else {
                    s.plug_type.clone()
                },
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

/// Spawns a background task that checks and enforces `max_sessions` every 24 hours.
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(1);

    struct SessionTestGuard {
        dir: PathBuf,
    }

    impl Drop for SessionTestGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    fn setup_test_env() -> (Arc<SessionStore>, PathBuf, SessionTestGuard) {
        let id = TEST_COUNTER.fetch_add(1, Ordering::SeqCst);
        let path = std::env::temp_dir().join(format!(
            "greenup_test_sessions_{}_{}",
            std::process::id(),
            id
        ));
        let _ = fs::create_dir_all(&path);
        let store = SessionStore::new_isolated(path.clone(), true);
        let guard = SessionTestGuard { dir: path.clone() };
        (store, path, guard)
    }

    #[test]
    fn test_format_duration() {
        assert_eq!(format_duration(45), "45s");
        assert_eq!(format_duration(90), "1m 30s");
        assert_eq!(format_duration(3600), "1h 00m 00s");
        assert_eq!(format_duration(7818), "2h 10m 18s");
    }

    #[test]
    fn test_adaptive_sampling_logic() {
        let now = Instant::now();
        let session = ActiveSession {
            side: 1,
            session_id: "test".into(),
            start_time: Local::now(),
            start_instant: now,
            last_sample_instant: Some(now - Duration::from_millis(950)),
            last_sample_current: 16.0,
            last_sample_state: "D".into(),
            max_current: 16.0,
            max_power: 3680.0,
            cumulative_energy_wh: 100.0,
            active_charging_duration_secs_f64: 60.0,
            cumulative_current_a_secs: 960.0,
            last_tick_instant: now,
            phase: "Mono".into(),
            plug_type: "Type 2".into(),
            legrand_ticket: None,
            csv_path: PathBuf::new(),
            txt_path: PathBuf::new(),
            csv_writer: None,
            sample_count: 1,
            pending_state_a_since: None,
        };

        // 1. State change -> immediate sample
        assert!(session.should_sample("B", 16.0, now));

        // 2. Current variation > 0.8A with >= 900ms elapsed -> sample
        assert!(session.should_sample("D", 16.9, now));

        // 3. Current variation <= 0.8A and elapsed < 60s -> DO NOT sample
        assert!(!session.should_sample("D", 16.6, now));

        // 4. Stable current after 60s -> sample
        let now_60s = now + Duration::from_secs(61);
        assert!(session.should_sample("D", 16.1, now_60s));
    }

    #[test]
    fn test_discard_negligible_session() {
        let (store, dir, _guard) = setup_test_env();
        let tel = Telemetry::default();

        store.start_session("B", &tel);
        assert!(store.is_active());

        store.end_session("Stopped without charge", &tel);
        assert!(!store.is_active());

        // Both CSV and TXT must NOT exist
        let entries: Vec<_> = fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).collect();
        assert_eq!(
            entries.len(),
            0,
            "Negligible session should leave no files on disk"
        );
    }

    #[test]
    fn test_valid_session_creates_csv_and_txt() {
        let (store, dir, _guard) = setup_test_env();
        let mut tel = Telemetry {
            greenup_state: "B".into(),
            voltage: 230.0,
            limit_amps: 16,
            ..Default::default()
        };

        store.start_session("B", &tel);
        assert!(store.is_active());

        // State changes to D (charging)
        tel.greenup_state = "D".into();
        tel.current = 16.0;
        tel.power = 3680.0;
        store.on_state_change("D", &tel);

        // Advance charging time and energy
        if let Some(ref mut session) = store.active_sessions.lock().unwrap()[0] {
            session.active_charging_duration_secs_f64 = 120.0;
            session.cumulative_energy_wh = 125.0; // 0.125 kWh > 0.02 kWh
        }

        store.record_ticket("WT:10:1138:50:CT:2:6:37:EVplug:5546.38:0.00:");
        store.update_phase("Mono");

        store.end_session("Session stopped (State: A > 60s)", &tel);
        assert!(!store.is_active());

        let entries: Vec<_> = fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).collect();
        assert_eq!(entries.len(), 2, "Expected 1 CSV and 1 TXT file");

        let csv_entry = entries
            .iter()
            .find(|e| e.path().extension().and_then(|s| s.to_str()) == Some("csv"))
            .unwrap();
        let txt_entry = entries
            .iter()
            .find(|e| e.path().extension().and_then(|s| s.to_str()) == Some("txt"))
            .unwrap();

        let csv_content = fs::read_to_string(csv_entry.path()).unwrap();
        assert!(csv_content.starts_with(
            "timestamp,elapsed_s,state,current_a,limit_a,voltage_v,power_w,energy_kwh"
        ));
        assert!(csv_content.contains(",B,") || csv_content.contains(",D,"));

        let txt_content = fs::read_to_string(txt_entry.path()).unwrap();
        assert!(txt_content.contains("GREENUP-LINK CHARGING SESSION SUMMARY"));
        assert!(txt_content.contains("Side 1 (Right)"));
        assert!(txt_content.contains("0.125 kWh"));
        assert!(txt_content.contains("1-phase"));
        assert!(txt_content.contains("WT:10:1138:50:CT:2:6:37:EVplug:5546.38:0.00:"));
    }

    #[test]
    fn test_dual_side_sessions() {
        let (store, _dir, _guard) = setup_test_env();
        let tel1 = Telemetry {
            greenup_state: "B".into(),
            voltage: 230.0,
            ..Default::default()
        };

        let tel2 = Telemetry {
            greenup_state: "B".into(),
            voltage: 230.0,
            ..Default::default()
        };

        // Start session on both sides simultaneously
        store.start_session_for_side(1, "B", &tel1);
        store.start_session_for_side(2, "B", &tel2);

        assert!(store.is_active_for_side(1));
        assert!(store.is_active_for_side(2));

        // Advance charging on both sides
        if let Some(ref mut s1) = store.active_sessions.lock().unwrap()[0] {
            s1.active_charging_duration_secs_f64 = 60.0;
            s1.cumulative_energy_wh = 100.0;
        }
        if let Some(ref mut s2) = store.active_sessions.lock().unwrap()[1] {
            s2.active_charging_duration_secs_f64 = 90.0;
            s2.cumulative_energy_wh = 200.0;
        }

        store.end_session_for_side(1, "Stopped 1", &tel1);
        store.end_session_for_side(2, "Stopped 2", &tel2);

        assert!(!store.is_active_for_side(1));
        assert!(!store.is_active_for_side(2));

        let sessions = store.list_saved_sessions();
        assert_eq!(sessions.len(), 2);

        let side1_sessions = store.list_saved_sessions_filtered(Some(1));
        let side2_sessions = store.list_saved_sessions_filtered(Some(2));
        assert_eq!(side1_sessions.len(), 1);
        assert_eq!(side2_sessions.len(), 1);
        assert_eq!(side1_sessions[0].side, 1);
        assert_eq!(side2_sessions[0].side, 2);
    }

    #[test]
    fn test_immediate_termination_states() {
        for state in &["L", "R", "S", "T", "U", "V", "X", "Y", "Z"] {
            assert!(
                is_immediate_termination_state(state),
                "State {} should be termination state",
                state
            );
            assert!(
                !is_connected_state(state),
                "State {} should NOT be connected state",
                state
            );
            assert!(
                !is_session_start_state(state),
                "State {} should NOT be session start state",
                state
            );
        }
        for state in &["B", "C", "D", "E", "F", "G", "H", "I", "J"] {
            assert!(
                !is_immediate_termination_state(state),
                "State {} should NOT be termination state",
                state
            );
            assert!(
                is_connected_state(state),
                "State {} should be connected state",
                state
            );
            assert!(
                is_session_start_state(state),
                "State {} should be session start state",
                state
            );
        }
        for state in &["K", "M", "N", "O", "P", "W"] {
            assert!(
                !is_immediate_termination_state(state),
                "State {} should NOT be termination state",
                state
            );
            assert!(
                is_connected_state(state),
                "State {} should be connected state",
                state
            );
            assert!(
                !is_session_start_state(state),
                "State {} must NOT be session start state",
                state
            );
        }
        for state in &["A", "DISCONNECTED"] {
            assert!(
                !is_session_start_state(state),
                "State {} must NOT be session start state",
                state
            );
            assert!(
                !is_connected_state(state),
                "State {} must NOT be connected state",
                state
            );
        }
    }

    #[test]
    fn test_session_cannot_start_in_non_eligible_states() {
        let (store, _dir, _guard) = setup_test_env();
        let tel = Telemetry::default();

        // Must reject starting in State W (transient deceleration)
        store.start_session("W", &tel);
        assert!(!store.is_active(), "Session must not start in State W");

        // Must reject starting in State A
        store.start_session("A", &tel);
        assert!(!store.is_active(), "Session must not start in State A");

        // Must reject starting in State M or K
        store.start_session("M", &tel);
        assert!(!store.is_active(), "Session must not start in State M");
        store.start_session("K", &tel);
        assert!(!store.is_active(), "Session must not start in State K");

        // Must succeed in starting in State B
        store.start_session("B", &tel);
        assert!(store.is_active(), "Session must start in State B");

        store.end_session("Test done", &tel);
    }

    #[test]
    fn test_state_a_grace_period_and_cancellation() {
        let (store, _dir, _guard) = setup_test_env();
        let mut tel = Telemetry {
            greenup_state: "B".into(),
            ..Default::default()
        };

        store.start_session("B", &tel);
        assert!(store.is_active());

        // Vehicle enters State A (temporary interruption)
        tel.greenup_state = "A".into();
        store.on_state_change("A", &tel);
        assert!(
            store.is_active(),
            "Session must remain active during State A grace period"
        );

        if let Some(ref session) = store.active_sessions.lock().unwrap()[0] {
            assert!(
                session.pending_state_a_since.is_some(),
                "State A grace timer should be running"
            );
        }

        // Within grace period (< 60s), state returns to B
        tel.greenup_state = "B".into();
        store.on_state_change("B", &tel);
        assert!(
            store.is_active(),
            "Session must remain active after resuming"
        );

        if let Some(ref session) = store.active_sessions.lock().unwrap()[0] {
            assert!(
                session.pending_state_a_since.is_none(),
                "State A grace timer should be canceled"
            );
        }

        store.end_session("Test cleanup", &tel);
    }

    #[test]
    fn test_state_a_timeout_after_60s() {
        let (store, dir, _guard) = setup_test_env();
        let mut tel = Telemetry {
            greenup_state: "B".into(),
            voltage: 230.0,
            ..Default::default()
        };

        store.start_session("B", &tel);
        assert!(store.is_active());

        // Simulate some charge
        if let Some(ref mut session) = store.active_sessions.lock().unwrap()[0] {
            session.active_charging_duration_secs_f64 = 120.0;
            session.cumulative_energy_wh = 500.0; // 0.5 kWh
        }

        // Enter State A
        tel.greenup_state = "A".into();
        store.on_state_change("A", &tel);
        assert!(store.is_active());

        // Artificially advance State A timer past 60s
        if let Some(ref mut session) = store.active_sessions.lock().unwrap()[0] {
            session.pending_state_a_since = Some(Instant::now() - Duration::from_secs(65));
        }

        // Checking timeout should now terminate session
        assert!(store.check_state_a_timeout(&tel));
        assert!(
            !store.is_active(),
            "Session should be terminated after 60s in State A"
        );

        let entries: Vec<_> = fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).collect();
        assert_eq!(entries.len(), 2, "Expected 1 CSV and 1 TXT file");

        let txt_entry = entries
            .iter()
            .find(|e| e.path().extension().and_then(|s| s.to_str()) == Some("txt"))
            .unwrap();
        let txt_content = fs::read_to_string(txt_entry.path()).unwrap();
        assert!(txt_content.contains("Session stopped (State: A > 60s)"));
    }

    #[test]
    fn test_is_valid_session_id() {
        assert!(is_valid_session_id("session_2026-10-28_18-05-12"));
        assert!(is_valid_session_id("session_side1_2026-10-28_18-05-12"));
        assert!(is_valid_session_id("session_side2_2026-10-28_18-05-12"));
        assert!(is_valid_session_id("session-123_abc"));
        assert!(!is_valid_session_id(""));
        assert!(!is_valid_session_id("active"));
        assert!(!is_valid_session_id("ACTIVE"));
        assert!(!is_valid_session_id("../etc/passwd"));
        assert!(!is_valid_session_id("session/file"));
        assert!(!is_valid_session_id("session\\file"));
    }

    #[test]
    fn test_list_and_delete_sessions() {
        let (store, _dir, _guard) = setup_test_env();
        let tel = Telemetry {
            greenup_state: "B".to_string(),
            iec_state: Some("B".to_string()),
            voltage: 230.0,
            ..Default::default()
        };

        // 1. Create a session
        store.start_session("B", &tel);
        let active = store.get_active_session_summary(&tel);
        assert!(active.is_some());
        let act = active.unwrap();
        assert_eq!(act.state, "B");
        assert_eq!(act.iec_state, Some("B".to_string()));
        let active_id = act.session_id;

        // Trying to delete active session should fail
        assert!(store.delete_session(&active_id).is_err());

        // Accumulate charge and complete session
        if let Some(ref mut session) = store.active_sessions.lock().unwrap()[0] {
            session.active_charging_duration_secs_f64 = 60.0;
            session.cumulative_energy_wh = 100.0;
        }
        store.end_session("Session stopped", &tel);

        // Session now appears in list_saved_sessions
        let sessions = store.list_saved_sessions();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, active_id);
        assert!(sessions[0].has_csv);
        assert!(sessions[0].has_txt);
        assert_eq!(sessions[0].total_energy_kwh, 0.1);

        // Delete session
        assert_eq!(store.delete_session(&active_id), Ok(true));
        assert_eq!(store.list_saved_sessions().len(), 0);

        // Second delete returns Ok(false)
        assert_eq!(store.delete_session(&active_id), Ok(false));
    }

    #[test]
    fn test_idle_state_c_does_not_inflate_charging_duration() {
        let (store, _dir, _guard) = setup_test_env();
        let mut tel = Telemetry {
            greenup_state: "C".into(),
            iec_state: Some("B".into()),
            voltage: 230.0,
            current: 0.0,
            ..Default::default()
        };

        // Start session in State C (EV plugged in, waiting for schedule / off-peak hours)
        store.start_session("C", &tel);

        // Simulate 3 hours passing in State C without any ticks
        if let Some(ref mut session) = store.active_sessions.lock().unwrap()[0] {
            session.start_instant = Instant::now() - Duration::from_secs(10800);
            session.last_tick_instant = Instant::now() - Duration::from_secs(10800);
        }

        // Ticking in State C should NOT increase active charging duration
        store.on_telemetry_tick(&tel);
        let summary = store
            .get_active_session_summary(&tel)
            .expect("active session");
        assert_eq!(summary.charging_duration_seconds, 0);
        assert!(summary.elapsed_seconds >= 10800);

        // Transition from State C to State D (charging starts)
        tel.greenup_state = "D".into();
        tel.iec_state = Some("C".into());
        store.on_state_change("D", &tel);

        // First telemetry tick in State D with current = 32A
        tel.current = 32.0;
        tel.power = 7360.0;
        store.on_telemetry_tick(&tel);

        // Charging duration should still be ~0s (or at most clamped dt <= 2s), NOT 3h!
        let summary_d = store
            .get_active_session_summary(&tel)
            .expect("active session");
        assert!(summary_d.charging_duration_seconds <= 2);
        assert!(summary_d.elapsed_seconds >= 10800);

        // End session
        store.end_session("Test done", &tel);
    }

    #[test]
    fn test_domestic_schuko_session_states_f_g_h() {
        let (store, _dir, _guard) = setup_test_env();
        let mut tel = Telemetry {
            greenup_state: "F".into(),
            iec_state: Some("B".into()),
            voltage: 230.0,
            ..Default::default()
        };

        // Start session in State F (Schuko / domestic socket waiting for station)
        store.start_session("F", &tel);
        let act = store
            .get_active_session_summary(&tel)
            .expect("active session");
        assert_eq!(act.plug_type, "Schuko");
        assert_eq!(act.phase, "1-phase");

        // Transition to State G (Schuko charging)
        tel.greenup_state = "G".into();
        tel.iec_state = Some("C".into());
        tel.current = 14.0;
        tel.power = 3220.0;
        store.on_state_change("G", &tel);

        if let Some(ref mut session) = store.active_sessions.lock().unwrap()[0] {
            session.active_charging_duration_secs_f64 = 120.0;
            session.cumulative_energy_wh = 150.0; // 0.150 kWh
        }

        store.end_session("Session stopped (State: A > 60s)", &tel);
        let sessions = store.list_saved_sessions();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].plug_type, "Schuko");
        assert_eq!(sessions[0].phase, "1-phase");
    }

    #[test]
    fn test_reconcile_orphan_empty_or_negligible_session_is_deleted() {
        let (store, dir, _guard) = setup_test_env();

        // 1. Empty CSV
        let empty_csv = dir.join("session_side1_2026-11-05_10-00-00.csv");
        fs::write(
            &empty_csv,
            "timestamp,elapsed_s,state,current_a,limit_a,voltage_v,power_w,energy_kwh\n",
        )
        .unwrap();
        assert!(empty_csv.exists());

        // 2. Negligible CSV (< 0.02 kWh and < 15s)
        let negligible_csv = dir.join("session_side1_2026-11-05_10-05-00.csv");
        let neg_content =
            "timestamp,elapsed_s,state,current_a,limit_a,voltage_v,power_w,energy_kwh\n\
                           2026-11-05T10:05:00+01:00,0,B,0.00,16,230.0,0,0.000\n\
                           2026-11-05T10:05:05+01:00,5,C,0.00,16,230.0,0,0.000\n";
        fs::write(&negligible_csv, neg_content).unwrap();
        assert!(negligible_csv.exists());

        let count = store.reconcile_orphan_sessions();
        assert_eq!(count, 0);

        // Both negligible orphan CSVs must be removed, and no TXT generated
        assert!(!empty_csv.exists());
        assert!(!negligible_csv.exists());
        assert!(!dir.join("session_side1_2026-11-05_10-00-00.txt").exists());
        assert!(!dir.join("session_side1_2026-11-05_10-05-00.txt").exists());
    }

    #[test]
    fn test_reconcile_orphan_valid_session_generates_txt_and_allows_delete() {
        let (store, dir, _guard) = setup_test_env();

        let csv_path = dir.join("session_side1_2026-11-05_14-30-00.csv");
        let txt_path = dir.join("session_side1_2026-11-05_14-30-00.txt");

        let valid_csv_content = "\
timestamp,elapsed_s,state,current_a,limit_a,voltage_v,power_w,energy_kwh\n\
2026-11-05T14:30:00+01:00,0,B,0.00,16,230.0,0,0.000\n\
2026-11-05T14:30:10+01:00,10,C,0.00,16,230.0,0,0.000\n\
2026-11-05T14:30:20+01:00,20,D,15.80,16,230.0,3634,0.010\n\
2026-11-05T14:31:00+01:00,60,D,15.80,16,230.0,3634,0.050\n\
2026-11-05T14:32:00+01:00,120,D,15.80,16,230.0,3634,0.111\n";

        fs::write(&csv_path, valid_csv_content).unwrap();
        assert!(csv_path.exists());
        assert!(!txt_path.exists());

        // Reconcile
        let recovered = store.reconcile_orphan_sessions();
        assert_eq!(recovered, 1);

        assert!(csv_path.exists());
        assert!(txt_path.exists());

        // Now list_saved_sessions must report it
        let list = store.list_saved_sessions();
        assert_eq!(list.len(), 1);
        let s = &list[0];
        assert_eq!(s.id, "session_side1_2026-11-05_14-30-00");
        assert_eq!(s.side, 1);
        assert_eq!(s.total_duration_seconds, 120);
        assert!(s.total_energy_kwh >= 0.110);
        assert_eq!(s.plug_type, "Type 2");
        assert!(s.termination_reason.contains("interrupted"));

        // Now test delete_session on the recovered session
        let del_res = store.delete_session("session_side1_2026-11-05_14-30-00");
        assert_eq!(del_res, Ok(true));
        assert!(!csv_path.exists());
        assert!(!txt_path.exists());
    }

    #[test]
    fn test_reconcile_orphan_skips_active_session() {
        let (store, dir, _guard) = setup_test_env();
        let tel = Telemetry {
            greenup_state: "B".into(),
            ..Default::default()
        };

        store.start_session("B", &tel);
        assert!(store.is_active());

        // Active session CSV exists without TXT
        let active_id = store.get_active_session_id().unwrap();
        let active_csv = dir.join(format!("{}.csv", active_id));
        let active_txt = dir.join(format!("{}.txt", active_id));
        assert!(active_csv.exists());
        assert!(!active_txt.exists());

        // Reconcile must skip the active session
        let recovered = store.reconcile_orphan_sessions();
        assert_eq!(recovered, 0);
        assert!(active_csv.exists());
        assert!(!active_txt.exists());

        store.end_session("Test done", &tel);
    }

    #[test]
    fn test_close_all_active_sessions_with_reason() {
        let (store, _dir, _guard) = setup_test_env();
        let tel = Telemetry {
            greenup_state: "B".into(),
            voltage: 230.0,
            current: 16.0,
            ..Default::default()
        };

        store.start_session("B", &tel);
        assert!(store.is_active());

        // Simulate some charge so it's not discarded
        if let Some(ref mut session) = store.active_sessions.lock().unwrap()[0] {
            session.active_charging_duration_secs_f64 = 60.0;
            session.cumulative_energy_wh = 100.0;
        }

        store.close_all_active_sessions_with_reason("Service stopped (shutdown signal)", &tel);
        assert!(!store.is_active());

        let saved = store.list_saved_sessions();
        assert_eq!(saved.len(), 1);
        assert!(saved[0].termination_reason.contains("Service stopped"));
    }

    #[test]
    fn test_enforce_max_sessions_deletes_oldest_and_respects_unlimited() {
        let (store, dir, _guard) = setup_test_env();

        let fixtures = [
            (
                "session_side1_2026-11-01_10-00-00",
                1,
                "2026-11-01 10:00:00",
            ),
            (
                "session_side2_2026-11-02_10-00-00",
                2,
                "2026-11-02 10:00:00",
            ),
            (
                "session_side1_2026-11-03_10-00-00",
                1,
                "2026-11-03 10:00:00",
            ),
            (
                "session_side2_2026-11-04_10-00-00",
                2,
                "2026-11-04 10:00:00",
            ),
        ];

        for (id, side, start_time) in fixtures {
            let txt = format!(
                "Session ID:           {}\nCharge Point:         Side {}\nStart Time:           {}\nEnd Time:             {}\nTermination Reason:   Test\nTotal Energy:         1.000 kWh\n",
                id, side, start_time, start_time
            );
            fs::write(dir.join(format!("{}.txt", id)), txt).unwrap();
            fs::write(
                dir.join(format!("{}.csv", id)),
                "timestamp,elapsed_s,state,current_a,limit_a,voltage_v,power_w,energy_kwh\n",
            )
            .unwrap();
        }

        // -1 must keep all sessions
        assert_eq!(store.enforce_max_sessions(-1), 0);
        assert_eq!(store.list_saved_sessions().len(), 4);

        // Limit higher than count must keep all sessions
        assert_eq!(store.enforce_max_sessions(10), 0);
        assert_eq!(store.list_saved_sessions().len(), 4);

        // Limit of 2 must delete the 2 oldest (2026-11-01 and 2026-11-02)
        assert_eq!(store.enforce_max_sessions(2), 2);
        let remaining = store.list_saved_sessions();
        assert_eq!(remaining.len(), 2);
        assert_eq!(remaining[0].id, "session_side2_2026-11-04_10-00-00");
        assert_eq!(remaining[1].id, "session_side1_2026-11-03_10-00-00");

        assert!(!dir.join("session_side1_2026-11-01_10-00-00.txt").exists());
        assert!(!dir.join("session_side1_2026-11-01_10-00-00.csv").exists());
        assert!(!dir.join("session_side2_2026-11-02_10-00-00.txt").exists());
        assert!(!dir.join("session_side2_2026-11-02_10-00-00.csv").exists());
    }

    #[test]
    fn test_lifetime_energy_persistence_monotonic_dual_side_and_overlayfs() {
        let (store, dir, _guard) = setup_test_env();
        store.set_session_files_enabled(true);

        // Fresh directory starts at 0.0 Wh for both sides
        assert_eq!(store.load_lifetime_energy_wh(1), 0.0);
        assert_eq!(store.load_lifetime_energy_wh(2), 0.0);

        // Save Side 1 and Side 2 independently without clobbering
        assert!(store.save_lifetime_energy_wh(1, 1250.5));
        assert!(store.save_lifetime_energy_wh(2, 430.25));
        assert!((store.load_lifetime_energy_wh(1) - 1250.5).abs() < 0.001);
        assert!((store.load_lifetime_energy_wh(2) - 430.25).abs() < 0.001);

        // Monotonic guard: saving a lower value must not decrease persisted total
        assert!(store.save_lifetime_energy_wh(1, 500.0));
        assert!((store.load_lifetime_energy_wh(1) - 1250.5).abs() < 0.001);

        // Saving a higher value updates cleanly while preserving Side 2
        assert!(store.save_lifetime_energy_wh(1, 2000.0));
        assert!((store.load_lifetime_energy_wh(1) - 2000.0).abs() < 0.001);
        assert!((store.load_lifetime_energy_wh(2) - 430.25).abs() < 0.001);

        // Invalid values (negative / NaN) are rejected
        assert!(!store.save_lifetime_energy_wh(1, -10.0));
        assert!(!store.save_lifetime_energy_wh(1, f64::NAN));
        assert!((store.load_lifetime_energy_wh(1) - 2000.0).abs() < 0.001);

        // OverlayFS / max_sessions == 0 disables disk persistence
        store.set_session_files_enabled(false);
        assert_eq!(store.load_lifetime_energy_wh(1), 0.0);
        assert!(!store.save_lifetime_energy_wh(1, 9999.0));
        store.set_session_files_enabled(true);
        assert!((store.load_lifetime_energy_wh(1) - 2000.0).abs() < 0.001);

        // Corrupted JSON file falls back safely to 0.0
        fs::write(dir.join(LIFETIME_ENERGY_FILENAME), "{corrupt json").unwrap();
        assert_eq!(store.load_lifetime_energy_wh(1), 0.0);
    }
}
