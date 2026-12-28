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
    assert_eq!(stock.handle_command("About?"), vec!["Default:About?"]);
    assert_eq!(stock.handle_command("TICMode?"), vec!["Default:TICMode?"]);
    assert_eq!(stock.handle_command("TICInfo?"), vec!["Default:TICInfo?"]);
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
    eng.advance(Duration::from_secs(3));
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
    assert_eq!(eng.handle_command("UpdateAuth:12345"), vec!["UpdateCodeOK"]);
    assert_eq!(eng.handle_command("UpdateAuth:123"), vec!["UpdateCodeNOK"]);
}

#[test]
fn test_c4_tic_info_reports_meter_phases_not_station_phases() {
    // 1. Single-phase station (058001) connected to a 3-phase Linky meter (Standard)
    let mut mono_station = new_custom_engine("058001");
    mono_station.set_tic_grid(TicGridInput {
        feed_mode: TicFeedMode::Standard9600,
        pref_kva: 18,
        urms: [226, 238, 231],
        irms: [6, 4, 2],
        irms1: 6,
        sinsts: [1356, 952, 462],
        is_hc: true,
        ..Default::default()
    });
    mono_station.advance(Duration::from_secs(1));
    let info_mono = mono_station.handle_command("TICInfo?");
    assert!(
        info_mono[0].contains("URMS1:226;URMS2:238;URMS3:231"),
        "Mono station on 3P Linky must expose URMS2/URMS3, got: {}",
        info_mono[0]
    );
    assert!(info_mono[0].contains("IRMS1:6;IRMS2:4;IRMS3:2"));
    assert!(info_mono[0].contains("SINSTS1:1356;SINSTS2:952;SINSTS3:462"));

    // 2. Three-phase station (058002) connected to a 1-phase Linky meter (Historic)
    let mut tri_station = new_custom_engine("058002");
    tri_station.set_tic_grid(TicGridInput {
        feed_mode: TicFeedMode::Historic1200,
        isousc: 45,
        iinst: [12, 0, 0],
        is_hc: true,
        ..Default::default()
    });
    tri_station.advance(Duration::from_secs(1));
    let info_tri = tri_station.handle_command("TICInfo?");
    assert!(
        info_tri[0].contains("IINST:12;ISOUSC:45") && !info_tri[0].contains("IINST2:"),
        "3P station on 1P Linky must NOT invent IINST2/IINST3, got: {}",
        info_tri[0]
    );

    // 3. Explicit three_phase_meter override forces 3P registers even at 0 A
    mono_station.set_tic_grid(TicGridInput {
        feed_mode: TicFeedMode::Standard9600,
        pref_kva: 18,
        urms: [230, 231, 229],
        irms: [0, 0, 0],
        irms1: 0,
        sinsts: [0, 0, 0],
        three_phase_meter: Some(true),
        is_hc: true,
        ..Default::default()
    });
    let info_forced = mono_station.handle_command("TICInfo?");
    assert!(info_forced[0].contains("URMS1:230;URMS2:231;URMS3:229"));
}

#[test]
fn test_m6_custom_update_auth_requires_strict_5_digits() {
    let mut eng = new_custom_engine("058001");
    // 4-digit code must be rejected with UpdateCodeNOK (no CRC16 fallback)
    assert_eq!(eng.handle_command("UpdateAuth:1234"), vec!["UpdateCodeNOK"]);
    assert!(!eng.board.update_auth_armed);
    // Exact CRC16 formatted as 4 digits (if < 10000) or non-digit 5 chars also rejected
    assert_eq!(
        eng.handle_command("UpdateAuth:1234a"),
        vec!["UpdateCodeNOK"]
    );
    // Any 5 ASCII digits succeeds
    assert_eq!(eng.handle_command("UpdateAuth:12345"), vec!["UpdateCodeOK"]);
    assert!(eng.board.update_auth_armed);
}

#[test]
fn test_v00_11_91_rejects_v00_11_92_eeprom_commands() {
    let mut eng = new_custom_engine("058001");
    assert_eq!(
        eng.handle_command("SoftwareVersion?"),
        vec!["SoftwareVersion:V00.11.91"]
    );
    assert_eq!(
        eng.handle_command("SessionCount?"),
        vec!["Default:SessionCount?"]
    );
    assert_eq!(
        eng.handle_command("TotalEnergy?"),
        vec!["Default:TotalEnergy?"]
    );
}

#[test]
fn test_v00_11_92_eeprom_counters_and_30s_tic_loss_expiry() {
    use greenup_simulator::profile::FirmwareProfile;

    let mut eng = AtmegaEngine::new(
        EngineConfig::for_reference("058001", 1)
            .with_firmware_profile(FirmwareProfile::CustomV00_11_92)
            .with_initial_eeprom_counters(42, 123_456)
            .with_deterministic_noise(false),
    );
    eng.boot();
    eng.handle_command("RaspberryPiModeOK");

    assert_eq!(
        eng.handle_command("SoftwareVersion?"),
        vec!["SoftwareVersion:V00.11.92"]
    );
    assert!(eng.handle_command("About?")[0].starts_with("About:Custom FW patch V00.11.92"));
    assert_eq!(eng.handle_command("SessionCount?"), vec!["SessionCount:42"]);
    assert_eq!(
        eng.handle_command("TotalEnergy?"),
        vec!["TotalEnergy:123456"]
    );

    // Plugging an EV transitions A -> B and increments EEPROM session_count
    eng.event_plug();
    eng.advance(Duration::from_secs(1));
    assert_eq!(eng.handle_command("SessionCount?"), vec!["SessionCount:43"]);
    eng.event_unplug();
    eng.advance(Duration::from_secs(1));

    // Inject active TIC feed -> TICInfo? returns STANDARD
    eng.set_tic_grid(TicGridInput {
        feed_mode: TicFeedMode::Standard9600,
        pref_kva: 9,
        urms: [231, 230, 230],
        irms: [5, 0, 0],
        irms1: 5,
        sinsts: [1155, 0, 0],
        is_hc: true,
        ..Default::default()
    });
    eng.advance(Duration::from_secs(1));
    assert!(eng.handle_command("TICInfo?")[0].starts_with("TICInfo:STANDARD;"));
    assert!(eng.board.tic.frame_seen);
    assert!(eng.board.tic.data_valid);

    // Disconnect TIC feed: for < 30s, cached TICInfo? remains valid
    eng.set_tic_grid(TicGridInput {
        feed_mode: TicFeedMode::Absent,
        ..Default::default()
    });
    eng.advance(Duration::from_secs(20));
    assert!(eng.handle_command("TICInfo?")[0].starts_with("TICInfo:STANDARD;"));

    // Past 30s without valid TIC frames -> TICInfo:AUCUN, while frame_seen stays true
    eng.advance(Duration::from_secs(12));
    assert_eq!(eng.handle_command("TICInfo?"), vec!["TICInfo:AUCUN"]);
    assert!(!eng.board.tic.data_valid);
    assert!(eng.board.tic.frame_seen);
}
