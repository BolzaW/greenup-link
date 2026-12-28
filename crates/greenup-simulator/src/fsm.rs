use crate::physics::{CpLevel, HardwarePhysics};
use crate::profile::{EepromState, EngineConfig, OpMode};
use crate::setpoint::{
    compute_setpoint, compute_setpoint_custom, format_cc_tenths, SetpointInputs, SetpointResult,
};
use crate::tic::TicRuntimeState;

/// Complete runtime state of the simulated ATmega2560 power board.
#[derive(Debug, Clone)]
pub struct BoardState {
    pub config: EngineConfig,
    pub eeprom: EepromState,
    pub physics: HardwarePhysics,
    pub tic: TicRuntimeState,

    // --- Core FSM ---
    pub state: char,
    pub error_code: String,
    pub now_ms: u64,

    // --- Supervision & Identity ---
    pub kit_com: bool,
    pub initialized: bool,
    pub mac_adr: String,
    pub update_auth_armed: bool,
    pub service_mode: bool,
    pub prod_mode: bool,

    // --- Current Limits ---
    pub ccs: u8,
    pub ccsl: [u8; 4],
    pub cc_ca: u8,
    pub cc: u8,
    pub cc_tenths: u16,
    pub cc_co: u8,
    pub cc_co_tenths: u16,
    pub cc_bles: u8,
    pub cc_blesh: u8,
    pub cp_direct_request: bool,
    pub pwm_advertised_amps: f32,

    // --- Socket & Charge Authorizations ---
    pub t2c: bool,
    pub dom_2pc: bool,
    pub t2f: bool,
    pub dom_2pf: bool,
    pub t2s_charge_auth: bool,
    pub dom_charge_auth: bool,
    pub sb: bool,
    pub aux_relay: bool, // D (derogation)
    pub dec_ms: u64,
    pub deferred_ref_ms: u64,

    // --- Modes & Planning ---
    pub pa: bool,
    pub pafc: bool,
    /// `FM2` bit 0: Contact 1 (HP/HC) conditioning.
    pub charge_authorized_fm2: bool,
    /// `FM2` bit 1: Contact 2 (ON/OFF) conditioning.
    pub onoff_contact_mode: bool,
    pub modbus_limit_flag: bool,
    pub external_mode: bool,
    pub ocpp_mode: bool,

    // --- OCPP & RFID ---
    pub rfid_e: bool,
    pub rfid_um: bool,
    pub rfid_a: u8,
    pub rfid_inhibit_unlock: bool,
    pub badge_accepted: bool,
    pub ocpp_status: String,
    pub ocpp_pac: bool,
    pub ocpp_cto_ms: u32,

    // --- Telemetry & Diagnostic Flags ---
    pub fcs: bool,
    pub rs485_tm: bool,
    pub ble_tm: bool,
    pub dry_ct_tm: bool,
    pub cph_logged: bool,
    pub cph_elapsed_s: u32,
    pub last_cc_publish_ms: u64,

    // --- Session & Timers ---
    pub t2s_session_active: bool,
    pub dom_session_active: bool,
    pub t2s_wait_cumul_ms: u64,
    pub t2s_charge_start_ms: u64,
    pub t2s_charge_cumul_ms: u64,
    pub dom_wait_cumul_ms: u64,
    pub dom_charge_start_ms: u64,
    pub dom_charge_cumul_ms: u64,
    pub t2s_hp_s: u32,
    pub t2s_hc_s: u32,
    pub t2s_hp_avg_a: f32,
    pub t2s_hc_avg_a: f32,
    pub t2s_min_current_sum: f32,
    pub t2s_min_sample_count: u8,
    pub dom_hp_s: u32,
    pub dom_hc_s: u32,
    pub dom_hp_avg_a: f32,
    pub dom_hc_avg_a: f32,
    pub dom_min_current_sum: f32,
    pub dom_min_sample_count: u8,

    pub setpoint_time_ms: u64,
    pub cp_v6_since_ms: Option<u64>,
    pub cp_wakeup_done: bool,
    pub fault_latched: bool,
    pub fault_time_ms: u64,
    pub last_1s_ms: u64,
    pub sec_counter: u32,
    pub last_rpi_probe_ms: u64,
    pub prev_em_bits: [bool; 3],
    pub w_started_ms: Option<u64>,
    pub w_from_state: char,
    pub w_target_state: char,
    pub u_started_ms: Option<u64>,
    pub selftest_c_started_ms: Option<u64>,
    pub selftest_f_started_ms: Option<u64>,
}

impl BoardState {
    pub fn new(config: EngineConfig) -> Self {
        let eeprom = EepromState::from_config(&config);
        Self::from_eeprom(config, eeprom)
    }

    pub fn from_eeprom(config: EngineConfig, eeprom: EepromState) -> Self {
        let steps = config.compute_current_steps();
        let ccs = steps[0];
        let physics = HardwarePhysics::new(
            config.max_hardware_amps,
            config.phases,
            config.noise_enabled,
            config.seed,
        );
        let tic = TicRuntimeState::new(ccs, config.has_tic);
        // board_setup.cpp:481-502 & charge_controller.cpp:176-197: DIP3/DIP4 set FM2 at boot
        let mut op_mode = eeprom.op_mode;
        let (charge_authorized_fm2, onoff_contact_mode) = if op_mode == OpMode::DirectCharge {
            let fm2_hc = config.dip_switches[2];
            let fm2_onoff = config.dip_switches[3];
            if fm2_hc || fm2_onoff {
                op_mode = OpMode::RemoteControl;
            }
            (fm2_hc, fm2_onoff)
        } else {
            (false, false)
        };
        let mut eeprom = eeprom;
        eeprom.op_mode = op_mode;

        let mut st = Self {
            config,
            eeprom,
            physics,
            tic,
            state: 'A',
            error_code: "0000".to_string(),
            now_ms: 0,
            kit_com: false,
            initialized: false,
            mac_adr: "000000000000".to_string(),
            update_auth_armed: false,
            service_mode: false,
            prod_mode: false,
            ccs,
            ccsl: steps,
            cc_ca: 0,
            cc: ccs,
            cc_tenths: (ccs as u16) * 10,
            cc_co: ccs,
            cc_co_tenths: (ccs as u16) * 10,
            cc_bles: ccs,
            cc_blesh: ccs,
            cp_direct_request: false,
            pwm_advertised_amps: ccs as f32,
            t2c: true,
            dom_2pc: true,
            t2f: false,
            dom_2pf: false,
            t2s_charge_auth: true,
            dom_charge_auth: true,
            sb: false,
            aux_relay: false,
            dec_ms: 0,
            deferred_ref_ms: 0,
            pa: false,
            pafc: false,
            charge_authorized_fm2,
            onoff_contact_mode,
            modbus_limit_flag: op_mode == OpMode::Modbus,
            external_mode: false,
            ocpp_mode: op_mode == OpMode::Ocpp,
            rfid_e: false,
            rfid_um: false,
            rfid_a: 2,
            rfid_inhibit_unlock: false,
            badge_accepted: false,
            ocpp_status: "Available".to_string(),
            ocpp_pac: false,
            ocpp_cto_ms: 60_000,
            fcs: false,
            rs485_tm: false,
            ble_tm: false,
            dry_ct_tm: false,
            cph_logged: false,
            cph_elapsed_s: 0,
            last_cc_publish_ms: 0,
            t2s_session_active: false,
            dom_session_active: false,
            t2s_wait_cumul_ms: 0,
            t2s_charge_start_ms: 0,
            t2s_charge_cumul_ms: 0,
            dom_wait_cumul_ms: 0,
            dom_charge_start_ms: 0,
            dom_charge_cumul_ms: 0,
            t2s_hp_s: 0,
            t2s_hc_s: 0,
            t2s_hp_avg_a: 0.0,
            t2s_hc_avg_a: 0.0,
            t2s_min_current_sum: 0.0,
            t2s_min_sample_count: 0,
            dom_hp_s: 0,
            dom_hc_s: 0,
            dom_hp_avg_a: 0.0,
            dom_hc_avg_a: 0.0,
            dom_min_current_sum: 0.0,
            dom_min_sample_count: 0,
            setpoint_time_ms: 0,
            cp_v6_since_ms: None,
            cp_wakeup_done: false,
            fault_latched: false,
            fault_time_ms: 0,
            last_1s_ms: 0,
            sec_counter: 0,
            last_rpi_probe_ms: 0,
            prev_em_bits: [false, false, false],
            w_started_ms: None,
            w_from_state: 'E',
            w_target_state: 'B',
            u_started_ms: None,
            selftest_c_started_ms: None,
            selftest_f_started_ms: None,
        };

        // m7 (board_setup.cpp:517, 531): FM:5 / FM:6 enable RaspberryPiMode at boot
        if st.external_mode || st.ocpp_mode {
            st.kit_com = true;
        }
        if st.eeprom.sleep_mode {
            st.state = 'Y';
        }
        st
    }

    /// Reboots the board (`Reset` / watchdog), preserving `eeprom` and resetting volatile RAM.
    pub fn soft_reboot(&mut self) -> Vec<String> {
        let eeprom = self.eeprom.clone();
        let cfg = self.config.clone();
        let prev_ev_plugged = self.physics.ev_plugged;
        let prev_pp = self.physics.cable_pp_amps;
        let prev_cp = self.physics.cp_level;
        let prev_dom = self.physics.dom_plug_present;
        let prev_mains = self.physics.mains_present;
        let prev_hc = self.physics.dry_contact_hc;
        let prev_onoff = self.physics.dry_contact_onoff;
        let prev_grid = self.tic.grid.clone();
        let prev_now = self.now_ms;

        *self = Self::from_eeprom(cfg, eeprom);
        self.now_ms = prev_now;
        self.last_1s_ms = prev_now;
        self.last_rpi_probe_ms = prev_now;
        self.physics.ev_plugged = prev_ev_plugged;
        self.physics.cable_pp_amps = prev_pp;
        self.physics.cp_level = prev_cp;
        self.physics.dom_plug_present = prev_dom;
        self.physics.mains_present = prev_mains;
        self.physics.dry_contact_hc = prev_hc;
        self.physics.dry_contact_onoff = prev_onoff;
        self.tic.grid = prev_grid;

        self.boot_frames()
    }

    /// Initial boot frames emitted after self-test.
    pub fn boot_frames(&mut self) -> Vec<String> {
        if !self.physics.mains_present {
            self.error_code = "0012".to_string();
            self.state = 'V';
            return vec!["E:0012".to_string(), "State:V".to_string()];
        }
        if self.physics.lock_jammed {
            self.error_code = "0001".to_string();
            self.state = 'R';
            self.fault_latched = true;
            self.fault_time_ms = self.now_ms;
            return vec!["E:0001".to_string(), "State:R".to_string()];
        }
        if self.physics.cp_level == CpLevel::V0 {
            self.error_code = "0003".to_string();
            self.state = 'T';
            return vec!["E:0003".to_string(), "State:T".to_string()];
        }

        // m7 (board_setup.cpp:705, 728-731): sleep mode emits State:A, RaspberryPi?, then State:Y
        if self.eeprom.sleep_mode {
            self.state = 'Y';
            return vec![
                "E:0000".to_string(),
                "State:A".to_string(),
                "RaspberryPi?".to_string(),
                "State:Y".to_string(),
            ];
        }

        vec![
            "E:0000".to_string(),
            format!("State:{}", self.state),
            "RaspberryPi?".to_string(),
        ]
    }

    pub fn is_t2s_charge(&self) -> bool {
        matches!(self.state, 'D' | 'E')
    }

    pub fn is_dom_charge(&self) -> bool {
        matches!(self.state, 'G' | 'H')
    }

    pub fn is_charging(&self) -> bool {
        self.is_t2s_charge() || self.is_dom_charge()
    }

    pub fn is_conditioning_active(&self) -> bool {
        self.charge_authorized_fm2 || self.onoff_contact_mode
    }

    /// Computes FM mode code (`1`, `2`, `4`, `5`, `6`) dynamically like the firmware.
    pub fn computed_fm_code(&self) -> u8 {
        if !self.charge_authorized_fm2
            && !self.onoff_contact_mode
            && !self.modbus_limit_flag
            && !self.external_mode
            && !self.ocpp_mode
        {
            1
        } else if (self.charge_authorized_fm2 || self.onoff_contact_mode)
            && !self.modbus_limit_flag
            && !self.external_mode
            && !self.ocpp_mode
        {
            2
        } else if !self.charge_authorized_fm2
            && self.modbus_limit_flag
            && !self.external_mode
            && !self.ocpp_mode
        {
            4
        } else if !self.charge_authorized_fm2
            && !self.modbus_limit_flag
            && self.external_mode
            && !self.ocpp_mode
        {
            5
        } else if !self.charge_authorized_fm2 && !self.modbus_limit_flag && self.ocpp_mode {
            6
        } else {
            1
        }
    }

    /// Evaluates whether T2S or DOM charging authorization is currently satisfied.
    pub fn is_charge_allowed_t2s(&self) -> bool {
        if self.t2f {
            return true;
        }
        if self.tic.enabled
            && !self.tic.test_mode
            && (self.tic.overload_125pct || self.tic.t2s_shed_active)
        {
            return false;
        }
        if !self.charge_authorized_fm2 && !self.onoff_contact_mode {
            if self.external_mode || self.ocpp_mode {
                return self.dom_charge_auth;
            }
            if self.modbus_limit_flag {
                if self.tic.enabled
                    && !self.tic.test_mode
                    && self.tic.frame_seen
                    && !self.tic.tic_is_hc
                    && !self.aux_relay
                {
                    return false;
                }
                return (self.pa || self.pafc) && self.dom_charge_auth;
            }
            // FM:1 direct mode
            if !self.dom_charge_auth || self.dec_ms > 0 {
                return false;
            }
            // In FM:1 with TIC active, Peak Hours (HP) without DOK blocks start unless TIC disabled
            if self.tic.enabled
                && !self.tic.test_mode
                && self.tic.frame_seen
                && !self.tic.tic_is_hc
                && !self.aux_relay
            {
                return false;
            }
            return self.sb
                && (self.now_ms.saturating_sub(self.deferred_ref_ms) >= 4500 || self.state != 'B');
        }
        if self.charge_authorized_fm2 && !self.onoff_contact_mode {
            return (self.physics.dry_contact_hc || self.aux_relay) && self.dom_charge_auth;
        }
        if !self.charge_authorized_fm2 && self.onoff_contact_mode {
            return self.physics.dry_contact_onoff && self.dom_charge_auth;
        }
        // Both FM2 bits active
        self.physics.dry_contact_onoff
            && (self.physics.dry_contact_hc || self.aux_relay)
            && self.dom_charge_auth
    }

    pub fn is_charge_allowed_dom(&self) -> bool {
        if self.dom_2pf {
            return true;
        }
        if self.tic.enabled
            && !self.tic.test_mode
            && (self.tic.dom_shed_active || self.tic.overload_125pct)
        {
            return false;
        }
        if !self.charge_authorized_fm2 && !self.onoff_contact_mode {
            if self.external_mode || self.ocpp_mode {
                return self.t2s_charge_auth;
            }
            if self.tic.enabled
                && !self.tic.test_mode
                && self.tic.frame_seen
                && !self.tic.tic_is_hc
                && !self.aux_relay
            {
                return false;
            }
            if self.modbus_limit_flag {
                return (self.pa || self.pafc) && self.t2s_charge_auth;
            }
            return self.t2s_charge_auth
                && self.dec_ms == 0
                && self.sb
                && (self.now_ms.saturating_sub(self.deferred_ref_ms) >= 4500 || self.state != 'F');
        }
        if self.charge_authorized_fm2 && !self.onoff_contact_mode {
            return (self.physics.dry_contact_hc || self.aux_relay) && self.t2s_charge_auth;
        }
        if !self.charge_authorized_fm2 && self.onoff_contact_mode {
            return self.physics.dry_contact_onoff && self.t2s_charge_auth;
        }
        self.physics.dry_contact_onoff
            && (self.physics.dry_contact_hc || self.aux_relay)
            && self.t2s_charge_auth
    }

    /// Recomputes `CC` and CP PWM and returns `CC:<xx>` if `emit` is true.
    pub fn recompute_setpoint(&mut self, emit: bool) -> Vec<String> {
        let inp = SetpointInputs {
            ccs: self.ccs,
            cc_ca: self.cc_ca,
            cp_direct_request: self.cp_direct_request,
            tic_enabled: self.tic.enabled,
            cc_tic: self.tic.cc_tic,
            kit_com: self.kit_com,
            cc_bles: self.cc_bles,
            modbus_limit_flag: self.modbus_limit_flag,
            cc_blesh: self.cc_blesh,
            cc_el: self.eeprom.cc_el,
            cc_co: self.cc_co,
            is_single_phase: self.config.phases == 1,
            single_phase_detected: self.physics.single_phase_detected,
        };
        let res: SetpointResult = if self.config.profile.is_custom() {
            compute_setpoint_custom(inp, self.cc_co_tenths)
        } else {
            compute_setpoint(inp)
        };
        self.cc = res.cc;
        self.cc_tenths = res.cc_tenths;
        self.physics.cp_pwm_ocr = res.pwm_ocr;
        self.pwm_advertised_amps = res.pwm_advertised_amps;

        if emit {
            self.last_cc_publish_ms = self.now_ms;
            vec![self.format_cc()]
        } else {
            vec![]
        }
    }

    pub fn format_cc(&self) -> String {
        if self.config.profile.is_custom() {
            format_cc_tenths(self.cc_tenths)
        } else {
            format!("CC:{:02}", self.cc)
        }
    }

    pub fn format_cci(&self) -> String {
        if self.config.phases == 3 {
            format!(
                "CCI:{:.2};{:.2};{:.2}",
                self.physics.measured_currents[0],
                self.physics.measured_currents[1],
                self.physics.measured_currents[2]
            )
        } else {
            format!("CCI:{:.2}", self.physics.measured_currents[0])
        }
    }

    pub fn format_cci_3p(&self) -> String {
        format!(
            "CCI:{:.2};{:.2};{:.2}",
            self.physics.measured_currents[0],
            self.physics.measured_currents[1],
            self.physics.measured_currents[2]
        )
    }

    /// Computes OCPP status string matching `OCPPPS?`.
    pub fn compute_ocpp_status(&self) -> &'static str {
        if self.state == 'A' {
            if self.physics.ev_plugged && self.t2c {
                "Preparing-T2S"
            } else if self.physics.dom_plug_present && self.dom_2pc {
                "Preparing-DOM"
            } else {
                "Available"
            }
        } else {
            match self.state {
                'B' | 'F' | 'J' => "SuspendedEVSE",
                'C' | 'I' => "SuspendedEV",
                'D' | 'E' | 'G' | 'H' => "Charging",
                'Y' => "Unavailable",
                _ => "Faulted",
            }
        }
    }

    /// Advances simulation by `dt_ms` milliseconds and runs FSM + 1Hz tasks.
    pub fn advance_ms(&mut self, dt_ms: u64) -> Vec<String> {
        let mut out = Vec::new();
        let step_ms = 100u64.min(dt_ms.max(1));
        let mut remaining = dt_ms;

        if dt_ms == 0 {
            self.step_fsm(&mut out);
            return out;
        }

        while remaining > 0 {
            let chunk = remaining.min(step_ms);
            self.now_ms += chunk;
            remaining -= chunk;

            self.physics.step_electrical(
                (chunk as f32) / 1000.0,
                self.is_t2s_charge() || self.state == 'W' || self.state == 'U',
                self.is_dom_charge(),
                self.config.phases,
                self.pwm_advertised_amps,
                self.state == 'W' || self.state == 'U',
            );

            self.step_fsm(&mut out);
            self.run_1s_tasks(&mut out);
        }

        out
    }

    fn run_1s_tasks(&mut self, out: &mut Vec<String>) {
        if self.now_ms.saturating_sub(self.last_1s_ms) < 1000 {
            return;
        }
        self.last_1s_ms += 1000;
        self.sec_counter = self.sec_counter.wrapping_add(1);

        // Dry contact test trace
        if self.dry_ct_tm {
            let hc = if self.physics.dry_contact_hc {
                "CLOSE"
            } else {
                "OPEN"
            };
            let onoff = if self.physics.dry_contact_onoff {
                "CLOSE"
            } else {
                "OPEN"
            };
            out.push(format!("DryContactP:HP/HC {}+ON/OFF {}", hc, onoff));
        }

        // TIC baud detection & periodic evaluation
        if let Some(tb) = self
            .tic
            .poll_baud_detection(self.state == 'A', self.config.has_tic)
        {
            out.push(tb);
        }
        if self.tic.enabled || self.tic.test_mode {
            let avg_a = if self.config.phases == 3 && !self.physics.single_phase_detected {
                (self.physics.measured_currents[0]
                    + self.physics.measured_currents[1]
                    + self.physics.measured_currents[2])
                    / 3.0
            } else {
                self.physics.measured_currents[0]
            };
            let prev_cc_tic = self.tic.cc_tic;
            let trace_opt = if self.config.profile.is_custom() {
                let res = self.tic.evaluate_custom(
                    self.now_ms,
                    self.config.phases == 1,
                    avg_a,
                    self.t2s_session_active || self.dom_session_active,
                    self.is_dom_charge(),
                );
                if self.config.profile.has_tic_loss_expiry() {
                    self.tic.check_signal_loss_timeout(self.now_ms);
                }
                res
            } else {
                self.tic.evaluate_stock(
                    self.now_ms,
                    self.config.phases == 1,
                    self.physics.single_phase_detected,
                    avg_a,
                    self.t2s_session_active || self.dom_session_active,
                    self.is_dom_charge(),
                )
            };
            if let Some(trace) = trace_opt {
                out.push(trace);
            }
            let is_mono_eff = self.config.phases == 1 || self.physics.single_phase_detected;
            let prev_t2s_shed = self.tic.t2s_shed_active;
            self.tic
                .update_t2s_shedding(self.now_ms, self.state, is_mono_eff, self.aux_relay);
            if self.tic.t2s_shed_active && !prev_t2s_shed {
                // Shedding triggered on T2S: let step_fsm pause via W -> B (or C -> B / I -> J)
                // instead of clamping PWM below threshold and causing a false E:0010.
                self.step_fsm(out);
            } else if !self.tic.t2s_shed_active
                && self.tic.cc_tic != prev_cc_tic
                && matches!(self.state, 'C' | 'D' | 'E' | 'I')
            {
                out.extend(self.recompute_setpoint(true));
            }
        }

        // Deferred start countdown (in FM:1): Dec:0 emitted on expiry in State:B / State:F (not State:A)
        if self.dec_ms > 0
            && matches!(self.state, 'B' | 'F')
            && self.now_ms.saturating_sub(self.deferred_ref_ms) >= self.dec_ms
        {
            self.dec_ms = 0;
            out.push("Dec:0".to_string());
        }

        // m8 (periodic_tasks.cpp:451-518): external RS485 energy meter frames at 1 Hz
        if self.eeprom.modbus_ema {
            let v = self.physics.voltage;
            let i0 = self.physics.measured_currents[0];
            let p_w = v * i0;
            out.push("Freq:50.00".to_string());
            out.push(format!("Volt:{:.2}", v));
            out.push(format!("DLMCI:{:.2}", i0));
            out.push(format!("Ener:{}", self.eeprom.total_energy_wh));
            out.push(format!("MP:{:.2}", p_w));
        }

        // Active charging: CPh, CCI, HP/HC counters, overcurrent 8s protection
        if self.is_charging() {
            if !self.cph_logged {
                let cph = if self.config.phases == 1 || self.physics.single_phase_detected {
                    "CPh:Mono"
                } else {
                    "CPh:Tri"
                };
                out.push(cph.to_string());
                self.cph_logged = true;
            }
            self.cph_elapsed_s = self.cph_elapsed_s.wrapping_add(1);
            if self.cph_elapsed_s >= 60 {
                self.cph_elapsed_s = 0;
                self.cph_logged = false;
            }

            // Overcurrent check
            let overcurrent = if self.is_t2s_charge() {
                let thresh = (self.cc as f32) * 1.2;
                self.physics.measured_currents[0] >= thresh
                    || self.physics.measured_currents[1] >= thresh
                    || self.physics.measured_currents[2] >= thresh
            } else {
                self.physics.measured_currents[0] >= 19.2
            };

            if overcurrent {
                self.physics.overcurrent_sec_count =
                    self.physics.overcurrent_sec_count.saturating_add(1);
            } else {
                self.physics.overcurrent_sec_count = 0;
            }

            if self.physics.overcurrent_sec_count >= 8 {
                let is_t2s = self.is_t2s_charge();
                let code = if is_t2s { "0010" } else { "0011" };
                self.trigger_overcurrent_fault(code, is_t2s, out);
                return;
            }

            // HP/HC counters & 60-sample rolling averages (current_monitor.cpp:395-439)
            if self.is_t2s_charge() {
                let cur = if self.config.phases == 3 && !self.physics.single_phase_detected {
                    (self.physics.measured_currents[0]
                        + self.physics.measured_currents[1]
                        + self.physics.measured_currents[2])
                        / 3.0
                } else {
                    self.physics.measured_currents[0]
                };
                if self.physics.dry_contact_hc {
                    self.t2s_hc_s += 1;
                } else {
                    self.t2s_hp_s += 1;
                }
                self.t2s_min_current_sum += cur;
                self.t2s_min_sample_count += 1;
                if self.t2s_min_sample_count == 60 {
                    let avg = self.t2s_min_current_sum / 60.0;
                    if !self.physics.dry_contact_hc {
                        if self.t2s_hp_s < 60 {
                            self.t2s_hp_avg_a = avg;
                        } else {
                            let mins = (self.t2s_hp_s / 60) as f32;
                            self.t2s_hp_avg_a =
                                (((self.t2s_hp_s - 60) / 60) as f32 * self.t2s_hp_avg_a + avg)
                                    / mins;
                        }
                    } else if self.t2s_hc_s < 60 {
                        self.t2s_hc_avg_a = avg;
                    } else {
                        let mins = (self.t2s_hc_s / 60) as f32;
                        self.t2s_hc_avg_a =
                            (((self.t2s_hc_s - 60) / 60) as f32 * self.t2s_hc_avg_a + avg) / mins;
                    }
                    self.t2s_min_sample_count = 0;
                    self.t2s_min_current_sum = 0.0;
                }
            } else if self.is_dom_charge() {
                let cur = self.physics.measured_currents[0];
                if self.physics.dry_contact_hc {
                    self.dom_hc_s += 1;
                } else {
                    self.dom_hp_s += 1;
                }
                self.dom_min_current_sum += cur;
                self.dom_min_sample_count += 1;
                if self.dom_min_sample_count == 60 {
                    let avg = self.dom_min_current_sum / 60.0;
                    if self.dom_hp_s >= self.dom_hc_s {
                        let mins = (self.dom_hp_s / 60) as f32;
                        if mins > 0.0 {
                            self.dom_hp_avg_a =
                                (((self.dom_hp_s - 60) / 60) as f32 * self.dom_hp_avg_a + avg)
                                    / mins;
                        }
                    } else {
                        let mins = (self.dom_hc_s / 60) as f32;
                        if mins > 0.0 {
                            self.dom_hc_avg_a =
                                (((self.dom_hc_s - 60) / 60) as f32 * self.dom_hc_avg_a + avg)
                                    / mins;
                        }
                    }
                    self.dom_min_sample_count = 0;
                    self.dom_min_current_sum = 0.0;
                }
            }

            out.push(self.format_cci());
        } else {
            self.physics.overcurrent_sec_count = 0;
        }
    }

    fn trigger_overcurrent_fault(&mut self, code: &str, is_t2s: bool, out: &mut Vec<String>) {
        self.physics.cp_pwm_ocr = 255;
        self.physics.contactor1_closed = false;
        self.physics.contactor2_closed = false;
        self.physics.measured_currents = [0.0; 3];
        self.error_code = code.to_string();
        self.state = 'R';
        self.fault_latched = true;
        self.fault_time_ms = self.now_ms;
        self.eeprom.fault_count = self.eeprom.fault_count.saturating_add(1);
        out.push(format!("E:{}", code));
        out.push("State:R".to_string());

        if is_t2s {
            self.t2s_charge_cumul_ms += self.now_ms.saturating_sub(self.t2s_charge_start_ms);
            self.close_t2s_session(out);
            if !self.physics.lock_jammed {
                self.physics.t2s_locked = false;
            }
        } else {
            // charge_end.cpp:73-122: E:0011 in G/H accumulates charge time into CT (dom_charge_cumul_ms)
            self.dom_charge_cumul_ms += self.now_ms.saturating_sub(self.dom_charge_start_ms);
            self.close_dom_session(out);
        }
    }

    pub fn close_t2s_session(&mut self, out: &mut Vec<String>) {
        if !self.t2s_session_active {
            return;
        }
        let wt_s = self.t2s_wait_cumul_ms / 1000;
        let ct_s = self.t2s_charge_cumul_ms / 1000;
        if wt_s > 0 || ct_s > 0 {
            // power_calc.cpp:42-74: average power in Watts (230V mono, 400V*sqrt(3) 3-phase)
            let (hp_w, hc_w) = if self.config.phases == 1 || self.physics.single_phase_detected {
                (self.t2s_hp_avg_a * 230.0, self.t2s_hc_avg_a * 230.0)
            } else {
                const TRI_FACTOR: f32 = 400.0 * 1.732_050_8;
                (
                    self.t2s_hp_avg_a * TRI_FACTOR,
                    self.t2s_hc_avg_a * TRI_FACTOR,
                )
            };
            out.push(format!(
                "WT:{}:{}:{}:CT:{}:{}:{}:EVplug:{:.2}:{:.2}:",
                wt_s / 3600,
                (wt_s % 3600) / 60,
                wt_s % 60,
                ct_s / 3600,
                (ct_s % 3600) / 60,
                ct_s % 60,
                hp_w,
                hc_w
            ));
        }
        self.t2s_session_active = false;
        self.t2s_wait_cumul_ms = 0;
        self.t2s_charge_cumul_ms = 0;
        self.t2s_charge_start_ms = 0;
        self.t2s_hp_s = 0;
        self.t2s_hc_s = 0;
        self.t2s_hp_avg_a = 0.0;
        self.t2s_hc_avg_a = 0.0;
        self.t2s_min_current_sum = 0.0;
        self.t2s_min_sample_count = 0;
        self.cph_logged = false;
        self.fcs = false;
        self.cp_wakeup_done = false;
        self.cp_direct_request = false;
        self.cc_ca = 0;
        // session_stats.cpp:149 resets SinglePhaseDetected = 1 on every T2S session close.
        self.physics.single_phase_detected = true;
    }

    pub fn close_dom_session(&mut self, out: &mut Vec<String>) {
        if !self.dom_session_active {
            return;
        }
        let wt_s = self.dom_wait_cumul_ms / 1000;
        let ct_s = self.dom_charge_cumul_ms / 1000;
        if wt_s > 0 || ct_s > 0 {
            // power_calc.cpp:52,71: domestic 2P+T always uses 230V * I_avg (Watts)
            let hp_w = self.dom_hp_avg_a * 230.0;
            let hc_w = self.dom_hc_avg_a * 230.0;
            out.push(format!(
                "WT:{}:{}:{}:CT:{}:{}:{}:DOMplug:{:.2}:{:.2}:",
                wt_s / 3600,
                (wt_s % 3600) / 60,
                wt_s % 60,
                ct_s / 3600,
                (ct_s % 3600) / 60,
                ct_s % 60,
                hp_w,
                hc_w
            ));
        }
        self.dom_session_active = false;
        self.dom_wait_cumul_ms = 0;
        self.dom_charge_cumul_ms = 0;
        self.dom_charge_start_ms = 0;
        self.dom_hp_s = 0;
        self.dom_hc_s = 0;
        self.dom_hp_avg_a = 0.0;
        self.dom_hc_avg_a = 0.0;
        self.dom_min_current_sum = 0.0;
        self.dom_min_sample_count = 0;
        self.cph_logged = false;
    }

    fn step_fsm(&mut self, out: &mut Vec<String>) {
        if self.prod_mode || self.service_mode {
            return;
        }

        // Immediate spontaneous EM: frames in FM:2 + KitCom (main_loop.cpp:263-296)
        if self.kit_com && self.computed_fm_code() == 2 {
            let cur_bits = [
                self.physics.dry_contact_onoff,
                self.physics.dry_contact_hc,
                self.aux_relay,
            ];
            if cur_bits[0] != self.prev_em_bits[0] {
                out.push(format!("EM:{}XX", if cur_bits[0] { '1' } else { '0' }));
            }
            if cur_bits[1] != self.prev_em_bits[1] {
                out.push(format!("EM:X{}X", if cur_bits[1] { '1' } else { '0' }));
            }
            if cur_bits[2] != self.prev_em_bits[2] {
                out.push(format!("EM:XX{}", if cur_bits[2] { '1' } else { '0' }));
            }
            self.prev_em_bits = cur_bits;
        }

        // Unconditional periodic CC:xx publication every 10s in B/C/D/E/I/J
        if matches!(self.state, 'B' | 'C' | 'D' | 'E' | 'I' | 'J')
            && self.now_ms.saturating_sub(self.last_cc_publish_ms) >= 10_000
        {
            out.extend(self.recompute_setpoint(true));
        }

        // Mains loss supervision (400 ms debounce; mains_monitor.cpp:46-80 & main_loop.cpp:649-727)
        if !self.physics.mains_present && !matches!(self.state, 'U' | 'V') {
            match self.physics.mains_loss_since_ms {
                None => self.physics.mains_loss_since_ms = Some(self.now_ms),
                Some(since) if self.now_ms.saturating_sub(since) >= 400 => {
                    self.error_code = "0012".to_string();
                    out.push("E:0012".to_string());
                    if matches!(self.state, 'C' | 'D' | 'E' | 'F' | 'G' | 'H' | 'I') {
                        // mainsHandleLossKeepLeds -> State:U (CP +12V, decelerate up to 6.1s)
                        self.physics.cp_pwm_ocr = 255;
                        self.cp_direct_request = false;
                        self.u_started_ms = Some(self.now_ms);
                        self.state = 'U';
                        out.push("State:U".to_string());
                    } else {
                        // mainsHandleLossLedsOff -> directly State:V (no State:U)
                        self.physics.contactor1_closed = false;
                        self.physics.measured_currents = [0.0; 3];
                        self.enter_state_v(out);
                    }
                    return;
                }
                _ => {}
            }
        } else if self.physics.mains_present {
            self.physics.mains_loss_since_ms = None;
            if matches!(self.state, 'U' | 'V') {
                let mut boot = self.soft_reboot();
                out.append(&mut boot);
                return;
            }
        }

        if self.state == 'U' {
            self.step_state_u(out);
            return;
        }
        if self.state == 'V' {
            return;
        }

        // Critical faults checked globally
        if !matches!(self.state, 'R' | 'S' | 'T' | 'U' | 'V' | 'Y' | 'Z') {
            if self.physics.cp_level == CpLevel::V0 {
                self.physics.contactor1_closed = false;
                self.physics.cp_pwm_ocr = 255;
                self.error_code = "0003".to_string();
                self.state = 'T';
                out.push("E:0003".to_string());
                out.push("State:T".to_string());
                return;
            }
            if self.config.hw_has_rcd_6ma_sensor()
                && (self.physics.stop_input_fault || self.physics.rcd_6ma_fault)
            {
                self.physics.contactor1_closed = false;
                self.physics.contactor2_closed = false;
                self.physics.cp_pwm_ocr = 255;
                self.physics.t2s_locked = false;
                self.error_code = "0015".to_string();
                self.state = 'S';
                out.push("SBF:0".to_string());
                out.push("E:0015".to_string());
                out.push("State:S".to_string());
                return;
            }
            if (self.physics.contactor1_stuck && !self.is_t2s_charge())
                || (self.physics.contactor2_stuck && !self.is_dom_charge())
            {
                self.physics.t2s_locked = false;
                self.error_code = "0007".to_string();
                self.state = 'S';
                out.push("SBF:0".to_string());
                out.push("E:0007".to_string());
                out.push("State:S".to_string());
                return;
            }
        }

        match self.state {
            'A' => self.step_state_a(out),
            'B' => self.step_state_b(out),
            'C' => self.step_state_c(out),
            'D' | 'E' => self.step_state_d_e(out),
            'F' => self.step_state_f(out),
            'G' | 'H' => self.step_state_g_h(out),
            'I' => self.step_state_i(out),
            'J' => self.step_state_j(out),
            'W' => self.step_state_w(out),
            'R' => {
                // Watchdog reboot after 5s in State R (except diode fault E:0009 which waits unplug)
                if self.error_code == "0009" {
                    if !self.physics.ev_plugged {
                        self.error_code = "0000".to_string();
                        self.state = 'A';
                        self.fault_latched = false;
                        out.push("E:0000".to_string());
                        out.push("State:A".to_string());
                    }
                } else if self.fault_latched
                    && !self.external_mode
                    && !self.ocpp_mode
                    && self.eeprom.fault_count < 4
                    && self.now_ms.saturating_sub(self.fault_time_ms) >= 5000
                {
                    // m6 (main_loop.cpp:554-564): auto-reboot only if !External && !OCPP && FaultCount < 4
                    out.push("State:X".to_string());
                    let mut boot = self.soft_reboot();
                    out.append(&mut boot);
                }
            }
            'S' => {
                if !self.physics.stop_input_fault
                    && !self.physics.rcd_6ma_fault
                    && !self.physics.contactor1_stuck
                    && !self.physics.contactor2_stuck
                {
                    self.error_code = "0000".to_string();
                    self.state = 'A';
                    out.push("E:0000".to_string());
                    out.push("State:A".to_string());
                }
            }
            'T' => {
                if self.physics.cp_level != CpLevel::V0 {
                    self.error_code = "0000".to_string();
                    self.state = 'A';
                    out.push("E:0000".to_string());
                    out.push("State:A".to_string());
                }
            }
            'K' => {
                // main_loop.cpp:319-345: hold locked T2S cable until unplugged or RFIDInhibitUnlock cleared
                if !self.physics.ev_plugged || !self.rfid_inhibit_unlock {
                    out.push("SBF:0".to_string());
                    self.sb = false;
                    self.physics.cp_pwm_ocr = 255;
                    if self.physics.lock_jammed {
                        self.error_code = "0002".to_string();
                        self.state = 'R';
                        self.fault_latched = true;
                        self.fault_time_ms = self.now_ms;
                        out.push("E:0002".to_string());
                        out.push("State:R".to_string());
                    } else {
                        self.physics.t2s_locked = false;
                        self.t2s_session_active = false;
                        self.state = 'A';
                        out.push("State:A".to_string());
                    }
                }
            }
            'O' => {
                // main_loop.cpp:444-467: hold DOM finish under RFID until unplugged or RFIDInhibitUnlock cleared
                if !self.physics.dom_plug_present || !self.rfid_inhibit_unlock {
                    self.state = 'A';
                    self.cp_wakeup_done = false;
                    if !self.physics.ev_plugged {
                        self.aux_relay = false;
                    }
                    out.push("State:A".to_string());
                    if !self.physics.ev_plugged {
                        self.sb = false;
                        out.push("SBF:0".to_string());
                    }
                }
            }
            'M' => {
                // main_loop.cpp:384-417: resume via State:A; unplug does NOT emit SBF:0
                if self.sb && self.t2c {
                    self.state = 'A';
                    out.push("State:A".to_string());
                    self.step_state_a(out);
                } else if !self.physics.ev_plugged {
                    self.close_t2s_session(out);
                    if self.config.has_schuko && self.physics.dom_plug_present {
                        self.dom_session_active = true;
                        self.dom_charge_start_ms = self.now_ms;
                        self.state = 'P';
                        out.push("State:P".to_string());
                    } else {
                        self.sb = false;
                        self.aux_relay = false;
                        self.state = 'A';
                        out.push("State:A".to_string());
                    }
                }
            }
            'P' => {
                // main_loop.cpp:469-529: resume via State:A; unplug does NOT emit SBF:0
                if self.sb && self.dom_2pc {
                    self.state = 'A';
                    out.push("State:A".to_string());
                    self.step_state_a(out);
                } else if !self.physics.dom_plug_present {
                    self.close_dom_session(out);
                    if self.physics.ev_plugged {
                        self.state = 'M';
                        out.push("State:M".to_string());
                    } else {
                        self.sb = false;
                        self.aux_relay = false;
                        self.state = 'A';
                        out.push("State:A".to_string());
                    }
                }
            }
            'N' => {
                if !self.physics.ev_plugged {
                    self.close_t2s_session(out);
                    self.state = 'A';
                    out.push("State:L".to_string());
                    out.push("State:A".to_string());
                } else if self.physics.cp_level != CpLevel::V3 {
                    self.state = 'B';
                    out.push("State:B".to_string());
                } else if self.config.has_schuko && self.physics.dom_plug_present {
                    // main_loop.cpp:429-438: fallback to domestic socket in State:N
                    if !self.dom_session_active {
                        self.dom_charge_start_ms = self.now_ms;
                        self.dom_session_active = true;
                    }
                    self.state = 'F';
                    out.push("State:F".to_string());
                }
            }
            _ => {}
        }
    }

    fn step_state_a(&mut self, out: &mut Vec<String>) {
        // Priority 1: Type 2 socket
        if self.physics.ev_plugged && self.t2c && (!self.rfid_e || self.badge_accepted) {
            if self.physics.lock_jammed {
                self.error_code = "0001".to_string();
                self.state = 'R';
                self.fault_latched = true;
                self.fault_time_ms = self.now_ms;
                out.push("E:0001".to_string());
                out.push("State:R".to_string());
                return;
            }
            self.physics.t2s_locked = true;
            self.cc_ca = self.physics.cable_pp_amps;
            if self.physics.cp_level == CpLevel::V6 {
                self.cp_direct_request = true;
            }
            self.eeprom.session_count += 1;
            self.t2s_session_active = true;
            self.t2s_charge_start_ms = self.now_ms;
            self.deferred_ref_ms = self.now_ms;
            self.sb = true;
            self.t2s_hp_s = 0;
            self.t2s_hc_s = 0;

            out.push(format!("CCCa:{}", self.cc_ca));
            out.push(format!("CCS:{}", self.ccs));
            out.push("SBF:1".to_string());
            out.push("Start".to_string());
            self.recompute_setpoint(false);
            self.state = 'B';
            out.push("State:B".to_string());
            return;
        }

        // Priority 2: Domestic 2P+T socket
        if self.config.has_schuko
            && self.physics.dom_plug_present
            && self.dom_2pc
            && (!self.rfid_e || self.badge_accepted)
        {
            self.eeprom.session_count += 1;
            self.dom_session_active = true;
            self.dom_charge_start_ms = self.now_ms;
            self.deferred_ref_ms = self.now_ms;
            self.sb = true;
            self.dom_hp_s = 0;
            self.dom_hc_s = 0;

            out.push("SBF:1".to_string());
            out.push("Start".to_string());
            self.state = 'F';
            out.push("State:F".to_string());
        }
    }

    fn step_state_b(&mut self, out: &mut Vec<String>) {
        if !self.physics.ev_plugged {
            self.t2s_wait_cumul_ms += self.now_ms.saturating_sub(self.t2s_charge_start_ms);
            self.state = 'L';
            out.push("State:L".to_string());
            out.push("SBF:0".to_string());
            self.sb = false;
            self.close_t2s_session(out);
            self.physics.t2s_locked = false;
            self.state = 'A';
            out.push("State:A".to_string());
            return;
        }

        if !self.sb || !self.t2c {
            self.enter_t2s_stop(out);
            return;
        }

        if self.is_charge_allowed_t2s() {
            self.dec_ms = 0;
            out.extend(self.recompute_setpoint(true));
            self.state = 'C';
            self.setpoint_time_ms = self.now_ms;
            self.cp_v6_since_ms = if self.physics.cp_level == CpLevel::V6 {
                Some(self.now_ms)
            } else {
                None
            };
            out.push("State:C".to_string());
        }
    }

    fn step_state_c(&mut self, out: &mut Vec<String>) {
        if !self.physics.ev_plugged {
            self.physics.cp_pwm_ocr = 255;
            self.t2s_wait_cumul_ms += self.now_ms.saturating_sub(self.t2s_charge_start_ms);
            self.state = 'L';
            out.push("State:L".to_string());
            out.push("SBF:0".to_string());
            self.sb = false;
            self.close_t2s_session(out);
            self.physics.t2s_locked = false;
            self.state = 'A';
            out.push("State:A".to_string());
            return;
        }

        // m5 (proximity_pilot.cpp:164-171, charge_states.cpp:1508-1520): diode fault E:0009 checked only at CP=6V
        if self.physics.cp_level == CpLevel::V6 && !self.physics.ev_diode_ok {
            self.physics.cp_pwm_ocr = 255;
            if self.physics.lock_jammed {
                self.error_code = "0002".to_string();
                self.state = 'R';
                self.fault_latched = true;
                self.fault_time_ms = self.now_ms;
                out.push("E:0002".to_string());
                out.push("State:R".to_string());
            } else {
                self.error_code = "0009".to_string();
                self.state = 'R';
                self.physics.t2s_locked = false;
                out.push("E:0009".to_string());
                out.push("State:R".to_string());
            }
            return;
        }

        if !self.sb || !self.t2c {
            self.physics.cp_pwm_ocr = 255;
            self.state = 'M';
            out.push("State:M".to_string());
            return;
        }

        if !self.is_charge_allowed_t2s() {
            self.physics.cp_pwm_ocr = 255;
            self.state = 'B';
            out.push("State:B".to_string());
            return;
        }

        if self.physics.cp_level == CpLevel::V3 {
            self.physics.cp_pwm_ocr = 255;
            self.state = 'N';
            out.push("State:N".to_string());
            return;
        }

        if self.physics.cp_level == CpLevel::V6 {
            let ready = if self.config.hw_has_rcd_6ma_sensor() {
                // faultSelftestStopInput() runs 1.2s HIGH + 1.2s LOW (2400ms) non-blocking selftest
                let started = *self.selftest_c_started_ms.get_or_insert(self.now_ms);
                self.now_ms.saturating_sub(started) >= 2400
            } else {
                // Legacy boards without 6mA sensor wait 500ms from SetpointTime (charge_states.cpp:1394)
                self.now_ms.saturating_sub(self.setpoint_time_ms) >= 500
            };
            if ready {
                self.selftest_c_started_ms = None;
                if self.physics.contactor1_stuck {
                    self.error_code = "0008".to_string();
                    self.state = 'R';
                    self.fault_latched = true;
                    self.fault_time_ms = self.now_ms;
                    out.push("E:0008".to_string());
                    out.push("State:R".to_string());
                    return;
                }
                self.t2s_wait_cumul_ms += self.now_ms.saturating_sub(self.t2s_charge_start_ms);
                self.t2s_charge_start_ms = self.now_ms;
                self.physics.contactor1_closed = true;
                self.physics.overcurrent_sec_count = 0;
                self.cph_logged = false;
                self.cph_elapsed_s = 0;
                // charge_states.cpp:1402: resync LastPublishedSec to avoid immediate CCI:0.15
                self.last_1s_ms = self.now_ms;
                out.push(self.format_cc());
                self.last_cc_publish_ms = self.now_ms;
                let next_st = if self.is_conditioning_active() {
                    'D'
                } else {
                    'E'
                };
                self.state = next_st;
                out.push(format!("State:{}", next_st));
            }
        } else {
            self.cp_v6_since_ms = None;
            self.selftest_c_started_ms = None;
            // 30s CP wakeup cycle (charge_states.cpp:1483, charge_sequence.cpp:35-56)
            if self.physics.cp_level == CpLevel::V9
                && !self.cp_wakeup_done
                && self.now_ms.saturating_sub(self.setpoint_time_ms) >= 30_000
            {
                self.cp_wakeup_done = true;
                out.extend(self.recompute_setpoint(true));
            }
            // charge_states.cpp:1470-1497: fallback C -> F after wakeup if domestic plug present
            if self.cp_wakeup_done
                && !self.rfid_e
                && self.config.has_schuko
                && self.physics.dom_plug_present
                && self.dom_2pc
                && self.t2s_charge_auth
            {
                if !self.dom_session_active {
                    self.dom_charge_start_ms = self.now_ms;
                    self.dom_session_active = true;
                }
                self.physics.cp_pwm_ocr = 255;
                self.state = 'F';
                out.push("State:F".to_string());
            }
        }
    }

    fn step_state_d_e(&mut self, out: &mut Vec<String>) {
        // Sudden unplug during active charge
        if !self.physics.ev_plugged {
            self.physics.contactor1_closed = false;
            self.physics.cp_pwm_ocr = 255;
            self.physics.measured_currents = [0.0; 3];
            self.t2s_charge_cumul_ms += self.now_ms.saturating_sub(self.t2s_charge_start_ms);
            self.state = 'L';
            out.push("State:L".to_string());
            out.push("SBF:0".to_string());
            self.sb = false;
            self.close_t2s_session(out);
            self.physics.t2s_locked = false;
            self.state = 'A';
            out.push("State:A".to_string());
            return;
        }

        // Vehicle suspends charge (CP -> 9V)
        if self.physics.cp_level == CpLevel::V9 {
            self.physics.contactor1_closed = false;
            self.physics.measured_currents = [0.0; 3];
            self.t2s_charge_cumul_ms += self.now_ms.saturating_sub(self.t2s_charge_start_ms);
            self.t2s_charge_start_ms = self.now_ms;
            self.setpoint_time_ms = self.now_ms;
            self.cp_wakeup_done = false;
            self.cp_direct_request = false;
            self.state = 'I';
            out.push("State:I".to_string());
            return;
        }

        if self.physics.cp_level == CpLevel::V3 {
            self.enter_w_deceleration('N', out);
            return;
        }

        // Station stop or authorization loss -> decelerate through State:W
        if !self.sb || !self.t2c {
            self.enter_w_deceleration('M', out);
            return;
        }
        if !self.is_charge_allowed_t2s() {
            self.enter_w_deceleration('B', out);
            return;
        }

        // Live D <-> E switch when FM2 changes
        let desired = if self.is_conditioning_active() {
            'D'
        } else {
            'E'
        };
        if self.state != desired {
            self.state = desired;
            out.push(format!("State:{}", desired));
        }
    }

    fn step_state_u(&mut self, out: &mut Vec<String>) {
        // main_loop.cpp:649-672: keep CP at +12V, wait up to 6100ms while CP == 6V,
        // then open contactor 1, accumulate T2S charge time, and enter State:V.
        let elapsed = self
            .u_started_ms
            .map(|s| self.now_ms.saturating_sub(s))
            .unwrap_or(6101);
        if self.physics.cp_level != CpLevel::V6 || elapsed >= 6101 {
            self.physics.contactor1_closed = false;
            self.physics.measured_currents = [0.0; 3];
            if self.t2s_session_active {
                self.t2s_charge_cumul_ms += self.now_ms.saturating_sub(self.t2s_charge_start_ms);
                self.t2s_charge_start_ms = self.now_ms;
            }
            self.u_started_ms = None;
            self.enter_state_v(out);
        }
    }

    fn enter_state_v(&mut self, out: &mut Vec<String>) {
        // main_loop.cpp:674-683: open contactor 2, unlock T2S, close T2S session with WT: ticket.
        self.state = 'V';
        out.push("State:V".to_string());
        self.physics.contactor2_closed = false;
        self.physics.measured_currents = [0.0; 3];
        if self.physics.t2s_locked {
            self.physics.t2s_locked = false;
        }
        self.close_t2s_session(out);
        self.physics.cp_pwm_ocr = 0;
    }

    fn enter_t2s_stop(&mut self, out: &mut Vec<String>) {
        // charge_stop.cpp:259-297: unlock unless RFIDInhibitUnlock holds the cable in State:K
        self.close_t2s_session(out);
        if self.rfid_inhibit_unlock {
            self.sb = true;
            self.state = 'K';
            out.push("State:K".to_string());
            return;
        }
        if self.physics.lock_jammed {
            self.error_code = "0002".to_string();
            self.state = 'R';
            self.fault_latched = true;
            self.fault_time_ms = self.now_ms;
            out.push("E:0002".to_string());
            out.push("State:R".to_string());
            return;
        }
        self.physics.t2s_locked = false;
        self.state = 'M';
        out.push("State:M".to_string());
    }

    fn enter_dom_stop(&mut self, out: &mut Vec<String>) {
        // charge_stop.cpp:103-123, 165-185: enter State:O when RFIDInhibitUnlock is active
        self.close_dom_session(out);
        if self.rfid_e && self.rfid_a != 1 && self.rfid_inhibit_unlock {
            self.sb = true;
            self.state = 'O';
            out.push("State:O".to_string());
        } else {
            self.state = 'P';
            out.push("State:P".to_string());
        }
    }

    pub fn enter_w_deceleration(&mut self, target: char, out: &mut Vec<String>) {
        self.physics.cp_pwm_ocr = 255;
        self.w_from_state = self.state;
        self.w_started_ms = Some(self.now_ms);
        self.w_target_state = target;
        self.state = 'W';
        out.push("State:W".to_string());
    }

    fn step_state_w(&mut self, out: &mut Vec<String>) {
        let elapsed = self
            .w_started_ms
            .map(|s| self.now_ms.saturating_sub(s))
            .unwrap_or(6100);
        if self.physics.cp_level != CpLevel::V6 || elapsed >= 6100 {
            self.physics.contactor1_closed = false;
            self.physics.measured_currents = [0.0; 3];
            self.t2s_charge_cumul_ms += self.now_ms.saturating_sub(self.t2s_charge_start_ms);
            self.t2s_charge_start_ms = self.now_ms;
            self.w_started_ms = None;

            let target = self.w_target_state;
            let from = self.w_from_state;
            self.state = target;
            if target == 'M' {
                self.enter_t2s_stop(out);
            } else if target == 'A' {
                self.close_t2s_session(out);
                if self.physics.lock_jammed {
                    self.error_code = "0002".to_string();
                    self.state = 'R';
                    self.fault_latched = true;
                    self.fault_time_ms = self.now_ms;
                    out.push("E:0002".to_string());
                    out.push("State:R".to_string());
                    return;
                }
                self.physics.t2s_locked = false;
                out.push("Unlock".to_string());
                out.push("State:A".to_string());
            } else if target == 'Y' {
                self.close_t2s_session(out);
                self.physics.t2s_locked = false;
                out.push("State:Y".to_string());
            } else {
                // charge_states.cpp:898-904: State:D -> State:W -> State:B emits SBF:1 before State:B
                if target == 'B' && from == 'D' {
                    out.push("SBF:1".to_string());
                }
                out.push(format!("State:{}", target));
            }
        }
    }

    fn step_state_i(&mut self, out: &mut Vec<String>) {
        if !self.physics.ev_plugged {
            self.physics.cp_pwm_ocr = 255;
            self.t2s_wait_cumul_ms += self.now_ms.saturating_sub(self.t2s_charge_start_ms);
            self.state = 'L';
            out.push("State:L".to_string());
            out.push("SBF:0".to_string());
            self.sb = false;
            self.close_t2s_session(out);
            self.physics.t2s_locked = false;
            self.state = 'A';
            out.push("State:A".to_string());
            return;
        }
        if !self.sb || !self.t2c {
            self.physics.cp_pwm_ocr = 255;
            self.state = 'M';
            out.push("State:M".to_string());
            return;
        }
        if self.physics.cp_level == CpLevel::V6 {
            self.state = 'B';
            out.push("State:B".to_string());
            return;
        }
        if !self.is_charge_allowed_t2s() {
            self.physics.cp_pwm_ocr = 255;
            self.state = 'J';
            out.push("State:J".to_string());
            return;
        }
        if !self.fcs && self.now_ms.saturating_sub(self.t2s_charge_start_ms) >= 1_200_000 {
            self.fcs = true;
            out.push("FCS:1".to_string());
        }
        // 30s CP wakeup cycle in State:I (charge_states.cpp:353)
        if self.physics.cp_level == CpLevel::V9
            && !self.cp_wakeup_done
            && self.now_ms.saturating_sub(self.setpoint_time_ms) >= 30_000
        {
            self.cp_wakeup_done = true;
            out.extend(self.recompute_setpoint(true));
        }
        // charge_states.cpp:300-310: fallback to domestic socket when EV is suspended in State:I
        if !self.rfid_e
            && self.config.has_schuko
            && self.physics.dom_plug_present
            && self.dom_2pc
            && self.t2s_charge_auth
        {
            if !self.dom_session_active {
                self.dom_charge_start_ms = self.now_ms;
                self.dom_session_active = true;
            }
            self.physics.cp_pwm_ocr = 255;
            self.state = 'F';
            out.push("State:F".to_string());
        }
    }

    fn step_state_j(&mut self, out: &mut Vec<String>) {
        if !self.physics.ev_plugged {
            self.t2s_wait_cumul_ms += self.now_ms.saturating_sub(self.t2s_charge_start_ms);
            self.state = 'L';
            out.push("State:L".to_string());
            out.push("SBF:0".to_string());
            self.sb = false;
            self.close_t2s_session(out);
            self.physics.t2s_locked = false;
            self.state = 'A';
            out.push("State:A".to_string());
            return;
        }
        if !self.sb || !self.t2c {
            self.enter_t2s_stop(out);
            return;
        }
        // charge_states.cpp:153-162: fallback to domestic socket when T2S is paused in State:J
        if !self.rfid_e && self.config.has_schuko && self.physics.dom_plug_present {
            if !self.dom_session_active {
                self.dom_charge_start_ms = self.now_ms;
                self.dom_session_active = true;
            }
            self.physics.cp_pwm_ocr = 255;
            self.state = 'F';
            out.push("State:F".to_string());
            return;
        }
        if self.is_charge_allowed_t2s() {
            out.extend(self.recompute_setpoint(true));
            self.state = 'I';
            out.push("State:I".to_string());
        }
    }

    fn preempt_dom_for_t2s(&mut self, out: &mut Vec<String>) {
        // state_f_handler.cpp:213-229: keep DOM session active while 2P+T remains plugged;
        // check lock_jammed -> E:0001 + State:R.
        self.physics.contactor2_closed = false;
        self.physics.measured_currents = [0.0; 3];
        self.selftest_f_started_ms = None;
        if self.physics.lock_jammed {
            self.error_code = "0001".to_string();
            self.state = 'R';
            self.fault_latched = true;
            self.fault_time_ms = self.now_ms;
            out.push("E:0001".to_string());
            out.push("State:R".to_string());
            return;
        }
        self.physics.t2s_locked = true;
        self.physics.cp_pwm_ocr = 255;
        self.cc_ca = self.physics.cable_pp_amps;
        self.eeprom.session_count += 1;
        self.t2s_session_active = true;
        self.t2s_charge_start_ms = self.now_ms;
        self.deferred_ref_ms = self.now_ms;
        self.recompute_setpoint(false);
        self.state = 'B';
        out.push("State:B".to_string());
    }

    fn step_state_f(&mut self, out: &mut Vec<String>) {
        // Type 2 preemption over domestic socket
        if self.physics.ev_plugged && self.t2c {
            self.preempt_dom_for_t2s(out);
            return;
        }

        if !self.physics.dom_plug_present {
            // state_f_handler.cpp:198: leaving State:F accumulates wait time into WT (dom_wait_cumul_ms)
            self.dom_wait_cumul_ms += self.now_ms.saturating_sub(self.dom_charge_start_ms);
            self.close_dom_session(out);
            self.state = 'A';
            out.push("SBF:0".to_string());
            self.sb = false;
            out.push("State:A".to_string());
            return;
        }

        if !self.sb || !self.dom_2pc {
            self.enter_dom_stop(out);
            return;
        }

        if self.is_charge_allowed_dom() {
            if self.config.hw_has_rcd_6ma_sensor() {
                let started = *self.selftest_f_started_ms.get_or_insert(self.now_ms);
                if self.now_ms.saturating_sub(started) < 2400 {
                    return;
                }
            }
            self.selftest_f_started_ms = None;
            if self.physics.contactor2_stuck {
                self.error_code = "0006".to_string();
                self.state = 'R';
                self.fault_latched = true;
                self.fault_time_ms = self.now_ms;
                out.push("E:0006".to_string());
                out.push("State:R".to_string());
                return;
            }
            self.dec_ms = 0;
            self.dom_wait_cumul_ms += self.now_ms.saturating_sub(self.dom_charge_start_ms);
            self.dom_charge_start_ms = self.now_ms;
            self.physics.contactor2_closed = true;
            self.physics.overcurrent_sec_count = 0;
            self.cph_logged = false;
            self.cph_elapsed_s = 0;
            // state_f_handler.cpp:137: resync LastPublishedSec to avoid immediate CCI:0.15
            self.last_1s_ms = self.now_ms;
            let next_st = if self.is_conditioning_active() {
                'G'
            } else {
                'H'
            };
            self.state = next_st;
            out.push(format!("State:{}", next_st));
        } else {
            self.selftest_f_started_ms = None;
        }
    }

    fn step_state_g_h(&mut self, out: &mut Vec<String>) {
        // Type 2 preemption cuts domestic charge immediately
        if self.physics.ev_plugged && self.t2c {
            self.dom_charge_cumul_ms += self.now_ms.saturating_sub(self.dom_charge_start_ms);
            self.preempt_dom_for_t2s(out);
            return;
        }

        if !self.physics.dom_plug_present
            || !self.sb
            || !self.dom_2pc
            || !self.is_charge_allowed_dom()
        {
            self.physics.contactor2_closed = false;
            self.physics.measured_currents = [0.0; 3];
            self.dom_charge_cumul_ms += self.now_ms.saturating_sub(self.dom_charge_start_ms);
            self.dom_charge_start_ms = self.now_ms;
            if !self.physics.dom_plug_present {
                self.close_dom_session(out);
                self.state = 'A';
                out.push("SBF:0".to_string());
                self.sb = false;
                out.push("State:A".to_string());
            } else if !self.sb || !self.dom_2pc {
                self.enter_dom_stop(out);
            } else {
                self.state = 'F';
                out.push("State:F".to_string());
            }
            return;
        }

        let desired = if self.is_conditioning_active() {
            'G'
        } else {
            'H'
        };
        if self.state != desired {
            self.state = desired;
            out.push(format!("State:{}", desired));
        }
    }
}
