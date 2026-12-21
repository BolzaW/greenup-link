use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::IntoResponse,
    Json,
};
use greenup_driver::logger;
use greenup_driver::serial::TicStartError;
use greenup_protocol::Command;
use serde_json::json;

use super::{check_mode_allows_commands, check_serial_connected, SideQuery};
use crate::station::SharedStation;

#[derive(serde::Deserialize)]
pub struct BluetoothPayload {
    pub enabled: bool,
}

/// POST /api/current/:amps
pub(super) async fn set_current(
    State(station): State<SharedStation>,
    Path(amps): Path<f64>,
    Query(query): Query<SideQuery>,
) -> impl IntoResponse {
    let state = station.get_point(query.side);
    if let Err(res) = check_mode_allows_commands(&state) {
        return res;
    }
    if let Err(res) = check_serial_connected(&state) {
        return res;
    }
    state.sync_from_driver();
    match crate::custom_ext::send_current_limit(&state, amps).await {
        Ok((validated_amps, Some(amps_f))) => (
            StatusCode::OK,
            Json(json!({
                "status": "success",
                "message": format!("Current limit set to {:.1}A", amps_f),
                "amps": validated_amps,
                "amps_f": amps_f
            })),
        ),
        Ok((validated_amps, None)) => (
            StatusCode::OK,
            Json(json!({
                "status": "success",
                "message": format!("Current limit set to {}A", validated_amps)
            })),
        ),
        Err(err_msg) if err_msg == "Serial communication error" => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "Internal error: Failed to communicate with serial thread"})),
        ),
        Err(err_msg) => {
            logger::log(
                "API",
                &format!("Rejecting out of bounds current: {:.2}A", amps),
            );
            (StatusCode::BAD_REQUEST, Json(json!({"error": err_msg})))
        }
    }
}

const MAX_RAW_COMMAND_LEN: usize = 20;

pub(super) fn is_valid_raw_command(cmd: &str) -> bool {
    !cmd.is_empty()
        && cmd.len() <= MAX_RAW_COMMAND_LEN
        && cmd
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == ':' || c == '?')
}

/// POST /api/command
pub(super) async fn send_raw_command(
    State(station): State<SharedStation>,
    Query(query): Query<SideQuery>,
    body: String,
) -> impl IntoResponse {
    let state = station.get_point(query.side);
    if let Err(res) = check_mode_allows_commands(&state) {
        return res;
    }
    if let Err(res) = check_serial_connected(&state) {
        return res;
    }
    let cmd = body.trim();
    if !is_valid_raw_command(cmd) {
        logger::warn("API", &format!("Rejected invalid raw command: '{}'", cmd));
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "status": "error",
                "error": "Invalid command format. Allowed characters: [a-zA-Z0-9:?], length 1-20 characters."
            })),
        );
    }

    if cmd.eq_ignore_ascii_case("service") {
        logger::warn(
            "API",
            "Warning: ATmega interactive service menu triggered via raw command",
        );
    } else {
        logger::info("API", &format!("Raw command: {}", cmd));
    }

    if state
        .serial_tx
        .send(Command::Raw(cmd.to_string()))
        .await
        .is_ok()
    {
        (
            StatusCode::OK,
            Json(json!({"status": "success", "message": "Command sent"})),
        )
    } else {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "Serial communication error"})),
        )
    }
}

/// POST /api/tic/refresh
pub(super) async fn refresh_tic(
    State(station): State<SharedStation>,
    Query(query): Query<SideQuery>,
) -> impl IntoResponse {
    let state = station.get_point(query.side);
    if let Err(res) = check_mode_allows_commands(&state) {
        return res;
    }
    if let Err(res) = check_serial_connected(&state) {
        return res;
    }
    state.sync_from_driver();
    if state.is_custom_firmware_active() {
        logger::debug(
            "API",
            &format!("Manual TIC refresh (TICInfo?) on Side {}", state.side()),
        );
        return match crate::custom_ext::pull_tic_info(&state).await {
            Ok(true) => (
                StatusCode::OK,
                Json(json!({"status": "success", "message": "TICInfo? query sent"})),
            ),
            Ok(false) => (
                StatusCode::OK,
                Json(json!({
                    "status": "success",
                    "cached": true,
                    "message": format!("TICInfo cache is fresh (< {}s)", state.tic_pull_interval_secs())
                })),
            ),
            Err(_) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": "Serial communication error"})),
            ),
        };
    }
    logger::log(
        "API",
        &format!(
            "Manual TIC detection request (TICTM:1) on Side {}",
            state.side()
        ),
    );
    match crate::station::start_tic_detection(&state).await {
        Ok(()) => (
            StatusCode::OK,
            Json(json!({"status": "success", "message": "TIC detection started"})),
        ),
        Err(TicStartError::NotSupported) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "TIC is not supported on this charging station model"})),
        ),
        Err(TicStartError::NotInStateA(current)) => (
            StatusCode::BAD_REQUEST,
            Json(
                json!({"error": format!("TIC detection can only be done when the charging station is free (State:A). Current state: {}", current)}),
            ),
        ),
        Err(TicStartError::Serial) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "Serial communication error"})),
        ),
    }
}

#[derive(serde::Deserialize, Debug, Clone)]
pub(super) struct SetTicModePayload {
    mode: serde_json::Value,
}

pub(super) fn parse_tic_mode_value(
    val: &serde_json::Value,
) -> Option<greenup_protocol::custom::TicOperatingMode> {
    if let Some(n) = val.as_u64() {
        return u8::try_from(n)
            .ok()
            .and_then(greenup_protocol::custom::TicOperatingMode::from_code);
    }
    if let Some(s) = val.as_str() {
        return greenup_protocol::custom::TicOperatingMode::from_str_loose(s);
    }
    None
}

/// POST /api/tic/mode (custom firmware only)
pub(super) async fn set_tic_mode_handler(
    State(station): State<SharedStation>,
    Query(query): Query<SideQuery>,
    Json(payload): Json<SetTicModePayload>,
) -> impl IntoResponse {
    let state = station.get_point(query.side);
    state.sync_from_driver();
    if !state.is_custom_firmware_active() {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"error": "Custom firmware support is not active on this station"})),
        );
    }
    let Some(mode) = parse_tic_mode_value(&payload.mode) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(
                json!({"error": "Invalid TIC operating mode (expected 0..4 or disabled/normal/shed_only/hc_hp_only/telemetry_only)"}),
            ),
        );
    };
    match crate::custom_ext::set_tic_mode(&state, mode).await {
        Ok(()) => (
            StatusCode::OK,
            Json(json!({
                "status": "success",
                "operating_mode": mode,
                "code": mode.code()
            })),
        ),
        Err(crate::custom_ext::CustomActionError::SnifferMode) => (
            StatusCode::FORBIDDEN,
            Json(json!({"error": "Station is operating in Sniffer mode"})),
        ),
        Err(crate::custom_ext::CustomActionError::SerialDisconnected) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "USB serial link disconnected"})),
        ),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "Serial communication error"})),
        ),
    }
}

/// GET /api/tic/info (custom firmware only)
pub(super) async fn get_tic_info_handler(
    State(station): State<SharedStation>,
    Query(query): Query<SideQuery>,
) -> impl IntoResponse {
    let state = station.get_point(query.side);
    state.sync_from_driver();
    if !state.is_custom_firmware_active() {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"error": "Custom firmware support is not active on this station"})),
        );
    }
    let (operating_mode, telemetry) = if let Ok(tel) = state.telemetry.lock() {
        (tel.custom_tic_mode, tel.custom_tic_info.clone())
    } else {
        (None, None)
    };
    (
        StatusCode::OK,
        Json(json!({
            "operating_mode": operating_mode,
            "telemetry": telemetry
        })),
    )
}

/// POST /api/tic/info (custom firmware only - triggers immediate TICInfo? pull)
pub(super) async fn pull_tic_info_handler(
    State(station): State<SharedStation>,
    Query(query): Query<SideQuery>,
) -> impl IntoResponse {
    let state = station.get_point(query.side);
    state.sync_from_driver();
    match crate::custom_ext::pull_tic_info(&state).await {
        Ok(true) => (
            StatusCode::OK,
            Json(json!({"status": "success", "message": "TICInfo? query sent"})),
        ),
        Ok(false) => (
            StatusCode::OK,
            Json(json!({
                "status": "success",
                "cached": true,
                "message": format!("TICInfo cache is fresh (< {}s)", state.tic_pull_interval_secs())
            })),
        ),
        Err(crate::custom_ext::CustomActionError::NotActive) => (
            StatusCode::FORBIDDEN,
            Json(json!({"error": "Custom firmware support is not active on this station"})),
        ),
        Err(crate::custom_ext::CustomActionError::SnifferMode) => (
            StatusCode::FORBIDDEN,
            Json(json!({"error": "Station is operating in Sniffer mode"})),
        ),
        Err(crate::custom_ext::CustomActionError::SerialDisconnected) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "USB serial link disconnected"})),
        ),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "Serial communication error"})),
        ),
    }
}

#[derive(serde::Deserialize, Debug, Clone, Default)]
pub struct SetVoltagePayload {
    pub voltage: Option<f32>,
    pub voltages: Option<[f32; 3]>,
    pub voltage_l1: Option<f32>,
    pub voltage_l2: Option<f32>,
    pub voltage_l3: Option<f32>,
    pub ttl_seconds: Option<u64>,
}

fn validate_voltage_value(v: f32) -> bool {
    v.is_finite()
        && (crate::telemetry::MIN_VALID_VOLTAGE_V..=crate::telemetry::MAX_VALID_VOLTAGE_V)
            .contains(&v)
}

/// POST /api/voltage
/// Injects externally measured grid voltage(s) (e.g. from Home Assistant, Shelly 3EM, Linky TIC).
/// Supports backward-compatible scalar (`{"voltage": 234.5}`), 3-phase array
/// (`{"voltages": [231.0, 229.5, 232.0]}`), or partial per-phase keys
/// (`{"voltage_l1": 231.0, "voltage_l2": 229.5}`).
/// Applies globally to the station (all active charge points).
pub(super) async fn set_voltage(
    State(station): State<SharedStation>,
    Json(payload): Json<SetVoltagePayload>,
) -> impl IntoResponse {
    let ttl = payload.ttl_seconds.unwrap_or(60);
    let has_array = payload.voltages.is_some();
    let has_per_phase = payload.voltage_l1.is_some()
        || payload.voltage_l2.is_some()
        || payload.voltage_l3.is_some();

    if payload.voltage.is_some() && (has_array || has_per_phase) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "status": "error",
                "error": "Provide either 'voltage' (scalar) or per-phase fields ('voltages' / 'voltage_l1..3'), not both"
            })),
        );
    }
    if has_array && has_per_phase {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "status": "error",
                "error": "Provide either 'voltages' array or 'voltage_l1..3', not both"
            })),
        );
    }

    let phase_updates: [Option<f32>; 3] = if let Some(v) = payload.voltage {
        if !validate_voltage_value(v) {
            logger::log(
                "API",
                &format!("Rejecting out of bounds external voltage: {:.1}V", v),
            );
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "status": "error",
                    "error": "Voltage must be between 100.0 and 300.0 V"
                })),
            );
        }
        [Some(v), Some(v), Some(v)]
    } else if let Some(vs) = payload.voltages {
        if vs.iter().any(|&v| !validate_voltage_value(v)) {
            logger::log(
                "API",
                &format!("Rejecting out of bounds external voltages: {:?}", vs),
            );
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "status": "error",
                    "error": "All phase voltages must be between 100.0 and 300.0 V"
                })),
            );
        }
        [Some(vs[0]), Some(vs[1]), Some(vs[2])]
    } else if has_per_phase {
        let arr = [payload.voltage_l1, payload.voltage_l2, payload.voltage_l3];
        if arr.iter().flatten().any(|&v| !validate_voltage_value(v)) {
            logger::log(
                "API",
                &format!(
                    "Rejecting out of bounds per-phase external voltage: {:?}",
                    arr
                ),
            );
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "status": "error",
                    "error": "All phase voltages must be between 100.0 and 300.0 V"
                })),
            );
        }
        arr
    } else if ttl == 0 {
        // Explicit global reset: {"ttl_seconds": 0}
        [None, None, None]
    } else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "status": "error",
                "error": "Missing required field: provide 'voltage', 'voltages', or 'voltage_l1..3'"
            })),
        );
    };

    logger::trace(
        "API",
        &format!(
            "External grid voltage updated → {:?} (TTL: {}s)",
            phase_updates, ttl
        ),
    );

    // Apply to Point 1
    let (eff_voltage, eff_voltages, eff_source) = {
        let mut tel = station
            .point1
            .telemetry
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        tel.set_external_phase_voltages(phase_updates, ttl);
        (tel.voltage, tel.voltages, tel.voltage_source.clone())
    };

    // Apply to Point 2 if dual-point station
    if let Some(ref p2) = *station.point2.read().unwrap_or_else(|e| e.into_inner()) {
        if let Ok(mut tel) = p2.telemetry.lock() {
            tel.set_external_phase_voltages(phase_updates, ttl);
        }
    }

    (
        StatusCode::OK,
        Json(json!({
            "status": "success",
            "voltage": eff_voltage,
            "voltages": eff_voltages,
            "source": eff_source,
            "ttl_seconds": ttl
        })),
    )
}

#[derive(serde::Deserialize)]
pub struct SetLifetimeEnergyPayload {
    pub energy_kwh: Option<f64>,
    pub energy_wh: Option<f64>,
    #[serde(default)]
    pub force: bool,
}

/// POST /api/meter/lifetime-energy
/// Sets or restores the cumulative persisted lifetime energy counter for a charge point.
/// Purely software-side (no serial TX): allowed in Sniffer mode and while USB is disconnected,
/// but remains protected by `api_token` (and disallowed in Kiosk read-only mode).
pub(super) async fn set_lifetime_energy(
    State(station): State<SharedStation>,
    Query(query): Query<SideQuery>,
    Json(payload): Json<SetLifetimeEnergyPayload>,
) -> impl IntoResponse {
    let (side, point) = match station.resolve_existing_point(query.side) {
        Ok(res) => res,
        Err("not_found") => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({
                    "status": "error",
                    "error": format!("Charge point {} not found on this station", query.side.unwrap_or(2))
                })),
            );
        }
        Err(_) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "status": "error",
                    "error": "Invalid side parameter (expected 1 or 2)"
                })),
            );
        }
    };

    let energy_wh = match (payload.energy_kwh, payload.energy_wh) {
        (Some(kwh), None) => kwh * 1000.0,
        (None, Some(wh)) => wh,
        (Some(_), Some(_)) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "status": "error",
                    "error": "Provide either 'energy_kwh' or 'energy_wh', not both"
                })),
            );
        }
        (None, None) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "status": "error",
                    "error": "Missing required field: provide 'energy_kwh' or 'energy_wh'"
                })),
            );
        }
    };

    match point.set_lifetime_energy_wh(energy_wh, payload.force) {
        Ok(update) => {
            let prev_kwh = (update.previous_wh / 1000.0 * 1000.0).round() / 1000.0;
            let new_kwh = (update.new_wh / 1000.0 * 1000.0).round() / 1000.0;
            let new_wh = (update.new_wh * 10.0).round() / 10.0;
            logger::info(
                "API",
                &format!(
                    "Side {}: Lifetime energy updated {:.3} kWh -> {:.3} kWh (force={}, persisted={})",
                    side, prev_kwh, new_kwh, payload.force, update.persisted
                ),
            );
            (
                StatusCode::OK,
                Json(json!({
                    "status": "success",
                    "side": side,
                    "previous_energy_kwh": prev_kwh,
                    "lifetime_energy_kwh": new_kwh,
                    "lifetime_energy_wh": new_wh,
                    "persisted": update.persisted
                })),
            )
        }
        Err(crate::station::LifetimeEnergyError::InvalidValue) => (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "status": "error",
                "error": "Lifetime energy must be a finite number between 0 and 10000000 kWh (10000000000 Wh)"
            })),
        ),
        Err(crate::station::LifetimeEnergyError::DecreaseRejected {
            current_wh,
            requested_wh,
        }) => {
            let current_kwh = (current_wh / 1000.0 * 1000.0).round() / 1000.0;
            let requested_kwh = (requested_wh / 1000.0 * 1000.0).round() / 1000.0;
            logger::warn(
                "API",
                &format!(
                    "Side {}: Rejected lifetime energy decrease ({:.3} kWh < {:.3} kWh) without force=true",
                    side, requested_kwh, current_kwh
                ),
            );
            (
                StatusCode::CONFLICT,
                Json(json!({
                    "status": "error",
                    "error": format!(
                        "Requested lifetime energy ({:.3} kWh) is lower than current value ({:.3} kWh). Pass force=true to decrease or reset.",
                        requested_kwh, current_kwh
                    ),
                    "current_energy_kwh": current_kwh
                })),
            )
        }
    }
}

/// POST /api/bluetooth
pub(super) async fn set_bluetooth(
    State(station): State<SharedStation>,
    Query(query): Query<SideQuery>,
    Json(payload): Json<BluetoothPayload>,
) -> impl IntoResponse {
    let state = station.get_point(query.side);
    if let Err(res) = check_mode_allows_commands(&state) {
        return res;
    }
    if let Err(res) = check_serial_connected(&state) {
        return res;
    }
    let cmd = Command::SetBluetooth(payload.enabled);
    let log_msg = if payload.enabled {
        "Activating"
    } else {
        "Deactivating"
    };

    logger::log("API", &format!("{} Bluetooth requested", log_msg));

    if state.serial_tx.send(cmd).await.is_ok() {
        (
            StatusCode::OK,
            Json(
                json!({"status": "success", "message": format!("Bluetooth successfully {}", if payload.enabled { "activated" } else { "deactivated" })}),
            ),
        )
    } else {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "Serial communication error"})),
        )
    }
}

#[derive(serde::Deserialize)]
pub struct ChargeActionPayload {
    pub(super) action: String,
}

/// POST /api/charge
pub(super) async fn set_charge_state(
    State(station): State<SharedStation>,
    Query(query): Query<SideQuery>,
    Json(payload): Json<ChargeActionPayload>,
) -> impl IntoResponse {
    let state = station.get_point(query.side);
    if let Err(res) = check_mode_allows_commands(&state) {
        return res;
    }
    if let Err(res) = check_serial_connected(&state) {
        return res;
    }

    let action = match crate::station::ChargeAction::from_api_str(&payload.action) {
        Some(a) => a,
        None => {
            logger::warn(
                "API",
                &format!("Invalid charge action received: '{}'", payload.action),
            );
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"error": "Invalid action"})),
            );
        }
    };

    match crate::station::execute_charge_action(&state, action, "API").await {
        crate::station::ChargeActionOutcome::Executed => {
            (StatusCode::OK, Json(json!({"status": "success"})))
        }
        crate::station::ChargeActionOutcome::IgnoredLocalOverride { remaining_secs } => (
            StatusCode::OK,
            Json(json!({
                "status": "ignored",
                "reason": "local_override_active",
                "local_override": true,
                "lock_remaining_secs": remaining_secs
            })),
        ),
        crate::station::ChargeActionOutcome::NotSupportedWhileTicActive => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "not supported while TIC active"})),
        ),
        crate::station::ChargeActionOutcome::SerialError => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "Serial error"})),
        ),
    }
}
