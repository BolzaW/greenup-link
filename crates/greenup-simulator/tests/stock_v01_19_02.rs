use greenup_simulator::engine::{AtmegaEngine, EngineConfig};
use greenup_simulator::physics::CpLevel;
use greenup_simulator::protocol::compute_update_auth_code;
use greenup_simulator::tic::{TicFeedMode, TicGridInput};
use std::time::Duration;

fn new_stock_engine(reference: &str, side: u8) -> AtmegaEngine {
    let mut eng = AtmegaEngine::new(
        EngineConfig::for_reference(reference, side).with_deterministic_noise(false),
    );
    eng.boot();
    eng.handle_command("RaspberryPiModeOK");
    eng
}

#[test]
fn test_all_startup_queries_supported_without_default() {
    let mut eng = new_stock_engine("058004", 1);
    let queries = [
        "Side?",
        "Reference?",
        "SoftwareVersion?",
        "HardwareVersion?",
        "SerialNumber?",
        "WeekYearProduction?",
        "MacAdr?",
        "KitCom?",
        "Initialized?",
        "BT?",
        "State?",
        "E?",
        "CP?",
        "PP?",
        "CCCa?",
        "CCI?",
        "FCS?",
        "DOM?",
        "SB?",
        "CC?",
        "CCS?",
        "CCEl?",
        "CCCo?",
        "CCTIC?",
        "CCBLES?",
        "CCBLESh?",
        "CCSL1?",
        "CCSL2?",
        "CCSL3?",
        "CCSL4?",
        "T2C?",
        "2PC?",
        "T2F?",
        "2PF?",
        "FM?",
        "FM2?",
        "D?",
        "PA?",
        "PAFC?",
        "Dec?",
        "Slp?",
        "ModbusAddr?",
        "ModbusEMA?",
        "ModbusDLMA?",
        "ModbusP?",
        "ModbusB?",
        "ModbusSB?",
        "RFIDE?",
        "RFIDUM?",
        "RFIDA?",
        "OCPPPS?",
    ];

    for q in queries {
        let resp = eng.handle_command(q);
        assert!(
            !resp.is_empty(),
            "Query {} returned empty response",
            q
        );
        assert!(
            !resp.iter().any(|r| r.starts_with("Default:")),
            "Query {} returned Default: {:?}",
            q,
            resp
        );
    }

    // Calendar? and calendar? return 8-line ASCII table
    assert_eq!(eng.handle_command("Calendar?").len(), 8);
    assert_eq!(eng.handle_command("calendar?").len(), 8);

    // EM? returns 3 lines
    let em = eng.handle_command("EM?");
    assert_eq!(em.len(), 3);
    assert!(em[0].starts_with("EM:") && em[1].starts_with("EM:") && em[2].starts_with("EM:"));
}

#[test]
fn test_dip_switches_and_current_step_tables() {
    let mut cfg = EngineConfig::for_reference("058001", 1).with_deterministic_noise(false);
    cfg.dip_switches = [true, false, false, false]; // DIP1=1, DIP2=0 -> 25A mono extended
    let mut eng = AtmegaEngine::new(cfg);
    assert_eq!(
        eng.handle_command("RaspberryPiModeOK"),
        vec!["DIP1:1", "DIP2:0", "DIP3:0", "DIP4:0", "Initialized:0"]
    );
    assert_eq!(eng.handle_command("CCS?"), vec!["CCS:25"]);
    assert_eq!(eng.handle_command("CCSL1?"), vec!["CCSL1:25"]);
    assert_eq!(eng.handle_command("CCSL2?"), vec!["CCSL2:20"]);
    assert_eq!(eng.handle_command("CCSL3?"), vec!["CCSL3:16"]);
    assert_eq!(eng.handle_command("CCSL4?"), vec!["CCSL4:12"]);
}

#[test]
fn test_domestic_schuko_cycle_and_t2s_preemption() {
    let mut eng = new_stock_engine("058004", 1);
    assert_eq!(eng.handle_command("DOM?"), vec!["DOM:0"]);

    let f_dom = eng.event_dom_plug(true);
    assert!(f_dom.contains(&"Start".to_string()));
    assert!(f_dom.contains(&"State:F".to_string()));
    assert_eq!(eng.handle_command("DOM?"), vec!["DOM:1"]);

    // After 4.5s -> State:H (contactor 2 closed)
    let f_h = eng.advance(Duration::from_secs(5));
    assert!(f_h.contains(&"State:H".to_string()));
    assert!(eng.state.contactor_dom_closed);

    // Ticks emit CCI: for domestic load
    let f_run = eng.advance(Duration::from_secs(3));
    assert!(f_run.iter().any(|f| f.starts_with("CCI:")));

    // Type 2 plug-in immediately preempts domestic charge -> State:B
    let f_preempt = eng.event_plug();
    assert!(f_preempt.contains(&"State:B".to_string()));
    assert!(!eng.state.contactor_dom_closed);
}

#[test]
fn test_fm2_conditioning_and_live_d_e_switch() {
    let mut eng = new_stock_engine("058001", 1);
    eng.set_dry_contacts(false, true); // HC open, ON/OFF closed
    assert_eq!(eng.handle_command("FM2:1"), vec!["FM2:1"]);
    assert_eq!(eng.handle_command("FM?"), vec!["FM:2"]);

    eng.event_plug();
    eng.advance(Duration::from_secs(5));
    // Held in State:B because HC is open and DOK not set
    assert_eq!(eng.state.state, 'B');

    // DOK authorizes start -> State:C -> State:D (derogation/conditioning active)
    eng.handle_command("DOK");
    assert_eq!(eng.state.state, 'C');
    let f_d = eng.event_charge();
    assert!(f_d.contains(&"State:D".to_string()));
    assert_eq!(eng.state.state, 'D');

    // Switching FM2:0 during active charge transitions D -> E live
    let f_e = eng.handle_command("FM2:0");
    assert!(f_e.contains(&"State:E".to_string()));
    assert_eq!(eng.state.state, 'E');
}

#[test]
fn test_stock_quirks_single_digit_cc_overcurrent_and_watchdog_reboot() {
    let mut eng = new_stock_engine("058001", 1);
    eng.handle_command("CCEl:20");

    // 1. Single-digit CC:5 is parsed as 00 in stock V01.19.02
    assert_eq!(eng.handle_command("CC:5"), vec!["CC:00"]);

    // 2. Start charge at 20A, then send CC:05 -> PWM stays >= 6A, vehicle draws >= 6A,
    //    threshold 1.2 * 5 = 6.0A triggers E:0010 after 8s -> State:R -> State:X reboot after 5s!
    eng.handle_command("CC:20");
    eng.event_plug();
    eng.advance(Duration::from_secs(5));
    eng.event_charge();
    assert_eq!(eng.state.state, 'E');
    eng.advance(Duration::from_secs(4));

    eng.handle_command("CC:05");
    let f_oc = eng.advance(Duration::from_secs(10));
    assert!(f_oc.contains(&"E:0010".to_string()));
    assert!(f_oc.contains(&"State:R".to_string()));

    // Watchdog reboot after 5s in State:R -> State:X -> E:0000 -> State:A, CCEl preserved in EEPROM!
    let f_reboot = eng.advance(Duration::from_secs(6));
    assert!(f_reboot.contains(&"State:X".to_string()));
    assert!(f_reboot.contains(&"State:A".to_string()));
    eng.handle_command("RaspberryPiModeOK");
    assert_eq!(eng.handle_command("CCEl?"), vec!["CCEl:20"]);
}

#[test]
fn test_stock_tic_detection_and_standard_mono_overflow_quirk() {
    let mut eng = new_stock_engine("058001", 1);
    eng.set_tic_grid(TicGridInput {
        feed_mode: TicFeedMode::Standard9600,
        pref_kva: 9,
        urms: [230, 230, 230],
        irms1: 40, // 9*1000*0.85/230 - 40 = 33.2 - 40 = -6.8 -> wraps in u8!
        is_hc: true,
        ..Default::default()
    });

    let f_tictm = eng.handle_command("TICTM:1");
    assert!(f_tictm.contains(&"TICTM:1".to_string()));
    assert!(f_tictm.contains(&"TICTestC:Init".to_string()));
    assert!(f_tictm.contains(&"TICTestB:9600".to_string()));

    let f_eval = eng.advance(Duration::from_secs(1));
    assert!(f_eval.iter().any(|f| f.starts_with("TICTestC:")));
    // Negative available current wrapped to > 200 in u8 (stock V01.19.02 bug)
    assert!(eng.board.tic.cc_tic > 200);

    eng.handle_command("TICTM:0");
}

#[test]
fn test_faults_and_update_auth_crc() {
    let mut eng = new_stock_engine("058001", 1);

    // UpdateAuth CRC16 check (matches greenup-link compute_board_code / greenup-flash reference)
    eng.board.eeprom.software_version = "V01.18.10".to_string();
    eng.board.eeprom.hardware_version = "V02.01.01".to_string();
    eng.board.eeprom.serial_number = "123456".to_string();
    eng.board.eeprom.reference = "058001".to_string();
    eng.board.eeprom.week_year_production = "12W23".to_string();
    let code = compute_update_auth_code(&eng.board);
    assert_eq!(code, 17806); // CRC16-Modbus("1031530200216002112185081410")
    assert_eq!(
        eng.handle_command(&format!("UpdateAuth:{}", code)),
        vec!["UpdateCodeOK"]
    );
    assert_eq!(
        eng.handle_command("UpdateAuth:00000"),
        vec!["UpdateCodeNOK"]
    );

    // CP 0V -> State:T -> recover
    let f_t = eng.set_cp_level(CpLevel::V0);
    assert!(f_t.contains(&"E:0003".to_string()));
    assert!(f_t.contains(&"State:T".to_string()));
    let f_rec = eng.set_cp_level(CpLevel::V12);
    assert!(f_rec.contains(&"E:0000".to_string()));
    assert!(f_rec.contains(&"State:A".to_string()));

    // Diode missing E:0009 -> State:R until unplug
    eng.set_diode_ok(false);
    eng.event_plug();
    let f_diode = eng.advance(Duration::from_secs(5));
    assert!(f_diode.contains(&"E:0009".to_string()));
    assert!(f_diode.contains(&"State:R".to_string()));
    let f_unplug = eng.event_unplug();
    assert!(f_unplug.contains(&"E:0000".to_string()));
    assert!(f_unplug.contains(&"State:A".to_string()));
}

#[test]
fn test_sleep_unlock_and_cau_side_effect() {
    let mut eng = new_stock_engine("058001", 1);
    eng.event_plug();
    eng.advance(Duration::from_secs(5));
    eng.event_charge();
    assert_eq!(eng.state.state, 'E');

    // Unlock during active charge decelerates through W -> A
    let f_unlock = eng.handle_command("Unlock");
    assert!(f_unlock.contains(&"State:W".to_string()));
    let f_done = eng.advance(Duration::from_secs(7));
    assert!(f_done.contains(&"Unlock".to_string()));
    assert!(f_done.contains(&"State:A".to_string()));
    eng.event_unplug();

    // SOK / SNOK
    assert_eq!(
        eng.handle_command("SOK"),
        vec!["Slp:1".to_string(), "State:Y".to_string()]
    );
    assert_eq!(eng.handle_command("Slp?"), vec!["Slp:1"]);
    assert_eq!(
        eng.handle_command("SNOK"),
        vec!["Slp:0".to_string(), "State:A".to_string()]
    );
}
