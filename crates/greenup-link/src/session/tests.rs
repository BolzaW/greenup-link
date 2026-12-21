use super::store::LIFETIME_ENERGY_FILENAME;
use super::*;
use chrono::Local;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::telemetry::Telemetry;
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
        last_sample_currents: [16.0, 0.0, 0.0],
        last_sample_state: "D".into(),
        max_current: 16.0,
        max_currents: [16.0, 0.0, 0.0],
        max_power: 3680.0,
        cumulative_energy_wh: 100.0,
        active_charging_duration_secs_f64: 60.0,
        cumulative_current_a_secs: 960.0,
        cumulative_currents_a_secs: [960.0, 0.0, 0.0],
        active_phases_seen: [true, false, false],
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
    assert!(session.should_sample("B", [16.0, 0.0, 0.0], now));

    // 2. Current variation > 0.8A on L1 with >= 900ms elapsed -> sample
    assert!(session.should_sample("D", [16.9, 0.0, 0.0], now));

    // 2b. Current variation > 0.8A on L2 or L3 with >= 900ms elapsed -> sample
    assert!(session.should_sample("D", [16.0, 1.0, 0.0], now));
    assert!(session.should_sample("D", [16.0, 0.0, 1.2], now));

    // 3. Current variation <= 0.8A across all phases and elapsed < 60s -> DO NOT sample
    assert!(!session.should_sample("D", [16.6, 0.5, 0.4], now));

    // 4. Stable current after 60s -> sample
    let now_60s = now + Duration::from_secs(61);
    assert!(session.should_sample("D", [16.1, 0.0, 0.0], now_60s));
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
        "timestamp,elapsed_s,state,current_a,limit_a,voltage_v,power_w,energy_kwh,current_l1_a,current_l2_a,current_l3_a,voltage_l1_v,voltage_l2_v,voltage_l3_v\n"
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
    let neg_content = "timestamp,elapsed_s,state,current_a,limit_a,voltage_v,power_w,energy_kwh\n\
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

#[test]
fn test_set_lifetime_energy_force_override_and_reset() {
    let (store, _dir, _guard) = setup_test_env();
    store.set_session_files_enabled(true);

    assert!(store.set_lifetime_energy_wh(1, 5000.0, false));
    assert!(store.set_lifetime_energy_wh(2, 1200.0, false));

    // Without force, decrease is ignored on disk (monotonic)
    assert!(store.set_lifetime_energy_wh(1, 1000.0, false));
    assert!((store.load_lifetime_energy_wh(1) - 5000.0).abs() < 0.001);

    // With force=true, decrease and reset to 0.0 are persisted while preserving the other side
    assert!(store.set_lifetime_energy_wh(1, 1500.5, true));
    assert!((store.load_lifetime_energy_wh(1) - 1500.5).abs() < 0.001);
    assert!((store.load_lifetime_energy_wh(2) - 1200.0).abs() < 0.001);

    assert!(store.set_lifetime_energy_wh(1, 0.0, true));
    assert_eq!(store.load_lifetime_energy_wh(1), 0.0);
    assert!((store.load_lifetime_energy_wh(2) - 1200.0).abs() < 0.001);

    // Disabled disk recording returns false even with force=true
    store.set_session_files_enabled(false);
    assert!(!store.set_lifetime_energy_wh(1, 3000.0, true));
}

#[test]
fn test_domestic_state_includes_p_and_schuko_forced_single_phase() {
    assert!(is_domestic_state("F"));
    assert!(is_domestic_state("G"));
    assert!(is_domestic_state("H"));
    assert!(is_domestic_state("O"));
    assert!(is_domestic_state("P"));
    assert!(!is_domestic_state("D"));

    // Domestic socket stays 1-phase even if active_phases_seen or raw_phase report multi-phase
    assert_eq!(
        classify_session_phase("Schuko", [true, true, true], "Tri"),
        "1-phase"
    );
    assert_eq!(
        classify_session_phase("Domestique", [true, true, false], "Tri"),
        "1-phase"
    );
    // Type 2 classifies based on active phases drawing current (> 0.5 A)
    assert_eq!(
        classify_session_phase("Type 2", [true, true, true], "Mono"),
        "3-phase"
    );
    assert_eq!(
        classify_session_phase("Type 2", [false, true, true], "Mono"),
        "2-phase"
    );
    assert_eq!(
        classify_session_phase("Type 2", [true, false, false], "Tri"),
        "3-phase"
    );
}

#[test]
fn test_three_phase_unbalanced_session_csv_and_txt_roundtrip() {
    let (store, dir, _guard) = setup_test_env();
    let mut tel = Telemetry {
        greenup_state: "B".into(),
        is_three_phase: true,
        voltage: 230.0,
        voltages: [231.0, 232.0, 229.0],
        limit_amps: 16,
        ..Default::default()
    };

    store.start_session("B", &tel);

    // Charging with unbalanced 3-phase currents and power = 0 (forces U1*I1 + U2*I2 + U3*I3 fallback)
    tel.greenup_state = "E".into();
    tel.current = 15.8;
    tel.current_l1 = 15.8;
    tel.current_l2 = 12.0;
    tel.current_l3 = 10.5;
    tel.power = 0.0;
    store.on_state_change("E", &tel);

    if let Some(ref mut session) = store.active_sessions.lock().unwrap()[0] {
        session.last_tick_instant = Instant::now() - Duration::from_secs(1);
    }
    store.on_telemetry_tick(&tel);

    // Ensure session clears discard threshold and verify weighted averages
    if let Some(ref mut session) = store.active_sessions.lock().unwrap()[0] {
        session.active_charging_duration_secs_f64 = 100.0;
        session.cumulative_current_a_secs = 1580.0;
        session.cumulative_currents_a_secs = [1580.0, 1200.0, 1050.0];
        session.cumulative_energy_wh = 500.0;
    }

    let expected_power = 231.0 * 15.8 + 232.0 * 12.0 + 229.0 * 10.5;
    let active = store.get_active_session_summary(&tel).unwrap();
    assert_eq!(active.phase, "3-phase");
    assert!((active.power_w - expected_power).abs() < 1.0);
    assert!((active.current_a - 15.8).abs() < 0.01);
    assert_eq!(active.max_currents_a, Some([15.8, 12.0, 10.5]));

    store.end_session("Session stopped (State: A > 60s)", &tel);

    let saved = store.list_saved_sessions();
    assert_eq!(saved.len(), 1);
    let s = &saved[0];
    assert_eq!(s.phase, "3-phase");
    assert!((s.max_current_a - 15.8).abs() < 0.05);
    assert!((s.avg_current_a - 15.8).abs() < 0.05);
    assert!((s.max_power_w - expected_power).abs() < 2.0);
    let max_arr = s.max_currents_a.expect("max_currents_a present in TXT");
    let avg_arr = s.avg_currents_a.expect("avg_currents_a present in TXT");
    assert!((max_arr[0] - 15.8).abs() < 0.05);
    assert!((max_arr[1] - 12.0).abs() < 0.05);
    assert!((max_arr[2] - 10.5).abs() < 0.05);
    assert!((avg_arr[0] - 15.8).abs() < 0.05);
    assert!((avg_arr[1] - 12.0).abs() < 0.05);
    assert!((avg_arr[2] - 10.5).abs() < 0.05);

    // Check CSV contains 14 columns with per-phase voltages and currents
    let csv_content = fs::read_to_string(dir.join(format!("{}.csv", s.id))).unwrap();
    assert!(csv_content.contains(",15.80,16,230.0,"));
    assert!(csv_content.contains(",15.80,12.00,10.50,231.0,232.0,229.0"));
}

#[test]
fn test_two_phase_l2_l3_only_counts_duration_and_not_discarded() {
    let (store, _dir, _guard) = setup_test_env();
    let mut tel = Telemetry {
        greenup_state: "E".into(),
        is_three_phase: true,
        voltage: 230.0,
        voltages: [230.0, 231.0, 229.0],
        current: 0.0,
        current_l1: 0.0,
        current_l2: 16.0,
        current_l3: 15.0,
        power: 0.0,
        limit_amps: 16,
        ..Default::default()
    };

    store.start_session("E", &tel);

    // Simulate 16 seconds of ticking where L1 is 0 A and only L2/L3 draw current
    for _ in 0..16 {
        if let Some(ref mut session) = store.active_sessions.lock().unwrap()[0] {
            session.last_tick_instant = Instant::now() - Duration::from_secs(1);
        }
        store.on_telemetry_tick(&tel);
    }

    let active = store.get_active_session_summary(&tel).unwrap();
    assert_eq!(active.phase, "2-phase");
    assert!(active.charging_duration_seconds >= 15);
    assert!((active.current_a - 16.0).abs() < 0.01);
    let expected_p = 231.0 * 16.0 + 229.0 * 15.0;
    assert!((active.power_w - expected_p).abs() < 1.0);

    // End session with 0 energy (< 0.02 kWh) — must NOT be discarded because active duration >= 15s
    tel.energy = 0.0;
    store.end_session("Test complete", &tel);

    let saved = store.list_saved_sessions();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].phase, "2-phase");
    assert!(saved[0].charging_duration_seconds >= 15);
    assert_eq!(saved[0].max_currents_a, Some([0.0, 16.0, 15.0]));
}

#[test]
fn test_reconcile_orphan_multiphase_and_legacy_8col_csv() {
    let (store, dir, _guard) = setup_test_env();

    // 1. Legacy 8-column CSV -> recovered as 1-phase
    let legacy_csv = dir.join("session_side1_2026-11-01_10-00-00.csv");
    fs::write(
        &legacy_csv,
        "\
timestamp,elapsed_s,state,current_a,limit_a,voltage_v,power_w,energy_kwh\n\
2026-11-01T10:00:00+01:00,0,B,0.00,16,230.0,0,0.000\n\
2026-11-01T10:00:10+01:00,10,D,16.00,16,230.0,3680,0.010\n\
2026-11-01T10:01:10+01:00,70,D,16.00,16,230.0,3680,0.070\n",
    )
    .unwrap();

    // 2. 14-column 3-phase unbalanced CSV -> recovered as 3-phase with per-phase stats
    let tri_csv = dir.join("session_side1_2026-11-02_10-00-00.csv");
    fs::write(
        &tri_csv,
        "\
timestamp,elapsed_s,state,current_a,limit_a,voltage_v,power_w,energy_kwh,current_l1_a,current_l2_a,current_l3_a,voltage_l1_v,voltage_l2_v,voltage_l3_v\n\
2026-11-02T10:00:00+01:00,0,B,0.00,16,230.0,0,0.000,0.00,0.00,0.00,230.0,231.0,229.0\n\
2026-11-02T10:00:10+01:00,10,E,15.50,16,230.0,9900,0.030,15.50,14.00,13.50,230.0,231.0,229.0\n\
2026-11-02T10:01:10+01:00,70,E,15.50,16,230.0,9900,0.195,15.50,14.00,13.50,230.0,231.0,229.0\n",
    )
    .unwrap();

    // 3. 14-column 2-phase CSV (L1 = 0, L2/L3 active) -> recovered as 2-phase (not discarded!)
    let bi_csv = dir.join("session_side1_2026-11-03_10-00-00.csv");
    fs::write(
        &bi_csv,
        "\
timestamp,elapsed_s,state,current_a,limit_a,voltage_v,power_w,energy_kwh,current_l1_a,current_l2_a,current_l3_a,voltage_l1_v,voltage_l2_v,voltage_l3_v\n\
2026-11-03T10:00:00+01:00,0,E,0.00,16,230.0,0,0.000,0.00,16.00,12.00,230.0,230.0,230.0\n\
2026-11-03T10:00:30+01:00,30,E,0.00,16,230.0,0,0.000,0.00,16.00,12.00,230.0,230.0,230.0\n",
    )
    .unwrap();

    assert_eq!(store.reconcile_orphan_sessions(), 3);

    let saved = store.list_saved_sessions();
    assert_eq!(saved.len(), 3);

    let bi = saved
        .iter()
        .find(|s| s.id == "session_side1_2026-11-03_10-00-00")
        .unwrap();
    assert_eq!(bi.phase, "2-phase");
    assert!(bi.charging_duration_seconds >= 30);
    assert!((bi.max_current_a - 16.0).abs() < 0.05);
    assert_eq!(bi.max_currents_a, Some([0.0, 16.0, 12.0]));
    assert!((bi.max_power_w - 6440.0).abs() < 2.0);

    let tri = saved
        .iter()
        .find(|s| s.id == "session_side1_2026-11-02_10-00-00")
        .unwrap();
    assert_eq!(tri.phase, "3-phase");
    assert_eq!(tri.max_currents_a, Some([15.5, 14.0, 13.5]));
    assert_eq!(tri.avg_currents_a, Some([15.5, 14.0, 13.5]));

    let legacy = saved
        .iter()
        .find(|s| s.id == "session_side1_2026-11-01_10-00-00")
        .unwrap();
    assert_eq!(legacy.phase, "1-phase");
    assert_eq!(legacy.max_currents_a, None);
    assert_eq!(legacy.avg_currents_a, None);
}

#[test]
fn test_lifetime_energy_backfill_from_saved_sessions_dual_side() {
    let (store, dir, _guard) = setup_test_env();
    store.set_session_files_enabled(true);

    let write_summary = |name: &str, side_label: &str, energy_kwh: &str| {
        let content = format!(
            "Session ID:           {name}\n\
             Charge Point:         {side_label}\n\
             Start Time:           2026-10-25 10:00:00\n\
             End Time:             2026-10-25 12:00:00\n\
             Total Energy:         {energy_kwh} kWh\n"
        );
        fs::write(dir.join(format!("{name}.txt")), content).unwrap();
    };

    write_summary(
        "session_side1_2026-10-25_10-00-00",
        "Side 1 (Right)",
        "12.345",
    );
    write_summary(
        "session_side1_2026-10-26_10-00-00",
        "Side 1 (Right)",
        "25.500",
    );
    write_summary(
        "session_side2_2026-10-27_10-00-00",
        "Side 2 (Left)",
        "9.100",
    );
    // Negative energy in a corrupted summary must be ignored during backfill
    write_summary(
        "session_side1_2026-10-28_10-00-00",
        "Side 1 (Right)",
        "-3.000",
    );

    assert!(!dir.join(LIFETIME_ENERGY_FILENAME).exists());

    // First load backfills both sides atomically and creates lifetime_energy.json
    let s1 = store.load_lifetime_energy_wh(1);
    assert!((s1 - 37_845.0).abs() < 0.1, "expected 37845.0 Wh, got {s1}");
    assert!(dir.join(LIFETIME_ENERGY_FILENAME).exists());

    let s2 = store.load_lifetime_energy_wh(2);
    assert!((s2 - 9_100.0).abs() < 0.1, "expected 9100.0 Wh, got {s2}");

    // Even if old session files are pruned afterwards, persisted totals remain intact
    fs::remove_file(dir.join("session_side1_2026-10-25_10-00-00.txt")).unwrap();
    assert!((store.load_lifetime_energy_wh(1) - 37_845.0).abs() < 0.1);
    assert!((store.load_lifetime_energy_wh(2) - 9_100.0).abs() < 0.1);

    // An existing file (even explicitly reset to 0.0 Wh) must NOT be overwritten by backfill
    assert!(store.set_lifetime_energy_wh(1, 0.0, true));
    assert_eq!(store.load_lifetime_energy_wh(1), 0.0);
    assert!((store.load_lifetime_energy_wh(2) - 9_100.0).abs() < 0.1);
}

#[test]
fn test_lifetime_energy_backfill_empty_orphan_and_disabled() {
    let (store, dir, _guard) = setup_test_env();
    store.set_session_files_enabled(true);

    // Empty sessions dir returns 0.0 without creating lifetime_energy.json
    assert_eq!(store.load_lifetime_energy_wh(1), 0.0);
    assert!(!dir.join(LIFETIME_ENERGY_FILENAME).exists());

    // Orphan CSV (no .txt summary) is reconciled and included in backfill
    let orphan_csv = "\
timestamp,elapsed_s,state,current_a,limit_a,voltage_v,power_w,energy_kwh
2026-11-01 10:00:00,0,B,0.0,16.0,230.0,0.0,0.000
2026-11-01 10:01:00,60,E,16.0,16.0,230.0,3680.0,1.250
";
    fs::write(
        dir.join("session_side1_2026-11-01_10-00-00.csv"),
        orphan_csv,
    )
    .unwrap();

    // When session files are disabled, backfill does not run or write anything
    store.set_session_files_enabled(false);
    assert_eq!(store.load_lifetime_energy_wh(1), 0.0);
    assert!(!dir.join(LIFETIME_ENERGY_FILENAME).exists());

    // Re-enabling triggers reconciliation + backfill
    store.set_session_files_enabled(true);
    let wh = store.load_lifetime_energy_wh(1);
    assert!((wh - 1_250.0).abs() < 0.1, "expected 1250.0 Wh, got {wh}");
    assert!(dir.join(LIFETIME_ENERGY_FILENAME).exists());
    assert!(dir.join("session_side1_2026-11-01_10-00-00.txt").exists());
}
