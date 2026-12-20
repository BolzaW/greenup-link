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
