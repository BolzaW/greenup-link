use super::sanitize_identifier;
use crate::station::StationSnapshot;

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

        // Per-phase Voltage Sensors (L1, L2, L3) — read-only on three-phase stations
        if snapshot
            .station
            .capabilities
            .as_ref()
            .is_some_and(|c| c.phases == 3)
        {
            for (phase_idx, topic_suffix) in [
                (1, "voltage_l1_v"),
                (2, "voltage_l2_v"),
                (3, "voltage_l3_v"),
            ] {
                let t = format!(
                    "homeassistant/sensor/greenup_{}/point_{}_voltage_l{}/config",
                    clean_serial, id, phase_idx
                );
                let p = serde_json::json!({
                    "name": format!("{} Voltage L{}", point_label, phase_idx),
                    "unique_id": format!("{}_point_{}_voltage_l{}", clean_serial, id, phase_idx),
                    "state_topic": format!("{}/meter/{}", prefix, topic_suffix),
                    "unit_of_measurement": "V",
                    "device_class": "voltage",
                    "state_class": "measurement",
                    "availability_topic": availability_topic,
                    "payload_available": "online",
                    "payload_not_available": "offline",
                    "device": device_obj,
                });
                configs.push((t, p.to_string()));
            }
        }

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
        let conn_is_custom = conn.control.setpoint_amps_f.is_some()
            || conn.grid.operating_mode.is_some()
            || conn.grid.telemetry.is_some()
            || conn.meter.lifetime_sessions.is_some()
            || (conn.id == 1 && snapshot.station.custom_firmware_active == Some(true));
        let min_amps = conn.control.min_allowed_amps;
        let max_amps = conn.control.max_hardware_amps.max(32);
        let step = if conn_is_custom { 0.1 } else { 1.0 };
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

        if conn_is_custom {
            if conn.meter.lifetime_sessions.is_some() {
                let t = format!(
                    "homeassistant/sensor/greenup_{}/point_{}_lifetime_sessions/config",
                    clean_serial, id
                );
                let p = serde_json::json!({
                    "name": format!("{} Lifetime Sessions", point_label),
                    "unique_id": format!("{}_point_{}_lifetime_sessions", clean_serial, id),
                    "state_topic": format!("{}/meter/lifetime_sessions", prefix),
                    "state_class": "total_increasing",
                    "icon": "mdi:counter",
                    "entity_category": "diagnostic",
                    "availability_topic": availability_topic,
                    "payload_available": "online",
                    "payload_not_available": "offline",
                    "device": device_obj,
                });
                configs.push((t, p.to_string()));
            }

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
                        "availability_mode": "all",
                        "availability": [
                            {
                                "topic": availability_topic,
                                "payload_available": "online",
                                "payload_not_available": "offline",
                            },
                            {
                                "topic": format!("{}/grid/tic_connected", prefix),
                                "payload_available": "true",
                                "payload_not_available": "false",
                            },
                        ],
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

/// Returns retained Home Assistant discovery config topics that should be cleared
/// (by publishing an empty retained payload) when custom firmware support is inactive
/// or downgraded (e.g. `V00.11.92` -> `V00.11.91` or `V00.X.X` -> stock `V01.X.X`).
pub fn generate_ha_discovery_removals(
    snapshot: &StationSnapshot,
    known_tic_keys: &std::collections::BTreeSet<String>,
) -> Vec<String> {
    let serial_raw = if !snapshot.station.serial_number.is_empty() {
        &snapshot.station.serial_number
    } else if !snapshot.station.model.is_empty() {
        &snapshot.station.model
    } else {
        return Vec::new();
    };
    let clean_serial = sanitize_identifier(serial_raw);
    let custom_active = snapshot.station.custom_firmware_active == Some(true);
    let custom_spec = if custom_active {
        greenup_protocol::custom::CustomFirmwareSpec::from_version(
            &snapshot.station.firmware_version,
        )
    } else {
        None
    };

    let mut removals = Vec::new();
    for conn in &snapshot.connectors {
        let id = conn.id;
        let conn_is_custom = custom_active
            || conn.grid.operating_mode.is_some()
            || conn.grid.telemetry.is_some()
            || conn.meter.lifetime_sessions.is_some();

        if !conn_is_custom {
            // Board is running stock firmware or custom_firmware=false: clear all custom-only entities
            removals.push(format!(
                "homeassistant/select/greenup_{}/point_{}_tic_operating_mode/config",
                clean_serial, id
            ));
            removals.push(format!(
                "homeassistant/button/greenup_{}/point_{}_tic_pull/config",
                clean_serial, id
            ));
            removals.push(format!(
                "homeassistant/sensor/greenup_{}/point_{}_tic_frame_mode/config",
                clean_serial, id
            ));
            removals.push(format!(
                "homeassistant/sensor/greenup_{}/point_{}_lifetime_sessions/config",
                clean_serial, id
            ));
            let key_prefix = format!("{}:", id);
            for composite in known_tic_keys {
                if let Some(raw_key) = composite.strip_prefix(&key_prefix) {
                    let key_lower = raw_key.to_ascii_lowercase();
                    removals.push(format!(
                        "homeassistant/sensor/greenup_{}/point_{}_tic_{}/config",
                        clean_serial, id, key_lower
                    ));
                }
            }
        } else if custom_spec.as_ref().is_some_and(|s| !s.has_eeprom_counters) {
            // Custom firmware is active, but version is older than V00.11.92 (e.g. V00.11.90/91):
            // clear only the V00.11.92+ lifetime_sessions entity in case of downgrade.
            removals.push(format!(
                "homeassistant/sensor/greenup_{}/point_{}_lifetime_sessions/config",
                clean_serial, id
            ));
        }
    }

    removals
}
