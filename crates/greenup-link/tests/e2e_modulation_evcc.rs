mod common;

use common::{TestRig, TestRigOptions};
use greenup_simulator::worker::UserEvent;
use std::time::Duration;

#[tokio::test]
async fn test_e2e_evcc_dynamic_modulation_cable_clamp_and_voltage() {
    let mut rig = TestRig::start(TestRigOptions::stock("058001")).await;
    rig.wait_ready(Duration::from_secs(10)).await;
    rig.wait_tic_detection_done(Duration::from_secs(10)).await;

    // 1. Plug EV with a 13A Type 2 cable on a 32A station
    rig.trigger_p1(UserEvent::PlugCable(13)).await;
    rig.wait_connector_state(1, "B", Duration::from_secs(4)).await;
    rig.trigger_p1(UserEvent::Charge).await;
    rig.wait_connector_charging(1, Duration::from_secs(8)).await;

    // Request 24A via API -> desired setpoint is 24, but board clamps applied limit to 13A cable!
    let mod24 = rig.http_post_text("/api/current/24", "", &[]).await;
    assert_eq!(mod24.status, 200);

    let clamped = rig
        .wait_snapshot(Duration::from_secs(4), "setpoint=24, applied<=13", |s| {
            s.connectors[0].control.setpoint_amps == 24
                && s.connectors[0].control.applied_limit_amps == 13
        })
        .await;
    assert!(clamped.connectors[0].meter.current_a <= 13.5);

    // Now reduce setpoint below cable limit to 10A -> board applies 10A
    let mod10 = rig.http_post_text("/api/current/10", "", &[]).await;
    assert_eq!(mod10.status, 200);
    let at10 = rig
        .wait_snapshot(Duration::from_secs(6), "applied=10 & current ~10A", |s| {
            s.connectors[0].control.applied_limit_amps == 10
                && (s.connectors[0].meter.current_a - 10.0).abs() < 0.8
        })
        .await;
    assert_eq!(at10.connectors[0].control.setpoint_amps, 10);

    // 2. External voltage injection via /api/voltage
    let volt_res = rig
        .http_post_json("/api/voltage", r#"{"voltage":240.0,"ttl_seconds":10}"#, &[])
        .await;
    assert_eq!(volt_res.status, 200);

    let volt_snap = rig
        .wait_snapshot(Duration::from_secs(4), "voltage_v == 240.0", |s| {
            (s.connectors[0].meter.voltage_v - 240.0).abs() < 0.1
        })
        .await;
    assert_eq!(volt_snap.connectors[0].meter.voltage_source, "external");

    // 3. EVCC disable/enable (`FM2OK` -> W -> B / `FM2NOK` -> C -> E)
    let disable_res = rig
        .http_post_json("/api/charge", r#"{"action":"disable"}"#, &[])
        .await;
    assert_eq!(disable_res.status, 200);
    rig.wait_connector_state(1, "B", Duration::from_secs(9)).await;

    let enable_res = rig
        .http_post_json("/api/charge", r#"{"action":"enable"}"#, &[])
        .await;
    assert_eq!(enable_res.status, 200);
    rig.wait_connector_charging(1, Duration::from_secs(8)).await;

    // 4. Put station in unsupported FM:4 during active charge:
    // FM:4 triggers transition into State:W (not charging), where greenup-link enforces FM:1 and preserves CC:10A.
    let fm4 = rig.http_post_text("/api/command", "FM:4", &[]).await;
    assert_eq!(fm4.status, 200);
    rig.wait_snapshot(Duration::from_secs(4), "FM:4 drops charge into W", |s| {
        !s.connectors[0].status.charging
    })
    .await;
    rig.wait_snapshot(Duration::from_secs(9), "FM:1 auto-enforced preserving CC=10A", |s| {
        s.connectors[0].status.charging && s.connectors[0].control.applied_limit_amps == 10
    })
    .await;
    let raw_after_fm1: serde_json::Value = rig.http_get("/api/driver/raw?side=1").await.json();
    assert_eq!(raw_after_fm1["atmega"]["fm"], "1");

    // Suspend via `CAUNOK`, lock via planning (`PAOK`), then verify `standalone` clears locks and resumes charging at 10A
    let _ = rig
        .http_post_json("/api/charge", r#"{"action":"suspend"}"#, &[])
        .await;
    rig.wait_connector_state(1, "B", Duration::from_secs(9)).await;
    let _ = rig.http_post_text("/api/command", "PAOK", &[]).await;
    let standalone = rig
        .http_post_json("/api/charge", r#"{"action":"standalone"}"#, &[])
        .await;
    assert_eq!(standalone.status, 200);
    let resumed = rig.wait_connector_charging(1, Duration::from_secs(8)).await;
    assert_eq!(resumed.connectors[0].control.applied_limit_amps, 10);

    rig.trigger_p1(UserEvent::Unplug).await;
    rig.shutdown();
}
