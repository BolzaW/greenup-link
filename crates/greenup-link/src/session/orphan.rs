use chrono::DateTime;
use std::fs;
use std::path::PathBuf;

use greenup_driver::logger;

use super::model::{
    aggregate_current, classify_session_phase, format_duration, is_charging_state,
    is_domestic_state, is_drawing_current,
};
use super::store::SessionStore;
use super::summary_txt::{render_session_summary_txt, SessionTxtFields};

struct CsvColumnMap {
    timestamp: usize,
    elapsed_s: usize,
    state: usize,
    current_a: usize,
    limit_a: usize,
    voltage_v: usize,
    power_w: usize,
    energy_kwh: usize,
    current_l1_a: Option<usize>,
    current_l2_a: Option<usize>,
    current_l3_a: Option<usize>,
    voltage_l1_v: Option<usize>,
    voltage_l2_v: Option<usize>,
    voltage_l3_v: Option<usize>,
}

impl Default for CsvColumnMap {
    fn default() -> Self {
        Self {
            timestamp: 0,
            elapsed_s: 1,
            state: 2,
            current_a: 3,
            limit_a: 4,
            voltage_v: 5,
            power_w: 6,
            energy_kwh: 7,
            current_l1_a: None,
            current_l2_a: None,
            current_l3_a: None,
            voltage_l1_v: None,
            voltage_l2_v: None,
            voltage_l3_v: None,
        }
    }
}

impl CsvColumnMap {
    fn from_header(header_line: &str) -> Self {
        let mut map = Self::default();
        for (idx, raw) in header_line.split(',').enumerate() {
            match raw.trim().to_ascii_lowercase().as_str() {
                "timestamp" => map.timestamp = idx,
                "elapsed_s" | "elapsed" => map.elapsed_s = idx,
                "state" => map.state = idx,
                "current_a" | "current" => map.current_a = idx,
                "limit_a" | "limit" => map.limit_a = idx,
                "voltage_v" | "voltage" => map.voltage_v = idx,
                "power_w" | "power" => map.power_w = idx,
                "energy_kwh" | "energy" => map.energy_kwh = idx,
                "current_l1_a" => map.current_l1_a = Some(idx),
                "current_l2_a" => map.current_l2_a = Some(idx),
                "current_l3_a" => map.current_l3_a = Some(idx),
                "voltage_l1_v" => map.voltage_l1_v = Some(idx),
                "voltage_l2_v" => map.voltage_l2_v = Some(idx),
                "voltage_l3_v" => map.voltage_l3_v = Some(idx),
                _ => {}
            }
        }
        map
    }
}

struct CsvSample {
    timestamp_str: String,
    elapsed_s: u64,
    state: String,
    current_a: f32,
    currents_l1_l2_l3: Option<[f32; 3]>,
    #[allow(dead_code)]
    limit_a: u32,
    #[allow(dead_code)]
    voltage_v: f32,
    voltages_l1_l2_l3: Option<[f32; 3]>,
    power_w: f32,
    energy_kwh: f64,
}

fn parse_csv_line(line: &str, cols: &CsvColumnMap) -> Option<CsvSample> {
    let parts: Vec<&str> = line.split(',').map(|s| s.trim()).collect();
    if parts.len() < 8 {
        return None;
    }
    let timestamp_str = parts.get(cols.timestamp)?.to_string();
    let elapsed_s = parts.get(cols.elapsed_s)?.parse::<u64>().ok()?;
    let state = parts.get(cols.state)?.to_string();
    let current_a = parts.get(cols.current_a)?.parse::<f32>().ok()?;
    let limit_a = parts
        .get(cols.limit_a)
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(0);
    let voltage_v = parts
        .get(cols.voltage_v)
        .and_then(|s| s.parse::<f32>().ok())
        .unwrap_or(230.0);
    let power_w = parts
        .get(cols.power_w)
        .and_then(|s| s.parse::<f32>().ok())
        .unwrap_or(0.0);
    let energy_kwh = parts.get(cols.energy_kwh)?.parse::<f64>().ok()?;

    let currents_l1_l2_l3 = match (cols.current_l1_a, cols.current_l2_a, cols.current_l3_a) {
        (Some(i1), Some(i2), Some(i3)) => {
            if let (Some(s1), Some(s2), Some(s3)) = (parts.get(i1), parts.get(i2), parts.get(i3)) {
                match (s1.parse::<f32>(), s2.parse::<f32>(), s3.parse::<f32>()) {
                    (Ok(l1), Ok(l2), Ok(l3)) => Some([l1, l2, l3]),
                    _ => None,
                }
            } else {
                None
            }
        }
        _ => None,
    };

    let voltages_l1_l2_l3 = match (cols.voltage_l1_v, cols.voltage_l2_v, cols.voltage_l3_v) {
        (Some(i1), Some(i2), Some(i3)) => {
            if let (Some(s1), Some(s2), Some(s3)) = (parts.get(i1), parts.get(i2), parts.get(i3)) {
                match (s1.parse::<f32>(), s2.parse::<f32>(), s3.parse::<f32>()) {
                    (Ok(v1), Ok(v2), Ok(v3)) => Some([v1, v2, v3]),
                    _ => None,
                }
            } else {
                None
            }
        }
        _ => None,
    };

    Some(CsvSample {
        timestamp_str,
        elapsed_s,
        state,
        current_a,
        currents_l1_l2_l3,
        limit_a,
        voltage_v,
        voltages_l1_l2_l3,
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

            let mut col_map = CsvColumnMap::default();
            let mut samples = Vec::new();
            for line in content.lines() {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if trimmed.starts_with("timestamp") {
                    col_map = CsvColumnMap::from_header(trimmed);
                    continue;
                }
                if let Some(sample) = parse_csv_line(trimmed, &col_map) {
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
            let mut cumulative_currents_a_secs = [0.0f64; 3];
            let mut max_current = 0.0f32;
            let mut max_currents = [0.0f32; 3];
            let mut max_power = 0.0f32;
            let mut final_energy_kwh = 0.0f64;
            let mut is_domestic = false;
            let mut active_phases_seen = [false; 3];

            for i in 0..samples.len() {
                let s = &samples[i];
                let sample_currents = s.currents_l1_l2_l3.unwrap_or([s.current_a, 0.0, 0.0]);
                let agg_current = if s.currents_l1_l2_l3.is_some() {
                    aggregate_current(sample_currents)
                } else {
                    s.current_a
                };
                if agg_current > max_current {
                    max_current = agg_current;
                }
                if let Some(c) = s.currents_l1_l2_l3 {
                    for p in 0..3 {
                        if c[p] > max_currents[p] {
                            max_currents[p] = c[p];
                        }
                        if is_charging_state(&s.state) && c[p] > 0.5 {
                            active_phases_seen[p] = true;
                        }
                    }
                }
                let sample_power = if s.power_w > 0.0 {
                    s.power_w
                } else if is_charging_state(&s.state) {
                    if let (Some(c), Some(v)) = (s.currents_l1_l2_l3, s.voltages_l1_l2_l3) {
                        let fallback_v = if s.voltage_v > 50.0 {
                            s.voltage_v
                        } else {
                            230.0
                        };
                        (0..3)
                            .map(|p| {
                                let vp = if v[p] > 50.0 { v[p] } else { fallback_v };
                                vp * c[p]
                            })
                            .sum()
                    } else {
                        let fallback_v = if s.voltage_v > 50.0 {
                            s.voltage_v
                        } else {
                            230.0
                        };
                        fallback_v * agg_current
                    }
                } else {
                    0.0
                };
                if sample_power > max_power {
                    max_power = sample_power;
                }
                if s.energy_kwh > final_energy_kwh {
                    final_energy_kwh = s.energy_kwh;
                }
                if is_domestic_state(&s.state) {
                    is_domestic = true;
                }

                if is_charging_state(&s.state) && is_drawing_current(sample_currents) {
                    let dt = if i + 1 < samples.len() {
                        samples[i + 1].elapsed_s.saturating_sub(s.elapsed_s)
                    } else {
                        1
                    };
                    active_charging_duration_secs += dt;
                    cumulative_current_a_secs += (agg_current as f64) * (dt as f64);
                    if let Some(c) = s.currents_l1_l2_l3 {
                        for p in 0..3 {
                            cumulative_currents_a_secs[p] += (c[p] as f64) * (dt as f64);
                        }
                    }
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
            let phase_str = classify_session_phase(plug_type_str, active_phases_seen, "");
            let max_currents_a = if phase_str != "1-phase" {
                Some(max_currents)
            } else {
                None
            };
            let avg_currents_a = if phase_str != "1-phase" && active_charging_duration_secs > 0 {
                Some([
                    (cumulative_currents_a_secs[0] / active_charging_duration_secs as f64) as f32,
                    (cumulative_currents_a_secs[1] / active_charging_duration_secs as f64) as f32,
                    (cumulative_currents_a_secs[2] / active_charging_duration_secs as f64) as f32,
                ])
            } else {
                None
            };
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
                max_currents_a,
                avg_currents_a,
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
