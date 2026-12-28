/// Firmware profile simulated by `greenup-simulator`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FirmwareProfile {
    /// Official Legrand stock firmware `V01.19.02` (default).
    #[default]
    StockV01_19_02,
    /// Custom patched firmware `V00.11.91` (from `greenup-flash`).
    CustomV00_11_91,
    /// Custom patched firmware `V00.11.92` (`SessionCount?`, `TotalEnergy?`, 30 s TIC cache expiry).
    CustomV00_11_92,
}

impl FirmwareProfile {
    pub fn is_custom(self) -> bool {
        matches!(self, Self::CustomV00_11_91 | Self::CustomV00_11_92)
    }

    pub fn has_eeprom_counters(self) -> bool {
        matches!(self, Self::CustomV00_11_92)
    }

    pub fn has_tic_loss_expiry(self) -> bool {
        matches!(self, Self::CustomV00_11_92)
    }
}

/// Operating mode matching `FM:1..6`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OpMode {
    #[default]
    DirectCharge = 1,
    RemoteControl = 2,
    Programming = 4,
    Modbus = 5,
    Ocpp = 6,
}

impl OpMode {
    pub fn from_code(code: u8) -> Self {
        match code {
            2 => Self::RemoteControl,
            4 => Self::Programming,
            5 => Self::Modbus,
            6 => Self::Ocpp,
            _ => Self::DirectCharge,
        }
    }

    pub fn code(self) -> u8 {
        self as u8
    }
}

/// Weekly calendar window (`0xFF` = unprogrammed).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CalendarSlot {
    pub start_hour: u8,
    pub start_minute: u8,
    pub end_hour: u8,
    pub end_minute: u8,
}

impl Default for CalendarSlot {
    fn default() -> Self {
        Self {
            start_hour: 0xFF,
            start_minute: 0xFF,
            end_hour: 0xFF,
            end_minute: 0xFF,
        }
    }
}

/// Static hardware & factory configuration for a simulated ATmega2560 board.
#[derive(Debug, Clone)]
pub struct EngineConfig {
    pub profile: FirmwareProfile,
    pub side: u8,
    pub reference: String,
    pub serial_number: String,
    pub software_version: String,
    pub hardware_version: String,
    pub week_year_production: String,
    pub phases: u8,
    pub max_hardware_amps: u8,
    pub has_schuko: bool,
    pub has_tic: bool,
    pub extended_range: bool,
    /// Physical DIP switches 1..4 (`[DIP1, DIP2, DIP3, DIP4]` as reported by `RaspberryPiModeOK`).
    pub dip_switches: [bool; 4],
    /// Enables realistic sensor jitter (+/- 0.15A, +/- 1.5V). Disable in deterministic tests.
    pub noise_enabled: bool,
    pub seed: u64,
    /// Initial persisted EEPROM session counter (exposed by `SessionCount?` on `V00.11.92+`).
    pub initial_session_count: u32,
    /// Initial persisted EEPROM cumulative energy in Wh (exposed by `TotalEnergy?` on `V00.11.92+`).
    pub initial_total_energy_wh: u32,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            profile: FirmwareProfile::StockV01_19_02,
            side: 1,
            reference: "058001".to_string(),
            serial_number: "261029".to_string(),
            software_version: "V01.19.02".to_string(),
            hardware_version: "V02.01.01".to_string(),
            week_year_production: "42W26".to_string(),
            phases: 1,
            max_hardware_amps: 32,
            has_schuko: false,
            has_tic: true,
            extended_range: true,
            dip_switches: [false, false, false, false],
            noise_enabled: true,
            seed: 0x5A17_2026,
            initial_session_count: 0,
            initial_total_energy_wh: 0,
        }
    }
}

impl EngineConfig {
    /// Preset configuration based on an official Legrand commercial reference.
    pub fn for_reference(reference: &str, side: u8) -> Self {
        let clean = reference.replace(' ', "");
        let mut cfg = Self {
            side,
            reference: clean.clone(),
            serial_number: format!("{}{:02}", clean.chars().take(4).collect::<String>(), side),
            ..Default::default()
        };

        match clean.as_str() {
            // Plastic single point without kit
            "058000" => cfg.set_caps(1, 20, false, true, false),
            "058001" => cfg.set_caps(1, 32, false, true, true),
            "058002" => cfg.set_caps(3, 32, false, true, true),
            "058003" => cfg.set_caps(1, 20, true, true, false),
            "058004" => cfg.set_caps(1, 32, true, true, true),
            "058030" => cfg.set_caps(1, 20, true, false, false),
            "058035" => cfg.set_caps(1, 32, true, false, true),

            // Plastic single point with kit
            "059000" => cfg.set_caps(1, 20, false, false, false),
            "059001" => cfg.set_caps(1, 32, false, false, true),
            "059002" => cfg.set_caps(3, 32, false, false, true),
            "059003" => cfg.set_caps(1, 20, true, false, false),
            "059004" => cfg.set_caps(1, 32, true, false, true),
            "059005" => cfg.set_caps(1, 20, false, true, false),
            "059006" => cfg.set_caps(1, 32, false, true, true),
            "059007" => cfg.set_caps(3, 32, false, true, true),
            "059008" => cfg.set_caps(1, 20, true, true, false),
            "059009" => cfg.set_caps(1, 32, true, true, true),
            "059030" => cfg.set_caps(1, 20, true, false, false),
            "059035" => cfg.set_caps(1, 32, true, false, true),
            "059070" => cfg.set_caps(1, 20, true, false, false),
            "059071" => cfg.set_caps(1, 32, true, false, true),

            // Metal single point
            "058010" => cfg.set_caps(1, 20, true, true, false),
            "058012" => cfg.set_caps(1, 32, true, true, true),
            "058014" => cfg.set_caps(3, 32, true, true, true),
            "058041" | "059010" | "059041" => cfg.set_caps(1, 20, true, false, false),
            "058043" | "059012" | "059043" => cfg.set_caps(1, 32, true, false, true),
            "058048" | "059014" | "059048" => cfg.set_caps(3, 32, true, false, true),

            // Metal dual point (12 references)
            "058011" | "059011" | "058042" | "059042" => cfg.set_caps(1, 20, true, false, false),
            "058013" | "059013" | "058044" | "059044" => cfg.set_caps(1, 32, true, false, true),
            "058015" | "059015" | "058049" | "059049" => cfg.set_caps(3, 32, true, false, true),

            _ => cfg.set_caps(1, 32, false, false, true),
        }
        cfg
    }

    fn set_caps(
        &mut self,
        phases: u8,
        max_amps: u8,
        has_schuko: bool,
        has_tic: bool,
        extended_range: bool,
    ) {
        self.phases = phases;
        self.max_hardware_amps = max_amps;
        self.has_schuko = has_schuko;
        self.has_tic = has_tic;
        self.extended_range = extended_range;
    }

    /// Disables stochastic noise (recommended for deterministic unit/integration tests).
    pub fn with_deterministic_noise(mut self, enabled: bool) -> Self {
        self.noise_enabled = enabled;
        self
    }

    /// Selects between stock `V01.19.02` and custom `V00.11.91` firmware profiles.
    pub fn with_custom_firmware(self, enabled: bool) -> Self {
        if enabled {
            self.with_firmware_profile(FirmwareProfile::CustomV00_11_91)
        } else {
            self.with_firmware_profile(FirmwareProfile::StockV01_19_02)
        }
    }

    /// Explicitly selects a simulated [`FirmwareProfile`] and updates `software_version`.
    pub fn with_firmware_profile(mut self, profile: FirmwareProfile) -> Self {
        self.profile = profile;
        self.software_version = match profile {
            FirmwareProfile::StockV01_19_02 => "V01.19.02".to_string(),
            FirmwareProfile::CustomV00_11_91 => "V00.11.91".to_string(),
            FirmwareProfile::CustomV00_11_92 => "V00.11.92".to_string(),
        };
        self
    }

    /// Pre-populates the simulated ATmega2560 EEPROM lifetime counters (`SessionCount`, `TotalEnergy`).
    pub fn with_initial_eeprom_counters(
        mut self,
        session_count: u32,
        total_energy_wh: u32,
    ) -> Self {
        self.initial_session_count = session_count;
        self.initial_total_energy_wh = total_energy_wh;
        self
    }

    /// Mirrors `hwHasRCD6maSensor()` (`leaf_functions.cpp:302-320`).
    /// Returns `true` for `058xxx`, `059005..=059009`, and `059070..=059071`.
    pub fn hw_has_rcd_6ma_sensor(&self) -> bool {
        let bytes = self.reference.as_bytes();
        if bytes.len() < 6 {
            return false;
        }
        if bytes[2] == b'8' {
            return true;
        }
        if bytes[4] == b'0' {
            return (b'5'..=b'9').contains(&bytes[5]);
        }
        if bytes[4] == b'7' {
            return (b'0'..=b'1').contains(&bytes[5]);
        }
        false
    }

    /// Computes `[CCSL1, CCSL2, CCSL3, CCSL4]` current step table from DIP1/DIP2 & hardware.
    pub fn compute_current_steps(&self) -> [u8; 4] {
        let is_mono = self.phases == 1;
        let dip1 = self.dip_switches[0];
        let dip2 = self.dip_switches[1];

        match (is_mono, self.extended_range, dip1, dip2) {
            (true, true, false, false) => [32, 25, 20, 16],
            (true, true, true, false) => [25, 20, 16, 12],
            (true, true, false, true) => [20, 16, 12, 8],
            (true, true, true, true) => [16, 13, 10, 8],

            (false, true, false, false) => [32, 25, 20, 16],
            (false, true, true, false) => [25, 20, 16, 13],
            (false, true, false, true) => [20, 18, 16, 13],
            (false, true, true, true) => [16, 15, 14, 13],

            (true, false, false, _) => [20, 16, 12, 8],
            (true, false, true, _) => [16, 13, 10, 8],

            (false, false, false, _) => [20, 18, 16, 13],
            (false, false, true, _) => [16, 15, 14, 13],
        }
    }
}

/// Persistent non-volatile EEPROM state preserved across software `Reset` (`State:X`).
#[derive(Debug, Clone)]
pub struct EepromState {
    pub reference: String,
    pub serial_number: String,
    pub software_version: String,
    pub hardware_version: String,
    pub week_year_production: String,
    /// Raw ASCII byte for `Side` (`b'1'` = 49 for Side 1, `b'0'` = 48 for Side 2).
    pub side_char: u8,
    pub cc_el: u8,
    pub op_mode: OpMode,
    pub sleep_mode: bool,
    pub ble_enabled: bool,
    pub modbus_addr: u8,
    pub modbus_ema: bool,
    pub modbus_dlma: bool,
    pub modbus_parity: u8,
    pub modbus_baud: u8,
    pub modbus_sb: u8,
    pub fault_count: u8,
    pub session_count: u32,
    pub total_energy_wh: u32,
    pub calendar: [CalendarSlot; 7],
}

impl EepromState {
    pub fn from_config(cfg: &EngineConfig) -> Self {
        let steps = cfg.compute_current_steps();
        let side_char = if cfg.side == 2 { b'0' } else { b'1' };
        Self {
            reference: normalize_6(&cfg.reference, '0'),
            serial_number: normalize_6(&cfg.serial_number, '0'),
            software_version: cfg.software_version.clone(),
            hardware_version: cfg.hardware_version.clone(),
            week_year_production: cfg.week_year_production.clone(),
            side_char,
            cc_el: steps[0],
            op_mode: OpMode::DirectCharge,
            sleep_mode: false,
            ble_enabled: true,
            modbus_addr: if cfg.side == 2 { 2 } else { 1 },
            modbus_ema: false,
            modbus_dlma: false,
            modbus_parity: 1, // Even
            modbus_baud: 3,   // 19200 (sketch_globals.cpp:64)
            modbus_sb: 0,     // 1 stop bit
            fault_count: 0,
            session_count: cfg.initial_session_count,
            total_energy_wh: cfg.initial_total_energy_wh,
            calendar: [CalendarSlot::default(); 7],
        }
    }

    /// 6-character digit-only form of `SoftwareVersion` (e.g. `"011902"`).
    pub fn sw_6(&self) -> [u8; 6] {
        extract_6_digits(&self.software_version)
    }

    /// 6-character digit-only form of `HardwareVersion` (e.g. `"020101"`).
    pub fn hw_6(&self) -> [u8; 6] {
        extract_6_digits(&self.hardware_version)
    }

    /// 4-character `WWYY` form of `WeekYearProduction` (e.g. `"4226"`).
    pub fn wy_4(&self) -> [u8; 4] {
        let digits: Vec<u8> = self
            .week_year_production
            .bytes()
            .filter(|b| b.is_ascii_digit())
            .collect();
        let mut out = [b'0'; 4];
        for (i, &b) in digits.iter().take(4).enumerate() {
            out[i] = b;
        }
        out
    }

    pub fn ref_6(&self) -> [u8; 6] {
        let mut out = [b'0'; 6];
        for (i, b) in self.reference.bytes().take(6).enumerate() {
            out[i] = b;
        }
        out
    }

    pub fn sn_6(&self) -> [u8; 6] {
        let mut out = [b'0'; 6];
        for (i, b) in self.serial_number.bytes().take(6).enumerate() {
            out[i] = b;
        }
        out
    }
}

fn normalize_6(s: &str, pad: char) -> String {
    let mut out: String = s
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(6)
        .collect();
    while out.len() < 6 {
        out.push(pad);
    }
    out
}

fn extract_6_digits(s: &str) -> [u8; 6] {
    let digits: Vec<u8> = s.bytes().filter(|b| b.is_ascii_digit()).collect();
    let mut out = [b'0'; 6];
    for (i, &b) in digits.iter().take(6).enumerate() {
        out[i] = b;
    }
    out
}
