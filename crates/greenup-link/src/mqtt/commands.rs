use greenup_driver::logger;
use greenup_protocol::custom::TicOperatingMode;

use super::MqttCommand;
use crate::station::SharedStation;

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
            parse_voltage_payload(payload).map(|(phases, ttl)| MqttCommand::SetVoltage {
                side: None,
                phases,
                ttl_seconds: ttl,
            })
        }
        ["station", "voltage_l1", "set"] => {
            parse_single_phase_voltage_payload(payload, 0).map(|(phases, ttl)| {
                MqttCommand::SetVoltage {
                    side: None,
                    phases,
                    ttl_seconds: ttl,
                }
            })
        }
        ["station", "voltage_l2", "set"] => {
            parse_single_phase_voltage_payload(payload, 1).map(|(phases, ttl)| {
                MqttCommand::SetVoltage {
                    side: None,
                    phases,
                    ttl_seconds: ttl,
                }
            })
        }
        ["station", "voltage_l3", "set"] => {
            parse_single_phase_voltage_payload(payload, 2).map(|(phases, ttl)| {
                MqttCommand::SetVoltage {
                    side: None,
                    phases,
                    ttl_seconds: ttl,
                }
            })
        }
        ["connector", id_str, "meter", "voltage_v", "set"] => {
            let side = id_str.parse::<u8>().ok()?;
            parse_voltage_payload(payload).map(|(phases, ttl)| MqttCommand::SetVoltage {
                side: Some(side),
                phases,
                ttl_seconds: ttl,
            })
        }
        ["connector", id_str, "meter", "voltage_l1_v", "set"] => {
            let side = id_str.parse::<u8>().ok()?;
            parse_single_phase_voltage_payload(payload, 0).map(|(phases, ttl)| {
                MqttCommand::SetVoltage {
                    side: Some(side),
                    phases,
                    ttl_seconds: ttl,
                }
            })
        }
        ["connector", id_str, "meter", "voltage_l2_v", "set"] => {
            let side = id_str.parse::<u8>().ok()?;
            parse_single_phase_voltage_payload(payload, 1).map(|(phases, ttl)| {
                MqttCommand::SetVoltage {
                    side: Some(side),
                    phases,
                    ttl_seconds: ttl,
                }
            })
        }
        ["connector", id_str, "meter", "voltage_l3_v", "set"] => {
            let side = id_str.parse::<u8>().ok()?;
            parse_single_phase_voltage_payload(payload, 2).map(|(phases, ttl)| {
                MqttCommand::SetVoltage {
                    side: Some(side),
                    phases,
                    ttl_seconds: ttl,
                }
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
        ["connector", id_str, "meter", "lifetime_energy_kwh", "set"] => {
            let side = id_str.parse::<u8>().ok()?;
            let (energy_wh, force) = parse_lifetime_energy_payload(payload, true)?;
            Some(MqttCommand::SetLifetimeEnergy {
                side,
                energy_wh,
                force,
            })
        }
        ["connector", id_str, "meter", "lifetime_energy_wh", "set"] => {
            let side = id_str.parse::<u8>().ok()?;
            let (energy_wh, force) = parse_lifetime_energy_payload(payload, false)?;
            Some(MqttCommand::SetLifetimeEnergy {
                side,
                energy_wh,
                force,
            })
        }
        _ => None,
    }
}

/// Helper parsing scalar numeric float string or JSON payload:
/// - `{"voltage": 235.0, "ttl_seconds": 60}` (applies globally to all 3 phases)
/// - `{"voltages": [231.0, 229.5, 232.0], "ttl_seconds": 60}`
/// - `{"voltage_l1": 231.0, "voltage_l2": 229.5, "ttl_seconds": 60}`
fn parse_voltage_payload(raw: &str) -> Option<([Option<f32>; 3], Option<u64>)> {
    let raw = raw.trim();
    if raw.starts_with('{') {
        #[derive(serde::Deserialize)]
        struct VoltageJson {
            voltage: Option<f32>,
            voltages: Option<[f32; 3]>,
            voltage_l1: Option<f32>,
            voltage_l2: Option<f32>,
            voltage_l3: Option<f32>,
            ttl_seconds: Option<u64>,
        }
        let parsed = serde_json::from_str::<VoltageJson>(raw).ok()?;
        let has_array = parsed.voltages.is_some();
        let has_per_phase = parsed.voltage_l1.is_some()
            || parsed.voltage_l2.is_some()
            || parsed.voltage_l3.is_some();
        if (parsed.voltage.is_some() && (has_array || has_per_phase))
            || (has_array && has_per_phase)
        {
            return None;
        }
        if let Some(v) = parsed.voltage {
            return Some(([Some(v), Some(v), Some(v)], parsed.ttl_seconds));
        }
        if let Some(vs) = parsed.voltages {
            return Some(([Some(vs[0]), Some(vs[1]), Some(vs[2])], parsed.ttl_seconds));
        }
        if has_per_phase {
            return Some((
                [parsed.voltage_l1, parsed.voltage_l2, parsed.voltage_l3],
                parsed.ttl_seconds,
            ));
        }
        if parsed.ttl_seconds == Some(0) {
            return Some(([None, None, None], Some(0)));
        }
        return None;
    }

    let v = raw.parse::<f32>().ok()?;
    Some(([Some(v), Some(v), Some(v)], None))
}

/// Helper parsing a single-phase voltage topic (`.../voltage_l{1,2,3}_v/set`).
fn parse_single_phase_voltage_payload(
    raw: &str,
    phase_idx: usize,
) -> Option<([Option<f32>; 3], Option<u64>)> {
    let raw = raw.trim();
    let (v, ttl) = if raw.starts_with('{') {
        #[derive(serde::Deserialize)]
        struct SingleVoltageJson {
            voltage: f32,
            ttl_seconds: Option<u64>,
        }
        let parsed = serde_json::from_str::<SingleVoltageJson>(raw).ok()?;
        (parsed.voltage, parsed.ttl_seconds)
    } else {
        (raw.parse::<f32>().ok()?, None)
    };
    let mut phases = [None, None, None];
    phases[phase_idx] = Some(v);
    Some((phases, ttl))
}

/// Parses either a raw numeric string (`force = false`) or a JSON payload:
/// - for kWh topic: `{"energy_kwh": 142.85, "force": true}` or `{"value": 142.85, "force": true}`
/// - for Wh topic: `{"energy_wh": 142850.0, "force": true}` or `{"value": 142850.0, "force": true}`
fn parse_lifetime_energy_payload(raw: &str, is_kwh: bool) -> Option<(f64, bool)> {
    let raw = raw.trim();
    if raw.starts_with('{') {
        #[derive(serde::Deserialize)]
        struct LifetimeEnergyJson {
            energy_kwh: Option<f64>,
            energy_wh: Option<f64>,
            value: Option<f64>,
            #[serde(default)]
            force: bool,
        }
        let parsed = serde_json::from_str::<LifetimeEnergyJson>(raw).ok()?;
        let val = if is_kwh {
            if parsed.energy_wh.is_some() {
                return None;
            }
            parsed.energy_kwh.or(parsed.value)? * 1000.0
        } else {
            if parsed.energy_kwh.is_some() {
                return None;
            }
            parsed.energy_wh.or(parsed.value)?
        };
        if !val.is_finite() {
            return None;
        }
        return Some((val, parsed.force));
    }

    let num = raw.parse::<f64>().ok()?;
    let wh = if is_kwh { num * 1000.0 } else { num };
    if !wh.is_finite() {
        return None;
    }
    Some((wh, false))
}

/// Executes an incoming MQTT command on the appropriate charge point or station.
pub(super) async fn handle_mqtt_command(station: &SharedStation, command: MqttCommand) {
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
            phases,
            ttl_seconds,
        } => {
            if phases.iter().flatten().any(|&v| {
                !v.is_finite()
                    || !(crate::telemetry::MIN_VALID_VOLTAGE_V
                        ..=crate::telemetry::MAX_VALID_VOLTAGE_V)
                        .contains(&v)
            }) {
                logger::warn(
                    "MQTT",
                    &format!(
                        "Rejecting out of bounds external voltage via MQTT: {:?}",
                        phases
                    ),
                );
                return;
            }

            let ttl = ttl_seconds.unwrap_or(60);
            logger::trace(
                "MQTT",
                &format!(
                    "External grid voltage updated via MQTT → {:?} (TTL: {}s)",
                    phases, ttl
                ),
            );

            // Apply to Point 1 if target is side 1 or global
            if side.is_none() || side == Some(1) {
                if let Ok(mut tel) = station.point1.telemetry.lock() {
                    tel.set_external_phase_voltages(phases, ttl);
                }
            }

            // Apply to Point 2 if dual station and target is side 2 or global
            if side.is_none() || side == Some(2) {
                if let Some(ref p2) = *station.point2.read().unwrap_or_else(|e| e.into_inner()) {
                    if let Ok(mut tel) = p2.telemetry.lock() {
                        tel.set_external_phase_voltages(phases, ttl);
                    }
                }
            }
        }
        MqttCommand::SetLifetimeEnergy {
            side,
            energy_wh,
            force,
        } => {
            let (resolved_side, point) = match station.resolve_existing_point(Some(side)) {
                Ok(res) => res,
                Err(_) => {
                    logger::warn(
                        "MQTT",
                        &format!(
                            "Rejecting lifetime energy update via MQTT: charge point {} not available",
                            side
                        ),
                    );
                    return;
                }
            };
            match point.set_lifetime_energy_wh(energy_wh, force) {
                Ok(update) => {
                    logger::info(
                        "MQTT",
                        &format!(
                            "Side {}: Lifetime energy updated via MQTT {:.3} kWh -> {:.3} kWh (force={}, persisted={})",
                            resolved_side,
                            update.previous_wh / 1000.0,
                            update.new_wh / 1000.0,
                            force,
                            update.persisted
                        ),
                    );
                }
                Err(crate::station::LifetimeEnergyError::InvalidValue) => {
                    logger::warn(
                        "MQTT",
                        &format!(
                            "Side {}: Rejecting out of bounds lifetime energy via MQTT: {} Wh",
                            resolved_side, energy_wh
                        ),
                    );
                }
                Err(crate::station::LifetimeEnergyError::DecreaseRejected {
                    current_wh,
                    requested_wh,
                }) => {
                    logger::warn(
                        "MQTT",
                        &format!(
                            "Side {}: Ignoring lifetime energy decrease via MQTT ({:.3} kWh < {:.3} kWh; pass JSON with force=true to override)",
                            resolved_side,
                            requested_wh / 1000.0,
                            current_wh / 1000.0
                        ),
                    );
                }
            }
        }
    }
}
