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

    // After 4.5s + 2.4s RCD 6mA selftest -> State:H (contactor 2 closed)
    let f_h = eng.advance(Duration::from_secs(8));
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
    assert_eq!(eng.handle_command("FM2:1"), vec!["FM2:1", "EM:1XX"]);
    assert_eq!(eng.handle_command("FM?"), vec!["FM:2"]);

    eng.event_plug();
    eng.advance(Duration::from_secs(5));
    // Held in State:B because HC is open and DOK not set
    assert_eq!(eng.state.state, 'B');

    // DOK authorizes start -> State:C -> State:D (derogation/conditioning active)
    eng.handle_command("DOK");
    assert_eq!(eng.state.state, 'C');
    let mut f_d = eng.event_charge();
    f_d.extend(eng.advance(Duration::from_secs(3)));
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
    eng.advance(Duration::from_secs(3));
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
        irms: [40, 0, 0],
        irms1: 40, // 9*1000*0.85/230 - 40 = 33.2 - 40 = -6.8 -> wraps in u8!
        is_hc: true,
        ..Default::default()
    });

    let f_tictm = eng.handle_command("TICTM:1");
    assert!(f_tictm.contains(&"TICTM:1".to_string()));
    assert!(f_tictm.contains(&"TICTestC:Init".to_string()));
    assert!(!f_tictm.contains(&"TICTestB:9600".to_string()));

    let f_eval = eng.advance(Duration::from_secs(1));
    assert!(f_eval.contains(&"TICTestB:9600".to_string()));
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

    // Diode missing E:0009 (checked at CP=6V in State:C) -> State:R until unplug
    eng.set_diode_ok(false);
    eng.event_plug();
    eng.advance(Duration::from_secs(5));
    let f_diode = eng.set_cp_level(CpLevel::V6);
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
    eng.advance(Duration::from_secs(3));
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
    eng.advance(Duration::from_secs(3));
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
    eng.advance(Duration::from_secs(3));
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

    assert_eq!(eng.handle_command("FM2:1"), vec!["FM2:1", "EM:1XX"]);
    eng.event_plug();
    eng.advance(Duration::from_secs(6));
    // Must stay held in State:B because dry_contact_hc is OPEN and DOK not sent!
    assert_eq!(eng.state.state, 'B');

    // Sending DOK authorizes start -> State:C -> State:D
    eng.handle_command("DOK");
    assert_eq!(eng.state.state, 'C');
    eng.event_charge();
    eng.advance(Duration::from_secs(3));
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

#[test]
fn test_m1_mains_loss_state_u_and_v_fidelity() {
    // 1. Idle in State A -> after 400ms debounce emits E:0012 and directly State:V (no State:U)
    let mut eng_idle = new_stock_engine("058001", 1);
    let f0 = eng_idle.set_mains_present(false);
    assert!(f0.is_empty());
    let f_early = eng_idle.advance(Duration::from_millis(300));
    assert!(f_early.is_empty());
    let f_loss = eng_idle.advance(Duration::from_millis(200));
    assert_eq!(eng_idle.state.state, 'V');
    assert_eq!(eng_idle.state.error_code, "0012");
    assert!(f_loss.contains(&"E:0012".to_string()));
    assert!(f_loss.contains(&"State:V".to_string()));
    assert!(
        !f_loss.contains(&"State:U".to_string()),
        "Idle mains loss must go straight to State:V without State:U, got {:?}",
        f_loss
    );

    // 2. Sleep mode (State:Y) also detects mains loss and jumps directly to State:V
    let mut eng_slp = new_stock_engine("058001", 1);
    eng_slp.handle_command("SOK");
    assert_eq!(eng_slp.state.state, 'Y');
    eng_slp.set_mains_present(false);
    let f_slp = eng_slp.advance(Duration::from_millis(500));
    assert_eq!(eng_slp.state.state, 'V');
    assert!(f_slp.contains(&"E:0012".to_string()));
    assert!(f_slp.contains(&"State:V".to_string()));
    assert!(!f_slp.contains(&"State:U".to_string()));

    // 3. Active T2S charge (State:E) -> E:0012 + State:U (decelerate up to 6.1s while CP=6V) -> State:V
    //    State:V opens contactor 2, unlocks T2S, and closes T2S session with WT: ticket!
    let mut eng_chg = new_stock_engine("058001", 1);
    eng_chg.handle_command("CC:16");
    eng_chg.event_plug();
    eng_chg.advance(Duration::from_secs(5));
    eng_chg.event_charge();
    eng_chg.advance(Duration::from_secs(4));
    assert_eq!(eng_chg.state.state, 'E');
    assert!(eng_chg.board.physics.t2s_locked);

    eng_chg.set_mains_present(false);
    let f_u = eng_chg.advance(Duration::from_millis(500));
    assert_eq!(eng_chg.state.state, 'U');
    assert_eq!(eng_chg.state.error_code, "0012");
    assert!(f_u.contains(&"E:0012".to_string()));
    assert!(f_u.contains(&"State:U".to_string()));
    assert!(!f_u.contains(&"State:V".to_string()));
    assert_eq!(eng_chg.board.physics.cp_pwm_ocr, 255);

    // Still in State:U after 3s while CP=6V
    let f_mid = eng_chg.advance(Duration::from_secs(3));
    assert_eq!(eng_chg.state.state, 'U');
    assert!(!f_mid.contains(&"State:V".to_string()));

    // After 6.1s elapsed in State:U -> transitions to State:V, unlocks T2S, emits WT: ticket
    let f_v = eng_chg.advance(Duration::from_secs(4));
    assert_eq!(eng_chg.state.state, 'V');
    assert!(f_v.contains(&"State:V".to_string()));
    assert!(!eng_chg.board.physics.contactor1_closed);
    assert!(!eng_chg.board.physics.contactor2_closed);
    assert!(!eng_chg.board.physics.t2s_locked);
    assert!(
        f_v.iter().any(|f| f.starts_with("WT:")),
        "State:V must close active T2S session and emit WT: ticket, got {:?}",
        f_v
    );
}

#[test]
fn test_m2_rcd_6ma_selftest_delay_and_sbf0_on_s_faults() {
    // 1. 058001 has RCD 6mA sensor -> C -> E runs a 2.4s non-blocking selftest
    let mut eng = new_stock_engine("058001", 1);
    assert!(eng.board.config.hw_has_rcd_6ma_sensor());
    eng.handle_command("CC:16");
    eng.event_plug();
    eng.advance(Duration::from_secs(4));
    assert_eq!(eng.state.state, 'B');
    // Wait until B -> C (4.5s after plug in FM:1)
    eng.advance(Duration::from_millis(600));
    assert_eq!(eng.state.state, 'C');
    eng.event_charge();
    assert_eq!(eng.state.state, 'C');
    // After 1.5s still running 2.4s selftest in State:C (not yet E!)
    eng.advance(Duration::from_millis(1500));
    assert_eq!(
        eng.state.state, 'C',
        "058001 must remain in State:C during 2.4s RCD 6mA selftest"
    );
    // After another 1.0s (total 2.5s) transitions to State:E
    let f_e = eng.advance(Duration::from_millis(1000));
    assert_eq!(eng.state.state, 'E');
    assert!(f_e.contains(&"State:E".to_string()));

    // 2. 058004 (domestic + 6mA sensor): F -> G/H also runs 2.4s selftest
    let mut eng_dom = new_stock_engine("058004", 1);
    eng_dom.event_dom_plug(true);
    assert_eq!(eng_dom.state.state, 'F');
    eng_dom.advance(Duration::from_secs(5)); // 4.5s F wait finishes -> starts 2.4s selftest
    assert_eq!(eng_dom.state.state, 'F');
    eng_dom.advance(Duration::from_millis(2600));
    assert_eq!(eng_dom.state.state, 'H');

    // 3. Legacy 059001 (no RCD 6mA sensor): 500ms from SetpointTime, no 2.4s selftest, no E:0015
    let mut eng_old = new_stock_engine("059001", 1);
    assert!(!eng_old.board.config.hw_has_rcd_6ma_sensor());
    eng_old.event_plug();
    eng_old.advance(Duration::from_secs(4));
    assert_eq!(eng_old.state.state, 'B');
    eng_old.advance(Duration::from_millis(600));
    assert_eq!(eng_old.state.state, 'C');
    eng_old.event_charge();
    // Wait >= 500ms from SetpointTime (set when B -> C at t=4500ms)
    eng_old.advance(Duration::from_millis(600));
    assert_eq!(eng_old.state.state, 'E');

    // Inject stop_input_fault on 059001 -> must NOT raise E:0015
    eng_old.board.physics.stop_input_fault = true;
    eng_old.advance(Duration::from_millis(200));
    assert_ne!(eng_old.state.error_code, "0015");

    // 4. On 058001 (has 6mA sensor), E:0015 and E:0007 emit SBF:0 before E:xxxx + State:S
    let mut eng_f15 = new_stock_engine("058001", 1);
    eng_f15.board.physics.rcd_6ma_fault = true;
    let f15 = eng_f15.advance(Duration::from_millis(100));
    let i_sbf = f15
        .iter()
        .position(|x| x == "SBF:0")
        .expect("SBF:0 required before E:0015");
    let i_err = f15
        .iter()
        .position(|x| x == "E:0015")
        .expect("E:0015 required");
    assert!(i_sbf < i_err, "SBF:0 must precede E:0015: {:?}", f15);

    let mut eng_f7 = new_stock_engine("058001", 1);
    eng_f7.board.physics.contactor1_stuck = true;
    let f7 = eng_f7.advance(Duration::from_millis(100));
    let i_sbf7 = f7
        .iter()
        .position(|x| x == "SBF:0")
        .expect("SBF:0 required before E:0007");
    let i_err7 = f7
        .iter()
        .position(|x| x == "E:0007")
        .expect("E:0007 required");
    assert!(i_sbf7 < i_err7, "SBF:0 must precede E:0007: {:?}", f7);
}

#[test]
fn test_m3_m_p_resume_unplug_rfid_k_o_and_d_w_b_sbf1() {
    // 1. State:M unplug does NOT emit SBF:0; resume goes M -> A -> B with re-lock + CCCa/CCS/SBF:1/Start
    let mut eng = new_stock_engine("058001", 1);
    eng.event_plug();
    assert_eq!(eng.state.state, 'B');
    eng.handle_command("SBNOK");
    assert_eq!(eng.state.state, 'M');
    assert!(!eng.board.physics.t2s_locked);

    let f_res = eng.handle_command("SBOK");
    assert_eq!(eng.state.state, 'B');
    assert!(
        eng.board.physics.t2s_locked,
        "Resuming from State:M must re-lock T2S socket"
    );
    assert!(f_res.contains(&"State:A".to_string()));
    assert!(f_res.iter().any(|x| x.starts_with("CCCa:")));
    assert!(f_res.iter().any(|x| x.starts_with("CCS:")));
    assert!(f_res.contains(&"SBF:1".to_string()));
    assert!(f_res.contains(&"Start".to_string()));
    assert!(f_res.contains(&"State:B".to_string()));

    // Unplug from State:M must NOT emit SBF:0
    eng.handle_command("SBNOK");
    assert_eq!(eng.state.state, 'M');
    let f_unp = eng.event_unplug();
    assert_eq!(eng.state.state, 'A');
    assert!(
        !f_unp.contains(&"SBF:0".to_string()),
        "Unplug from State:M must not emit SBF:0: {:?}",
        f_unp
    );

    // 2. State:P unplug does NOT emit SBF:0; resume goes P -> A -> F with SBF:1/Start
    let mut eng_dom = new_stock_engine("058004", 1);
    eng_dom.event_dom_plug(true);
    assert_eq!(eng_dom.state.state, 'F');
    eng_dom.handle_command("SBNOK");
    assert_eq!(eng_dom.state.state, 'P');
    let f_p_res = eng_dom.handle_command("SBOK");
    assert_eq!(eng_dom.state.state, 'F');
    assert!(f_p_res.contains(&"State:A".to_string()));
    assert!(f_p_res.contains(&"SBF:1".to_string()));
    assert!(f_p_res.contains(&"Start".to_string()));

    eng_dom.handle_command("SBNOK");
    let f_p_unp = eng_dom.event_dom_plug(false);
    assert_eq!(eng_dom.state.state, 'A');
    assert!(
        !f_p_unp.contains(&"SBF:0".to_string()),
        "Unplug from State:P must not emit SBF:0: {:?}",
        f_p_unp
    );

    // 3. State:D -> State:W -> State:B emits SBF:1 right before State:B
    let mut eng_d = new_stock_engine("058001", 1);
    eng_d.handle_command("FM2:1");
    eng_d.handle_command("DOK");
    eng_d.event_plug();
    eng_d.advance(Duration::from_secs(1));
    eng_d.event_charge();
    eng_d.advance(Duration::from_secs(3));
    assert_eq!(eng_d.state.state, 'D');
    eng_d.handle_command("DNOK");
    assert_eq!(eng_d.state.state, 'W');
    let f_wb = eng_d.advance(Duration::from_secs(7));
    assert_eq!(eng_d.state.state, 'B');
    let i_sbf1 = f_wb
        .iter()
        .position(|x| x == "SBF:1")
        .expect("D -> W -> B must emit SBF:1");
    let i_b = f_wb
        .iter()
        .position(|x| x == "State:B")
        .expect("State:B expected");
    assert!(i_sbf1 < i_b, "SBF:1 must precede State:B: {:?}", f_wb);

    // 4. RFID inhibit unlock -> State:K (T2S) and State:O (DOM)
    let mut eng_k = new_stock_engine("058001", 1);
    eng_k.handle_command("RFIDEOK");
    eng_k.board.badge_accepted = true;
    eng_k.event_plug();
    eng_k.advance(Duration::from_secs(5));
    eng_k.event_charge();
    eng_k.advance(Duration::from_secs(3));
    assert_eq!(eng_k.state.state, 'E');
    eng_k.handle_command("RFIDA:4"); // enables rfid_inhibit_unlock when not in State:A
    assert!(eng_k.board.rfid_inhibit_unlock);
    eng_k.handle_command("SBNOK");
    let f_k = eng_k.advance(Duration::from_secs(7));
    assert_eq!(eng_k.state.state, 'K');
    assert!(f_k.contains(&"State:K".to_string()));
    assert!(eng_k.board.physics.t2s_locked);
    let f_k_out = eng_k.handle_command("RFIDA:3");
    assert_eq!(eng_k.state.state, 'A');
    assert!(f_k_out.contains(&"SBF:0".to_string()));
    assert!(!eng_k.board.physics.t2s_locked);

    let mut eng_o = new_stock_engine("058004", 1);
    eng_o.handle_command("RFIDEOK");
    eng_o.board.rfid_inhibit_unlock = true;
    eng_o.board.badge_accepted = true;
    eng_o.event_dom_plug(true);
    assert_eq!(eng_o.state.state, 'F');
    eng_o.handle_command("SBNOK");
    assert_eq!(eng_o.state.state, 'O');
    let f_o_out = eng_o.handle_command("RFIDA:3");
    assert_eq!(eng_o.state.state, 'A');
    assert!(f_o_out.contains(&"State:A".to_string()));

    // 5. RFIDENOK clears RFIDInhibitUnlock and releases State:K back to State:A automatically
    let mut eng_k2 = new_stock_engine("058001", 1);
    eng_k2.handle_command("RFIDEOK");
    eng_k2.board.badge_accepted = true;
    eng_k2.event_plug();
    eng_k2.advance(Duration::from_secs(5));
    eng_k2.event_charge();
    eng_k2.advance(Duration::from_secs(3));
    eng_k2.handle_command("RFIDA:4");
    eng_k2.handle_command("SBNOK");
    eng_k2.advance(Duration::from_secs(7));
    assert_eq!(eng_k2.state.state, 'K');
    assert!(eng_k2.board.rfid_inhibit_unlock);
    assert!(eng_k2.board.physics.t2s_locked);

    let f_nok = eng_k2.handle_command("RFIDENOK");
    assert!(f_nok.contains(&"RFIDE:0".to_string()));
    assert!(!eng_k2.board.rfid_inhibit_unlock);
    let f_rel = eng_k2.advance(Duration::from_secs(1));
    assert!(
        f_nok.contains(&"State:A".to_string()) || f_rel.contains(&"State:A".to_string()),
        "Expected State:A transition after RFIDENOK (nok={:?}, rel={:?})",
        f_nok,
        f_rel
    );
    // Because EV is still plugged and RFIDE is now 0, station transitions cleanly A -> B without badge
    assert_eq!(eng_k2.state.state, 'B');
    eng_k2.event_unplug();
    eng_k2.advance(Duration::from_secs(1));
    assert_eq!(eng_k2.state.state, 'A');
    assert!(!eng_k2.board.physics.t2s_locked);
}

#[test]
fn test_m4_t2s_domestic_coexistence_and_fallback() {
    // 1. T2S preemption over domestic charge (State:H) does NOT close DOM session immediately
    let mut eng = new_stock_engine("058004", 1);
    eng.event_dom_plug(true);
    eng.advance(Duration::from_secs(8));
    assert_eq!(eng.state.state, 'H');
    assert!(eng.board.dom_session_active);

    let f_preempt = eng.event_plug();
    assert_eq!(eng.state.state, 'B');
    assert!(!eng.state.contactor_dom_closed);
    assert!(
        !f_preempt.iter().any(|x| x.contains("DOMplug")),
        "T2S preemption must NOT emit DOMplug ticket while 2P+T remains plugged: {:?}",
        f_preempt
    );
    assert!(eng.board.dom_session_active);

    // 2. Preemption with jammed lock raises E:0001 + State:R
    let mut eng_jam = new_stock_engine("058004", 1);
    eng_jam.event_dom_plug(true);
    eng_jam.board.physics.lock_jammed = true;
    let f_jam = eng_jam.event_plug();
    assert_eq!(eng_jam.state.state, 'R');
    assert_eq!(eng_jam.state.error_code, "0001");
    assert!(f_jam.contains(&"E:0001".to_string()));

    // 3. Fallback from State:I -> State:F when domestic plug is present (and !RFIDE)
    let mut eng_i = new_stock_engine("058004", 1);
    eng_i.event_plug();
    eng_i.advance(Duration::from_secs(5));
    eng_i.event_charge();
    eng_i.advance(Duration::from_secs(3));
    assert_eq!(eng_i.state.state, 'E');
    // EV suspends to CP=9V -> State:I
    eng_i.set_cp_level(greenup_simulator::physics::CpLevel::V9);
    assert_eq!(eng_i.state.state, 'I');
    // Plugging domestic 2P+T falls back to State:F
    let f_fb_i = eng_i.event_dom_plug(true);
    assert_eq!(eng_i.state.state, 'F');
    assert!(f_fb_i.contains(&"State:F".to_string()));

    // 4. Fallback from State:J -> State:F when domestic plug is present
    let mut eng_j = new_stock_engine("058004", 1);
    eng_j.event_plug();
    eng_j.advance(Duration::from_secs(5));
    eng_j.event_charge();
    eng_j.advance(Duration::from_secs(3));
    assert_eq!(eng_j.state.state, 'E');
    eng_j.set_cp_level(greenup_simulator::physics::CpLevel::V9);
    assert_eq!(eng_j.state.state, 'I');
    eng_j.handle_command("FM2:1"); // not allowed (HC open, DOK off) -> State:J
    assert_eq!(eng_j.state.state, 'J');
    let f_fb_j = eng_j.event_dom_plug(true);
    assert_eq!(eng_j.state.state, 'F');
    assert!(f_fb_j.contains(&"State:F".to_string()));

    // 5. Fallback from State:N -> State:F when domestic plug is present
    let mut eng_n = new_stock_engine("058004", 1);
    eng_n.event_plug();
    eng_n.advance(Duration::from_secs(5));
    eng_n.set_cp_level(greenup_simulator::physics::CpLevel::V3);
    assert_eq!(eng_n.state.state, 'N');
    let f_fb_n = eng_n.event_dom_plug(true);
    assert_eq!(eng_n.state.state, 'F');
    assert!(f_fb_n.contains(&"State:F".to_string()));
}

#[test]
fn test_m5_telemetry_cadences_em_cph_and_cp_wakeup() {
    // 1. RaspberryPi? is emitted only once at boot, NOT every 10s
    let mut eng = new_stock_engine("058001", 1);
    let f_idle = eng.advance(Duration::from_secs(25));
    assert!(
        !f_idle.contains(&"RaspberryPi?".to_string()),
        "RaspberryPi? must NOT repeat every 10s: {:?}",
        f_idle
    );

    // 2. Periodic CC:xx every 10s unconditionally in State:B
    eng.handle_command("RaspberryPiModeOK");
    eng.handle_command("CC:16");
    eng.event_plug();
    let f_b10 = eng.advance(Duration::from_secs(11));
    assert!(
        f_b10.iter().any(|x| x.starts_with("CC:")),
        "Expected periodic CC:xx every 10s in State:B: {:?}",
        f_b10
    );

    // 3. EM: no ghost frames on entering FM:2, immediate emission (no 1s delay), and EM? re-arms AuxRelay
    let mut eng_em = new_stock_engine("058001", 1);
    eng_em.handle_command("RaspberryPiModeOK");
    eng_em.set_dry_contacts(false, false);
    let f_fm2 = eng_em.handle_command("FM2:1");
    assert!(
        !f_fm2.iter().any(|x| x.starts_with("EM:")),
        "Must NOT emit ghost EM:0XX / EM:X0X on entering FM:2: {:?}",
        f_fm2
    );
    // Flipping dry contact emits EM: immediately (0ms latency)
    let f_dc = eng_em.set_dry_contacts(true, false);
    assert!(
        f_dc.contains(&"EM:X1X".to_string()),
        "EM:X1X must fire immediately without 1s delay: {:?}",
        f_dc
    );
    // EM? with AuxRelay == 1 clears EMStatusBit0 so next step re-emits EM:XX1
    eng_em.handle_command("DOK");
    eng_em.advance(Duration::from_millis(100));
    let f_after_em_q = eng_em.handle_command("EM?");
    assert!(
        f_after_em_q.iter().filter(|x| *x == "EM:XX1").count() >= 2,
        "EM? with AuxRelay=1 must reply EM:XX1 and re-arm spontaneous EM:XX1: {:?}",
        f_after_em_q
    );

    // 4. CPh:Mono uses per-charge-session timer, not global uptime (no double fire at 60s/61s)
    let mut eng_cph = new_stock_engine("058001", 1);
    eng_cph.advance(Duration::from_secs(53)); // global sec_counter = 53
    eng_cph.event_plug();
    eng_cph.advance(Duration::from_secs(5));
    eng_cph.event_charge();
    let mut f_cph = eng_cph.advance(Duration::from_secs(3)); // now charging at global sec_counter ~61
    assert_eq!(eng_cph.state.state, 'E');
    f_cph.extend(eng_cph.advance(Duration::from_secs(10)));
    let cph_count = f_cph.iter().filter(|x| x.starts_with("CPh:")).count();
    assert_eq!(
        cph_count, 1,
        "CPh: must fire exactly once on first 10s of active charge, not twice at global 60s: {:?}",
        f_cph
    );

    // 5. 30s CP wakeup cycle in State:C emits CC:xx and allows fallback to State:F on 058004
    let mut eng_wk = new_stock_engine("058004", 1);
    eng_wk.event_plug();
    eng_wk.advance(Duration::from_secs(5)); // enters State:C
    assert_eq!(eng_wk.state.state, 'C');
    let f_wk = eng_wk.advance(Duration::from_secs(31));
    assert!(eng_wk.board.cp_wakeup_done);
    assert!(
        f_wk.iter().any(|x| x.starts_with("CC:")),
        "30s CP wakeup must emit CC:xx: {:?}",
        f_wk
    );
    // With domestic plug plugged in after wakeup in State:C -> falls back to State:F
    let f_c_to_f = eng_wk.event_dom_plug(true);
    assert_eq!(eng_wk.state.state, 'F');
    assert!(f_c_to_f.contains(&"State:F".to_string()));
}

#[test]
fn test_m6_tic_stock_ltarf_3p_standard_dom_hp_fm4_and_tictm() {
    // 1. Stock Standard LTARF "HEURE CREUSE" is treated as HP (must start with "CREUSE"!)
    let mut eng_lt = new_stock_engine("058001", 1);
    eng_lt.set_tic_grid(TicGridInput {
        feed_mode: TicFeedMode::Standard9600,
        pref_kva: 9,
        urms: [230, 230, 230],
        irms1: 5,
        is_hc: true,
        ltarf: Some("HEURE CREUSE".to_string()),
        ..Default::default()
    });
    eng_lt.advance(Duration::from_secs(1));
    assert!(
        !eng_lt.board.tic.tic_is_hc,
        "Stock LTARF 'HEURE CREUSE' does not start with 'CREUSE' -> HP"
    );

    // 2. Stock Standard 3-phase does NOT emit TICTestC: and leaves CCTIC unchanged
    let mut eng_3p = new_stock_engine("058002", 1);
    let init_cc_tic = eng_3p.board.tic.cc_tic;
    eng_3p.set_tic_grid(TicGridInput {
        feed_mode: TicFeedMode::Standard9600,
        pref_kva: 18,
        urms: [230, 230, 230],
        sinsts: [1000, 1000, 1000],
        is_hc: true,
        ..Default::default()
    });
    eng_3p.handle_command("TICTM:1");
    let f_3p = eng_3p.advance(Duration::from_secs(1));
    assert!(
        !f_3p.iter().any(|x| x.starts_with("TICTestC:")),
        "Stock 3P Standard must not emit TICTestC:: {:?}",
        f_3p
    );
    assert_eq!(eng_3p.board.tic.cc_tic, init_cc_tic);

    // 3. Historic 1200 on 3P station with SinglePhaseDetected==1 reads only IINST1
    let mut eng_h = new_stock_engine("058002", 1);
    assert!(eng_h.board.physics.single_phase_detected);
    eng_h.set_tic_grid(TicGridInput {
        feed_mode: TicFeedMode::Historic1200,
        isousc: 40, // base_85 = 34
        iinst: [5, 30, 30],
        is_hc: true,
        ..Default::default()
    });
    eng_h.advance(Duration::from_secs(1));
    assert_eq!(
        eng_h.board.tic.cc_tic, 29,
        "Must read only IINST1 (34-5=29) while SinglePhaseDetected==1"
    );

    // 4. Domestic 2P+T is blocked during TIC HP in FM:1
    let mut eng_dom = new_stock_engine("058004", 1);
    eng_dom.set_tic_grid(TicGridInput {
        feed_mode: TicFeedMode::Historic1200,
        isousc: 45,
        iinst: [5, 0, 0],
        is_hc: false, // HP!
        ..Default::default()
    });
    eng_dom.advance(Duration::from_secs(1));
    eng_dom.event_dom_plug(true);
    eng_dom.advance(Duration::from_secs(8));
    assert_eq!(
        eng_dom.state.state, 'F',
        "Domestic 2P+T must stay held in State:F during TIC HP"
    );

    // 5. TICTM:1 inhibits load shedding
    let mut eng_tm = new_stock_engine("058001", 1);
    eng_tm.set_tic_grid(TicGridInput {
        feed_mode: TicFeedMode::Historic1200,
        isousc: 45,
        iinst: [42, 0, 0], // very low headroom (CCTIC < 8)
        is_hc: false,      // HP!
        ..Default::default()
    });
    eng_tm.handle_command("TICTM:1");
    eng_tm.event_plug();
    eng_tm.advance(Duration::from_secs(5));
    assert_eq!(eng_tm.state.state, 'C');
    assert!(!eng_tm.board.tic.t2s_shed_active);
    assert!(!eng_tm.board.tic.overload_125pct);
}

#[test]
fn test_m7_supervisor_command_side_effects() {
    // 1. BTOK / BTNOK invoke factoryResetEEPROM()
    let mut eng_bt = new_stock_engine("058001", 1);
    eng_bt.handle_command("CCEl:16");
    eng_bt.handle_command("CCBLES:12");
    eng_bt.handle_command("CCBLESh:14");
    eng_bt.board.eeprom.sleep_mode = true;
    eng_bt.board.eeprom.op_mode = greenup_simulator::profile::OpMode::Ocpp;
    assert_eq!(eng_bt.handle_command("BTNOK"), vec!["BT:0"]);
    assert_eq!(eng_bt.board.eeprom.cc_el, eng_bt.board.ccs);
    assert_eq!(eng_bt.board.cc_bles, eng_bt.board.ccs);
    assert_eq!(eng_bt.board.cc_blesh, eng_bt.board.ccs);
    assert!(!eng_bt.board.eeprom.sleep_mode);
    assert_eq!(
        eng_bt.board.eeprom.op_mode,
        greenup_simulator::profile::OpMode::DirectCharge
    );

    // 2. Side: expects decimal ASCII (48/49); Side:0 forces '1' (49)
    let mut eng_side = new_stock_engine("058001", 1);
    assert_eq!(eng_side.handle_command("Side:0"), vec!["Side:49"]);
    assert_eq!(eng_side.handle_command("Side:48"), vec!["Side:48"]);
    assert_eq!(eng_side.handle_command("Side:49"), vec!["Side:49"]);

    // 3. SOK in State:B enters State:Y WITHOUT emitting WT: ticket
    let mut eng_sok = new_stock_engine("058001", 1);
    eng_sok.event_plug();
    assert_eq!(eng_sok.state.state, 'B');
    let f_sok = eng_sok.handle_command("SOK");
    assert_eq!(eng_sok.state.state, 'Y');
    assert!(
        !f_sok.iter().any(|x| x.starts_with("WT:")),
        "SOK in State:B must not emit WT: ticket: {:?}",
        f_sok
    );

    // 4. OCPP mode: Unlock emits RFIDAF:3 and SNOK emits OCPPStatus:
    let mut eng_ocpp = new_stock_engine("058001", 1);
    eng_ocpp.board.ocpp_mode = true;
    eng_ocpp.event_plug();
    let f_unlk = eng_ocpp.handle_command("Unlock");
    assert!(f_unlk.contains(&"RFIDAF:3".to_string()));
    eng_ocpp.handle_command("SOK");
    let f_snok = eng_ocpp.handle_command("SNOK");
    assert!(f_snok.iter().any(|x| x.starts_with("OCPPStatus:")));

    // 5. HardwareVersion: / WeekYearProduction: copy raw chars without stripping 'V'/'.'/'W'
    let mut eng_id = new_stock_engine("058001", 1);
    assert_eq!(
        eng_id.handle_command("HardwareVersion:030201"),
        vec!["HardwareVersion:V03.02.01"]
    );
    assert_eq!(
        eng_id.handle_command("HardwareVersion:V03.02.01"),
        vec!["HardwareVersion:VV0.3..02"]
    );
    assert_eq!(
        eng_id.handle_command("WeekYearProduction:1226"),
        vec!["WeekYearProduction:12W26"]
    );

    // 6. DIP3 / DIP4 read at boot
    let mut cfg = EngineConfig::for_reference("058001", 1).with_deterministic_noise(false);
    cfg.dip_switches = [false, false, true, false];
    let eng_dip = AtmegaEngine::new(cfg);
    assert!(eng_dip.board.charge_authorized_fm2);
    assert_eq!(eng_dip.board.computed_fm_code(), 2);

    // 7. service mode blocks supervisor commands
    let mut eng_srv = new_stock_engine("058001", 1);
    assert_eq!(
        eng_srv.handle_command("service"),
        vec!["---service menu---"]
    );
    assert!(eng_srv.handle_command("State?").is_empty());
}

#[test]
fn test_m1_to_m9_minor_fidelity_fixes() {
    // m1: Domestic unplug in State:F accumulates WT (not CT); E:0011 in G/H accumulates CT (not WT)
    let mut eng_f = new_stock_engine("058004", 1);
    eng_f.event_dom_plug(true);
    eng_f.advance(Duration::from_secs(3));
    let f_wt = eng_f.event_dom_plug(false);
    let ticket_f = f_wt.iter().find(|x| x.starts_with("WT:")).unwrap();
    let p: Vec<&str> = ticket_f.split(':').collect();
    assert_eq!(p[3], "3", "State:F exit must record 3s in WT: {}", ticket_f);
    assert_eq!(p[7], "0", "State:F exit must record 0s in CT: {}", ticket_f);

    let mut eng_ov = new_stock_engine("058004", 1);
    eng_ov.event_dom_plug(true);
    eng_ov.advance(Duration::from_secs(8)); // F -> H
    assert_eq!(eng_ov.state.state, 'H');
    eng_ov.board.physics.dom_load_amps = 25.0; // >= 19.2A triggers E:0011 after 8s
    let f_ov = eng_ov.advance(Duration::from_secs(12));
    let ticket_ov = f_ov
        .iter()
        .find(|x| x.starts_with("WT:"))
        .expect("E:0011 must emit DOM WT ticket");
    let po: Vec<&str> = ticket_ov.split(':').collect();
    let ct_s: u32 = po[7].parse().unwrap();
    assert!(
        ct_s >= 7,
        "E:0011 in State:H must record charge duration in CT: {}",
        ticket_ov
    );

    // m2: Fast PWM OCR3A math (pwm + 1) / 250 * 100 * 0.6
    let inp = greenup_simulator::setpoint::SetpointInputs {
        ccs: 32,
        cc_ca: 32,
        cp_direct_request: false,
        tic_enabled: false,
        cc_tic: 32,
        kit_com: true,
        cc_bles: 32,
        modbus_limit_flag: false,
        cc_blesh: 32,
        cc_el: 32,
        cc_co: 16,
        is_single_phase: true,
        single_phase_detected: true,
    };
    let res = greenup_simulator::setpoint::compute_setpoint(inp);
    assert_eq!(res.pwm_ocr, 66);
    assert!(
        (res.pwm_advertised_amps - 16.08).abs() < 0.01,
        "Expected (66+1)/250*60 = 16.08A, got {}",
        res.pwm_advertised_amps
    );

    // m3: Invalid PP cable capacity is ignored (EVPlugged stays false)
    let mut eng_pp = new_stock_engine("058001", 1);
    eng_pp.event_plug_with_cable(17);
    assert!(!eng_pp.board.physics.ev_plugged);
    assert_eq!(eng_pp.state.state, 'A');
    eng_pp.event_plug_with_cable(32);
    assert!(eng_pp.board.physics.ev_plugged);
    assert_eq!(eng_pp.state.state, 'B');

    // m4: State:W ramps current down at 15 A/s instead of snapping to 0 immediately
    let mut eng_w = new_stock_engine("058001", 1);
    eng_w.handle_command("CC:32");
    eng_w.event_plug();
    eng_w.advance(Duration::from_secs(5));
    eng_w.event_charge();
    eng_w.advance(Duration::from_secs(10));
    let i_before = eng_w.state.measured_current;
    assert!(i_before > 25.0);
    eng_w.handle_command("SBNOK");
    assert_eq!(eng_w.state.state, 'W');
    eng_w.advance(Duration::from_millis(500));
    assert!(
        eng_w.state.measured_current > 10.0 && eng_w.state.measured_current < i_before,
        "State:W must ramp down smoothly, before={}, after 500ms={}",
        i_before,
        eng_w.state.measured_current
    );

    // m5: Diode fault E:0009 checked only at CP=6V (not 9V); jammed lock -> E:0002
    let mut eng_d = new_stock_engine("058001", 1);
    eng_d.event_plug();
    eng_d.advance(Duration::from_secs(5)); // State:C at CP=9V
    assert_eq!(eng_d.state.state, 'C');
    eng_d.set_diode_ok(false);
    assert_eq!(eng_d.state.state, 'C', "E:0009 must NOT fire while CP=9V");
    eng_d.set_cp_level(greenup_simulator::physics::CpLevel::V6);
    assert_eq!(eng_d.state.state, 'R');
    assert_eq!(eng_d.state.error_code, "0009");

    // m6: State:R stops auto-rebooting when FaultCount >= 4 or in External/OCPP mode
    let mut eng_r = new_stock_engine("058001", 1);
    eng_r.board.eeprom.fault_count = 4;
    eng_r.board.error_code = "0010".to_string();
    eng_r.board.state = 'R';
    eng_r.board.fault_latched = true;
    eng_r.board.fault_time_ms = eng_r.board.now_ms;
    eng_r.advance(Duration::from_secs(7));
    assert_eq!(
        eng_r.state.state, 'R',
        "State:R must stay latched when FaultCount >= 4"
    );

    // m7: Boot in sleep mode emits E:0000, State:A, RaspberryPi?, State:Y
    let mut eng_slp = new_stock_engine("058001", 1);
    eng_slp.board.eeprom.sleep_mode = true;
    let boot = eng_slp.board.boot_frames();
    assert_eq!(boot, vec!["E:0000", "State:A", "RaspberryPi?", "State:Y"]);

    // m7: FM:6 (OCPP) enables kit_com at boot
    let mut eeprom_ocpp = greenup_simulator::profile::EepromState::from_config(
        &EngineConfig::for_reference("058001", 1),
    );
    eeprom_ocpp.op_mode = greenup_simulator::profile::OpMode::Ocpp;
    let st_ocpp = greenup_simulator::fsm::BoardState::from_eeprom(
        EngineConfig::for_reference("058001", 1),
        eeprom_ocpp,
    );
    assert!(st_ocpp.kit_com);

    // m8: ModbusEMA:1 emits Freq/Volt/DLMCI/Ener/MP at 1 Hz
    let mut eng_em = new_stock_engine("058001", 1);
    eng_em.handle_command("ModbusEMA:1");
    let f_em = eng_em.advance(Duration::from_secs(1));
    assert!(f_em.iter().any(|x| x.starts_with("Freq:")));
    assert!(f_em.iter().any(|x| x.starts_with("Volt:")));
    assert!(f_em.iter().any(|x| x.starts_with("DLMCI:")));
    assert!(f_em.iter().any(|x| x.starts_with("Ener:")));
    assert!(f_em.iter().any(|x| x.starts_with("MP:")));

    // m9: Default ModbusB == 3, OCPPCTO == 60_000, Dec:0 suppressed in State:A, front button events
    let eng_def = new_stock_engine("058001", 1);
    assert_eq!(eng_def.board.eeprom.modbus_baud, 3);
    assert_eq!(eng_def.board.ocpp_cto_ms, 60_000);

    let mut eng_btn = new_stock_engine("058001", 1);
    let f_short = eng_btn.event_button_short();
    assert!(f_short.contains(&"SBF:1".to_string()));
    assert!(eng_btn.board.sb);
    eng_btn.event_button_long();
    assert!(eng_btn.board.aux_relay);

    let mut eng_dec = new_stock_engine("058001", 1);
    eng_dec.board.dec_ms = 1000;
    let f_dec_a = eng_dec.advance(Duration::from_secs(2));
    assert!(
        !f_dec_a.contains(&"Dec:0".to_string()),
        "Dec:0 must not fire in State:A: {:?}",
        f_dec_a
    );
}
