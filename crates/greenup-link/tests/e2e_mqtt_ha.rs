mod common;

use common::{TestRig, TestRigOptions};
use greenup_simulator::worker::UserEvent;
use std::time::Duration;

#[tokio::test]
async fn test_e2e_mqtt_discovery_telemetry_inbound_commands_and_reconnect() {
    let mut opts = TestRigOptions::custom("058001");
    opts.enable_mqtt = true;
    opts.mqtt_username = Some("ha-bridge".to_string());
    opts.api_token = Some("mqtt-secret-pass".to_string());
    opts.mqtt_base_topic = "greenup_e2e".to_string();
    opts.mqtt_ha_discovery = true;

    let mut rig = TestRig::start(opts).await;
    rig.wait_ready(Duration::from_secs(10)).await;

    let broker = rig.mqtt_broker.clone().expect("embedded MQTT broker");

    // 1. Verify availability = online & credentials passed in CONNECT + LWT configured
    let avail = broker
        .wait_for_topic("greenup_e2e/availability", Duration::from_secs(8))
        .await;
    assert_eq!(avail, "online");

    let conns = broker.connections();
    assert!(!conns.is_empty());
    assert_eq!(conns[0].username.as_deref(), Some("ha-bridge"));
    assert_eq!(conns[0].password.as_deref(), Some("mqtt-secret-pass"));
    assert_eq!(
        conns[0].will_topic.as_deref(),
        Some("greenup_e2e/availability")
    );
    assert_eq!(conns[0].will_payload.as_deref(), Some("offline"));

    // 2. Wait for command subscriptions & Home Assistant discovery configs
    broker
        .wait_for_subscription(
            "greenup_e2e/connector/+/control/setpoint_amps/set",
            Duration::from_secs(5),
        )
        .await;

    let ha_msg = broker
        .wait_for_publish(Duration::from_secs(5), |m| {
            m.topic.starts_with("homeassistant/") && m.topic.ends_with("/config")
        })
        .await;
    assert!(ha_msg.payload.contains("greenup_e2e"));

    let model_msg = broker
        .wait_for_publish(Duration::from_secs(5), |m| {
            m.topic == "greenup_e2e/station/model" && m.payload == "058001"
        })
        .await;
    assert_eq!(model_msg.payload, "058001");

    // 3. Inbound MQTT commands over TCP: set current 14.5A (custom float) + external voltage 238.5V
    broker.send_publish("greenup_e2e/connector/1/control/setpoint_amps/set", "14.5");
    rig.wait_snapshot(Duration::from_secs(5), "MQTT setpoint_amps_f 14.5", |s| {
        s.connectors[0]
            .control
            .setpoint_amps_f
            .map(|v| (v - 14.5).abs() < 0.05)
            .unwrap_or(false)
    })
    .await;

    broker.send_publish("greenup_e2e/station/voltage/set", "238.5");
    rig.wait_snapshot(Duration::from_secs(4), "MQTT voltage 238.5", |s| {
        (s.connectors[0].meter.voltage_v - 238.5).abs() < 0.1
    })
    .await;

    // 3b. Inbound MQTT lifetime energy restore + monotonic guard
    broker.send_publish(
        "greenup_e2e/connector/1/meter/lifetime_energy_kwh/set",
        "123.45",
    );
    let lifetime_pub = broker
        .wait_for_topic_value(
            "greenup_e2e/connector/1/meter/lifetime_energy_kwh",
            "123.450",
            Duration::from_secs(5),
        )
        .await;
    assert_eq!(lifetime_pub.payload, "123.450");

    // Non-forced decrease must be ignored
    broker.send_publish(
        "greenup_e2e/connector/1/meter/lifetime_energy_kwh/set",
        "10.0",
    );
    tokio::time::sleep(Duration::from_millis(600)).await;
    let snap_after = rig.snapshot();
    assert!((snap_after.connectors[0].meter.lifetime_energy_kwh - 123.45).abs() < 0.01);

    // Forced decrease via JSON payload succeeds
    broker.send_publish(
        "greenup_e2e/connector/1/meter/lifetime_energy_wh/set",
        r#"{"energy_wh": 50000.0, "force": true}"#,
    );
    let forced_pub = broker
        .wait_for_topic_value(
            "greenup_e2e/connector/1/meter/lifetime_energy_kwh",
            "50.000",
            Duration::from_secs(5),
        )
        .await;
    assert_eq!(forced_pub.payload, "50.000");

    // 4. Inbound MQTT TIC operating mode switch (`telemetry_only`)
    broker.send_publish(
        "greenup_e2e/connector/1/grid/operating_mode/set",
        "telemetry_only",
    );
    let mode_pub = broker
        .wait_for_topic_value(
            "greenup_e2e/connector/1/grid/operating_mode",
            "telemetry_only",
            Duration::from_secs(5),
        )
        .await;
    assert_eq!(mode_pub.payload, "telemetry_only");

    // 5. Vehicle charge state updates propagate live to MQTT topics
    rig.trigger_p1(UserEvent::Plug).await;
    let raw_b = broker
        .wait_for_publish(Duration::from_secs(5), |m| {
            m.topic == "greenup_e2e/connector/1/status/raw_code" && m.payload == "B"
        })
        .await;
    assert_eq!(raw_b.payload, "B");

    // 6. Broker disconnect triggers LWT offline & client automatically reconnects with online
    broker.force_drop_clients();
    let offline_lwt = broker
        .wait_for_publish(Duration::from_secs(5), |m| {
            m.topic == "greenup_e2e/availability" && m.payload == "offline"
        })
        .await;
    assert_eq!(offline_lwt.payload, "offline");

    // Wait for automatic reconnect to publish "online" again
    let prev_conns = broker.connections().len();
    let deadline = std::time::Instant::now() + Duration::from_secs(12);
    loop {
        if broker.connections().len() > prev_conns {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "MQTT client did not reconnect after forced disconnect"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    rig.trigger_p1(UserEvent::Unplug).await;
    rig.shutdown();
}

#[tokio::test]
async fn test_e2e_mqtt_ha_v00_11_92_lifetime_sessions_and_tic_availability_purge() {
    use greenup_simulator::tic::{TicFeedMode, TicGridInput};

    let mut opts = TestRigOptions::custom_v00_11_92("058001");
    opts.initial_eeprom_sessions = 42;
    opts.initial_eeprom_energy_wh = 120_000;
    opts.auto_pull_tic = true;
    opts.tic_pull_interval_secs = 2;
    opts.enable_mqtt = true;
    opts.mqtt_base_topic = "greenup_v92".to_string();
    opts.mqtt_ha_discovery = true;

    let mut rig = TestRig::start(opts).await;
    rig.wait_ready(Duration::from_secs(10)).await;
    let broker = rig.mqtt_broker.as_ref().unwrap().clone();

    // 1. Lifetime sessions published over MQTT and discovered in Home Assistant
    let sess_pub = broker
        .wait_for_publish(Duration::from_secs(8), |m| {
            m.topic == "greenup_v92/connector/1/meter/lifetime_sessions" && m.payload == "42"
        })
        .await;
    assert_eq!(sess_pub.payload, "42");

    let ha_sess = broker
        .wait_for_publish(Duration::from_secs(8), |m| {
            m.topic.starts_with("homeassistant/sensor/greenup_")
                && m.topic.ends_with("/point_1_lifetime_sessions/config")
        })
        .await;
    let ha_sess_json: serde_json::Value = serde_json::from_str(&ha_sess.payload).unwrap();
    assert_eq!(
        ha_sess_json["state_topic"],
        "greenup_v92/connector/1/meter/lifetime_sessions"
    );

    // 2. Inject TIC feed -> MQTT publishes TIC fields & HA sensor with dual availability
    rig.trigger_p1(UserEvent::TicGrid(TicGridInput {
        feed_mode: TicFeedMode::Standard9600,
        is_hc: true,
        pref_kva: 9,
        urms: [231, 230, 230],
        irms: [6, 0, 0],
        irms1: 6,
        sinsts: [1386, 0, 0],
        ..Default::default()
    }))
    .await;

    let urms_pub = broker
        .wait_for_publish(Duration::from_secs(8), |m| {
            m.topic == "greenup_v92/connector/1/grid/tic/urms1" && m.payload == "231"
        })
        .await;
    assert_eq!(urms_pub.payload, "231");

    let ha_tic = broker
        .wait_for_publish(Duration::from_secs(8), |m| {
            m.topic.starts_with("homeassistant/sensor/greenup_")
                && m.topic.ends_with("/point_1_tic_urms1/config")
        })
        .await;
    let ha_tic_json: serde_json::Value = serde_json::from_str(&ha_tic.payload).unwrap();
    assert_eq!(ha_tic_json["availability_mode"], "all");
    let avail = ha_tic_json["availability"].as_array().unwrap();
    assert_eq!(avail.len(), 2);
    assert_eq!(avail[0]["topic"], "greenup_v92/availability");
    assert_eq!(
        avail[1]["topic"],
        "greenup_v92/connector/1/grid/tic_connected"
    );

    // 3. Disable TIC (TICMode:0 -> TICInfo:AUCUN) -> retained TIC field topic is purged with ""
    let res = rig
        .http_post_json("/api/tic/mode", r#"{"mode":"disabled"}"#, &[])
        .await;
    assert_eq!(res.status, 200);

    let purged = broker
        .wait_for_publish(Duration::from_secs(8), |m| {
            m.topic == "greenup_v92/connector/1/grid/tic/urms1" && m.payload.is_empty()
        })
        .await;
    assert!(purged.payload.is_empty());

    let tic_disc = broker
        .wait_for_publish(Duration::from_secs(6), |m| {
            m.topic == "greenup_v92/connector/1/grid/tic_connected" && m.payload == "false"
        })
        .await;
    assert_eq!(tic_disc.payload, "false");

    rig.shutdown();
}
