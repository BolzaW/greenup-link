//! MQTT 3.1.1 client service for Green'up Link (`rumqttc`).
//!
//! Features:
//! - Autonomous async MQTT client connecting to an external broker (e.g. Mosquitto, Home Assistant).
//! - Automatic reconnection and Last Will & Testament (`<base_topic>/availability` -> `"offline"`).
//! - Shared authentication using `http.api_token` as MQTT password and configurable username.
//! - Atomic unitary scalar topics (`<base_topic>/...`) published with Report-by-Exception and periodic 60s refresh.
//! - Home Assistant MQTT Auto-Discovery payloads published to `homeassistant/<component>/greenup_<serial>/.../config`.
//! - Incoming command topics (`.../set`) for remote charging control, current limits, and external grid voltage injection.
//! - Strict sniffer mode protection (rejects all hardware TX commands when `sniffer_mode = true`).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::time::sleep;

use greenup_driver::logger;
use greenup_protocol::custom::{TicFrameMode, TicOperatingMode, TicValue};

use rumqttc::{AsyncClient, Event, LastWill, MqttOptions, Packet, QoS};

use crate::config::MqttConfig;
use crate::station::{SharedStation, StationSnapshot};

/// Parsed incoming MQTT command.
#[derive(Debug, PartialEq)]
pub enum MqttCommand {
    SetCharge {
        side: u8,
        action: String,
    },
    SetCurrentLimit {
        side: u8,
        amps: f64,
    },
    SetVoltage {
        side: Option<u8>,
        voltage: f32,
        ttl_seconds: Option<u64>,
    },
    SetTicMode {
        side: u8,
        mode: String,
    },
    PullTicInfo {
        side: u8,
    },
}

/// Parses a broker string (e.g. `"127.0.0.1:1883"` or `"homeassistant.local"`) into host and port.
pub fn parse_broker_address(broker: &str) -> (String, u16) {
    let trimmed = broker.trim();
    if let Some((host, port_str)) = trimmed.split_once(':') {
        let port = port_str.parse::<u16>().unwrap_or(1883);
        (host.trim().to_string(), port)
    } else {
        (trimmed.to_string(), 1883)
    }
}

/// Resolves MQTT credentials using configured username and password (with fallback to `http.api_token`).
pub fn resolve_credentials(
    config_user: Option<&str>,
    config_pass: Option<&str>,
    api_token: Option<&str>,
) -> Option<(String, String)> {
    let pass = config_pass
        .or(api_token)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let user = config_user.map(str::trim).filter(|s| !s.is_empty());

    match (user, pass) {
        (Some(u), Some(p)) => Some((u.to_string(), p.to_string())),
        (None, Some(p)) => Some(("greenup-link".to_string(), p.to_string())),
        (Some(u), None) => Some((u.to_string(), String::new())),
        (None, None) => None,
    }
}

/// Sanitizes an identifier for safe use in MQTT topics and Home Assistant entity IDs.
pub fn sanitize_identifier(s: &str) -> String {
    let sanitized: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = sanitized.trim_matches('_');
    if trimmed.is_empty() {
        "station".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Parses an incoming MQTT command topic and payload.
pub fn parse_command_topic(
    base_topic: &str,
    topic: &str,
    payload_str: &str,
) -> Option<MqttCommand> {
    let relative = {
        let rest = topic.strip_prefix(base_topic)?;
        rest.trim_start_matches('/')
    };

    let segments: Vec<&str> = relative.split('/').collect();
    let payload = payload_str.trim();

    match segments.as_slice() {
        ["connector", id_str, "control", "charge", "set"] => {
            let side = id_str.parse::<u8>().ok()?;
            Some(MqttCommand::SetCharge {
                side,
                action: payload.to_string(),
            })
        }
        ["connector", id_str, "control", "setpoint_amps", "set"] => {
            let side = id_str.parse::<u8>().ok()?;
            let amps = payload.trim().parse::<f64>().ok()?;
            Some(MqttCommand::SetCurrentLimit { side, amps })
        }
        ["station", "voltage", "set"] => {
            parse_voltage_payload(payload).map(|(v, ttl)| MqttCommand::SetVoltage {
                side: None,
                voltage: v,
                ttl_seconds: ttl,
            })
        }
        ["connector", id_str, "meter", "voltage_v", "set"] => {
            let side = id_str.parse::<u8>().ok()?;
            parse_voltage_payload(payload).map(|(v, ttl)| MqttCommand::SetVoltage {
                side: Some(side),
                voltage: v,
                ttl_seconds: ttl,
            })
        }
        ["connector", id_str, "grid", "operating_mode", "set"] => {
            let side = id_str.parse::<u8>().ok()?;
            Some(MqttCommand::SetTicMode {
                side,
                mode: payload.to_string(),
            })
        }
        ["connector", id_str, "grid", "tic", "pull", "set"] => {
            let side = id_str.parse::<u8>().ok()?;
            Some(MqttCommand::PullTicInfo { side })
        }
        _ => None,
    }
}

/// Helper parsing either raw numeric float string or JSON payload `{"voltage": 235.0, "ttl_seconds": 60}`.
fn parse_voltage_payload(raw: &str) -> Option<(f32, Option<u64>)> {
    let raw = raw.trim();
    if raw.starts_with('{') {
        #[derive(serde::Deserialize)]
        struct VoltageJson {
            voltage: f32,
            ttl_seconds: Option<u64>,
        }
        if let Ok(parsed) = serde_json::from_str::<VoltageJson>(raw) {
            return Some((parsed.voltage, parsed.ttl_seconds));
        }
    }

    if let Ok(v) = raw.parse::<f32>() {
        return Some((v, None));
    }

    None
}

/// Generates all unitary scalar MQTT topics and their string values for a given station snapshot.
pub fn generate_telemetry_topics(
    base_topic: &str,
    snapshot: &StationSnapshot,
) -> Vec<(String, String)> {
    generate_telemetry_topics_with_sessions(
        base_topic,
        snapshot,
        crate::session::SessionStore::global(),
    )
}

/// Generates all unitary scalar MQTT topics and their string values using an explicit [`SessionStore`].
pub fn generate_telemetry_topics_with_sessions(
    base_topic: &str,
    snapshot: &StationSnapshot,
    sessions: &crate::session::SessionStore,
) -> Vec<(String, String)> {
    let mut topics = Vec::with_capacity(64);
    let base = base_topic.trim_end_matches('/');

    // 1. Station-level topics
    topics.push((
        format!("{}/station/vendor", base),
        snapshot.station.vendor.clone(),
    ));
    topics.push((
        format!("{}/station/model", base),
        snapshot.station.model.clone(),
    ));
    topics.push((
        format!("{}/station/serial_number", base),
        snapshot.station.serial_number.clone(),
    ));
    topics.push((
        format!("{}/station/firmware_version", base),
        snapshot.station.firmware_version.clone(),
    ));
    topics.push((
        format!("{}/station/hardware_version", base),
        snapshot.station.hardware_version.clone(),
    ));
    topics.push((
        format!("{}/station/link_version", base),
        snapshot.station.link_version.clone(),
    ));
    topics.push((
        format!("{}/station/mac_address", base),
        snapshot.station.mac_address.clone().unwrap_or_default(),
    ));
    if let Some(ref prod_date) = snapshot.station.production_date {
        topics.push((
            format!("{}/station/production_date", base),
            prod_date.clone(),
        ));
    }
    if let Some(bt) = snapshot.station.bluetooth_enabled {
        topics.push((
            format!("{}/station/bluetooth_enabled", base),
            bt.to_string(),
        ));
    }
    if let Some(ref board_code) = snapshot.station.board_code {
        topics.push((format!("{}/station/board_code", base), board_code.clone()));
    }
    topics.push((
        format!("{}/station/custom_firmware_active", base),
        snapshot
            .station
            .custom_firmware_active
            .unwrap_or(false)
            .to_string(),
    ));
    if let Some(ref about) = snapshot.station.custom_firmware_about {
        topics.push((
            format!("{}/station/custom_firmware_about", base),
            about.clone(),
        ));
    }
    if let Some(ref caps) = snapshot.station.capabilities {
        topics.push((
            format!("{}/station/capabilities/phases", base),
            caps.phases.to_string(),
        ));
        topics.push((
            format!("{}/station/capabilities/max_power_kw", base),
            format!("{:.1}", caps.max_power_kw),
        ));
        topics.push((
            format!("{}/station/capabilities/min_current_amps", base),
            caps.min_current_amps.to_string(),
        ));
        topics.push((
            format!("{}/station/capabilities/max_current_amps", base),
            caps.max_current_amps.to_string(),
        ));
        topics.push((
            format!("{}/station/capabilities/has_schuko", base),
            caps.has_schuko.to_string(),
        ));
        topics.push((
            format!("{}/station/capabilities/charging_points", base),
            caps.charging_points.to_string(),
        ));
        topics.push((
            format!("{}/station/capabilities/is_known", base),
            caps.is_known.to_string(),
        ));
        topics.push((
            format!("{}/station/capabilities/has_tic", base),
            caps.has_tic.to_string(),
        ));
    }
    topics.push((
        format!("{}/station/is_dual", base),
        snapshot.station.is_dual.to_string(),
    ));
    topics.push((
        format!("{}/station/available_connectors", base),
        snapshot
            .station
            .available_connectors
            .iter()
            .map(|n| n.to_string())
            .collect::<Vec<_>>()
            .join(","),
    ));

    let serial_status_str = match snapshot.station.serial_connection.status {
        greenup_driver::SerialStatus::UsbConnected => "usb_connected",
        greenup_driver::SerialStatus::UsbDisconnected => "usb_disconnected",
        greenup_driver::SerialStatus::UsbConnecting => "usb_connecting",
        greenup_driver::SerialStatus::UsbNoResponse => "usb_no_response",
    };
    topics.push((
        format!("{}/station/serial/status", base),
        serial_status_str.to_string(),
    ));
    topics.push((
        format!("{}/station/serial/port", base),
        snapshot.station.serial_connection.port.clone(),
    ));
    topics.push((
        format!("{}/station/serial/sniffer_mode", base),
        snapshot.station.serial_connection.sniffer_mode.to_string(),
    ));
    topics.push((
        format!("{}/station/serial/message", base),
        snapshot.station.serial_connection.message.clone(),
    ));
    if let Some(last_rx) = snapshot.station.serial_connection.last_rx_secs_ago {
        topics.push((
            format!("{}/station/serial/last_rx_secs_ago", base),
            last_rx.to_string(),
        ));
    }

    let total_power_w: f32 = snapshot.connectors.iter().map(|c| c.meter.power_w).sum();
    topics.push((
        format!("{}/station/total_active_power_w", base),
        format!("{:.1}", total_power_w),
    ));

    let station_voltage = snapshot
        .connectors
        .first()
        .map(|c| c.meter.voltage_v)
        .unwrap_or(230.0);
    topics.push((
        format!("{}/station/voltage_v", base),
        format!("{:.1}", station_voltage),
    ));

    let voltage_source = snapshot
        .connectors
        .first()
        .map(|c| c.meter.voltage_source.as_str())
        .unwrap_or("default");
    topics.push((
        format!("{}/station/voltage_source", base),
        voltage_source.to_string(),
    ));
    if let Some(ttl) = snapshot
        .connectors
        .first()
        .and_then(|c| c.meter.voltage_ttl_remaining_s)
    {
        topics.push((
            format!("{}/station/voltage_ttl_remaining_s", base),
            ttl.to_string(),
        ));
    }

    // Software Update status topics
    topics.push((
        format!("{}/station/update/status", base),
        snapshot.station.update.status.as_str().to_string(),
    ));
    topics.push((
        format!("{}/station/update/available", base),
        snapshot.station.update.update_available.to_string(),
    ));
    let latest_ver = snapshot
        .station
        .update
        .latest_version
        .clone()
        .unwrap_or_else(|| snapshot.station.update.current_version.clone());
    topics.push((
        format!("{}/station/update/latest_version", base),
        latest_ver,
    ));
    topics.push((
        format!("{}/station/update/release_url", base),
        snapshot.station.update.release_url.clone(),
    ));

    // 2. Connector-level topics
    for conn in &snapshot.connectors {
        let prefix = format!("{}/connector/{}", base, conn.id);

        // Status
        topics.push((format!("{}/status/state", prefix), conn.status.iec.clone()));
        let ocpp_str = match conn.status.ocpp {
            crate::telemetry::OcppChargePointStatus::Available => "Available",
            crate::telemetry::OcppChargePointStatus::Preparing => "Preparing",
            crate::telemetry::OcppChargePointStatus::Charging => "Charging",
            crate::telemetry::OcppChargePointStatus::SuspendedEVSE => "SuspendedEVSE",
            crate::telemetry::OcppChargePointStatus::SuspendedEV => "SuspendedEV",
            crate::telemetry::OcppChargePointStatus::Faulted => "Faulted",
            crate::telemetry::OcppChargePointStatus::Unavailable => "Unavailable",
        };
        topics.push((
            format!("{}/status/ocpp_status", prefix),
            ocpp_str.to_string(),
        ));
        topics.push((
            format!("{}/status/raw_code", prefix),
            conn.status.raw_code.clone(),
        ));
        topics.push((
            format!("{}/status/active_socket", prefix),
            conn.status.active_socket.clone(),
        ));
        topics.push((
            format!("{}/status/vehicle_connected", prefix),
            conn.status.vehicle_connected.to_string(),
        ));
        topics.push((
            format!("{}/status/charging", prefix),
            conn.status.charging.to_string(),
        ));
        topics.push((
            format!("{}/status/session_stopped", prefix),
            conn.status.session_stopped.to_string(),
        ));
        topics.push((
            format!("{}/status/charge_complete", prefix),
            conn.status.charge_complete.to_string(),
        ));
        topics.push((
            format!("{}/status/local_override", prefix),
            conn.status.local_override.to_string(),
        ));
        topics.push((
            format!("{}/status/error_code", prefix),
            conn.status.error_code.clone(),
        ));
        topics.push((
            format!("{}/status/error_description", prefix),
            conn.status.error_description.clone().unwrap_or_default(),
        ));

        // Meter
        topics.push((
            format!("{}/meter/active_power_w", prefix),
            format!("{:.1}", conn.meter.power_w),
        ));
        topics.push((
            format!("{}/meter/energy_total_kwh", prefix),
            format!("{:.3}", conn.meter.energy_kwh),
        ));
        topics.push((
            format!("{}/meter/energy_total_wh", prefix),
            format!("{:.1}", conn.meter.energy_total_wh),
        ));
        topics.push((
            format!("{}/meter/lifetime_energy_kwh", prefix),
            format!("{:.3}", conn.meter.lifetime_energy_kwh),
        ));
        topics.push((
            format!("{}/meter/lifetime_energy_wh", prefix),
            format!("{:.1}", conn.meter.lifetime_energy_wh),
        ));
        topics.push((
            format!("{}/meter/voltage_v", prefix),
            format!("{:.1}", conn.meter.voltage_v),
        ));
        topics.push((
            format!("{}/meter/voltage_source", prefix),
            conn.meter.voltage_source.clone(),
        ));
        if let Some(ttl) = conn.meter.voltage_ttl_remaining_s {
            topics.push((
                format!("{}/meter/voltage_ttl_remaining_s", prefix),
                ttl.to_string(),
            ));
        }
        topics.push((
            format!("{}/meter/current_amps", prefix),
            format!("{:.2}", conn.meter.current_a),
        ));
        topics.push((
            format!("{}/meter/current_l1_amps", prefix),
            format!("{:.2}", conn.meter.currents_a[0]),
        ));
        topics.push((
            format!("{}/meter/current_l2_amps", prefix),
            format!("{:.2}", conn.meter.currents_a[1]),
        ));
        topics.push((
            format!("{}/meter/current_l3_amps", prefix),
            format!("{:.2}", conn.meter.currents_a[2]),
        ));
        topics.push((
            format!("{}/meter/frequency_hz", prefix),
            format!("{:.1}", conn.meter.frequency_hz),
        ));

        // Control
        let charge_payload = if conn.control.charge_authorized {
            "ON"
        } else {
            "OFF"
        };
        topics.push((
            format!("{}/control/charge", prefix),
            charge_payload.to_string(),
        ));
        topics.push((
            format!("{}/control/setpoint_amps", prefix),
            conn.control.setpoint_amps.to_string(),
        ));
        if let Some(amps_f) = conn.control.setpoint_amps_f {
            topics.push((
                format!("{}/control/setpoint_amps_f", prefix),
                format!("{:.1}", amps_f),
            ));
        }
        topics.push((
            format!("{}/control/applied_limit_amps", prefix),
            conn.control.applied_limit_amps.to_string(),
        ));
        topics.push((
            format!("{}/control/min_allowed_amps", prefix),
            conn.control.min_allowed_amps.to_string(),
        ));
        topics.push((
            format!("{}/control/max_hardware_amps", prefix),
            conn.control.max_hardware_amps.to_string(),
        ));
        topics.push((
            format!("{}/control/local_override", prefix),
            conn.control.local_override.to_string(),
        ));
        if let Some(pilot_v) = conn.control.pilot_voltage {
            topics.push((
                format!("{}/control/pilot_voltage_v", prefix),
                pilot_v.to_string(),
            ));
        }

        // Grid (Linky TIC)
        topics.push((
            format!("{}/grid/tic_connected", prefix),
            conn.grid.tic_connected.to_string(),
        ));
        topics.push((
            format!("{}/grid/tic_mode", prefix),
            conn.grid.tic_mode.clone(),
        ));
        if let Some(baud) = conn.grid.tic_baud_rate {
            topics.push((format!("{}/grid/tic_baud_rate", prefix), baud.to_string()));
        }
        if let Some(op_mode) = conn.grid.operating_mode {
            topics.push((
                format!("{}/grid/operating_mode", prefix),
                op_mode.as_str().to_string(),
            ));
        }
        if let Some(ref tic_info) = conn.grid.telemetry {
            let frame_mode_str = match &tic_info.mode {
                TicFrameMode::None => "aucun".to_string(),
                TicFrameMode::Historic => "historique".to_string(),
                TicFrameMode::Standard => "standard".to_string(),
                TicFrameMode::Other(s) => s.to_ascii_lowercase(),
            };
            topics.push((format!("{}/grid/tic/mode", prefix), frame_mode_str));
            for (k, v) in &tic_info.fields {
                let val_str = match v {
                    TicValue::Int(i) => i.to_string(),
                    TicValue::Float(f) => f.to_string(),
                    TicValue::Text(s) => s.clone(),
                };
                topics.push((
                    format!("{}/grid/tic/{}", prefix, k.to_ascii_lowercase()),
                    val_str,
                ));
            }
        }

        // Session
        let (active, duration, energy_wh) = match sessions.get_active_session_id_for_side(conn.id) {
            Some(_) => {
                let is_act = sessions.is_active_for_side(conn.id);
                // Try to get live summary if possible
                let session_tel = crate::telemetry::Telemetry {
                    side: conn.id,
                    energy: conn.meter.energy_total_wh,
                    ..Default::default()
                };
                if let Some(summary) =
                    sessions.get_active_session_summary_for_side(conn.id, &session_tel)
                {
                    (
                        true,
                        summary.elapsed_seconds,
                        (summary.total_energy_kwh * 1000.0),
                    )
                } else {
                    (is_act, 0, 0.0)
                }
            }
            None => (false, 0, 0.0),
        };

        topics.push((format!("{}/session/active", prefix), active.to_string()));
        topics.push((
            format!("{}/session/duration_seconds", prefix),
            duration.to_string(),
        ));
        topics.push((
            format!("{}/session/energy_wh", prefix),
            format!("{:.1}", energy_wh),
        ));
    }

    topics
}

/// Returns Home Assistant discovery metadata `(device_class, unit, state_class, icon)` for a TIC register.
fn tic_ha_field_metadata(
    key: &str,
) -> (
    Option<&'static str>,
    Option<&'static str>,
    Option<&'static str>,
    &'static str,
) {
    match key {
        "URMS1" | "URMS2" | "URMS3" => (
            Some("voltage"),
            Some("V"),
            Some("measurement"),
            "mdi:sine-wave",
        ),
        "IRMS1" | "IRMS2" | "IRMS3" | "IINST" | "IINST2" | "IINST3" | "ISOUSC" | "ADPS" => (
            Some("current"),
            Some("A"),
            Some("measurement"),
            "mdi:current-ac",
        ),
        "SINSTS" | "SINSTS1" | "SINSTS2" | "SINSTS3" | "SINSTI" | "PAPP" => (
            Some("apparent_power"),
            Some("VA"),
            Some("measurement"),
            "mdi:flash",
        ),
        "PREF" => (
            Some("apparent_power"),
            Some("kVA"),
            Some("measurement"),
            "mdi:flash-outline",
        ),
        "EAST" | "EAIT" | "EASF01" | "EASF02" | "BASE" | "HCHC" | "HCHP" => (
            Some("energy"),
            Some("Wh"),
            Some("total_increasing"),
            "mdi:counter",
        ),
        _ => (None, None, None, "mdi:meter-electric"),
    }
}

/// Helper creating a Home Assistant discovery entity config.
pub fn generate_ha_discovery_payloads(
    base_topic: &str,
    snapshot: &StationSnapshot,
) -> Vec<(String, String)> {
    let mut configs = Vec::with_capacity(32);
    let base = base_topic.trim_end_matches('/');

    let serial_raw = if !snapshot.station.serial_number.is_empty() {
        &snapshot.station.serial_number
    } else if !snapshot.station.model.is_empty() {
        &snapshot.station.model
    } else {
        "station"
    };
    let clean_serial = sanitize_identifier(serial_raw);
    let model = if snapshot.station.model.is_empty() {
        "Legrand Green'up"
    } else {
        &snapshot.station.model
    };
    let link_ver = &snapshot.station.link_version;
    let fw_ver = &snapshot.station.firmware_version;
    let hw_ver = &snapshot.station.hardware_version;

    let device_obj = serde_json::json!({
        "identifiers": [format!("greenup_{}", clean_serial)],
        "name": format!("Legrand Green'up ({})", model),
        "manufacturer": "Legrand",
        "model": model,
        "sw_version": format!("{} (FW {})", link_ver, fw_ver),
        "hw_version": hw_ver,
    });

    let availability_topic = format!("{}/availability", base);

    // Common station entities
    // 1. Station Total Active Power
    let topic_power = format!(
        "homeassistant/sensor/greenup_{}/station_total_power/config",
        clean_serial
    );
    let payload_power = serde_json::json!({
        "name": "Station Total Power",
        "unique_id": format!("{}_station_total_power", clean_serial),
        "state_topic": format!("{}/station/total_active_power_w", base),
        "unit_of_measurement": "W",
        "device_class": "power",
        "state_class": "measurement",
        "availability_topic": availability_topic,
        "payload_available": "online",
        "payload_not_available": "offline",
        "device": device_obj,
    });
    configs.push((topic_power, payload_power.to_string()));

    // 2. Station Grid Voltage Injection Number
    let topic_voltage = format!(
        "homeassistant/number/greenup_{}/station_voltage/config",
        clean_serial
    );
    let payload_voltage = serde_json::json!({
        "name": "Grid Voltage Injection",
        "unique_id": format!("{}_station_voltage", clean_serial),
        "state_topic": format!("{}/station/voltage_v", base),
        "command_topic": format!("{}/station/voltage/set", base),
        "min": 100.0,
        "max": 300.0,
        "step": 0.5,
        "unit_of_measurement": "V",
        "mode": "box",
        "icon": "mdi:flash-triangle",
        "availability_topic": availability_topic,
        "payload_available": "online",
        "payload_not_available": "offline",
        "device": device_obj,
    });
    configs.push((topic_voltage, payload_voltage.to_string()));

    // 3. Station Sniffer Mode Binary Sensor
    let topic_sniffer = format!(
        "homeassistant/binary_sensor/greenup_{}/station_sniffer_mode/config",
        clean_serial
    );
    let payload_sniffer = serde_json::json!({
        "name": "Station Sniffer Mode",
        "unique_id": format!("{}_station_sniffer_mode", clean_serial),
        "state_topic": format!("{}/station/serial/sniffer_mode", base),
        "payload_on": "true",
        "payload_off": "false",
        "icon": "mdi:ear-hearing",
        "availability_topic": availability_topic,
        "payload_available": "online",
        "payload_not_available": "offline",
        "device": device_obj,
    });
    configs.push((topic_sniffer, payload_sniffer.to_string()));

    // 4. Station Software Update Entity (native HA `update` platform)
    let topic_update = format!(
        "homeassistant/update/greenup_{}/station_update/config",
        clean_serial
    );
    let payload_update = serde_json::json!({
        "name": "Green'Up Link Update",
        "unique_id": format!("{}_station_update", clean_serial),
        "state_topic": format!("{}/station/link_version", base),
        "latest_version_topic": format!("{}/station/update/latest_version", base),
        "release_url": snapshot.station.update.release_url,
        "entity_category": "diagnostic",
        "availability_topic": availability_topic,
        "payload_available": "online",
        "payload_not_available": "offline",
        "device": device_obj,
    });
    configs.push((topic_update, payload_update.to_string()));

    // 5. Station Update Status Sensor (unknown / up_to_date / minor_available / major_available)
    let topic_update_status = format!(
        "homeassistant/sensor/greenup_{}/station_update_status/config",
        clean_serial
    );
    let payload_update_status = serde_json::json!({
        "name": "Station Update Status",
        "unique_id": format!("{}_station_update_status", clean_serial),
        "state_topic": format!("{}/station/update/status", base),
        "entity_category": "diagnostic",
        "icon": "mdi:package-up",
        "availability_topic": availability_topic,
        "payload_available": "online",
        "payload_not_available": "offline",
        "device": device_obj,
    });
    configs.push((topic_update_status, payload_update_status.to_string()));

    // Entities per Connector
    for conn in &snapshot.connectors {
        let id = conn.id;
        let prefix = format!("{}/connector/{}", base, id);
        let point_label = if snapshot.station.is_dual {
            format!("Charge Point {}", id)
        } else {
            "Charge Point".to_string()
        };

        // Active Power Sensor
        let t = format!(
            "homeassistant/sensor/greenup_{}/point_{}_power/config",
            clean_serial, id
        );
        let p = serde_json::json!({
            "name": format!("{} Power", point_label),
            "unique_id": format!("{}_point_{}_power", clean_serial, id),
            "state_topic": format!("{}/meter/active_power_w", prefix),
            "unit_of_measurement": "W",
            "device_class": "power",
            "state_class": "measurement",
            "availability_topic": availability_topic,
            "payload_available": "online",
            "payload_not_available": "offline",
            "device": device_obj,
        });
        configs.push((t, p.to_string()));

        // Total Energy Sensor (current session)
        let t = format!(
            "homeassistant/sensor/greenup_{}/point_{}_total_energy/config",
            clean_serial, id
        );
        let p = serde_json::json!({
            "name": format!("{} Total Energy", point_label),
            "unique_id": format!("{}_point_{}_total_energy", clean_serial, id),
            "state_topic": format!("{}/meter/energy_total_kwh", prefix),
            "unit_of_measurement": "kWh",
            "device_class": "energy",
            "state_class": "total_increasing",
            "availability_topic": availability_topic,
            "payload_available": "online",
            "payload_not_available": "offline",
            "device": device_obj,
        });
        configs.push((t, p.to_string()));

        // Cumulative Lifetime Energy Sensor (persisted across sessions & reboots)
        let t = format!(
            "homeassistant/sensor/greenup_{}/point_{}_lifetime_energy/config",
            clean_serial, id
        );
        let p = serde_json::json!({
            "name": format!("{} Lifetime Energy", point_label),
            "unique_id": format!("{}_point_{}_lifetime_energy", clean_serial, id),
            "state_topic": format!("{}/meter/lifetime_energy_kwh", prefix),
            "unit_of_measurement": "kWh",
            "device_class": "energy",
            "state_class": "total_increasing",
            "availability_topic": availability_topic,
            "payload_available": "online",
            "payload_not_available": "offline",
            "device": device_obj,
        });
        configs.push((t, p.to_string()));

        // Current Sensor
        let t = format!(
            "homeassistant/sensor/greenup_{}/point_{}_current/config",
            clean_serial, id
        );
        let p = serde_json::json!({
            "name": format!("{} Current", point_label),
            "unique_id": format!("{}_point_{}_current", clean_serial, id),
            "state_topic": format!("{}/meter/current_amps", prefix),
            "unit_of_measurement": "A",
            "device_class": "current",
            "state_class": "measurement",
            "availability_topic": availability_topic,
            "payload_available": "online",
            "payload_not_available": "offline",
            "device": device_obj,
        });
        configs.push((t, p.to_string()));

        // Per-phase Current Sensors (L1, L2, L3)
        for (phase_idx, topic_suffix) in [
            (1, "current_l1_amps"),
            (2, "current_l2_amps"),
            (3, "current_l3_amps"),
        ] {
            let t = format!(
                "homeassistant/sensor/greenup_{}/point_{}_current_l{}/config",
                clean_serial, id, phase_idx
            );
            let p = serde_json::json!({
                "name": format!("{} Current L{}", point_label, phase_idx),
                "unique_id": format!("{}_point_{}_current_l{}", clean_serial, id, phase_idx),
                "state_topic": format!("{}/meter/{}", prefix, topic_suffix),
                "unit_of_measurement": "A",
                "device_class": "current",
                "state_class": "measurement",
                "availability_topic": availability_topic,
                "payload_available": "online",
                "payload_not_available": "offline",
                "device": device_obj,
            });
            configs.push((t, p.to_string()));
        }

        // Voltage Sensor
        let t = format!(
            "homeassistant/sensor/greenup_{}/point_{}_voltage/config",
            clean_serial, id
        );
        let p = serde_json::json!({
            "name": format!("{} Voltage", point_label),
            "unique_id": format!("{}_point_{}_voltage", clean_serial, id),
            "state_topic": format!("{}/meter/voltage_v", prefix),
            "unit_of_measurement": "V",
            "device_class": "voltage",
            "state_class": "measurement",
            "availability_topic": availability_topic,
            "payload_available": "online",
            "payload_not_available": "offline",
            "device": device_obj,
        });
        configs.push((t, p.to_string()));

        // IEC State Sensor
        let t = format!(
            "homeassistant/sensor/greenup_{}/point_{}_state/config",
            clean_serial, id
        );
        let p = serde_json::json!({
            "name": format!("{} IEC State", point_label),
            "unique_id": format!("{}_point_{}_state", clean_serial, id),
            "state_topic": format!("{}/status/state", prefix),
            "icon": "mdi:ev-station",
            "availability_topic": availability_topic,
            "payload_available": "online",
            "payload_not_available": "offline",
            "device": device_obj,
        });
        configs.push((t, p.to_string()));

        // OCPP Status Sensor
        let t = format!(
            "homeassistant/sensor/greenup_{}/point_{}_ocpp/config",
            clean_serial, id
        );
        let p = serde_json::json!({
            "name": format!("{} OCPP Status", point_label),
            "unique_id": format!("{}_point_{}_ocpp", clean_serial, id),
            "state_topic": format!("{}/status/ocpp_status", prefix),
            "icon": "mdi:ev-station",
            "availability_topic": availability_topic,
            "payload_available": "online",
            "payload_not_available": "offline",
            "device": device_obj,
        });
        configs.push((t, p.to_string()));

        // Applied Limit Sensor
        let t = format!(
            "homeassistant/sensor/greenup_{}/point_{}_applied_limit/config",
            clean_serial, id
        );
        let p = serde_json::json!({
            "name": format!("{} Applied Limit", point_label),
            "unique_id": format!("{}_point_{}_applied_limit", clean_serial, id),
            "state_topic": format!("{}/control/applied_limit_amps", prefix),
            "unit_of_measurement": "A",
            "device_class": "current",
            "icon": "mdi:speedometer",
            "availability_topic": availability_topic,
            "payload_available": "online",
            "payload_not_available": "offline",
            "device": device_obj,
        });
        configs.push((t, p.to_string()));

        // Vehicle Connected Binary Sensor
        let t = format!(
            "homeassistant/binary_sensor/greenup_{}/point_{}_connected/config",
            clean_serial, id
        );
        let p = serde_json::json!({
            "name": format!("{} Vehicle Connected", point_label),
            "unique_id": format!("{}_point_{}_connected", clean_serial, id),
            "state_topic": format!("{}/status/vehicle_connected", prefix),
            "payload_on": "true",
            "payload_off": "false",
            "device_class": "plug",
            "availability_topic": availability_topic,
            "payload_available": "online",
            "payload_not_available": "offline",
            "device": device_obj,
        });
        configs.push((t, p.to_string()));

        // Charging Binary Sensor
        let t = format!(
            "homeassistant/binary_sensor/greenup_{}/point_{}_charging/config",
            clean_serial, id
        );
        let p = serde_json::json!({
            "name": format!("{} Charging", point_label),
            "unique_id": format!("{}_point_{}_charging", clean_serial, id),
            "state_topic": format!("{}/status/charging", prefix),
            "payload_on": "true",
            "payload_off": "false",
            "device_class": "battery_charging",
            "availability_topic": availability_topic,
            "payload_available": "online",
            "payload_not_available": "offline",
            "device": device_obj,
        });
        configs.push((t, p.to_string()));

        // Local Override (Physical Button Forced Charge) Binary Sensor
        let t = format!(
            "homeassistant/binary_sensor/greenup_{}/point_{}_local_override/config",
            clean_serial, id
        );
        let p = serde_json::json!({
            "name": format!("{} Local Override", point_label),
            "unique_id": format!("{}_point_{}_local_override", clean_serial, id),
            "state_topic": format!("{}/status/local_override", prefix),
            "payload_on": "true",
            "payload_off": "false",
            "icon": "mdi:gesture-tap-button",
            "availability_topic": availability_topic,
            "payload_available": "online",
            "payload_not_available": "offline",
            "device": device_obj,
        });
        configs.push((t, p.to_string()));

        // Session Active Binary Sensor
        let t = format!(
            "homeassistant/binary_sensor/greenup_{}/point_{}_session_active/config",
            clean_serial, id
        );
        let p = serde_json::json!({
            "name": format!("{} Session Active", point_label),
            "unique_id": format!("{}_point_{}_session_active", clean_serial, id),
            "state_topic": format!("{}/session/active", prefix),
            "payload_on": "true",
            "payload_off": "false",
            "icon": "mdi:progress-clock",
            "availability_topic": availability_topic,
            "payload_available": "online",
            "payload_not_available": "offline",
            "device": device_obj,
        });
        configs.push((t, p.to_string()));

        // Charge Enable Switch
        let t = format!(
            "homeassistant/switch/greenup_{}/point_{}_charge/config",
            clean_serial, id
        );
        let p = serde_json::json!({
            "name": format!("{} Charge", point_label),
            "unique_id": format!("{}_point_{}_charge", clean_serial, id),
            "state_topic": format!("{}/control/charge", prefix),
            "command_topic": format!("{}/control/charge/set", prefix),
            "payload_on": "ON",
            "payload_off": "OFF",
            "icon": "mdi:ev-plug-type2",
            "availability_topic": availability_topic,
            "payload_available": "online",
            "payload_not_available": "offline",
            "device": device_obj,
        });
        configs.push((t, p.to_string()));

        // Current Setpoint Number
        let min_amps = conn.control.min_allowed_amps;
        let max_amps = conn.control.max_hardware_amps.max(32);
        let step = if snapshot.station.custom_firmware_active == Some(true) {
            0.1
        } else {
            1.0
        };
        let t = format!(
            "homeassistant/number/greenup_{}/point_{}_setpoint/config",
            clean_serial, id
        );
        let p = serde_json::json!({
            "name": format!("{} Current Setpoint", point_label),
            "unique_id": format!("{}_point_{}_setpoint", clean_serial, id),
            "state_topic": format!("{}/control/setpoint_amps", prefix),
            "command_topic": format!("{}/control/setpoint_amps/set", prefix),
            "min": min_amps,
            "max": max_amps,
            "step": step,
            "unit_of_measurement": "A",
            "mode": "slider",
            "icon": "mdi:current-ac",
            "availability_topic": availability_topic,
            "payload_available": "online",
            "payload_not_available": "offline",
            "device": device_obj,
        });
        configs.push((t, p.to_string()));

        if snapshot.station.custom_firmware_active == Some(true) {
            let t = format!(
                "homeassistant/select/greenup_{}/point_{}_tic_operating_mode/config",
                clean_serial, id
            );
            let p = serde_json::json!({
                "name": format!("{} TIC Operating Mode", point_label),
                "unique_id": format!("{}_point_{}_tic_operating_mode", clean_serial, id),
                "state_topic": format!("{}/grid/operating_mode", prefix),
                "command_topic": format!("{}/grid/operating_mode/set", prefix),
                "options": ["disabled", "normal", "shed_only", "hc_hp_only", "telemetry_only"],
                "icon": "mdi:meter-electric",
                "availability_topic": availability_topic,
                "payload_available": "online",
                "payload_not_available": "offline",
                "device": device_obj,
            });
            configs.push((t, p.to_string()));

            let t = format!(
                "homeassistant/button/greenup_{}/point_{}_tic_pull/config",
                clean_serial, id
            );
            let p = serde_json::json!({
                "name": format!("{} TIC Pull", point_label),
                "unique_id": format!("{}_point_{}_tic_pull", clean_serial, id),
                "command_topic": format!("{}/grid/tic/pull/set", prefix),
                "payload_press": "1",
                "icon": "mdi:refresh",
                "availability_topic": availability_topic,
                "payload_available": "online",
                "payload_not_available": "offline",
                "device": device_obj,
            });
            configs.push((t, p.to_string()));

            if let Some(ref tic_info) = conn.grid.telemetry {
                let t = format!(
                    "homeassistant/sensor/greenup_{}/point_{}_tic_frame_mode/config",
                    clean_serial, id
                );
                let p = serde_json::json!({
                    "name": format!("{} TIC Frame Mode", point_label),
                    "unique_id": format!("{}_point_{}_tic_frame_mode", clean_serial, id),
                    "state_topic": format!("{}/grid/tic/mode", prefix),
                    "icon": "mdi:meter-electric",
                    "availability_topic": availability_topic,
                    "payload_available": "online",
                    "payload_not_available": "offline",
                    "device": device_obj,
                });
                configs.push((t, p.to_string()));

                for key in tic_info.fields.keys() {
                    let key_lower = key.to_ascii_lowercase();
                    let (dev_class, unit, state_class, icon) = tic_ha_field_metadata(key);
                    let t = format!(
                        "homeassistant/sensor/greenup_{}/point_{}_tic_{}/config",
                        clean_serial, id, key_lower
                    );
                    let mut obj = serde_json::json!({
                        "name": format!("{} TIC {}", point_label, key),
                        "unique_id": format!("{}_point_{}_tic_{}", clean_serial, id, key_lower),
                        "state_topic": format!("{}/grid/tic/{}", prefix, key_lower),
                        "icon": icon,
                        "availability_topic": availability_topic,
                        "payload_available": "online",
                        "payload_not_available": "offline",
                        "device": device_obj,
                    });
                    if let Some(map) = obj.as_object_mut() {
                        if let Some(dc) = dev_class {
                            map.insert("device_class".to_string(), serde_json::json!(dc));
                        }
                        if let Some(u) = unit {
                            map.insert("unit_of_measurement".to_string(), serde_json::json!(u));
                        }
                        if let Some(sc) = state_class {
                            map.insert("state_class".to_string(), serde_json::json!(sc));
                        }
                    }
                    configs.push((t, obj.to_string()));
                }
            }
        }
    }

    configs
}

/// Executes an incoming MQTT command on the appropriate charge point or station.
async fn handle_mqtt_command(station: &SharedStation, command: MqttCommand) {
    match command {
        MqttCommand::SetCharge { side, action } => {
            let point = station.get_point(Some(side));
            if point.sniffer_mode() {
                logger::warn(
                    "MQTT",
                    &format!(
                        "Rejecting MQTT charge action on Side {}: sniffer mode active",
                        side
                    ),
                );
                return;
            }
            if !point.is_serial_connected() {
                logger::warn(
                    "MQTT",
                    &format!(
                        "Rejecting MQTT charge action on Side {}: USB serial link disconnected",
                        side
                    ),
                );
                return;
            }

            match crate::station::ChargeAction::from_mqtt_str(&action) {
                Some(parsed_action) => {
                    let _ =
                        crate::station::execute_charge_action(&point, parsed_action, "MQTT").await;
                }
                None => {
                    logger::warn(
                        "MQTT",
                        &format!(
                            "Point {}: Unknown charge action '{}' via MQTT",
                            side, action
                        ),
                    );
                }
            }
        }
        MqttCommand::SetCurrentLimit { side, amps } => {
            let point = station.get_point(Some(side));
            if point.sniffer_mode() {
                logger::warn(
                    "MQTT",
                    &format!(
                        "Rejecting MQTT current limit on Side {}: sniffer mode active",
                        side
                    ),
                );
                return;
            }
            if !point.is_serial_connected() {
                logger::warn(
                    "MQTT",
                    &format!(
                        "Rejecting MQTT current limit on Side {}: USB serial link disconnected",
                        side
                    ),
                );
                return;
            }

            point.sync_from_driver();
            if let Err(err_msg) = crate::custom_ext::send_current_limit(&point, amps).await {
                logger::warn("MQTT", &format!("Side {}: {}", side, err_msg));
            }
        }
        MqttCommand::SetTicMode { side, mode } => {
            let point = station.get_point(Some(side));
            point.sync_from_driver();
            let Some(parsed_mode) = TicOperatingMode::from_str_loose(&mode) else {
                logger::warn(
                    "MQTT",
                    &format!(
                        "Side {}: Invalid TIC operating mode '{}' via MQTT",
                        side, mode
                    ),
                );
                return;
            };
            if let Err(err) = crate::custom_ext::set_tic_mode(&point, parsed_mode).await {
                logger::warn(
                    "MQTT",
                    &format!(
                        "Side {}: Failed to set TIC operating mode via MQTT: {:?}",
                        side, err
                    ),
                );
            }
        }
        MqttCommand::PullTicInfo { side } => {
            let point = station.get_point(Some(side));
            point.sync_from_driver();
            match crate::custom_ext::pull_tic_info(&point).await {
                Ok(true) => {}
                Ok(false) => {
                    logger::debug(
                        "MQTT",
                        &format!(
                            "Side {}: Skipping TICInfo? pull (cached data < {}s)",
                            side,
                            point.tic_pull_interval_secs()
                        ),
                    );
                }
                Err(err) => {
                    logger::warn(
                        "MQTT",
                        &format!("Side {}: Failed to pull TICInfo via MQTT: {:?}", side, err),
                    );
                }
            }
        }
        MqttCommand::SetVoltage {
            side,
            voltage,
            ttl_seconds,
        } => {
            if voltage < 100.0 || voltage > 300.0 {
                logger::warn(
                    "MQTT",
                    &format!(
                        "Rejecting out of bounds external voltage via MQTT: {:.1}V",
                        voltage
                    ),
                );
                return;
            }

            let ttl = ttl_seconds.unwrap_or(60);
            logger::trace(
                "MQTT",
                &format!(
                    "External grid voltage updated via MQTT → {:.1}V (TTL: {}s)",
                    voltage, ttl
                ),
            );

            // Apply to Point 1 if target is side 1 or global
            if side.is_none() || side == Some(1) {
                if let Ok(mut tel) = station.point1.telemetry.lock() {
                    tel.set_external_voltage(voltage, ttl);
                }
            }

            // Apply to Point 2 if dual station and target is side 2 or global
            if side.is_none() || side == Some(2) {
                if let Some(ref p2) = *station.point2.read().unwrap_or_else(|e| e.into_inner()) {
                    if let Ok(mut tel) = p2.telemetry.lock() {
                        tel.set_external_voltage(voltage, ttl);
                    }
                }
            }
        }
    }
}

/// Spawns the autonomous background MQTT service.
pub fn spawn_mqtt_service(station: SharedStation, config: MqttConfig, api_token: Option<String>) {
    tokio::spawn(async move {
        run_mqtt_loop(station, config, api_token).await;
    });
}

/// Main MQTT client loop.
async fn run_mqtt_loop(station: SharedStation, config: MqttConfig, api_token: Option<String>) {
    let (host, port) = parse_broker_address(&config.broker);
    let base_topic = config.base_topic.trim_matches('/').to_string();
    let credentials = resolve_credentials(
        config.username.as_deref(),
        config.password.as_deref(),
        api_token.as_deref(),
    );

    let client_id = format!("greenup-link-{}", std::process::id());
    let mut mqttoptions = MqttOptions::new(&client_id, &host, port);
    mqttoptions.set_keep_alive(Duration::from_secs(15));
    mqttoptions.set_clean_session(true);

    let availability_topic = format!("{}/availability", base_topic);
    let will = LastWill::new(
        availability_topic.clone(),
        "offline",
        QoS::AtLeastOnce,
        true,
    );
    mqttoptions.set_last_will(will);

    if let Some((ref user, ref pass)) = credentials {
        mqttoptions.set_credentials(user, pass);
        logger::log(
            "MQTT",
            &format!(
                "Authenticating to MQTT broker '{}:{}' as user '{}'",
                host, port, user
            ),
        );
    } else {
        logger::log(
            "MQTT",
            &format!("Connecting to MQTT broker '{}:{}' (anonymous)", host, port),
        );
    }

    let (client, mut eventloop) = AsyncClient::new(mqttoptions, 256);

    let is_connected = Arc::new(AtomicBool::new(false));
    let is_connected_el = is_connected.clone();
    let client_el = client.clone();
    let base_topic_el = base_topic.clone();
    let availability_topic_el = availability_topic.clone();
    let station_el = station.clone();
    let host_el = host.clone();
    let (reconnect_tx, mut reconnect_rx) = tokio::sync::mpsc::channel::<()>(4);

    // Dedicated asynchronous task running the MQTT event loop (network I/O, incoming packets & keepalives).
    // Decoupled from the telemetry publisher task so outbound publishes never deadlock internal channels.
    tokio::spawn(async move {
        loop {
            match eventloop.poll().await {
                Ok(Event::Incoming(Packet::ConnAck(_ack))) => {
                    let was_connected = is_connected_el.swap(true, Ordering::SeqCst);
                    if !was_connected {
                        logger::log(
                            "MQTT",
                            &format!("Connected to MQTT broker '{}:{}'", host_el, port),
                        );
                    }

                    // Publish availability: online
                    let _ = client_el
                        .publish(&availability_topic_el, QoS::AtLeastOnce, true, "online")
                        .await;

                    // Subscribe to incoming command topics
                    let cmd_patterns = [
                        format!("{}/connector/+/control/charge/set", base_topic_el),
                        format!("{}/connector/+/control/setpoint_amps/set", base_topic_el),
                        format!("{}/station/voltage/set", base_topic_el),
                        format!("{}/connector/+/meter/voltage_v/set", base_topic_el),
                        format!("{}/connector/+/grid/operating_mode/set", base_topic_el),
                        format!("{}/connector/+/grid/tic/pull/set", base_topic_el),
                    ];
                    for pattern in &cmd_patterns {
                        if let Err(e) = client_el.subscribe(pattern, QoS::AtLeastOnce).await {
                            logger::warn(
                                "MQTT",
                                &format!("Failed to subscribe to '{}': {}", pattern, e),
                            );
                        }
                    }

                    let _ = reconnect_tx.try_send(());
                }
                Ok(Event::Incoming(Packet::Publish(publish))) => {
                    let topic = &publish.topic;
                    let payload_str = String::from_utf8_lossy(&publish.payload);
                    let cmd = parse_command_topic(&base_topic_el, topic, &payload_str);

                    if matches!(cmd, Some(MqttCommand::SetVoltage { .. })) {
                        logger::trace(
                            "MQTT",
                            &format!("Incoming message on '{}': {}", topic, payload_str.trim()),
                        );
                    } else {
                        logger::debug(
                            "MQTT",
                            &format!("Incoming message on '{}': {}", topic, payload_str.trim()),
                        );
                    }

                    if let Some(cmd) = cmd {
                        handle_mqtt_command(&station_el, cmd).await;
                    }
                }
                Ok(Event::Incoming(Packet::Disconnect)) => {
                    is_connected_el.store(false, Ordering::SeqCst);
                    logger::warn("MQTT", "Disconnected from MQTT broker");
                }
                Err(e) => {
                    let was_connected = is_connected_el.swap(false, Ordering::SeqCst);
                    if was_connected {
                        logger::warn(
                            "MQTT",
                            &format!("MQTT connection error: {}. Reconnecting...", e),
                        );
                    }
                    sleep(Duration::from_secs(2)).await;
                }
                _ => {}
            }
        }
    });

    let mut last_published_topics: HashMap<String, String> = HashMap::new();
    let mut last_periodic_refresh = Instant::now();
    let mut last_ha_discovery_serial: Option<String> = None;
    let mut last_ha_discovery_tic_keys: Vec<String> = Vec::new();

    // Periodic telemetry and Home Assistant discovery evaluation ticker
    let mut poll_interval = tokio::time::interval(Duration::from_millis(500));

    loop {
        poll_interval.tick().await;

        if reconnect_rx.try_recv().is_ok() {
            last_published_topics.clear();
            last_ha_discovery_serial = None;
            last_ha_discovery_tic_keys.clear();
            last_periodic_refresh = Instant::now();
        }

        if !is_connected.load(Ordering::SeqCst) {
            continue;
        }

        let snapshot = station.snapshot();

        // 1. Home Assistant Auto-Discovery
        if config.ha_discovery {
            let station_id_raw = if !snapshot.station.serial_number.is_empty() {
                snapshot.station.serial_number.as_str()
            } else if station.is_init_completed() && !snapshot.station.model.is_empty() {
                snapshot.station.model.as_str()
            } else {
                ""
            };

            // Only publish discovery once hardware metadata has been identified from ATmega
            if !station_id_raw.is_empty() {
                let clean_serial = sanitize_identifier(station_id_raw);

                let current_tic_keys: Vec<String> =
                    if snapshot.station.custom_firmware_active == Some(true) {
                        snapshot
                            .connectors
                            .iter()
                            .flat_map(|c| {
                                c.grid
                                    .telemetry
                                    .as_ref()
                                    .map(|t| {
                                        t.fields
                                            .keys()
                                            .map(|k| format!("{}:{}", c.id, k))
                                            .collect::<Vec<_>>()
                                    })
                                    .unwrap_or_default()
                            })
                            .collect()
                    } else {
                        Vec::new()
                    };

                if last_ha_discovery_serial.as_deref() != Some(&clean_serial)
                    || current_tic_keys != last_ha_discovery_tic_keys
                {
                    logger::log(
                        "MQTT",
                        &format!(
                            "Publishing Home Assistant MQTT Discovery entities for station '{}'",
                            clean_serial
                        ),
                    );
                    let discovery_payloads = generate_ha_discovery_payloads(&base_topic, &snapshot);
                    for (topic, payload) in discovery_payloads {
                        if let Err(e) = client
                            .publish(&topic, QoS::AtLeastOnce, true, payload.into_bytes())
                            .await
                        {
                            logger::warn(
                                "MQTT",
                                &format!("Failed to publish discovery topic '{}': {}", topic, e),
                            );
                        }
                    }
                    last_ha_discovery_serial = Some(clean_serial);
                    last_ha_discovery_tic_keys = current_tic_keys;
                }
            }
        }

        // 2. Periodic telemetry evaluation (Report-by-Exception + 60s full refresh)
        let now = Instant::now();
        let force_refresh = now.duration_since(last_periodic_refresh) >= Duration::from_secs(60);
        if force_refresh {
            last_periodic_refresh = now;
        }

        let topics =
            generate_telemetry_topics_with_sessions(&base_topic, &snapshot, &station.sessions);
        for (topic, value) in topics {
            let should_publish = force_refresh
                || match last_published_topics.get(&topic) {
                    Some(prev) => prev != &value,
                    None => true,
                };

            if should_publish {
                let _ = client
                    .publish(&topic, QoS::AtLeastOnce, true, value.clone().into_bytes())
                    .await;
                last_published_topics.insert(topic, value);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::telemetry::*;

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
                voltage: 234.5,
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
                voltage: 238.0,
                ttl_seconds: Some(120)
            })
        );

        // Connector voltage
        let v3 = parse_command_topic(base, "greenup/connector/2/meter/voltage_v/set", "230.0");
        assert_eq!(
            v3,
            Some(MqttCommand::SetVoltage {
                side: Some(2),
                voltage: 230.0,
                ttl_seconds: None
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
                    current_a: 0.0,
                    currents_a: [0.0, 0.0, 0.0],
                    voltage_v: 230.0,
                    voltage_source: "default".to_string(),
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
                    current_a: 0.0,
                    currents_a: [0.0, 0.0, 0.0],
                    voltage_v: 230.0,
                    voltage_source: "default".to_string(),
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
                    current_a: 0.0,
                    currents_a: [0.0, 0.0, 0.0],
                    voltage_v: 230.0,
                    voltage_source: "default".to_string(),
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
                    current_a: 0.0,
                    currents_a: [0.0, 0.0, 0.0],
                    voltage_v: 230.0,
                    voltage_source: "default".to_string(),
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
                    current_a: 16.0,
                    currents_a: [16.1, 15.9, 16.0],
                    voltage_v: 231.5,
                    voltage_source: "external".to_string(),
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
}
