use crate::fsm::BoardState;
use crate::profile::OpMode;
use crate::setpoint::format_cc_tenths;
use crate::tic::TicOperatingMode;

/// Processes a single ASCII command line received on `Serial1` (`V01.19.02` protocol).
pub fn handle_serial_command(st: &mut BoardState, raw_cmd: &str) -> Vec<String> {
    let cmd = raw_cmd.trim_end_matches('\r');
    if cmd.is_empty() {
        return vec![];
    }

    // 1. Service / Production mode transitions (handled before supervisor check)
    if cmd.starts_with("service") {
        st.service_mode = true;
        st.prod_mode = false;
        return vec!["---service menu---".to_string()];
    }
    if cmd.starts_with("prodModeOK") {
        st.service_mode = false;
        st.prod_mode = true;
        st.state = 'Z';
        return vec!["prodMode:OK*".to_string()];
    }
    if st.prod_mode {
        if cmd.starts_with("prodModeNOK") {
            st.service_mode = false;
            st.prod_mode = false;
            st.state = 'A';
            let mut out = vec!["prodMode:NOK*".to_string()];
            out.extend(st.soft_reboot());
            return out;
        }
        return handle_prod_mode(st, cmd);
    }
    if st.service_mode {
        // serial1_commands.cpp: serviceMenu() blocks supervisor commands
        return vec![];
    }

    // 2. Pre-handshake commands
    if !st.kit_com {
        if cmd.starts_with("RaspberryPiModeOK") {
            st.kit_com = true;
            let mut out = Vec::with_capacity(5);
            for (idx, &dip) in st.config.dip_switches.iter().enumerate() {
                out.push(format!("DIP{}:{}", idx + 1, if dip { 1 } else { 0 }));
            }
            out.push(format!(
                "Initialized:{}",
                if st.initialized { 1 } else { 0 }
            ));
            st.initialized = false;
            return out;
        }
        if cmd.starts_with("RaspberryPiMode?") {
            return vec![format!(
                "RaspberryPiMode:{}",
                if st.kit_com { 1 } else { 0 }
            )];
        }
        return vec![];
    }

    // 3. Supervisor active: Queries ('?') vs Setters/Actions
    if let Some(q) = cmd.strip_suffix('?') {
        return handle_query(st, q);
    }

    handle_setter(st, cmd)
}

fn handle_prod_mode(st: &mut BoardState, cmd: &str) -> Vec<String> {
    if cmd == "testbouton" {
        return vec!["B:ok*".to_string()];
    }
    if cmd == "testalimentation" {
        return vec![if st.physics.mains_present {
            "G:ok*".to_string()
        } else {
            "G230V:nok*".to_string()
        }];
    }
    if cmd == "testmoteur" {
        return vec![if st.physics.lock_jammed {
            "FV:nok*".to_string()
        } else {
            "F:ok*".to_string()
        }];
    }
    if cmd == "test6mA" {
        return vec![if st.physics.rcd_6ma_fault {
            "test6mA:NOK*".to_string()
        } else {
            "test6mA:OK*".to_string()
        }];
    }
    if let Some(v) = cmd.strip_prefix("testCP:") {
        let expected = format!("{}V", st.physics.cp_level.volts());
        return vec![if v == expected {
            format!("ok:{}*", v)
        } else {
            format!("nok:{}*", v)
        }];
    }
    if let Some(v) = cmd.strip_prefix("testPP:") {
        let expected = format!("{}A", st.physics.cable_pp_amps);
        return vec![if v == expected {
            format!("ok:{}*", v)
        } else {
            format!("nok:{}*", v)
        }];
    }
    if cmd == "Reference?" {
        return vec![format!("Reference:{}*", st.eeprom.reference)];
    }
    if cmd == "SerialNumber?" {
        return vec![format!("SerialNumber:{}*", st.eeprom.serial_number)];
    }
    if cmd == "Side?" {
        let side_str = if st.eeprom.side_char == b'0' {
            "Left"
        } else {
            "Right"
        };
        return vec![format!("Side:{}*", side_str)];
    }
    vec![]
}

fn handle_query(st: &mut BoardState, q: &str) -> Vec<String> {
    match q {
        "T2C" => vec![format!("T2C:{}", b01(st.t2c))],
        "2PC" => vec![format!("2PC:{}", b01(st.dom_2pc))],
        "T2F" => vec![format!("T2F:{}", b01(st.t2f))],
        "2PF" => vec![format!("2PF:{}", b01(st.dom_2pf))],
        "CAU" => {
            // Stock V01.19.02 quirk: if T2S & DOM auth flags differ, resets both to 0!
            if st.dom_charge_auth && st.t2s_charge_auth {
                vec!["CAU:1".to_string()]
            } else if !st.dom_charge_auth && !st.t2s_charge_auth {
                vec!["CAU:0".to_string()]
            } else {
                st.dom_charge_auth = false;
                st.t2s_charge_auth = false;
                vec!["CAU:0".to_string()]
            }
        }
        "SB" => vec![format!("SB:{}", b01(st.sb))],
        "BT" => vec![format!("BT:{}", b01(st.eeprom.ble_enabled))],
        "Calendar" | "calendar" => format_calendar(st),
        "D" => vec![format!("D:{}", b01(st.aux_relay))],
        "Dec" => {
            let mins = if st.dec_ms > 0 {
                let target = st.deferred_ref_ms.saturating_add(st.dec_ms);
                target.saturating_sub(st.now_ms) / 60_000
            } else {
                0
            };
            vec![format!("Dec:{}", mins)]
        }
        "PA" => vec![format!("PA:{}", b01(st.pa))],
        "PAFC" => vec![format!("PAFC:{}", b01(st.pafc))],
        "CC" => {
            if st.config.profile.is_custom() {
                let t = if st.cc == 0 {
                    (st.ccs as u16) * 10
                } else {
                    st.cc_tenths
                };
                vec![format_cc_tenths(t)]
            } else {
                let v = if st.cc == 0 { st.ccs } else { st.cc };
                vec![format!("CC:{:02}", v)]
            }
        }
        "CCCa" => vec![format!("CCCa:{:02}", st.cc_ca)],
        "CCS" => vec![format!("CCS:{:02}", st.ccs)],
        "CCEl" => vec![format!("CCEl:{:02}", st.eeprom.cc_el)],
        "CCSL1" => vec![format!("CCSL1:{:02}", st.ccsl[0])],
        "CCSL2" => vec![format!("CCSL2:{:02}", st.ccsl[1])],
        "CCSL3" => vec![format!("CCSL3:{:02}", st.ccsl[2])],
        "CCSL4" => vec![format!("CCSL4:{:02}", st.ccsl[3])],
        "CCI" => vec![st.format_cci_3p()],
        "State" => vec![format!("State:{}", st.state)],
        "E" => vec![format!("E:{}", st.error_code)],
        "FCS" => vec![format!("FCS:{}", b01(st.fcs))],
        "Reference" => vec![format!("Reference:{}", st.eeprom.reference)],
        "SoftwareVersion" => vec![format!("SoftwareVersion:{}", st.eeprom.software_version)],
        "HardwareVersion" => vec![format!("HardwareVersion:{}", st.eeprom.hardware_version)],
        "WeekYearProduction" => vec![format!(
            "WeekYearProduction:{}",
            st.eeprom.week_year_production
        )],
        "SerialNumber" => vec![format!("SerialNumber:{}", st.eeprom.serial_number)],
        "MacAdr" => vec![format!("MacAdr:{}", st.mac_adr)],
        // Stock quirk: prints uint8 ASCII code (49 = '1', 48 = '0')
        "Side" => vec![format!("Side:{}", st.eeprom.side_char)],
        "Slp" => vec![format!("Slp:{}", b01(st.state == 'Y'))],
        "FM" => vec![format!("FM:{}", st.computed_fm_code())],
        "FM2" => {
            if st.modbus_limit_flag || st.external_mode || st.ocpp_mode {
                st.charge_authorized_fm2 = false;
                st.onoff_contact_mode = false;
                vec!["FM2F:0".to_string()]
            } else {
                let mask =
                    (st.charge_authorized_fm2 as u8) | ((st.onoff_contact_mode as u8) << 1);
                vec![format!("FM2:{}", mask)]
            }
        }
        "KitCom" => vec![format!("KitCom:{}", b01(st.kit_com))],
        "CP" => vec![format!("CP:{}", st.physics.cp_level.volts())],
        "PP" => vec![format!("PP:{}", st.physics.cable_pp_amps)],
        "DOM" => vec![format!("DOM:{}", b01(st.physics.dom_plug_present))],
        "CCBLES" => vec![format!("CCBLES:{}", st.cc_bles)],
        "CCBLESh" => vec![format!("CCBLESh:{}", st.cc_blesh)],
        "CCTIC" => vec![format!("CCTIC:{}", st.tic.cc_tic)],
        "CCCo" => vec![format!("CCCo:{}", st.cc_co)],
        "OCPPPS" => vec![format!("OCPPStatus:{}", st.compute_ocpp_status())],
        "ModbusAddr" => vec![format!("ModbusAddr:{}", st.eeprom.modbus_addr)],
        "ModbusEMA" => vec![format!("ModbusEMA:{}", b01(st.eeprom.modbus_ema))],
        "ModbusDLMA" => vec![format!("ModbusDLMA:{}", b01(st.eeprom.modbus_dlma))],
        "ModbusP" => vec![format!("ModbusP:{}", st.eeprom.modbus_parity)],
        "ModbusB" => vec![format!("ModbusB:{}", st.eeprom.modbus_baud)],
        "ModbusSB" => vec![format!("ModbusSB:{}", st.eeprom.modbus_sb)],
        "EM" => {
            // supervisor_commands.cpp:510-529: EM? updates EMStatusBit1 and clears EMStatusBit0 when AuxRelay=1
            if st.physics.dry_contact_hc {
                st.prev_em_bits[1] = true;
            }
            if st.aux_relay {
                st.prev_em_bits[2] = false;
            }
            vec![
                format!("EM:{}XX", b01(st.physics.dry_contact_onoff)),
                format!("EM:X{}X", b01(st.physics.dry_contact_hc)),
                format!("EM:XX{}", b01(st.aux_relay)),
            ]
        }
        "Initialized" => {
            let v = st.initialized;
            st.initialized = false;
            vec![format!("Initialized:{}", b01(v))]
        }
        "RFIDE" => vec![format!("RFIDE:{}", b01(st.rfid_e))],
        "RFIDUM" => vec![format!("RFIDUM:{}", b01(st.rfid_um))],
        "RFIDA" => vec![format!("RFIDA:{}", st.rfid_a)],
        "About" if st.config.profile.is_custom() => vec![format!(
            "About:Custom FW patch {} (based on official V01.19.02) | Author: BolzaW | https://github.com/BolzaW/greenup-flash",
            st.eeprom.software_version
        )],
        "TICMode" if st.config.profile.is_custom() => {
            vec![format!("TICMode:{}", st.tic.tic_op_mode.code())]
        }
        "SessionCount" if st.config.profile.has_eeprom_counters() => {
            vec![format!("SessionCount:{}", st.eeprom.session_count)]
        }
        "TotalEnergy" if st.config.profile.has_eeprom_counters() => {
            vec![format!("TotalEnergy:{}", st.eeprom.total_energy_wh)]
        }
        "TICInfo" if st.config.profile.is_custom() => {
            if st.config.profile.has_tic_loss_expiry() {
                st.tic.check_signal_loss_timeout(st.now_ms);
            }
            if st.tic.tic_op_mode != TicOperatingMode::Disabled
                && st.tic.grid.feed_mode != crate::tic::TicFeedMode::Absent
                && !st.tic.frame_seen
            {
                let avg_a = st.physics.measured_currents[0];
                st.tic.evaluate_custom(
                    st.now_ms,
                    st.config.phases == 1,
                    avg_a,
                    st.t2s_session_active || st.dom_session_active,
                    st.is_dom_charge(),
                );
            }
            vec![st.tic.format_tic_info(
                st.config.phases == 1,
                st.config.profile.has_tic_loss_expiry(),
            )]
        }
        _ => vec![format!("Default:{}?", q)],
    }
}

fn handle_setter(st: &mut BoardState, cmd: &str) -> Vec<String> {
    // Handshake & Heartbeat
    if cmd.starts_with("RaspberryPiModeOK") {
        let mut out = vec![format!("Side:{}", st.eeprom.side_char)];
        for (idx, &dip) in st.config.dip_switches.iter().enumerate() {
            out.push(format!("DIP{}:{}", idx + 1, if dip { 1 } else { 0 }));
        }
        return out;
    }
    if cmd == "ping" {
        return vec!["pong".to_string()];
    }

    // Socket enables & forcing
    if cmd == "T2COK" {
        st.t2c = true;
        return vec!["T2C:1".to_string()];
    }
    if cmd == "T2CNOK" {
        st.t2c = false;
        return vec!["T2C:0".to_string()];
    }
    if cmd == "2PCOK" {
        st.dom_2pc = true;
        return vec!["2PC:1".to_string()];
    }
    if cmd == "2PCNOK" {
        st.dom_2pc = false;
        return vec!["2PC:0".to_string()];
    }
    if cmd == "T2FOK" {
        st.t2f = true;
        return vec!["T2F:1".to_string()];
    }
    if cmd == "T2FNOK" {
        st.t2f = false;
        return vec!["T2F:0".to_string()];
    }
    if cmd == "2PFOK" {
        st.dom_2pf = true;
        return vec!["2PF:1".to_string()];
    }
    if cmd == "2PFNOK" {
        st.dom_2pf = false;
        return vec!["2PF:0".to_string()];
    }

    // Current setpoints
    if st.config.profile.is_custom() {
        if let Some(arg) = cmd.strip_prefix("CC:") {
            if let Some(tenths) = parse_tenths_flexible(arg) {
                let rounded = ((tenths + 5) / 10) as u8;
                st.cc_co = rounded;
                st.cc_co_tenths = tenths;
                if matches!(st.state, 'C' | 'D' | 'E' | 'I') {
                    return st.recompute_setpoint(true);
                }
                return vec![format_cc_tenths(tenths)];
            } else {
                return vec!["CC:NOK".to_string()];
            }
        }
        if let Some(arg) = cmd.strip_prefix("TICMode:") {
            let trimmed = arg.trim();
            if trimmed.len() == 1 {
                if let Ok(code) = trimmed.parse::<u8>() {
                    if let Some(mode) = TicOperatingMode::from_code(code) {
                        st.tic.set_custom_mode(mode);
                        return vec![format!("TICMode:{}", code)];
                    }
                }
            }
            return vec!["TICMode:NOK".to_string()];
        }
    } else if let Some(val) = parse_stock_2char_after_prefix(cmd, "CC:") {
        st.cc_co = val;
        st.cc_co_tenths = (val as u16) * 10;
        if matches!(st.state, 'C' | 'D' | 'E' | 'I') {
            return st.recompute_setpoint(true);
        }
        return vec![format!("CC:{:02}", st.cc_co)];
    }
    if let Some(val) = parse_stock_2char_after_prefix(cmd, "CCS:") {
        st.ccs = val;
        let mut out = vec![format!("CCS:{:02}", st.ccs)];
        if matches!(st.state, 'C' | 'D' | 'E' | 'I') {
            out.extend(st.recompute_setpoint(true));
        }
        return out;
    }
    if let Some(val) = parse_stock_2char_after_prefix(cmd, "CCEl:") {
        st.eeprom.cc_el = val;
        let mut out = vec![format!("CCEl:{:02}", st.eeprom.cc_el)];
        if matches!(st.state, 'C' | 'D' | 'E' | 'I') {
            out.extend(st.recompute_setpoint(true));
        }
        return out;
    }

    // Sleep mode SOK / SNOK
    if cmd == "SOK" {
        st.eeprom.sleep_mode = true;
        let mut out = vec!["Slp:1".to_string()];
        match st.state {
            'D' | 'E' => {
                st.enter_w_deceleration('Y', &mut out);
            }
            'G' | 'H' => {
                st.physics.contactor2_closed = false;
                st.physics.measured_currents = [0.0; 3];
                st.dom_charge_cumul_ms += st.now_ms.saturating_sub(st.dom_charge_start_ms);
                st.close_dom_session(&mut out);
                st.state = 'Y';
                out.push("State:Y".to_string());
            }
            'B' | 'C' | 'I' | 'J' => {
                // supervisor_commands.cpp:662-686: SOK in B/C/I/J enters State:Y WITHOUT closing T2S session (no WT:)
                st.physics.cp_pwm_ocr = 255;
                if st.physics.lock_jammed && st.physics.t2s_locked {
                    st.error_code = "0002".to_string();
                    st.state = 'R';
                    st.fault_latched = true;
                    st.fault_time_ms = st.now_ms;
                    out.push("E:0002".to_string());
                    out.push("State:R".to_string());
                } else {
                    st.physics.t2s_locked = false;
                    st.state = 'Y';
                    out.push("State:Y".to_string());
                }
            }
            'F' => {
                st.physics.cp_pwm_ocr = 255;
                if st.physics.lock_jammed && st.physics.t2s_locked {
                    st.error_code = "0002".to_string();
                    st.state = 'R';
                    st.fault_latched = true;
                    st.fault_time_ms = st.now_ms;
                    out.push("E:0002".to_string());
                    out.push("State:R".to_string());
                } else {
                    st.physics.t2s_locked = false;
                    st.close_dom_session(&mut out);
                    st.state = 'Y';
                    out.push("State:Y".to_string());
                }
            }
            _ => {
                st.state = 'Y';
                out.push("State:Y".to_string());
            }
        }
        return out;
    }
    if cmd == "SNOK" {
        st.eeprom.sleep_mode = false;
        let mut out = vec!["Slp:0".to_string()];
        if st.state == 'Y' {
            st.sb = false;
            st.eeprom.fault_count = 0;
            st.state = 'A';
            out.push("State:A".to_string());
            if st.ocpp_mode {
                // supervisor_commands.cpp:775-787: OCPP mode emits OCPPStatus: after State:A
                out.push(format!("OCPPStatus:{}", st.compute_ocpp_status()));
            }
        }
        return out;
    }

    // Unlock
    if cmd == "Unlock" {
        let mut out = Vec::new();
        match st.state {
            'D' | 'E' => {
                st.enter_w_deceleration('A', &mut out);
            }
            'B' | 'C' | 'I' | 'J' => {
                st.physics.cp_pwm_ocr = 255;
                st.close_t2s_session(&mut out);
                if st.physics.lock_jammed {
                    st.error_code = "0002".to_string();
                    st.state = 'R';
                    st.fault_latched = true;
                    st.fault_time_ms = st.now_ms;
                    out.push("E:0002".to_string());
                    out.push("State:R".to_string());
                } else {
                    st.physics.t2s_locked = false;
                    st.eeprom.fault_count = 0;
                    st.state = 'A';
                    out.push("Unlock".to_string());
                    out.push("State:A".to_string());
                }
            }
            _ => {}
        }
        if st.ocpp_mode {
            // supervisor_commands.cpp:858-867: OCPP mode clears badge and emits RFIDAF:3
            st.badge_accepted = false;
            st.rfid_a = 3;
            out.push("RFIDAF:3".to_string());
        }
        return out;
    }

    // Start/Stop button
    if cmd == "SBOK" {
        if st.state == 'A' {
            return vec![format!("SBF:{}", b01(st.sb))];
        }
        st.sb = true;
        return vec!["SB:1".to_string()];
    }
    if cmd == "SBNOK" {
        if st.state == 'A' {
            return vec![format!("SBF:{}", b01(st.sb))];
        }
        st.sb = false;
        return vec!["SB:0".to_string()];
    }

    // Bluetooth (supervisor_commands.cpp:890-905: also calls factoryResetEEPROM())
    if cmd == "BTOK" {
        st.eeprom.ble_enabled = true;
        apply_factory_reset_eeprom(st);
        return vec!["BT:1".to_string()];
    }
    if cmd == "BTNOK" {
        st.eeprom.ble_enabled = false;
        apply_factory_reset_eeprom(st);
        return vec!["BT:0".to_string()];
    }

    // Derogation
    if cmd == "DOK" {
        st.aux_relay = true;
        return vec!["D:1".to_string()];
    }
    if cmd == "DNOK" {
        st.aux_relay = false;
        return vec!["D:0".to_string()];
    }

    // Charge Authorization
    if cmd == "CAUOK" {
        st.dom_charge_auth = true;
        st.t2s_charge_auth = true;
        return vec!["CAU:1".to_string()];
    }
    if cmd == "CAUNOK" {
        st.dom_charge_auth = false;
        st.t2s_charge_auth = false;
        return vec!["CAU:0".to_string()];
    }

    // Planning Authorization
    if cmd == "PAOK" {
        st.pa = true;
        return vec!["PA:1".to_string()];
    }
    if cmd == "PANOK" {
        st.pa = false;
        return vec!["PA:0".to_string()];
    }
    if cmd == "PAFCOK" {
        st.pafc = true;
        return vec!["PAFC:1".to_string()];
    }
    if cmd == "PAFCNOK" {
        st.pafc = false;
        return vec!["PAFC:0".to_string()];
    }

    // RFID / OCPP
    if cmd == "RFIDEOK" {
        st.rfid_e = true;
        st.rfid_a = 2;
        st.badge_accepted = false;
        st.rfid_inhibit_unlock = false;
        return vec!["RFIDE:1".to_string(), "RFIDAF:2".to_string()];
    }
    if cmd == "RFIDENOK" {
        st.rfid_e = false;
        st.rfid_a = 2;
        st.badge_accepted = false;
        st.rfid_inhibit_unlock = false;
        return vec!["RFIDE:0".to_string(), "RFIDAF:2".to_string()];
    }
    if cmd == "RFIDUMOK" {
        st.rfid_um = true;
        return vec!["RFIDUM:1".to_string()];
    }
    if cmd == "RFIDUMNOK" {
        st.rfid_um = false;
        return vec!["RFIDUM:0".to_string()];
    }
    if let Some(arg) = cmd.strip_prefix("RFIDA:") {
        let v = arg.trim().parse::<u8>().unwrap_or(0);
        st.rfid_a = v;
        if st.state == 'A' {
            if v == 1 {
                st.badge_accepted = true;
            } else if v == 2 || v == 3 {
                st.badge_accepted = false;
                st.rfid_inhibit_unlock = false;
            }
            return vec![format!("RFIDA:{}", v)];
        } else if v == 4 {
            st.rfid_inhibit_unlock = true;
            return vec!["RFIDAF:4".to_string()];
        } else {
            st.rfid_inhibit_unlock = false;
            st.badge_accepted = false;
            st.rfid_a = 3;
            return vec!["RFIDAF:3".to_string()];
        }
    }
    if let Some(id) = cmd.strip_prefix("RFIDId:") {
        if id.len() < 3 && st.rfid_um {
            st.badge_accepted = false;
            st.rfid_a = 2;
            return vec![format!("RFIDId:{}", id), "RFIDAF:2".to_string()];
        }
        st.badge_accepted = true;
        return vec![format!("RFIDId:{}", id)];
    }
    if let Some(id) = cmd.strip_prefix("RFIDIdLP:") {
        return vec![format!("RFIDIdLP:{}", id)];
    }
    if cmd == "OCPPPACOK" {
        st.ocpp_pac = true;
        return vec![];
    }
    if cmd == "OCPPPACNOK" {
        st.ocpp_pac = false;
        return vec![];
    }
    if let Some(v) = cmd.strip_prefix("OCPPCTO:") {
        if let Ok(ms) = v.trim().parse::<u32>() {
            st.ocpp_cto_ms = ms;
        }
        return vec![format!("OCPPCTO:{}", v.trim())];
    }

    // Deferred start Dec:<min> (FM:1 only)
    if let Some(arg) = cmd.strip_prefix("Dec:") {
        if !st.charge_authorized_fm2
            && !st.onoff_contact_mode
            && !st.modbus_limit_flag
            && !st.external_mode
            && !st.ocpp_mode
        {
            if let Ok(mins) = arg.trim().parse::<u16>() {
                st.dec_ms = match mins {
                    0 => 0,
                    1..=180 => 10_800_000,
                    181..=360 => 21_600_000,
                    361..=540 => 32_400_000,
                    _ => st.dec_ms,
                };
                st.deferred_ref_ms = st.now_ms;
            }
        }
        return vec![format!("Dec:{}", st.dec_ms / 60_000)];
    }

    // Functioning mode FM:<1..6>
    if let Some(arg) = cmd.strip_prefix("FM:") {
        let mode = arg.trim().parse::<u8>().unwrap_or(1);
        let mut out = Vec::new();
        st.aux_relay = false;
        st.dec_ms = 0;
        match mode {
            2 => {
                out.push("FM:2".to_string());
                let fm2_mask =
                    (st.charge_authorized_fm2 as u8) | ((st.onoff_contact_mode as u8) << 1);
                out.push(format!("FM2:{}", fm2_mask));
                st.tic.enabled = st.config.has_tic && !st.eeprom.modbus_ema;
                st.modbus_limit_flag = false;
                st.external_mode = false;
                st.ocpp_mode = false;
                st.dom_charge_auth = true;
                st.t2s_charge_auth = true;
                st.cc_co = st.ccs;
                st.cc_co_tenths = (st.ccs as u16) * 10;
                st.tic.cc_tic = st.ccs;
                st.eeprom.op_mode = OpMode::RemoteControl;
            }
            4 => {
                out.push("FM:4".to_string());
                st.charge_authorized_fm2 = false;
                st.onoff_contact_mode = false;
                st.tic.enabled = st.config.has_tic && !st.eeprom.modbus_ema;
                st.modbus_limit_flag = true;
                st.external_mode = false;
                st.ocpp_mode = false;
                st.dom_charge_auth = true;
                st.t2s_charge_auth = true;
                st.eeprom.op_mode = OpMode::Programming;
            }
            5 => {
                out.push("FM:5".to_string());
                st.charge_authorized_fm2 = false;
                st.onoff_contact_mode = false;
                st.tic.enabled = false;
                st.modbus_limit_flag = false;
                st.external_mode = true;
                st.ocpp_mode = false;
                st.dom_charge_auth = false;
                st.t2s_charge_auth = false;
                st.cc_co = st.ccs;
                st.cc_co_tenths = (st.ccs as u16) * 10;
                st.tic.cc_tic = st.ccs;
                st.eeprom.op_mode = OpMode::Modbus;
                st.eeprom.ble_enabled = false;
                st.eeprom.modbus_ema = false;
                st.eeprom.modbus_dlma = false;
                out.push("ModbusEMA:0".to_string());
                out.push("ModbusDLMA:0".to_string());
            }
            6 => {
                out.push("FM:6".to_string());
                st.charge_authorized_fm2 = false;
                st.onoff_contact_mode = false;
                st.tic.enabled = false;
                st.modbus_limit_flag = false;
                st.external_mode = false;
                st.ocpp_mode = true;
                st.dom_charge_auth = false;
                st.t2s_charge_auth = false;
                st.cc_co = st.ccs;
                st.cc_co_tenths = (st.ccs as u16) * 10;
                st.tic.cc_tic = st.ccs;
                st.eeprom.op_mode = OpMode::Ocpp;
                st.eeprom.ble_enabled = false;
                st.eeprom.modbus_dlma = false;
                out.push("ModbusDLMA:0".to_string());
            }
            _ => {
                out.push("FM:1".to_string());
                st.charge_authorized_fm2 = false;
                st.onoff_contact_mode = false;
                st.tic.enabled = st.config.has_tic && !st.eeprom.modbus_ema;
                st.modbus_limit_flag = false;
                st.external_mode = false;
                st.ocpp_mode = false;
                st.dom_charge_auth = true;
                st.t2s_charge_auth = true;
                st.cc_co = st.ccs;
                st.cc_co_tenths = (st.ccs as u16) * 10;
                st.tic.cc_tic = st.ccs;
                st.eeprom.op_mode = OpMode::DirectCharge;
            }
        }
        return out;
    }

    // FM2:<0..3|x>
    if let Some(arg) = cmd.strip_prefix("FM2:") {
        let a = arg.trim();
        if a == "x" {
            st.charge_authorized_fm2 = false;
            st.onoff_contact_mode = false;
            return vec!["FM2F:0".to_string()];
        }
        let mask = a.parse::<u8>().unwrap_or(0) & 0x03;
        if (mask & 0x01) != 0 && !st.charge_authorized_fm2 {
            st.aux_relay = false;
        }
        st.charge_authorized_fm2 = (mask & 0x01) != 0;
        st.onoff_contact_mode = (mask & 0x02) != 0;
        st.dec_ms = 0;
        return vec![format!("FM2:{}", mask)];
    }

    // UpdateAuth:<code>
    if let Some(arg) = cmd.strip_prefix("UpdateAuth:") {
        let trimmed = arg.trim();
        if st.config.profile.is_custom() {
            // custom_commands.cpp:842-866: strictly requires exactly 5 ASCII digits (no CRC16 fallback)
            let is_5_digits = trimmed.len() == 5 && trimmed.bytes().all(|b| b.is_ascii_digit());
            st.update_auth_armed = is_5_digits;
            return vec![if is_5_digits {
                "UpdateCodeOK".to_string()
            } else {
                "UpdateCodeNOK".to_string()
            }];
        }
        let expected = compute_update_auth_code(st);
        let supplied = trimmed.parse::<u16>().unwrap_or(u16::MAX);
        if supplied == expected {
            st.update_auth_armed = true;
            return vec!["UpdateCodeOK".to_string()];
        } else {
            st.update_auth_armed = false;
            return vec!["UpdateCodeNOK".to_string()];
        }
    }

    // Modbus settings
    if let Some(arg) = cmd.strip_prefix("ModbusAddr:") {
        let addr = arg.trim().parse::<u8>().unwrap_or(1);
        st.eeprom.modbus_addr = addr;
        return vec![format!("ModbusAddr:{}", addr)];
    }
    if let Some(arg) = cmd.strip_prefix("ModbusEMA:") {
        let en = arg.trim() == "1";
        st.eeprom.modbus_ema = en;
        let mut out = vec![format!("ModbusEMA:{}", arg.trim())];
        if en {
            st.tic.enabled = false;
        } else {
            st.eeprom.modbus_dlma = false;
            out.push("ModbusDLMA:0".to_string());
        }
        return out;
    }
    if let Some(arg) = cmd.strip_prefix("ModbusDLMA:") {
        st.eeprom.modbus_dlma = arg.trim() == "1";
        return vec![format!("ModbusDLMA:{}", b01(st.eeprom.modbus_dlma))];
    }
    if let Some(arg) = cmd.strip_prefix("ModbusP:") {
        st.eeprom.modbus_parity = arg.trim().parse::<u8>().unwrap_or(0);
        return vec![format!("ModbusP:{}", arg.trim())];
    }
    if let Some(arg) = cmd.strip_prefix("ModbusB:") {
        st.eeprom.modbus_baud = arg.trim().parse::<u8>().unwrap_or(2);
        return vec![format!("ModbusB:{}", arg.trim())];
    }
    if let Some(arg) = cmd.strip_prefix("ModbusSB:") {
        // Stock firmware parses from ':' -> evaluates to 0
        st.eeprom.modbus_sb = 0;
        return vec![format!("ModbusSB:{}", arg.trim())];
    }

    // Reset
    if cmd == "Reset" {
        let mut out = vec!["State:X".to_string()];
        out.extend(st.soft_reboot());
        return out;
    }

    // Diagnostic Test Modes
    if let Some(arg) = cmd.strip_prefix("TICTM:") {
        let on = arg.trim() == "1";
        st.tic.test_mode = on;
        if on {
            st.tic.baud_detect_pending = st.config.has_tic;
            st.tic.overload_125pct = false;
            st.tic.dom_shed_active = false;
            st.tic.reset_t2s_shed_state();
        }
        // TICTestB: is emitted on the next 1 Hz tick in State:A (not synchronously).
        return vec![format!("TICTM:{}", arg.trim()), "TICTestC:Init".to_string()];
    }
    if let Some(arg) = cmd.strip_prefix("RS485TM:") {
        st.rs485_tm = arg.trim() == "1";
        return vec![
            format!("RS485TM:{}", arg.trim()),
            "ModbusTest:Init".to_string(),
        ];
    }
    if let Some(arg) = cmd.strip_prefix("BLETM:") {
        st.ble_tm = arg.trim() == "1";
        if st.ble_tm {
            st.eeprom.ble_enabled = true;
        }
        return vec![format!("BLETM:{}", arg.trim()), "BLETest:Init".to_string()];
    }
    if let Some(arg) = cmd.strip_prefix("DRYCTCTM:") {
        st.dry_ct_tm = arg.trim() == "1";
        return vec![
            format!("DRYCTCTM:{}", arg.trim()),
            "DryContactP:Init".to_string(),
        ];
    }

    // Factory identity writes
    if let Some(arg) = cmd.strip_prefix("Reference:") {
        st.eeprom.reference = arg.trim().chars().take(6).collect();
        return vec![format!("Reference:{}", st.eeprom.reference)];
    }
    if let Some(arg) = cmd.strip_prefix("HardwareVersion:") {
        // supervisor_commands.cpp:1506-1517: copies raw 6 chars without stripping 'V'/'.'
        let raw: Vec<char> = arg.trim().chars().take(6).collect();
        if raw.len() == 6 {
            st.eeprom.hardware_version = format!(
                "V{}{}.{}{}.{}{}",
                raw[0], raw[1], raw[2], raw[3], raw[4], raw[5]
            );
        }
        return vec![format!("HardwareVersion:{}", st.eeprom.hardware_version)];
    }
    if let Some(arg) = cmd.strip_prefix("WeekYearProduction:") {
        // supervisor_commands.cpp:1518-1528: copies raw 4 chars without stripping 'W'
        let raw: Vec<char> = arg.trim().chars().take(4).collect();
        if raw.len() == 4 {
            st.eeprom.week_year_production = format!("{}{}W{}{}", raw[0], raw[1], raw[2], raw[3]);
        }
        return vec![format!(
            "WeekYearProduction:{}",
            st.eeprom.week_year_production
        )];
    }
    if let Some(arg) = cmd.strip_prefix("SerialNumber:") {
        st.eeprom.serial_number = arg.trim().chars().take(6).collect();
        return vec![format!("SerialNumber:{}", st.eeprom.serial_number)];
    }
    if let Some(arg) = cmd.strip_prefix("Side:") {
        // supervisor_commands.cpp:1538-1544: decimal ASCII (48/49); Side:0 -> forced to '1' (49)
        let val = arg.trim().parse::<u8>().unwrap_or(b'1');
        st.eeprom.side_char = if val.wrapping_sub(b'0') < 2 {
            val
        } else {
            b'1'
        };
        return vec![format!("Side:{}", st.eeprom.side_char)];
    }

    vec![format!("Default:{}", cmd)]
}

fn b01(v: bool) -> u8 {
    if v {
        1
    } else {
        0
    }
}

/// Mirrors `factoryResetEEPROM()` (`factory_reset.cpp:64-124`), invoked by `BTOK`/`BTNOK`.
fn apply_factory_reset_eeprom(st: &mut BoardState) {
    st.eeprom.op_mode = OpMode::DirectCharge;
    st.eeprom.sleep_mode = false;
    st.eeprom.calendar = [crate::profile::CalendarSlot::default(); 7];
    st.cc_bles = st.ccs;
    st.cc_blesh = st.ccs;
    st.eeprom.cc_el = st.ccs;
}

/// Stock `V01.19.02` 2-char extraction quirk (`CC:`, `CCS:`, `CCEl:`).
fn parse_stock_2char_after_prefix(cmd: &str, prefix: &str) -> Option<u8> {
    if !cmd.starts_with(prefix) {
        return None;
    }
    let len = cmd.len();
    if len < 2 {
        return Some(0);
    }
    let slice = &cmd[len - 2..];
    Some(slice.parse::<u8>().unwrap_or(0))
}

/// Custom FW `V00.11.91` flexible parser for `CC:<val>` (`"6"`, `"06"`, `"8.7"`, `"08,7"` -> tenths).
fn parse_tenths_flexible(arg: &str) -> Option<u16> {
    let s = arg.trim();
    if s.is_empty() {
        return None;
    }
    let normalized = s.replace(',', ".");
    let mut parts = normalized.split('.');
    let whole_str = parts.next()?;
    let whole: u16 = whole_str.parse().ok()?;
    if whole > 63 {
        return None;
    }
    let frac: u16 = match parts.next() {
        None => 0,
        Some(f) => {
            if f.is_empty() || parts.next().is_some() || !f.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            (f.as_bytes()[0] - b'0') as u16
        }
    };
    let tenths = whole * 10 + frac;
    if tenths > 630 {
        return None;
    }
    Some(tenths)
}

fn format_calendar(st: &BoardState) -> Vec<String> {
    let mut start_row = String::from("start     ");
    let mut stop_row = String::from("stop      ");
    for slot in &st.eeprom.calendar {
        if slot.start_hour != 0xFF && slot.start_minute != 0xFF {
            start_row.push_str(&format!(
                "{:02}:{:02}    ",
                slot.start_hour, slot.start_minute
            ));
        } else {
            start_row.push_str("         ");
        }
        if slot.end_hour != 0xFF && slot.end_minute != 0xFF {
            stop_row.push_str(&format!("{:02}:{:02}    ", slot.end_hour, slot.end_minute));
        } else {
            stop_row.push_str("         ");
        }
    }
    vec![
        "".to_string(),
        "---------------------------------------------------------------------".to_string(),
        "          Mon      Tue      Wed      Thu      Fri      Sat      Sun".to_string(),
        "          -----    -----    -----    -----    -----    -----    -----".to_string(),
        start_row,
        stop_row,
        "---------------------------------------------------------------------".to_string(),
        "".to_string(),
    ]
}

/// Computes the CRC16-Modbus authorization code for `UpdateAuth:` from station identity.
pub fn compute_update_auth_code(st: &BoardState) -> u16 {
    let normalize_ver = |v: &str| -> String {
        let clean: String = v
            .trim()
            .chars()
            .filter(|&c| c != ':' && !c.is_whitespace())
            .collect();
        if clean.starts_with('V') {
            clean
        } else if clean.contains('.') {
            format!("V{clean}")
        } else if clean.len() == 6 && clean.chars().all(|c| c.is_ascii_digit()) {
            format!("V{}.{}.{}", &clean[0..2], &clean[2..4], &clean[4..6])
        } else {
            format!("V{clean}")
        }
    };

    let sw_str = normalize_ver(&st.eeprom.software_version);
    let hw_str = normalize_ver(&st.eeprom.hardware_version);
    let wy = st.eeprom.week_year_production.trim().as_bytes();
    let sw = sw_str.as_bytes();
    let sn = st.eeprom.serial_number.trim().as_bytes();
    let hw = hw_str.as_bytes();
    let rf = st.eeprom.reference.trim().as_bytes();

    if wy.len() < 5 || sw.len() < 9 || sn.len() < 6 || hw.len() < 9 || rf.len() < 6 {
        return 0;
    }

    let buf: [u8; 28] = [
        wy[0], sw[8], sn[2], hw[8], rf[1], wy[4], sw[1], sn[1], hw[7], rf[3], wy[1], sw[4], sn[5],
        hw[1], rf[4], wy[3], sw[2], sn[0], hw[2], rf[5], sw[5], sn[4], hw[4], rf[2], sw[7], sn[3],
        hw[5], rf[0],
    ];
    crc16_modbus(&buf)
}

fn crc16_modbus(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &b in data {
        crc ^= b as u16;
        for _ in 0..8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xA001;
            } else {
                crc >>= 1;
            }
        }
    }
    crc
}
