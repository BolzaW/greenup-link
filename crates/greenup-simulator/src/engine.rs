use crate::fsm::BoardState;
use crate::physics::CpLevel;
pub use crate::profile::{EngineConfig, FirmwareProfile};
use crate::protocol::handle_serial_command;
use crate::tic::TicGridInput;
use std::time::{Duration, Instant};

/// Public snapshot of the simulated board state (used by CLI dashboard & test assertions).
#[derive(Debug, Clone)]
pub struct EngineState {
    pub state: char,
    pub cp_volts: f32,
    pub pp_amps: u8,
    pub contactor_closed: bool,
    pub contactor_dom_closed: bool,
    pub cc_limit: u8,
    pub car_max_amps: u8,
    pub measured_current: f32,
    pub measured_currents: [f32; 3],
    pub voltage: f32,
    pub energy_kwh: f32,
    pub error_code: String,
    pub t2c_authorized: bool,
    pub start_button: bool,
    pub functioning_mode: u8,
    pub external_signal_fm2: u8,
    pub derogation: bool,
    pub tic_test_mode: bool,
    pub rpi_mode: bool,
    pub t2s_locked: bool,
    pub dom_plug_present: bool,
}

pub struct AtmegaEngine {
    pub config: EngineConfig,
    pub board: BoardState,
    pub state: EngineState,
    last_wall_tick: Instant,
    energy_wh_acc: f64,
}

impl AtmegaEngine {
    pub fn new(config: EngineConfig) -> Self {
        let board = BoardState::new(config.clone());
        let mut eng = Self {
            config,
            board,
            state: EngineState {
                state: 'A',
                cp_volts: 12.0,
                pp_amps: 0,
                contactor_closed: false,
                contactor_dom_closed: false,
                cc_limit: 32,
                car_max_amps: 32,
                measured_current: 0.0,
                measured_currents: [0.0; 3],
                voltage: 230.0,
                energy_kwh: 0.0,
                error_code: "0000".to_string(),
                t2c_authorized: true,
                start_button: false,
                functioning_mode: 1,
                external_signal_fm2: 0,
                derogation: false,
                tic_test_mode: false,
                rpi_mode: false,
                t2s_locked: false,
                dom_plug_present: false,
            },
            last_wall_tick: Instant::now(),
            energy_wh_acc: 0.0,
        };
        eng.sync_snapshot();
        eng
    }

    fn sync_snapshot(&mut self) {
        let b = &self.board;
        self.state.state = b.state;
        self.state.cp_volts = b.physics.cp_level.volts() as f32;
        self.state.pp_amps = b.physics.cable_pp_amps;
        self.state.contactor_closed = b.physics.contactor1_closed;
        self.state.contactor_dom_closed = b.physics.contactor2_closed;
        self.state.cc_limit = b.cc;
        self.state.car_max_amps = b.physics.car_max_amps.round() as u8;
        self.state.measured_currents = b.physics.measured_currents;
        self.state.measured_current = b.physics.measured_currents[0];
        self.state.voltage = b.physics.voltage;
        self.state.energy_kwh = (self.energy_wh_acc / 1000.0) as f32;
        self.state.error_code = b.error_code.clone();
        self.state.t2c_authorized = b.t2c;
        self.state.start_button = b.sb;
        self.state.functioning_mode = b.computed_fm_code();
        self.state.external_signal_fm2 =
            (b.charge_authorized_fm2 as u8) | ((b.onoff_contact_mode as u8) << 1);
        self.state.derogation = b.aux_relay;
        self.state.tic_test_mode = b.tic.test_mode;
        self.state.rpi_mode = b.kit_com;
        self.state.t2s_locked = b.physics.t2s_locked;
        self.state.dom_plug_present = b.physics.dom_plug_present;
    }

    /// Emits initial boot frames (`E:0000`, `State:A`, `RaspberryPi?`).
    pub fn boot(&mut self) -> Vec<String> {
        let frames = self.board.boot_frames();
        self.sync_snapshot();
        frames
    }

    /// Advances the virtual ATmega clock by `dt` and returns all emitted frames.
    pub fn advance(&mut self, dt: Duration) -> Vec<String> {
        let dt_ms = dt.as_millis() as u64;
        let prev_ms = self.board.now_ms;
        let frames = self.board.advance_ms(dt_ms);
        let elapsed_s = (self.board.now_ms.saturating_sub(prev_ms) as f64) / 1000.0;
        if self.board.is_charging() && elapsed_s > 0.0 {
            let p_w = if self.board.is_t2s_charge() && self.config.phases == 3 {
                (self.board.physics.measured_currents[0]
                    + self.board.physics.measured_currents[1]
                    + self.board.physics.measured_currents[2]) as f64
                    * self.board.physics.voltage as f64
            } else {
                self.board.physics.measured_currents[0] as f64 * self.board.physics.voltage as f64
            };
            self.energy_wh_acc += (p_w * elapsed_s) / 3600.0;
        }
        self.sync_snapshot();
        frames
    }

    /// Real-time tick helper used by `AtmegaWorker`.
    pub fn tick(&mut self) -> Vec<String> {
        let now = Instant::now();
        let dt = now.duration_since(self.last_wall_tick);
        self.last_wall_tick = now;
        self.advance(dt.max(Duration::from_millis(1)))
    }

    /// Explicit delta-time tick helper.
    pub fn tick_with_dt(&mut self, dt_secs: f32) -> Vec<String> {
        let dt = Duration::from_secs_f32(dt_secs.max(0.0));
        self.advance(dt)
    }

    /// Processes an ASCII command frame received on `Serial1`.
    pub fn handle_command(&mut self, raw_cmd: &str) -> Vec<String> {
        let mut frames = handle_serial_command(&mut self.board, raw_cmd);
        frames.extend(self.board.advance_ms(0));
        self.sync_snapshot();
        frames
    }

    /// Event: Vehicle cable plugged into T2S socket (default max hardware cable).
    pub fn event_plug(&mut self) -> Vec<String> {
        self.event_plug_with_cable(self.config.max_hardware_amps)
    }

    /// Event: Vehicle cable plugged with explicit PP cable rating (13, 20, 32, 63 A).
    /// Matches `proximity_pilot.cpp:54-100`: any other resistance keeps `EVPlugged = 0`.
    pub fn event_plug_with_cable(&mut self, pp_amps: u8) -> Vec<String> {
        if !matches!(pp_amps, 13 | 20 | 32 | 63) {
            self.board.physics.ev_plugged = false;
            self.board.physics.cable_pp_amps = 0;
            let frames = self.board.advance_ms(0);
            self.sync_snapshot();
            return frames;
        }
        self.board.physics.ev_plugged = true;
        self.board.physics.cable_pp_amps = pp_amps;
        if self.board.physics.cp_level == CpLevel::V12 {
            self.board.physics.cp_level = CpLevel::V9;
        }
        let frames = self.board.advance_ms(0);
        self.sync_snapshot();
        frames
    }

    /// Event: Vehicle requests power (`CP -> 6V`) and completes 500ms debounce.
    pub fn event_charge(&mut self) -> Vec<String> {
        self.board.physics.cp_level = CpLevel::V6;
        let mut frames = self.board.advance_ms(0);
        frames.extend(self.board.advance_ms(500));
        if self.board.state == 'B' && self.board.is_charge_allowed_t2s() {
            frames.extend(self.board.advance_ms(500));
        }
        self.sync_snapshot();
        frames
    }

    /// Event: Vehicle suspends charge (`CP -> 9V`).
    pub fn event_pause_car(&mut self) -> Vec<String> {
        self.board.physics.cp_level = CpLevel::V9;
        let frames = self.board.advance_ms(0);
        self.sync_snapshot();
        frames
    }

    /// Event: Vehicle resumes charge (`CP -> 6V`).
    pub fn event_resume_car(&mut self) -> Vec<String> {
        self.board.physics.cp_level = CpLevel::V6;
        let mut frames = self.board.advance_ms(0);
        frames.extend(self.board.advance_ms(500));
        self.sync_snapshot();
        frames
    }

    /// Event: Cable unplugged from T2S socket (`CP -> 12V`, `PP -> 0`).
    pub fn event_unplug(&mut self) -> Vec<String> {
        self.board.physics.ev_plugged = false;
        self.board.physics.cable_pp_amps = 0;
        self.board.physics.cp_level = CpLevel::V12;
        self.board.physics.forced_car_currents = None;
        let frames = self.board.advance_ms(0);
        self.sync_snapshot();
        frames
    }

    /// Event: Domestic 2P+T (Schuko) plug inserted/removed.
    pub fn event_dom_plug(&mut self, present: bool) -> Vec<String> {
        self.board.physics.dom_plug_present = present;
        let frames = self.board.advance_ms(0);
        self.sync_snapshot();
        frames
    }

    /// Event: Set vehicle onboard charger max current.
    pub fn set_car_limit(&mut self, amps: u8) {
        self.board.physics.car_max_amps = amps as f32;
        self.sync_snapshot();
    }

    /// Event: Inject forced phase currents (or `None` to restore PWM-following).
    pub fn set_forced_currents(&mut self, currents: Option<[f32; 3]>) {
        self.board.physics.forced_car_currents = currents;
        self.sync_snapshot();
    }

    /// Event: Inject CP voltage level (`12`, `9`, `6`, `3`, `0`).
    pub fn set_cp_level(&mut self, level: CpLevel) -> Vec<String> {
        self.board.physics.cp_level = level;
        let frames = self.board.advance_ms(0);
        self.sync_snapshot();
        frames
    }

    /// Event: Set vehicle CP diode health.
    pub fn set_diode_ok(&mut self, ok: bool) -> Vec<String> {
        self.board.physics.ev_diode_ok = ok;
        let frames = self.board.advance_ms(0);
        self.sync_snapshot();
        frames
    }

    /// Event: Set dry contacts `[HC_closed, ONOFF_closed]`.
    pub fn set_dry_contacts(&mut self, hc_closed: bool, onoff_closed: bool) -> Vec<String> {
        self.board.physics.dry_contact_hc = hc_closed;
        self.board.physics.dry_contact_onoff = onoff_closed;
        let frames = self.board.advance_ms(0);
        self.sync_snapshot();
        frames
    }

    /// Event: Set mains power supply presence (`true` = 230V present).
    pub fn set_mains_present(&mut self, present: bool) -> Vec<String> {
        self.board.physics.mains_present = present;
        let frames = self.board.advance_ms(0);
        self.sync_snapshot();
        frames
    }

    /// Event: Update simulated Linky TIC grid feed.
    pub fn set_tic_grid(&mut self, grid: TicGridInput) {
        self.board.tic.grid = grid;
    }

    /// Event: Short press on the physical front button (toggles `SB`, emits `SBF:1/0`).
    pub fn event_button_short(&mut self) -> Vec<String> {
        self.board.sb = !self.board.sb;
        let mut frames = vec![format!("SBF:{}", if self.board.sb { 1 } else { 0 })];
        frames.extend(self.board.advance_ms(0));
        self.sync_snapshot();
        frames
    }

    /// Event: Long press on the physical front button (toggles `AuxRelay` / derogation).
    pub fn event_button_long(&mut self) -> Vec<String> {
        self.board.aux_relay = !self.board.aux_relay;
        let frames = self.board.advance_ms(0);
        self.sync_snapshot();
        frames
    }

    /// Event: Hardware fault injection (`0001`..`0015`).
    pub fn event_fault(&mut self, error_code: &str) -> Vec<String> {
        let clean = error_code.strip_prefix("E:").unwrap_or(error_code);
        match clean {
            "0001" | "0002" => {
                self.board.physics.lock_jammed = true;
            }
            "0003" => {
                return self.set_cp_level(CpLevel::V0);
            }
            "0007" | "0008" => {
                self.board.physics.contactor1_stuck = true;
            }
            "0009" => {
                return self.set_diode_ok(false);
            }
            "0012" => {
                self.board.physics.mains_present = false;
                let mut frames = self.board.advance_ms(0);
                frames.extend(self.board.advance_ms(400));
                self.sync_snapshot();
                return frames;
            }
            "0015" => {
                self.board.physics.rcd_6ma_fault = true;
            }
            _ => {}
        }
        self.board.physics.contactor1_closed = false;
        self.board.physics.contactor2_closed = false;
        self.board.physics.measured_currents = [0.0; 3];
        self.board.error_code = clean.to_string();
        self.board.state = match clean {
            "0003" => 'T',
            "0007" | "0015" => 'S',
            "0012" => 'V',
            _ => 'R',
        };
        self.sync_snapshot();
        vec![
            format!("E:{}", self.board.error_code),
            format!("State:{}", self.board.state),
        ]
    }

    /// Event: Clear injected faults and return to normal state.
    pub fn event_clear_fault(&mut self) -> Vec<String> {
        self.board.physics.lock_jammed = false;
        self.board.physics.contactor1_stuck = false;
        self.board.physics.contactor2_stuck = false;
        self.board.physics.stop_input_fault = false;
        self.board.physics.rcd_6ma_fault = false;
        self.board.physics.ev_diode_ok = true;
        self.board.physics.mains_present = true;
        self.board.fault_latched = false;
        self.board.error_code = "0000".to_string();
        if self.board.physics.ev_plugged {
            self.board.physics.cp_level = CpLevel::V9;
            self.board.state = 'B';
            self.sync_snapshot();
            vec!["E:0000".to_string(), "State:B".to_string()]
        } else {
            self.board.physics.cp_level = CpLevel::V12;
            self.board.state = 'A';
            self.sync_snapshot();
            vec!["E:0000".to_string(), "State:A".to_string()]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_engine_init_and_handshake() {
        let mut engine = AtmegaEngine::new(
            EngineConfig::for_reference("058001", 1).with_deterministic_noise(false),
        );
        let boot = engine.boot();
        assert_eq!(boot, vec!["E:0000", "State:A", "RaspberryPi?"]);

        assert_eq!(
            engine.handle_command("RaspberryPiModeOK"),
            vec!["DIP1:0", "DIP2:0", "DIP3:0", "DIP4:0", "Initialized:0"]
        );
        assert_eq!(engine.handle_command("Side?"), vec!["Side:49"]);
        assert_eq!(
            engine.handle_command("Reference?"),
            vec!["Reference:058001"]
        );
        assert_eq!(engine.handle_command("State?"), vec!["State:A"]);
    }

    #[test]
    fn test_engine_dual_side2_reference() {
        let mut engine = AtmegaEngine::new(
            EngineConfig::for_reference("058013", 2).with_deterministic_noise(false),
        );
        assert_eq!(engine.handle_command("RaspberryPiModeOK").len(), 5);
        assert_eq!(engine.handle_command("Side?"), vec!["Side:48"]);
        assert_eq!(
            engine.handle_command("Reference?"),
            vec!["Reference:058013"]
        );
    }

    #[test]
    fn test_charge_cycle_and_current_ramp() {
        let mut engine = AtmegaEngine::new(
            EngineConfig::for_reference("058001", 1).with_deterministic_noise(false),
        );
        engine.handle_command("RaspberryPiModeOK");

        // 1. Vehicle plugged -> State:B
        let frames_plug = engine.event_plug();
        assert!(frames_plug.contains(&"State:B".to_string()));
        assert_eq!(engine.state.state, 'B');
        assert_eq!(engine.state.cp_volts, 9.0);

        // 2. Advance 5s so initial 4.5s debounce passes -> State:C
        let frames_c = engine.advance(Duration::from_secs(5));
        assert!(frames_c.contains(&"State:C".to_string()));
        assert_eq!(engine.state.state, 'C');

        // 3. Vehicle requests power (CP=6V) -> State:E (after 2.4s RCD 6mA selftest)
        let mut frames_charge = engine.event_charge();
        frames_charge.extend(engine.advance(Duration::from_secs(3)));
        assert!(frames_charge.contains(&"State:E".to_string()));
        assert_eq!(engine.state.state, 'E');
        assert!(engine.state.contactor_closed);

        // 4. Advance 8s: current ramps up and emits CCI:
        let frames_run = engine.advance(Duration::from_secs(8));
        assert!(frames_run.iter().any(|f| f.starts_with("CCI:")));
        assert!(engine.state.measured_current > 20.0);

        // 5. Current limit modulation (CC:16)
        let frames_limit = engine.handle_command("CC:16");
        assert_eq!(frames_limit, vec!["CC:16"]);
        assert_eq!(engine.state.cc_limit, 16);

        engine.advance(Duration::from_secs(5));
        assert!((engine.state.measured_current - 16.0).abs() <= 1.0);

        // 6. User pauses via SBNOK -> decelerates through State:W -> State:M
        let frames_sbnok = engine.handle_command("SBNOK");
        assert!(frames_sbnok.contains(&"State:W".to_string()));
        let frames_stop = engine.advance(Duration::from_secs(7));
        assert!(frames_stop.contains(&"State:M".to_string()));
        assert_eq!(engine.state.state, 'M');
        assert!(!engine.state.contactor_closed);
        assert_eq!(engine.state.measured_current, 0.0);

        // 7. User resumes (SBOK) -> State:A -> State:B -> State:C -> State:E (4.5s + 2.4s selftest)
        engine.handle_command("SBOK");
        assert_eq!(engine.state.state, 'B');
        engine.advance(Duration::from_secs(8));
        assert_eq!(engine.state.state, 'E');

        // 8. Vehicle unplugged -> State:L -> WT:... -> State:A
        let frames_unplug = engine.event_unplug();
        assert!(frames_unplug.contains(&"State:L".to_string()));
        assert!(frames_unplug.iter().any(|f| f.starts_with("WT:")));
        assert!(frames_unplug.contains(&"State:A".to_string()));
        assert_eq!(engine.state.state, 'A');
    }
}
