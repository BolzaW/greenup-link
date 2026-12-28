mod common;

use common::{TestRig, TestRigOptions};
use greenup_simulator::tic::{TicFeedMode, TicGridInput};
use greenup_simulator::worker::UserEvent;
use std::time::Duration;

#[tokio::test]
async fn test_e2e_stock_tic_detection_peak_hour_shedding_and_refresh_guard() {
    // 058001 has TIC hardware support
    let mut rig = TestRig::start(TestRigOptions::stock("058001")).await;
    rig.wait_ready(Duration::from_secs(10)).await;

    // Inject active Standard 9600-baud Linky TIC feed in Off-Peak (HC)
    rig.trigger_p1(UserEvent::TicGrid(TicGridInput {
        feed_mode: TicFeedMode::Standard9600,
        is_hc: true,
        pref_kva: 9,
        urms: [232, 230, 230],
        irms: [10, 0, 0],
        irms1: 10,
        sinsts: [2320, 0, 0],
        ..Default::default()
    }))
    .await;

    rig.wait_tic_detection_done(Duration::from_secs(12)).await;

    let snap = rig
        .wait_snapshot(Duration::from_secs(4), "TIC detected on 058001", |s| {
            s.connectors[0].grid.tic_connected && s.connectors[0].grid.tic_baud_rate == Some(9600)
        })
        .await;
    assert!(snap.connectors[0].grid.tic_connected);

    // Plug EV & start charging in Off-Peak (HC)
    rig.trigger_p1(UserEvent::Plug).await;
    rig.wait_connector_state(1, "B", Duration::from_secs(4))
        .await;

    // Attempting manual TIC refresh while connected must return 400 Bad Request
    let refresh_err = rig.http_post_text("/api/tic/refresh", "", &[]).await;
    assert_eq!(refresh_err.status, 400);

    rig.trigger_p1(UserEvent::Charge).await;
    rig.wait_connector_charging(1, Duration::from_secs(8)).await;

    // Switch TIC to Peak Hours (HP) without derogation -> stock T2S firmware halts charge (`E -> W -> B`)
    rig.trigger_p1(UserEvent::TicGrid(TicGridInput {
        feed_mode: TicFeedMode::Standard9600,
        is_hc: false,
        pref_kva: 9,
        urms: [232, 230, 230],
        irms: [10, 0, 0],
        irms1: 10,
        sinsts: [2320, 0, 0],
        ..Default::default()
    }))
    .await;
    rig.wait_connector_state(1, "B", Duration::from_secs(9))
        .await;

    // Unplug -> back to State A -> manual TIC refresh succeeds (200)
    rig.trigger_p1(UserEvent::Unplug).await;
    rig.wait_connector_state(1, "A", Duration::from_secs(4))
        .await;

    let refresh_ok = rig.http_post_text("/api/tic/refresh", "", &[]).await;
    assert_eq!(refresh_ok.status, 200);

    rig.shutdown();
}

#[tokio::test]
async fn test_e2e_custom_firmware_disabled_by_default_even_on_v00_board() {
    // Hardware runs CustomV00_11_91 (`V00.11.91`), while greenup-link has `custom_firmware = false`
    let mut opts = TestRigOptions::custom("058001");
    opts.link_custom_firmware = Some(false);
    let mut rig = TestRig::start(opts).await;
    rig.wait_ready(Duration::from_secs(10)).await;

    let st: serde_json::Value = rig.http_get("/api/station").await.json();
    assert_eq!(st["firmware_version"], "V00.11.91");
    assert_ne!(st["custom_firmware_active"], serde_json::json!(true));
    assert!(st["custom_firmware_about"].is_null());

    // /api/tic/mode and /api/tic/info must be rejected with 403 when custom FW is disabled
    assert_eq!(
        rig.http_post_json("/api/tic/mode", r#"{"mode":"telemetry_only"}"#, &[])
            .await
            .status,
        403
    );
    assert_eq!(rig.http_get("/api/tic/info").await.status, 403);

    rig.shutdown();
}

#[tokio::test]
async fn test_e2e_custom_firmware_v00_11_91_about_tic_modes_and_float_modulation() {
    // 3-phase 22kW 058002 with custom FW V00.11.91
    let mut rig = TestRig::start(TestRigOptions::custom("058002")).await;
    rig.wait_ready(Duration::from_secs(10)).await;

    // 1. Custom firmware About? + TICMode? auto-queried on init
    let snap = rig
        .wait_snapshot(Duration::from_secs(6), "custom_firmware_active", |s| {
            s.station.custom_firmware_active == Some(true)
                && s.station.custom_firmware_about.is_some()
        })
        .await;
    assert_eq!(snap.station.firmware_version, "V00.11.91");
    assert_eq!(
        snap.station
            .capabilities
            .as_ref()
            .map(|c| c.min_current_amps),
        Some(6)
    );
    assert_eq!(snap.connectors[0].control.min_allowed_amps, 6);
    assert!(snap
        .station
        .custom_firmware_about
        .as_deref()
        .unwrap_or("")
        .contains("Custom"));

    // 2. Inject rich Standard TIC telemetry
    rig.trigger_p1(UserEvent::TicGrid(TicGridInput {
        feed_mode: TicFeedMode::Standard9600,
        is_hc: false, // Peak hours!
        pref_kva: 12,
        urms: [231, 232, 229],
        irms: [8, 4, 2],
        irms1: 8,
        sinsts: [1848, 928, 458],
        ntarf: Some(2),
        ltarf: Some("HP BLEU".to_string()),
        east: Some(123456),
        ..Default::default()
    }))
    .await;

    // 3. Switch TIC operating mode to `telemetry_only` (mode 4) -> HP must NOT block charge!
    let mode_res = rig
        .http_post_json("/api/tic/mode", r#"{"mode":"telemetry_only"}"#, &[])
        .await;
    assert_eq!(mode_res.status, 200);

    let tic_snap = rig
        .wait_snapshot(
            Duration::from_secs(4),
            "operating_mode == TelemetryOnly",
            |s| {
                s.connectors[0].grid.operating_mode
                    == Some(greenup_protocol::custom::TicOperatingMode::TelemetryOnly)
            },
        )
        .await;
    assert_eq!(
        tic_snap.connectors[0].grid.operating_mode,
        Some(greenup_protocol::custom::TicOperatingMode::TelemetryOnly)
    );

    // Pull full TICInfo? telemetry over REST
    let pull_res = rig.http_post_text("/api/tic/info", "", &[]).await;
    assert_eq!(pull_res.status, 200);
    let info_snap = rig
        .wait_snapshot(Duration::from_secs(4), "TICInfo telemetry populated", |s| {
            s.connectors[0].grid.telemetry.is_some()
        })
        .await;
    assert!(info_snap.connectors[0].grid.telemetry.is_some());

    let get_tic_res = rig.http_get("/api/tic/info").await;
    assert_eq!(get_tic_res.status, 200);
    let tic_json: serde_json::Value = get_tic_res.json();
    assert_eq!(tic_json["operating_mode"], "telemetry_only");
    assert!(tic_json["telemetry"].is_object());

    // 4. Plug & charge EVEN DURING PEAK HOURS (`is_hc == false`) because mode is `telemetry_only`!
    rig.trigger_p1(UserEvent::Plug).await;
    rig.wait_connector_state(1, "B", Duration::from_secs(4))
        .await;
    rig.trigger_p1(UserEvent::Charge).await;
    rig.wait_connector_charging(1, Duration::from_secs(8)).await;

    // 5. Fine float current modulation (6.0A floor & 7.3A tenth-amp on 3-phase custom FW!)
    let res_6 = rig.http_post_text("/api/current/6.0", "", &[]).await;
    assert_eq!(res_6.status, 200);
    let s6 = rig
        .wait_snapshot(Duration::from_secs(6), "setpoint 6.0A & CCI ~6.0A", |s| {
            s.connectors[0].control.applied_limit_amps == 6
                && (s.connectors[0].meter.current_a - 6.0).abs() < 0.7
        })
        .await;
    assert_eq!(s6.connectors[0].control.applied_limit_amps, 6);

    let res_73 = rig.http_post_text("/api/current/7.3", "", &[]).await;
    assert_eq!(res_73.status, 200);
    let s73 = rig
        .wait_snapshot(
            Duration::from_secs(6),
            "setpoint_amps_f ~7.3 & CCI ~7.3",
            |s| {
                s.connectors[0]
                    .control
                    .setpoint_amps_f
                    .map(|v| (v - 7.3).abs() < 0.05)
                    .unwrap_or(false)
                    && (s.connectors[0].meter.current_a - 7.3).abs() < 0.7
            },
        )
        .await;
    assert!((s73.connectors[0].control.setpoint_amps_f.unwrap() - 7.3).abs() < 0.05);

    rig.trigger_p1(UserEvent::Unplug).await;
    rig.shutdown();
}

#[tokio::test]
async fn test_e2e_custom_tic_refresh_honors_configurable_interval() {
    let mut opts = TestRigOptions::custom("058001");
    opts.auto_pull_tic = false;
    opts.tic_pull_interval_secs = 2;

    let mut rig = TestRig::start(opts).await;
    rig.wait_ready(Duration::from_secs(10)).await;

    // Wait for initial post-init TICInfo? snapshot so cache timestamp is populated
    rig.wait_snapshot(Duration::from_secs(6), "initial TICInfo populated", |s| {
        s.station.custom_firmware_active == Some(true) && s.connectors[0].grid.telemetry.is_some()
    })
    .await;

    // 1. Immediate POST /api/tic/refresh is served from cache (< 2s)
    let cached_res = rig.http_post_text("/api/tic/refresh", "", &[]).await;
    assert_eq!(cached_res.status, 200);
    let cached_json: serde_json::Value = cached_res.json();
    assert_eq!(cached_json["cached"], true);
    assert_eq!(cached_json["message"], "TICInfo cache is fresh (< 2s)");

    // 2. Inject updated TIC telemetry and wait until the 2s TTL expires
    rig.trigger_p1(UserEvent::TicGrid(TicGridInput {
        feed_mode: TicFeedMode::Standard9600,
        is_hc: true,
        pref_kva: 9,
        urms: [231, 230, 230],
        irms: [10, 0, 0],
        irms1: 10,
        sinsts: [2400, 0, 0],
        ..Default::default()
    }))
    .await;

    tokio::time::sleep(Duration::from_millis(2200)).await;

    // 3. POST /api/tic/refresh now sends a fresh TICInfo? query and updates telemetry
    let fresh_res = rig.http_post_text("/api/tic/refresh", "", &[]).await;
    assert_eq!(fresh_res.status, 200);
    let fresh_json: serde_json::Value = fresh_res.json();
    assert!(fresh_json.get("cached").is_none());
    assert_eq!(fresh_json["message"], "TICInfo? query sent");

    let snap = rig
        .wait_snapshot(
            Duration::from_secs(4),
            "TICInfo SINSTS updated to 2400",
            |s| {
                s.connectors[0]
                    .grid
                    .telemetry
                    .as_ref()
                    .and_then(|t| t.fields.get("SINSTS"))
                    == Some(&greenup_protocol::custom::TicValue::Int(2400))
            },
        )
        .await;
    assert_eq!(
        snap.connectors[0]
            .grid
            .telemetry
            .as_ref()
            .and_then(|t| t.fields.get("SINSTS")),
        Some(&greenup_protocol::custom::TicValue::Int(2400))
    );

    rig.shutdown();
}

#[tokio::test]
async fn test_e2e_custom_auto_pull_tic_uses_configured_interval() {
    let mut opts = TestRigOptions::custom("058001");
    opts.auto_pull_tic = true;
    opts.tic_pull_interval_secs = 2;

    let mut rig = TestRig::start(opts).await;
    rig.wait_ready(Duration::from_secs(10)).await;

    rig.wait_snapshot(Duration::from_secs(6), "custom_firmware_active", |s| {
        s.station.custom_firmware_active == Some(true)
    })
    .await;

    // Inject new TIC telemetry WITHOUT calling /api/tic/refresh or /api/tic/info
    rig.trigger_p1(UserEvent::TicGrid(TicGridInput {
        feed_mode: TicFeedMode::Standard9600,
        is_hc: false,
        pref_kva: 12,
        urms: [234, 230, 230],
        irms: [15, 0, 0],
        irms1: 15,
        sinsts: [3456, 0, 0],
        ..Default::default()
    }))
    .await;

    // Periodic poller configured at 2s must automatically pull TICInfo?
    let snap = rig
        .wait_snapshot(
            Duration::from_secs(5),
            "auto_pull_tic updated SINSTS=3456",
            |s| {
                s.connectors[0]
                    .grid
                    .telemetry
                    .as_ref()
                    .and_then(|t| t.fields.get("SINSTS"))
                    == Some(&greenup_protocol::custom::TicValue::Int(3456))
            },
        )
        .await;
    assert_eq!(
        snap.connectors[0]
            .grid
            .telemetry
            .as_ref()
            .and_then(|t| t.fields.get("SINSTS")),
        Some(&greenup_protocol::custom::TicValue::Int(3456))
    );

    rig.shutdown();
}

#[tokio::test]
async fn test_e2e_three_phase_tic_auto_voltage_and_external_override() {
    let mut opts = TestRigOptions::custom("058002"); // 3-phase 22kW
    opts.auto_pull_tic = true;
    opts.tic_pull_interval_secs = 2;
    opts.auto_voltage_from_tic = true;

    let mut rig = TestRig::start(opts).await;
    rig.wait_ready(Duration::from_secs(10)).await;

    // 1. Inject asymmetric Standard 3-phase Linky TIC voltages
    rig.trigger_p1(UserEvent::TicGrid(TicGridInput {
        feed_mode: TicFeedMode::Standard9600,
        is_hc: true,
        pref_kva: 18,
        urms: [231, 232, 229],
        irms: [6, 4, 2],
        irms1: 6,
        sinsts: [1386, 928, 458],
        ..Default::default()
    }))
    .await;

    // 2. auto_pull_tic populates URMS1..3 -> voltage_source becomes "tic"
    let snap = rig
        .wait_snapshot(
            Duration::from_secs(6),
            "TIC auto-voltage [231, 232, 229] active",
            |s| {
                let m = &s.connectors[0].meter;
                m.voltage_source == "tic" && m.voltages_v == [231.0, 232.0, 229.0]
            },
        )
        .await;
    assert_eq!(
        snap.connectors[0].meter.voltage_sources,
        ["tic", "tic", "tic"]
    );

    // 3. Start 3-phase charging and verify active power matches U1*I1 + U2*I2 + U3*I3
    rig.trigger_p1(UserEvent::Plug).await;
    rig.wait_connector_state(1, "B", Duration::from_secs(4))
        .await;
    rig.trigger_p1(UserEvent::Charge).await;
    rig.wait_connector_charging(1, Duration::from_secs(8)).await;

    let charging = rig
        .wait_snapshot(Duration::from_secs(6), "3-phase currents active", |s| {
            let c = &s.connectors[0].meter.currents_a;
            c[0] > 1.0 && c[1] > 1.0 && c[2] > 1.0
        })
        .await;
    let m = &charging.connectors[0].meter;
    let expected_w = 231.0 * m.currents_a[0] + 232.0 * m.currents_a[1] + 229.0 * m.currents_a[2];
    assert!(
        (m.power_w - expected_w).abs() < 2.0,
        "Expected P ≈ {:.1} W (U1*I1+U2*I2+U3*I3), got {:.1} W",
        expected_w,
        m.power_w
    );

    // 4. REST external override on L1 takes priority over TIC while L2/L3 remain "tic"
    let ov_res = rig
        .http_post_json(
            "/api/voltage",
            r#"{"voltage_l1": 240.0, "ttl_seconds": 60}"#,
            &[],
        )
        .await;
    assert_eq!(ov_res.status, 200);
    let ov_snap = rig.snapshot();
    assert_eq!(
        ov_snap.connectors[0].meter.voltages_v,
        [240.0, 232.0, 229.0]
    );
    assert_eq!(
        ov_snap.connectors[0].meter.voltage_sources,
        ["external", "tic", "tic"]
    );
    assert_eq!(ov_snap.connectors[0].meter.voltage_source, "external");

    // 5. Clearing external L1 (ttl_seconds: 0) falls back immediately to fresh TIC URMS1 (231.0V)
    let clr_res = rig
        .http_post_json(
            "/api/voltage",
            r#"{"voltage_l1": 230.0, "ttl_seconds": 0}"#,
            &[],
        )
        .await;
    assert_eq!(clr_res.status, 200);
    let clr_snap = rig.snapshot();
    assert_eq!(
        clr_snap.connectors[0].meter.voltages_v,
        [231.0, 232.0, 229.0]
    );
    assert_eq!(
        clr_snap.connectors[0].meter.voltage_sources,
        ["tic", "tic", "tic"]
    );
    assert_eq!(clr_snap.connectors[0].meter.voltage_source, "tic");

    rig.trigger_p1(UserEvent::Unplug).await;
    rig.shutdown();
}

#[tokio::test]
async fn test_e2e_three_phase_tic_phase_order_remapping() {
    let mut opts_tri = TestRigOptions::custom("058002");
    opts_tri.auto_pull_tic = true;
    opts_tri.tic_pull_interval_secs = 2;
    opts_tri.auto_voltage_from_tic = true;
    opts_tri.tic_phase_order = [2, 3, 1]; // station L1->URMS2, L2->URMS3, L3->URMS1

    let mut rig_tri = TestRig::start(opts_tri).await;
    rig_tri.wait_ready(Duration::from_secs(10)).await;

    rig_tri
        .trigger_p1(UserEvent::TicGrid(TicGridInput {
            feed_mode: TicFeedMode::Standard9600,
            is_hc: true,
            pref_kva: 18,
            urms: [226, 238, 231],
            irms: [6, 4, 2],
            irms1: 6,
            sinsts: [1356, 952, 462],
            ..Default::default()
        }))
        .await;

    let snap = rig_tri
        .wait_snapshot(
            Duration::from_secs(6),
            "remapped TIC voltages [238, 231, 226]",
            |s| {
                let m = &s.connectors[0].meter;
                m.voltage_source == "tic" && m.voltages_v == [238.0, 231.0, 226.0]
            },
        )
        .await;
    assert_eq!(
        snap.connectors[0].meter.voltage_sources,
        ["tic", "tic", "tic"]
    );

    rig_tri.shutdown();
}

#[tokio::test]
async fn test_e2e_stock_tic_low_capacity_shedding_and_fm2_disable_during_hc() {
    // Stock 058001 (1-phase, TIC-capable) covering critical fidelity fixes C1 & C2:
    // - C2: REST charge disable (FM2:1 + DNOK) must stop & hold charge even while TIC is in HC.
    // - C1: TIC headroom dropping below 8A must pause cleanly (E -> W -> B, E:0000) without E:0010 fault.
    let mut rig = TestRig::start(TestRigOptions::stock("058001")).await;
    rig.wait_ready(Duration::from_secs(10)).await;

    // 1. Inject Historic 1200-baud Linky TIC in Off-Peak (HC) with ample headroom (90A subscription)
    rig.trigger_p1(UserEvent::TicGrid(TicGridInput {
        feed_mode: TicFeedMode::Historic1200,
        is_hc: true,
        isousc: 90,
        iinst: [10, 0, 0],
        ..Default::default()
    }))
    .await;

    rig.wait_tic_detection_done(Duration::from_secs(12)).await;

    // 2. Plug EV and start charging in HC
    rig.trigger_p1(UserEvent::Plug).await;
    rig.wait_connector_state(1, "B", Duration::from_secs(4))
        .await;
    rig.trigger_p1(UserEvent::Charge).await;
    rig.wait_connector_charging(1, Duration::from_secs(8)).await;

    // 3. C2: Disable charge via REST (FM2:1 + DNOK) while TIC is active in Off-Peak (HC)
    let dis_res = rig
        .http_post_json("/api/charge", r#"{"action":"disable"}"#, &[])
        .await;
    assert_eq!(dis_res.status, 200);

    // Must decelerate cleanly (E -> W -> B) and stay held in State B despite TIC HC
    rig.wait_connector_state(1, "B", Duration::from_secs(9))
        .await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let held_snap = rig.snapshot();
    assert_eq!(held_snap.connectors[0].status.raw_code, "B");
    assert!(!held_snap.connectors[0].status.charging);
    assert_eq!(held_snap.connectors[0].status.error_code, "0000");

    // 4. Re-enable charge via REST (FM2:0 + DOK) and wait for active current draw
    let en_res = rig
        .http_post_json("/api/charge", r#"{"action":"enable"}"#, &[])
        .await;
    assert_eq!(en_res.status, 200);
    rig.wait_connector_charging(1, Duration::from_secs(8)).await;

    let active_snap = rig
        .wait_snapshot(
            Duration::from_secs(6),
            "active charging current > 5A",
            |s| s.connectors[0].meter.current_a > 5.0,
        )
        .await;
    let ev_a = active_snap.connectors[0].meter.current_a.round() as u16;

    // 5. C1: Drop TIC headroom below 8A without exceeding 125% overload:
    //    isousc = 90 => base_85 = 76; iinst = 72 + ev_a => CCTIC = 4A < 8A, iinst < 112.5A.
    rig.trigger_p1(UserEvent::TicGrid(TicGridInput {
        feed_mode: TicFeedMode::Historic1200,
        is_hc: true,
        isousc: 90,
        iinst: [72 + ev_a, 0, 0],
        ..Default::default()
    }))
    .await;

    // Must shed cleanly to State B with NO fault (E:0000) instead of crashing into E:0010
    rig.wait_connector_state(1, "B", Duration::from_secs(15))
        .await;
    let shed_snap = rig.snapshot();
    assert_eq!(shed_snap.connectors[0].status.raw_code, "B");
    assert!(!shed_snap.connectors[0].status.charging);
    assert_eq!(shed_snap.connectors[0].status.error_code, "0000");

    rig.trigger_p1(UserEvent::Unplug).await;
    rig.shutdown();
}

#[tokio::test]
async fn test_e2e_mono_station_on_three_phase_linky_tic_phase_remapping() {
    // C4: A 1-phase station (058001) wired to phase L2 of a 3-phase Linky meter must
    // still receive URMS1/URMS2/URMS3 from TICInfo? and apply URMS2 via tic_phase_order = [2, 2, 2].
    let mut opts = TestRigOptions::custom("058001");
    opts.auto_pull_tic = true;
    opts.tic_pull_interval_secs = 2;
    opts.auto_voltage_from_tic = true;
    opts.tic_phase_order = [2, 2, 2];

    let mut rig = TestRig::start(opts).await;
    rig.wait_ready(Duration::from_secs(10)).await;

    rig.trigger_p1(UserEvent::TicGrid(TicGridInput {
        feed_mode: TicFeedMode::Standard9600,
        is_hc: true,
        pref_kva: 18,
        urms: [226, 239, 231],
        irms: [6, 4, 2],
        irms1: 6,
        sinsts: [1356, 956, 462],
        ..Default::default()
    }))
    .await;

    let snap = rig
        .wait_snapshot(
            Duration::from_secs(6),
            "1-phase station auto-voltage from 3-phase Linky URMS2 (239V)",
            |s| {
                let m = &s.connectors[0].meter;
                m.voltage_source == "tic" && (m.voltage_v - 239.0).abs() < 0.05
            },
        )
        .await;
    assert_eq!(snap.connectors[0].meter.voltage_v, 239.0);
    assert_eq!(snap.connectors[0].meter.voltage_source, "tic");

    let tic_res = rig.http_get("/api/tic/info").await;
    assert_eq!(tic_res.status, 200);
    let tic_json: serde_json::Value = tic_res.json();
    assert_eq!(tic_json["telemetry"]["fields"]["URMS1"], 226);
    assert_eq!(tic_json["telemetry"]["fields"]["URMS2"], 239);
    assert_eq!(tic_json["telemetry"]["fields"]["URMS3"], 231);

    rig.shutdown();
}

#[tokio::test]
async fn test_e2e_custom_v00_11_92_eeprom_counters_startup_sync_and_v91_retrocompat() {
    // 1. V00.11.92 with stateless/OverlayFS session store (enable_sessions = false)
    //    must still recover lifetime_energy_wh at startup and expose lifetime_sessions.
    let mut opts92 = TestRigOptions::custom_v00_11_92("058001");
    opts92.enable_sessions = false;
    opts92.initial_eeprom_sessions = 810;
    opts92.initial_eeprom_energy_wh = 450_000;

    let mut rig92 = TestRig::start(opts92).await;
    rig92.wait_ready(Duration::from_secs(10)).await;

    let snap92 = rig92
        .wait_snapshot(
            Duration::from_secs(6),
            "V00.11.92 EEPROM counters synced at startup",
            |s| {
                s.station.firmware_version == "V00.11.92"
                    && s.connectors[0].meter.lifetime_sessions == Some(810)
                    && (s.connectors[0].meter.lifetime_energy_wh - 450_000.0).abs() < 0.5
            },
        )
        .await;
    assert_eq!(snap92.connectors[0].meter.lifetime_sessions, Some(810));
    assert_eq!(snap92.connectors[0].meter.lifetime_energy_wh, 450_000.0);

    // /api/driver/raw?side=1 exposes raw custom counters
    let raw_json: serde_json::Value = rig92.http_get("/api/driver/raw?side=1").await.json();
    assert_eq!(raw_json["atmega"]["custom"]["session_count"], 810);
    assert_eq!(raw_json["atmega"]["custom"]["total_energy_wh"], 450000);

    // Plugging an EV (State:A -> B) automatically refreshes SessionCount? -> 811
    rig92.trigger_p1(UserEvent::Plug).await;
    let after_plug = rig92
        .wait_snapshot(
            Duration::from_secs(6),
            "lifetime_sessions incremented to 811 after Plug",
            |s| s.connectors[0].meter.lifetime_sessions == Some(811),
        )
        .await;
    assert_eq!(after_plug.connectors[0].meter.lifetime_sessions, Some(811));
    rig92.trigger_p1(UserEvent::Unplug).await;
    rig92.shutdown();

    // 2. V00.11.91 retro-compatibility: must NOT query SessionCount?/TotalEnergy?
    //    and must omit meter.lifetime_sessions from REST JSON.
    let mut rig91 = TestRig::start(TestRigOptions::custom("058001")).await;
    rig91.wait_ready(Duration::from_secs(10)).await;
    let _ = rig91
        .wait_snapshot(Duration::from_secs(6), "V00.11.91 active", |s| {
            s.station.custom_firmware_active == Some(true)
                && s.station.custom_firmware_about.is_some()
        })
        .await;

    let st91: serde_json::Value = rig91.http_get("/api/status").await.json();
    assert!(
        st91["connectors"][0]["meter"]
            .get("lifetime_sessions")
            .is_none(),
        "V00.11.91 must omit meter.lifetime_sessions, got: {}",
        st91["connectors"][0]["meter"]
    );
    let raw91: serde_json::Value = rig91.http_get("/api/driver/raw?side=1").await.json();
    assert!(raw91["atmega"]["custom"]["session_count"].is_null());
    assert!(raw91["atmega"]["custom"]["total_energy_wh"].is_null());

    rig91.shutdown();
}
