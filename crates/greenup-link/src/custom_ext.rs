//! Isolated high-level custom firmware extensions (`V00.X.X`).
//!
//! All custom-firmware detection, `TICInfo?` polling, `TICMode` control,
//! 6A PWM floor, and 0.1A float current modulation live here so that stock
//! Legrand behavior remains untouched when `custom_firmware = false` or on
//! official firmware boards.

use std::sync::Arc;
use std::time::Duration;

use greenup_driver::{logger, AtmegaRawState};
use greenup_protocol::custom::{
    CustomCommand, CustomFirmwareSpec, TicFrameMode, TicInfoData, TicOperatingMode, TicValue,
};
use greenup_protocol::{Command, MAX_CURRENT_AMPS};

use crate::station::{AppState, StationManager};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CustomActionError {
    NotActive,
    SnifferMode,
    SerialDisconnected,
    SerialSendFailed,
}

/// Evaluates a reported `SoftwareVersion:` against `custom_firmware_enabled`
/// and arms/disarms the low-level driver capability mask accordingly.
pub fn handle_software_version(state: &AppState, version: &str) -> bool {
    if !state.custom_firmware_enabled() {
        state.driver.set_allowed_custom_caps(0);
        if let Ok(mut info) = state.info.lock() {
            info.custom_firmware_active = None;
            info.custom_firmware_about = None;
            info.custom_spec = None;
        }
        return false;
    }

    if let Some(spec) = CustomFirmwareSpec::from_version(version) {
        let was_active = state.is_custom_firmware_active();
        let has_eeprom = spec.has_eeprom_counters;
        state
            .driver
            .set_allowed_custom_caps(spec.capabilities_mask());
        if let Ok(mut info) = state.info.lock() {
            info.custom_firmware_active = Some(true);
            info.custom_spec = Some(spec);
        }
        if !was_active {
            let extra = if has_eeprom {
                " + EEPROM lifetime counters & 30s TIC expiry"
            } else {
                ""
            };
            logger::info(
                "SYS",
                &format!(
                    "Side {}: Custom firmware detected ({}): enabling extended TIC and 6A/0.1A features{}",
                    state.side(),
                    version,
                    extra
                ),
            );
        }
        true
    } else {
        state.driver.set_allowed_custom_caps(0);
        if let Ok(mut info) = state.info.lock() {
            info.custom_firmware_active = None;
            info.custom_firmware_about = None;
            info.custom_spec = None;
        }
        false
    }
}

/// Queues the custom-firmware post-init queries (`About?`, `TICMode?`, `TICInfo?`,
/// plus `SessionCount?` and `TotalEnergy?` on `V00.11.92+`), invalidates the
/// `TICInfo?` freshness cache, and marks `tic_mode = "detecting"` if no `TICInfo`
/// has been received yet so startup waits for the first TIC snapshot.
pub fn queue_custom_init_queries(state: &AppState) -> bool {
    if !state.is_custom_firmware_active() || state.sniffer_mode() {
        return false;
    }
    if let Ok(mut tel) = state.telemetry.lock() {
        tel.last_tic_info_at = None;
        if tel.custom_tic_info.is_none() {
            tel.tic_mode = "detecting".to_string();
        }
    }
    let _ = state
        .serial_tx
        .try_send(Command::Custom(CustomCommand::GetAbout));
    let _ = state
        .serial_tx
        .try_send(Command::Custom(CustomCommand::GetTicMode));
    let _ = state
        .serial_tx
        .try_send(Command::Custom(CustomCommand::GetTicInfo));
    if state.has_custom_eeprom_counters() {
        let _ = state
            .serial_tx
            .try_send(Command::Custom(CustomCommand::GetSessionCount));
        let _ = state
            .serial_tx
            .try_send(Command::Custom(CustomCommand::GetTotalEnergy));
    }
    true
}

/// Refreshes `SessionCount?` when a new charging session starts on `V00.11.92+`.
/// No-op on stock firmware, `V00.11.90` / `V00.11.91`, or in Sniffer mode.
pub fn on_session_started(state: &AppState) {
    if !state.has_custom_eeprom_counters() || state.sniffer_mode() {
        return;
    }
    let _ = state
        .serial_tx
        .try_send(Command::Custom(CustomCommand::GetSessionCount));
}

/// Extracts valid `URMS1`, `URMS2`, `URMS3` phase voltages (100..=300 V) from a `TICInfo` frame.
pub fn extract_urms_voltages(tic_info: &TicInfoData) -> [Option<f32>; 3] {
    let parse_key = |key: &str| -> Option<f32> {
        let v = match tic_info.fields.get(key)? {
            TicValue::Int(i) => *i as f32,
            TicValue::Float(f) => *f as f32,
            TicValue::Text(_) => return None,
        };
        if v.is_finite()
            && (crate::telemetry::MIN_VALID_VOLTAGE_V..=crate::telemetry::MAX_VALID_VOLTAGE_V)
                .contains(&v)
        {
            Some(v)
        } else {
            None
        }
    };
    [parse_key("URMS1"), parse_key("URMS2"), parse_key("URMS3")]
}

/// Remaps raw Linky TIC voltages `[URMS1, URMS2, URMS3]` onto station phases `[L1, L2, L3]`
/// according to `order` (1-based values in `1..=3`, default `[1, 2, 3]`).
pub fn map_tic_voltages_with_order(raw_urms: [Option<f32>; 3], order: [u8; 3]) -> [Option<f32>; 3] {
    [
        raw_urms[(order[0].clamp(1, 3) - 1) as usize],
        raw_urms[(order[1].clamp(1, 3) - 1) as usize],
        raw_urms[(order[2].clamp(1, 3) - 1) as usize],
    ]
}

/// Synchronizes `CustomRawState` fields into `BoardInfo` and `Telemetry`
/// only when custom firmware support is active.
pub fn sync_custom_raw_state(state: &AppState, raw: &AtmegaRawState) {
    if !state.is_custom_firmware_active() {
        return;
    }
    let Some(ref custom) = raw.custom else {
        return;
    };

    if let Some(ref about) = custom.about {
        if let Ok(mut info) = state.info.lock() {
            info.custom_firmware_about = Some(about.clone());
        }
    }

    let tic_voltage_ttl_secs = state.tic_pull_interval_secs().saturating_mul(3).max(60);
    let tic_phase_order = state.tic_phase_order();
    let has_eeprom_counters = state.has_custom_eeprom_counters();
    let mut startup_sync_wh: Option<f64> = None;

    if let Ok(mut tel) = state.telemetry.lock() {
        tel.tic_phase_order = tic_phase_order;
        if let Some(mode) = custom.tic_mode {
            tel.custom_tic_mode = Some(mode);
        }
        if let Some(ref tic_info) = custom.tic_info {
            let is_new_tic_info = custom.tic_info_updates_count != tel.last_tic_info_seq;
            if is_new_tic_info {
                tel.last_tic_info_seq = custom.tic_info_updates_count;
                tel.last_tic_info_at = Some(std::time::Instant::now());
            }
            match tic_info.mode {
                TicFrameMode::Standard => {
                    tel.tic_mode = "9600".to_string();
                    tel.tic_active = true;
                    if is_new_tic_info {
                        let raw_urms = extract_urms_voltages(tic_info);
                        let mapped_urms = map_tic_voltages_with_order(raw_urms, tic_phase_order);
                        tel.set_tic_voltages(mapped_urms, tic_voltage_ttl_secs);
                    }
                }
                TicFrameMode::Historic => {
                    tel.tic_mode = "1200".to_string();
                    tel.tic_active = true;
                    if is_new_tic_info {
                        tel.clear_tic_voltages();
                    }
                }
                TicFrameMode::None => {
                    tel.tic_mode = "0".to_string();
                    tel.tic_active = false;
                    if is_new_tic_info {
                        tel.clear_tic_voltages();
                    }
                }
                TicFrameMode::Other(_) => {
                    tel.tic_mode = "0".to_string();
                    tel.tic_active = false;
                    if is_new_tic_info {
                        tel.clear_tic_voltages();
                    }
                }
            }
            tel.custom_tic_info = Some(tic_info.clone());
        }
        if let Some(cc_f) = custom.cc_f {
            tel.custom_cc_f = Some(cc_f);
            if let Some(desired_f) = tel.desired_limit_amps_f {
                if (desired_f - cc_f).abs() < 0.05 {
                    tel.desired_limit_amps_f = None;
                }
            }
        }
        if has_eeprom_counters {
            if let Some(cnt) = custom.session_count {
                tel.custom_session_count = Some(cnt);
            }
            if let Some(board_wh) = custom.total_energy_wh {
                tel.custom_total_energy_wh = Some(board_wh);
                if !tel.eeprom_energy_synced_at_startup {
                    tel.eeprom_energy_synced_at_startup = true;
                    // Include any session energy already integrated since startup (e.g. reboot mid-charge on OverlayFS),
                    // since the ATmega only updates TotalEnergy at session close.
                    let target_wh = (board_wh as f64) + (tel.energy as f64);
                    if state.auto_sync_eeprom_energy() && target_wh > tel.lifetime_energy_wh {
                        startup_sync_wh = Some(target_wh);
                    }
                }
            }
        }
    }

    if let Some(board_wh) = startup_sync_wh {
        if let Ok(update) = state.set_lifetime_energy_wh(board_wh, false) {
            logger::info(
                "SYS",
                &format!(
                    "Side {}: Synchronized startup lifetime energy from ATmega EEPROM: {:.3} kWh -> {:.3} kWh (persisted={})",
                    state.side(),
                    update.previous_wh / 1000.0,
                    update.new_wh / 1000.0,
                    update.persisted
                ),
            );
        }
    }
}

/// Computes the minimum allowed charging current in Amperes for this point.
/// Returns `6` (single and three-phase) when 16-bit 6A PWM is available on custom firmware;
/// otherwise `13` (three-phase) or `7` (single-phase) on stock firmware.
pub fn min_allowed_amps(state: &AppState) -> u8 {
    if let Ok(info) = state.info.lock() {
        if info
            .custom_spec
            .as_ref()
            .is_some_and(|s| s.has_16bit_pwm_6a)
        {
            return 6;
        }
        if let Some(ref caps) = info.capabilities {
            return caps.min_current_amps;
        }
    }
    7
}

pub fn max_hardware_amps(state: &AppState) -> u8 {
    state
        .info
        .lock()
        .ok()
        .and_then(|i| i.capabilities.as_ref().map(|c| c.max_current_amps))
        .unwrap_or(MAX_CURRENT_AMPS)
}

pub fn supports_float_current(state: &AppState) -> bool {
    state
        .info
        .lock()
        .ok()
        .and_then(|i| i.custom_spec.as_ref().map(|s| s.has_float_current))
        .unwrap_or(false)
}

/// Sends a current limit command to the ATmega, using 0.1A float resolution (`CC:XX.X`)
/// when custom firmware is active, or rounded integer `CC:XX` in stock mode.
pub async fn send_current_limit(state: &AppState, amps: f64) -> Result<(u8, Option<f32>), String> {
    let min_amps = min_allowed_amps(state);
    let max_amps = max_hardware_amps(state);

    if !amps.is_finite() {
        return Err(format!(
            "Current must be between {} and {} Amps",
            min_amps, max_amps
        ));
    }

    if supports_float_current(state) {
        let tenths = (amps * 10.0).round();
        let rounded_f = (tenths / 10.0) as f32;
        if rounded_f < min_amps as f32 || rounded_f > max_amps as f32 {
            return Err(format!(
                "Current must be between {} and {} Amps",
                min_amps, max_amps
            ));
        }
        let cmd = CustomCommand::set_float_current_limit(rounded_f).map_err(|e| e.to_string())?;
        let frame = cmd.as_frame();
        logger::debug(
            "SERIAL",
            &format!(
                "Side {}: Float current limit modification -> {:.1}A (sending {})",
                state.side(),
                rounded_f,
                frame
            ),
        );
        state
            .serial_tx
            .send(Command::Custom(cmd))
            .await
            .map_err(|_| "Serial communication error".to_string())?;
        let rounded_u8 = rounded_f.round() as u8;
        state.set_desired_limit_amps(rounded_u8 as u32);
        if let Ok(mut tel) = state.telemetry.lock() {
            tel.desired_limit_amps_f = Some(rounded_f);
        }
        Ok((rounded_u8, Some(rounded_f)))
    } else {
        let rounded = amps.round();
        if rounded < min_amps as f64 || rounded > max_amps as f64 {
            return Err(format!(
                "Current must be between {} and {} Amps",
                min_amps, max_amps
            ));
        }
        let validated = rounded as u8;
        if (amps - validated as f64).abs() > 0.01 {
            logger::debug(
                "API",
                &format!(
                    "Current limit setpoint {:.2}A rounded to {}A",
                    amps, validated
                ),
            );
        }
        state
            .serial_tx
            .send(Command::SetDirectCurrentLimit(validated))
            .await
            .map_err(|_| "Serial communication error".to_string())?;
        state.set_desired_limit_amps(validated as u32);
        Ok((validated, None))
    }
}

/// Default freshness window and polling interval for `TICInfo?` pull requests (10 seconds).
pub const TIC_INFO_CACHE_TTL_SECS: u64 = crate::config::DEFAULT_TIC_PULL_INTERVAL_SECS;

/// Sends `TICMode:<0..4>` to the ATmega (only when custom firmware is active)
/// and invalidates the `TICInfo?` freshness cache.
pub async fn set_tic_mode(
    state: &AppState,
    mode: TicOperatingMode,
) -> Result<(), CustomActionError> {
    if !state.is_custom_firmware_active() {
        return Err(CustomActionError::NotActive);
    }
    if state.sniffer_mode() {
        return Err(CustomActionError::SnifferMode);
    }
    if !state.is_serial_connected() {
        return Err(CustomActionError::SerialDisconnected);
    }
    if let Ok(mut tel) = state.telemetry.lock() {
        tel.last_tic_info_at = None;
    }
    state
        .serial_tx
        .send(Command::Custom(CustomCommand::SetTicMode(mode)))
        .await
        .map_err(|_| CustomActionError::SerialSendFailed)
}

/// Sends `TICInfo?` to the ATmega (only when custom firmware is active)
/// if cached TIC data is missing or older than `state.tic_pull_interval_secs()`.
/// Returns `Ok(true)` if `TICInfo?` was sent, `Ok(false)` if served from fresh cache.
pub async fn pull_tic_info(state: &AppState) -> Result<bool, CustomActionError> {
    if !state.is_custom_firmware_active() {
        return Err(CustomActionError::NotActive);
    }
    if state.sniffer_mode() {
        return Err(CustomActionError::SnifferMode);
    }
    if !state.is_serial_connected() {
        return Err(CustomActionError::SerialDisconnected);
    }
    let ttl_secs = state.tic_pull_interval_secs();
    let is_fresh = state
        .telemetry
        .lock()
        .ok()
        .and_then(|tel| tel.last_tic_info_at)
        .is_some_and(|t| t.elapsed() < Duration::from_secs(ttl_secs));
    if is_fresh {
        return Ok(false);
    }
    state
        .serial_tx
        .send(Command::Custom(CustomCommand::GetTicInfo))
        .await
        .map_err(|_| CustomActionError::SerialSendFailed)?;
    Ok(true)
}

/// Spawns a periodic poller for `TICInfo?` on points running a custom firmware,
/// using the interval configured by `[station] tic_pull_interval_secs`.
pub fn spawn_tic_info_poller(station: Arc<StationManager>) {
    let interval_secs = station.tic_pull_interval_secs().max(1);
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(interval_secs));
        loop {
            interval.tick().await;
            let p2 = station.point2.read().ok().and_then(|g| g.clone());
            for pt in std::iter::once(&station.point1).chain(p2.as_ref()) {
                if pt.is_custom_firmware_active() && !pt.sniffer_mode() && pt.is_serial_connected()
                {
                    let _ = pt
                        .serial_tx
                        .try_send(Command::Custom(CustomCommand::GetTicInfo));
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use greenup_driver::SerialStatus;
    use greenup_protocol::parse_line;

    #[tokio::test]
    async fn test_custom_firmware_disabled_by_default_inhibits_v00_board() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(16);
        let state = Arc::new(AppState::new(tx));
        assert!(!state.custom_firmware_enabled());

        state.driver.update_raw(|raw| {
            raw.apply_event(&parse_line("SoftwareVersion:V00.11.90"));
        });
        state.sync_from_driver();

        assert!(!state.is_custom_firmware_active());
        assert!(!state.driver.allows_custom_firmware());
        assert!(
            rx.try_recv().is_err(),
            "No custom query may be sent when disabled"
        );
        assert_eq!(min_allowed_amps(&state), 7);
        assert_eq!(
            set_tic_mode(&state, TicOperatingMode::Normal).await,
            Err(CustomActionError::NotActive)
        );
        assert_eq!(
            pull_tic_info(&state).await,
            Err(CustomActionError::NotActive)
        );
    }

    #[tokio::test]
    async fn test_custom_firmware_enabled_ignores_stock_v01_board() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(16);
        let state = Arc::new(AppState::new(tx));
        state.set_custom_firmware_enabled(true);

        state.driver.update_raw(|raw| {
            raw.apply_event(&parse_line("Reference:059007")); // 3-phase
            raw.apply_event(&parse_line("SoftwareVersion:V01.19.02"));
        });
        state.sync_from_driver();

        assert!(!state.is_custom_firmware_active());
        assert!(!state.driver.allows_custom_firmware());
        assert!(rx.try_recv().is_err());
        assert_eq!(min_allowed_amps(&state), 13);

        state
            .driver
            .update_usb(|u| u.status = SerialStatus::UsbConnected);
        let (amps_u8, amps_f) = send_current_limit(&state, 15.6).await.unwrap();
        assert_eq!(amps_u8, 16);
        assert_eq!(amps_f, None);
        assert_eq!(rx.try_recv().unwrap(), Command::SetDirectCurrentLimit(16));
    }

    #[tokio::test]
    async fn test_custom_firmware_enabled_activates_v00_features_and_float_cc() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(16);
        let state = Arc::new(AppState::new(tx));
        state.set_custom_firmware_enabled(true);

        state.driver.update_usb(|u| {
            u.status = SerialStatus::UsbConnected;
            u.init_completed = true;
        });
        state.driver.update_raw(|raw| {
            raw.apply_event(&parse_line("Reference:059007")); // 3-phase
            raw.apply_event(&parse_line("SoftwareVersion:V00.11.90"));
            raw.apply_event(&parse_line("About:Custom FW patch V00.11.90"));
            raw.apply_event(&parse_line("TICMode:4"));
            raw.apply_event(&parse_line(
                "TICInfo:STANDARD;URMS1:227;SINSTS:520;LTARF:HEURE PLEINE",
            ));
        });
        state.sync_from_driver();

        assert!(state.is_custom_firmware_active());
        assert!(state.driver.allows_custom_firmware());
        assert_eq!(min_allowed_amps(&state), 6);

        // Initial post-init queries queued (including TICInfo? regardless of auto_pull_tic)
        let mut init_cmds = Vec::new();
        while let Ok(cmd) = rx.try_recv() {
            init_cmds.push(cmd);
        }
        assert!(init_cmds.contains(&Command::Custom(CustomCommand::GetAbout)));
        assert!(init_cmds.contains(&Command::Custom(CustomCommand::GetTicMode)));
        assert!(init_cmds.contains(&Command::Custom(CustomCommand::GetTicInfo)));
        assert!(!init_cmds.contains(&Command::SetTicTestMode(true)));

        // Float CC modulation (0.1A)
        let (amps_u8, amps_f) = send_current_limit(&state, 8.7).await.unwrap();
        assert_eq!(amps_u8, 9);
        assert_eq!(amps_f, Some(8.7));
        assert_eq!(
            rx.try_recv().unwrap(),
            Command::Custom(CustomCommand::set_float_current_limit(8.7).unwrap())
        );

        // ConnectorData reflects custom fields
        let snap = StationManager::new(state.clone(), None).snapshot();
        assert_eq!(snap.station.custom_firmware_active, Some(true));
        assert_eq!(
            snap.station.custom_firmware_about.as_deref(),
            Some("Custom FW patch V00.11.90")
        );
        assert_eq!(snap.connectors[0].control.min_allowed_amps, 6);
        assert_eq!(snap.connectors[0].control.setpoint_amps_f, Some(8.7));
        assert_eq!(
            snap.connectors[0].grid.operating_mode,
            Some(TicOperatingMode::TelemetryOnly)
        );
        assert!(snap.connectors[0].grid.telemetry.is_some());
        assert!(snap.connectors[0].grid.tic_connected);
        assert_eq!(snap.connectors[0].grid.tic_mode, "standard");
        assert_eq!(snap.connectors[0].grid.tic_baud_rate, Some(9600));
    }

    #[tokio::test]
    async fn test_custom_firmware_skips_tictm_at_startup() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(16);
        let state = Arc::new(AppState::new(tx));
        state.set_custom_firmware_enabled(true);

        state.driver.update_usb(|u| {
            u.status = SerialStatus::UsbConnected;
            u.init_completed = true;
        });
        state.driver.update_raw(|raw| {
            raw.apply_event(&parse_line("Reference:059007"));
            raw.apply_event(&parse_line("SoftwareVersion:V00.11.90"));
            raw.apply_event(&parse_line("State:A"));
        });
        state.sync_from_driver();

        let mut sent = Vec::new();
        while let Ok(cmd) = rx.try_recv() {
            sent.push(cmd);
        }
        assert!(
            !sent.contains(&Command::SetTicTestMode(true)),
            "TICTM:1 must not be sent in custom mode"
        );
        assert!(sent.contains(&Command::Custom(CustomCommand::GetAbout)));
        assert!(sent.contains(&Command::Custom(CustomCommand::GetTicMode)));
        assert!(
            sent.contains(&Command::Custom(CustomCommand::GetTicInfo)),
            "TICInfo? must be sent at startup in custom mode"
        );
    }

    #[tokio::test]
    async fn test_trigger_init_sequence_custom_firmware_sends_tic_info_not_tictm() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(64);
        let state = Arc::new(AppState::new(tx));
        state.set_custom_firmware_enabled(true);

        state.driver.update_usb(|u| {
            u.status = SerialStatus::UsbConnected;
            u.init_completed = true;
        });
        state.driver.update_raw(|raw| {
            raw.apply_event(&parse_line("Reference:058001")); // TIC-capable board
            raw.apply_event(&parse_line("SoftwareVersion:V00.11.90"));
            raw.apply_event(&parse_line("State:A"));
            raw.apply_event(&parse_line("TICInfo:STANDARD;URMS1:230"));
        });
        state.sync_from_driver();
        while rx.try_recv().is_ok() {}

        // Trigger manual re-init (`POST /api/init`)
        crate::station::trigger_init_sequence(&state).await;

        let mut sent = Vec::new();
        while let Ok(cmd) = rx.try_recv() {
            sent.push(cmd);
        }
        assert_eq!(sent.first(), Some(&Command::RaspberryPiModeOk));
        assert!(
            !sent.contains(&Command::SetTicTestMode(true)),
            "POST /api/init must never send TICTM:1 when custom firmware is active"
        );
        assert!(sent.contains(&Command::Custom(CustomCommand::GetAbout)));
        assert!(sent.contains(&Command::Custom(CustomCommand::GetTicMode)));
        assert!(sent.contains(&Command::Custom(CustomCommand::GetTicInfo)));
    }

    #[tokio::test]
    async fn test_reconnect_custom_firmware_re_queries_tic_info() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(32);
        let state = Arc::new(AppState::new(tx));
        state.set_custom_firmware_enabled(true);

        // Initial startup
        state.driver.update_usb(|u| {
            u.status = SerialStatus::UsbConnected;
            u.init_completed = true;
        });
        state.driver.update_raw(|raw| {
            raw.apply_event(&parse_line("Reference:058001"));
            raw.apply_event(&parse_line("SoftwareVersion:V00.11.90"));
            raw.apply_event(&parse_line("State:A"));
        });
        state.sync_from_driver();
        while rx.try_recv().is_ok() {}

        // Simulate USB disconnect -> init_completed = false
        state.driver.update_usb(|u| {
            u.status = SerialStatus::UsbDisconnected;
            u.init_completed = false;
        });
        state.sync_from_driver();

        // Simulate USB reconnect -> init_completed = true again
        state.driver.update_usb(|u| {
            u.status = SerialStatus::UsbConnected;
            u.init_completed = true;
        });
        state.sync_from_driver();

        let mut sent = Vec::new();
        while let Ok(cmd) = rx.try_recv() {
            sent.push(cmd);
        }
        assert!(!sent.contains(&Command::SetTicTestMode(true)));
        assert!(sent.contains(&Command::Custom(CustomCommand::GetAbout)));
        assert!(sent.contains(&Command::Custom(CustomCommand::GetTicMode)));
        assert!(sent.contains(&Command::Custom(CustomCommand::GetTicInfo)));
    }

    #[tokio::test]
    async fn test_pull_tic_info_configurable_cache_and_mode_invalidation() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(16);
        let state = Arc::new(AppState::new(tx));
        state.set_custom_firmware_enabled(true);
        state
            .driver
            .update_usb(|u| u.status = SerialStatus::UsbConnected);
        state.driver.update_raw(|raw| {
            raw.apply_event(&parse_line("SoftwareVersion:V00.11.90"));
            raw.apply_event(&parse_line("TICInfo:STANDARD;URMS1:230"));
        });
        state.sync_from_driver();
        while rx.try_recv().is_ok() {}

        // Default interval (10s): freshly received -> pull_tic_info returns Ok(false) and sends nothing
        assert_eq!(state.tic_pull_interval_secs(), 10);
        assert_eq!(pull_tic_info(&state).await, Ok(false));
        assert!(rx.try_recv().is_err());

        // Custom interval (2s): age = 1s is fresh -> Ok(false); age = 3s is stale -> Ok(true)
        state.set_tic_pull_interval_secs(2);
        assert_eq!(state.tic_pull_interval_secs(), 2);
        if let Ok(mut tel) = state.telemetry.lock() {
            tel.last_tic_info_at = Some(std::time::Instant::now() - Duration::from_secs(1));
        }
        assert_eq!(pull_tic_info(&state).await, Ok(false));
        assert!(rx.try_recv().is_err());

        if let Ok(mut tel) = state.telemetry.lock() {
            tel.last_tic_info_at = Some(std::time::Instant::now() - Duration::from_secs(3));
        }
        assert_eq!(pull_tic_info(&state).await, Ok(true));
        assert_eq!(
            rx.try_recv().unwrap(),
            Command::Custom(CustomCommand::GetTicInfo)
        );

        // Changing TICMode invalidates the freshness cache immediately
        if let Ok(mut tel) = state.telemetry.lock() {
            tel.last_tic_info_at = Some(std::time::Instant::now());
        }
        assert_eq!(pull_tic_info(&state).await, Ok(false));
        set_tic_mode(&state, TicOperatingMode::Normal)
            .await
            .unwrap();
        assert_eq!(
            rx.try_recv().unwrap(),
            Command::Custom(CustomCommand::SetTicMode(TicOperatingMode::Normal))
        );
        assert_eq!(pull_tic_info(&state).await, Ok(true));
        assert_eq!(
            rx.try_recv().unwrap(),
            Command::Custom(CustomCommand::GetTicInfo)
        );
    }

    #[tokio::test]
    async fn test_sync_tic_info_populates_and_clears_urms_voltages() {
        let (tx, _rx) = tokio::sync::mpsc::channel(16);
        let state = Arc::new(AppState::new(tx));
        state.set_custom_firmware_enabled(true);
        state.driver.update_usb(|u| {
            u.status = SerialStatus::UsbConnected;
        });
        state.driver.update_raw(|raw| {
            raw.apply_event(&parse_line("Reference:058002")); // 3-phase
            raw.apply_event(&parse_line("SoftwareVersion:V00.11.90"));
            raw.apply_event(&parse_line(
                "TICInfo:STANDARD;URMS1:231;URMS2:229;URMS3:233;PREF:12",
            ));
        });
        state.sync_from_driver();

        {
            let tel = state.telemetry.lock().unwrap();
            assert!(tel.is_three_phase);
            assert_eq!(tel.voltages, [231.0, 229.0, 233.0]);
            assert_eq!(tel.voltage_sources, ["tic", "tic", "tic"]);
            assert_eq!(tel.voltage_source, "tic");
            assert!(tel.voltage_ttl_remaining_s.is_some());
        }

        // Duplicate sync without a new TICInfo frame must NOT refresh TTL
        let old_ts = std::time::Instant::now() - Duration::from_secs(10);
        {
            let mut tel = state.telemetry.lock().unwrap();
            tel.tic_voltages[0].as_mut().unwrap().received_at = old_ts;
        }
        state.driver.update_raw(|raw| {
            raw.apply_event(&parse_line("State:A"));
        });
        state.sync_from_driver();
        {
            let tel = state.telemetry.lock().unwrap();
            assert!(
                tel.tic_voltages[0].as_ref().unwrap().received_at.elapsed()
                    >= Duration::from_secs(10)
            );
        }

        // Switching to Historic or AUCUN clears TIC voltages back to default 230.0V
        state.driver.update_raw(|raw| {
            raw.apply_event(&parse_line("TICInfo:AUCUN"));
        });
        state.sync_from_driver();
        {
            let tel = state.telemetry.lock().unwrap();
            assert_eq!(tel.voltages, [230.0, 230.0, 230.0]);
            assert_eq!(tel.voltage_source, "default");
            assert_eq!(tel.voltage_ttl_remaining_s, None);
        }
    }

    #[tokio::test]
    async fn test_tic_phase_order_remapping_mono_and_tri() {
        // 1. Single-phase station wired on house L2 (tic_phase_order = [2] -> [2, 1, 3])
        let (tx, _rx) = tokio::sync::mpsc::channel(16);
        let mono = Arc::new(AppState::new(tx));
        mono.set_custom_firmware_enabled(true);
        mono.set_tic_phase_order([2, 1, 3]);
        mono.driver
            .update_usb(|u| u.status = SerialStatus::UsbConnected);
        mono.driver.update_raw(|raw| {
            raw.apply_event(&parse_line("Reference:058001")); // 1-phase
            raw.apply_event(&parse_line("SoftwareVersion:V00.11.90"));
            raw.apply_event(&parse_line(
                "TICInfo:STANDARD;URMS1:226;URMS2:238;URMS3:231;PREF:12",
            ));
        });
        mono.sync_from_driver();
        let conn_mono = mono.to_connector_data();
        assert_eq!(conn_mono.meter.voltage_v, 238.0);
        assert_eq!(conn_mono.meter.voltages_v, [238.0, 0.0, 0.0]);
        assert_eq!(conn_mono.meter.voltage_source, "tic");

        // 2. Three-phase station with rotated phases [2, 3, 1]
        let (tx2, _rx2) = tokio::sync::mpsc::channel(16);
        let tri = Arc::new(AppState::new(tx2));
        tri.set_custom_firmware_enabled(true);
        tri.set_tic_phase_order([2, 3, 1]);
        tri.driver
            .update_usb(|u| u.status = SerialStatus::UsbConnected);
        tri.driver.update_raw(|raw| {
            raw.apply_event(&parse_line("Reference:058002")); // 3-phase
            raw.apply_event(&parse_line("SoftwareVersion:V00.11.90"));
            raw.apply_event(&parse_line(
                "TICInfo:STANDARD;URMS1:226;URMS2:238;URMS3:231;PREF:18",
            ));
        });
        tri.sync_from_driver();
        let conn_tri = tri.to_connector_data();
        assert_eq!(conn_tri.meter.voltages_v, [238.0, 231.0, 226.0]);
        assert_eq!(conn_tri.meter.voltage_sources, ["tic", "tic", "tic"]);
    }

    #[tokio::test]
    async fn test_v00_11_91_retrocompat_skips_eeprom_queries() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(16);
        let state = Arc::new(AppState::new(tx));
        state.set_custom_firmware_enabled(true);
        state
            .driver
            .update_usb(|u| u.status = SerialStatus::UsbConnected);
        state.driver.update_raw(|raw| {
            raw.apply_event(&parse_line("SoftwareVersion:V00.11.91"));
        });
        state.sync_from_driver();
        while rx.try_recv().is_ok() {}

        assert!(state.is_custom_firmware_active());
        assert!(!state.has_custom_eeprom_counters());

        assert!(queue_custom_init_queries(&state));
        let mut sent = Vec::new();
        while let Ok(cmd) = rx.try_recv() {
            sent.push(cmd);
        }
        assert!(sent.contains(&Command::Custom(CustomCommand::GetAbout)));
        assert!(sent.contains(&Command::Custom(CustomCommand::GetTicMode)));
        assert!(sent.contains(&Command::Custom(CustomCommand::GetTicInfo)));
        assert!(!sent.contains(&Command::Custom(CustomCommand::GetSessionCount)));
        assert!(!sent.contains(&Command::Custom(CustomCommand::GetTotalEnergy)));

        // Session start must also be a no-op on V00.11.91
        on_session_started(&state);
        assert!(rx.try_recv().is_err());
        assert_eq!(state.to_connector_data().meter.lifetime_sessions, None);
    }

    #[tokio::test]
    async fn test_v00_11_92_startup_only_eeprom_sync_and_session_count() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(16);
        let state = Arc::new(AppState::new(tx));
        state.set_custom_firmware_enabled(true);
        state.set_auto_sync_eeprom_energy(true);
        state
            .driver
            .update_usb(|u| u.status = SerialStatus::UsbConnected);
        state.driver.update_raw(|raw| {
            raw.apply_event(&parse_line("SoftwareVersion:V00.11.92"));
        });
        state.sync_from_driver();
        while rx.try_recv().is_ok() {}

        assert!(state.has_custom_eeprom_counters());
        assert!(queue_custom_init_queries(&state));
        let mut sent = Vec::new();
        while let Ok(cmd) = rx.try_recv() {
            sent.push(cmd);
        }
        assert!(sent.contains(&Command::Custom(CustomCommand::GetSessionCount)));
        assert!(sent.contains(&Command::Custom(CustomCommand::GetTotalEnergy)));

        // First TotalEnergy & SessionCount response at startup raises lifetime_energy_wh monotonically
        state.driver.update_raw(|raw| {
            raw.apply_event(&parse_line("SessionCount:810"));
            raw.apply_event(&parse_line("TotalEnergy:450000"));
        });
        state.sync_from_driver();

        let conn = state.to_connector_data();
        assert_eq!(conn.meter.lifetime_sessions, Some(810));
        assert_eq!(conn.meter.lifetime_energy_wh, 450_000.0);

        // Subsequent higher TotalEnergy later in runtime must NOT overwrite lifetime_energy_wh (startup-only!)
        state.driver.update_raw(|raw| {
            raw.apply_event(&parse_line("TotalEnergy:999000"));
        });
        state.sync_from_driver();
        assert_eq!(
            state.to_connector_data().meter.lifetime_energy_wh,
            450_000.0
        );

        // Transition State:A -> B queues SessionCount? refresh
        state.driver.update_raw(|raw| {
            raw.apply_event(&parse_line("State:A"));
        });
        state.sync_from_driver();
        while rx.try_recv().is_ok() {}

        state.driver.update_raw(|raw| {
            raw.apply_event(&parse_line("State:B"));
        });
        state.sync_from_driver();
        let mut after_plug = Vec::new();
        while let Ok(cmd) = rx.try_recv() {
            after_plug.push(cmd);
        }
        assert!(after_plug.contains(&Command::Custom(CustomCommand::GetSessionCount)));
        assert!(!after_plug.contains(&Command::Custom(CustomCommand::GetTotalEnergy)));
    }

    #[tokio::test]
    async fn test_v00_11_92_auto_sync_eeprom_energy_disabled() {
        let (tx, _rx) = tokio::sync::mpsc::channel(16);
        let state = Arc::new(AppState::new(tx));
        state.set_custom_firmware_enabled(true);
        state.set_auto_sync_eeprom_energy(false);
        state
            .driver
            .update_usb(|u| u.status = SerialStatus::UsbConnected);
        state.driver.update_raw(|raw| {
            raw.apply_event(&parse_line("SoftwareVersion:V00.11.92"));
            raw.apply_event(&parse_line("SessionCount:15"));
            raw.apply_event(&parse_line("TotalEnergy:250000"));
        });
        state.sync_from_driver();

        let conn = state.to_connector_data();
        assert_eq!(conn.meter.lifetime_sessions, Some(15));
        assert_eq!(
            conn.meter.lifetime_energy_wh, 0.0,
            "auto_sync_eeprom_energy=false must leave lifetime_energy_wh untouched"
        );
    }

    #[tokio::test]
    async fn test_v00_11_92_startup_sync_mid_charge_overlayfs_and_schuko_preemption() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(16);
        let state = Arc::new(AppState::new(tx));
        state.set_custom_firmware_enabled(true);
        state.set_auto_sync_eeprom_energy(true);
        state
            .driver
            .update_usb(|u| u.status = SerialStatus::UsbConnected);

        // Simulate reboot mid-charge on OverlayFS: already in State:E with 12.5 Wh integrated since boot
        state.driver.update_raw(|raw| {
            raw.apply_event(&parse_line("SoftwareVersion:V00.11.92"));
            raw.apply_event(&parse_line("State:E"));
        });
        state.sync_from_driver();
        if let Ok(mut tel) = state.telemetry.lock() {
            tel.energy = 12.5;
            tel.lifetime_energy_wh = 12.5;
        }
        state.driver.update_raw(|raw| {
            raw.apply_event(&parse_line("TotalEnergy:450000"));
        });
        state.sync_from_driver();
        assert_eq!(
            state.to_connector_data().meter.lifetime_energy_wh,
            450_012.5,
            "Startup sync during active charge must recover EEPROM odometer + energy integrated since boot"
        );

        // Simulate Schuko domestic session (State:A -> F -> G) then T2S preemption (G -> B)
        state.driver.update_raw(|raw| {
            raw.apply_event(&parse_line("State:A"));
        });
        state.sync_from_driver();
        state.driver.update_raw(|raw| {
            raw.apply_event(&parse_line("State:F"));
        });
        state.sync_from_driver();
        state.driver.update_raw(|raw| {
            raw.apply_event(&parse_line("State:G"));
        });
        state.sync_from_driver();
        while rx.try_recv().is_ok() {}

        // Preemption G -> B must query SessionCount?
        state.driver.update_raw(|raw| {
            raw.apply_event(&parse_line("State:B"));
        });
        state.sync_from_driver();
        let mut sent = Vec::new();
        while let Ok(cmd) = rx.try_recv() {
            sent.push(cmd);
        }
        assert!(
            sent.contains(&Command::Custom(CustomCommand::GetSessionCount)),
            "T2S preemption over active Schuko session (G -> B) must refresh SessionCount?"
        );
    }
}
