use greenup_driver::logger;
use greenup_protocol::{commands::FunctioningMode, Command};

use super::state::AppState;

/// Supported charge and actuator control actions exposed via REST (`POST /api/charge`)
/// and MQTT (`.../control/charge/set`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChargeAction {
    /// Universal supervisor enable (`FM2:0` + `DOK`).
    Enable,
    /// Universal supervisor disable (`DNOK` + `FM2:1`), respecting `local_override`.
    Disable,
    /// Return to standalone / direct charge behavior: conditionally clears all locks and overrides without modifying `CC`.
    Standalone,
    /// Authorize / resume charging (`CAUOK`). Keeps cable locked and session open.
    Authorize,
    /// Cleanly suspend charging (`CAUNOK` -> `State:W` -> `State:B`/`J`/`F`). Keeps cable locked and session open.
    Suspend,
    /// Simulate physical Start button press (`SBOK`). Re-arms session from `State:M`/`P`.
    StartSession,
    /// Simulate physical Stop button press (`SBNOK`). Closes session (`WT/CT`) and unlocks T2S cable (`State:M`/`P`).
    StopSession,
    /// Enable the Type 2 socket (`T2COK`).
    EnableType2,
    /// Disable the Type 2 socket (`T2CNOK`). Aborts/unlocks any T2S session and freezes T2S detection in `State:A`.
    DisableType2,
    /// Enable the auxiliary domestic Schuko (2P+T) socket (`2PCOK`).
    EnableDomestic,
    /// Disable the auxiliary domestic Schuko (2P+T) socket (`2PCNOK`).
    DisableDomestic,
    /// Force immediate charging on Type 2 socket (`T2FOK`), bypassing schedules, `CAU`, and contact conditioning.
    ForceType2,
    /// Release forced Type 2 charging override (`T2FNOK`).
    UnforceType2,
    /// Force immediate charging on domestic Schuko socket (`2PFOK`), bypassing schedules, `CAU`, and contact conditioning.
    ForceDomestic,
    /// Release forced domestic charging override (`2PFNOK`).
    UnforceDomestic,
    /// Activate off-peak / schedule derogation (`DOK`) without modifying `FM2`.
    EnableDerogation,
    /// Deactivate off-peak / schedule derogation (`DNOK`) without modifying `FM2`.
    DisableDerogation,
    /// Stop any active charge (`State:W`), close session, and unlock the Type 2 cable (`Unlock`).
    Unlock,
    /// Put the station into persistent deep sleep (`SOK` -> `State:Y`, OCPP `Unavailable`).
    Sleep,
    /// Wake the station from deep sleep (`SNOK` -> `State:A`).
    Wake,
}

impl ChargeAction {
    /// Parses a REST API action string.
    pub fn from_api_str(action: &str) -> Option<Self> {
        match action.trim() {
            "enable" => Some(Self::Enable),
            "disable" => Some(Self::Disable),
            "standalone" | "autonomous" => Some(Self::Standalone),
            "authorize" => Some(Self::Authorize),
            "suspend" => Some(Self::Suspend),
            "start_session" => Some(Self::StartSession),
            "stop_session" => Some(Self::StopSession),
            "enable_type2" => Some(Self::EnableType2),
            "disable_type2" => Some(Self::DisableType2),
            "enable_domestic" => Some(Self::EnableDomestic),
            "disable_domestic" => Some(Self::DisableDomestic),
            "force_type2" => Some(Self::ForceType2),
            "unforce_type2" => Some(Self::UnforceType2),
            "force_domestic" => Some(Self::ForceDomestic),
            "unforce_domestic" => Some(Self::UnforceDomestic),
            "enable_derogation" => Some(Self::EnableDerogation),
            "disable_derogation" => Some(Self::DisableDerogation),
            "unlock" => Some(Self::Unlock),
            "sleep" => Some(Self::Sleep),
            "wake" => Some(Self::Wake),
            _ => None,
        }
    }

    /// Parses an MQTT payload for `.../control/charge/set` (includes Home Assistant switch ON/OFF aliases).
    pub fn from_mqtt_str(payload: &str) -> Option<Self> {
        let lower = payload.trim().to_lowercase();
        match lower.as_str() {
            "on" | "1" | "true" => Some(Self::Enable),
            "off" | "0" | "false" => Some(Self::Disable),
            other => Self::from_api_str(other),
        }
    }

    /// Returns the human-readable description and exact ATmega command sequence for this action.
    pub fn commands(self) -> (&'static str, Vec<Command>) {
        match self {
            Self::Enable => (
                "Charge enable (FM2:0 + DOK)",
                vec![
                    Command::SetExternalSignal(false),
                    Command::SetDerogation(true),
                ],
            ),
            Self::Disable => (
                "Charge disable (DNOK + FM2:1)",
                vec![
                    Command::SetDerogation(false),
                    Command::SetExternalSignal(true),
                ],
            ),
            Self::Standalone => ("Standalone charge (clear locks & overrides)", vec![]),
            Self::Authorize => (
                "▶ Charge authorize (CAUOK)",
                vec![Command::SetChargeAuthorization(true)],
            ),
            Self::Suspend => (
                "Charge suspend (CAUNOK)",
                vec![Command::SetChargeAuthorization(false)],
            ),
            Self::StartSession => (
                "▶ Start session / button press (SBOK)",
                vec![Command::SetStartButton(true)],
            ),
            Self::StopSession => (
                "Stop session & unlock / button press (SBNOK)",
                vec![Command::SetStartButton(false)],
            ),
            Self::EnableType2 => (
                "Enable Type 2 socket (T2COK)",
                vec![Command::AuthorizeType2(true)],
            ),
            Self::DisableType2 => (
                "Disable Type 2 socket (T2CNOK)",
                vec![Command::AuthorizeType2(false)],
            ),
            Self::EnableDomestic => (
                "Enable domestic Schuko socket (2PCOK)",
                vec![Command::AuthorizeDomestic(true)],
            ),
            Self::DisableDomestic => (
                "Disable domestic Schuko socket (2PCNOK)",
                vec![Command::AuthorizeDomestic(false)],
            ),
            Self::ForceType2 => (
                "Force Type 2 charge (T2FOK)",
                vec![Command::ForceType2(true)],
            ),
            Self::UnforceType2 => (
                "Unforce Type 2 charge (T2FNOK)",
                vec![Command::ForceType2(false)],
            ),
            Self::ForceDomestic => (
                "Force domestic Schuko charge (2PFOK)",
                vec![Command::ForceDomestic(true)],
            ),
            Self::UnforceDomestic => (
                "Unforce domestic Schuko charge (2PFNOK)",
                vec![Command::ForceDomestic(false)],
            ),
            Self::EnableDerogation => (
                "Enable off-peak derogation (DOK)",
                vec![Command::SetDerogation(true)],
            ),
            Self::DisableDerogation => (
                "Disable off-peak derogation (DNOK)",
                vec![Command::SetDerogation(false)],
            ),
            Self::Unlock => ("Unlock Type 2 cable (Unlock)", vec![Command::Unlock]),
            Self::Sleep => (
                "Enter station deep sleep (SOK -> State:Y)",
                vec![Command::SetSleep(true)],
            ),
            Self::Wake => (
                "Wake station from deep sleep (SNOK -> State:A)",
                vec![Command::SetSleep(false)],
            ),
        }
    }
}

/// Outcome of executing a [`ChargeAction`] on a charge point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChargeActionOutcome {
    Executed,
    IgnoredLocalOverride { remaining_secs: i64 },
    NotSupportedWhileTicActive,
    SerialError,
}

/// Executes a [`ChargeAction`] on the given [`AppState`], enforcing `local_override` protection on `Disable`
/// and rejecting `CAU` actions (`Suspend` / `Authorize`) while an active TIC is detected.
pub async fn execute_charge_action(
    point: &AppState,
    action: ChargeAction,
    log_source: &str,
) -> ChargeActionOutcome {
    if matches!(action, ChargeAction::Suspend | ChargeAction::Authorize) && point.is_tic_active() {
        logger::warn(
            log_source,
            &format!(
                "Side {}: Charge action '{:?}' rejected (not supported while TIC active)",
                point.side(),
                action
            ),
        );
        return ChargeActionOutcome::NotSupportedWhileTicActive;
    }

    if action == ChargeAction::Disable {
        if let Some(remaining) = point.is_disable_locked_by_local_override() {
            let lock_desc = if remaining < 0 {
                "locked until end of charge".to_string()
            } else {
                format!("{}s remaining", remaining)
            };
            logger::log(
                log_source,
                &format!(
                    "Side {}: Charge disable ignored (local_override active: {})",
                    point.side(),
                    lock_desc
                ),
            );
            return ChargeActionOutcome::IgnoredLocalOverride {
                remaining_secs: remaining,
            };
        }
        point.clear_local_override();
    }

    let (desc, mut cmds) = action.commands();
    let raw_atmega = point.driver.get_snapshot().atmega;
    match action {
        ChargeAction::Enable => {
            if raw_atmega.t2c == Some(false) {
                cmds.push(Command::AuthorizeType2(true));
            }
            if raw_atmega.dom_2pc == Some(false) {
                cmds.push(Command::AuthorizeDomestic(true));
            }
            if !point.is_tic_active() && raw_atmega.cau == Some(false) {
                cmds.push(Command::SetChargeAuthorization(true));
            }
        }
        ChargeAction::Disable => {
            if raw_atmega.t2f == Some(true) {
                cmds.push(Command::ForceType2(false));
            }
            if raw_atmega.dom_2pf == Some(true) {
                cmds.push(Command::ForceDomestic(false));
            }
        }
        ChargeAction::Standalone => {
            let had_local_override = point
                .telemetry
                .lock()
                .map(|t| t.local_override)
                .unwrap_or(false);
            point.clear_local_override();

            // Clear external Modbus meter/DLM BEFORE FM:1 so FM:1 re-arms Linky TIC MUX
            let had_modbus_ema = raw_atmega.modbus_ema.as_deref() == Some("1");
            if had_modbus_ema {
                cmds.push(Command::SetModbusEnergyMeterEnabled(false));
            } else if raw_atmega.modbus_dlma.as_deref() == Some("1") {
                cmds.push(Command::SetModbusDlmEnabled(false));
            }

            // Only issue FM:1 if trapped in Planning/Modbus/OCPP (or to re-arm TIC MUX after ModbusEMA:0)
            let prev_cc = raw_atmega.cc;
            let prev_cc_f = raw_atmega.custom.as_ref().and_then(|c| c.cc_f);
            let exited_special_fm =
                matches!(raw_atmega.fm.as_deref(), Some("4") | Some("5") | Some("6"));
            if exited_special_fm {
                cmds.push(Command::SetFunctioningMode(FunctioningMode::DirectCharge));
            } else if had_modbus_ema {
                match raw_atmega.fm.as_deref() {
                    Some("2") => {
                        cmds.push(Command::SetFunctioningMode(FunctioningMode::RemoteControl))
                    }
                    Some("1") => {
                        cmds.push(Command::SetFunctioningMode(FunctioningMode::DirectCharge))
                    }
                    _ => {}
                }
            }

            if raw_atmega.fm2 != Some(false) {
                cmds.push(Command::SetExternalSignal(false));
            }
            if raw_atmega.d != Some(false) || had_local_override {
                cmds.push(Command::SetDerogation(false));
            }
            if raw_atmega.t2f == Some(true) {
                cmds.push(Command::ForceType2(false));
            }
            if raw_atmega.dom_2pf == Some(true) {
                cmds.push(Command::ForceDomestic(false));
            }
            if raw_atmega.t2c == Some(false) {
                cmds.push(Command::AuthorizeType2(true));
            }
            if raw_atmega.dom_2pc == Some(false) {
                cmds.push(Command::AuthorizeDomestic(true));
            }
            if !point.is_tic_active() && raw_atmega.cau == Some(false) {
                cmds.push(Command::SetChargeAuthorization(true));
            }
            if raw_atmega.sb == Some(false)
                || matches!(raw_atmega.state.as_deref(), Some("M") | Some("P"))
            {
                cmds.push(Command::SetStartButton(true));
            }
            if raw_atmega.state.as_deref() == Some("Y") {
                cmds.push(Command::SetSleep(false));
            }
            if raw_atmega.pa == Some(true) {
                cmds.push(Command::SetPlanningAuthorization(false));
            }
            if raw_atmega.pafc == Some(true) {
                cmds.push(Command::SetPlanningAutoForceCharge(false));
            }
            if raw_atmega.dec.is_some_and(|d| d > 0) {
                cmds.push(Command::SetDeferredStartDelay(0));
            }
            if raw_atmega.rfide == Some(true)
                || matches!(raw_atmega.state.as_deref(), Some("K") | Some("O"))
            {
                cmds.push(Command::SetRfidEnabled(false));
            }

            // Preserve CC setpoint if FM:1/FM:2 had to be issued (since FM:1/2 resets CC to CCS internally)
            if exited_special_fm
                || (had_modbus_ema && matches!(raw_atmega.fm.as_deref(), Some("1") | Some("2")))
            {
                if let Some(cmd) = build_restore_cc_command_values(
                    prev_cc,
                    prev_cc_f,
                    point.custom_firmware_enabled(),
                ) {
                    cmds.push(cmd);
                }
            }
        }
        _ => {}
    }

    logger::log(log_source, &format!("Point {}: {}", point.side(), desc));
    for cmd in cmds {
        if point.serial_tx.send(cmd).await.is_err() {
            return ChargeActionOutcome::SerialError;
        }
    }
    ChargeActionOutcome::Executed
}

pub(super) fn build_restore_cc_command(
    raw: &greenup_driver::raw_state::AtmegaRawState,
    custom_fw_enabled: bool,
) -> Option<Command> {
    build_restore_cc_command_values(
        raw.cc,
        raw.custom.as_ref().and_then(|c| c.cc_f),
        custom_fw_enabled,
    )
}

fn build_restore_cc_command_values(
    cc: Option<u32>,
    cc_f: Option<f32>,
    custom_fw_enabled: bool,
) -> Option<Command> {
    if custom_fw_enabled {
        if let Some(amps_f) = cc_f {
            if amps_f > 0.0 && amps_f < 32.0 {
                if let Ok(cmd) =
                    greenup_protocol::custom::CustomCommand::set_float_current_limit(amps_f)
                {
                    return Some(Command::Custom(cmd));
                }
            }
        }
    }
    if let Some(cc_val) = cc {
        if cc_val > 0 && cc_val < 32 {
            return Some(Command::SetDirectCurrentLimit(cc_val as u8));
        }
    }
    None
}
