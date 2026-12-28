use greenup_protocol::custom::{TicFrameMode, TicValue};

use crate::station::StationSnapshot;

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
    let station_voltages = snapshot
        .connectors
        .first()
        .map(|c| c.meter.voltages_v)
        .unwrap_or([230.0, 0.0, 0.0]);
    for (idx, v) in station_voltages.iter().enumerate() {
        topics.push((
            format!("{}/station/voltage_l{}_v", base, idx + 1),
            format!("{:.1}", v),
        ));
    }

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
        if let Some(sessions_cnt) = conn.meter.lifetime_sessions {
            topics.push((
                format!("{}/meter/lifetime_sessions", prefix),
                sessions_cnt.to_string(),
            ));
        }
        topics.push((
            format!("{}/meter/voltage_v", prefix),
            format!("{:.1}", conn.meter.voltage_v),
        ));
        topics.push((
            format!("{}/meter/voltage_l1_v", prefix),
            format!("{:.1}", conn.meter.voltages_v[0]),
        ));
        topics.push((
            format!("{}/meter/voltage_l2_v", prefix),
            format!("{:.1}", conn.meter.voltages_v[1]),
        ));
        topics.push((
            format!("{}/meter/voltage_l3_v", prefix),
            format!("{:.1}", conn.meter.voltages_v[2]),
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
