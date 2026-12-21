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
    assert!(csv_content
        .starts_with("timestamp,elapsed_s,state,current_a,limit_a,voltage_v,power_w,energy_kwh"));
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
