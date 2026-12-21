use chrono::Local;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::time::{Duration, Instant};

use greenup_driver::logger;

use super::model::{
    aggregate_current, classify_session_phase, effective_currents, effective_power_w,
    format_duration, is_charging_state, is_domestic_state, is_drawing_current,
    is_session_start_state, ActiveSession,
};
use super::store::{side_to_idx, SessionStore};
use super::summary_txt::{render_session_summary_txt, SessionTxtFields};
use crate::telemetry::Telemetry;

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

            // Write standard 14-column CSV header (uniform for mono & 3-phase)
            if let Some(ref mut f) = file_writer {
                let header = "timestamp,elapsed_s,state,current_a,limit_a,voltage_v,power_w,energy_kwh,current_l1_a,current_l2_a,current_l3_a,voltage_l1_v,voltage_l2_v,voltage_l3_v\n";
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

        let initial_currents = effective_currents(tel);
        let initial_agg_current = aggregate_current(initial_currents);
        let initial_power = effective_power_w(tel);
        let initial_active_phases = if is_charging_state(initial_state) {
            [
                initial_currents[0] > 0.5,
                initial_currents[1] > 0.5,
                initial_currents[2] > 0.5,
            ]
        } else {
            [false; 3]
        };

        let mut session = ActiveSession {
            side,
            session_id,
            start_time: now_local,
            start_instant: now_instant,
            last_sample_instant: None,
            last_sample_currents: initial_currents,
            last_sample_state: initial_state.to_string(),
            max_current: initial_agg_current,
            max_currents: initial_currents,
            max_power: initial_power,
            cumulative_energy_wh: 0.0,
            active_charging_duration_secs_f64: 0.0,
            cumulative_current_a_secs: 0.0,
            cumulative_currents_a_secs: [0.0; 3],
            active_phases_seen: initial_active_phases,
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

            // If transitioning away from an active charge state, update active duration & sync energy
            // from the single trapezoidal 3-phase integrator in `station.rs` (`tel.energy`).
            let was_charging = is_charging_state(&session.last_sample_state);
            if was_charging && is_drawing_current(session.last_sample_currents) {
                let dt = now_instant
                    .duration_since(session.last_tick_instant)
                    .as_secs_f64()
                    .min(2.0);
                session.active_charging_duration_secs_f64 += dt;
                session.cumulative_current_a_secs +=
                    (aggregate_current(session.last_sample_currents) as f64) * dt;
                for i in 0..3 {
                    session.cumulative_currents_a_secs[i] +=
                        (session.last_sample_currents[i] as f64) * dt;
                }
            }
            if tel.energy.is_finite() && tel.energy > 0.0 {
                session.cumulative_energy_wh = session.cumulative_energy_wh.max(tel.energy as f64);
            }
            session.last_tick_instant = now_instant;

            let currents = effective_currents(tel);
            let agg_current = aggregate_current(currents);
            let live_power = effective_power_w(tel);
            if agg_current > session.max_current {
                session.max_current = agg_current;
            }
            for i in 0..3 {
                if currents[i] > session.max_currents[i] {
                    session.max_currents[i] = currents[i];
                }
                if is_charging_state(new_state) && currents[i] > 0.5 {
                    session.active_phases_seen[i] = true;
                }
            }
            if live_power > session.max_power {
                session.max_power = live_power;
            }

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
            let currents = effective_currents(tel);
            let agg_current = aggregate_current(currents);
            let live_power = effective_power_w(tel);

            if is_charging && is_drawing_current(currents) {
                session.active_charging_duration_secs_f64 += dt;
                session.cumulative_current_a_secs += (agg_current as f64) * dt;
                for i in 0..3 {
                    session.cumulative_currents_a_secs[i] += (currents[i] as f64) * dt;
                }
            }
            if is_charging {
                for i in 0..3 {
                    if currents[i] > 0.5 {
                        session.active_phases_seen[i] = true;
                    }
                }
            }
            // Keep session energy synced to the single trapezoidal 3-phase integrator (`tel.energy`)
            if tel.energy.is_finite() && tel.energy > 0.0 {
                session.cumulative_energy_wh = session.cumulative_energy_wh.max(tel.energy as f64);
            }

            // 2. Track peak metrics
            if agg_current > session.max_current {
                session.max_current = agg_current;
            }
            for i in 0..3 {
                if currents[i] > session.max_currents[i] {
                    session.max_currents[i] = currents[i];
                }
            }
            if live_power > session.max_power {
                session.max_power = live_power;
            }

            // 3. Adaptive sampling check
            if session.should_sample(&tel.greenup_state, currents, now_instant) {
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

        let phase_str =
            classify_session_phase(plug_type_str, session.active_phases_seen, &session.phase);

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

        let max_currents_a = if phase_str != "1-phase" {
            Some(session.max_currents)
        } else {
            None
        };
        let avg_currents_a = if phase_str != "1-phase" && active_duration_secs > 0 {
            Some([
                (session.cumulative_currents_a_secs[0] / active_duration_secs as f64) as f32,
                (session.cumulative_currents_a_secs[1] / active_duration_secs as f64) as f32,
                (session.cumulative_currents_a_secs[2] / active_duration_secs as f64) as f32,
            ])
        } else {
            None
        };

        let ticket_str = session
            .legrand_ticket
            .as_deref()
            .unwrap_or("N/A (Ticket not emitted)");

        let start_time_str = session.start_time.format("%Y-%m-%d %H:%M:%S").to_string();
        let end_time_str = now_local.format("%Y-%m-%d %H:%M:%S").to_string();
        let summary_content = render_session_summary_txt(&SessionTxtFields {
            session_id: &session.session_id,
            side: session.side,
            start_time: &start_time_str,
            end_time: &end_time_str,
            reason,
            total_duration_secs,
            active_duration_secs,
            idle_duration_secs,
            final_energy_kwh,
            phase: phase_str,
            plug_type: plug_type_str,
            max_current_a: session.max_current,
            avg_current_a: avg_active_current_a,
            max_currents_a,
            avg_currents_a,
            max_power_w: session.max_power,
            avg_power_w: avg_active_power_w,
            ticket: ticket_str,
        });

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
