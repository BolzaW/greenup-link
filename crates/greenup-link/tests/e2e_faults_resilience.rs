mod common;

use common::{TestRig, TestRigOptions};
use greenup_simulator::worker::UserEvent;
use std::time::Duration;

#[tokio::test]
async fn test_e2e_fault_injection_clear_and_log_level_runtime_control() {
    let mut rig = TestRig::start(TestRigOptions::stock("058001")).await;
    rig.wait_ready(Duration::from_secs(10)).await;
    rig.wait_tic_detection_done(Duration::from_secs(10)).await;

    // 1. Inject safety fault E:0002 -> OCPP Faulted + human error_description
    rig.trigger_p1(UserEvent::Fault("0002".to_string())).await;
    let fault_snap = rig
        .wait_snapshot(Duration::from_secs(4), "Faulted on E:0002", |s| {
            s.connectors[0].status.error_code == "0002"
        })
        .await;
    assert_eq!(
        format!("{:?}", fault_snap.connectors[0].status.ocpp),
        "Faulted"
    );
    assert!(
        fault_snap.connectors[0]
            .status
            .error_description
            .as_deref()
            .map(|d| !d.is_empty())
            .unwrap_or(false),
        "Expected populated error_description for E:0002"
    );

    // 2. Clear fault -> back to State A / E:0000 / Available
    rig.trigger_p1(UserEvent::ClearFault).await;
    let recovered = rig
        .wait_snapshot(Duration::from_secs(5), "Recovered to E:0000 / A", |s| {
            s.connectors[0].status.error_code == "0000" && s.connectors[0].status.raw_code == "A"
        })
        .await;
    assert_eq!(
        format!("{:?}", recovered.connectors[0].status.ocpp),
        "Available"
    );

    // 3. Sleep & Wake sequence over REST
    let sleep_res = rig
        .http_post_json("/api/charge", r#"{"action":"sleep"}"#, &[])
        .await;
    assert_eq!(sleep_res.status, 200);
    rig.wait_connector_state(1, "Y", Duration::from_secs(4))
        .await;

    let wake_res = rig
        .http_post_json("/api/charge", r#"{"action":"wake"}"#, &[])
        .await;
    assert_eq!(wake_res.status, 200);
    rig.wait_connector_state(1, "A", Duration::from_secs(4))
        .await;

    // 4. Runtime log level switch & export check
    let lvl_res = rig
        .http_post_json("/api/logs/level", r#"{"level":"TRACE"}"#, &[])
        .await;
    assert_eq!(lvl_res.status, 200);
    let get_lvl: serde_json::Value = rig.http_get("/api/logs/level").await.json();
    assert_eq!(get_lvl["level"], "TRACE");

    let export_logs = rig.http_get("/api/logs/export").await;
    assert_eq!(export_logs.status, 200);
    assert!(!export_logs.body.is_empty());

    rig.shutdown();
}

#[tokio::test]
async fn test_e2e_watchdog_timeout_on_serial_silence() {
    // Configure very short 2-second watchdog timeout
    let mut opts = TestRigOptions::stock("058042");
    opts.watchdog_timeout_secs = 2;

    let mut rig = TestRig::start(opts).await;
    rig.wait_ready(Duration::from_secs(10)).await;

    // Abruptly abort the ATmega simulator worker -> PTY master closes & serial goes silent
    rig.abort_worker_only();

    // Driver watchdog / EOF disconnect detection marks USB status disconnected within ~3-4s
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        let s = rig.driver1.get_snapshot();
        if s.usb.status != greenup_driver::SerialStatus::UsbConnected {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "Expected driver USB status to leave UsbConnected after simulator worker stop"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test]
async fn test_e2e_mains_loss_during_active_charge_and_recovery() {
    // M1: Mains loss during active T2S charge emits E:0012 -> State:U (6.1s decel) -> State:V
    // and cleanly recovers after mains restoration.
    let mut rig = TestRig::start(TestRigOptions::stock("058001")).await;
    rig.wait_ready(Duration::from_secs(10)).await;

    rig.trigger_p1(UserEvent::Plug).await;
    rig.wait_connector_state(1, "B", Duration::from_secs(4))
        .await;
    rig.trigger_p1(UserEvent::Charge).await;
    rig.wait_connector_charging(1, Duration::from_secs(9)).await;

    // Cut mains during active charge -> E:0012 + State:U first (not instant State:V)
    rig.trigger_p1(UserEvent::Mains(false)).await;
    let u_snap = rig
        .wait_snapshot(
            Duration::from_secs(3),
            "E:0012 and State:U on active-charge mains loss",
            |s| {
                s.connectors[0].status.error_code == "0012"
                    && s.connectors[0].status.raw_code == "U"
            },
        )
        .await;
    assert_eq!(format!("{:?}", u_snap.connectors[0].status.ocpp), "Faulted");

    // After 6.1s deceleration in State:U -> transitions to State:V (unlocks & closes session)
    let v_snap = rig
        .wait_snapshot(Duration::from_secs(9), "State:V after State:U decel", |s| {
            s.connectors[0].status.raw_code == "V" && !s.connectors[0].status.charging
        })
        .await;
    assert_eq!(v_snap.connectors[0].status.error_code, "0012");
    assert_eq!(format!("{:?}", v_snap.connectors[0].status.ocpp), "Faulted");

    // Restore mains -> board soft-reboots and clears E:0012
    rig.trigger_p1(UserEvent::Mains(true)).await;
    rig.wait_snapshot(
        Duration::from_secs(8),
        "Recovered E:0000 after mains restore",
        |s| s.connectors[0].status.error_code == "0000" && s.connectors[0].status.raw_code != "V",
    )
    .await;

    rig.trigger_p1(UserEvent::Unplug).await;
    rig.wait_connector_state(1, "A", Duration::from_secs(4))
        .await;
    rig.shutdown();
}
