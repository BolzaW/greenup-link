use std::collections::HashMap;

use super::*;
use crate::telemetry::*;
use greenup_protocol::custom::TicOperatingMode;

#[test]
fn test_parse_broker_address() {
    assert_eq!(
        parse_broker_address("127.0.0.1:1883"),
        ("127.0.0.1".to_string(), 1883)
    );
    assert_eq!(
        parse_broker_address("mqtt.local"),
        ("mqtt.local".to_string(), 1883)
    );
    assert_eq!(
        parse_broker_address("192.168.1.100:8883"),
        ("192.168.1.100".to_string(), 8883)
    );
    assert_eq!(
        parse_broker_address("  broker.lan:1884  "),
        ("broker.lan".to_string(), 1884)
    );
}

#[test]
fn test_resolve_credentials() {
    assert_eq!(
        resolve_credentials(Some("admin"), Some("secret123"), None),
        Some(("admin".to_string(), "secret123".to_string()))
    );
    assert_eq!(
        resolve_credentials(Some("admin"), None, Some("fallback")),
        Some(("admin".to_string(), "fallback".to_string()))
    );
    assert_eq!(
        resolve_credentials(None, Some("secret123"), None),
        Some(("greenup-link".to_string(), "secret123".to_string()))
    );
    assert_eq!(
        resolve_credentials(Some("admin"), None, None),
        Some(("admin".to_string(), String::new()))
    );
    assert_eq!(resolve_credentials(None, None, None), None);
    assert_eq!(resolve_credentials(Some(""), Some(""), Some("")), None);
}

#[test]
fn test_sanitize_identifier() {
    assert_eq!(sanitize_identifier("0123456789"), "0123456789");
    assert_eq!(sanitize_identifier("059001/A"), "059001_A");
    assert_eq!(sanitize_identifier("   "), "station");
}

#[test]
fn test_parse_command_topic() {
    let base = "greenup";

    // Charge control (centralized)
    let c1 = parse_command_topic(base, "greenup/connector/1/control/charge/set", "enable");
    assert_eq!(
        c1,
        Some(MqttCommand::SetCharge {
            side: 1,
            action: "enable".to_string()
        })
    );

    let c2 = parse_command_topic(base, "greenup/connector/2/control/charge/set", "OFF");
    assert_eq!(
        c2,
        Some(MqttCommand::SetCharge {
            side: 2,
            action: "OFF".to_string()
        })
    );

    let c3 = parse_command_topic(base, "greenup/connector/1/control/charge/set", "suspend");
    assert_eq!(
        c3,
        Some(MqttCommand::SetCharge {
            side: 1,
            action: "suspend".to_string()
        })
    );

    // Removed pause topic
    let p_removed = parse_command_topic(base, "greenup/connector/1/control/pause/set", "true");
    assert_eq!(p_removed, None);

    // Setpoint current limit (integer and decimal)
    let s1 = parse_command_topic(base, "greenup/connector/1/control/setpoint_amps/set", "16");
    assert_eq!(
        s1,
        Some(MqttCommand::SetCurrentLimit {
            side: 1,
            amps: 16.0
        })
    );

    let s2 = parse_command_topic(
        base,
        "greenup/connector/1/control/setpoint_amps/set",
        "16.7",
    );
    assert_eq!(
        s2,
        Some(MqttCommand::SetCurrentLimit {
            side: 1,
            amps: 16.7
        })
    );

    // Station voltage
    let v1 = parse_command_topic(base, "greenup/station/voltage/set", "234.5");
    assert_eq!(
        v1,
        Some(MqttCommand::SetVoltage {
            side: None,
            phases: [Some(234.5), Some(234.5), Some(234.5)],
            ttl_seconds: None
        })
    );

    let v2 = parse_command_topic(
        base,
        "greenup/station/voltage/set",
        r#"{"voltage": 238.0, "ttl_seconds": 120}"#,
    );
    assert_eq!(
        v2,
        Some(MqttCommand::SetVoltage {
            side: None,
            phases: [Some(238.0), Some(238.0), Some(238.0)],
            ttl_seconds: Some(120)
        })
    );

    // Connector voltage
    let v3 = parse_command_topic(base, "greenup/connector/2/meter/voltage_v/set", "230.0");
    assert_eq!(
        v3,
        Some(MqttCommand::SetVoltage {
            side: Some(2),
            phases: [Some(230.0), Some(230.0), Some(230.0)],
            ttl_seconds: None
        })
    );

    // Per-phase array and partial JSON payloads
    let v_arr = parse_command_topic(
        base,
        "greenup/station/voltage/set",
        r#"{"voltages": [231.0, 229.5, 232.0], "ttl_seconds": 90}"#,
    );
    assert_eq!(
        v_arr,
        Some(MqttCommand::SetVoltage {
            side: None,
            phases: [Some(231.0), Some(229.5), Some(232.0)],
            ttl_seconds: Some(90)
        })
    );
    let v_partial = parse_command_topic(
        base,
        "greenup/station/voltage/set",
        r#"{"voltage_l2": 228.5, "ttl_seconds": 45}"#,
    );
    assert_eq!(
        v_partial,
        Some(MqttCommand::SetVoltage {
            side: None,
            phases: [None, Some(228.5), None],
            ttl_seconds: Some(45)
        })
    );
    // Reject mixed scalar + per-phase JSON
    assert_eq!(
        parse_command_topic(
            base,
            "greenup/station/voltage/set",
            r#"{"voltage": 230.0, "voltage_l1": 231.0}"#
        ),
        None
    );
    // Single-phase topic commands
    assert_eq!(
        parse_command_topic(base, "greenup/station/voltage_l2/set", "229.0"),
        Some(MqttCommand::SetVoltage {
            side: None,
            phases: [None, Some(229.0), None],
            ttl_seconds: None
        })
    );
    assert_eq!(
        parse_command_topic(
            base,
            "greenup/connector/1/meter/voltage_l3_v/set",
            r#"{"voltage": 233.5, "ttl_seconds": 30}"#
        ),
        Some(MqttCommand::SetVoltage {
            side: Some(1),
            phases: [None, None, Some(233.5)],
            ttl_seconds: Some(30)
        })
    );

    // Unrelated topic
    let u1 = parse_command_topic(base, "other/topic", "value");
    assert_eq!(u1, None);
}

#[test]
fn test_generate_telemetry_topics() {
    let snap = StationSnapshot {
        station: StationData {
            vendor: "Legrand".to_string(),
            model: "059001".to_string(),
            serial_number: "TEST1234".to_string(),
            hardware_version: "V1.0".to_string(),
            firmware_version: "1.19.02".to_string(),
            link_version: "0.5.0".to_string(),
            serial_connection: SerialConnection {
                status: SerialStatus::UsbConnected,
                port: "/dev/ttyUSB0".to_string(),
                sniffer_mode: false,
                message: "OK".to_string(),
                last_rx_secs_ago: Some(1),
            },
            is_dual: false,
            available_connectors: vec![1],
            production_date: Some("2021-W12".to_string()),
            bluetooth_enabled: Some(true),
            mac_address: Some("AA:BB:CC:DD:EE:FF".to_string()),
            capabilities: None,
            board_code: None,
            custom_firmware_active: None,
            custom_firmware_about: None,
            update: crate::update::UpdateInfo::initial("0.5.0"),
        },
        connectors: vec![ConnectorData {
            id: 1,
            status: ConnectorStatus {
                ocpp: OcppChargePointStatus::Available,
                iec: "A".to_string(),
                raw_code: "A".to_string(),
                active_socket: "none".to_string(),
                vehicle_connected: false,
                charging: false,
                session_stopped: false,
                charge_complete: false,
                local_override: false,
                error_code: String::new(),
                error_description: None,
            },
            control: ConnectorControl {
                setpoint_amps: 16,
                setpoint_amps_f: None,
                applied_limit_amps: 16,
                min_allowed_amps: 7,
                max_hardware_amps: 32,
                charge_authorized: true,
                local_override: false,
                pilot_voltage: None,
            },
            meter: ConnectorMeter {
                power_w: 0.0,
                energy_kwh: 12.345,
                energy_total_wh: 12345.0,
                lifetime_energy_kwh: 12.345,
                lifetime_energy_wh: 12345.0,
                lifetime_sessions: None,
                current_a: 0.0,
                currents_a: [0.0, 0.0, 0.0],
                voltage_v: 230.0,
                voltages_v: [230.0, 0.0, 0.0],
                voltage_source: "default".to_string(),
                voltage_sources: [
                    "default".to_string(),
                    "default".to_string(),
                    "default".to_string(),
                ],
                voltage_ttl_remaining_s: None,
                frequency_hz: 50.0,
            },
            grid: ConnectorGrid {
                tic_connected: false,
                tic_mode: "none".to_string(),
                tic_baud_rate: None,
                operating_mode: None,
                telemetry: None,
            },
        }],
    };

    let topics = generate_telemetry_topics("greenup", &snap);
    let topic_map: HashMap<String, String> = topics.into_iter().collect();

    assert_eq!(
        topic_map.get("greenup/station/model").map(String::as_str),
        Some("059001")
    );
    assert_eq!(
        topic_map
            .get("greenup/station/serial_number")
            .map(String::as_str),
        Some("TEST1234")
    );
    assert_eq!(
        topic_map
            .get("greenup/station/serial/status")
            .map(String::as_str),
        Some("usb_connected")
    );
    assert_eq!(
        topic_map
            .get("greenup/station/serial/sniffer_mode")
            .map(String::as_str),
        Some("false")
    );
    assert_eq!(
        topic_map
            .get("greenup/station/voltage_v")
            .map(String::as_str),
        Some("230.0")
    );
    assert_eq!(
        topic_map
            .get("greenup/station/update/status")
            .map(String::as_str),
        Some("unknown")
    );
    assert_eq!(
        topic_map
            .get("greenup/station/update/available")
            .map(String::as_str),
        Some("false")
    );
    assert_eq!(
        topic_map
            .get("greenup/station/update/latest_version")
            .map(String::as_str),
        Some("0.5.0")
    );

    assert_eq!(
        topic_map
            .get("greenup/connector/1/status/state")
            .map(String::as_str),
        Some("A")
    );
    assert_eq!(
        topic_map
            .get("greenup/connector/1/status/local_override")
            .map(String::as_str),
        Some("false")
    );
    assert_eq!(
        topic_map
            .get("greenup/connector/1/status/ocpp_status")
            .map(String::as_str),
        Some("Available")
    );
    assert_eq!(
        topic_map
            .get("greenup/connector/1/meter/energy_total_kwh")
            .map(String::as_str),
        Some("12.345")
    );
    assert_eq!(
        topic_map
            .get("greenup/connector/1/control/setpoint_amps")
            .map(String::as_str),
        Some("16")
    );
    assert_eq!(
        topic_map
            .get("greenup/connector/1/control/applied_limit_amps")
            .map(String::as_str),
        Some("16")
    );
    assert_eq!(
        topic_map
            .get("greenup/connector/1/control/charge")
            .map(String::as_str),
        Some("ON")
    );
}

#[test]
fn test_generate_ha_discovery_payloads() {
    let snap = StationSnapshot {
        station: StationData {
            vendor: "Legrand".to_string(),
            model: "059001".to_string(),
            serial_number: "059001A123".to_string(),
            hardware_version: "V1.0".to_string(),
            firmware_version: "1.19.02".to_string(),
            link_version: "0.5.0".to_string(),
            serial_connection: SerialConnection::default(),
            is_dual: false,
            available_connectors: vec![1],
            production_date: None,
            bluetooth_enabled: None,
            mac_address: None,
            capabilities: None,
            board_code: None,
            custom_firmware_active: None,
            custom_firmware_about: None,
            update: crate::update::UpdateInfo::initial("0.5.0"),
        },
        connectors: vec![ConnectorData {
            id: 1,
            status: ConnectorStatus {
                ocpp: OcppChargePointStatus::Available,
                iec: "A".to_string(),
                raw_code: "A".to_string(),
                active_socket: "none".to_string(),
                vehicle_connected: false,
                charging: false,
                session_stopped: false,
                charge_complete: false,
                local_override: false,
                error_code: String::new(),
                error_description: None,
            },
            control: ConnectorControl {
                setpoint_amps: 16,
                setpoint_amps_f: None,
                applied_limit_amps: 16,
                min_allowed_amps: 7,
                max_hardware_amps: 32,
                charge_authorized: true,
                local_override: false,
                pilot_voltage: None,
            },
            meter: ConnectorMeter {
                power_w: 0.0,
                energy_kwh: 0.0,
                energy_total_wh: 0.0,
                lifetime_energy_kwh: 0.0,
                lifetime_energy_wh: 0.0,
                lifetime_sessions: None,
                current_a: 0.0,
                currents_a: [0.0, 0.0, 0.0],
                voltage_v: 230.0,
                voltages_v: [230.0, 0.0, 0.0],
                voltage_source: "default".to_string(),
                voltage_sources: [
                    "default".to_string(),
                    "default".to_string(),
                    "default".to_string(),
                ],
                voltage_ttl_remaining_s: None,
                frequency_hz: 50.0,
            },
            grid: ConnectorGrid {
                tic_connected: false,
                tic_mode: "none".to_string(),
                tic_baud_rate: None,
                operating_mode: None,
                telemetry: None,
            },
        }],
    };

    let configs = generate_ha_discovery_payloads("greenup", &snap);
    assert!(!configs.is_empty(), "Should generate HA discovery entities");

    // Verify power sensor config
    let power_cfg = configs
        .iter()
        .find(|(topic, _)| topic.contains("point_1_power"))
        .expect("Point 1 power config missing");
    assert!(power_cfg
        .0
        .starts_with("homeassistant/sensor/greenup_059001A123/"));
    assert!(power_cfg.1.contains("\"device_class\":\"power\""));
    assert!(power_cfg.1.contains("\"unit_of_measurement\":\"W\""));

    // Verify charge switch config
    let switch_cfg = configs
        .iter()
        .find(|(topic, _)| topic.contains("point_1_charge"))
        .expect("Point 1 charge switch missing");
    assert!(switch_cfg
        .0
        .starts_with("homeassistant/switch/greenup_059001A123/"));
    assert!(switch_cfg
        .1
        .contains("\"command_topic\":\"greenup/connector/1/control/charge/set\""));

    // Verify local_override binary sensor config
    let override_cfg = configs
        .iter()
        .find(|(topic, _)| topic.contains("point_1_local_override"))
        .expect("Point 1 local_override binary sensor missing");
    assert!(override_cfg
        .0
        .starts_with("homeassistant/binary_sensor/greenup_059001A123/"));
    assert!(override_cfg
        .1
        .contains("\"state_topic\":\"greenup/connector/1/status/local_override\""));

    // Verify current setpoint number config
    let number_cfg = configs
        .iter()
        .find(|(topic, _)| topic.contains("point_1_setpoint"))
        .expect("Point 1 setpoint number missing");
    assert!(number_cfg
        .0
        .starts_with("homeassistant/number/greenup_059001A123/"));
    assert!(number_cfg.1.contains("\"min\":7"));
    assert!(number_cfg.1.contains("\"max\":32"));

    // Verify HA native update entity and status sensor
    let update_cfg = configs
        .iter()
        .find(|(topic, _)| topic.contains("station_update/config"))
        .expect("Station update entity missing");
    assert!(update_cfg
        .0
        .starts_with("homeassistant/update/greenup_059001A123/"));
    assert!(update_cfg
        .1
        .contains("\"latest_version_topic\":\"greenup/station/update/latest_version\""));

    let update_status_cfg = configs
        .iter()
        .find(|(topic, _)| topic.contains("station_update_status/config"))
        .expect("Station update status sensor missing");
    assert!(update_status_cfg
        .0
        .starts_with("homeassistant/sensor/greenup_059001A123/"));
    assert!(update_status_cfg
        .1
        .contains("\"state_topic\":\"greenup/station/update/status\""));
}

#[test]
fn test_generate_ha_discovery_payloads_fallback_to_model() {
    let snap = StationSnapshot {
        station: StationData {
            vendor: "Legrand".to_string(),
            model: "058001".to_string(),
            serial_number: String::new(),
            hardware_version: "V1.0".to_string(),
            firmware_version: "1.17.77".to_string(),
            link_version: "0.5.0".to_string(),
            serial_connection: SerialConnection::default(),
            is_dual: false,
            available_connectors: vec![1],
            production_date: None,
            bluetooth_enabled: None,
            mac_address: None,
            capabilities: None,
            board_code: None,
            custom_firmware_active: None,
            custom_firmware_about: None,
            update: crate::update::UpdateInfo::initial("0.5.0"),
        },
        connectors: vec![ConnectorData {
            id: 1,
            status: ConnectorStatus {
                ocpp: OcppChargePointStatus::Available,
                iec: "A".to_string(),
                raw_code: "A".to_string(),
                active_socket: "none".to_string(),
                vehicle_connected: false,
                charging: false,
                session_stopped: false,
                charge_complete: false,
                local_override: false,
                error_code: String::new(),
                error_description: None,
            },
            control: ConnectorControl {
                setpoint_amps: 16,
                setpoint_amps_f: None,
                applied_limit_amps: 16,
                min_allowed_amps: 7,
                max_hardware_amps: 32,
                charge_authorized: true,
                local_override: false,
                pilot_voltage: None,
            },
            meter: ConnectorMeter {
                power_w: 0.0,
                energy_kwh: 0.0,
                energy_total_wh: 0.0,
                lifetime_energy_kwh: 0.0,
                lifetime_energy_wh: 0.0,
                lifetime_sessions: None,
                current_a: 0.0,
                currents_a: [0.0, 0.0, 0.0],
                voltage_v: 230.0,
                voltages_v: [230.0, 0.0, 0.0],
                voltage_source: "default".to_string(),
                voltage_sources: [
                    "default".to_string(),
                    "default".to_string(),
                    "default".to_string(),
                ],
                voltage_ttl_remaining_s: None,
                frequency_hz: 50.0,
            },
            grid: ConnectorGrid {
                tic_connected: false,
                tic_mode: "none".to_string(),
                tic_baud_rate: None,
                operating_mode: None,
                telemetry: None,
            },
        }],
    };

    let configs = generate_ha_discovery_payloads("greenup", &snap);
    assert!(!configs.is_empty(), "Should generate HA discovery entities");

    let power_cfg = configs
        .iter()
        .find(|(topic, _)| topic.contains("point_1_power"))
        .expect("Point 1 power config missing");
    assert!(power_cfg
        .0
        .starts_with("homeassistant/sensor/greenup_058001/"));
    assert!(power_cfg.1.contains("\"identifiers\":[\"greenup_058001\"]"));
    assert!(power_cfg.1.contains("\"model\":\"058001\""));
}

#[test]
fn test_custom_mqtt_topics_and_commands_isolated_from_stock() {
    assert_eq!(
        parse_command_topic(
            "greenup",
            "greenup/connector/1/grid/operating_mode/set",
            "telemetry_only"
        ),
        Some(MqttCommand::SetTicMode {
            side: 1,
            mode: "telemetry_only".to_string(),
        })
    );
    assert_eq!(
        parse_command_topic("greenup", "greenup/connector/1/grid/tic/pull/set", "1"),
        Some(MqttCommand::PullTicInfo { side: 1 })
    );

    let mut snap = StationSnapshot {
        station: StationData {
            vendor: "Legrand".to_string(),
            model: "059001".to_string(),
            serial_number: "TEST1234".to_string(),
            hardware_version: "V1.0".to_string(),
            firmware_version: "V01.19.02".to_string(),
            link_version: "2.2.0".to_string(),
            serial_connection: SerialConnection::default(),
            is_dual: false,
            available_connectors: vec![1],
            production_date: None,
            bluetooth_enabled: None,
            mac_address: None,
            capabilities: None,
            board_code: None,
            custom_firmware_active: None,
            custom_firmware_about: None,
            update: crate::update::UpdateInfo::initial("2.2.0"),
        },
        connectors: vec![ConnectorData {
            id: 1,
            status: ConnectorStatus {
                ocpp: OcppChargePointStatus::Available,
                iec: "A".to_string(),
                raw_code: "A".to_string(),
                active_socket: "none".to_string(),
                vehicle_connected: false,
                charging: false,
                session_stopped: false,
                charge_complete: false,
                local_override: false,
                error_code: String::new(),
                error_description: None,
            },
            control: ConnectorControl {
                setpoint_amps: 16,
                setpoint_amps_f: None,
                applied_limit_amps: 16,
                min_allowed_amps: 7,
                max_hardware_amps: 32,
                charge_authorized: true,
                local_override: false,
                pilot_voltage: None,
            },
            meter: ConnectorMeter {
                power_w: 0.0,
                energy_kwh: 0.0,
                energy_total_wh: 0.0,
                lifetime_energy_kwh: 0.0,
                lifetime_energy_wh: 0.0,
                lifetime_sessions: None,
                current_a: 0.0,
                currents_a: [0.0, 0.0, 0.0],
                voltage_v: 230.0,
                voltages_v: [230.0, 0.0, 0.0],
                voltage_source: "default".to_string(),
                voltage_sources: [
                    "default".to_string(),
                    "default".to_string(),
                    "default".to_string(),
                ],
                voltage_ttl_remaining_s: None,
                frequency_hz: 50.0,
            },
            grid: ConnectorGrid {
                tic_connected: true,
                tic_mode: "standard".to_string(),
                tic_baud_rate: Some(9600),
                operating_mode: None,
                telemetry: None,
            },
        }],
    };

    let stock_topics: HashMap<String, String> = generate_telemetry_topics("greenup", &snap)
        .into_iter()
        .collect();
    assert!(!stock_topics
        .keys()
        .any(|k| k.contains("/grid/operating_mode")));
    assert!(!stock_topics.keys().any(|k| k.contains("/grid/tic/")));

    snap.station.custom_firmware_active = Some(true);
    snap.connectors[0].control.setpoint_amps_f = Some(8.7);
    snap.connectors[0].grid.operating_mode = Some(TicOperatingMode::TelemetryOnly);
    snap.connectors[0].grid.telemetry =
        greenup_protocol::custom::TicInfoData::parse("STANDARD;URMS1:227;LTARF:HEURE PLEINE");

    let custom_topics: HashMap<String, String> = generate_telemetry_topics("greenup", &snap)
        .into_iter()
        .collect();
    assert_eq!(
        custom_topics
            .get("greenup/connector/1/control/setpoint_amps_f")
            .map(String::as_str),
        Some("8.7")
    );
    assert_eq!(
        custom_topics
            .get("greenup/connector/1/grid/operating_mode")
            .map(String::as_str),
        Some("telemetry_only")
    );
    assert_eq!(
        custom_topics
            .get("greenup/connector/1/grid/tic/mode")
            .map(String::as_str),
        Some("standard")
    );
    assert_eq!(
        custom_topics
            .get("greenup/connector/1/grid/tic/urms1")
            .map(String::as_str),
        Some("227")
    );
    assert_eq!(
        custom_topics
            .get("greenup/connector/1/grid/tic/ltarf")
            .map(String::as_str),
        Some("HEURE PLEINE")
    );

    let ha_configs = generate_ha_discovery_payloads("greenup", &snap);
    assert!(ha_configs
        .iter()
        .any(|(t, _)| t.contains("point_1_tic_operating_mode")));
    assert!(ha_configs
        .iter()
        .any(|(t, _)| t.contains("point_1_tic_pull")));
    let urms1_cfg = ha_configs
        .iter()
        .find(|(t, _)| t.contains("point_1_tic_urms1"))
        .expect("TIC URMS1 HA discovery missing");
    assert!(urms1_cfg.1.contains("\"unit_of_measurement\":\"V\""));
    assert!(urms1_cfg.1.contains("\"device_class\":\"voltage\""));
}

#[test]
fn test_mqtt_rest_full_mirror_parity_and_ha_discovery() {
    let mut caps = crate::hardware_specs::HardwareCapabilities::from_reference("058002");
    caps.has_tic = true;

    let mut snap = StationSnapshot {
        station: StationData {
            vendor: "Legrand".to_string(),
            model: "058002".to_string(),
            serial_number: "SN-231".to_string(),
            hardware_version: "V02.00".to_string(),
            firmware_version: "V00.1.2".to_string(),
            link_version: "2.3.1".to_string(),
            serial_connection: SerialConnection {
                status: greenup_driver::SerialStatus::UsbConnected,
                port: "/dev/ttyUSB0".to_string(),
                sniffer_mode: false,
                message: "Connected".to_string(),
                last_rx_secs_ago: Some(1),
            },
            is_dual: false,
            available_connectors: vec![1],
            production_date: Some("2024-05-01".to_string()),
            bluetooth_enabled: Some(true),
            mac_address: Some("00:04:74:11:22:33".to_string()),
            capabilities: Some(caps),
            board_code: Some("2".to_string()),
            custom_firmware_active: Some(true),
            custom_firmware_about: Some("GreenUp Custom FW 0.1.2".to_string()),
            update: crate::update::UpdateInfo::initial("2.3.1"),
        },
        connectors: vec![ConnectorData {
            id: 1,
            status: ConnectorStatus {
                ocpp: OcppChargePointStatus::Charging,
                iec: "C".to_string(),
                raw_code: "I".to_string(),
                active_socket: "type2".to_string(),
                vehicle_connected: true,
                charging: true,
                session_stopped: false,
                charge_complete: false,
                local_override: false,
                error_code: "0001".to_string(),
                error_description: Some("Test warning".to_string()),
            },
            control: ConnectorControl {
                setpoint_amps: 16,
                setpoint_amps_f: Some(16.0),
                applied_limit_amps: 16,
                min_allowed_amps: 6,
                max_hardware_amps: 32,
                charge_authorized: true,
                local_override: false,
                pilot_voltage: Some(6),
            },
            meter: ConnectorMeter {
                power_w: 11040.0,
                energy_kwh: 12.345,
                energy_total_wh: 12345.0,
                lifetime_energy_kwh: 987.654,
                lifetime_energy_wh: 987654.0,
                lifetime_sessions: None,
                current_a: 16.0,
                currents_a: [16.1, 15.9, 16.0],
                voltage_v: 231.5,
                voltages_v: [231.5, 230.0, 233.0],
                voltage_source: "external".to_string(),
                voltage_sources: [
                    "external".to_string(),
                    "default".to_string(),
                    "tic".to_string(),
                ],
                voltage_ttl_remaining_s: Some(42),
                frequency_hz: 50.0,
            },
            grid: ConnectorGrid {
                tic_connected: true,
                tic_mode: "standard".to_string(),
                tic_baud_rate: Some(9600),
                operating_mode: Some(TicOperatingMode::Normal),
                telemetry: None,
            },
        }],
    };

    let topics: HashMap<String, String> = generate_telemetry_topics("greenup", &snap)
        .into_iter()
        .collect();

    // Station parity topics
    assert_eq!(
        topics.get("greenup/station/vendor").map(String::as_str),
        Some("Legrand")
    );
    assert_eq!(
        topics
            .get("greenup/station/production_date")
            .map(String::as_str),
        Some("2024-05-01")
    );
    assert_eq!(
        topics
            .get("greenup/station/bluetooth_enabled")
            .map(String::as_str),
        Some("true")
    );
    assert_eq!(
        topics.get("greenup/station/board_code").map(String::as_str),
        Some("2")
    );
    assert_eq!(
        topics
            .get("greenup/station/custom_firmware_active")
            .map(String::as_str),
        Some("true")
    );
    assert_eq!(
        topics
            .get("greenup/station/custom_firmware_about")
            .map(String::as_str),
        Some("GreenUp Custom FW 0.1.2")
    );
    assert_eq!(
        topics
            .get("greenup/station/capabilities/phases")
            .map(String::as_str),
        Some("3")
    );
    assert_eq!(
        topics
            .get("greenup/station/capabilities/max_power_kw")
            .map(String::as_str),
        Some("22.0")
    );
    assert_eq!(
        topics
            .get("greenup/station/capabilities/min_current_amps")
            .map(String::as_str),
        Some("13")
    );
    assert_eq!(
        topics
            .get("greenup/station/capabilities/max_current_amps")
            .map(String::as_str),
        Some("32")
    );
    assert_eq!(
        topics
            .get("greenup/station/capabilities/has_schuko")
            .map(String::as_str),
        Some("false")
    );
    assert_eq!(
        topics
            .get("greenup/station/capabilities/charging_points")
            .map(String::as_str),
        Some("1")
    );
    assert_eq!(
        topics
            .get("greenup/station/capabilities/is_known")
            .map(String::as_str),
        Some("true")
    );
    assert_eq!(
        topics
            .get("greenup/station/capabilities/has_tic")
            .map(String::as_str),
        Some("true")
    );
    assert_eq!(
        topics
            .get("greenup/station/serial/message")
            .map(String::as_str),
        Some("Connected")
    );
    assert_eq!(
        topics
            .get("greenup/station/serial/last_rx_secs_ago")
            .map(String::as_str),
        Some("1")
    );
    assert_eq!(
        topics
            .get("greenup/station/voltage_ttl_remaining_s")
            .map(String::as_str),
        Some("42")
    );

    // Connector parity topics (including preserved legacy session energy topics)
    assert_eq!(
        topics
            .get("greenup/connector/1/status/error_description")
            .map(String::as_str),
        Some("Test warning")
    );
    assert_eq!(
        topics
            .get("greenup/connector/1/meter/energy_total_kwh")
            .map(String::as_str),
        Some("12.345")
    );
    assert_eq!(
        topics
            .get("greenup/connector/1/meter/energy_total_wh")
            .map(String::as_str),
        Some("12345.0")
    );
    assert_eq!(
        topics
            .get("greenup/connector/1/meter/lifetime_energy_kwh")
            .map(String::as_str),
        Some("987.654")
    );
    assert_eq!(
        topics
            .get("greenup/connector/1/meter/lifetime_energy_wh")
            .map(String::as_str),
        Some("987654.0")
    );
    assert_eq!(
        topics
            .get("greenup/connector/1/meter/voltage_source")
            .map(String::as_str),
        Some("external")
    );
    assert_eq!(
        topics
            .get("greenup/connector/1/meter/voltage_ttl_remaining_s")
            .map(String::as_str),
        Some("42")
    );
    assert_eq!(
        topics
            .get("greenup/connector/1/meter/current_l1_amps")
            .map(String::as_str),
        Some("16.10")
    );
    assert_eq!(
        topics
            .get("greenup/connector/1/meter/current_l2_amps")
            .map(String::as_str),
        Some("15.90")
    );
    assert_eq!(
        topics
            .get("greenup/connector/1/meter/current_l3_amps")
            .map(String::as_str),
        Some("16.00")
    );
    assert_eq!(
        topics
            .get("greenup/connector/1/control/local_override")
            .map(String::as_str),
        Some("false")
    );
    assert_eq!(
        topics
            .get("greenup/connector/1/control/pilot_voltage_v")
            .map(String::as_str),
        Some("6")
    );
    assert_eq!(
        topics
            .get("greenup/connector/1/grid/tic_baud_rate")
            .map(String::as_str),
        Some("9600")
    );

    // Clearing error_description must emit "" so retained MQTT state is cleared
    snap.connectors[0].status.error_description = None;
    let cleared_topics: HashMap<String, String> = generate_telemetry_topics("greenup", &snap)
        .into_iter()
        .collect();
    assert_eq!(
        cleared_topics
            .get("greenup/connector/1/status/error_description")
            .map(String::as_str),
        Some("")
    );

    // HA Auto-Discovery entities: lifetime energy + L1/L2/L3 currents + legacy total_energy
    let ha_configs = generate_ha_discovery_payloads("greenup", &snap);
    assert!(ha_configs
        .iter()
        .any(|(t, _)| t.contains("point_1_total_energy")));

    let lifetime_cfg = ha_configs
        .iter()
        .find(|(t, _)| t.contains("point_1_lifetime_energy"))
        .expect("HA discovery point_1_lifetime_energy missing");
    assert!(lifetime_cfg.1.contains("\"device_class\":\"energy\""));
    assert!(lifetime_cfg
        .1
        .contains("\"state_class\":\"total_increasing\""));
    assert!(lifetime_cfg.1.contains("\"unit_of_measurement\":\"kWh\""));
    assert!(lifetime_cfg
        .1
        .contains("greenup/connector/1/meter/lifetime_energy_kwh"));

    for phase in ["l1", "l2", "l3"] {
        let needle = format!("point_1_current_{}", phase);
        let cfg = ha_configs
            .iter()
            .find(|(t, _)| t.contains(&needle))
            .unwrap_or_else(|| panic!("HA discovery {} missing", needle));
        assert!(cfg.1.contains("\"device_class\":\"current\""));
        assert!(cfg.1.contains("\"state_class\":\"measurement\""));
        assert!(cfg.1.contains("\"unit_of_measurement\":\"A\""));
        assert!(cfg
            .1
            .contains(&format!("greenup/connector/1/meter/current_{}_amps", phase)));
    }
}

#[test]
fn test_parse_lifetime_energy_command_topics() {
    assert_eq!(
        parse_command_topic(
            "greenup",
            "greenup/connector/1/meter/lifetime_energy_kwh/set",
            "142.85"
        ),
        Some(MqttCommand::SetLifetimeEnergy {
            side: 1,
            energy_wh: 142850.0,
            force: false
        })
    );
    assert_eq!(
        parse_command_topic(
            "greenup",
            "greenup/connector/2/meter/lifetime_energy_wh/set",
            "50000"
        ),
        Some(MqttCommand::SetLifetimeEnergy {
            side: 2,
            energy_wh: 50000.0,
            force: false
        })
    );
    assert_eq!(
        parse_command_topic(
            "greenup",
            "greenup/connector/1/meter/lifetime_energy_kwh/set",
            r#"{"energy_kwh": 12.5, "force": true}"#
        ),
        Some(MqttCommand::SetLifetimeEnergy {
            side: 1,
            energy_wh: 12500.0,
            force: true
        })
    );
    assert_eq!(
        parse_command_topic(
            "greenup",
            "greenup/connector/1/meter/lifetime_energy_wh/set",
            r#"{"value": 750.5, "force": true}"#
        ),
        Some(MqttCommand::SetLifetimeEnergy {
            side: 1,
            energy_wh: 750.5,
            force: true
        })
    );
    // Mismatched unit field inside JSON must be rejected
    assert_eq!(
        parse_command_topic(
            "greenup",
            "greenup/connector/1/meter/lifetime_energy_kwh/set",
            r#"{"energy_wh": 5000}"#
        ),
        None
    );
    assert_eq!(
        parse_command_topic(
            "greenup",
            "greenup/connector/1/meter/lifetime_energy_kwh/set",
            "NaN"
        ),
        None
    );
}

#[test]
fn test_three_phase_voltage_topics_and_ha_discovery() {
    let mut caps = crate::hardware_specs::HardwareCapabilities::from_reference("058002");
    assert_eq!(caps.phases, 3);

    let make_snap = |capabilities: crate::hardware_specs::HardwareCapabilities| StationSnapshot {
        station: StationData {
            vendor: "Legrand".to_string(),
            model: capabilities.reference.clone(),
            serial_number: "TRI12345".to_string(),
            hardware_version: "V02.01.00".to_string(),
            firmware_version: "V00.11.90".to_string(),
            link_version: "2.4.0".to_string(),
            serial_connection: SerialConnection {
                status: SerialStatus::UsbConnected,
                port: "/dev/ttyUSB0".to_string(),
                sniffer_mode: false,
                message: "OK".to_string(),
                last_rx_secs_ago: Some(0),
            },
            is_dual: false,
            available_connectors: vec![1],
            production_date: None,
            bluetooth_enabled: None,
            mac_address: None,
            capabilities: Some(capabilities),
            board_code: None,
            custom_firmware_active: Some(true),
            custom_firmware_about: None,
            update: crate::update::UpdateInfo::initial("2.4.0"),
        },
        connectors: vec![ConnectorData {
            id: 1,
            status: ConnectorStatus {
                ocpp: OcppChargePointStatus::Available,
                iec: "A".to_string(),
                raw_code: "A".to_string(),
                active_socket: "none".to_string(),
                vehicle_connected: false,
                charging: false,
                session_stopped: false,
                charge_complete: false,
                local_override: false,
                error_code: "0000".to_string(),
                error_description: None,
            },
            control: ConnectorControl {
                setpoint_amps: 16,
                setpoint_amps_f: None,
                applied_limit_amps: 16,
                min_allowed_amps: 6,
                max_hardware_amps: 32,
                charge_authorized: true,
                local_override: false,
                pilot_voltage: Some(12),
            },
            meter: ConnectorMeter {
                power_w: 0.0,
                energy_kwh: 0.0,
                energy_total_wh: 0.0,
                lifetime_energy_kwh: 0.0,
                lifetime_energy_wh: 0.0,
                lifetime_sessions: None,
                current_a: 0.0,
                currents_a: [0.0, 0.0, 0.0],
                voltage_v: 230.7,
                voltages_v: [231.2, 229.8, 231.1],
                voltage_source: "tic".to_string(),
                voltage_sources: ["tic".to_string(), "tic".to_string(), "tic".to_string()],
                voltage_ttl_remaining_s: Some(55),
                frequency_hz: 50.0,
            },
            grid: ConnectorGrid {
                tic_connected: true,
                tic_mode: "standard".to_string(),
                tic_baud_rate: Some(9600),
                operating_mode: None,
                telemetry: None,
            },
        }],
    };

    // 1. Telemetry topics expose L1/L2/L3 voltages at both station and connector levels
    let snap_tri = make_snap(caps.clone());
    let topics: HashMap<String, String> = generate_telemetry_topics("greenup", &snap_tri)
        .into_iter()
        .collect();
    assert_eq!(
        topics
            .get("greenup/station/voltage_l1_v")
            .map(String::as_str),
        Some("231.2")
    );
    assert_eq!(
        topics
            .get("greenup/station/voltage_l2_v")
            .map(String::as_str),
        Some("229.8")
    );
    assert_eq!(
        topics
            .get("greenup/station/voltage_l3_v")
            .map(String::as_str),
        Some("231.1")
    );
    assert_eq!(
        topics
            .get("greenup/connector/1/meter/voltage_l1_v")
            .map(String::as_str),
        Some("231.2")
    );
    assert_eq!(
        topics
            .get("greenup/connector/1/meter/voltage_l2_v")
            .map(String::as_str),
        Some("229.8")
    );
    assert_eq!(
        topics
            .get("greenup/connector/1/meter/voltage_l3_v")
            .map(String::as_str),
        Some("231.1")
    );

    // 2. HA Discovery exposes read-only Voltage L1..L3 sensors on 3-phase (no per-phase numbers)
    let ha_tri = generate_ha_discovery_payloads("greenup", &snap_tri);
    let ha_tri_topics: Vec<&str> = ha_tri.iter().map(|(t, _)| t.as_str()).collect();
    for p in 1..=3 {
        assert!(ha_tri_topics.contains(
            &format!(
                "homeassistant/sensor/greenup_TRI12345/point_1_voltage_l{}/config",
                p
            )
            .as_str()
        ));
        assert!(!ha_tri_topics.iter().any(|t| {
            t.starts_with("homeassistant/number/") && t.contains(&format!("voltage_l{}", p))
        }));
    }

    // 3. Single-phase station must NOT expose Voltage L1..L3 sensors
    caps.phases = 1;
    let snap_mono = make_snap(caps);
    let ha_mono = generate_ha_discovery_payloads("greenup", &snap_mono);
    assert!(!ha_mono.iter().any(|(t, _)| t.contains("point_1_voltage_l")));
}

#[test]
fn test_v00_11_92_lifetime_sessions_tic_availability_and_stale_purge() {
    use crate::mqtt::client::stale_tic_topics;
    use greenup_protocol::custom::{TicFrameMode, TicInfoData, TicOperatingMode, TicValue};
    use std::collections::BTreeMap;

    let mut fields = BTreeMap::new();
    fields.insert("URMS1".to_string(), TicValue::Int(232));
    fields.insert("SINSTS".to_string(), TicValue::Int(1420));

    let snap = StationSnapshot {
        station: StationData {
            vendor: "Legrand".to_string(),
            model: "058001".to_string(),
            serial_number: "V92TEST1".to_string(),
            hardware_version: "V1.0".to_string(),
            firmware_version: "V00.11.92".to_string(),
            link_version: "2.5.0".to_string(),
            serial_connection: SerialConnection {
                status: SerialStatus::UsbConnected,
                port: "/dev/ttyUSB0".to_string(),
                message: "Connected".to_string(),
                sniffer_mode: false,
                last_rx_secs_ago: Some(0),
            },
            is_dual: false,
            available_connectors: vec![1],
            production_date: None,
            bluetooth_enabled: None,
            mac_address: None,
            capabilities: None,
            board_code: None,
            custom_firmware_active: Some(true),
            custom_firmware_about: Some("Custom FW patch V00.11.92".to_string()),
            update: crate::update::UpdateInfo::initial("2.5.0"),
        },
        connectors: vec![ConnectorData {
            id: 1,
            status: ConnectorStatus {
                ocpp: OcppChargePointStatus::Available,
                iec: "A".to_string(),
                raw_code: "A".to_string(),
                active_socket: "none".to_string(),
                vehicle_connected: false,
                charging: false,
                session_stopped: false,
                charge_complete: false,
                local_override: false,
                error_code: String::new(),
                error_description: None,
            },
            control: ConnectorControl {
                setpoint_amps: 16,
                setpoint_amps_f: Some(16.0),
                applied_limit_amps: 16,
                min_allowed_amps: 6,
                max_hardware_amps: 32,
                charge_authorized: true,
                local_override: false,
                pilot_voltage: Some(12),
            },
            meter: ConnectorMeter {
                power_w: 0.0,
                energy_kwh: 0.0,
                energy_total_wh: 0.0,
                lifetime_energy_kwh: 450.0,
                lifetime_energy_wh: 450_000.0,
                lifetime_sessions: Some(810),
                current_a: 0.0,
                currents_a: [0.0, 0.0, 0.0],
                voltage_v: 232.0,
                voltages_v: [232.0, 0.0, 0.0],
                voltage_source: "tic".to_string(),
                voltage_sources: [
                    "tic".to_string(),
                    "default".to_string(),
                    "default".to_string(),
                ],
                voltage_ttl_remaining_s: Some(50),
                frequency_hz: 50.0,
            },
            grid: ConnectorGrid {
                tic_connected: true,
                tic_mode: "standard".to_string(),
                tic_baud_rate: Some(9600),
                operating_mode: Some(TicOperatingMode::Normal),
                telemetry: Some(TicInfoData {
                    mode: TicFrameMode::Standard,
                    fields,
                }),
            },
        }],
    };

    // 1. Telemetry publishes lifetime_sessions and TIC fields
    let topics: HashMap<String, String> = generate_telemetry_topics("greenup", &snap)
        .into_iter()
        .collect();
    assert_eq!(
        topics
            .get("greenup/connector/1/meter/lifetime_sessions")
            .map(String::as_str),
        Some("810")
    );
    assert_eq!(
        topics
            .get("greenup/connector/1/grid/tic/urms1")
            .map(String::as_str),
        Some("232")
    );

    // 2. HA Discovery includes Lifetime Sessions sensor and dual-availability TIC sensors
    let ha = generate_ha_discovery_payloads("greenup", &snap);
    let sessions_cfg = ha
        .iter()
        .find(|(t, _)| t.ends_with("/point_1_lifetime_sessions/config"))
        .expect("lifetime_sessions HA sensor missing");
    let sessions_json: serde_json::Value = serde_json::from_str(&sessions_cfg.1).unwrap();
    assert_eq!(
        sessions_json["state_topic"],
        "greenup/connector/1/meter/lifetime_sessions"
    );
    assert_eq!(sessions_json["state_class"], "total_increasing");

    let tic_urms_cfg = ha
        .iter()
        .find(|(t, _)| t.ends_with("/point_1_tic_urms1/config"))
        .expect("TIC URMS1 HA sensor missing");
    let tic_urms_json: serde_json::Value = serde_json::from_str(&tic_urms_cfg.1).unwrap();
    assert_eq!(tic_urms_json["availability_mode"], "all");
    let avail = tic_urms_json["availability"].as_array().unwrap();
    assert_eq!(avail.len(), 2);
    assert_eq!(avail[0]["topic"], "greenup/availability");
    assert_eq!(avail[1]["topic"], "greenup/connector/1/grid/tic_connected");
    assert_eq!(avail[1]["payload_available"], "true");

    // 3. When TIC expires to AUCUN, stale_tic_topics returns only the disappeared field topics
    //    (never .../grid/tic/mode)
    let mut snap_aucun = snap.clone();
    snap_aucun.connectors[0].grid.tic_connected = false;
    snap_aucun.connectors[0].grid.telemetry = Some(TicInfoData {
        mode: TicFrameMode::None,
        fields: BTreeMap::new(),
    });
    let new_topics = generate_telemetry_topics("greenup", &snap_aucun);
    let stale = stale_tic_topics(&topics, &new_topics);
    assert!(stale.contains(&"greenup/connector/1/grid/tic/urms1".to_string()));
    assert!(stale.contains(&"greenup/connector/1/grid/tic/sinsts".to_string()));
    assert!(!stale.iter().any(|t| t.ends_with("/grid/tic/mode")));
}

#[test]
fn test_ha_discovery_removals_on_downgrade_or_disable() {
    use crate::mqtt::discovery_ha::generate_ha_discovery_removals;
    use std::collections::BTreeSet;

    let mut known_tic = BTreeSet::new();
    known_tic.insert("1:URMS1".to_string());
    known_tic.insert("1:SINSTS".to_string());

    // 1. V00.11.92 active -> nothing removed
    let mut snap = StationSnapshot {
        station: StationData {
            vendor: "Legrand".to_string(),
            model: "058001".to_string(),
            serial_number: "REM12345".to_string(),
            hardware_version: "V1.0".to_string(),
            firmware_version: "V00.11.92".to_string(),
            link_version: "2.5.0".to_string(),
            serial_connection: SerialConnection {
                status: SerialStatus::UsbConnected,
                port: "/dev/ttyUSB0".to_string(),
                message: "Connected".to_string(),
                sniffer_mode: false,
                last_rx_secs_ago: Some(0),
            },
            is_dual: false,
            available_connectors: vec![1],
            production_date: None,
            bluetooth_enabled: None,
            mac_address: None,
            capabilities: None,
            board_code: None,
            custom_firmware_active: Some(true),
            custom_firmware_about: None,
            update: crate::update::UpdateInfo::initial("2.5.0"),
        },
        connectors: vec![ConnectorData {
            id: 1,
            status: ConnectorStatus {
                ocpp: OcppChargePointStatus::Available,
                iec: "A".to_string(),
                raw_code: "A".to_string(),
                active_socket: "none".to_string(),
                vehicle_connected: false,
                charging: false,
                session_stopped: false,
                charge_complete: false,
                local_override: false,
                error_code: String::new(),
                error_description: None,
            },
            control: ConnectorControl {
                setpoint_amps: 16,
                setpoint_amps_f: None,
                applied_limit_amps: 16,
                min_allowed_amps: 6,
                max_hardware_amps: 32,
                charge_authorized: true,
                local_override: false,
                pilot_voltage: Some(12),
            },
            meter: ConnectorMeter {
                power_w: 0.0,
                energy_kwh: 0.0,
                energy_total_wh: 0.0,
                lifetime_energy_kwh: 0.0,
                lifetime_energy_wh: 0.0,
                lifetime_sessions: Some(10),
                current_a: 0.0,
                currents_a: [0.0, 0.0, 0.0],
                voltage_v: 230.0,
                voltages_v: [230.0, 0.0, 0.0],
                voltage_source: "default".to_string(),
                voltage_sources: [
                    "default".to_string(),
                    "default".to_string(),
                    "default".to_string(),
                ],
                voltage_ttl_remaining_s: None,
                frequency_hz: 50.0,
            },
            grid: ConnectorGrid {
                tic_connected: false,
                tic_mode: "none".to_string(),
                tic_baud_rate: None,
                operating_mode: None,
                telemetry: None,
            },
        }],
    };
    assert!(generate_ha_discovery_removals(&snap, &known_tic).is_empty());

    // 2. Downgrade to V00.11.91 -> clears ONLY lifetime_sessions
    snap.station.firmware_version = "V00.11.91".to_string();
    snap.connectors[0].meter.lifetime_sessions = None;
    let rem91 = generate_ha_discovery_removals(&snap, &known_tic);
    assert_eq!(
        rem91,
        vec!["homeassistant/sensor/greenup_REM12345/point_1_lifetime_sessions/config"]
    );

    // 3. Downgrade to stock V01.19.02 (or custom_firmware=false) -> clears all custom + known TIC entities
    snap.station.firmware_version = "V01.19.02".to_string();
    snap.station.custom_firmware_active = None;
    let rem_stock = generate_ha_discovery_removals(&snap, &known_tic);
    assert!(rem_stock.contains(
        &"homeassistant/select/greenup_REM12345/point_1_tic_operating_mode/config".to_string()
    ));
    assert!(rem_stock
        .contains(&"homeassistant/button/greenup_REM12345/point_1_tic_pull/config".to_string()));
    assert!(rem_stock.contains(
        &"homeassistant/sensor/greenup_REM12345/point_1_tic_frame_mode/config".to_string()
    ));
    assert!(rem_stock.contains(
        &"homeassistant/sensor/greenup_REM12345/point_1_lifetime_sessions/config".to_string()
    ));
    assert!(rem_stock
        .contains(&"homeassistant/sensor/greenup_REM12345/point_1_tic_urms1/config".to_string()));
    assert!(rem_stock
        .contains(&"homeassistant/sensor/greenup_REM12345/point_1_tic_sinsts/config".to_string()));
}
