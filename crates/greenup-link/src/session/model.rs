use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::Write;
use std::path::PathBuf;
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
