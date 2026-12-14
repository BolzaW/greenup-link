use greenup_simulator::engine::{AtmegaEngine, EngineConfig};
use greenup_simulator::tic::{TicFeedMode, TicGridInput};
use std::time::Duration;

fn new_custom_engine(reference: &str) -> AtmegaEngine {
    let mut eng = AtmegaEngine::new(
        EngineConfig::for_reference(reference, 1)
            .with_custom_firmware(true)
            .with_deterministic_noise(false),
    );
    eng.boot();
    eng.handle_command("RaspberryPiModeOK");
    eng
}

#[test]
fn test_custom_fw_identification_and_stock_isolation() {
    // Custom FW active -> SoftwareVersion:V00.11.91 and About? supported
    let mut custom = new_custom_engine("058001");
    assert_eq!(
        custom.handle_command("SoftwareVersion?"),
        vec!["SoftwareVersion:V00.11.91"]
    );
    let about = custom.handle_command("About?");
    assert_eq!(about.len(), 1);
    assert!(about[0].starts_with("About:Custom FW patch V00.11.91"));

    // Stock FW -> About?, TICMode?, TICInfo? rejected with Default:
    let mut stock = AtmegaEngine::new(
        EngineConfig::for_reference("058001", 1)
            .with_custom_firmware(false)
            .with_deterministic_noise(false),
    );
    stock.boot();
    stock.handle_command("RaspberryPiModeOK");
    assert_eq!(
        stock.handle_command("SoftwareVersion?"),
        vec!["SoftwareVersion:V01.19.02"]
    );
    assert_eq!(stock.handle_command("About?"), vec!["Default:About"]);
    assert_eq!(stock.handle_command("TICMode?"), vec!["Default:TICMode"]);
    assert_eq!(stock.handle_command("TICInfo?"), vec!["Default:TICInfo"]);
    assert_eq!(stock.handle_command("TICMode:1"), vec!["Default:TICMode:1"]);
}

#[test]
fn test_custom_fw_float_current_and_6a_floor_triphase() {
    // 3-phase station: custom FW allows 6.0A floor & 0.1A resolution without false overcurrent
    let mut eng = new_custom_engine("058002");

    assert_eq!(eng.handle_command("CC:8.7"), vec!["CC:08.7"]);
    assert_eq!(eng.handle_command("CC:06,5"), vec!["CC:06.5"]);
    assert_eq!(eng.handle_command("CC:6.0"), vec!["CC:06"]);
    assert_eq!(eng.handle_command("CC:99"), vec!["CC:NOK"]);
    assert_eq!(eng.handle_command("CC:abc"), vec!["CC:NOK"]);

    // Start charge at 6.0A on 3-phase: no false overcurrent after 12s!
    eng.handle_command("CC:06.0");
    eng.event_plug();
    eng.advance(Duration::from_secs(5));
    eng.event_charge();
    assert_eq!(eng.state.state, 'E');

    let f_run = eng.advance(Duration::from_secs(12));
    assert!(!f_run.contains(&"E:0010".to_string()));
    assert_eq!(eng.state.state, 'E');
    assert!((eng.state.measured_current - 6.0).abs() <= 0.3);

    // Modulate to 12.4A during active charge
    assert_eq!(eng.handle_command("CC:12.4"), vec!["CC:12.4"]);
    assert_eq!(eng.handle_command("CC?"), vec!["CC:12.4"]);
    eng.advance(Duration::from_secs(3));
    assert!((eng.state.measured_current - 12.4).abs() <= 0.3);
}

#[test]
fn test_custom_fw_tic_modes_and_tic_info_telemetry() {
    let mut eng = new_custom_engine("058001");
    assert_eq!(eng.handle_command("TICMode?"), vec!["TICMode:1"]);
    assert_eq!(eng.handle_command("TICInfo?"), vec!["TICInfo:AUCUN"]);

    eng.set_tic_grid(TicGridInput {
        feed_mode: TicFeedMode::Standard9600,
        pref_kva: 9,
        urms: [230, 230, 230],
        irms: [42, 0, 0],
        irms1: 42,
        sinsts: [9660, 0, 0],
        is_hc: false,
        east: Some(123456),
        ntarf: Some(2),
        stge: Some("003AC401".to_string()),
        ltarf: Some("HEURE PLEINE".to_string()),
        ..Default::default()
    });
    eng.advance(Duration::from_secs(1));

    // Standard mono signed calculation clamps to 0 instead of u8 wraparound!
    assert_eq!(eng.board.tic.cc_tic, 0);

    let info = eng.handle_command("TICInfo?");
    assert_eq!(info.len(), 1);
    assert!(info[0].starts_with("TICInfo:STANDARD;URMS1:230;IRMS1:42;PREF:9;SINSTS:9660;"));
    assert!(info[0].contains("LTARF:HEURE PLEINE"));

    // TICMode:4 (TelemetryOnly): disables shedding (CCTIC=63) and HC blocking, keeps TICInfo?
    assert_eq!(eng.handle_command("TICMode:4"), vec!["TICMode:4"]);
    assert_eq!(eng.board.tic.cc_tic, 63);
    assert!(eng.board.tic.tic_is_hc);
    assert!(eng.handle_command("TICInfo?")[0].starts_with("TICInfo:STANDARD"));

    // TICMode:0 (Disabled): clears TICInfo? to AUCUN
    assert_eq!(eng.handle_command("TICMode:0"), vec!["TICMode:0"]);
    assert_eq!(eng.handle_command("TICInfo?"), vec!["TICInfo:AUCUN"]);

    // Invalid TICMode rejected
    assert_eq!(eng.handle_command("TICMode:9"), vec!["TICMode:NOK"]);
}

#[test]
fn test_custom_fw_update_auth_5_digits() {
    let mut eng = new_custom_engine("058001");
    assert_eq!(
        eng.handle_command("UpdateAuth:12345"),
        vec!["UpdateCodeOK"]
    );
    assert_eq!(
        eng.handle_command("UpdateAuth:123"),
        vec!["UpdateCodeNOK"]
    );
}
