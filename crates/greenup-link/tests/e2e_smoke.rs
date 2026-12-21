mod common;

use common::{TestRig, TestRigOptions};
use greenup_simulator::worker::UserEvent;
use std::time::Duration;

#[tokio::test]
async fn test_rig_smoke_boot_rest_plug_charge_unplug() {
    let mut rig = TestRig::start(TestRigOptions::stock("058042")).await;
    rig.wait_ready(Duration::from_secs(10)).await;

    let res = rig.http_get("/api/state").await;
    assert_eq!(res.status, 200);
    let body: serde_json::Value = res.json();
    assert_eq!(body["station"]["model"], "058042");
    assert_eq!(body["station"]["firmware_version"], "V01.19.02");
    assert_eq!(body["connectors"][0]["status"]["raw_code"], "A");

    let station_res = rig.http_get("/api/station").await;
    assert_eq!(station_res.status, 200);
    let station_body: serde_json::Value = station_res.json();
    assert_eq!(station_body["model"], "058042");

    // Open live log SSE stream before plugging EV
    let mut sse = rig.open_sse("/api/logs/stream", &[]).await;

    // Plug T2S EV (State B) & start charging (State E with FM2=0)
    rig.trigger_p1(UserEvent::Plug).await;
    rig.wait_connector_state(1, "B", Duration::from_secs(4))
        .await;

    rig.trigger_p1(UserEvent::Charge).await;
    rig.wait_connector_charging(1, Duration::from_secs(8)).await;

    // Verify /api/connectors/1 shows active charging & measured current > 0
    let conn_res = rig.http_get("/api/connectors/1").await;
    assert_eq!(conn_res.status, 200);
    let conn: serde_json::Value = conn_res.json();
    assert_eq!(conn["status"]["raw_code"], "E");
    assert_eq!(conn["status"]["charging"], true);
    assert!(conn["meter"]["power_w"].as_f64().unwrap() > 100.0);

    // Wait for at least one SSE log event from the serial/station layer
    let ev = sse.next_event(Duration::from_secs(3)).await;
    assert!(
        ev.is_some(),
        "Expected live SSE event from /api/logs/stream"
    );

    // Unplug EV -> session ticket L + back to A
    rig.trigger_p1(UserEvent::Unplug).await;
    rig.wait_connector_state(1, "A", Duration::from_secs(4))
        .await;

    rig.shutdown();
}
