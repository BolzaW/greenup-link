//! Isolated custom-firmware protocol extensions (`V00.X.X`).
//!
//! All types, commands, and events specific to custom ATmega2560 firmwares live here
//! so that stock `Command` / `ProtocolEvent` remain 1:1 mirrors of the official
//! Legrand firmware.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

use crate::commands::{MAX_CURRENT_AMPS, MIN_CURRENT_AMPS};

/// Capability bitflags for versioned custom ATmega2560 firmwares (`V00.X.X`).
///
/// Used both by [`CustomFirmwareSpec`] and by `greenup-driver`'s low-level
/// hardware interlock so commands introduced in newer custom firmware versions
/// (e.g. `SessionCount?` / `TotalEnergy?` in `V00.11.92`) are never transmitted
/// to older custom boards (`V00.11.90` / `V00.11.91`) or stock boards (`V01.X.X`).
pub mod caps {
    /// `About?` firmware identification banner (`V00.11.90+`).
    pub const BASE_ABOUT: u32 = 1 << 0;
    /// 16-bit 1 kHz Timer3 Control Pilot PWM with 6.0 A floor mono & tri (`V00.11.90+`).
    pub const PWM_16BIT_6A: u32 = 1 << 1;
    /// Linky TIC operating modes (`TICMode?`, `TICMode:0..4`) and telemetry (`TICInfo?`) (`V00.11.90+`).
    pub const TIC_CONTROL: u32 = 1 << 2;
    /// 0.1 A fractional current setpoint (`CC:xx.y`) (`V00.11.90+`).
    pub const FLOAT_CURRENT: u32 = 1 << 3;
    /// Hardware SRAM heap isolation (`__malloc_heap_start = 0x1400`) (`V00.11.91+`).
    pub const ISOLATED_SRAM_HEAP: u32 = 1 << 4;
    /// Read-only EEPROM lifetime counters (`SessionCount?`, `TotalEnergy?`) (`V00.11.92+`).
    pub const EEPROM_COUNTERS: u32 = 1 << 5;
    /// Automatic 30 s Linky TIC signal-loss SRAM cache expiration (`TICInfo:AUCUN`) (`V00.11.92+`).
    pub const TIC_LOSS_EXPIRY: u32 = 1 << 6;

    /// Baseline capability mask for `V00.11.90`.
    pub const V00_11_90: u32 = BASE_ABOUT | PWM_16BIT_6A | TIC_CONTROL | FLOAT_CURRENT;
    /// Capability mask for `V00.11.91`.
    pub const V00_11_91: u32 = V00_11_90 | ISOLATED_SRAM_HEAP;
    /// Capability mask for `V00.11.92+`.
    pub const V00_11_92: u32 = V00_11_91 | EEPROM_COUNTERS | TIC_LOSS_EXPIRY;
}

/// Parsed numeric version of a custom ATmega2560 firmware (`V00.<minor>.<patch>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct CustomVersion {
    pub minor: u8,
    pub patch: u8,
}

impl CustomVersion {
    pub const fn new(minor: u8, patch: u8) -> Self {
        Self { minor, patch }
    }

    /// Parses a `V00.<minor>.<patch>` (or `v00.<minor>.<patch>`) version string.
    /// Rejects official `V01.X.X` firmwares and malformed strings.
    pub fn parse(version: &str) -> Option<Self> {
        let trimmed = version.trim();
        let rest = trimmed
            .strip_prefix("V00.")
            .or_else(|| trimmed.strip_prefix("v00."))?;
        let (minor_str, patch_str) = rest.split_once('.')?;
        if minor_str.is_empty()
            || patch_str.is_empty()
            || patch_str.contains('.')
            || !minor_str.bytes().all(|b| b.is_ascii_digit())
            || !patch_str.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        let minor = minor_str.parse::<u8>().ok()?;
        let patch = patch_str.parse::<u8>().ok()?;
        Some(Self { minor, patch })
    }
}

/// Capabilities detected for a recognized custom firmware version (`V00.X.X`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomFirmwareSpec {
    pub version: String,
    pub parsed_version: CustomVersion,
    pub has_16bit_pwm_6a: bool,
    pub has_tic_control: bool,
    pub has_float_current: bool,
    pub has_isolated_sram_heap: bool,
    pub has_eeprom_counters: bool,
    pub has_tic_loss_expiry: bool,
}

impl CustomFirmwareSpec {
    /// Detects whether a `SoftwareVersion:` string corresponds to a custom firmware (`V00.X.X`).
    /// Official firmwares use `V01.X.X` or higher and return `None`.
    pub fn from_version(version: &str) -> Option<Self> {
        let trimmed = version.trim();
        let parsed = CustomVersion::parse(trimmed)?;
        Some(Self {
            version: trimmed.to_string(),
            parsed_version: parsed,
            has_16bit_pwm_6a: true,
            has_tic_control: true,
            has_float_current: true,
            has_isolated_sram_heap: parsed >= CustomVersion::new(11, 91),
            has_eeprom_counters: parsed >= CustomVersion::new(11, 92),
            has_tic_loss_expiry: parsed >= CustomVersion::new(11, 92),
        })
    }

    /// Returns the bitmask of capabilities enabled for this custom firmware version.
    pub fn capabilities_mask(&self) -> u32 {
        let mut mask = caps::BASE_ABOUT;
        if self.has_16bit_pwm_6a {
            mask |= caps::PWM_16BIT_6A;
        }
        if self.has_tic_control {
            mask |= caps::TIC_CONTROL;
        }
        if self.has_float_current {
            mask |= caps::FLOAT_CURRENT;
        }
        if self.has_isolated_sram_heap {
            mask |= caps::ISOLATED_SRAM_HEAP;
        }
        if self.has_eeprom_counters {
            mask |= caps::EEPROM_COUNTERS;
        }
        if self.has_tic_loss_expiry {
            mask |= caps::TIC_LOSS_EXPIRY;
        }
        mask
    }

    /// Returns `true` if this custom firmware version supports the given [`CustomCommand`].
    pub fn supports_command(&self, cmd: &CustomCommand) -> bool {
        (self.capabilities_mask() & cmd.required_capability()) != 0
    }
}

/// Operating mode of the ATmega Linky TIC handler (`TICMode:<0..4>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum TicOperatingMode {
    /// `0`: TIC completely disabled (no shedding, no HC/HP, no telemetry).
    Disabled = 0,
    /// `1`: Normal mode (dynamic shedding + HC/HP tariff management).
    Normal = 1,
    /// `2`: Dynamic shedding only (HC/HP forced to HC / authorized).
    ShedOnly = 2,
    /// `3`: HC/HP tariff management only (dynamic shedding disabled).
    HcHpOnly = 3,
    /// `4`: Read-only telemetry mode (domotics only; shedding and HC/HP disabled).
    TelemetryOnly = 4,
}

impl TicOperatingMode {
    pub fn code(self) -> u8 {
        self as u8
    }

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

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Disabled => "disabled",
            Self::Normal => "normal",
            Self::ShedOnly => "shed_only",
            Self::HcHpOnly => "hc_hp_only",
            Self::TelemetryOnly => "telemetry_only",
        }
    }

    pub fn from_str_loose(s: &str) -> Option<Self> {
        let normalized = s.trim().to_ascii_lowercase();
        if let Ok(code) = normalized.parse::<u8>() {
            return Self::from_code(code);
        }
        match normalized.as_str() {
            "disabled" | "off" => Some(Self::Disabled),
            "normal" | "both" => Some(Self::Normal),
            "shed_only" | "shedding" => Some(Self::ShedOnly),
            "hc_hp_only" | "hchp_only" | "hchp" => Some(Self::HcHpOnly),
            "telemetry_only" | "read_only" | "domotic" => Some(Self::TelemetryOnly),
            _ => None,
        }
    }
}

impl fmt::Display for TicOperatingMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Detected Linky TIC frame format reported by `TICInfo:`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TicFrameMode {
    None,
    Historic,
    Standard,
    Other(String),
}

/// Typed value for a single Linky TIC register.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum TicValue {
    Int(u64),
    Float(f64),
    Text(String),
}

/// Adaptable high-level representation of `TICInfo:` telemetry, compatible with
/// single-phase / three-phase and Historic / Standard Linky modes without `null` bloat.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TicInfoData {
    pub mode: TicFrameMode,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fields: BTreeMap<String, TicValue>,
}

const TEXT_ONLY_TIC_KEYS: &[&str] = &[
    "STGE", "PTEC", "LTARF", "DEMAIN", "ADCO", "NGTF", "MSG1", "MSG2", "DATE",
];

impl TicInfoData {
    /// Parses the payload after `TICInfo:` (e.g. `AUCUN` or `STANDARD;URMS1:227;...`).
    pub fn parse(payload: &str) -> Option<Self> {
        let trimmed = payload.trim();
        if trimmed.is_empty() {
            return None;
        }

        let mut parts = trimmed.split(';');
        let mode_raw = parts.next()?.trim();
        let mode = match mode_raw.to_ascii_uppercase().as_str() {
            "AUCUN" => TicFrameMode::None,
            "HISTORIQUE" => TicFrameMode::Historic,
            "STANDARD" => TicFrameMode::Standard,
            other => TicFrameMode::Other(other.to_string()),
        };

        let mut fields = BTreeMap::new();
        for segment in parts {
            let seg = segment.trim();
            if seg.is_empty() {
                continue;
            }
            if let Some((k, v)) = seg.split_once(':') {
                let key = k.trim().to_ascii_uppercase();
                let val = v.trim();
                if key.is_empty() || val.is_empty() {
                    continue;
                }
                let parsed_val = if TEXT_ONLY_TIC_KEYS.contains(&key.as_str()) {
                    TicValue::Text(val.to_string())
                } else if let Ok(int_val) = val.parse::<u64>() {
                    TicValue::Int(int_val)
                } else if let Ok(float_val) = val.parse::<f64>() {
                    TicValue::Float(float_val)
                } else {
                    TicValue::Text(val.to_string())
                };
                fields.insert(key, parsed_val);
            }
        }

        Some(Self { mode, fields })
    }
}

/// Errors when constructing a custom firmware command.
#[derive(Debug, Clone, PartialEq)]
pub enum CustomCommandError {
    FloatCurrentOutOfRange(f32),
}

impl fmt::Display for CustomCommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CustomCommandError::FloatCurrentOutOfRange(a) => write!(
                f,
                "float current {:.1}A out of bounds ({}..={}A)",
                a, MIN_CURRENT_AMPS, MAX_CURRENT_AMPS
            ),
        }
    }
}

impl std::error::Error for CustomCommandError {}

/// Commands specific to custom ATmega2560 firmwares (`V00.X.X`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CustomCommand {
    /// `About?` – Queries custom firmware metadata banner (`V00.11.90+`).
    GetAbout,
    /// `TICMode?` – Queries current TIC operating mode (`0..=4`) (`V00.11.90+`).
    GetTicMode,
    /// `TICMode:<0..4>` – Sets TIC operating mode (`V00.11.90+`).
    SetTicMode(TicOperatingMode),
    /// `TICInfo?` – Queries aggregated Linky TIC telemetry frame (`V00.11.90+`).
    GetTicInfo,
    /// `CC:<XX.X>` – Sets floating-point supervisor current limit in tenths of an Ampere (`60..=320` -> `6.0A..=32.0A`) (`V00.11.90+`).
    SetFloatCurrentLimit(u16),
    /// `SessionCount?` – Queries persistent lifetime charging session count from EEPROM mirror (`V00.11.92+`).
    GetSessionCount,
    /// `TotalEnergy?` – Queries persistent cumulative lifetime energy in Wh from EEPROM mirror (`V00.11.92+`).
    GetTotalEnergy,
}

impl CustomCommand {
    /// Validates and builds `CC:<XX.X>` rounded to 0.1A precision.
    pub fn set_float_current_limit(amps: f32) -> Result<Self, CustomCommandError> {
        if !amps.is_finite() {
            return Err(CustomCommandError::FloatCurrentOutOfRange(amps));
        }
        let tenths_f = (amps * 10.0).round();
        if tenths_f < (MIN_CURRENT_AMPS as f32 * 10.0)
            || tenths_f > (MAX_CURRENT_AMPS as f32 * 10.0)
        {
            return Err(CustomCommandError::FloatCurrentOutOfRange(amps));
        }
        Ok(Self::SetFloatCurrentLimit(tenths_f as u16))
    }

    /// Returns the capability bit required on the target custom firmware to execute this command.
    pub fn required_capability(&self) -> u32 {
        match self {
            Self::GetAbout => caps::BASE_ABOUT,
            Self::GetTicMode | Self::SetTicMode(_) | Self::GetTicInfo => caps::TIC_CONTROL,
            Self::SetFloatCurrentLimit(_) => caps::FLOAT_CURRENT,
            Self::GetSessionCount | Self::GetTotalEnergy => caps::EEPROM_COUNTERS,
        }
    }

    pub fn as_frame(&self) -> String {
        match self {
            Self::GetAbout => "About?".to_string(),
            Self::GetTicMode => "TICMode?".to_string(),
            Self::SetTicMode(mode) => format!("TICMode:{}", mode.code()),
            Self::GetTicInfo => "TICInfo?".to_string(),
            Self::SetFloatCurrentLimit(tenths) => {
                let whole = tenths / 10;
                let frac = tenths % 10;
                if frac == 0 {
                    format!("CC:{:02}", whole)
                } else {
                    format!("CC:{:02}.{}", whole, frac)
                }
            }
            Self::GetSessionCount => "SessionCount?".to_string(),
            Self::GetTotalEnergy => "TotalEnergy?".to_string(),
        }
    }

    pub fn expected_rx_prefix(&self) -> Option<&'static str> {
        match self {
            Self::GetAbout => Some("About:"),
            Self::GetTicMode | Self::SetTicMode(_) => Some("TICMode:"),
            Self::GetTicInfo => Some("TICInfo:"),
            Self::SetFloatCurrentLimit(_) => Some("CC:"),
            Self::GetSessionCount => Some("SessionCount:"),
            Self::GetTotalEnergy => Some("TotalEnergy:"),
        }
    }

    pub fn matches_response(&self, rx_line: &str) -> bool {
        if let Some(prefix) = self.expected_rx_prefix() {
            rx_line.starts_with(prefix)
        } else {
            false
        }
    }
}

/// Incoming serial events specific to custom ATmega2560 firmwares (`V00.X.X`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum CustomEvent {
    /// `About:<info>`
    About(String),
    /// `TICMode:<0..4>`
    TicMode(TicOperatingMode),
    /// `TICMode:NOK`
    TicModeError,
    /// `TICInfo:<mode>[;KEY:VAL...]`
    TicInfo(TicInfoData),
    /// `CC:<XX.X>` (fractional setpoint reported by custom firmware)
    FloatLimitAmps(f32),
    /// `SessionCount:<u32>` (persistent lifetime session count, `V00.11.92+`)
    SessionCount(u32),
    /// `TotalEnergy:<u32>` (persistent cumulative lifetime energy in Wh, `V00.11.92+`)
    TotalEnergyWh(u32),
}

/// Attempts to parse a raw serial line as a custom-firmware event.
/// Returns `None` for all stock frames.
pub fn parse_custom_line(trimmed: &str) -> Option<CustomEvent> {
    if let Some(val) = trimmed.strip_prefix("About:") {
        return Some(CustomEvent::About(val.trim().to_string()));
    }
    if let Some(val) = trimmed.strip_prefix("TICMode:") {
        let v = val.trim();
        if v.eq_ignore_ascii_case("NOK") {
            return Some(CustomEvent::TicModeError);
        }
        if let Ok(code) = v.parse::<u8>()
            && let Some(mode) = TicOperatingMode::from_code(code)
        {
            return Some(CustomEvent::TicMode(mode));
        }
        return None;
    }
    if let Some(val) = trimmed.strip_prefix("TICInfo:") {
        return TicInfoData::parse(val).map(CustomEvent::TicInfo);
    }
    if let Some(val) = trimmed.strip_prefix("SessionCount:") {
        if let Ok(cnt) = val.trim().parse::<u32>() {
            return Some(CustomEvent::SessionCount(cnt));
        }
        return None;
    }
    if let Some(val) = trimmed.strip_prefix("TotalEnergy:") {
        if let Ok(wh) = val.trim().parse::<u32>() {
            return Some(CustomEvent::TotalEnergyWh(wh));
        }
        return None;
    }
    if let Some(val) = trimmed.strip_prefix("CC:") {
        let v = val.trim();
        if v.contains('.') || v.contains(',') {
            let normalized = v.replace(',', ".");
            if let Ok(amps) = normalized.parse::<f32>()
                && amps.is_finite()
            {
                return Some(CustomEvent::FloatLimitAmps(amps));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_custom_firmware_versions_and_capabilities() {
        let s90 =
            CustomFirmwareSpec::from_version("V00.11.90").expect("V00.11.90 should be custom");
        assert_eq!(s90.version, "V00.11.90");
        assert_eq!(s90.parsed_version, CustomVersion::new(11, 90));
        assert!(s90.has_16bit_pwm_6a);
        assert!(s90.has_tic_control);
        assert!(s90.has_float_current);
        assert!(!s90.has_isolated_sram_heap);
        assert!(!s90.has_eeprom_counters);
        assert!(!s90.has_tic_loss_expiry);
        assert!(s90.supports_command(&CustomCommand::GetAbout));
        assert!(s90.supports_command(&CustomCommand::GetTicInfo));
        assert!(!s90.supports_command(&CustomCommand::GetSessionCount));
        assert!(!s90.supports_command(&CustomCommand::GetTotalEnergy));

        let s91 =
            CustomFirmwareSpec::from_version("V00.11.91").expect("V00.11.91 should be custom");
        assert!(s91.has_isolated_sram_heap);
        assert!(!s91.has_eeprom_counters);
        assert!(!s91.has_tic_loss_expiry);
        assert!(!s91.supports_command(&CustomCommand::GetSessionCount));
        assert!(!s91.supports_command(&CustomCommand::GetTotalEnergy));

        let s92 =
            CustomFirmwareSpec::from_version("V00.11.92").expect("V00.11.92 should be custom");
        assert_eq!(s92.parsed_version, CustomVersion::new(11, 92));
        assert!(s92.has_isolated_sram_heap);
        assert!(s92.has_eeprom_counters);
        assert!(s92.has_tic_loss_expiry);
        assert!(s92.supports_command(&CustomCommand::GetSessionCount));
        assert!(s92.supports_command(&CustomCommand::GetTotalEnergy));

        let future =
            CustomFirmwareSpec::from_version("V00.12.00").expect("V00.12.00 should be custom");
        assert!(future.has_eeprom_counters);
        assert!(future.has_tic_loss_expiry);

        assert!(CustomFirmwareSpec::from_version("V01.19.02").is_none());
        assert!(CustomFirmwareSpec::from_version("V01.17.77").is_none());
        assert!(CustomFirmwareSpec::from_version("V00.invalid").is_none());
        assert!(CustomFirmwareSpec::from_version("V00.11").is_none());
        assert!(CustomFirmwareSpec::from_version("V00.11.92.1").is_none());
        assert!(CustomFirmwareSpec::from_version("V00..92").is_none());
        assert!(CustomFirmwareSpec::from_version("").is_none());
    }

    #[test]
    fn tic_operating_mode_roundtrip() {
        for code in 0..=4u8 {
            let mode = TicOperatingMode::from_code(code).unwrap();
            assert_eq!(mode.code(), code);
            assert_eq!(TicOperatingMode::from_str_loose(mode.as_str()), Some(mode));
            assert_eq!(
                TicOperatingMode::from_str_loose(&code.to_string()),
                Some(mode)
            );
        }
        assert!(TicOperatingMode::from_code(5).is_none());
        assert!(TicOperatingMode::from_str_loose("invalid").is_none());
    }

    #[test]
    fn encodes_custom_commands() {
        assert_eq!(CustomCommand::GetAbout.as_frame(), "About?");
        assert_eq!(CustomCommand::GetTicMode.as_frame(), "TICMode?");
        assert_eq!(
            CustomCommand::SetTicMode(TicOperatingMode::TelemetryOnly).as_frame(),
            "TICMode:4"
        );
        assert_eq!(CustomCommand::GetTicInfo.as_frame(), "TICInfo?");
        assert_eq!(CustomCommand::GetSessionCount.as_frame(), "SessionCount?");
        assert_eq!(CustomCommand::GetTotalEnergy.as_frame(), "TotalEnergy?");
        assert!(CustomCommand::GetSessionCount.matches_response("SessionCount:810"));
        assert!(CustomCommand::GetTotalEnergy.matches_response("TotalEnergy:11746031"));
        assert!(!CustomCommand::GetSessionCount.matches_response("Default:SessionCount?"));
        assert_eq!(
            CustomCommand::set_float_current_limit(8.7)
                .unwrap()
                .as_frame(),
            "CC:08.7"
        );
        assert_eq!(
            CustomCommand::set_float_current_limit(25.6)
                .unwrap()
                .as_frame(),
            "CC:25.6"
        );
        assert_eq!(
            CustomCommand::set_float_current_limit(6.0)
                .unwrap()
                .as_frame(),
            "CC:06"
        );
        assert!(CustomCommand::set_float_current_limit(5.9).is_err());
        assert!(CustomCommand::set_float_current_limit(32.1).is_err());
    }

    #[test]
    fn parses_custom_events_and_tic_info_variants() {
        assert_eq!(
            parse_custom_line("About:Custom FW patch V00.11.90 | BolzaW"),
            Some(CustomEvent::About(
                "Custom FW patch V00.11.90 | BolzaW".to_string()
            ))
        );
        assert_eq!(
            parse_custom_line("TICMode:4"),
            Some(CustomEvent::TicMode(TicOperatingMode::TelemetryOnly))
        );
        assert_eq!(
            parse_custom_line("TICMode:NOK"),
            Some(CustomEvent::TicModeError)
        );
        assert_eq!(
            parse_custom_line("CC:08.7"),
            Some(CustomEvent::FloatLimitAmps(8.7))
        );
        assert_eq!(parse_custom_line("CC:16"), None);
        assert_eq!(
            parse_custom_line("SessionCount:810"),
            Some(CustomEvent::SessionCount(810))
        );
        assert_eq!(
            parse_custom_line("TotalEnergy:11746031"),
            Some(CustomEvent::TotalEnergyWh(11746031))
        );
        assert_eq!(parse_custom_line("SessionCount:invalid"), None);
        assert_eq!(parse_custom_line("TotalEnergy:invalid"), None);

        // AUCUN
        let aucun = match parse_custom_line("TICInfo:AUCUN") {
            Some(CustomEvent::TicInfo(d)) => d,
            other => panic!("unexpected: {:?}", other),
        };
        assert_eq!(aucun.mode, TicFrameMode::None);
        assert!(aucun.fields.is_empty());

        // STANDARD mono
        let std_mono = match parse_custom_line(
            "TICInfo:STANDARD;URMS1:227;IRMS1:2;PREF:6;SINSTS:520;EAST:52776847;EASF01:43446777;EASF02:6989763;NTARF:2;STGE:003AC401;LTARF:HEURE PLEINE",
        ) {
            Some(CustomEvent::TicInfo(d)) => d,
            other => panic!("unexpected: {:?}", other),
        };
        assert_eq!(std_mono.mode, TicFrameMode::Standard);
        assert_eq!(std_mono.fields.get("URMS1"), Some(&TicValue::Int(227)));
        assert_eq!(
            std_mono.fields.get("STGE"),
            Some(&TicValue::Text("003AC401".to_string()))
        );
        assert_eq!(
            std_mono.fields.get("LTARF"),
            Some(&TicValue::Text("HEURE PLEINE".to_string()))
        );

        // HISTORIQUE tri
        let hist_tri = match parse_custom_line(
            "TICInfo:HISTORIQUE;IINST:2;IINST2:3;IINST3:1;ISOUSC:30;PAPP:1380;BASE:1234567;PTEC:HP..",
        ) {
            Some(CustomEvent::TicInfo(d)) => d,
            other => panic!("unexpected: {:?}", other),
        };
        assert_eq!(hist_tri.mode, TicFrameMode::Historic);
        assert_eq!(hist_tri.fields.get("IINST2"), Some(&TicValue::Int(3)));
        assert_eq!(
            hist_tri.fields.get("PTEC"),
            Some(&TicValue::Text("HP..".to_string()))
        );
    }
}
