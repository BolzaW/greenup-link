/// Simulated Linky TIC grid feed mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TicFeedMode {
    #[default]
    Absent,
    Historic1200,
    Standard9600,
}

/// Custom firmware (`V00.11.91`) Linky TIC operating mode (`TICMode:<0..4>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TicOperatingMode {
    Disabled = 0,
    #[default]
    Normal = 1,
    ShedOnly = 2,
    HcHpOnly = 3,
    TelemetryOnly = 4,
}

impl TicOperatingMode {
    pub fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Disabled),
            1 => Some(Self::Normal),
            2 => Some(Self::ShedOnly),
            3 => Some(Self::HcHpOnly),
            4 => Some(Self::TelemetryOnly),
            _ => None,
        }
    }

    pub fn code(self) -> u8 {
        self as u8
    }
}

/// Grid measurements injected into the simulated TIC interface.
#[derive(Debug, Clone, PartialEq)]
pub struct TicGridInput {
    pub feed_mode: TicFeedMode,
    /// Single-phase subscription current in A (Historic `ISOUSC`).
    pub isousc: u16,
    /// Instantaneous phase currents in A (Historic `IINST` / `IINST1..3`).
    pub iinst: [u16; 3],
    /// Standard mode `PREF` (kVA).
    pub pref_kva: u16,
    /// Standard mode `URMS1..3` (V).
    pub urms: [u16; 3],
    /// Standard mode `IRMS1..3` (A).
    pub irms: [u16; 3],
    /// Legacy alias kept for convenience (= `irms[0]`).
    pub irms1: u16,
    /// Standard mode `SINSTS1..3` (VA) or `SINSTS` (VA on mono).
    pub sinsts: [u16; 3],
    /// Optional override specifying whether the Linky meter itself is three-phase
    /// (`None` infers from non-zero L2/L3 currents/powers, independent of board phases).
    pub three_phase_meter: Option<bool>,
    /// Whether the meter reports Off-Peak (`HC` / `CREUSE`).
    pub is_hc: bool,
    // --- Extended domotic fields for Custom FW `TICInfo?` ---
    pub sinsti: Option<u16>,
    pub east: Option<u32>,
    pub eait: Option<u32>,
    pub easf01: Option<u32>,
    pub easf02: Option<u32>,
    pub ntarf: Option<u8>,
    pub stge: Option<String>,
    pub ltarf: Option<String>,
    pub papp: Option<u16>,
    pub base: Option<u32>,
    pub hchc: Option<u32>,
    pub hchp: Option<u32>,
    pub adps: Option<u16>,
    pub demain: Option<String>,
    pub ptec: Option<String>,
}

impl Default for TicGridInput {
    fn default() -> Self {
        Self {
            feed_mode: TicFeedMode::Absent,
            isousc: 45,
            iinst: [5, 0, 0],
            pref_kva: 9,
            urms: [230, 230, 230],
            irms: [5, 0, 0],
            irms1: 5,
            sinsts: [1150, 0, 0],
            three_phase_meter: None,
            is_hc: true,
            sinsti: None,
            east: None,
            eait: None,
            easf01: None,
            easf02: None,
            ntarf: None,
            stge: None,
            ltarf: None,
            papp: None,
            base: None,
            hchc: None,
            hchp: None,
            adps: None,
            demain: None,
            ptec: None,
        }
    }
}

/// Internal runtime state of the TIC subsystem on the ATmega2560.
#[derive(Debug, Clone)]
pub struct TicRuntimeState {
    pub enabled: bool,
    pub test_mode: bool,
    pub baud_detect_pending: bool,
    /// `0` = not detected / Historic 1200, `1` = Standard 9600.
    pub detected_standard_baud: bool,
    pub frame_seen: bool,
    /// `V00.11.92+` isolated SRAM freshness flag (`S_TIC_DATA_VALID` @ `0x13FE`),
    /// cleared after 30 s without a valid TIC group while preserving `frame_seen`.
    pub data_valid: bool,
    pub cc_tic: u8,
    pub tic_is_hc: bool,
    pub overload_125pct: bool,
    pub t2s_shed_active: bool,
    pub t2s_shed_resume_pending: bool,
    pub t2s_shed_resume_running: bool,
    pub t2s_shed_resume_start_ms: Option<u64>,
    pub dom_shed_active: bool,
    pub dom_shed_resume_at_ms: Option<u64>,
    pub dom_hold_samples: [f32; 5],
    pub dom_hold_idx: usize,
    pub dom_hold_count: usize,
    pub last_frame_ms: u64,
    pub tic_op_mode: TicOperatingMode,
    pub overload_start_ms: Option<u64>,
    pub grid: TicGridInput,
}

impl TicRuntimeState {
    pub fn new(initial_ccs: u8, has_tic: bool) -> Self {
        Self {
            enabled: has_tic,
            test_mode: false,
            baud_detect_pending: has_tic,
            detected_standard_baud: false,
            frame_seen: false,
            data_valid: false,
            cc_tic: initial_ccs,
            tic_is_hc: true,
            overload_125pct: false,
            t2s_shed_active: false,
            t2s_shed_resume_pending: false,
            t2s_shed_resume_running: false,
            t2s_shed_resume_start_ms: None,
            dom_shed_active: false,
            dom_shed_resume_at_ms: None,
            dom_hold_samples: [0.0; 5],
            dom_hold_idx: 0,
            dom_hold_count: 0,
            last_frame_ms: 0,
            tic_op_mode: TicOperatingMode::Normal,
            overload_start_ms: None,
            grid: TicGridInput::default(),
        }
    }

    /// Runs baudrate detection when in `State::A` and returns spontaneous `TICTestB:` if in test mode.
    pub fn poll_baud_detection(&mut self, in_state_a: bool, has_tic: bool) -> Option<String> {
        if !in_state_a || !has_tic || !self.baud_detect_pending {
            return None;
        }
        let baud_str = match self.grid.feed_mode {
            TicFeedMode::Standard9600 => {
                self.detected_standard_baud = true;
                self.baud_detect_pending = false;
                "9600"
            }
            TicFeedMode::Historic1200 => {
                self.detected_standard_baud = false;
                self.baud_detect_pending = false;
                "1200"
            }
            TicFeedMode::Absent => {
                self.detected_standard_baud = false;
                "0"
            }
        };
        if self.test_mode {
            Some(format!("TICTestB:{}", baud_str))
        } else {
            None
        }
    }

    /// Evaluates TIC grid data against stock `V01.19.02` rules.
    /// Returns optional `TICTestC:<amps>` trace when `TICTM:1` is active.
    pub fn evaluate_stock(
        &mut self,
        now_ms: u64,
        is_mono: bool,
        single_phase_detected: bool,
        station_measured_avg_a: f32,
        in_session_t2s_or_dom: bool,
        in_dom_charge: bool,
    ) -> Option<String> {
        if !self.enabled && !self.test_mode {
            return None;
        }
        if self.grid.feed_mode == TicFeedMode::Absent {
            // If no TIC frame for 10s, stock firmware marks absence without forcing 0A shed.
            return None;
        }

        self.last_frame_ms = now_ms;

        // Stock V01.19.02 quirk (tic_parser.cpp:125-130, 158-160): LTARF is checked with
        // indexOf("CREUSE") == 0, so Linky labels like "HEURE CREUSE", "HC  BLEU", or "BASE"
        // are always treated as Peak Hours (HP).
        let is_hc_effective = match &self.grid.ltarf {
            Some(label) => label.starts_with("CREUSE"),
            None => self.grid.is_hc,
        };

        // Stock V01.19.02 quirk (tic_parser.cpp:148-183): 3-phase Standard 9600 looks for
        // SINST1..3 instead of Linky SINSTS1..3, so CCTIC update and TICTestC: never execute.
        if self.grid.feed_mode == TicFeedMode::Standard9600 && !is_mono {
            self.tic_is_hc = is_hc_effective;
            return None;
        }

        self.frame_seen = true;
        self.tic_is_hc = is_hc_effective;

        // m9 (tic_parser.cpp:139): truncate (int)CCI instead of rounding
        let ev_a = if in_session_t2s_or_dom {
            station_measured_avg_a.max(0.0) as i32
        } else {
            0
        };

        let new_cc_tic: u8 = match self.grid.feed_mode {
            TicFeedMode::Standard9600 => {
                let u = self.grid.urms[0] as f32;
                let pref = self.grid.pref_kva as f32;
                if u > 200.0 && u < 250.0 && pref > 0.0 && pref < 100.0 {
                    let irms = if self.grid.irms[0] > 0 {
                        self.grid.irms[0] as f32
                    } else {
                        self.grid.irms1 as f32
                    };
                    let avail_f = (pref * 1000.0 * 0.85) / u - irms + (ev_a as f32);
                    let ratio = (irms / ((pref * 1000.0) / u)) * 100.0;
                    self.overload_125pct = (ratio as i32) >= 125;
                    // Stock V01.19.02 quirk: signed float cast to unsigned byte (wraps negative values).
                    (avail_f as i32 as i8) as u8
                } else {
                    self.cc_tic
                }
            }
            TicFeedMode::Historic1200 => {
                let isousc = self.grid.isousc as i32;
                if isousc > 0 {
                    // tic_parser.cpp:248-263: uses only IINST1 while SinglePhaseDetected == 1
                    let i_ref = if is_mono || single_phase_detected {
                        self.grid.iinst[0] as i32
                    } else {
                        *self.grid.iinst.iter().max().unwrap_or(&0) as i32
                    };
                    let mut avail = ((isousc as f32) * 0.85 - (i_ref as f32)) as i32 + ev_a;
                    let ratio = ((i_ref as f32) / (isousc as f32)) * 100.0;
                    self.overload_125pct = (ratio as i32) >= 125;
                    if avail < 0 {
                        avail = 0;
                    }
                    avail.min(255) as u8
                } else {
                    self.cc_tic
                }
            }
            TicFeedMode::Absent => self.cc_tic,
        };

        self.cc_tic = new_cc_tic;

        // tic_parser.cpp:89-99: TICTM:1 inhibits load shedding
        if self.test_mode {
            self.overload_125pct = false;
            self.dom_shed_active = false;
            self.reset_t2s_shed_state();
            return Some(format!("TICTestC:{}", self.cc_tic));
        }

        // Domestic socket load-shedding hysteresis (5-sample average floor, 10 min resume cooldown)
        if in_dom_charge {
            self.dom_hold_samples[self.dom_hold_idx] = station_measured_avg_a;
            self.dom_hold_idx = (self.dom_hold_idx + 1) % 5;
            if self.dom_hold_count < 5 {
                self.dom_hold_count += 1;
            }
            let sum: f32 = self.dom_hold_samples[..self.dom_hold_count].iter().sum();
            let avg = sum / (self.dom_hold_count as f32);
            let threshold = avg.max(1.0);
            if (self.cc_tic as f32) < threshold || self.overload_125pct {
                self.dom_shed_active = true;
                self.dom_shed_resume_at_ms = Some(now_ms + 600_000);
            }
        } else if self.dom_shed_active {
            if let Some(resume_at) = self.dom_shed_resume_at_ms {
                // tic_load_shedding.cpp:134-194: +1 A hysteresis on resume after shedding
                if now_ms >= resume_at && !self.overload_125pct && self.cc_tic >= 9 {
                    self.dom_shed_active = false;
                    self.dom_shed_resume_at_ms = None;
                }
            }
        }

        None
    }

    /// Resets the T2S dynamic load-shedding latch and 10-minute recovery timer.
    pub fn reset_t2s_shed_state(&mut self) {
        self.t2s_shed_active = false;
        self.t2s_shed_resume_pending = false;
        self.t2s_shed_resume_running = false;
        self.t2s_shed_resume_start_ms = None;
    }

    /// Mirrors `ticShedDomesticSocket(threshold)` (`tic_load_shedding.cpp:67-127, 205-235`),
    /// which governs **T2S** states `'B'`, `'C'`, `'D'`, `'E'`, `'I'`, `'J'` (`DOMChargeAuth`).
    ///
    /// Threshold is `8 A` on single-phase (or when `SinglePhaseDetected == 1`),
    /// and `13 A` on active three-phase T2S charging.
    /// After shedding, recovery in `'B'`/`'J'` requires `CCTIC >= threshold` for `600_000 ms` (10 min).
    pub fn update_t2s_shedding(
        &mut self,
        now_ms: u64,
        state: char,
        is_single_phase_or_detected: bool,
        aux_relay: bool,
    ) {
        if !matches!(state, 'B'..='J' | 'W') {
            self.reset_t2s_shed_state();
            return;
        }
        if !self.enabled || self.test_mode {
            if self.test_mode {
                self.overload_125pct = false;
                self.reset_t2s_shed_state();
            }
            return;
        }
        if matches!(
            self.tic_op_mode,
            TicOperatingMode::Disabled
                | TicOperatingMode::HcHpOnly
                | TicOperatingMode::TelemetryOnly
        ) {
            self.reset_t2s_shed_state();
            return;
        }

        let threshold: u8 = if is_single_phase_or_detected { 8 } else { 13 };
        let allowed_by_tariff = self.tic_is_hc || aux_relay;

        if (state == 'B' || state == 'J')
            && self.cc_tic >= threshold
            && !self.overload_125pct
            && !self.t2s_shed_resume_pending
            && !self.t2s_shed_resume_running
            && allowed_by_tariff
        {
            self.t2s_shed_active = false;
        } else if matches!(state, 'C' | 'D' | 'E' | 'I')
            && !self.overload_125pct
            && !self.t2s_shed_resume_pending
            && !self.t2s_shed_resume_running
            && allowed_by_tariff
        {
            if self.cc_tic < threshold {
                self.t2s_shed_active = true;
                self.t2s_shed_resume_pending = true;
            }
        } else if self.overload_125pct {
            self.t2s_shed_active = true;
            self.t2s_shed_resume_pending = true;
        } else if !allowed_by_tariff {
            self.t2s_shed_active = true;
        }

        if (state == 'B' || state == 'J')
            && self.cc_tic >= threshold
            && self.t2s_shed_resume_pending
        {
            self.t2s_shed_resume_start_ms = Some(now_ms);
            self.t2s_shed_resume_pending = false;
            self.t2s_shed_resume_running = true;
        }

        if (state == 'B' || state == 'J')
            && self.cc_tic >= threshold
            && self.t2s_shed_resume_running
        {
            if let Some(start) = self.t2s_shed_resume_start_ms {
                if now_ms.saturating_sub(start) >= 600_000 {
                    self.t2s_shed_resume_pending = false;
                    self.t2s_shed_resume_running = false;
                    self.t2s_shed_resume_start_ms = None;
                    if allowed_by_tariff && !self.overload_125pct {
                        self.t2s_shed_active = false;
                    }
                }
            }
        }
    }

    /// Applies `TICMode:<0..4>` effects for Custom FW `V00.11.91` / `V00.11.92`.
    pub fn set_custom_mode(&mut self, mode: TicOperatingMode) {
        self.tic_op_mode = mode;
        if mode == TicOperatingMode::Disabled {
            self.frame_seen = false;
            self.data_valid = false;
        }
        if matches!(
            mode,
            TicOperatingMode::Disabled
                | TicOperatingMode::HcHpOnly
                | TicOperatingMode::TelemetryOnly
        ) {
            self.cc_tic = 63;
            self.overload_125pct = false;
            self.overload_start_ms = None;
            self.reset_t2s_shed_state();
        }
        if matches!(
            mode,
            TicOperatingMode::Disabled
                | TicOperatingMode::ShedOnly
                | TicOperatingMode::TelemetryOnly
        ) {
            self.tic_is_hc = true;
        }
    }

    /// `V00.11.92+`: expires cached TIC SRAM telemetry after `30,000 ms` without a valid TIC group,
    /// preserving `frame_seen` so native front-panel red-LED behavior is untouched.
    pub fn check_signal_loss_timeout(&mut self, now_ms: u64) {
        if !self.frame_seen {
            self.data_valid = false;
            return;
        }
        if self.data_valid && now_ms.saturating_sub(self.last_frame_ms) >= 30_000 {
            self.data_valid = false;
            self.overload_start_ms = None;
        }
    }

    /// Evaluates TIC grid data against Custom FW `V00.11.91` rules.
    pub fn evaluate_custom(
        &mut self,
        now_ms: u64,
        is_mono: bool,
        station_measured_avg_a: f32,
        in_session_t2s_or_dom: bool,
        in_dom_charge: bool,
    ) -> Option<String> {
        let mode = self.tic_op_mode;
        if mode == TicOperatingMode::Disabled && !self.test_mode {
            self.set_custom_mode(TicOperatingMode::Disabled);
            return None;
        }
        if !self.enabled && !self.test_mode {
            return None;
        }
        if self.grid.feed_mode == TicFeedMode::Absent {
            return None;
        }

        self.frame_seen = true;
        self.data_valid = true;
        self.last_frame_ms = now_ms;
        self.detected_standard_baud = self.grid.feed_mode == TicFeedMode::Standard9600;

        let want_hchp = matches!(mode, TicOperatingMode::HcHpOnly | TicOperatingMode::Normal);
        let want_shed = matches!(mode, TicOperatingMode::ShedOnly | TicOperatingMode::Normal);

        if want_hchp {
            self.tic_is_hc = self.grid.is_hc;
        } else {
            self.tic_is_hc = true;
        }

        let ev_a = if in_session_t2s_or_dom {
            station_measured_avg_a.round().max(0.0) as i32
        } else {
            0
        };

        if want_shed {
            let mut overload_now = false;
            let new_cc = match self.grid.feed_mode {
                TicFeedMode::Standard9600 => {
                    if self.grid.pref_kva > 0 {
                        if is_mono {
                            let u = if (180..=260).contains(&self.grid.urms[0]) {
                                self.grid.urms[0] as i32
                            } else {
                                230
                            };
                            let i_max = (self.grid.pref_kva as i32 * 1000) / u;
                            let irms = if self.grid.irms[0] > 0 {
                                self.grid.irms[0] as i32
                            } else if self.grid.irms1 > 0 {
                                self.grid.irms1 as i32
                            } else {
                                (self.grid.sinsts[0] as i32) / u
                            };
                            let mut dispo = i_max - irms + ev_a;
                            if dispo > i_max {
                                dispo = i_max;
                            }
                            overload_now = irms >= (self.grid.pref_kva as i32 * 1250) / u;
                            dispo.clamp(0, 63) as u8
                        } else {
                            let pref_p = (self.grid.pref_kva as i32 * 1000) / 3;
                            let mut dispo = 63i32;
                            for ph in 0..3 {
                                let u = if (180..=260).contains(&self.grid.urms[ph]) {
                                    self.grid.urms[ph] as i32
                                } else {
                                    230
                                };
                                let ic = (self.grid.sinsts[ph] as i32) / u;
                                let d = (pref_p / u) - ic;
                                if d < dispo {
                                    dispo = d;
                                }
                            }
                            dispo.clamp(0, 63) as u8
                        }
                    } else {
                        self.cc_tic
                    }
                }
                TicFeedMode::Historic1200 => {
                    let isousc = self.grid.isousc as i32;
                    if isousc > 0 {
                        if is_mono {
                            let iinst = self.grid.iinst[0] as i32;
                            let mut dispo = isousc - iinst + ev_a;
                            if dispo > isousc {
                                dispo = isousc;
                            }
                            overload_now = iinst >= (isousc + (isousc >> 2));
                            dispo.clamp(0, 63) as u8
                        } else {
                            let mut dispo = 63i32;
                            for &i_ph in &self.grid.iinst {
                                let d = isousc - (i_ph as i32);
                                if d < dispo {
                                    dispo = d;
                                }
                            }
                            dispo.clamp(0, 63) as u8
                        }
                    } else {
                        self.cc_tic
                    }
                }
                TicFeedMode::Absent => self.cc_tic,
            };

            self.cc_tic = new_cc;
            if overload_now {
                let start = *self.overload_start_ms.get_or_insert(now_ms);
                self.overload_125pct = now_ms.saturating_sub(start) >= 30_000;
            } else {
                self.overload_start_ms = None;
                self.overload_125pct = false;
            }
        } else {
            self.cc_tic = 63;
            self.overload_start_ms = None;
            self.overload_125pct = false;
            self.reset_t2s_shed_state();
        }

        if in_dom_charge && want_shed {
            if self.cc_tic < 8 || self.overload_125pct {
                self.dom_shed_active = true;
                self.dom_shed_resume_at_ms = Some(now_ms + 600_000);
            }
        } else if self.dom_shed_active {
            if let Some(resume_at) = self.dom_shed_resume_at_ms {
                // tic_load_shedding.cpp:134-194: +1 A hysteresis on resume after shedding
                if now_ms >= resume_at && !self.overload_125pct && self.cc_tic >= 9 {
                    self.dom_shed_active = false;
                    self.dom_shed_resume_at_ms = None;
                }
            }
        }

        if self.test_mode {
            Some(format!("TICTestC:{}", self.cc_tic))
        } else {
            None
        }
    }

    /// Formats `TICInfo:...` response for Custom FW `V00.11.91` / `V00.11.92`.
    /// Per `custom_commands.cpp`, emitted phase registers depend on what
    /// the Linky meter sent, NOT on whether the charging station itself is mono or 3-phase.
    pub fn format_tic_info(&self, _is_mono: bool, use_data_valid: bool) -> String {
        let active = if use_data_valid {
            self.data_valid
        } else {
            self.frame_seen
        };
        if !active
            || self.tic_op_mode == TicOperatingMode::Disabled
            || (self.grid.feed_mode == TicFeedMode::Absent && !self.data_valid)
        {
            return "TICInfo:AUCUN".to_string();
        }

        let mut out = String::from("TICInfo:");
        let effective_mode = match self.grid.feed_mode {
            TicFeedMode::Absent => {
                if self.detected_standard_baud {
                    TicFeedMode::Standard9600
                } else {
                    TicFeedMode::Historic1200
                }
            }
            other => other,
        };
        match effective_mode {
            TicFeedMode::Standard9600 => {
                let meter_is_tri = self.grid.three_phase_meter.unwrap_or(
                    self.grid.sinsts[1] > 0
                        || self.grid.sinsts[2] > 0
                        || self.grid.irms[1] > 0
                        || self.grid.irms[2] > 0,
                );
                out.push_str("STANDARD");
                out.push_str(&format!(";URMS1:{}", self.grid.urms[0]));
                if meter_is_tri {
                    out.push_str(&format!(
                        ";URMS2:{};URMS3:{}",
                        self.grid.urms[1], self.grid.urms[2]
                    ));
                }
                let irms1 = if self.grid.irms[0] > 0 {
                    self.grid.irms[0]
                } else {
                    self.grid.irms1
                };
                out.push_str(&format!(";IRMS1:{}", irms1));
                if meter_is_tri {
                    out.push_str(&format!(
                        ";IRMS2:{};IRMS3:{}",
                        self.grid.irms[1], self.grid.irms[2]
                    ));
                }
                out.push_str(&format!(";PREF:{}", self.grid.pref_kva));
                if meter_is_tri {
                    out.push_str(&format!(
                        ";SINSTS1:{};SINSTS2:{};SINSTS3:{}",
                        self.grid.sinsts[0], self.grid.sinsts[1], self.grid.sinsts[2]
                    ));
                } else {
                    out.push_str(&format!(";SINSTS:{}", self.grid.sinsts[0]));
                }
                if let Some(v) = self.grid.sinsti {
                    out.push_str(&format!(";SINSTI:{}", v));
                }
                if let Some(v) = self.grid.east {
                    out.push_str(&format!(";EAST:{}", v));
                }
                if let Some(v) = self.grid.eait {
                    out.push_str(&format!(";EAIT:{}", v));
                }
                if let Some(v) = self.grid.easf01 {
                    out.push_str(&format!(";EASF01:{}", v));
                }
                if let Some(v) = self.grid.easf02 {
                    out.push_str(&format!(";EASF02:{}", v));
                }
                if let Some(v) = self.grid.ntarf {
                    out.push_str(&format!(";NTARF:{}", v));
                }
                if let Some(ref v) = self.grid.stge {
                    out.push_str(&format!(";STGE:{}", v));
                }
                let ltarf = self.grid.ltarf.as_deref().unwrap_or(if self.grid.is_hc {
                    "HEURE CREUSE"
                } else {
                    "HEURE PLEINE"
                });
                out.push_str(&format!(";LTARF:{}", ltarf));
            }
            TicFeedMode::Historic1200 => {
                let meter_is_tri = self
                    .grid
                    .three_phase_meter
                    .unwrap_or(self.grid.iinst[1] > 0 || self.grid.iinst[2] > 0);
                out.push_str("HISTORIQUE");
                out.push_str(&format!(";IINST:{}", self.grid.iinst[0]));
                if meter_is_tri {
                    out.push_str(&format!(
                        ";IINST2:{};IINST3:{}",
                        self.grid.iinst[1], self.grid.iinst[2]
                    ));
                }
                out.push_str(&format!(";ISOUSC:{}", self.grid.isousc));
                if let Some(v) = self.grid.papp {
                    out.push_str(&format!(";PAPP:{}", v));
                }
                if let Some(v) = self.grid.base {
                    out.push_str(&format!(";BASE:{}", v));
                }
                if let Some(v) = self.grid.hchc {
                    out.push_str(&format!(";HCHC:{}", v));
                }
                if let Some(v) = self.grid.hchp {
                    out.push_str(&format!(";HCHP:{}", v));
                }
                if let Some(v) = self.grid.adps {
                    out.push_str(&format!(";ADPS:{}", v));
                }
                if let Some(ref v) = self.grid.demain {
                    out.push_str(&format!(";DEMAIN:{}", v));
                }
                let ptec = self.grid.ptec.as_deref().unwrap_or(if self.grid.is_hc {
                    "HC.."
                } else {
                    "HP.."
                });
                out.push_str(&format!(";PTEC:{}", ptec));
            }
            TicFeedMode::Absent => return "TICInfo:AUCUN".to_string(),
        }
        out
    }
}
