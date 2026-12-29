use greenup_driver::{logger, TicStartError};
use greenup_protocol::Command;

use super::state::{AppState, SharedState};

/// High-level check verifying whether the charging station is eligible for TIC detection:
/// 1. The hardware reference in `HardwareCapabilities` must physically support TIC (`c.is_known && c.has_tic`).
/// 2. The Legrand operating state must be `State:A` (Available / Free).
pub fn check_tic_eligibility(state: &AppState) -> Result<(), TicStartError> {
    state.sync_from_driver();
    let has_tic = match state.info.lock() {
        Ok(info) => info
            .capabilities
            .as_ref()
            .map(|c| c.is_known && c.has_tic)
            .unwrap_or(false),
        Err(_) => false,
    };

    if !has_tic {
        return Err(TicStartError::NotSupported);
    }

    let current_state = match state.telemetry.lock() {
        Ok(tel) => tel.greenup_state.clone(),
        Err(_) => String::from("Unknown"),
    };

    if current_state != "A" {
        return Err(TicStartError::NotInStateA(current_state));
    }

    Ok(())
}

/// High-level orchestrator starting TIC detection (`TICTM:1`) on the low-level driver
/// ONLY if the station's [`HardwareCapabilities`] supports TIC and the station is in `State:A`.
pub async fn start_tic_detection(state: &SharedState) -> Result<(), TicStartError> {
    match check_tic_eligibility(state) {
        Ok(()) => {}
        Err(TicStartError::NotSupported) => {
            logger::log(
                "SERIAL",
                "TIC detection rejected: charging station hardware does not support TIC",
            );
            return Err(TicStartError::NotSupported);
        }
        Err(TicStartError::NotInStateA(ref current_state)) => {
            logger::log(
                "SERIAL",
                &format!(
                    "TIC detection ignored: charging station not free (State: {})",
                    current_state
                ),
            );
            return Err(TicStartError::NotInStateA(current_state.clone()));
        }
        Err(e) => return Err(e),
    }

    if let Ok(mut tel) = state.telemetry.lock() {
        tel.tic_mode = "detecting".to_string();
    }
    state.driver.update_raw(|raw| {
        if raw.state.is_none() {
            raw.state = Some("A".to_string());
        }
    });

    greenup_driver::start_tic_detection(&state.driver).await
}

/// Factorized post-initialization checks shared by:
/// 1. Driver startup and USB reconnection (`apply_driver_snapshot` when `init_completed` becomes `true`),
/// 2. Manual re-initialization (`POST /api/init` -> [`trigger_init_sequence`]).
///
/// Steps performed (skipped in sniffer mode):
/// - Safely queries `CAU?` when no active session is in progress and no TIC is detected.
/// - Refreshes Linky TIC state:
///   - Custom firmware active: sends `About?`, `TICMode?`, and `TICInfo?` (never `TICTM:1`).
///   - Stock firmware: starts `TICTM:1` detection if hardware supports TIC and station is in `State:A`.
pub fn run_post_init_checks(state: &AppState, force_cau_query: bool) {
    if state.sniffer_mode() {
        return;
    }

    let raw = state.driver.get_raw_state();
    let is_active_session_state = matches!(
        raw.state.as_deref(),
        Some("C") | Some("D") | Some("E") | Some("F") | Some("G") | Some("H") | Some("I")
    );
    let tic_detected = state.is_tic_active()
        || raw
            .tic_test_b
            .as_deref()
            .is_some_and(|b| !b.is_empty() && b != "0");

    if !is_active_session_state && !tic_detected && (force_cau_query || raw.cau.is_none()) {
        logger::debug(
            "SERIAL",
            "Querying CAU? after init sequence (no active charge in progress)",
        );
        let _ = state.serial_tx.try_send(Command::GetChargeAuthorization);
    }

    if state.is_custom_firmware_active() {
        let msg = if state.has_custom_eeprom_counters() {
            "Custom firmware active: querying About?, TICMode?, TICInfo?, SessionCount?, TotalEnergy? after init (skipping TICTM:1)"
        } else {
            "Custom firmware active: querying About?, TICMode?, TICInfo? after init (skipping TICTM:1)"
        };
        logger::debug("SERIAL", msg);
        crate::custom_ext::queue_custom_init_queries(state);
        return;
    }

    match check_tic_eligibility(state) {
        Ok(()) => {
            logger::debug(
                "SERIAL",
                "Starting automatic TIC detection after init sequence (Hardware compatible & State:A)",
            );
            if let Ok(mut tel) = state.telemetry.lock() {
                tel.tic_mode = "detecting".to_string();
            }
            state.driver.update_raw(|raw| {
                if raw.state.is_none() {
                    raw.state = Some("A".to_string());
                }
                raw.tic_tm = Some(true);
            });
            if let Ok(mut tic) = state.driver.tic_detection.lock() {
                tic.is_active = true;
                tic.zero_count = 0;
            }
            let _ = state.driver.try_send_command(Command::SetTicTestMode(true));
        }
        Err(TicStartError::NotSupported) => {
            logger::log(
                "SERIAL",
                "Skipping automatic TIC detection: hardware model does not support TIC",
            );
        }
        Err(TicStartError::NotInStateA(ref current_state)) => {
            logger::log(
                "SERIAL",
                &format!(
                    "Skipping automatic TIC detection: charging station not free (State: {})",
                    current_state
                ),
            );
        }
        Err(_) => {}
    }
}

/// High-level initialization sequence: runs the low-level driver handshake + startup queries,
/// then delegates to [`run_post_init_checks`] for safe `CAU?` and stock (`TICTM:1`) vs
/// custom (`About?`, `TICMode?`, `TICInfo?`) TIC refresh.
pub async fn trigger_init_sequence(state: &SharedState) {
    greenup_driver::trigger_init_sequence(&state.driver).await;
    state.sync_from_driver();
    run_post_init_checks(state, true);
}
