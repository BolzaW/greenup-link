use std::fs;
use std::path::Path;

use super::model::{format_duration, SessionSummary};

pub(super) struct SessionTxtFields<'a> {
    pub session_id: &'a str,
    pub side: u8,
    pub start_time: &'a str,
    pub end_time: &'a str,
    pub reason: &'a str,
    pub total_duration_secs: u64,
    pub active_duration_secs: u64,
    pub idle_duration_secs: u64,
    pub final_energy_kwh: f64,
    pub phase: &'a str,
    pub plug_type: &'a str,
    pub max_current_a: f32,
    pub avg_current_a: f32,
    pub max_currents_a: Option<[f32; 3]>,
    pub avg_currents_a: Option<[f32; 3]>,
    pub max_power_w: f32,
    pub avg_power_w: f64,
    pub ticket: &'a str,
}

pub(super) fn format_side_label(side: u8) -> &'static str {
    if side == 2 {
        "Side 2 (Left)"
    } else {
        "Side 1 (Right)"
    }
}

pub(super) fn render_session_summary_txt(f: &SessionTxtFields<'_>) -> String {
    let mut per_phase_lines = String::new();
    if let Some([l1, l2, l3]) = f.max_currents_a {
        per_phase_lines.push_str(&format!(
            "Max Current (L1/L2/L3):     {:.2} / {:.2} / {:.2} A\n",
            l1, l2, l3
        ));
    }
    if let Some([l1, l2, l3]) = f.avg_currents_a {
        per_phase_lines.push_str(&format!(
            "Average Current (L1/L2/L3): {:.2} / {:.2} / {:.2} A\n",
            l1, l2, l3
        ));
    }

    format!(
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
{}Max Power:            {:.0} W
Average Active Power: {:.0} W

--------------------------------------------------------------------------------
RAW LEGRAND TICKET
--------------------------------------------------------------------------------
{}
================================================================================
",
        f.session_id,
        format_side_label(f.side),
        f.start_time,
        f.end_time,
        f.reason,
        format_duration(f.total_duration_secs),
        f.total_duration_secs,
        format_duration(f.active_duration_secs),
        f.active_duration_secs,
        format_duration(f.idle_duration_secs),
        f.idle_duration_secs,
        f.final_energy_kwh,
        f.phase,
        f.plug_type,
        f.max_current_a,
        f.avg_current_a,
        per_phase_lines,
        f.max_power_w,
        f.avg_power_w,
        f.ticket
    )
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
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        let is_leading_minus = c == '-'
            && num_str.is_empty()
            && chars
                .peek()
                .is_some_and(|next| next.is_ascii_digit() || *next == '.');
        if is_leading_minus || c.is_ascii_digit() || c == '.' {
            num_str.push(c);
        } else if !num_str.is_empty() {
            break;
        }
    }
    num_str.parse::<f64>().unwrap_or(0.0)
}

fn parse_triplet_floats(s: &str) -> Option<[f32; 3]> {
    let parts: Vec<&str> = s.split('/').collect();
    if parts.len() != 3 {
        return None;
    }
    Some([
        extract_first_float(parts[0].trim()) as f32,
        extract_first_float(parts[1].trim()) as f32,
        extract_first_float(parts[2].trim()) as f32,
    ])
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
    let mut max_currents_a: Option<[f32; 3]> = None;
    let mut avg_currents_a: Option<[f32; 3]> = None;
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
                    } else if p.contains('2') {
                        "2-phase".to_string()
                    } else {
                        "1-phase".to_string()
                    };
                }
                "Plug Type" | "Type de prise" => plug_type = val.to_string(),
                "Max Current" => max_current_a = extract_first_float(val) as f32,
                "Average Current" | "Courant moyen" => {
                    avg_current_a = extract_first_float(val) as f32
                }
                "Max Current (L1/L2/L3)" => max_currents_a = parse_triplet_floats(val),
                "Average Current (L1/L2/L3)" => avg_currents_a = parse_triplet_floats(val),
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
        max_currents_a,
        avg_currents_a,
        max_power_w,
        avg_power_w,
        has_csv,
        has_txt: true,
        csv_size_bytes,
    })
}
