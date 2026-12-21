use super::routes_control::*;
use super::routes_sessions::*;
use super::routes_state::*;
use super::routes_system::*;
use super::*;
use crate::hardware_specs::HardwareCapabilities;
use crate::station::{AppState, StationManager};
use crate::telemetry::{OcppChargePointStatus, SerialStatus};
use axum::extract::{Path, Query, State};
use axum::response::IntoResponse;
use greenup_protocol::Command;
use std::sync::Arc;
use tokio::sync::mpsc;

fn make_test_station() -> (Arc<StationManager>, Arc<AppState>, mpsc::Receiver<Command>) {
    let (tx, rx) = mpsc::channel(20);
    let point1 = Arc::new(AppState::new_with_side(1, tx));
    {
        let mut info = point1.info.lock().unwrap();
        info.reference = "058001".to_string();
        info.serial_number = "TEST12345".to_string();
        info.hardware_version = "A".to_string();
        info.software_version = "1.03.25".to_string();
        info.link_version = "0.5.0-dev".to_string();
        info.week_year_production = "42W22".to_string();
        info.bluetooth_enabled = Some(true);
        info.capabilities = Some(HardwareCapabilities::from_reference("058001"));

        let mut tel = point1.telemetry.lock().unwrap();
        tel.serial.status = SerialStatus::UsbConnected;
        tel.greenup_state = "A".to_string();
        tel.limit_amps = 16;
        tel.eliot_limit_amps = Some(16);
        tel.charge_authorized = true;
    }
    let station = Arc::new(StationManager::new(point1.clone(), None));
    (station, point1, rx)
}

type DualTestStation = (
    Arc<StationManager>,
    Arc<AppState>,
    Arc<AppState>,
    mpsc::Receiver<Command>,
    mpsc::Receiver<Command>,
);

fn make_dual_test_station() -> DualTestStation {
    let (tx1, rx1) = mpsc::channel(20);
    let (tx2, rx2) = mpsc::channel(20);
    let point1 = Arc::new(AppState::new_with_side(1, tx1));
    let point2 = Arc::new(AppState::new_with_side(2, tx2));
    {
        let mut info1 = point1.info.lock().unwrap();
        info1.reference = "058011".to_string();
        info1.serial_number = "DUAL1".to_string();
        let mut tel1 = point1.telemetry.lock().unwrap();
        tel1.serial.status = SerialStatus::UsbConnected;
        tel1.greenup_state = "A".to_string();
        tel1.voltage = 230.0;
        tel1.power = 0.0;

        let mut info2 = point2.info.lock().unwrap();
        info2.reference = "058011".to_string();
        info2.serial_number = "DUAL2".to_string();
        let mut tel2 = point2.telemetry.lock().unwrap();
        tel2.serial.status = SerialStatus::UsbConnected;
        tel2.greenup_state = "D".to_string();
        tel2.current = 16.0;
        tel2.power = 3680.0;
        tel2.voltage = 230.0;
    }
    let station = Arc::new(StationManager::new(point1.clone(), Some(point2.clone())));
    (station, point1, point2, rx1, rx2)
}

#[test]
fn test_is_valid_raw_command() {
    // Valid commands
    assert!(is_valid_raw_command("service"));
    assert!(is_valid_raw_command("0"));
    assert!(is_valid_raw_command("1"));
    assert!(is_valid_raw_command("WeekYearProduction?"));
    assert!(is_valid_raw_command("FM2:0"));
    assert!(is_valid_raw_command("TICTM:1"));
    assert!(is_valid_raw_command("12345678901234567890"));

    // Invalid commands
    assert!(!is_valid_raw_command(""));
    assert!(!is_valid_raw_command("123456789012345678901"));
    assert!(!is_valid_raw_command("FM2: 0"));
    assert!(!is_valid_raw_command("cmd\n"));
    assert!(!is_valid_raw_command("cmd\r\n"));
    assert!(!is_valid_raw_command("test;rm"));
    assert!(!is_valid_raw_command("cmd|pipe"));
    assert!(!is_valid_raw_command("$VAR"));
    assert!(!is_valid_raw_command("cmd=val"));
}

#[tokio::test]
async fn test_state_and_connector_endpoints() {
    let (station, _p1, _rx) = make_test_station();

    // 1. GET /api/state (single point)
    let res_state = get_state(State(station.clone())).await.into_response();
    assert_eq!(res_state.status(), StatusCode::OK);

    // 2. GET /api/station
    let res_station = get_station(State(station.clone()), Query(SideQuery::default()))
        .await
        .into_response();
    assert_eq!(res_station.status(), StatusCode::OK);

    // 3. GET /api/connectors
    let res_connectors = get_connectors(State(station.clone())).await.into_response();
    assert_eq!(res_connectors.status(), StatusCode::OK);

    // 4. GET /api/connectors/:id
    let res_c1 = get_connector_by_id(State(station.clone()), axum::extract::Path(1))
        .await
        .into_response();
    assert_eq!(res_c1.status(), StatusCode::OK);
    let res_c99 = get_connector_by_id(State(station.clone()), axum::extract::Path(99))
        .await
        .into_response();
    assert_eq!(res_c99.status(), StatusCode::NOT_FOUND);

    // 5. GET /api/connectors/:id/meter
    let res_m1 = get_connector_meter_by_id(State(station.clone()), axum::extract::Path(1))
        .await
        .into_response();
    assert_eq!(res_m1.status(), StatusCode::OK);
    let res_m99 = get_connector_meter_by_id(State(station.clone()), axum::extract::Path(99))
        .await
        .into_response();
    assert_eq!(res_m99.status(), StatusCode::NOT_FOUND);

    // 6. GET /api/connectors/:id/status
    let res_s1 = get_connector_status_by_id(State(station.clone()), axum::extract::Path(1))
        .await
        .into_response();
    assert_eq!(res_s1.status(), StatusCode::OK);
    let res_s99 = get_connector_status_by_id(State(station.clone()), axum::extract::Path(99))
        .await
        .into_response();
    assert_eq!(res_s99.status(), StatusCode::NOT_FOUND);

    // 7. GET /api/meter & GET /api/status (primary)
    let res_meter = get_meter(State(station.clone()), Query(SideQuery { side: None }))
        .await
        .into_response();
    assert_eq!(res_meter.status(), StatusCode::OK);
    let res_status = get_status(State(station.clone()), Query(SideQuery { side: None }))
        .await
        .into_response();
    assert_eq!(res_status.status(), StatusCode::OK);

    // Dual point station tests
    let (dual_station, _dp1, _dp2, _drx1, _drx2) = make_dual_test_station();
    let dual_meter_p1 = get_meter(
        State(dual_station.clone()),
        Query(SideQuery { side: Some(1) }),
    )
    .await
    .into_response();
    assert_eq!(dual_meter_p1.status(), StatusCode::OK);

    let dual_status_p2 = get_status(
        State(dual_station.clone()),
        Query(SideQuery { side: Some(2) }),
    )
    .await
    .into_response();
    assert_eq!(dual_status_p2.status(), StatusCode::OK);

    let snap_res = get_state(State(dual_station.clone())).await.into_response();
    assert_eq!(snap_res.status(), StatusCode::OK);
    let snap = dual_station.snapshot();
    assert_eq!(
        snap.connectors[0].status.ocpp,
        OcppChargePointStatus::Available
    );
    assert_eq!(
        snap.connectors[1].status.ocpp,
        OcppChargePointStatus::Charging
    );
}

#[tokio::test]
async fn test_set_voltage_endpoint() {
    let (station, point1, _rx) = make_test_station();

    // 1. Out of bounds voltage (< 100V) -> 400 Bad Request
    let res = set_voltage(
        State(station.clone()),
        Json(SetVoltagePayload {
            voltage: Some(80.0),
            ttl_seconds: Some(60),
            ..Default::default()
        }),
    )
    .await
    .into_response();
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);

    // 2. Out of bounds voltage (> 300V) -> 400 Bad Request
    let res = set_voltage(
        State(station.clone()),
        Json(SetVoltagePayload {
            voltage: Some(350.0),
            ttl_seconds: Some(60),
            ..Default::default()
        }),
    )
    .await
    .into_response();
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);

    // 3. Valid scalar voltage -> 200 OK
    let res = set_voltage(
        State(station.clone()),
        Json(SetVoltagePayload {
            voltage: Some(236.4),
            ttl_seconds: Some(120),
            ..Default::default()
        }),
    )
    .await
    .into_response();
    assert_eq!(res.status(), StatusCode::OK);

    {
        let tel1 = point1.telemetry.lock().unwrap();
        assert_eq!(tel1.voltage, 236.4);
        assert_eq!(tel1.voltages, [236.4, 236.4, 236.4]);
        assert_eq!(tel1.voltage_source, "external");
        assert!(tel1.voltage_ttl_remaining_s.is_some());
    }

    // 4. Mixing scalar + per-phase fields -> 400 Bad Request
    let res = set_voltage(
        State(station.clone()),
        Json(SetVoltagePayload {
            voltage: Some(230.0),
            voltage_l1: Some(232.0),
            ttl_seconds: Some(60),
            ..Default::default()
        }),
    )
    .await
    .into_response();
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);

    // 5. Three-phase array update -> 200 OK
    let res = set_voltage(
        State(station.clone()),
        Json(SetVoltagePayload {
            voltages: Some([231.0, 229.0, 233.0]),
            ttl_seconds: Some(60),
            ..Default::default()
        }),
    )
    .await
    .into_response();
    assert_eq!(res.status(), StatusCode::OK);
    {
        let tel1 = point1.telemetry.lock().unwrap();
        assert_eq!(tel1.voltages, [231.0, 229.0, 233.0]);
        assert_eq!(tel1.voltage_sources, ["external", "external", "external"]);
    }

    // 6. Partial per-phase update keeps untouched phases intact -> 200 OK
    let res = set_voltage(
        State(station.clone()),
        Json(SetVoltagePayload {
            voltage_l2: Some(240.0),
            ttl_seconds: Some(60),
            ..Default::default()
        }),
    )
    .await
    .into_response();
    assert_eq!(res.status(), StatusCode::OK);
    {
        let tel1 = point1.telemetry.lock().unwrap();
        assert_eq!(tel1.voltages, [231.0, 240.0, 233.0]);
    }

    // 7. Reset voltage with ttl=0 -> falls back to default 230V
    let res = set_voltage(
        State(station.clone()),
        Json(SetVoltagePayload {
            voltage: Some(230.0),
            ttl_seconds: Some(0),
            ..Default::default()
        }),
    )
    .await
    .into_response();
    assert_eq!(res.status(), StatusCode::OK);

    {
        let tel1 = point1.telemetry.lock().unwrap();
        assert_eq!(tel1.voltage, 230.0);
        assert_eq!(tel1.voltages, [230.0, 230.0, 230.0]);
        assert_eq!(tel1.voltage_source, "default");
        assert_eq!(tel1.voltage_ttl_remaining_s, None);
    }

    // 8. Global reset with ttl=0 and no voltage fields -> falls back to default 230V
    let _ = set_voltage(
        State(station.clone()),
        Json(SetVoltagePayload {
            voltage: Some(235.0),
            ttl_seconds: Some(60),
            ..Default::default()
        }),
    )
    .await;
    let res = set_voltage(
        State(station.clone()),
        Json(SetVoltagePayload {
            ttl_seconds: Some(0),
            ..Default::default()
        }),
    )
    .await
    .into_response();
    assert_eq!(res.status(), StatusCode::OK);
    {
        let tel1 = point1.telemetry.lock().unwrap();
        assert_eq!(tel1.voltage_source, "default");
    }
}

#[tokio::test]
async fn test_refresh_tic_endpoint_guards() {
    let (station, point1, _rx) = make_test_station();

    // 1. When USB serial is disconnected -> SERVICE_UNAVAILABLE (503)
    {
        let mut tel = point1.telemetry.lock().unwrap();
        tel.serial.status = SerialStatus::UsbDisconnected;
    }
    let response = refresh_tic(State(station.clone()), Query(SideQuery { side: None }))
        .await
        .into_response();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);

    // Mark USB connected
    {
        let mut tel = point1.telemetry.lock().unwrap();
        tel.serial.status = SerialStatus::UsbConnected;
    }

    // 2. Hardware without TIC (e.g. 058030) -> BAD_REQUEST (400)
    {
        let mut info = point1.info.lock().unwrap();
        info.capabilities = Some(HardwareCapabilities::from_reference("058030"));
    }
    let response = refresh_tic(State(station.clone()), Query(SideQuery { side: None }))
        .await
        .into_response();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    // 3. Hardware with TIC (058001), but state is not "A" -> BAD_REQUEST (400)
    {
        let mut info = point1.info.lock().unwrap();
        info.capabilities = Some(HardwareCapabilities::from_reference("058001"));
        let mut tel = point1.telemetry.lock().unwrap();
        tel.greenup_state = "C".to_string();
    }
    let response = refresh_tic(State(station.clone()), Query(SideQuery { side: None }))
        .await
        .into_response();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    // 4. Hardware with TIC and state is "A" -> OK (200)
    {
        let mut tel = point1.telemetry.lock().unwrap();
        tel.greenup_state = "A".to_string();
    }
    let response = refresh_tic(State(station.clone()), Query(SideQuery { side: None }))
        .await
        .into_response();
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn test_refresh_tic_custom_cache_uses_configured_interval() {
    let (station, point1, mut rx) = make_test_station();
    point1.set_custom_firmware_enabled(true);
    station.set_tic_pull_interval_secs(15);

    point1.driver.update_usb(|u| {
        u.status = SerialStatus::UsbConnected;
    });
    point1.driver.update_raw(|raw| {
        raw.apply_event(&greenup_protocol::parse_line("SoftwareVersion:V00.11.90"));
        raw.apply_event(&greenup_protocol::parse_line("TICInfo:STANDARD;URMS1:230"));
    });
    point1.sync_from_driver();
    while rx.try_recv().is_ok() {}

    let res_refresh = refresh_tic(State(station.clone()), Query(SideQuery { side: None }))
        .await
        .into_response();
    assert_eq!(res_refresh.status(), StatusCode::OK);
    let body = axum::body::to_bytes(res_refresh.into_body(), usize::MAX)
        .await
        .unwrap();
    let json_val: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json_val["cached"], true);
    assert_eq!(json_val["message"], "TICInfo cache is fresh (< 15s)");

    let res_info = pull_tic_info_handler(State(station.clone()), Query(SideQuery { side: None }))
        .await
        .into_response();
    assert_eq!(res_info.status(), StatusCode::OK);
    let body_info = axum::body::to_bytes(res_info.into_body(), usize::MAX)
        .await
        .unwrap();
    let json_info: serde_json::Value = serde_json::from_slice(&body_info).unwrap();
    assert_eq!(json_info["cached"], true);
    assert_eq!(json_info["message"], "TICInfo cache is fresh (< 15s)");
    assert!(rx.try_recv().is_err());

    // Expire cache beyond configured 15s -> triggers fresh TICInfo? query
    if let Ok(mut tel) = point1.telemetry.lock() {
        tel.last_tic_info_at = Some(std::time::Instant::now() - std::time::Duration::from_secs(16));
    }
    let res_expired = refresh_tic(State(station.clone()), Query(SideQuery { side: None }))
        .await
        .into_response();
    assert_eq!(res_expired.status(), StatusCode::OK);
    let body_expired = axum::body::to_bytes(res_expired.into_body(), usize::MAX)
        .await
        .unwrap();
    let json_expired: serde_json::Value = serde_json::from_slice(&body_expired).unwrap();
    assert!(json_expired.get("cached").is_none());
    assert_eq!(json_expired["message"], "TICInfo? query sent");
    assert_eq!(
        rx.try_recv().unwrap(),
        Command::Custom(greenup_protocol::custom::CustomCommand::GetTicInfo)
    );
}

#[tokio::test]
async fn test_sniffer_mode_command_guards() {
    let (tx, _rx) = mpsc::channel(20);
    let point1 = Arc::new(AppState::new_with_side_and_sniffer(1, true, tx));
    {
        let mut tel = point1.telemetry.lock().unwrap();
        tel.serial.status = SerialStatus::UsbConnected;
        tel.greenup_state = "A".to_string();
    }
    let station = Arc::new(StationManager::new(point1.clone(), None));

    assert!(point1.sniffer_mode());
    assert!(station.snapshot().station.serial_connection.sniffer_mode);

    // In Sniffer mode, all TX command APIs must return 403 Forbidden
    let res_charge = set_charge_state(
        State(station.clone()),
        Query(SideQuery { side: None }),
        Json(ChargeActionPayload {
            action: "enable".to_string(),
        }),
    )
    .await
    .into_response();
    assert_eq!(res_charge.status(), StatusCode::FORBIDDEN);

    let res_current = set_current(
        State(station.clone()),
        axum::extract::Path(16.0),
        Query(SideQuery { side: None }),
    )
    .await
    .into_response();
    assert_eq!(res_current.status(), StatusCode::FORBIDDEN);

    let res_raw = send_raw_command(
        State(station.clone()),
        Query(SideQuery { side: None }),
        "RESET".to_string(),
    )
    .await
    .into_response();
    assert_eq!(res_raw.status(), StatusCode::FORBIDDEN);

    let res_init = init_sequence(State(station.clone()), Query(SideQuery { side: None }))
        .await
        .into_response();
    assert_eq!(res_init.status(), StatusCode::FORBIDDEN);

    let res_reset = reset_board(State(station.clone()), Query(SideQuery { side: None }))
        .await
        .into_response();
    assert_eq!(res_reset.status(), StatusCode::FORBIDDEN);

    let res_bt = set_bluetooth(
        State(station.clone()),
        Query(SideQuery { side: None }),
        Json(BluetoothPayload { enabled: true }),
    )
    .await
    .into_response();
    assert_eq!(res_bt.status(), StatusCode::FORBIDDEN);

    let res_tic = refresh_tic(State(station.clone()), Query(SideQuery { side: None }))
        .await
        .into_response();
    assert_eq!(res_tic.status(), StatusCode::FORBIDDEN);

    // In Sniffer mode, set_voltage (software-only calculation) must still succeed (200 OK)
    let res_voltage = set_voltage(
        State(station.clone()),
        Json(SetVoltagePayload {
            voltage: Some(235.0),
            ttl_seconds: Some(60),
            ..Default::default()
        }),
    )
    .await
    .into_response();
    assert_eq!(res_voltage.status(), StatusCode::OK);
}

#[tokio::test]
async fn test_charge_actions_and_guards() {
    let (station, point1, mut rx) = make_test_station();

    // 1. USB disconnected -> 503
    {
        let mut tel = point1.telemetry.lock().unwrap();
        tel.serial.status = SerialStatus::UsbDisconnected;
    }
    let res = set_charge_state(
        State(station.clone()),
        Query(SideQuery { side: None }),
        Json(ChargeActionPayload {
            action: "enable".to_string(),
        }),
    )
    .await
    .into_response();
    assert_eq!(res.status(), StatusCode::SERVICE_UNAVAILABLE);

    // Reconnect USB
    {
        let mut tel = point1.telemetry.lock().unwrap();
        tel.serial.status = SerialStatus::UsbConnected;
    }

    // 2. Invalid & removed legacy actions -> 400
    let res = set_charge_state(
        State(station.clone()),
        Query(SideQuery { side: None }),
        Json(ChargeActionPayload {
            action: "invalid_action".to_string(),
        }),
    )
    .await
    .into_response();
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    let res_pause = set_charge_state(
        State(station.clone()),
        Query(SideQuery { side: None }),
        Json(ChargeActionPayload {
            action: "pause".to_string(),
        }),
    )
    .await
    .into_response();
    assert_eq!(res_pause.status(), StatusCode::BAD_REQUEST);
    let res_resume = set_charge_state(
        State(station.clone()),
        Query(SideQuery { side: None }),
        Json(ChargeActionPayload {
            action: "resume".to_string(),
        }),
    )
    .await
    .into_response();
    assert_eq!(res_resume.status(), StatusCode::BAD_REQUEST);

    // 3. Action enable -> sends SetExternalSignal(false), SetDerogation(true) (NO AuthorizeType2)
    let res = set_charge_state(
        State(station.clone()),
        Query(SideQuery { side: None }),
        Json(ChargeActionPayload {
            action: "enable".to_string(),
        }),
    )
    .await
    .into_response();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(rx.recv().await.unwrap(), Command::SetExternalSignal(false));
    assert_eq!(rx.recv().await.unwrap(), Command::SetDerogation(true));
    assert!(rx.try_recv().is_err());

    // 4. Action disable -> sends SetDerogation(false), SetExternalSignal(true)
    let res = set_charge_state(
        State(station.clone()),
        Query(SideQuery { side: None }),
        Json(ChargeActionPayload {
            action: "disable".to_string(),
        }),
    )
    .await
    .into_response();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(rx.recv().await.unwrap(), Command::SetDerogation(false));
    assert_eq!(rx.recv().await.unwrap(), Command::SetExternalSignal(true));

    // 5. Action suspend / authorize -> sends SetChargeAuthorization(false / true)
    let res = set_charge_state(
        State(station.clone()),
        Query(SideQuery { side: None }),
        Json(ChargeActionPayload {
            action: "suspend".to_string(),
        }),
    )
    .await
    .into_response();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(
        rx.recv().await.unwrap(),
        Command::SetChargeAuthorization(false)
    );

    let res = set_charge_state(
        State(station.clone()),
        Query(SideQuery { side: None }),
        Json(ChargeActionPayload {
            action: "authorize".to_string(),
        }),
    )
    .await
    .into_response();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(
        rx.recv().await.unwrap(),
        Command::SetChargeAuthorization(true)
    );

    // 6. Action stop_session / start_session -> sends SetStartButton(false / true)
    let res = set_charge_state(
        State(station.clone()),
        Query(SideQuery { side: None }),
        Json(ChargeActionPayload {
            action: "stop_session".to_string(),
        }),
    )
    .await
    .into_response();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(rx.recv().await.unwrap(), Command::SetStartButton(false));

    let res = set_charge_state(
        State(station.clone()),
        Query(SideQuery { side: None }),
        Json(ChargeActionPayload {
            action: "start_session".to_string(),
        }),
    )
    .await
    .into_response();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(rx.recv().await.unwrap(), Command::SetStartButton(true));

    // 7. Hardware socket / override / unlock / sleep actions
    let extra_cases = [
        ("enable_type2", Command::AuthorizeType2(true)),
        ("disable_type2", Command::AuthorizeType2(false)),
        ("enable_domestic", Command::AuthorizeDomestic(true)),
        ("disable_domestic", Command::AuthorizeDomestic(false)),
        ("force_type2", Command::ForceType2(true)),
        ("unforce_type2", Command::ForceType2(false)),
        ("force_domestic", Command::ForceDomestic(true)),
        ("unforce_domestic", Command::ForceDomestic(false)),
        ("enable_derogation", Command::SetDerogation(true)),
        ("disable_derogation", Command::SetDerogation(false)),
        ("unlock", Command::Unlock),
        ("sleep", Command::SetSleep(true)),
        ("wake", Command::SetSleep(false)),
    ];
    for (action_name, expected_cmd) in extra_cases {
        let res = set_charge_state(
            State(station.clone()),
            Query(SideQuery { side: None }),
            Json(ChargeActionPayload {
                action: action_name.to_string(),
            }),
        )
        .await
        .into_response();
        assert_eq!(res.status(), StatusCode::OK, "action {}", action_name);
        assert_eq!(
            rx.recv().await.unwrap(),
            expected_cmd,
            "action {}",
            action_name
        );
    }

    // 8. Action disable while local_override is active -> 200 OK ignored, no serial command sent
    point1.driver.update_both(|raw, usb| {
        usb.status = SerialStatus::UsbConnected;
        raw.state = Some("D".to_string());
        raw.fm2 = Some(true);
        raw.em = Some("XX1".to_string());
    });
    point1.set_local_override_disable_lock_secs(30);
    let res = set_charge_state(
        State(station.clone()),
        Query(SideQuery { side: None }),
        Json(ChargeActionPayload {
            action: "disable".to_string(),
        }),
    )
    .await
    .into_response();
    assert_eq!(res.status(), StatusCode::OK);
    let body = axum::body::to_bytes(res.into_body(), usize::MAX)
        .await
        .unwrap();
    let json_val: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json_val["status"], "ignored");
    assert_eq!(json_val["reason"], "local_override_active");
    assert_eq!(json_val["local_override"], true);
    assert!(rx.try_recv().is_err());

    // 9. Setting lock to 0 allows disable and clears local_override
    point1.set_local_override_disable_lock_secs(0);
    let res = set_charge_state(
        State(station.clone()),
        Query(SideQuery { side: None }),
        Json(ChargeActionPayload {
            action: "disable".to_string(),
        }),
    )
    .await
    .into_response();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(rx.recv().await.unwrap(), Command::SetDerogation(false));
    assert_eq!(rx.recv().await.unwrap(), Command::SetExternalSignal(true));
    assert!(!point1.to_connector_data().status.local_override);

    // 10. CAU actions (suspend / authorize) are rejected with 400 when TIC is active
    point1.driver.update_raw(|raw| {
        raw.tic_test_b = Some("9600".to_string());
    });
    for cau_action in ["suspend", "authorize"] {
        let res = set_charge_state(
            State(station.clone()),
            Query(SideQuery { side: None }),
            Json(ChargeActionPayload {
                action: cau_action.to_string(),
            }),
        )
        .await
        .into_response();
        assert_eq!(
            res.status(),
            StatusCode::BAD_REQUEST,
            "action {}",
            cau_action
        );
        let body = axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap();
        let json_val: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json_val["error"], "not supported while TIC active");
        assert!(rx.try_recv().is_err());
    }
}

#[tokio::test]
async fn test_current_limit_endpoints_and_guards() {
    let (station, point1, mut rx) = make_test_station();

    // 1. USB disconnected -> 503
    {
        let mut tel = point1.telemetry.lock().unwrap();
        tel.serial.status = SerialStatus::UsbDisconnected;
    }
    let res = set_current(
        State(station.clone()),
        axum::extract::Path(16.0),
        Query(SideQuery { side: None }),
    )
    .await
    .into_response();
    assert_eq!(res.status(), StatusCode::SERVICE_UNAVAILABLE);

    // Reconnect USB
    {
        let mut tel = point1.telemetry.lock().unwrap();
        tel.serial.status = SerialStatus::UsbConnected;
        tel.greenup_state = "A".to_string();
    }

    // 2. Out of bounds current (< 7 or > 32) -> 400
    let res_low = set_current(
        State(station.clone()),
        axum::extract::Path(6.0),
        Query(SideQuery { side: None }),
    )
    .await
    .into_response();
    assert_eq!(res_low.status(), StatusCode::BAD_REQUEST);

    let res_high = set_current(
        State(station.clone()),
        axum::extract::Path(33.0),
        Query(SideQuery { side: None }),
    )
    .await
    .into_response();
    assert_eq!(res_high.status(), StatusCode::BAD_REQUEST);

    // 3. Valid current limit in State A -> 200 OK, sends ONLY SetDirectCurrentLimit(24) (CC:24)
    let res = set_current(
        State(station.clone()),
        axum::extract::Path(24.0),
        Query(SideQuery { side: None }),
    )
    .await
    .into_response();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(rx.recv().await.unwrap(), Command::SetDirectCurrentLimit(24));
    assert!(rx.try_recv().is_err());

    // 4. Valid current limit in State C -> sends ONLY SetDirectCurrentLimit(16) (CC:16)
    {
        let mut tel = point1.telemetry.lock().unwrap();
        tel.greenup_state = "C".to_string();
    }
    let res = set_current(
        State(station.clone()),
        axum::extract::Path(16.0),
        Query(SideQuery { side: None }),
    )
    .await
    .into_response();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(rx.recv().await.unwrap(), Command::SetDirectCurrentLimit(16));
    assert!(rx.try_recv().is_err());

    // 5. Decimal inputs with round()
    // 16.7 -> rounded to 17
    let res_round_up = set_current(
        State(station.clone()),
        axum::extract::Path(16.7),
        Query(SideQuery { side: None }),
    )
    .await
    .into_response();
    assert_eq!(res_round_up.status(), StatusCode::OK);
    assert_eq!(rx.recv().await.unwrap(), Command::SetDirectCurrentLimit(17));

    // 16.2 -> rounded to 16
    let res_round_down = set_current(
        State(station.clone()),
        axum::extract::Path(16.2),
        Query(SideQuery { side: None }),
    )
    .await
    .into_response();
    assert_eq!(res_round_down.status(), StatusCode::OK);
    assert_eq!(rx.recv().await.unwrap(), Command::SetDirectCurrentLimit(16));

    // Bounds testing with decimals: 6.6 -> rounds to 7 (valid)
    let res_bound_ok = set_current(
        State(station.clone()),
        axum::extract::Path(6.6),
        Query(SideQuery { side: None }),
    )
    .await
    .into_response();
    assert_eq!(res_bound_ok.status(), StatusCode::OK);
    assert_eq!(rx.recv().await.unwrap(), Command::SetDirectCurrentLimit(7));

    // 6.4 -> rounds to 6 (out of bounds -> 400)
    let res_bound_nok = set_current(
        State(station.clone()),
        axum::extract::Path(6.4),
        Query(SideQuery { side: None }),
    )
    .await
    .into_response();
    assert_eq!(res_bound_nok.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn test_bluetooth_endpoint() {
    let (station, point1, mut rx) = make_test_station();

    // 1. Disconnected -> 503
    {
        let mut tel = point1.telemetry.lock().unwrap();
        tel.serial.status = SerialStatus::UsbDisconnected;
    }
    let res = set_bluetooth(
        State(station.clone()),
        Query(SideQuery { side: None }),
        Json(BluetoothPayload { enabled: true }),
    )
    .await
    .into_response();
    assert_eq!(res.status(), StatusCode::SERVICE_UNAVAILABLE);

    // Reconnect
    {
        let mut tel = point1.telemetry.lock().unwrap();
        tel.serial.status = SerialStatus::UsbConnected;
    }

    // 2. Enable Bluetooth -> 200 OK, sends SetBluetooth(true)
    let res = set_bluetooth(
        State(station.clone()),
        Query(SideQuery { side: None }),
        Json(BluetoothPayload { enabled: true }),
    )
    .await
    .into_response();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(rx.recv().await.unwrap(), Command::SetBluetooth(true));

    // 3. Disable Bluetooth -> 200 OK, sends SetBluetooth(false)
    let res = set_bluetooth(
        State(station.clone()),
        Query(SideQuery { side: None }),
        Json(BluetoothPayload { enabled: false }),
    )
    .await
    .into_response();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(rx.recv().await.unwrap(), Command::SetBluetooth(false));
}

#[tokio::test]
async fn test_init_and_reset_endpoints() {
    let (station, point1, mut rx) = make_test_station();

    // 1. Disconnected -> 503
    {
        let mut tel = point1.telemetry.lock().unwrap();
        tel.serial.status = SerialStatus::UsbDisconnected;
    }
    let res_init = init_sequence(State(station.clone()), Query(SideQuery { side: None }))
        .await
        .into_response();
    assert_eq!(res_init.status(), StatusCode::SERVICE_UNAVAILABLE);
    let res_reset = reset_board(State(station.clone()), Query(SideQuery { side: None }))
        .await
        .into_response();
    assert_eq!(res_reset.status(), StatusCode::SERVICE_UNAVAILABLE);

    // Reconnect
    {
        let mut tel = point1.telemetry.lock().unwrap();
        tel.serial.status = SerialStatus::UsbConnected;
    }

    // 2. Init -> 200 OK
    let res_init = init_sequence(State(station.clone()), Query(SideQuery { side: None }))
        .await
        .into_response();
    assert_eq!(res_init.status(), StatusCode::OK);

    // 3. Reset -> 200 OK, sends Command::Reset
    let res_reset = reset_board(State(station.clone()), Query(SideQuery { side: None }))
        .await
        .into_response();
    assert_eq!(res_reset.status(), StatusCode::OK);
    assert_eq!(rx.recv().await.unwrap(), Command::Reset);
}

#[tokio::test]
async fn test_raw_command_endpoint() {
    let (station, point1, mut rx) = make_test_station();

    // 1. Disconnected -> 503
    {
        let mut tel = point1.telemetry.lock().unwrap();
        tel.serial.status = SerialStatus::UsbDisconnected;
    }
    let res = send_raw_command(
        State(station.clone()),
        Query(SideQuery { side: None }),
        "State?".to_string(),
    )
    .await
    .into_response();
    assert_eq!(res.status(), StatusCode::SERVICE_UNAVAILABLE);

    // Reconnect
    {
        let mut tel = point1.telemetry.lock().unwrap();
        tel.serial.status = SerialStatus::UsbConnected;
    }

    // 2. Invalid format -> 400
    let res_bad = send_raw_command(
        State(station.clone()),
        Query(SideQuery { side: None }),
        "cmd with space".to_string(),
    )
    .await
    .into_response();
    assert_eq!(res_bad.status(), StatusCode::BAD_REQUEST);

    // 3. Valid command -> 200 OK, sends Raw
    let res_ok = send_raw_command(
        State(station.clone()),
        Query(SideQuery { side: None }),
        "State?".to_string(),
    )
    .await
    .into_response();
    assert_eq!(res_ok.status(), StatusCode::OK);
    assert_eq!(rx.recv().await.unwrap(), Command::Raw("State?".to_string()));
}

#[tokio::test]
async fn test_logs_and_level_endpoints() {
    // 1. GET /api/logs
    let res_logs = get_logs().await.into_response();
    assert_eq!(res_logs.status(), StatusCode::OK);

    // 2. GET /api/logs/level
    let res_level = get_log_level_handler().await.into_response();
    assert_eq!(res_level.status(), StatusCode::OK);

    // 3. POST /api/logs/level (valid)
    let res_set_debug = set_log_level_handler(Json(LogLevelPayload {
        level: "DEBUG".to_string(),
    }))
    .await
    .into_response();
    assert_eq!(res_set_debug.status(), StatusCode::OK);

    // 4. POST /api/logs/level (invalid)
    let res_set_bad = set_log_level_handler(Json(LogLevelPayload {
        level: "INVALID_LEVEL_123".to_string(),
    }))
    .await
    .into_response();
    assert_eq!(res_set_bad.status(), StatusCode::BAD_REQUEST);

    // 5. GET /api/logs/export
    let res_export = export_logs().await.into_response();
    assert_eq!(res_export.status(), StatusCode::OK);
}

#[tokio::test]
async fn test_sessions_endpoints() {
    let (station, _p1, _rx) = make_test_station();

    // 1. GET /api/sessions -> 200 OK
    let res_sessions =
        list_sessions_handler(State(station.clone()), Query(SideQuery { side: None }))
            .await
            .into_response();
    assert_eq!(res_sessions.status(), StatusCode::OK);

    // 2. DELETE /api/sessions/active -> 409 Conflict (cannot delete active session)
    let res_del_active =
        delete_session_handler(State(station.clone()), Path("active".to_string())).await;
    assert!(res_del_active.is_err());
    assert_eq!(res_del_active.unwrap_err().0, StatusCode::CONFLICT);

    // 3. DELETE /api/sessions/non_existent -> 404 Not Found
    let res_del_unknown = delete_session_handler(
        State(station.clone()),
        Path("non_existent_session_id_404".to_string()),
    )
    .await;
    assert!(res_del_unknown.is_err());
    assert_eq!(res_del_unknown.unwrap_err().0, StatusCode::NOT_FOUND);

    // 4. GET /api/sessions/:id/export with invalid format -> 400 Bad Request
    let res_export_bad = export_session_handler(
        State(station.clone()),
        Path("some_session".to_string()),
        Query(ExportSessionQuery {
            format: Some("invalid_format".to_string()),
        }),
    )
    .await;
    assert!(res_export_bad.is_err());
    assert_eq!(res_export_bad.unwrap_err().0, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn test_kiosk_mode_vs_standard_router() {
    use axum::body::Body;
    use tower::ServiceExt;

    let (station, _p1, _rx) = make_test_station();

    // 1. Standard Mode (kiosk_mode = false) with token
    let strict_config = HttpConfig {
        bind: "0.0.0.0:8080".to_string(),
        api_token: Some("secret_pass_123".to_string()),
        kiosk_mode: false,
    };
    let app_strict = build_router(station.clone(), strict_config);

    // GET /api/state without token -> 401 Unauthorized
    let res = app_strict
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .uri("/api/state")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    // GET /api/auth/status without token -> 200 OK (public endpoint)
    let res = app_strict
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .uri("/api/auth/status")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    // GET /api/state WITH Bearer token -> 200 OK
    let res = app_strict
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .uri("/api/state")
                .header("Authorization", "Bearer secret_pass_123")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    // 2. Kiosk Mode (kiosk_mode = true) with token
    let kiosk_config = HttpConfig {
        bind: "0.0.0.0:8080".to_string(),
        api_token: Some("secret_pass_123".to_string()),
        kiosk_mode: true,
    };
    let app_kiosk = build_router(station.clone(), kiosk_config);

    // GET /api/state without token -> 200 OK in Kiosk mode!
    let res = app_kiosk
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .uri("/api/state")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    // GET /api/station without token -> 200 OK in Kiosk mode!
    let res = app_kiosk
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .uri("/api/station")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    // GET /api/logs without token -> 200 OK in Kiosk mode!
    let res = app_kiosk
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .uri("/api/logs")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    // GET /api/sessions/2026-11-02_12-00-00_point1/export without token -> reaches handler (404 Not Found, NOT 401)
    let res = app_kiosk
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .uri("/api/sessions/2026-11-02_12-00-00_point1/export?format=csv")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NOT_FOUND);

    // DELETE /api/sessions/2026-11-02_12-00-00_point1 without token -> 401 Unauthorized!
    let res = app_kiosk
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .method("DELETE")
                .uri("/api/sessions/2026-11-02_12-00-00_point1")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    // Sensitive GET /api/logs/export without token -> 401 Unauthorized!
    let res = app_kiosk
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .uri("/api/logs/export")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    // Sensitive POST /api/charge without token -> 401 Unauthorized!
    let res = app_kiosk
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .method("POST")
                .uri("/api/charge")
                .header("Content-Type", "application/json")
                .body(Body::from(r#"{"action":"enable"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    // Sensitive POST /api/current/16 without token -> 401 Unauthorized!
    let res = app_kiosk
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .method("POST")
                .uri("/api/current/16")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    // Sensitive POST /api/charge WITH Bearer token -> 200 OK in Kiosk mode!
    let res = app_kiosk
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .method("POST")
                .uri("/api/charge")
                .header("Content-Type", "application/json")
                .header("Authorization", "Bearer secret_pass_123")
                .body(Body::from(r#"{"action":"enable"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
}

#[tokio::test]
async fn test_pwa_assets_are_public() {
    use axum::body::Body;
    use tower::ServiceExt;

    let (station, _p1, _rx) = make_test_station();
    let strict_config = HttpConfig {
        bind: "0.0.0.0:8080".to_string(),
        api_token: Some("secret_pass_123".to_string()),
        kiosk_mode: false,
    };
    let app = build_router(station, strict_config);

    let res = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .uri("/manifest.json")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(
        res.headers().get(axum::http::header::CONTENT_TYPE).unwrap(),
        "application/manifest+json; charset=utf-8"
    );

    for icon_path in [
        "/icons/icon-192.png",
        "/icons/icon-512.png",
        "/icons/apple-touch-icon.png",
    ] {
        let res = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .uri(icon_path)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(
            res.headers().get(axum::http::header::CONTENT_TYPE).unwrap(),
            "image/png"
        );
    }
}

#[tokio::test]
async fn test_console_refresh_button_assets_and_logs_endpoint() {
    use axum::body::Body;
    use tower::ServiceExt;

    let (station, _point1, _rx) = make_test_station();
    let app = build_router(station, HttpConfig::default());

    let html_res = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .uri("/")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(html_res.status(), StatusCode::OK);
    let html = String::from_utf8(
        axum::body::to_bytes(html_res.into_body(), usize::MAX)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    let idx_refresh = html
        .find("id=\"btnConsoleRefresh\"")
        .expect("btnConsoleRefresh present");
    let idx_copy = html
        .find("id=\"btnConsoleCopy\"")
        .expect("btnConsoleCopy present");
    assert!(
        idx_refresh < idx_copy,
        "btnConsoleRefresh must appear to the left of btnConsoleCopy"
    );
    assert!(html.contains("id=\"lblSliderMin\""));
    assert!(html.contains("id=\"lblSliderMax\""));

    let controls_res = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .uri("/js/controls.js")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(controls_res.status(), StatusCode::OK);
    let controls_js = String::from_utf8(
        axum::body::to_bytes(controls_res.into_body(), usize::MAX)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    assert!(controls_js.contains("updateSliderBounds"));

    let js_res = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .uri("/js/console.js")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(js_res.status(), StatusCode::OK);
    let js = String::from_utf8(
        axum::body::to_bytes(js_res.into_body(), usize::MAX)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    assert!(js.contains("refreshConsoleLogs"));
    assert!(js.contains("btnConsoleRefresh"));

    for path in ["/locales/fr.json", "/locales/en.json"] {
        let loc_res = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .uri(path)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(loc_res.status(), StatusCode::OK);
        let loc: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(loc_res.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        assert!(
            loc["console"]["refresh_title"].is_string(),
            "missing console.refresh_title in {}",
            path
        );
    }

    let logs_res = app
        .oneshot(
            axum::http::Request::builder()
                .uri("/api/logs")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(logs_res.status(), StatusCode::OK);
    let logs: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(logs_res.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap();
    assert!(logs.is_array());
}

#[tokio::test]
async fn test_set_lifetime_energy_rest_endpoint() {
    let (station, point1, _rx) = make_test_station();
    // Simulate sniffer mode + disconnected USB: software-only counter update must still succeed
    point1
        .sniffer_mode
        .store(true, std::sync::atomic::Ordering::Relaxed);
    point1.telemetry.lock().unwrap().serial.status = SerialStatus::UsbDisconnected;

    // 1. Set using kWh
    let res = set_lifetime_energy(
        State(station.clone()),
        Query(SideQuery { side: None }),
        Json(SetLifetimeEnergyPayload {
            energy_kwh: Some(142.85),
            energy_wh: None,
            force: false,
        }),
    )
    .await
    .into_response();
    assert_eq!(res.status(), StatusCode::OK);
    let body: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(body["lifetime_energy_kwh"], 142.85);
    assert_eq!(body["lifetime_energy_wh"], 142850.0);
    assert_eq!(body["side"], 1);

    // 2. Reject decrease without force=true -> 409 Conflict
    let res_dec = set_lifetime_energy(
        State(station.clone()),
        Query(SideQuery { side: Some(1) }),
        Json(SetLifetimeEnergyPayload {
            energy_kwh: Some(100.0),
            energy_wh: None,
            force: false,
        }),
    )
    .await
    .into_response();
    assert_eq!(res_dec.status(), StatusCode::CONFLICT);

    // 3. Allow decrease using Wh + force=true -> 200 OK
    let res_force = set_lifetime_energy(
        State(station.clone()),
        Query(SideQuery { side: Some(1) }),
        Json(SetLifetimeEnergyPayload {
            energy_kwh: None,
            energy_wh: Some(50000.0),
            force: true,
        }),
    )
    .await
    .into_response();
    assert_eq!(res_force.status(), StatusCode::OK);
    assert_eq!(point1.telemetry.lock().unwrap().lifetime_energy_wh, 50000.0);

    // 4. Reject ambiguous or missing unit fields -> 400 Bad Request
    let res_both = set_lifetime_energy(
        State(station.clone()),
        Query(SideQuery { side: None }),
        Json(SetLifetimeEnergyPayload {
            energy_kwh: Some(1.0),
            energy_wh: Some(1000.0),
            force: false,
        }),
    )
    .await
    .into_response();
    assert_eq!(res_both.status(), StatusCode::BAD_REQUEST);

    let res_none = set_lifetime_energy(
        State(station.clone()),
        Query(SideQuery { side: None }),
        Json(SetLifetimeEnergyPayload {
            energy_kwh: None,
            energy_wh: None,
            force: false,
        }),
    )
    .await
    .into_response();
    assert_eq!(res_none.status(), StatusCode::BAD_REQUEST);

    // 5. Reject side=2 on single-point station -> 404 Not Found
    let res_side2 = set_lifetime_energy(
        State(station.clone()),
        Query(SideQuery { side: Some(2) }),
        Json(SetLifetimeEnergyPayload {
            energy_kwh: Some(10.0),
            energy_wh: None,
            force: false,
        }),
    )
    .await
    .into_response();
    assert_eq!(res_side2.status(), StatusCode::NOT_FOUND);

    // 6. Kiosk mode must reject POST /api/meter/lifetime-energy without token
    assert!(!crate::auth::is_kiosk_permitted(
        &axum::http::Method::POST,
        "/api/meter/lifetime-energy"
    ));
}
