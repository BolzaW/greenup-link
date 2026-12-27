mod common;

use common::{TestRig, TestRigOptions};
use greenup_simulator::worker::UserEvent;
use std::time::Duration;

#[tokio::test]
async fn test_e2e_t2s_charge_suspend_resume_and_session_files() {
    // Use 3-phase 22kW 058002 so > 0.02 kWh is reached within ~3.5 seconds over real PTY
    let mut rig = TestRig::start(TestRigOptions::stock("058002")).await;
    rig.wait_ready(Duration::from_secs(10)).await;
    rig.wait_tic_detection_done(Duration::from_secs(10)).await;

    // 1. Plug EV -> State B starts active session
    rig.trigger_p1(UserEvent::Plug).await;
    rig.wait_connector_state(1, "B", Duration::from_secs(4))
        .await;

    let sessions_active: serde_json::Value = rig.http_get("/api/sessions").await.json();
    assert!(
        sessions_active["active_session"].is_object(),
        "Expected active session in State B"
    );

    // Trying to delete the active session must fail with 409 Conflict
    let del_active = rig.http_delete("/api/sessions/active", &[]).await;
    assert_eq!(del_active.status, 409);

    // 2. EV requests charge -> enters E (~32A tri-phase = 22kW)
    rig.trigger_p1(UserEvent::Charge).await;
    rig.wait_connector_charging(1, Duration::from_secs(8)).await;

    // Charge for ~4 seconds at ~22kW => > 0.02 kWh persistence threshold
    let snap_charged = rig
        .wait_snapshot(Duration::from_secs(8), "energy >= 0.021 kWh", |s| {
            s.connectors[0].meter.energy_total_wh >= 21.0
        })
        .await;
    assert!(snap_charged.connectors[0].meter.power_w > 15_000.0);

    // 3. Suspend via REST -> CAUNOK -> State W (6.1s deceleration) -> State B, session stays open
    let suspend_res = rig
        .http_post_json("/api/charge", r#"{"action":"suspend"}"#, &[])
        .await;
    assert_eq!(suspend_res.status, 200);
    rig.wait_connector_state(1, "B", Duration::from_secs(9))
        .await;

    let still_active: serde_json::Value = rig.http_get("/api/sessions").await.json();
    assert!(
        still_active["active_session"].is_object(),
        "Session must remain open while suspended in State B"
    );

    // 4. Resume via REST -> authorize (`CAUOK`) -> charging resumes
    let auth_res = rig
        .http_post_json("/api/charge", r#"{"action":"authorize"}"#, &[])
        .await;
    assert_eq!(auth_res.status, 200);
    rig.wait_connector_charging(1, Duration::from_secs(8)).await;

    // 5. Unplug -> State L -> session closes and writes CSV + TXT to disk
    rig.trigger_p1(UserEvent::Unplug).await;
    rig.wait_connector_state(1, "A", Duration::from_secs(4))
        .await;

    // Wait briefly until saved session appears in /api/sessions
    let mut saved_session = None;
    for _ in 0..20 {
        let s: serde_json::Value = rig.http_get("/api/sessions").await.json();
        if let Some(arr) = s["sessions"].as_array() {
            if !arr.is_empty() {
                saved_session = Some(arr[0].clone());
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let saved = saved_session.expect("Persisted session in /api/sessions after > 0.02 kWh charge");
    let session_id = saved["id"].as_str().unwrap().to_string();
    assert_eq!(saved["phase"], "3-phase");
    let max_currents = saved["max_currents_a"]
        .as_array()
        .expect("3-phase session must expose max_currents_a");
    let avg_currents = saved["avg_currents_a"]
        .as_array()
        .expect("3-phase session must expose avg_currents_a");
    assert_eq!(max_currents.len(), 3);
    assert_eq!(avg_currents.len(), 3);
    for idx in 0..3 {
        assert!(max_currents[idx].as_f64().unwrap() > 1.0);
        assert!(avg_currents[idx].as_f64().unwrap() > 1.0);
    }

    // 6. Export CSV, TXT, and ZIP formats
    let csv_resp = rig
        .http_get(&format!("/api/sessions/{}/export?format=csv", session_id))
        .await;
    assert_eq!(csv_resp.status, 200);
    let csv_text = csv_resp.text();
    assert!(csv_text.starts_with(
        "timestamp,elapsed_s,state,current_a,limit_a,voltage_v,power_w,energy_kwh,current_l1_a,current_l2_a,current_l3_a,voltage_l1_v,voltage_l2_v,voltage_l3_v\n"
    ));

    let txt_resp = rig
        .http_get(&format!("/api/sessions/{}/export?format=txt", session_id))
        .await;
    assert_eq!(txt_resp.status, 200);
    let txt_text = txt_resp.text();
    assert!(txt_text.contains("kWh"));
    assert!(txt_text.contains("Max Current (L1/L2/L3):"));
    assert!(txt_text.contains("Average Current (L1/L2/L3):"));

    let zip_resp = rig
        .http_get(&format!("/api/sessions/{}/export?format=zip", session_id))
        .await;
    assert_eq!(zip_resp.status, 200);
    assert!(zip_resp.body.starts_with(b"PK"));

    // 7. Delete saved session cleanly
    let del_resp = rig
        .http_delete(&format!("/api/sessions/{}", session_id), &[])
        .await;
    assert_eq!(del_resp.status, 200);

    let after_del: serde_json::Value = rig.http_get("/api/sessions").await.json();
    assert_eq!(after_del["sessions"].as_array().unwrap().len(), 0);

    rig.shutdown();
}

#[tokio::test]
async fn test_e2e_schuko_dom_and_t2s_preemption() {
    let mut rig = TestRig::start(TestRigOptions::stock("058042")).await;
    rig.wait_ready(Duration::from_secs(10)).await;

    // Plug Schuko EV -> State G/H (`active_socket == "domestic"`, 4.5s + 2.4s RCD 6mA selftest)
    rig.trigger_p1(UserEvent::DomPlug(true)).await;
    let dom_snap = rig
        .wait_snapshot(Duration::from_secs(9), "Schuko active charging", |s| {
            let c = &s.connectors[0];
            c.status.active_socket == "domestic"
                && (c.status.raw_code == "G" || c.status.raw_code == "H")
        })
        .await;
    assert!(dom_snap.connectors[0].status.charging);

    // Preempt by plugging T2S cable -> Schuko drops, transitions to T2S State B
    rig.trigger_p1(UserEvent::Plug).await;
    let t2s_snap = rig
        .wait_snapshot(Duration::from_secs(4), "T2S preempts Schuko", |s| {
            let c = &s.connectors[0];
            c.status.active_socket == "t2s" && c.status.raw_code == "B"
        })
        .await;
    assert_eq!(t2s_snap.connectors[0].status.raw_code, "B");

    rig.trigger_p1(UserEvent::Unplug).await;
    rig.trigger_p1(UserEvent::DomPlug(false)).await;
    rig.shutdown();
}

#[tokio::test]
async fn test_e2e_dual_concurrent_sessions_and_local_override_lock() {
    // 1. Dual 058011 concurrent connections on Side 1 & Side 2
    let mut opts = TestRigOptions::stock("058011");
    opts.dual_port = true;
    opts.local_override_disable_lock_secs = 10;

    let mut rig = TestRig::start(opts).await;
    rig.wait_ready(Duration::from_secs(10)).await;

    rig.trigger_p1(UserEvent::Plug).await;
    rig.trigger_p2(UserEvent::Plug).await;
    rig.wait_connector_state(1, "B", Duration::from_secs(4))
        .await;
    rig.wait_connector_state(2, "B", Duration::from_secs(4))
        .await;

    rig.trigger_p1(UserEvent::Charge).await;
    rig.trigger_p2(UserEvent::Charge).await;
    rig.wait_connector_charging(1, Duration::from_secs(8)).await;
    rig.wait_connector_charging(2, Duration::from_secs(8)).await;

    // Verify independent active sessions on both connectors
    assert!(rig.sessions.is_active_for_side(1));
    assert!(rig.sessions.is_active_for_side(2));

    // 2. Test local_override protection on Side 1:
    // Switch Side 1 into external disabled mode (`disable` -> FM2:1) then trigger `enable_derogation` (`DOK` -> D:1 + EM:XX1 -> State D local_override)
    let dis_res = rig
        .http_post_json("/api/charge?side=1", r#"{"action":"disable"}"#, &[])
        .await;
    assert_eq!(dis_res.status, 200);
    rig.wait_connector_state(1, "B", Duration::from_secs(9))
        .await;

    let dok_res = rig
        .http_post_json(
            "/api/charge?side=1",
            r#"{"action":"enable_derogation"}"#,
            &[],
        )
        .await;
    assert_eq!(dok_res.status, 200);
    rig.wait_snapshot(
        Duration::from_secs(6),
        "local_override true on side 1",
        |s| s.connectors[0].status.local_override,
    )
    .await;

    // Now sending `disable` while local_override grace period is active must be ignored
    let blocked_res = rig
        .http_post_json("/api/charge?side=1", r#"{"action":"disable"}"#, &[])
        .await;
    assert_eq!(blocked_res.status, 200);
    let blocked_body: serde_json::Value = blocked_res.json();
    assert_eq!(blocked_body["status"], "ignored");
    assert_eq!(blocked_body["reason"], "local_override_active");
    assert_eq!(blocked_body["local_override"], true);

    // Side 2 stayed undisturbed and charging independently
    let s2: serde_json::Value = rig.http_get("/api/connectors/2").await.json();
    assert_eq!(s2["status"]["charging"], true);

    rig.shutdown();
}

#[tokio::test]
async fn test_e2e_lifetime_energy_backfill_on_startup_without_json() {
    use common::TempDirGuard;
    use greenup_driver::DriverHandle;
    use greenup_link::config::HttpConfig;
    use greenup_link::session::SessionStore;
    use greenup_link::station::{AppState, StationManager};
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let temp = TempDirGuard::new("lifetime_backfill");
    let dir = &temp.sessions_dir;

    let write_txt = |name: &str, side_label: &str, energy_kwh: &str| {
        let content = format!(
            "Session ID:           {name}\n\
             Charge Point:         {side_label}\n\
             Start Time:           2026-10-20 08:00:00\n\
             End Time:             2026-10-20 11:00:00\n\
             Total Energy:         {energy_kwh} kWh\n"
        );
        std::fs::write(dir.join(format!("{name}.txt")), content).unwrap();
    };

    write_txt(
        "session_side1_2026-10-20_08-00-00",
        "Side 1 (Right)",
        "18.500",
    );
    write_txt(
        "session_side1_2026-10-21_09-00-00",
        "Side 1 (Right)",
        "22.250",
    );
    write_txt(
        "session_side2_2026-10-22_14-00-00",
        "Side 2 (Left)",
        "11.200",
    );

    assert!(!dir.join("lifetime_energy.json").exists());

    let sessions = SessionStore::new_isolated(dir.clone(), true);
    let (tx1, _rx1) = tokio::sync::mpsc::channel(8);
    let (tx2, _rx2) = tokio::sync::mpsc::channel(8);
    let driver1 = Arc::new(DriverHandle::new_with_side(1, tx1));
    let driver2 = Arc::new(DriverHandle::new_with_side(2, tx2));

    let p1 = Arc::new(AppState::from_driver_with_sessions(
        driver1,
        env!("CARGO_PKG_VERSION"),
        sessions.clone(),
    ));
    let p2 = Arc::new(AppState::from_driver_with_sessions(
        driver2,
        env!("CARGO_PKG_VERSION"),
        sessions.clone(),
    ));
    let station = Arc::new(StationManager::new(p1, Some(p2)));

    // lifetime_energy.json was automatically created during startup backfill
    assert!(dir.join("lifetime_energy.json").exists());

    // Verify exposed values through the real HTTP REST router
    let router = greenup_link::api::build_router(station, HttpConfig::default());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    async fn get_json(addr: std::net::SocketAddr, path: &str) -> serde_json::Value {
        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        let req = format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
        stream.write_all(req.as_bytes()).await.unwrap();
        let mut buf = String::new();
        stream.read_to_string(&mut buf).await.unwrap();
        let body = buf.split("\r\n\r\n").nth(1).expect("HTTP response body");
        serde_json::from_str::<serde_json::Value>(body).expect("valid JSON body")
    }

    let m1 = get_json(addr, "/api/connectors/1/meter").await;
    let m2 = get_json(addr, "/api/connectors/2/meter").await;

    server.abort();

    assert!((m1["lifetime_energy_kwh"].as_f64().unwrap() - 40.75).abs() < 0.001);
    assert!((m2["lifetime_energy_kwh"].as_f64().unwrap() - 11.20).abs() < 0.001);
}

#[tokio::test]
async fn test_e2e_local_stop_state_m_and_resume_via_state_a() {
    // M3: Local stop (State:M) sets session_stopped=true; resuming goes M -> A -> B -> C -> E
    // cleanly without leaving stale stopped flags.
    let mut rig = TestRig::start(TestRigOptions::stock("058001")).await;
    rig.wait_ready(Duration::from_secs(10)).await;

    rig.trigger_p1(UserEvent::Plug).await;
    rig.wait_connector_state(1, "B", Duration::from_secs(4))
        .await;
    rig.trigger_p1(UserEvent::Charge).await;
    rig.wait_connector_charging(1, Duration::from_secs(9)).await;

    // Short press on front button -> decelerates through W -> State:M (session_stopped)
    rig.trigger_p1(UserEvent::ButtonShort).await;
    let stopped_snap = rig
        .wait_snapshot(Duration::from_secs(10), "State:M local stop", |s| {
            s.connectors[0].status.raw_code == "M"
        })
        .await;
    assert!(stopped_snap.connectors[0].status.session_stopped);
    assert!(!stopped_snap.connectors[0].status.charging);

    // Short press again -> resumes via State:A -> State:B -> State:C -> State:E
    rig.trigger_p1(UserEvent::ButtonShort).await;
    let resumed_snap = rig
        .wait_snapshot(
            Duration::from_secs(11),
            "Resumed charging after State:M",
            |s| s.connectors[0].status.charging && !s.connectors[0].status.session_stopped,
        )
        .await;
    assert_eq!(resumed_snap.connectors[0].status.raw_code, "E");

    rig.trigger_p1(UserEvent::Unplug).await;
    rig.wait_connector_state(1, "A", Duration::from_secs(4))
        .await;
    rig.shutdown();
}
