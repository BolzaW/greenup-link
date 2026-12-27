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
        assert!(!resp.is_empty(), "Query {} returned empty response", q);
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

#[test]
fn test_c1_t2s_tic_shedding_pauses_cleanly_with_10min_cooldown() {
    // 1. Single-phase Historic: ISOUSC=45 -> 85% = 38.25 -> 38.
    //    With house load 33 A and EV drawing 0 initially -> CCTIC = 5 A (< 8 A threshold), NOT >125% overload.
    let mut eng = new_stock_engine("058001", 1);
    eng.set_tic_grid(TicGridInput {
        feed_mode: TicFeedMode::Historic1200,
        isousc: 45,
        iinst: [20, 0, 0], // CCTIC = 38 - 20 = 18 A >= 8 A
        is_hc: true,
        ..Default::default()
    });
    eng.advance(Duration::from_secs(1));
    eng.event_plug();
    eng.advance(Duration::from_secs(5));
    eng.event_charge();
    assert_eq!(eng.state.state, 'E');
    eng.advance(Duration::from_secs(4));

    // Raise total house+EV current so available current drops to 4 A (< 8 A, still < 125% of 45 A = 56.25 A)
    let ev_a = eng.state.measured_current.round() as u16;
    eng.set_tic_grid(TicGridInput {
        feed_mode: TicFeedMode::Historic1200,
        isousc: 45,
        iinst: [34 + ev_a, 0, 0], // 38 - (34 + ev) + ev = 4 A (< 8 A)
        is_hc: true,
        ..Default::default()
    });

    // Must decelerate cleanly via State:W -> State:B, NEVER trigger E:0010!
    let frames = eng.advance(Duration::from_secs(10));
    assert!(
        frames.contains(&"State:W".to_string()),
        "Expected State:W on T2S TIC shed, got {:?}",
        frames
    );
    assert!(
        frames.contains(&"State:B".to_string()),
        "Expected State:B after deceleration, got {:?}",
        frames
    );
    assert!(
        !frames.contains(&"E:0010".to_string()),
        "Must NOT trigger E:0010 on T2S TIC shed below 8 A"
    );
    assert_eq!(eng.state.state, 'B');
    assert!(eng.board.tic.t2s_shed_active);

    // Restore abundant TIC capacity (CCTIC >> 8 A): must stay held in State:B during 10-minute cooldown!
    eng.set_tic_grid(TicGridInput {
        feed_mode: TicFeedMode::Historic1200,
        isousc: 45,
        iinst: [5, 0, 0],
        is_hc: true,
        ..Default::default()
    });
    eng.advance(Duration::from_secs(60));
    assert_eq!(
        eng.state.state, 'B',
        "Must remain paused during 10-min cooldown"
    );

    // Advance past 10 minutes (total >= 600s) -> charge resumes automatically!
    eng.advance(Duration::from_secs(545));
    assert!(
        !eng.board.tic.t2s_shed_active,
        "Shed should clear after 10-min cooldown"
    );
    assert_eq!(eng.state.state, 'E');
}

#[test]
fn test_c1_t2s_tic_shedding_triphase_uses_13a_threshold() {
    // 3-phase Historic: ISOUSC=30 -> 85% = 25.5 -> 25.
    // After 3-phase charge starts, SinglePhaseDetected becomes false -> threshold is 13 A!
    let mut eng = new_stock_engine("058002", 1);
    eng.set_tic_grid(TicGridInput {
        feed_mode: TicFeedMode::Historic1200,
        isousc: 30,
        iinst: [5, 5, 5],
        is_hc: true,
        ..Default::default()
    });
    eng.advance(Duration::from_secs(1));
    eng.event_plug();
    eng.advance(Duration::from_secs(5));
    eng.event_charge();
    assert_eq!(eng.state.state, 'E');
    eng.advance(Duration::from_secs(5));
    assert!(!eng.board.physics.single_phase_detected);

    // Drop available current to 10 A (between 8 A and 13 A): 25 - (15 + ev) + ev = 10 A
    let ev_a = eng.state.measured_current.round() as u16;
    eng.set_tic_grid(TicGridInput {
        feed_mode: TicFeedMode::Historic1200,
        isousc: 30,
        iinst: [15 + ev_a, 5 + ev_a, 5 + ev_a],
        is_hc: true,
        ..Default::default()
    });

    let frames = eng.advance(Duration::from_secs(10));
    assert!(frames.contains(&"State:W".to_string()));
    assert!(frames.contains(&"State:B".to_string()));
    assert!(!frames.contains(&"E:0010".to_string()));
    assert!(eng.board.tic.t2s_shed_active);
}

#[test]
fn test_c2_fm2_1_holds_state_b_even_when_tic_reports_hc() {
    let mut eng = new_stock_engine("058001", 1);
    eng.set_dry_contacts(false, true); // HC pin OPEN, ON/OFF closed
    eng.set_tic_grid(TicGridInput {
        feed_mode: TicFeedMode::Historic1200,
        isousc: 45,
        iinst: [5, 0, 0],
        is_hc: true, // TIC reports off-peak HC!
        ..Default::default()
    });
    eng.advance(Duration::from_secs(1));
    assert!(eng.board.tic.frame_seen && eng.board.tic.tic_is_hc);

    assert_eq!(eng.handle_command("FM2:1"), vec!["FM2:1"]);
    eng.event_plug();
    eng.advance(Duration::from_secs(6));
    // Must stay held in State:B because dry_contact_hc is OPEN and DOK not sent!
    assert_eq!(eng.state.state, 'B');

    // Sending DOK authorizes start -> State:C -> State:D
    eng.handle_command("DOK");
    assert_eq!(eng.state.state, 'C');
    eng.event_charge();
    assert_eq!(eng.state.state, 'D');
}

#[test]
fn test_c3_strict_cr_framing_and_default_preserves_question_mark() {
    let mut eng = new_stock_engine("058001", 1);

    // Unknown query preserves '?' in Default: response (matches supervisor_commands.cpp:544-545)
    assert_eq!(eng.handle_command("Unknown?"), vec!["Default:Unknown?"]);
    assert_eq!(eng.handle_command("Unknown?\r"), vec!["Default:Unknown?"]);

    // Leading '\n' left over from a CRLF terminator must break indexOf(...) == 0 matching!
    assert_eq!(eng.handle_command("\nState?\r"), vec!["Default:\nState?"]);
    assert_eq!(eng.handle_command("\nCC:16\r"), vec!["Default:\nCC:16"]);
    assert_eq!(eng.handle_command("State?\r"), vec!["State:A"]);
}

#[test]
fn test_c5_single_phase_detected_starts_true_and_resets_on_session_close() {
    let mut eng = new_stock_engine("058002", 1); // 3-phase station
                                                 // At boot, SinglePhaseDetected MUST be true even on 3-phase stations
    assert!(eng.board.physics.single_phase_detected);

    // At B -> C with CC:10, PWM floor is 30 (7.2 A mono floor), NOT 55 (13.2 A 3-phase floor)
    eng.handle_command("CC:10");
    eng.event_plug();
    eng.advance(Duration::from_secs(5));
    assert_eq!(eng.state.state, 'C');
    assert_eq!(eng.board.physics.cp_pwm_ocr, 41); // 10 / 0.6 * 250 / 100 = 41 (< 55!)

    // Even lower CC:05 stays clamped at 30, not 55
    eng.handle_command("CC:05");
    assert_eq!(eng.board.physics.cp_pwm_ocr, 30);

    // Restore CC:16, start 3-phase charging -> after current flows on L1/L2/L3, SinglePhaseDetected becomes false
    eng.handle_command("CC:16");
    eng.event_charge();
    eng.advance(Duration::from_secs(3));
    assert!(!eng.board.physics.single_phase_detected);

    // Now CC:05 clamps PWM to 55 (3-phase floor)
    eng.handle_command("CC:05");
    assert_eq!(eng.board.physics.cp_pwm_ocr, 55);

    // Unplug closes T2S session -> resets SinglePhaseDetected back to true
    eng.event_unplug();
    assert!(eng.board.physics.single_phase_detected);

    // Soft reboot also resets SinglePhaseDetected to true
    eng.handle_command("Reset");
    assert!(eng.board.physics.single_phase_detected);
}

#[test]
fn test_c6_session_ticket_reports_average_watts_not_seconds_times_23() {
    // 1. Short T2S session (< 60s): minute averages are still 0 -> EVplug:0.00:0.00:
    let mut eng_short = new_stock_engine("058001", 1);
    eng_short.handle_command("CC:16");
    eng_short.event_plug();
    eng_short.advance(Duration::from_secs(5));
    eng_short.event_charge();
    eng_short.advance(Duration::from_secs(15));
    let f_short = eng_short.event_unplug();
    let ticket_short = f_short
        .iter()
        .find(|f| f.starts_with("WT:"))
        .expect("Expected WT ticket");
    assert!(
        ticket_short.ends_with(":EVplug:0.00:0.00:"),
        "Short (<60s) session must emit 0.00 W averages, got {}",
        ticket_short
    );

    // 2. Mono 16 A session >= 65s in HP -> EVplug:~3643:0.00: (close to 15.84 * 230 = 3643 W)
    let mut eng_mono = new_stock_engine("058001", 1);
    eng_mono.handle_command("CC:16");
    eng_mono.event_plug();
    eng_mono.advance(Duration::from_secs(5));
    eng_mono.event_charge();
    eng_mono.advance(Duration::from_secs(65));
    let f_mono = eng_mono.event_unplug();
    let ticket_mono = f_mono
        .iter()
        .find(|f| f.starts_with("WT:"))
        .expect("Expected WT ticket");
    let parts: Vec<&str> = ticket_mono.split(':').collect();
    let hp_w: f32 = parts[9].parse().unwrap();
    let hc_w: f32 = parts[10].parse().unwrap();
    assert!(
        (hp_w - 3500.0).abs() < 300.0,
        "Expected mono HP ~3500-3680 W, got {} ({})",
        hp_w,
        ticket_mono
    );
    assert_eq!(hc_w, 0.0);

    // 3. 3-phase 16 A session >= 65s in HC (dry contact closed) -> EVplug:0.00:~10900:
    let mut eng_tri = new_stock_engine("058002", 1);
    eng_tri.set_dry_contacts(true, true);
    eng_tri.handle_command("CC:16");
    eng_tri.event_plug();
    eng_tri.advance(Duration::from_secs(5));
    eng_tri.event_charge();
    eng_tri.advance(Duration::from_secs(65));
    let f_tri = eng_tri.event_unplug();
    let ticket_tri = f_tri
        .iter()
        .find(|f| f.starts_with("WT:"))
        .expect("Expected WT ticket");
    let tparts: Vec<&str> = ticket_tri.split(':').collect();
    let tri_hp_w: f32 = tparts[9].parse().unwrap();
    let tri_hc_w: f32 = tparts[10].parse().unwrap();
    assert_eq!(tri_hp_w, 0.0);
    assert!(
        tri_hc_w > 9_500.0 && tri_hc_w < 11_500.0,
        "Expected 3-phase HC ~10500-11100 W (400*sqrt(3)*I), got {} ({})",
        tri_hc_w,
        ticket_tri
    );

    // 4. Domestic 13 A session >= 65s in HP -> DOMplug:~2900:0.00:
    let mut eng_dom = new_stock_engine("058004", 1);
    eng_dom.event_dom_plug(true);
    eng_dom.advance(Duration::from_secs(5));
    eng_dom.advance(Duration::from_secs(65));
    let f_dom = eng_dom.event_dom_plug(false);
    let ticket_dom = f_dom
        .iter()
        .find(|f| f.starts_with("WT:"))
        .expect("Expected DOM WT ticket");
    let dparts: Vec<&str> = ticket_dom.split(':').collect();
    let dom_hp_w: f32 = dparts[9].parse().unwrap();
    assert!(
        dom_hp_w > 2_700.0 && dom_hp_w < 3_100.0,
        "Expected DOM HP ~2990 W, got {} ({})",
        dom_hp_w,
        ticket_dom
    );
}
