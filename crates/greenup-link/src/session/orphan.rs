use chrono::DateTime;
use std::fs;
use std::path::PathBuf;

use greenup_driver::logger;

use super::model::{format_duration, is_charging_state, is_domestic_state};
use super::store::SessionStore;
use super::summary_txt::{render_session_summary_txt, SessionTxtFields};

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

            let plug_type_str = if is_domestic { "Schuko" } else { "Type 2" };
            let phase_str = "1-phase";
            let reason = "Session interrupted (unexpected stop / power loss)";
            let ticket_str = "N/A (Ticket not emitted)";

            let summary_content = render_session_summary_txt(&SessionTxtFields {
                session_id: &session_id,
                side,
                start_time: &start_time_str,
                end_time: &end_time_str,
                reason,
                total_duration_secs,
                active_duration_secs: active_charging_duration_secs,
                idle_duration_secs,
                final_energy_kwh,
                phase: phase_str,
                plug_type: plug_type_str,
                max_current_a: max_current,
                avg_current_a: avg_active_current_a,
                max_power_w: max_power,
                avg_power_w: avg_active_power_w,
                ticket: ticket_str,
            });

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
}
