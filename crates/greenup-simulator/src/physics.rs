use rand::rngs::StdRng;
use rand::{RngExt, SeedableRng};

/// Control Pilot voltage level according to IEC 61851-1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CpLevel {
    /// 12V: No vehicle connected.
    #[default]
    V12 = 12,
    /// 9V: Vehicle connected, not requesting power.
    V9 = 9,
    /// 6V: Vehicle requesting charge.
    V6 = 6,
    /// 3V: Vehicle requesting ventilation (unsupported).
    V3 = 3,
    /// 0V: Pilot short-circuit / fault.
    V0 = 0,
}

impl CpLevel {
    pub fn volts(self) -> u8 {
        self as u8
    }
}

/// Physical environment, vehicle & actuator hardware state.
#[derive(Debug)]
pub struct HardwarePhysics {
    // --- T2S Vehicle & Cable ---
    pub ev_plugged: bool,
    pub cable_pp_amps: u8,
    pub cp_level: CpLevel,
    pub ev_diode_ok: bool,
    pub car_max_amps: f32,
    /// Optional forced phase currents (used to inject overcurrent or asymmetric 3P/1P loads).
    pub forced_car_currents: Option<[f32; 3]>,

    // --- Domestic 2P+T (Schuko) ---
    pub dom_plug_present: bool,
    pub dom_load_amps: f32,

    // --- Actuators & Feedbacks ---
    pub t2s_locked: bool,
    pub lock_jammed: bool,
    pub contactor1_closed: bool,
    pub contactor1_stuck: bool,
    pub contactor2_closed: bool,
    pub contactor2_stuck: bool,
    pub cp_pwm_ocr: u8, // 255 = continuous +12V

    // --- Mains & Dry Contacts ---
    pub mains_present: bool,
    pub mains_loss_since_ms: Option<u64>,
    pub dry_contact_hc: bool,
    pub dry_contact_onoff: bool,

    // --- Fault Injection Flags ---
    pub stop_input_fault: bool,
    pub rcd_6ma_fault: bool,

    // --- Measured Electrical Telemetry ---
    pub measured_currents: [f32; 3],
    pub voltage: f32,
    pub single_phase_detected: bool,
    pub overcurrent_sec_count: u8,
    pub noise_enabled: bool,
    seed: u64,
    rng: StdRng,
}

impl Clone for HardwarePhysics {
    fn clone(&self) -> Self {
        Self {
            ev_plugged: self.ev_plugged,
            cable_pp_amps: self.cable_pp_amps,
            cp_level: self.cp_level,
            ev_diode_ok: self.ev_diode_ok,
            car_max_amps: self.car_max_amps,
            forced_car_currents: self.forced_car_currents,
            dom_plug_present: self.dom_plug_present,
            dom_load_amps: self.dom_load_amps,
            t2s_locked: self.t2s_locked,
            lock_jammed: self.lock_jammed,
            contactor1_closed: self.contactor1_closed,
            contactor1_stuck: self.contactor1_stuck,
            contactor2_closed: self.contactor2_closed,
            contactor2_stuck: self.contactor2_stuck,
            cp_pwm_ocr: self.cp_pwm_ocr,
            mains_present: self.mains_present,
            mains_loss_since_ms: self.mains_loss_since_ms,
            dry_contact_hc: self.dry_contact_hc,
            dry_contact_onoff: self.dry_contact_onoff,
            stop_input_fault: self.stop_input_fault,
            rcd_6ma_fault: self.rcd_6ma_fault,
            measured_currents: self.measured_currents,
            voltage: self.voltage,
            single_phase_detected: self.single_phase_detected,
            overcurrent_sec_count: self.overcurrent_sec_count,
            noise_enabled: self.noise_enabled,
            seed: self.seed,
            rng: StdRng::seed_from_u64(self.seed),
        }
    }
}

impl HardwarePhysics {
    pub fn new(max_amps: u8, _phases: u8, noise_enabled: bool, seed: u64) -> Self {
        Self {
            ev_plugged: false,
            cable_pp_amps: 0,
            cp_level: CpLevel::V12,
            ev_diode_ok: true,
            car_max_amps: max_amps as f32,
            forced_car_currents: None,
            dom_plug_present: false,
            dom_load_amps: 13.0,
            t2s_locked: false,
            lock_jammed: false,
            contactor1_closed: false,
            contactor1_stuck: false,
            contactor2_closed: false,
            contactor2_stuck: false,
            cp_pwm_ocr: 255,
            mains_present: true,
            mains_loss_since_ms: None,
            dry_contact_hc: false,
            dry_contact_onoff: false,
            stop_input_fault: false,
            rcd_6ma_fault: false,
            measured_currents: [0.0; 3],
            voltage: 230.0,
            // Stock firmware initializes SinglePhaseDetected = 1 even on 3-phase stations
            // (sketch_globals.cpp:51); it clears only once all 3 phases draw current in D/E.
            single_phase_detected: true,
            overcurrent_sec_count: 0,
            noise_enabled,
            seed,
            rng: StdRng::seed_from_u64(seed),
        }
    }

    pub fn reset_volatile(&mut self, _phases: u8) {
        self.contactor1_closed = false;
        self.contactor2_closed = false;
        self.t2s_locked = false;
        self.cp_pwm_ocr = 255;
        self.measured_currents = [0.0; 3];
        self.single_phase_detected = true;
        self.overcurrent_sec_count = 0;
        self.mains_loss_since_ms = None;
    }

    /// Computes effective target current per phase `[L1, L2, L3]` when a contactor is closed.
    pub fn compute_target_currents(
        &self,
        is_t2s_charge: bool,
        is_dom_charge: bool,
        phases: u8,
        pwm_advertised_amps: f32,
    ) -> [f32; 3] {
        if is_t2s_charge && self.contactor1_closed {
            if let Some(forced) = self.forced_car_currents {
                return forced;
            }
            if self.cp_pwm_ocr == 255 {
                // Continuous +12V: vehicle must stop drawing current (or is decelerating in W)
                return [0.0, 0.0, 0.0];
            }
            let target = self
                .car_max_amps
                .min(self.cable_pp_amps as f32)
                .min(pwm_advertised_amps)
                .max(0.0);
            if phases == 3 {
                [target, target, target]
            } else {
                [target, 0.0, 0.0]
            }
        } else if is_dom_charge && self.contactor2_closed {
            if let Some(forced) = self.forced_car_currents {
                return [forced[0], 0.0, 0.0];
            }
            [self.dom_load_amps.max(0.0), 0.0, 0.0]
        } else {
            [0.0, 0.0, 0.0]
        }
    }

    /// Advances electrical physics over `dt_secs`.
    pub fn step_electrical(
        &mut self,
        dt_secs: f32,
        is_t2s_charge: bool,
        is_dom_charge: bool,
        phases: u8,
        pwm_advertised_amps: f32,
        decelerating: bool,
    ) {
        if (!is_t2s_charge && !is_dom_charge)
            || (!self.contactor1_closed && !self.contactor2_closed)
        {
            self.measured_currents = [0.0; 3];
            return;
        }

        let targets = if decelerating {
            [0.0, 0.0, 0.0]
        } else {
            self.compute_target_currents(is_t2s_charge, is_dom_charge, phases, pwm_advertised_amps)
        };

        for i in 0..3 {
            let target = targets[i];
            let cur = self.measured_currents[i];
            if target <= 0.0 {
                self.measured_currents[i] = (cur - 15.0 * dt_secs).max(0.0);
            } else if cur < target {
                if cur == 0.0 {
                    self.measured_currents[i] = (0.15_f32).min(target);
                } else {
                    self.measured_currents[i] = (cur + 6.0 * dt_secs).min(target);
                }
            } else if cur > target {
                self.measured_currents[i] = (cur - 6.0 * dt_secs).max(target);
            }
        }

        if self.noise_enabled {
            for i in 0..3 {
                if self.measured_currents[i] > 1.0 {
                    let jitter: f32 = self.rng.random_range(-0.12..0.12);
                    self.measured_currents[i] = (self.measured_currents[i] + jitter).max(0.0);
                }
            }
            self.voltage = 230.0 + self.rng.random_range(-1.5..1.5);
        } else {
            self.voltage = 230.0;
        }

        if is_t2s_charge {
            self.single_phase_detected = !(self.measured_currents[0] > 0.0
                && self.measured_currents[1] > 0.0
                && self.measured_currents[2] > 0.0);
        } else {
            self.single_phase_detected = true;
        }
    }
}
