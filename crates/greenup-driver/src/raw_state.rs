//! Low-level JSON data models for `greenup-driver`:
//! - [`AtmegaRawState`]: Raw registers and telemetry reported by the ATmega2560 over UART.
//! - [`UsbLinkState`]: Physical USB/UART serial link health and counters managed by the driver.
//! - [`DriverSnapshot`]: Combined snapshot broadcast via `tokio::sync::watch` on every state change.

use greenup_protocol::ProtocolEvent;
use greenup_protocol::custom::{CustomEvent, TicInfoData, TicOperatingMode};
use serde::{Deserialize, Serialize};

/// Physical and logical state of the USB serial connection to the ATmega board.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum SerialStatus {
    /// No USB serial adapter detected or USB cable unplugged.
    #[default]
    UsbDisconnected,
    /// USB serial port opened, waiting for the first valid frame from the ATmega.
    UsbConnecting,
    /// Active bidirectional UART communication with the ATmega.
    UsbConnected,
    /// USB serial port opened, but the ATmega is not responding (board unpowered or frozen).
    UsbNoResponse,
}

/// JSON-serializable state of the USB serial link managed by `greenup-driver`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct UsbLinkState {
    pub status: SerialStatus,
    pub port: String,
    pub baud_rate: u32,
    pub sniffer_mode: bool,
    pub message: String,
    pub last_rx_secs_ago: Option<u64>,
    pub init_completed: bool,
    pub rx_frames_count: u64,
    pub tx_commands_count: u64,
}

impl Default for UsbLinkState {
    fn default() -> Self {
        Self {
            status: SerialStatus::UsbDisconnected,
            port: String::from("/dev/ttyUSB0"),
            baud_rate: 115_200,
            sniffer_mode: false,
            message: String::from("USB cable not detected (/dev/ttyUSB0 not found)"),
            last_rx_secs_ago: None,
            init_completed: false,
            rx_frames_count: 0,
            tx_commands_count: 0,
        }
    }
}

/// Isolated raw state container for custom-firmware registers (`V00.X.X`).
/// Remains `None` on stock Legrand firmwares and is omitted from JSON serialization.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct CustomRawState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tic_mode: Option<TicOperatingMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tic_info: Option<TicInfoData>,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub tic_info_updates_count: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cc_f: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_count: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_energy_wh: Option<u32>,
}

fn is_zero_u64(v: &u64) -> bool {
    *v == 0
}

/// Pure, raw register mirror of the ATmega2560 power board.
///
/// Every field directly reflects the raw value reported by the ATmega over the serial
/// interface without high-level business assumptions. Fields remain `None` until the
/// ATmega explicitly transmits the corresponding frame (except `em`, initialized to `"XXX"`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct AtmegaRawState {
    // --- 1. System Identification & Boot Handshake ---
    pub kit_com: Option<bool>,
    pub initialized: Option<bool>,
    pub software_version: Option<String>,
    pub hardware_version: Option<String>,
    pub serial_number: Option<String>,
    pub reference: Option<String>,
    pub week_year_production: Option<String>,
    pub side_raw: Option<String>,
    pub side: Option<u8>,
    pub dip1: Option<String>,
    pub dip2: Option<String>,
    pub dip3: Option<String>,
    pub dip4: Option<String>,

    // --- 2. Charge Telemetry, State Machine & Hardware Sensors ---
    pub state: Option<String>,
    pub error: Option<String>,
    pub cp: Option<u32>,
    pub pp: Option<u32>,
    pub cc_ca: Option<u32>,
    pub cci: Option<f32>,
    pub cci_l2: Option<f32>,
    pub cci_l3: Option<f32>,
    pub cci_updates_count: u64,
    pub immediate_termination_count: u64,
    pub last_immediate_termination_state: Option<String>,
    pub fcs: Option<bool>,
    pub dom: Option<bool>,
    pub sb: Option<bool>,
    pub cph: Option<String>,

    // --- 3. Current & Power Modulation ---
    pub cc: Option<u32>,
    pub ccs: Option<u32>,
    pub cc_el: Option<u32>,
    pub cc_co: Option<u32>,
    pub cc_tic: Option<u32>,
    pub cc_sl1: Option<u32>,
    pub cc_sl2: Option<u32>,
    pub cc_sl3: Option<u32>,
    pub cc_sl4: Option<u32>,
    pub cc_bles: Option<u32>,
    pub cc_blesh: Option<u32>,

    // --- 4. Sockets & Actuator Hardware Control ---
    pub t2c: Option<bool>,
    pub dom_2pc: Option<bool>,
    pub t2f: Option<bool>,
    pub dom_2pf: Option<bool>,

    // --- 5. Planning, Scheduling & Modes ---
    pub pa: Option<bool>,
    pub pafc: Option<bool>,
    pub d: Option<bool>,
    pub dec: Option<u32>,
    pub fm: Option<String>,
    pub fm2: Option<bool>,
    pub em: Option<String>,
    pub cau: Option<bool>,

    // --- 6. OCPP & RFID Status ---
    pub ocpp_status: Option<String>,
    pub rfide: Option<bool>,

    // --- 7. Bluetooth Controller (BLE) ---
    pub bt: Option<bool>,
    pub mac_adr: Option<String>,

    // --- 8. Diagnostic, TIC & Spontaneous Frames (WT, CPh, SBF) ---
    pub tic_tm: Option<bool>,
    pub tic_test_b: Option<String>,
    pub wt: Option<String>,
    pub wt_updates_count: u64,

    // --- 9. Modbus Settings ---
    pub modbus_ema: Option<String>,
    pub modbus_dlma: Option<String>,

    // --- 10. Custom Firmware Extensions (isolated, omitted when None) ---
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom: Option<CustomRawState>,
}

impl Default for AtmegaRawState {
    fn default() -> Self {
        Self {
            kit_com: None,
            initialized: None,
            software_version: None,
            hardware_version: None,
            serial_number: None,
            reference: None,
            week_year_production: None,
            side_raw: None,
            side: None,
            dip1: None,
            dip2: None,
            dip3: None,
            dip4: None,
            state: None,
            error: None,
            cp: None,
            pp: None,
            cc_ca: None,
            cci: None,
            cci_l2: None,
            cci_l3: None,
            cci_updates_count: 0,
            immediate_termination_count: 0,
            last_immediate_termination_state: None,
            fcs: None,
            dom: None,
            sb: None,
            cph: None,
            cc: None,
            ccs: None,
            cc_el: None,
            cc_co: None,
            cc_tic: None,
            cc_sl1: None,
            cc_sl2: None,
            cc_sl3: None,
            cc_sl4: None,
            cc_bles: None,
            cc_blesh: None,
            t2c: None,
            dom_2pc: None,
            t2f: None,
            dom_2pf: None,
            pa: None,
            pafc: None,
            d: None,
            dec: None,
            fm: None,
            fm2: None,
            em: Some("XXX".to_string()),
            cau: None,
            ocpp_status: None,
            rfide: None,
            bt: None,
            mac_adr: None,
            tic_tm: None,
            tic_test_b: None,
            wt: None,
            wt_updates_count: 0,
            modbus_ema: None,
            modbus_dlma: None,
            custom: None,
        }
    }
}

/// Merges a 3-character `EM:<mask>` frame (`0`, `1`, or `X` don't-care) into an
/// existing 3-character mask, preserving known digits on positions marked `X`.
pub fn merge_em_mask(existing: Option<&str>, incoming: &str) -> String {
    let mut chars = ['X'; 3];
    if let Some(prev) = existing {
        for (i, ch) in prev.chars().take(3).enumerate() {
            chars[i] = ch;
        }
    }
    for (i, ch) in incoming.chars().take(3).enumerate() {
        if ch != 'X' && ch != 'x' {
            chars[i] = ch;
        }
    }
    chars.into_iter().collect()
}

/// Resets the 3rd digit (derogation bit) of an `EM:<mask>` string to `'X'`
/// while preserving the Contact 2 (digit 1) and Contact 1 (digit 2) bits.
pub fn clear_em_derogation_bit(existing: Option<&str>) -> String {
    let mut chars = ['X'; 3];
    if let Some(prev) = existing {
        for (i, ch) in prev.chars().take(3).enumerate() {
            chars[i] = ch;
        }
    }
    chars[2] = 'X';
    chars.into_iter().collect()
}

impl AtmegaRawState {
    /// Decodes a raw `Side:` string from the ATmega (`"1"`, `"49"`, `"2"`, `"48"`, `"50"`, `"0"`)
    /// into a normalized side number (`1` or `2`).
    pub fn decode_side_number(raw: &str) -> Option<u8> {
        match raw.trim() {
            "49" | "1" => Some(1),
            "48" | "50" | "2" | "0" => Some(2),
            other => other.parse::<u8>().ok(),
        }
    }

    /// Applies a parsed [`ProtocolEvent`] to this raw register state.
    /// Returns `true` if any register or counter was updated.
    pub fn apply_event(&mut self, event: &ProtocolEvent) -> bool {
        match event {
            ProtocolEvent::Ping
            | ProtocolEvent::Pong
            | ProtocolEvent::Start
            | ProtocolEvent::Unknown(_) => false,

            // 1. Identity & Boot Handshake
            ProtocolEvent::KitCom(v) => {
                self.kit_com = Some(*v);
                true
            }
            ProtocolEvent::Initialized(v) => {
                self.initialized = Some(*v);
                true
            }
            ProtocolEvent::SoftwareVersion(v) => {
                self.software_version = Some(v.clone());
                true
            }
            ProtocolEvent::HardwareVersion(v) => {
                self.hardware_version = Some(v.clone());
                true
            }
            ProtocolEvent::SerialNumber(v) => {
                self.serial_number = Some(v.clone());
                true
            }
            ProtocolEvent::Reference(v) => {
                self.reference = Some(v.clone());
                true
            }
            ProtocolEvent::WeekYearProduction(v) => {
                self.week_year_production = Some(v.clone());
                true
            }
            ProtocolEvent::Side(v) => {
                self.side_raw = Some(v.clone());
                self.side = Self::decode_side_number(v);
                true
            }
            ProtocolEvent::DipSwitch { index, value } => {
                match index {
                    1 => self.dip1 = Some(value.clone()),
                    2 => self.dip2 = Some(value.clone()),
                    3 => self.dip3 = Some(value.clone()),
                    4 => self.dip4 = Some(value.clone()),
                    _ => return false,
                }
                true
            }

            // 2. Charge Telemetry, State Machine & Hardware Sensors
            ProtocolEvent::StateChange(s) => {
                let is_charging = matches!(s.as_str(), "D" | "E" | "G" | "H");
                if !is_charging {
                    self.cci = Some(0.0);
                    self.cci_l2 = None;
                    self.cci_l3 = None;
                }
                if s == "A"
                    || matches!(
                        s.as_str(),
                        "L" | "R" | "ST" | "S" | "T" | "U" | "V" | "W" | "X" | "Y" | "Z"
                    )
                {
                    self.fcs = Some(false);
                }
                if matches!(
                    s.as_str(),
                    "L" | "R" | "S" | "T" | "U" | "V" | "X" | "Y" | "Z"
                ) {
                    self.immediate_termination_count =
                        self.immediate_termination_count.wrapping_add(1);
                    self.last_immediate_termination_state = Some(s.clone());
                }
                self.state = Some(s.clone());
                true
            }
            ProtocolEvent::ErrorChange(e) => {
                self.error = Some(e.clone());
                true
            }
            ProtocolEvent::CpVoltage(v) => {
                self.cp = Some(*v);
                true
            }
            ProtocolEvent::PpCurrent(v) => {
                self.pp = Some(*v);
                true
            }
            ProtocolEvent::CableCurrentCapacity(v) => {
                self.cc_ca = Some(*v);
                true
            }
            ProtocolEvent::InstantaneousCurrent { l1, l2, l3 } => {
                self.cci = Some(*l1);
                self.cci_l2 = *l2;
                self.cci_l3 = *l3;
                self.cci_updates_count = self.cci_updates_count.wrapping_add(1);
                true
            }
            ProtocolEvent::FullChargeState(b) => {
                self.fcs = Some(*b);
                true
            }
            ProtocolEvent::DomesticPlugPresent(b) => {
                self.dom = Some(*b);
                true
            }
            ProtocolEvent::SbState(b) | ProtocolEvent::SbfState(b) => {
                self.sb = Some(*b);
                true
            }
            ProtocolEvent::ChargePhases(p) => {
                self.cph = Some(p.clone());
                true
            }

            // 3. Current & Power Modulation
            ProtocolEvent::LimitAmps(v) => {
                self.cc = Some(*v);
                if let Some(ref mut custom) = self.custom {
                    custom.cc_f = Some(*v as f32);
                }
                true
            }
            ProtocolEvent::SupervisorLimitAmps(v) => {
                self.ccs = Some(*v);
                true
            }
            ProtocolEvent::EliotLimitAmps(v) => {
                self.cc_el = Some(*v);
                true
            }
            ProtocolEvent::ConsolidatedLimitAmps(v) => {
                self.cc_co = Some(*v);
                true
            }
            ProtocolEvent::TicLimitAmps(v) => {
                self.cc_tic = Some(*v);
                true
            }
            ProtocolEvent::SubLineLimitAmps { line, amps } => {
                match line {
                    1 => self.cc_sl1 = Some(*amps),
                    2 => self.cc_sl2 = Some(*amps),
                    3 => self.cc_sl3 = Some(*amps),
                    4 => self.cc_sl4 = Some(*amps),
                    _ => return false,
                }
                true
            }
            ProtocolEvent::BleStandardLimitAmps(v) => {
                self.cc_bles = Some(*v);
                true
            }
            ProtocolEvent::BleShuntLimitAmps(v) => {
                self.cc_blesh = Some(*v);
                true
            }

            // 4. Sockets & Actuator Hardware Control
            ProtocolEvent::T2CEnabled(b) => {
                self.t2c = Some(*b);
                true
            }
            ProtocolEvent::DomesticEnabled(b) => {
                self.dom_2pc = Some(*b);
                true
            }
            ProtocolEvent::ForceType2State(b) => {
                self.t2f = Some(*b);
                true
            }
            ProtocolEvent::ForceDomesticState(b) => {
                self.dom_2pf = Some(*b);
                true
            }

            // 5. Planning, Scheduling & Modes
            ProtocolEvent::PlanningAuthorization(b) => {
                self.pa = Some(*b);
                true
            }
            ProtocolEvent::PlanningAutoForceCharge(b) => {
                self.pafc = Some(*b);
                true
            }
            ProtocolEvent::Derogation(b) => {
                self.d = Some(*b);
                true
            }
            ProtocolEvent::DeferredStartDelay(m) => {
                self.dec = Some(*m);
                true
            }
            ProtocolEvent::FmMode(m) => {
                self.fm = Some(m.clone());
                true
            }
            ProtocolEvent::ExternalSignal(mask) | ProtocolEvent::ExternalSignalForced(mask) => {
                self.fm2 = Some(*mask != 0);
                true
            }
            ProtocolEvent::EnergyManagementMask(mask) => {
                self.em = Some(merge_em_mask(self.em.as_deref(), mask));
                true
            }
            ProtocolEvent::ChargeAuthorization(b) => {
                self.cau = Some(*b);
                true
            }

            // 6. OCPP Status
            ProtocolEvent::OcppStatus(v) => {
                self.ocpp_status = Some(v.clone());
                true
            }

            // 7. Bluetooth Controller (BLE)
            ProtocolEvent::BluetoothState(b) => {
                self.bt = Some(*b);
                true
            }
            ProtocolEvent::MacAddress(m) => {
                self.mac_adr = Some(m.clone());
                true
            }

            // 8. Diagnostic, TIC & Spontaneous Frames (WT, CPh, SBF)
            ProtocolEvent::TicTestMode(b) => {
                self.tic_tm = Some(*b);
                true
            }
            ProtocolEvent::TicTestBaud(b) => {
                self.tic_test_b = Some(b.clone());
                true
            }
            ProtocolEvent::SessionTicket(t) => {
                self.wt = Some(t.clone());
                self.wt_updates_count = self.wt_updates_count.wrapping_add(1);
                true
            }

            // 9. Modbus Settings
            ProtocolEvent::ModbusEnergyMeterEnabled(v) => {
                if !v.starts_with("ok") {
                    self.modbus_ema = Some(v.clone());
                }
                true
            }
            ProtocolEvent::ModbusDlmEnabled(v) => {
                if !v.starts_with("ok") {
                    self.modbus_dlma = Some(v.clone());
                }
                true
            }

            // 10. Custom Firmware Extensions
            ProtocolEvent::Custom(ce) => match ce {
                CustomEvent::About(about) => {
                    let c = self.custom.get_or_insert_with(CustomRawState::default);
                    c.about = Some(about.clone());
                    true
                }
                CustomEvent::TicMode(mode) => {
                    let c = self.custom.get_or_insert_with(CustomRawState::default);
                    c.tic_mode = Some(*mode);
                    true
                }
                CustomEvent::TicInfo(info) => {
                    let c = self.custom.get_or_insert_with(CustomRawState::default);
                    c.tic_info = Some(info.clone());
                    c.tic_info_updates_count = c.tic_info_updates_count.wrapping_add(1);
                    true
                }
                CustomEvent::FloatLimitAmps(amps) => {
                    self.cc = Some(amps.round() as u32);
                    let c = self.custom.get_or_insert_with(CustomRawState::default);
                    c.cc_f = Some(*amps);
                    true
                }
                CustomEvent::SessionCount(cnt) => {
                    let c = self.custom.get_or_insert_with(CustomRawState::default);
                    c.session_count = Some(*cnt);
                    true
                }
                CustomEvent::TotalEnergyWh(wh) => {
                    let c = self.custom.get_or_insert_with(CustomRawState::default);
                    c.total_energy_wh = Some(*wh);
                    true
                }
                CustomEvent::TicModeError => false,
            },

            ProtocolEvent::RfidEnabled(v) => {
                self.rfide = Some(*v);
                true
            }

            // Ignored acknowledgments and unsupported peripherals (Unlock, Sleep, EM, other Modbus, RFID auth/id, OCPP config)
            _ => false,
        }
    }
}

/// Complete low-level snapshot of a single USB serial port and its connected ATmega.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct DriverSnapshot {
    /// Monotonically increasing sequence number incremented on every raw state or USB link update.
    pub seq: u64,
    /// Raw ATmega2560 registers and telemetry.
    pub atmega: AtmegaRawState,
    /// Physical USB serial link state.
    pub usb: UsbLinkState,
}

impl DriverSnapshot {
    /// Serializes this low-level driver snapshot to a `serde_json::Value`.
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::to_value(self).unwrap_or(serde_json::Value::Null)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use greenup_protocol::parse_line;

    #[test]
    fn test_atmega_raw_state_applies_protocol_events_and_serializes_to_json() {
        let mut raw = AtmegaRawState::default();
        assert!(raw.apply_event(&parse_line("KitCom:1")));
        assert!(raw.apply_event(&parse_line("Initialized:1")));
        assert!(raw.apply_event(&parse_line("Reference:058001")));
        assert!(raw.apply_event(&parse_line("Side:49")));
        assert!(raw.apply_event(&parse_line("DIP1:1")));
        assert!(raw.apply_event(&parse_line("State:D")));
        assert!(raw.apply_event(&parse_line("CC:20")));
        assert!(raw.apply_event(&parse_line("CCEl:16")));
        assert!(raw.apply_event(&parse_line("CCI:15.8;15.9;16.0")));
        assert!(raw.apply_event(&parse_line("T2C:1")));
        assert!(raw.apply_event(&parse_line("FM2:0")));
        assert!(raw.apply_event(&parse_line("D:1")));
        assert!(raw.apply_event(&parse_line("CCBLES:16")));
        assert!(raw.apply_event(&parse_line("CCBLESh:32")));
        assert!(raw.apply_event(&parse_line("ModbusEMA:2")));
        assert!(raw.apply_event(&parse_line("ModbusDLMA:3")));
        assert!(raw.apply_event(&parse_line("ModbusEMA:ok*")));
        assert!(raw.apply_event(&parse_line("SBF:1")));
        assert!(raw.apply_event(&parse_line("FM2F:1")));

        assert_eq!(raw.kit_com, Some(true));
        assert_eq!(raw.initialized, Some(true));
        assert_eq!(raw.reference.as_deref(), Some("058001"));
        assert_eq!(raw.side, Some(1));
        assert_eq!(raw.dip1.as_deref(), Some("1"));
        assert_eq!(raw.state.as_deref(), Some("D"));
        assert_eq!(raw.cc, Some(20));
        assert_eq!(raw.cc_el, Some(16));
        assert_eq!(raw.cc_bles, Some(16));
        assert_eq!(raw.cc_blesh, Some(32));
        assert_eq!(raw.modbus_ema.as_deref(), Some("2"));
        assert_eq!(raw.modbus_dlma.as_deref(), Some("3"));
        assert_eq!(raw.cci, Some(15.8));
        assert_eq!(raw.cci_l2, Some(15.9));
        assert_eq!(raw.cci_l3, Some(16.0));
        assert_eq!(raw.cci_updates_count, 1);
        assert_eq!(raw.t2c, Some(true));
        assert_eq!(raw.sb, Some(true));
        assert_eq!(raw.fm2, Some(true));
        assert_eq!(raw.d, Some(true));

        let snap = DriverSnapshot {
            seq: 1,
            atmega: raw,
            usb: UsbLinkState::default(),
        };
        let json_val = snap.to_json();
        assert_eq!(json_val["atmega"]["reference"], "058001");
        assert_eq!(json_val["atmega"]["state"], "D");
        assert_eq!(json_val["atmega"]["cc_el"], 16);
        assert_eq!(json_val["atmega"]["cc_bles"], 16);
        assert_eq!(json_val["atmega"]["cc_blesh"], 32);
        assert_eq!(json_val["atmega"]["modbus_ema"], "2");
        assert_eq!(json_val["atmega"]["modbus_dlma"], "3");
        assert_eq!(json_val["usb"]["status"], "usb_disconnected");
    }

    #[test]
    fn test_em_mask_initialization_and_merging() {
        let mut raw = AtmegaRawState::default();
        assert_eq!(raw.em.as_deref(), Some("XXX"));

        raw.apply_event(&parse_line("EM:1XX"));
        assert_eq!(raw.em.as_deref(), Some("1XX"));

        raw.apply_event(&parse_line("EM:X0X"));
        assert_eq!(raw.em.as_deref(), Some("10X"));

        raw.apply_event(&parse_line("EM:XX1"));
        assert_eq!(raw.em.as_deref(), Some("101"));

        raw.apply_event(&parse_line("EM:0XX"));
        assert_eq!(raw.em.as_deref(), Some("001"));

        raw.apply_event(&parse_line("EM:XX0"));
        assert_eq!(raw.em.as_deref(), Some("000"));

        assert_eq!(clear_em_derogation_bit(Some("011")), "01X");
        assert_eq!(clear_em_derogation_bit(None), "XXX");
    }

    #[test]
    fn test_stock_raw_state_omits_custom_key_in_json() {
        let mut raw = AtmegaRawState::default();
        raw.apply_event(&parse_line("SoftwareVersion:V01.19.02"));
        raw.apply_event(&parse_line("CC:16"));
        let json_val = serde_json::to_value(&raw).unwrap();
        assert!(json_val.get("custom").is_none());
    }

    #[test]
    fn test_custom_events_populate_isolated_custom_raw_state() {
        let mut raw = AtmegaRawState::default();
        assert!(raw.apply_event(&parse_line("About:Custom FW patch V00.11.90")));
        assert!(raw.apply_event(&parse_line("TICMode:4")));
        assert!(raw.apply_event(&parse_line("TICInfo:STANDARD;URMS1:230;SINSTS:500")));
        assert!(raw.apply_event(&parse_line("CC:08.7")));
        assert!(raw.apply_event(&parse_line("SessionCount:810")));
        assert!(raw.apply_event(&parse_line("TotalEnergy:11746031")));

        assert_eq!(raw.cc, Some(9));
        let custom = raw
            .custom
            .as_ref()
            .expect("custom state should be populated");
        assert_eq!(custom.about.as_deref(), Some("Custom FW patch V00.11.90"));
        assert_eq!(custom.tic_mode, Some(TicOperatingMode::TelemetryOnly));
        assert_eq!(custom.cc_f, Some(8.7));
        assert_eq!(custom.session_count, Some(810));
        assert_eq!(custom.total_energy_wh, Some(11746031));
        assert!(custom.tic_info.is_some());

        let json_val = serde_json::to_value(&raw).unwrap();
        assert!(json_val.get("custom").is_some());
    }
}
