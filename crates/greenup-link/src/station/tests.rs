use std::sync::Arc;
use tokio::sync::mpsc;

use super::*;
use greenup_driver::{SerialStatus, TicStartError};
use greenup_protocol::{commands::FunctioningMode, Command};

#[tokio::test]
async fn test_single_and_dual_point_station_manager_and_driver_sync() {
    let (tx1, _rx1) = tokio::sync::mpsc::channel(10);
    let (tx2, _rx2) = tokio::sync::mpsc::channel(10);
    let p1 = Arc::new(AppState::new_with_side(1, tx1));
    let p2 = Arc::new(AppState::new_with_side(2, tx2));

    // Simulate low-level driver updates on Point 1
    p1.driver.update_both(|raw, usb| {
        usb.status = SerialStatus::UsbConnected;
        raw.reference = Some("058001".to_string());
        raw.serial_number = Some("SIM01".to_string());
        raw.hardware_version = Some("A".to_string());
        raw.software_version = Some("1.03.25".to_string());
        raw.state = Some("A".to_string());
        raw.cc = Some(20);
        raw.cc_el = Some(16);
    });

    let manager = StationManager::new(p1.clone(), Some(p2.clone()));
    let snap = manager.snapshot();
    assert!(snap.station.is_dual);
    assert_eq!(snap.station.model, "058001");
    assert_eq!(snap.station.serial_number, "SIM01");
    assert!(snap.station.capabilities.as_ref().unwrap().has_tic);
    assert_eq!(
        snap.connectors[0].status.ocpp,
        OcppChargePointStatus::Available
    );
    assert_eq!(snap.connectors[0].control.applied_limit_amps, 20);
    assert_eq!(snap.connectors[0].control.setpoint_amps, 32);
}

#[tokio::test]
async fn test_check_tic_eligibility_and_auto_init() {
    let (tx, mut rx) = mpsc::channel(64);
    let state = Arc::new(AppState::new(tx));

    // 1. Without capabilities -> NotSupported
    assert_eq!(
        check_tic_eligibility(&state),
        Err(TicStartError::NotSupported)
    );

    // 2. Non-TIC reference (058030) -> NotSupported
    state.driver.update_raw(|raw| {
        raw.reference = Some("058030".to_string());
        raw.state = Some("A".to_string());
    });
    assert_eq!(
        check_tic_eligibility(&state),
        Err(TicStartError::NotSupported)
    );

    // 3. TIC reference (058001) in State B -> NotInStateA
    state.driver.update_raw(|raw| {
        raw.reference = Some("058001".to_string());
        raw.state = Some("B".to_string());
    });
    assert_eq!(
        check_tic_eligibility(&state),
        Err(TicStartError::NotInStateA("B".to_string()))
    );

    // 4. TIC reference (058001) in State A -> Ok
    state.driver.update_raw(|raw| {
        raw.state = Some("A".to_string());
    });
    assert_eq!(check_tic_eligibility(&state), Ok(()));

    trigger_init_sequence(&state).await;
    let mut received = Vec::new();
    while let Ok(cmd) = rx.try_recv() {
        received.push(cmd);
    }
    assert_eq!(received.first(), Some(&Command::RaspberryPiModeOk));
    assert_eq!(received.last(), Some(&Command::SetTicTestMode(true)));
}

#[tokio::test]
async fn test_local_override_disable_lock_modes() {
    let (tx, _rx) = mpsc::channel(16);
    let state = Arc::new(AppState::new(tx));

    // Activate local_override via driver raw state (State:D + EM:XX1 + FM2:1)
    state.driver.update_both(|raw, usb| {
        usb.status = SerialStatus::UsbConnected;
        raw.state = Some("D".to_string());
        raw.fm2 = Some(true);
        raw.em = Some("XX1".to_string());
    });

    // 1. Default 30s lock -> locked
    assert!(state.is_disable_locked_by_local_override().is_some());

    // 2. 0s -> never locked
    state.set_local_override_disable_lock_secs(0);
    assert_eq!(state.is_disable_locked_by_local_override(), None);

    // 3. -1 -> locked indefinitely until end of charge
    state.set_local_override_disable_lock_secs(-1);
    assert_eq!(state.is_disable_locked_by_local_override(), Some(-1));

    // 4. Expired 30s grace period -> unlocked
    state.set_local_override_disable_lock_secs(30);
    if let Ok(mut tel) = state.telemetry.lock() {
        tel.local_override_started_at =
            Some(std::time::Instant::now() - std::time::Duration::from_secs(35));
    }
    assert_eq!(state.is_disable_locked_by_local_override(), None);

    // 5. clear_local_override resets flag
    state.clear_local_override();
    assert!(!state.to_connector_data().status.local_override);
}

#[tokio::test]
async fn test_compute_board_code_and_station_for_side() {
    assert_eq!(
        compute_board_code("42W22", "V01.18.10", "015184", "V02.01.01", "058001").as_deref(),
        Some("13862")
    );
    assert_eq!(
        compute_board_code("42W22", "011810", "015184", "02.01.01", "058001").as_deref(),
        Some("13862")
    );
    assert_eq!(
        compute_board_code("", "V01.18.10", "015184", "V02.01.01", "058001"),
        None
    );

    let (tx1, _rx1) = mpsc::channel(8);
    let (tx2, _rx2) = mpsc::channel(8);
    let p1 = Arc::new(AppState::new_with_side(1, tx1));
    let p2 = Arc::new(AppState::new_with_side(2, tx2));

    p1.driver.update_raw(|raw| {
        raw.reference = Some("058001".to_string());
        raw.serial_number = Some("015184".to_string());
        raw.hardware_version = Some("V02.01.01".to_string());
        raw.software_version = Some("V01.18.10".to_string());
        raw.week_year_production = Some("42W22".to_string());
    });
    p2.driver.update_raw(|raw| {
        raw.reference = Some("058001".to_string());
        raw.serial_number = Some("015185".to_string());
        raw.hardware_version = Some("V02.01.01".to_string());
        raw.software_version = Some("V01.18.10".to_string());
        raw.week_year_production = Some("42W22".to_string());
    });

    let manager = StationManager::new(p1, Some(p2));
    let s1 = manager.station_for_side(Some(1));
    let s2 = manager.station_for_side(Some(2));
    assert_eq!(s1.serial_number, "015184");
    assert_eq!(s1.board_code.as_deref(), Some("13862"));
    assert_eq!(s2.serial_number, "015185");
    assert_ne!(s2.board_code, s1.board_code);
    assert!(s2.board_code.is_some());
}

#[tokio::test]
async fn test_cau_mapped_to_paused_and_queried_safely_after_init() {
    let (tx, rx) = mpsc::channel(32);
    let state = Arc::new(AppState::new(tx));

    // 1. State M / P maps to status.session_stopped=true; State B maps to session_stopped=false
    state.driver.update_both(|raw, usb| {
        usb.status = SerialStatus::UsbConnected;
        raw.state = Some("M".to_string());
    });
    let conn_m = state.to_connector_data();
    assert!(conn_m.status.session_stopped);
    assert_eq!(conn_m.status.active_socket, "t2s");

    state.driver.update_raw(|raw| {
        raw.state = Some("B".to_string());
    });
    let conn_b = state.to_connector_data();
    assert!(!conn_b.status.session_stopped);
    assert_eq!(conn_b.status.active_socket, "t2s");

    // 2. When init completes in active session states (C, D, I, etc.) or with active TIC, CAU? must NOT be queried
    for active_state in ["C", "D", "I"] {
        let (tx_chg, mut rx_chg) = mpsc::channel(32);
        let state_chg = Arc::new(AppState::new(tx_chg));
        state_chg.driver.update_both(|raw, usb| {
            usb.status = SerialStatus::UsbConnected;
            usb.init_completed = true;
            raw.state = Some(active_state.to_string());
        });
        state_chg.sync_from_driver();
        assert!(
            rx_chg.try_recv().is_err(),
            "CAU? should not be queried in State:{}",
            active_state
        );
    }

    let (tx_tic, mut rx_tic) = mpsc::channel(32);
    let state_tic = Arc::new(AppState::new(tx_tic));
    state_tic.driver.update_both(|raw, usb| {
        usb.status = SerialStatus::UsbConnected;
        usb.init_completed = true;
        raw.state = Some("B".to_string());
        raw.tic_test_b = Some("9600".to_string());
    });
    state_tic.sync_from_driver();
    assert!(
        rx_tic.try_recv().is_err(),
        "CAU? should not be queried when TIC is active"
    );

    // 3. When init completes while idle (State:B) and cau is None, CAU? IS queried
    let (tx_idle, mut rx_idle) = mpsc::channel(32);
    let state_idle = Arc::new(AppState::new(tx_idle));
    state_idle.driver.update_both(|raw, usb| {
        usb.status = SerialStatus::UsbConnected;
        usb.init_completed = true;
        raw.state = Some("B".to_string());
    });
    state_idle.sync_from_driver();
    assert_eq!(
        rx_idle.recv().await.unwrap(),
        Command::GetChargeAuthorization
    );

    // 4. Legacy pause/resume are not accepted by ChargeAction
    assert_eq!(ChargeAction::from_api_str("pause"), None);
    assert_eq!(ChargeAction::from_api_str("resume"), None);
    assert_eq!(ChargeAction::from_mqtt_str("pause"), None);
    assert_eq!(ChargeAction::from_mqtt_str("resume"), None);
    assert_eq!(
        ChargeAction::from_mqtt_str("ON"),
        Some(ChargeAction::Enable)
    );
    assert_eq!(
        ChargeAction::from_mqtt_str("OFF"),
        Some(ChargeAction::Disable)
    );
    drop(rx);
}

#[tokio::test]
async fn test_adaptive_enable_disable_actions() {
    let (tx, mut rx) = mpsc::channel(32);
    let state = Arc::new(AppState::new(tx));
    state.driver.update_both(|raw, usb| {
        usb.status = SerialStatus::UsbConnected;
        raw.state = Some("B".to_string());
        raw.t2c = Some(false);
        raw.dom_2pc = Some(false);
        raw.cau = Some(false);
    });

    let outcome = execute_charge_action(&state, ChargeAction::Enable, "TEST").await;
    assert_eq!(outcome, ChargeActionOutcome::Executed);
    assert_eq!(rx.recv().await.unwrap(), Command::SetExternalSignal(false));
    assert_eq!(rx.recv().await.unwrap(), Command::SetDerogation(true));
    assert_eq!(rx.recv().await.unwrap(), Command::AuthorizeType2(true));
    assert_eq!(rx.recv().await.unwrap(), Command::AuthorizeDomestic(true));
    assert_eq!(
        rx.recv().await.unwrap(),
        Command::SetChargeAuthorization(true)
    );
    assert!(rx.try_recv().is_err());

    // Disable unforces T2F and 2PF when active
    state.driver.update_raw(|raw| {
        raw.t2f = Some(true);
        raw.dom_2pf = Some(true);
    });
    let outcome = execute_charge_action(&state, ChargeAction::Disable, "TEST").await;
    assert_eq!(outcome, ChargeActionOutcome::Executed);
    assert_eq!(rx.recv().await.unwrap(), Command::SetDerogation(false));
    assert_eq!(rx.recv().await.unwrap(), Command::SetExternalSignal(true));
    assert_eq!(rx.recv().await.unwrap(), Command::ForceType2(false));
    assert_eq!(rx.recv().await.unwrap(), Command::ForceDomestic(false));
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn test_cc_el_enforcement_follows_ccs_and_cc_idle_reset() {
    let (tx, mut rx) = mpsc::channel(32);
    let state = Arc::new(AppState::new(tx));

    // 1. Without CCS known yet, do NOT assume 32A (never risk writing CCEl:32 on a <32A board)
    state.driver.update_both(|raw, usb| {
        usb.status = SerialStatus::UsbConnected;
        usb.init_completed = true;
        raw.state = Some("D".to_string());
        raw.ccs = None;
        raw.cc_el = Some(16);
    });
    state.sync_from_driver();
    assert!(rx.try_recv().is_err());

    // 2. Once CCS=32A is known and CCEl=16A, CCEl:32 is requested once
    state.driver.update_raw(|raw| {
        raw.ccs = Some(32);
    });
    state.sync_from_driver();
    assert_eq!(rx.recv().await.unwrap(), Command::SetCurrentLimit(32));
    assert!(rx.try_recv().is_err());

    // 3. Subsequent snapshot while still CCEl=16A within 5s cooldown does NOT spam
    state.driver.update_raw(|raw| {
        raw.cci = Some(10.0);
    });
    state.sync_from_driver();
    assert!(rx.try_recv().is_err());

    // 4. Once CCEl=32A is confirmed, entering State:A with CC=16A resets CC:32 (RAM-only)
    state.driver.update_raw(|raw| {
        raw.cc_el = Some(32);
        raw.cc = Some(16);
        raw.state = Some("A".to_string());
    });
    state.sync_from_driver();
    assert_eq!(rx.recv().await.unwrap(), Command::SetDirectCurrentLimit(32));
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn test_cc_el_respects_lower_ccs_without_eeprom_rewrite() {
    let (tx, mut rx) = mpsc::channel(32);
    let state = Arc::new(AppState::new(tx));

    // 1. 20A station with CCEl=20A already matching CCS=20A -> zero commands (no EEPROM write)
    state.driver.update_both(|raw, usb| {
        usb.status = SerialStatus::UsbConnected;
        usb.init_completed = true;
        raw.state = Some("D".to_string());
        raw.ccs = Some(20);
        raw.cc_el = Some(20);
    });
    state.sync_from_driver();
    assert!(rx.try_recv().is_err());

    // 2. 20A station with CCEl=16A < CCS=20A -> enforces CCEl:20 (NOT CCEl:32)
    state.driver.update_raw(|raw| {
        raw.cc_el = Some(16);
    });
    state.sync_from_driver();
    assert_eq!(rx.recv().await.unwrap(), Command::SetCurrentLimit(20));
    assert!(rx.try_recv().is_err());

    // 3. Confirming CCEl=20A clears cooldown so a later mismatch (e.g. leftover CCEl=32A) realigns to CCS=20A
    state.driver.update_raw(|raw| {
        raw.cc_el = Some(20);
    });
    state.sync_from_driver();
    assert!(rx.try_recv().is_err());

    state.driver.update_raw(|raw| {
        raw.cc_el = Some(32);
    });
    state.sync_from_driver();
    assert_eq!(rx.recv().await.unwrap(), Command::SetCurrentLimit(20));
    assert!(rx.try_recv().is_err());

    // 4. Invalid/out-of-range CCS (e.g. 0A or 64A) never sends CCEl
    state.driver.update_raw(|raw| {
        raw.ccs = Some(0);
        raw.cc_el = Some(16);
    });
    state.sync_from_driver();
    assert!(rx.try_recv().is_err());

    state.driver.update_raw(|raw| {
        raw.ccs = Some(64);
    });
    state.sync_from_driver();
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn test_standalone_action_conditional_reset() {
    assert_eq!(
        ChargeAction::from_api_str("standalone"),
        Some(ChargeAction::Standalone)
    );
    assert_eq!(
        ChargeAction::from_mqtt_str("standalone"),
        Some(ChargeAction::Standalone)
    );

    let (tx, mut rx) = mpsc::channel(32);
    let state = Arc::new(AppState::new(tx));

    // 1. Clean nominal state (FM:1, FM2:0, D:0, T2C:1, 2PC:1, T2F:0, 2PF:0, CAU:1, SB:1) -> sends zero commands
    state.driver.update_both(|raw, usb| {
        usb.status = SerialStatus::UsbConnected;
        raw.state = Some("A".to_string());
        raw.fm = Some("1".to_string());
        raw.fm2 = Some(false);
        raw.d = Some(false);
        raw.t2c = Some(true);
        raw.dom_2pc = Some(true);
        raw.t2f = Some(false);
        raw.dom_2pf = Some(false);
        raw.cau = Some(true);
        raw.sb = Some(true);
        raw.pa = Some(false);
        raw.pafc = Some(false);
        raw.dec = Some(0);
    });
    let outcome = execute_charge_action(&state, ChargeAction::Standalone, "TEST").await;
    assert_eq!(outcome, ChargeActionOutcome::Executed);
    assert!(rx.try_recv().is_err());

    // 2. All locks/overrides active (including FM:4, CAU=0 without TIC, Dec:180) in State:B -> restores everything + preserves CC=16
    state.driver.update_raw(|raw| {
        raw.state = Some("B".to_string());
        raw.fm = Some("4".to_string());
        raw.fm2 = Some(true);
        raw.d = Some(true);
        raw.t2f = Some(true);
        raw.dom_2pf = Some(true);
        raw.t2c = Some(false);
        raw.dom_2pc = Some(false);
        raw.cau = Some(false);
        raw.sb = Some(false);
        raw.pa = Some(true);
        raw.pafc = Some(true);
        raw.dec = Some(180);
        raw.cc = Some(16);
    });
    state.sync_from_driver();
    while rx.try_recv().is_ok() {}

    let outcome = execute_charge_action(&state, ChargeAction::Standalone, "TEST").await;
    assert_eq!(outcome, ChargeActionOutcome::Executed);
    assert_eq!(
        rx.recv().await.unwrap(),
        Command::SetFunctioningMode(FunctioningMode::DirectCharge)
    );
    assert_eq!(rx.recv().await.unwrap(), Command::SetExternalSignal(false));
    assert_eq!(rx.recv().await.unwrap(), Command::SetDerogation(false));
    assert_eq!(rx.recv().await.unwrap(), Command::ForceType2(false));
    assert_eq!(rx.recv().await.unwrap(), Command::ForceDomestic(false));
    assert_eq!(rx.recv().await.unwrap(), Command::AuthorizeType2(true));
    assert_eq!(rx.recv().await.unwrap(), Command::AuthorizeDomestic(true));
    assert_eq!(
        rx.recv().await.unwrap(),
        Command::SetChargeAuthorization(true)
    );
    assert_eq!(rx.recv().await.unwrap(), Command::SetStartButton(true));
    assert_eq!(
        rx.recv().await.unwrap(),
        Command::SetPlanningAuthorization(false)
    );
    assert_eq!(
        rx.recv().await.unwrap(),
        Command::SetPlanningAutoForceCharge(false)
    );
    assert_eq!(rx.recv().await.unwrap(), Command::SetDeferredStartDelay(0));
    assert_eq!(rx.recv().await.unwrap(), Command::SetDirectCurrentLimit(16));
    assert!(rx.try_recv().is_err());

    // 3. Sleep State:Y -> sends SNOK
    state.driver.update_raw(|raw| {
        raw.state = Some("Y".to_string());
        raw.fm = Some("1".to_string());
        raw.fm2 = Some(false);
        raw.d = Some(false);
        raw.t2f = Some(false);
        raw.dom_2pf = Some(false);
        raw.t2c = Some(true);
        raw.dom_2pc = Some(true);
        raw.cau = Some(true);
        raw.sb = Some(true);
        raw.pa = Some(false);
        raw.pafc = Some(false);
        raw.dec = Some(0);
    });
    state.sync_from_driver();
    while rx.try_recv().is_ok() {}
    let outcome = execute_charge_action(&state, ChargeAction::Standalone, "TEST").await;
    assert_eq!(outcome, ChargeActionOutcome::Executed);
    assert_eq!(rx.recv().await.unwrap(), Command::SetSleep(false));
    assert!(rx.try_recv().is_err());

    // 4. RFID active or trapped in State:K -> sends RFIDENOK
    state.driver.update_raw(|raw| {
        raw.state = Some("K".to_string());
        raw.rfide = Some(true);
    });
    state.sync_from_driver();
    while rx.try_recv().is_ok() {}
    let outcome = execute_charge_action(&state, ChargeAction::Standalone, "TEST").await;
    assert_eq!(outcome, ChargeActionOutcome::Executed);
    assert_eq!(rx.recv().await.unwrap(), Command::SetRfidEnabled(false));
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn test_rfid_auto_disable_enforcement_and_guards() {
    let (tx, mut rx) = tokio::sync::mpsc::channel(16);
    let state = AppState::new_with_side(1, tx);
    state.driver.update_usb(|u| {
        u.status = SerialStatus::UsbConnected;
        u.init_completed = true;
    });

    // 1. RFIDE:0 in State:A -> no RFIDENOK sent
    state.driver.update_raw(|raw| {
        raw.state = Some("A".to_string());
        raw.fm = Some("1".to_string());
        raw.cc_el = Some(32);
        raw.cau = Some(true);
        raw.rfide = Some(false);
    });
    state.sync_from_driver();
    assert!(rx.try_recv().is_err());

    // 2. RFIDE:1 with force_fm1 = true -> automatically sends RFIDENOK
    state.driver.update_raw(|raw| {
        raw.rfide = Some(true);
    });
    state.sync_from_driver();
    assert_eq!(rx.recv().await.unwrap(), Command::SetRfidEnabled(false));
    assert!(rx.try_recv().is_err());

    // 3. RFIDE:0 clears cooldown; force_fm1 = false inhibits automatic RFIDENOK
    state.driver.update_raw(|raw| {
        raw.rfide = Some(false);
    });
    state.sync_from_driver();
    state.set_force_fm1(false);
    state.driver.update_raw(|raw| {
        raw.rfide = Some(true);
        raw.state = Some("K".to_string());
    });
    state.sync_from_driver();
    assert!(
        rx.try_recv().is_err(),
        "force_fm1 = false must not auto-send RFIDENOK"
    );

    // 4. Re-enabling force_fm1 in State:K triggers RFIDENOK even if rfide was unknown
    state.set_force_fm1(true);
    state.driver.update_raw(|raw| {
        raw.rfide = None;
        raw.state = Some("K".to_string());
    });
    state.sync_from_driver();
    assert_eq!(rx.recv().await.unwrap(), Command::SetRfidEnabled(false));
}

#[tokio::test]
async fn test_modbus_ema_dlma_auto_disable_and_standalone() {
    let (tx, mut rx) = tokio::sync::mpsc::channel(16);
    let state = AppState::new_with_side(1, tx);
    state.driver.update_usb(|u| {
        u.status = SerialStatus::UsbConnected;
        u.init_completed = true;
    });

    // 1. Baseline: ModbusEMA:0 & ModbusDLMA:0 in State:B -> no commands sent
    state.driver.update_raw(|raw| {
        raw.state = Some("B".to_string());
        raw.fm = Some("1".to_string());
        raw.cc_el = Some(32);
        raw.cc = Some(16);
        raw.cau = Some(true);
        raw.rfide = Some(false);
        raw.modbus_ema = Some("0".to_string());
        raw.modbus_dlma = Some("0".to_string());
    });
    state.sync_from_driver();
    assert!(rx.try_recv().is_err());

    // 2. ModbusEMA:1 with force_fm1 = true -> sends ModbusEMA:0 + FM:1 (re-arms TIC MUX) + CC:16
    state.driver.update_raw(|raw| {
        raw.modbus_ema = Some("1".to_string());
    });
    state.sync_from_driver();
    assert_eq!(
        rx.recv().await.unwrap(),
        Command::SetModbusEnergyMeterEnabled(false)
    );
    assert_eq!(
        rx.recv().await.unwrap(),
        Command::SetFunctioningMode(FunctioningMode::DirectCharge)
    );
    assert_eq!(rx.recv().await.unwrap(), Command::SetDirectCurrentLimit(16));
    assert!(rx.try_recv().is_err());

    // 3. Clear EMA, set only ModbusDLMA:1 -> sends only ModbusDLMA:0
    state.driver.update_raw(|raw| {
        raw.modbus_ema = Some("0".to_string());
        raw.modbus_dlma = Some("0".to_string());
    });
    state.sync_from_driver();
    state.driver.update_raw(|raw| {
        raw.modbus_dlma = Some("1".to_string());
    });
    state.sync_from_driver();
    assert_eq!(
        rx.recv().await.unwrap(),
        Command::SetModbusDlmEnabled(false)
    );
    assert!(rx.try_recv().is_err());

    // 4. force_fm1 = false inhibits auto-disable, but Standalone clears ModbusEMA:1 + re-arms FM:1
    state.driver.update_raw(|raw| {
        raw.modbus_dlma = Some("0".to_string());
    });
    state.sync_from_driver();
    state.set_force_fm1(false);
    state.driver.update_raw(|raw| {
        raw.fm2 = Some(false);
        raw.d = Some(false);
        raw.t2f = Some(false);
        raw.dom_2pf = Some(false);
        raw.t2c = Some(true);
        raw.dom_2pc = Some(true);
        raw.sb = Some(true);
        raw.pa = Some(false);
        raw.pafc = Some(false);
        raw.dec = Some(0);
        raw.modbus_ema = Some("1".to_string());
    });
    state.sync_from_driver();
    assert!(rx.try_recv().is_err());

    let outcome = execute_charge_action(&state, ChargeAction::Standalone, "TEST").await;
    assert_eq!(outcome, ChargeActionOutcome::Executed);
    assert_eq!(
        rx.recv().await.unwrap(),
        Command::SetModbusEnergyMeterEnabled(false)
    );
    assert_eq!(
        rx.recv().await.unwrap(),
        Command::SetFunctioningMode(FunctioningMode::DirectCharge)
    );
    assert_eq!(rx.recv().await.unwrap(), Command::SetDirectCurrentLimit(16));
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn test_desired_and_applied_limit_amps_lifecycle() {
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    let state = Arc::new(AppState::new_with_side(1, tx));
    let manager = StationManager::new(state.clone(), None);

    // 1. At startup, desired_limit_amps is None; first RX CC:14 initializes both setpoint and applied_limit
    state.driver.update_raw(|raw| {
        raw.state = Some("C".to_string());
        raw.cc = Some(14);
    });
    state.sync_from_driver();
    let snap1 = manager.snapshot();
    assert_eq!(snap1.connectors[0].control.setpoint_amps, 14);
    assert_eq!(snap1.connectors[0].control.applied_limit_amps, 14);

    // 2. TX CC:20 sets setpoint_amps to 20 while applied_limit_amps remains 14 until RX confirms
    state.set_desired_limit_amps(20);
    let snap2 = manager.snapshot();
    assert_eq!(snap2.connectors[0].control.setpoint_amps, 20);
    assert_eq!(snap2.connectors[0].control.applied_limit_amps, 14);

    // 3. RX CC:10 (station clamped) updates applied_limit_amps to 10 while setpoint_amps stays 20
    state.driver.update_raw(|raw| {
        raw.cc = Some(10);
    });
    state.sync_from_driver();
    let snap3 = manager.snapshot();
    assert_eq!(snap3.connectors[0].control.setpoint_amps, 20);
    assert_eq!(snap3.connectors[0].control.applied_limit_amps, 10);
}

#[tokio::test]
async fn test_fm_mode_1_2_enforcement() {
    let (tx, mut rx) = tokio::sync::mpsc::channel(16);
    let state = Arc::new(AppState::new(tx));

    state.driver.update_usb(|u| {
        u.status = SerialStatus::UsbConnected;
        u.init_completed = true;
    });

    // 1. FM:1 and FM:2 must NOT trigger FM:1
    state.driver.update_raw(|raw| {
        raw.state = Some("A".to_string());
        raw.fm = Some("2".to_string());
        raw.cc_el = Some(32);
    });
    state.sync_from_driver();
    while let Ok(cmd) = rx.try_recv() {
        assert_ne!(
            cmd,
            Command::SetFunctioningMode(FunctioningMode::DirectCharge)
        );
    }

    // 2. FM:4 during active charge (State:D) must wait (not interrupt charge)
    state.driver.update_raw(|raw| {
        raw.state = Some("D".to_string());
        raw.fm = Some("4".to_string());
        raw.cc = Some(16);
    });
    state.sync_from_driver();
    assert!(rx.try_recv().is_err());

    // 3. Returning to State:B (non-charging) with FM:4 -> enforces FM:1 and preserves CC:16
    state.driver.update_raw(|raw| {
        raw.state = Some("B".to_string());
    });
    state.sync_from_driver();
    assert_eq!(
        rx.recv().await.unwrap(),
        Command::SetFunctioningMode(FunctioningMode::DirectCharge)
    );
    assert_eq!(rx.recv().await.unwrap(), Command::SetDirectCurrentLimit(16));
    assert!(rx.try_recv().is_err());

    // 4. Cooldown prevents immediate duplicate FM:1 on another snapshot update
    state.driver.update_raw(|raw| {
        raw.fm = Some("5".to_string());
    });
    state.sync_from_driver();
    assert!(rx.try_recv().is_err());

    // 5. Sniffer mode never sends FM:1
    let (tx_sniff, mut rx_sniff) = tokio::sync::mpsc::channel(16);
    let sniff_state = Arc::new(AppState::new_with_side_and_sniffer(1, true, tx_sniff));
    sniff_state.driver.update_usb(|u| {
        u.status = SerialStatus::UsbConnected;
        u.init_completed = true;
    });
    sniff_state.driver.update_raw(|raw| {
        raw.state = Some("A".to_string());
        raw.fm = Some("6".to_string());
    });
    sniff_state.sync_from_driver();
    assert!(rx_sniff.try_recv().is_err());

    // 6. force_fm1 = false disables automatic FM:1 enforcement (for debug)
    let (tx_nofm1, mut rx_nofm1) = tokio::sync::mpsc::channel(16);
    let nofm1_state = Arc::new(AppState::new(tx_nofm1));
    nofm1_state.set_force_fm1(false);
    nofm1_state.driver.update_usb(|u| {
        u.status = SerialStatus::UsbConnected;
        u.init_completed = true;
    });
    nofm1_state.driver.update_raw(|raw| {
        raw.state = Some("B".to_string());
        raw.fm = Some("4".to_string());
        raw.cc_el = Some(32);
    });
    nofm1_state.sync_from_driver();
    while let Ok(cmd) = rx_nofm1.try_recv() {
        assert_ne!(
            cmd,
            Command::SetFunctioningMode(FunctioningMode::DirectCharge)
        );
    }
}

#[tokio::test]
async fn test_three_phase_currents_and_lifetime_energy_survive_session_reset() {
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    let state = Arc::new(AppState::new(tx));
    state.driver.update_usb(|u| {
        u.status = SerialStatus::UsbConnected;
        u.init_completed = true;
    });

    // Enter charging State:D with 3-phase currents
    state.driver.update_raw(|raw| {
        raw.state = Some("D".to_string());
        raw.cci = Some(10.0);
        raw.cci_l2 = Some(11.0);
        raw.cci_l3 = Some(12.0);
        raw.cci_updates_count = 1;
    });
    state.sync_from_driver();

    {
        let tel = state.telemetry.lock().unwrap();
        assert_eq!(tel.current, 10.0);
        assert_eq!(tel.current_l1, 10.0);
        assert_eq!(tel.current_l2, 11.0);
        assert_eq!(tel.current_l3, 12.0);
        assert!((tel.power - 230.0 * 33.0).abs() < 0.1);
    }

    // Simulate elapsed time before next CCi tick so trapezoidal integration accumulates Wh
    {
        let mut tel = state.telemetry.lock().unwrap();
        tel.last_power_update =
            Some(std::time::Instant::now() - std::time::Duration::from_secs(36));
    }
    state.driver.update_raw(|raw| {
        raw.cci = Some(10.0);
        raw.cci_l2 = Some(11.0);
        raw.cci_l3 = Some(12.0);
        raw.cci_updates_count = 2;
    });
    state.sync_from_driver();

    let accumulated_wh = {
        let tel = state.telemetry.lock().unwrap();
        // 7590W * (36 / 3600)h = 75.9 Wh
        assert!(
            tel.energy > 70.0,
            "session energy should be ~75.9 Wh, got {}",
            tel.energy
        );
        assert!(
            tel.lifetime_energy_wh >= tel.energy as f64 - 0.1,
            "lifetime energy must include session energy"
        );
        tel.lifetime_energy_wh
    };

    // Transition from active charging State:D to non-charging State:J without a new CCi frame:
    // all phase currents & power must reset to 0 immediately.
    state.driver.update_raw(|raw| {
        raw.state = Some("J".to_string());
    });
    state.sync_from_driver();
    let snap_j = state.to_connector_data();
    assert_eq!(snap_j.meter.power_w, 0.0);
    assert_eq!(snap_j.meter.current_a, 0.0);
    assert_eq!(snap_j.meter.currents_a, [0.0, 0.0, 0.0]);

    // Transition to immediate termination State:L -> session energy & phase currents reset,
    // while cumulative lifetime_energy_wh MUST be preserved!
    state.driver.update_raw(|raw| {
        raw.state = Some("L".to_string());
    });
    state.sync_from_driver();

    let snap = state.to_connector_data();
    assert_eq!(snap.meter.current_a, 0.0);
    assert_eq!(snap.meter.currents_a, [0.0, 0.0, 0.0]);
    assert_eq!(snap.meter.energy_total_wh, 0.0);
    assert!(
        (snap.meter.lifetime_energy_wh - (accumulated_wh * 10.0).round() / 10.0).abs() < 0.2,
        "lifetime_energy_wh must survive session reset"
    );
}

#[tokio::test]
async fn test_three_phase_asymmetric_voltage_power_calculation() {
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    let state = Arc::new(AppState::new(tx));
    state.driver.update_usb(|u| {
        u.status = SerialStatus::UsbConnected;
        u.init_completed = true;
    });
    state.driver.update_raw(|raw| {
        raw.apply_event(&greenup_protocol::parse_line("Reference:058002")); // 3-phase
        raw.state = Some("D".to_string());
    });
    state.sync_from_driver();

    {
        let mut tel = state.telemetry.lock().unwrap();
        tel.set_external_phase_voltages([Some(235.0), Some(225.0), Some(230.0)], 60);
    }

    state.driver.update_raw(|raw| {
        raw.cci = Some(10.0);
        raw.cci_l2 = Some(12.0);
        raw.cci_l3 = Some(8.0);
        raw.cci_updates_count = 1;
    });
    state.sync_from_driver();

    let conn = state.to_connector_data();
    assert_eq!(conn.meter.voltages_v, [235.0, 225.0, 230.0]);
    assert_eq!(
        conn.meter.voltage_sources,
        ["external", "external", "external"]
    );
    // P = 235*10 + 225*12 + 230*8 = 2350 + 2700 + 1840 = 6890 W
    assert!((conn.meter.power_w - 6890.0).abs() < 0.1);
}

#[test]
fn test_set_lifetime_energy_validation_monotonic_and_force() {
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    let state = AppState::new(tx);

    // Initial set works even without disk persistence (OverlayFS mode returns persisted=false)
    let u1 = state.set_lifetime_energy_wh(125_000.0, false).unwrap();
    assert_eq!(u1.previous_wh, 0.0);
    assert_eq!(u1.new_wh, 125_000.0);
    assert!(!u1.persisted);

    // Higher value succeeds
    let u2 = state.set_lifetime_energy_wh(150_500.0, false).unwrap();
    assert_eq!(u2.previous_wh, 125_000.0);
    assert_eq!(u2.new_wh, 150_500.0);

    // Lower value rejected without force
    let err = state.set_lifetime_energy_wh(100_000.0, false).unwrap_err();
    assert_eq!(
        err,
        LifetimeEnergyError::DecreaseRejected {
            current_wh: 150_500.0,
            requested_wh: 100_000.0
        }
    );
    assert_eq!(
        state.telemetry.lock().unwrap().lifetime_energy_wh,
        150_500.0
    );

    // Lower value allowed with force=true
    let u3 = state.set_lifetime_energy_wh(42_000.0, true).unwrap();
    assert_eq!(u3.previous_wh, 150_500.0);
    assert_eq!(u3.new_wh, 42_000.0);

    // Out-of-bounds / NaN / negative rejected
    assert_eq!(
        state.set_lifetime_energy_wh(-1.0, true).unwrap_err(),
        LifetimeEnergyError::InvalidValue
    );
    assert_eq!(
        state.set_lifetime_energy_wh(f64::NAN, true).unwrap_err(),
        LifetimeEnergyError::InvalidValue
    );
    assert_eq!(
        state
            .set_lifetime_energy_wh(MAX_LIFETIME_ENERGY_WH + 1.0, true)
            .unwrap_err(),
        LifetimeEnergyError::InvalidValue
    );
}
