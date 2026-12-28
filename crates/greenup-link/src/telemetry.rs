pub use greenup_driver::SerialStatus;
use greenup_protocol::custom::{CustomFirmwareSpec, TicInfoData, TicOperatingMode};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct SerialConnection {
    pub status: SerialStatus,
    pub port: String,
    #[serde(default)]
    pub sniffer_mode: bool,
    pub message: String,
    pub last_rx_secs_ago: Option<u64>,
}

impl Default for SerialConnection {
    fn default() -> Self {
        Self {
            status: SerialStatus::UsbDisconnected,
            port: String::from("/dev/ttyUSB0"),
            sniffer_mode: false,
            message: String::from("USB cable not detected (/dev/ttyUSB0 not found)"),
            last_rx_secs_ago: None,
        }
    }
}

fn default_side() -> u8 {
    1
}

fn default_voltage_source() -> String {
    String::from("default")
}

fn default_voltages() -> [f32; 3] {
    [230.0, 230.0, 230.0]
}

fn default_voltage_sources() -> [String; 3] {
    [
        default_voltage_source(),
        default_voltage_source(),
        default_voltage_source(),
    ]
}

pub const MIN_VALID_VOLTAGE_V: f32 = 100.0;
pub const MAX_VALID_VOLTAGE_V: f32 = 300.0;
pub const VOLTAGE_DIVERGENCE_WARN_THRESHOLD_V: f32 = 15.0;
pub const VOLTAGE_DIVERGENCE_WARN_COOLDOWN_SECS: u64 = 300;

#[derive(Clone, Debug, PartialEq)]
pub struct TimedVoltage {
    pub voltage: f32,
    pub received_at: std::time::Instant,
    pub ttl_secs: u64,
}

impl TimedVoltage {
    fn remaining_ttl_secs(&self) -> Option<u64> {
        let elapsed = self.received_at.elapsed();
        let ttl = std::time::Duration::from_secs(self.ttl_secs);
        if elapsed <= ttl {
            Some((ttl - elapsed).as_secs())
        } else {
            None
        }
    }
}

pub type ExternalVoltage = TimedVoltage;

fn default_true() -> bool {
    true
}

fn default_tic_phase_order() -> [u8; 3] {
    [1, 2, 3]
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Telemetry {
    #[serde(default = "default_side")]
    pub side: u8,
    pub serial: SerialConnection,
    pub voltage: f32,
    #[serde(default = "default_voltages")]
    pub voltages: [f32; 3],
    #[serde(default = "default_voltage_source")]
    pub voltage_source: String, // "default", "tic", or "external"
    #[serde(default = "default_voltage_sources")]
    pub voltage_sources: [String; 3],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub voltage_ttl_remaining_s: Option<u64>,
    #[serde(skip)]
    pub external_voltages: [Option<TimedVoltage>; 3],
    #[serde(skip)]
    pub tic_voltages: [Option<TimedVoltage>; 3],
    #[serde(skip, default = "default_true")]
    pub auto_voltage_from_tic: bool,
    #[serde(skip, default = "default_tic_phase_order")]
    pub tic_phase_order: [u8; 3],
    #[serde(skip)]
    pub is_three_phase: bool,
    #[serde(skip)]
    pub last_voltage_divergence_warn_at: Option<std::time::Instant>,
    pub current: f32,
    #[serde(default)]
    pub current_l1: f32,
    #[serde(default)]
    pub current_l2: f32,
    #[serde(default)]
    pub current_l3: f32,
    pub power: f32, // Calculated: V * (L1 + L2 + L3)
    pub energy: f32,
    #[serde(default)]
    pub lifetime_energy_wh: f64,
    pub frequency: f32,
    pub error_code: String,
    pub limit_amps: u32,
    #[serde(default)]
    pub desired_limit_amps: Option<u32>,
    pub eliot_limit_amps: Option<u32>,
    pub cp_voltage: Option<u32>,
    #[serde(skip)]
    pub t2c_enabled: Option<bool>,
    #[serde(skip)]
    pub dom_2pc_enabled: Option<bool>,
    #[serde(skip)]
    pub t2f_forced: Option<bool>,
    #[serde(skip)]
    pub dom_2pf_forced: Option<bool>,
    #[serde(skip)]
    pub cau_authorized: Option<bool>,
    #[serde(skip)]
    pub tic_active: bool,
    #[serde(skip)]
    pub fm2_state: Option<bool>,
    #[serde(skip)]
    pub d_state: Option<bool>,
    #[serde(skip)]
    pub em_mask: Option<String>,
    #[serde(default)]
    pub local_override: bool,
    #[serde(skip)]
    pub local_override_started_at: Option<std::time::Instant>,
    pub charge_authorized: bool,
    pub greenup_state: String,
    pub iec_state: Option<String>,
    pub charge_complete: bool,
    pub tic_mode: String, // "": unknown, "0": not present, "1200": historical, "9600": standard
    #[serde(skip)]
    pub desired_limit_amps_f: Option<f32>,
    #[serde(skip)]
    pub custom_cc_f: Option<f32>,
    #[serde(skip)]
    pub custom_tic_mode: Option<TicOperatingMode>,
    #[serde(skip)]
    pub custom_tic_info: Option<TicInfoData>,
    #[serde(skip)]
    pub last_tic_info_seq: u64,
    #[serde(skip)]
    pub last_tic_info_at: Option<std::time::Instant>,
    #[serde(skip)]
    pub custom_session_count: Option<u32>,
    #[serde(skip)]
    pub custom_total_energy_wh: Option<u32>,
    #[serde(skip)]
    pub eeprom_energy_synced_at_startup: bool,
    #[serde(skip)]
    pub last_power_update: Option<std::time::Instant>,
}

impl Default for Telemetry {
    fn default() -> Self {
        Self {
            side: 1,
            serial: SerialConnection::default(),
            voltage: 230.0,
            voltages: default_voltages(),
            voltage_source: default_voltage_source(),
            voltage_sources: default_voltage_sources(),
            voltage_ttl_remaining_s: None,
            external_voltages: [None, None, None],
            tic_voltages: [None, None, None],
            auto_voltage_from_tic: true,
            tic_phase_order: default_tic_phase_order(),
            is_three_phase: false,
            last_voltage_divergence_warn_at: None,
            current: 0.0,
            current_l1: 0.0,
            current_l2: 0.0,
            current_l3: 0.0,
            power: 0.0,
            energy: 0.0,
            lifetime_energy_wh: 0.0,
            frequency: 0.0,
            greenup_state: String::from("DISCONNECTED"),
            error_code: String::new(),
            limit_amps: 16, // 16A by default
            desired_limit_amps: None,
            eliot_limit_amps: None,
            cp_voltage: None,
            t2c_enabled: None,
            dom_2pc_enabled: None,
            t2f_forced: None,
            dom_2pf_forced: None,
            cau_authorized: None,
            tic_active: false,
            fm2_state: None,
            d_state: None,
            em_mask: None,
            local_override: false,
            local_override_started_at: None,
            charge_authorized: false,
            iec_state: None,
            charge_complete: false,
            tic_mode: String::new(),
            desired_limit_amps_f: None,
            custom_cc_f: None,
            custom_tic_mode: None,
            custom_tic_info: None,
            last_tic_info_seq: 0,
            last_tic_info_at: None,
            custom_session_count: None,
            custom_total_energy_wh: None,
            eeprom_energy_synced_at_startup: false,
            last_power_update: None,
        }
    }
}

impl Telemetry {
    /// Re-evaluates effective per-phase and aggregate voltage, source, and remaining TTL.
    /// Per-phase priority (independent for L1, L2, L3):
    ///   1. `"external"` (REST `POST /api/voltage` or MQTT `.../set`), if fresh
    ///   2. `"tic"` (`URMS1..3`), if `auto_voltage_from_tic` is enabled and fresh
    ///   3. `"default"` (`230.0 V`, or `0.0 V` if USB disconnected)
    ///
    /// Also logs a throttled `WARN` if `"external"` and `"tic"` are both fresh on the same
    /// active phase and diverge by more than `VOLTAGE_DIVERGENCE_WARN_THRESHOLD_V` (15 V).
    pub fn evaluate_voltage(&mut self) -> f32 {
        let fallback_v = if self.serial.status == SerialStatus::UsbDisconnected {
            0.0
        } else {
            230.0
        };
        let active_phases = if self.is_three_phase { 3 } else { 1 };
        let mut remaining_ttls: [Option<u64>; 3] = [None, None, None];
        let mut divergence_msg: Option<String> = None;

        for i in 0..3 {
            let ext_fresh = self.external_voltages[i]
                .as_ref()
                .and_then(|tv| tv.remaining_ttl_secs().map(|rem| (tv.voltage, rem)));
            let tic_fresh = if self.auto_voltage_from_tic {
                self.tic_voltages[i]
                    .as_ref()
                    .and_then(|tv| tv.remaining_ttl_secs().map(|rem| (tv.voltage, rem)))
            } else {
                None
            };

            if i < active_phases {
                if let (Some((ext_v, _)), Some((tic_v, _))) = (ext_fresh, tic_fresh) {
                    if (ext_v - tic_v).abs() > VOLTAGE_DIVERGENCE_WARN_THRESHOLD_V
                        && divergence_msg.is_none()
                    {
                        divergence_msg = Some(format!(
                            "Phase L{}: external voltage ({:.1} V) diverges from TIC URMS{} ({:.1} V) by {:.1} V",
                            i + 1,
                            ext_v,
                            self.tic_phase_order[i],
                            tic_v,
                            (ext_v - tic_v).abs()
                        ));
                    }
                }
            }

            if let Some((v, rem)) = ext_fresh {
                self.voltages[i] = v;
                self.voltage_sources[i] = "external".to_string();
                remaining_ttls[i] = Some(rem);
            } else if let Some((v, rem)) = tic_fresh {
                self.voltages[i] = v;
                self.voltage_sources[i] = "tic".to_string();
                remaining_ttls[i] = Some(rem);
            } else {
                self.voltages[i] = fallback_v;
                self.voltage_sources[i] = "default".to_string();
                remaining_ttls[i] = None;
            }
        }

        if let Some(msg) = divergence_msg {
            let should_warn = self.last_voltage_divergence_warn_at.is_none_or(|t| {
                t.elapsed() >= std::time::Duration::from_secs(VOLTAGE_DIVERGENCE_WARN_COOLDOWN_SECS)
            });
            if should_warn {
                self.last_voltage_divergence_warn_at = Some(std::time::Instant::now());
                greenup_driver::logger::warn("TELEM", &msg);
            }
        }

        if self.is_three_phase {
            let (v0, v1, v2) = (self.voltages[0], self.voltages[1], self.voltages[2]);
            self.voltage = if (v0 - v1).abs() < 0.001 && (v1 - v2).abs() < 0.001 {
                v0
            } else {
                ((v0 + v1 + v2) / 3.0 * 10.0).round() / 10.0
            };

            let any_external = self.voltage_sources.iter().any(|s| s == "external");
            let any_tic = self.voltage_sources.iter().any(|s| s == "tic");
            if any_external {
                self.voltage_source = "external".to_string();
                self.voltage_ttl_remaining_s = (0..3)
                    .filter(|&i| self.voltage_sources[i] == "external")
                    .filter_map(|i| remaining_ttls[i])
                    .min();
            } else if any_tic {
                self.voltage_source = "tic".to_string();
                self.voltage_ttl_remaining_s = (0..3)
                    .filter(|&i| self.voltage_sources[i] == "tic")
                    .filter_map(|i| remaining_ttls[i])
                    .min();
            } else {
                self.voltage_source = "default".to_string();
                self.voltage_ttl_remaining_s = None;
            }
        } else {
            self.voltage = self.voltages[0];
            self.voltage_source = self.voltage_sources[0].clone();
            self.voltage_ttl_remaining_s = remaining_ttls[0];
        }

        self.voltage
    }

    /// Recomputes instantaneous active power using per-phase voltages when charging.
    pub fn recalculate_charging_power(&mut self) {
        if matches!(self.greenup_state.as_str(), "D" | "E" | "G" | "H") {
            let phase_sum = self.current_l1 + self.current_l2 + self.current_l3;
            if phase_sum > 0.0 {
                self.power = self.voltages[0] * self.current_l1
                    + self.voltages[1] * self.current_l2
                    + self.voltages[2] * self.current_l3;
            } else {
                self.power = self.voltages[0] * self.current;
            }
        }
    }

    /// Sets or updates the external voltage globally across all 3 phases with a TTL in seconds.
    /// A `ttl_secs` of 0 immediately clears all external voltages and falls back to TIC or default.
    pub fn set_external_voltage(&mut self, voltage: f32, ttl_secs: u64) {
        let now = std::time::Instant::now();
        if ttl_secs == 0 {
            self.external_voltages = [None, None, None];
        } else {
            let tv = TimedVoltage {
                voltage,
                received_at: now,
                ttl_secs,
            };
            self.external_voltages = [Some(tv.clone()), Some(tv.clone()), Some(tv)];
        }
        self.evaluate_voltage();
        self.recalculate_charging_power();
    }

    /// Updates or clears a subset of per-phase external voltages without overwriting unspecified phases.
    /// Passing `ttl_secs == 0` clears each phase marked `Some(_)` (or all phases if all are `None`).
    pub fn set_external_phase_voltages(&mut self, phases: [Option<f32>; 3], ttl_secs: u64) {
        let now = std::time::Instant::now();
        let any_specified = phases.iter().any(Option::is_some);
        if ttl_secs == 0 {
            if any_specified {
                for (i, phase_v) in phases.iter().enumerate() {
                    if phase_v.is_some() {
                        self.external_voltages[i] = None;
                    }
                }
            } else {
                self.external_voltages = [None, None, None];
            }
        } else {
            for (i, phase_v) in phases.iter().enumerate() {
                if let Some(v) = *phase_v {
                    self.external_voltages[i] = Some(TimedVoltage {
                        voltage: v,
                        received_at: now,
                        ttl_secs,
                    });
                }
            }
        }
        self.evaluate_voltage();
        self.recalculate_charging_power();
    }

    /// Updates per-phase voltages sourced from Linky TIC `URMS1..3` with a freshness TTL.
    /// Missing (`None`) phases are cleared so stale values are never retained silently.
    pub fn set_tic_voltages(&mut self, phases: [Option<f32>; 3], ttl_secs: u64) {
        let now = std::time::Instant::now();
        for (i, phase_v) in phases.iter().enumerate() {
            self.tic_voltages[i] = if ttl_secs == 0 {
                None
            } else {
                phase_v.and_then(|v| {
                    if v.is_finite() && (MIN_VALID_VOLTAGE_V..=MAX_VALID_VOLTAGE_V).contains(&v) {
                        Some(TimedVoltage {
                            voltage: v,
                            received_at: now,
                            ttl_secs,
                        })
                    } else {
                        None
                    }
                })
            };
        }
        self.evaluate_voltage();
        self.recalculate_charging_power();
    }

    /// Clears all Linky TIC-sourced voltages and re-evaluates effective voltages.
    pub fn clear_tic_voltages(&mut self) {
        if self.tic_voltages.iter().any(Option::is_some) {
            self.tic_voltages = [None, None, None];
            self.evaluate_voltage();
            self.recalculate_charging_power();
        }
    }

    /// Recomputes `iec_state` from the raw Legrand state (`A`..`Z`), `t2c_enabled`, and `cp_voltage`.
    pub fn update_iec_state(&mut self) {
        if self.greenup_state == "U" || self.greenup_state == "V" {
            self.iec_state = Some("F".to_string());
        } else if matches!(
            self.greenup_state.as_str(),
            "R" | "S" | "T" | "X" | "DISCONNECTED"
        ) {
            self.iec_state = Some("E".to_string());
        } else if let Some(false) = self.t2c_enabled {
            match self.cp_voltage {
                Some(12) => self.iec_state = Some("A".to_string()),
                Some(9) => self.iec_state = Some("B".to_string()),
                Some(6) => self.iec_state = Some("C".to_string()),
                _ => {}
            }
        } else {
            match self.greenup_state.as_str() {
                "A" | "L" | "Y" | "Z" => self.iec_state = Some("A".to_string()),
                "B" | "C" | "F" | "I" | "J" | "K" | "M" | "N" | "O" | "P" | "W" => {
                    self.iec_state = Some("B".to_string())
                }
                "D" | "E" | "G" | "H" => self.iec_state = Some("C".to_string()),
                _ => {}
            }
        }
    }

    /// Recomputes `local_override` and `charge_authorized` from the raw ATmega matrix
    /// (`greenup_state`, `em_mask`, `d_state`, `fm2_state`, `t2c_enabled`, `dom_2pc_enabled`,
    /// `t2f_forced`, `dom_2pf_forced`, `cau_authorized`, `tic_active`).
    pub fn update_charge_status(&mut self) {
        let em_second = self.em_mask.as_deref().and_then(|m| m.chars().nth(1));
        let em_third = self.em_mask.as_deref().and_then(|m| m.chars().nth(2));
        let em_hc_active = em_second == Some('1');
        let em_derogation = em_third == Some('1');
        let em_cleared = em_third == Some('0');

        let is_override_eligible_state = matches!(
            self.greenup_state.as_str(),
            "A" | "B" | "C" | "D" | "E" | "F" | "G" | "H" | "I" | "J" | "K" | "N" | "O" | "P"
        );

        if !is_override_eligible_state || em_cleared {
            self.local_override = false;
            self.local_override_started_at = None;
        } else if em_derogation && !self.local_override {
            self.local_override = true;
            self.local_override_started_at = Some(std::time::Instant::now());
        }

        let is_domestic = matches!(self.greenup_state.as_str(), "F" | "G" | "H" | "O" | "P");
        let forced = if is_domestic {
            self.dom_2pf_forced == Some(true)
        } else {
            self.t2f_forced == Some(true)
        };

        if forced {
            self.charge_authorized = true;
        } else {
            let socket_enabled = if is_domestic {
                self.dom_2pc_enabled.unwrap_or(true)
            } else {
                self.t2c_enabled.unwrap_or(true)
            };
            let is_blocked_by_fm2 = self.fm2_state.unwrap_or(false);
            let is_forced_by_d = self.d_state.unwrap_or(false) || self.local_override;
            let fm2_gate_open = !is_blocked_by_fm2 || is_forced_by_d || em_hc_active;
            let cau_gate_open = self.tic_active || self.cau_authorized != Some(false);

            self.charge_authorized = socket_enabled && fm2_gate_open && cau_gate_open;
        }
    }
}

use crate::hardware_specs::HardwareCapabilities;
use crate::update::UpdateInfo;

#[derive(Default, Serialize, Deserialize, Clone, Debug)]
pub struct BoardInfo {
    pub software_version: String,
    pub hardware_version: String,
    pub serial_number: String,
    pub reference: String,
    pub week_year_production: String,
    pub bluetooth_enabled: Option<bool>,
    pub mac_address: Option<String>,
    pub side: Option<u8>,
    pub link_version: String,
    pub capabilities: Option<HardwareCapabilities>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub board_code: Option<String>,
    #[serde(default)]
    pub is_dual: bool,
    #[serde(default)]
    pub available_sides: Vec<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_firmware_active: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_firmware_about: Option<String>,
    #[serde(skip)]
    pub custom_spec: Option<CustomFirmwareSpec>,
}

/// Standard OCPP 1.6-J ChargePointStatus enum values.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub enum OcppChargePointStatus {
    Available,
    Preparing,
    Charging,
    SuspendedEVSE,
    SuspendedEV,
    Faulted,
    Unavailable,
}

/// Standardized charge point state compliant with IEC 61851-1 and OCPP 1.6-J.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ConnectorStatus {
    pub ocpp: OcppChargePointStatus,
    pub iec: String,
    pub raw_code: String,
    pub active_socket: String,
    pub vehicle_connected: bool,
    pub charging: bool,
    pub session_stopped: bool,
    pub charge_complete: bool,
    #[serde(default)]
    pub local_override: bool,
    pub error_code: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_description: Option<String>,
}

/// Dynamic charge limits and control setpoint in Amperes.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ConnectorControl {
    pub setpoint_amps: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setpoint_amps_f: Option<f32>,
    pub applied_limit_amps: u32,
    pub min_allowed_amps: u32,
    pub max_hardware_amps: u32,
    pub charge_authorized: bool,
    #[serde(default)]
    pub local_override: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pilot_voltage: Option<u32>,
}

/// Normalized electrical metering values (Watts, kWh, Volts, Amperes).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ConnectorMeter {
    pub power_w: f32,
    pub energy_kwh: f32,
    pub energy_total_wh: f32,
    pub lifetime_energy_kwh: f64,
    pub lifetime_energy_wh: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lifetime_sessions: Option<u32>,
    pub current_a: f32,
    pub currents_a: [f32; 3],
    pub voltage_v: f32,
    #[serde(default)]
    pub voltages_v: [f32; 3],
    pub voltage_source: String,
    #[serde(default = "default_voltage_sources")]
    pub voltage_sources: [String; 3],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub voltage_ttl_remaining_s: Option<u64>,
    pub frequency_hz: f32,
}

/// Grid interface telemetry (Linky TIC Tele-information).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ConnectorGrid {
    pub tic_connected: bool,
    pub tic_mode: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tic_baud_rate: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operating_mode: Option<TicOperatingMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub telemetry: Option<TicInfoData>,
}

/// Complete representation of an EVSE charge connector.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ConnectorData {
    pub id: u8,
    pub status: ConnectorStatus,
    pub control: ConnectorControl,
    pub meter: ConnectorMeter,
    pub grid: ConnectorGrid,
}

/// Global metadata and system status of the charging station.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct StationData {
    pub vendor: String,
    pub model: String,
    pub serial_number: String,
    pub hardware_version: String,
    pub firmware_version: String,
    pub link_version: String,
    pub serial_connection: SerialConnection,
    pub is_dual: bool,
    pub available_connectors: Vec<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub production_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bluetooth_enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mac_address: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<HardwareCapabilities>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub board_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_firmware_active: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_firmware_about: Option<String>,
    pub update: UpdateInfo,
}

/// Unified station snapshot aggregating station metadata and all active connectors.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct StationSnapshot {
    pub station: StationData,
    pub connectors: Vec<ConnectorData>,
}

impl Telemetry {
    /// Maps internal telemetry and board info to a standardized, OCPP-ready ConnectorData representation.
    pub fn to_connector_data(&self, info: &BoardInfo) -> ConnectorData {
        let raw_code = self.greenup_state.clone();
        let error_code = self.error_code.clone();
        let has_error = !error_code.is_empty() && error_code != "0000";

        // Determine IEC 61851 state from Legrand state machine (see docs/STATE_MACHINE.md):
        // - A, L: Disconnected -> IEC A
        // - B (T2 waiting station), C (T2 waiting EV), F (Schuko waiting station), I/J/K/M/N/O/P/W: Connected -> IEC B
        // - D, E (T2 charging), G, H (Schuko charging): Charging -> IEC C
        // - R, S, T, X: Fault / Error -> IEC E
        // - U, V: Fatal power loss -> IEC F
        let iec = if let Some(ref explicit_iec) = self.iec_state {
            explicit_iec.clone()
        } else {
            match raw_code.as_str() {
                "A" | "L" | "Y" | "Z" => "A".to_string(),
                "B" | "C" | "F" | "I" | "J" | "K" | "M" | "N" | "O" | "P" | "W" => "B".to_string(),
                "D" | "E" | "G" | "H" => "C".to_string(),
                "R" | "S" | "T" | "X" | "DISCONNECTED" => "E".to_string(),
                "U" | "V" => "F".to_string(),
                other => other.to_string(),
            }
        };

        let active_socket = match raw_code.as_str() {
            "B" | "C" | "D" | "E" | "I" | "J" | "K" | "M" | "N" => "t2s".to_string(),
            "F" | "G" | "H" | "O" | "P" => "domestic".to_string(),
            _ => "none".to_string(),
        };
        let session_stopped = matches!(raw_code.as_str(), "M" | "P");
        let vehicle_connected = !matches!(
            raw_code.as_str(),
            "A" | "L" | "DISCONNECTED" | "Y" | "Z" | ""
        ) && iec != "A"
            && iec != "E"
            && iec != "F";
        let is_charging = matches!(raw_code.as_str(), "D" | "E" | "G" | "H") || iec == "C";

        let ocpp = if self.serial.status != SerialStatus::UsbConnected || self.serial.sniffer_mode {
            if self.serial.sniffer_mode && vehicle_connected {
                if is_charging {
                    OcppChargePointStatus::Charging
                } else {
                    OcppChargePointStatus::Preparing
                }
            } else if self.serial.status != SerialStatus::UsbConnected {
                OcppChargePointStatus::Unavailable
            } else {
                OcppChargePointStatus::Available
            }
        } else if matches!(raw_code.as_str(), "DISCONNECTED" | "Y" | "Z") {
            OcppChargePointStatus::Unavailable
        } else if has_error || iec == "E" || iec == "F" {
            OcppChargePointStatus::Faulted
        } else if matches!(raw_code.as_str(), "J" | "K" | "M" | "N" | "O" | "P") {
            OcppChargePointStatus::SuspendedEVSE
        } else if is_charging {
            OcppChargePointStatus::Charging
        } else if vehicle_connected {
            if self.charge_complete || raw_code == "C" || raw_code == "I" {
                OcppChargePointStatus::SuspendedEV
            } else {
                OcppChargePointStatus::Preparing
            }
        } else {
            OcppChargePointStatus::Available
        };

        let error_description = if has_error {
            crate::hardware_specs::error_code_description(&error_code).map(String::from)
        } else {
            None
        };

        let status = ConnectorStatus {
            ocpp,
            iec,
            raw_code,
            active_socket,
            vehicle_connected,
            charging: is_charging,
            session_stopped,
            charge_complete: self.charge_complete,
            local_override: self.local_override,
            error_code,
            error_description,
        };

        let has_6a_floor = info
            .custom_spec
            .as_ref()
            .is_some_and(|s| s.has_16bit_pwm_6a);
        let min_allowed = if has_6a_floor {
            6
        } else {
            info.capabilities
                .as_ref()
                .map(|c| c.min_current_amps as u32)
                .unwrap_or(7)
        };
        let max_hardware = info
            .capabilities
            .as_ref()
            .map(|c| c.max_current_amps as u32)
            .unwrap_or(32);
        let setpoint = self
            .desired_limit_amps
            .unwrap_or(self.limit_amps)
            .clamp(min_allowed, max_hardware);
        let setpoint_amps_f = if info
            .custom_spec
            .as_ref()
            .map(|s| s.has_float_current)
            .unwrap_or(false)
        {
            self.desired_limit_amps_f
                .or(self.custom_cc_f)
                .map(|v| v.clamp(min_allowed as f32, max_hardware as f32))
        } else {
            None
        };

        let control = ConnectorControl {
            setpoint_amps: setpoint,
            setpoint_amps_f,
            applied_limit_amps: self.limit_amps,
            min_allowed_amps: min_allowed,
            max_hardware_amps: max_hardware,
            charge_authorized: self.charge_authorized,
            local_override: self.local_override,
            pilot_voltage: self.cp_voltage,
        };

        let is_tri =
            info.capabilities.as_ref().is_some_and(|c| c.phases == 3) || self.is_three_phase;
        let voltages_v = if is_tri {
            self.voltages
        } else {
            [self.voltages[0], 0.0, 0.0]
        };
        let voltage_sources = if is_tri {
            self.voltage_sources.clone()
        } else {
            [
                self.voltage_sources[0].clone(),
                "default".to_string(),
                "default".to_string(),
            ]
        };

        let lifetime_sessions = if info
            .custom_spec
            .as_ref()
            .is_some_and(|s| s.has_eeprom_counters)
        {
            self.custom_session_count
        } else {
            None
        };

        let meter = ConnectorMeter {
            power_w: self.power,
            energy_kwh: (self.energy / 1000.0 * 1000.0).round() / 1000.0,
            energy_total_wh: self.energy,
            lifetime_energy_kwh: (self.lifetime_energy_wh / 1000.0 * 1000.0).round() / 1000.0,
            lifetime_energy_wh: (self.lifetime_energy_wh * 10.0).round() / 10.0,
            lifetime_sessions,
            current_a: self.current,
            currents_a: [self.current_l1, self.current_l2, self.current_l3],
            voltage_v: self.voltage,
            voltages_v,
            voltage_source: self.voltage_source.clone(),
            voltage_sources,
            voltage_ttl_remaining_s: self.voltage_ttl_remaining_s,
            frequency_hz: self.frequency,
        };

        let (tic_connected, tic_mode, tic_baud_rate) = match self.tic_mode.as_str() {
            "9600" => (true, "standard".to_string(), Some(9600)),
            "1200" => (true, "historic".to_string(), Some(1200)),
            "detecting" => (false, "detecting".to_string(), None),
            "0" => (false, "none".to_string(), None),
            _ => (false, "unknown".to_string(), None),
        };

        let (operating_mode, telemetry) = if info.custom_firmware_active == Some(true) {
            (self.custom_tic_mode, self.custom_tic_info.clone())
        } else {
            (None, None)
        };

        let grid = ConnectorGrid {
            tic_connected,
            tic_mode,
            tic_baud_rate,
            operating_mode,
            telemetry,
        };

        ConnectorData {
            id: self.side,
            status,
            control,
            meter,
            grid,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_external_voltage_lifecycle() {
        let mut tel = Telemetry::default();
        tel.serial.status = SerialStatus::UsbConnected;
        assert_eq!(tel.evaluate_voltage(), 230.0);
        assert_eq!(tel.voltage_source, "default");
        assert_eq!(tel.voltage_ttl_remaining_s, None);

        // Inject external voltage (e.g. 238.4V with 60s TTL)
        tel.set_external_voltage(238.4, 60);
        assert_eq!(tel.voltage, 238.4);
        assert_eq!(tel.voltage_source, "external");
        assert!(tel.voltage_ttl_remaining_s.is_some());

        // While charging, power recalculates immediately
        tel.greenup_state = "D".to_string();
        tel.current = 16.0;
        tel.set_external_voltage(240.0, 60);
        assert_eq!(tel.power, 3840.0);

        // Clear external voltage with ttl_secs = 0
        tel.set_external_voltage(0.0, 0);
        assert_eq!(tel.voltage, 230.0);
        assert_eq!(tel.voltage_source, "default");
        assert_eq!(tel.voltage_ttl_remaining_s, None);
        assert_eq!(tel.power, 3680.0); // 230.0 * 16.0
    }

    #[test]
    fn test_external_voltage_expiration() {
        let mut tel = Telemetry::default();
        tel.serial.status = SerialStatus::UsbConnected;

        // Set with expired timestamp (1s TTL, timestamp 2s in the past)
        let expired = TimedVoltage {
            voltage: 245.0,
            received_at: std::time::Instant::now() - std::time::Duration::from_secs(2),
            ttl_secs: 1,
        };
        tel.external_voltages = [Some(expired.clone()), Some(expired.clone()), Some(expired)];

        assert_eq!(tel.evaluate_voltage(), 230.0);
        assert_eq!(tel.voltage_source, "default");
        assert_eq!(tel.voltage_ttl_remaining_s, None);
    }

    #[test]
    fn test_three_phase_voltage_partial_updates_and_asymmetric_power() {
        let mut tel = Telemetry::default();
        tel.serial.status = SerialStatus::UsbConnected;
        tel.is_three_phase = true;
        tel.greenup_state = "D".to_string();
        tel.current_l1 = 10.0;
        tel.current_l2 = 12.0;
        tel.current_l3 = 8.0;

        // Update only L1 and L3; L2 stays default 230.0V
        tel.set_external_phase_voltages([Some(235.0), None, Some(225.0)], 60);
        assert_eq!(tel.voltages, [235.0, 230.0, 225.0]);
        assert_eq!(tel.voltage_sources, ["external", "default", "external"]);
        assert_eq!(tel.voltage, 230.0);
        assert_eq!(tel.voltage_source, "external");
        // P = 235*10 + 230*12 + 225*8 = 2350 + 2760 + 1800 = 6910 W
        assert!((tel.power - 6910.0).abs() < 0.1);

        // Update only L2 without overwriting L1 or L3
        tel.set_external_phase_voltages([None, Some(240.0), None], 60);
        assert_eq!(tel.voltages, [235.0, 240.0, 225.0]);
        assert_eq!(tel.voltage_sources, ["external", "external", "external"]);
        // P = 235*10 + 240*12 + 225*8 = 2350 + 2880 + 1800 = 7030 W
        assert!((tel.power - 7030.0).abs() < 0.1);

        // Expire only L2 -> L1 and L3 stay external, L2 falls back to default 230.0V
        tel.external_voltages[1] = Some(TimedVoltage {
            voltage: 240.0,
            received_at: std::time::Instant::now() - std::time::Duration::from_secs(2),
            ttl_secs: 1,
        });
        tel.evaluate_voltage();
        assert_eq!(tel.voltages, [235.0, 230.0, 225.0]);
        assert_eq!(tel.voltage_sources, ["external", "default", "external"]);

        // Clear only L1
        tel.set_external_phase_voltages([Some(0.0), None, None], 0);
        assert_eq!(tel.voltages, [230.0, 230.0, 225.0]);
        assert_eq!(tel.voltage_sources, ["default", "default", "external"]);
    }

    #[test]
    fn test_tic_voltage_priority_fallback_and_config_toggle() {
        let mut tel = Telemetry::default();
        tel.serial.status = SerialStatus::UsbConnected;
        tel.is_three_phase = true;
        tel.greenup_state = "D".to_string();
        tel.current_l1 = 10.0;
        tel.current_l2 = 10.0;
        tel.current_l3 = 10.0;

        // 1. Fresh TIC URMS1 + URMS3 (URMS2 absent) -> independent phases (L2 stays default 230.0V)
        tel.set_tic_voltages([Some(232.0), None, Some(228.0)], 60);
        assert_eq!(tel.voltages, [232.0, 230.0, 228.0]);
        assert_eq!(tel.voltage_sources, ["tic", "default", "tic"]);
        assert_eq!(tel.voltage_source, "tic");
        assert!(tel.voltage_ttl_remaining_s.is_some());
        assert!((tel.power - (232.0 + 230.0 + 228.0) * 10.0).abs() < 0.1);

        // 2. External voltage takes priority over TIC without erasing TIC
        tel.set_external_phase_voltages([Some(236.0), None, None], 60);
        assert_eq!(tel.voltages, [236.0, 230.0, 228.0]);
        assert_eq!(tel.voltage_sources, ["external", "default", "tic"]);
        assert_eq!(tel.voltage_source, "external");

        // 3. Clearing external L1 immediately falls back to fresh TIC L1 (232.0V)
        tel.set_external_phase_voltages([Some(0.0), None, None], 0);
        assert_eq!(tel.voltages, [232.0, 230.0, 228.0]);
        assert_eq!(tel.voltage_sources, ["tic", "default", "tic"]);
        assert_eq!(tel.voltage_source, "tic");

        // 4. Disabling auto_voltage_from_tic immediately reverts to default 230.0V
        tel.auto_voltage_from_tic = false;
        tel.evaluate_voltage();
        assert_eq!(tel.voltages, [230.0, 230.0, 230.0]);
        assert_eq!(tel.voltage_sources, ["default", "default", "default"]);
        assert_eq!(tel.voltage_source, "default");

        // 5. Re-enabling restores TIC; expiring TIC reverts to default
        tel.auto_voltage_from_tic = true;
        tel.evaluate_voltage();
        assert_eq!(tel.voltages[0], 232.0);
        tel.tic_voltages[0] = Some(TimedVoltage {
            voltage: 232.0,
            received_at: std::time::Instant::now() - std::time::Duration::from_secs(2),
            ttl_secs: 1,
        });
        tel.tic_voltages[2] = None;
        tel.evaluate_voltage();
        assert_eq!(tel.voltages, [230.0, 230.0, 230.0]);
        assert_eq!(tel.voltage_source, "default");
        assert_eq!(tel.voltage_ttl_remaining_s, None);
    }

    #[test]
    fn test_connector_data_mapping() {
        let info = BoardInfo {
            reference: "058001".to_string(),
            software_version: "1.03.25".to_string(),
            serial_number: "SIM05800101".to_string(),
            capabilities: Some(crate::hardware_specs::HardwareCapabilities::from_reference(
                "058001",
            )),
            ..Default::default()
        };

        let mut tel = Telemetry::default();
        tel.serial.status = SerialStatus::UsbConnected;

        // 1. Initial State A / Disconnected
        tel.greenup_state = "A".to_string();
        let conn = tel.to_connector_data(&info);
        assert_eq!(conn.id, 1);
        assert_eq!(conn.status.iec, "A");
        assert_eq!(conn.status.ocpp, OcppChargePointStatus::Available);
        assert!(!conn.status.vehicle_connected);
        assert!(!conn.status.charging);
        assert_eq!(conn.control.setpoint_amps, 16);
        assert_eq!(conn.control.max_hardware_amps, 32);

        // 2. Vehicle plugged in (State B: waiting for station, State F: Schuko waiting for station, State C: waiting for EV)
        tel.greenup_state = "B".to_string();
        let conn = tel.to_connector_data(&info);
        assert_eq!(conn.status.iec, "B");
        assert_eq!(conn.status.ocpp, OcppChargePointStatus::Preparing);
        assert!(conn.status.vehicle_connected);
        assert!(!conn.status.charging);

        tel.greenup_state = "F".to_string();
        let conn_f = tel.to_connector_data(&info);
        assert_eq!(conn_f.status.iec, "B");
        assert_eq!(conn_f.status.ocpp, OcppChargePointStatus::Preparing);
        assert!(conn_f.status.vehicle_connected);
        assert!(!conn_f.status.charging);

        tel.greenup_state = "C".to_string();
        let conn_c = tel.to_connector_data(&info);
        assert_eq!(conn_c.status.iec, "B");
        assert_eq!(conn_c.status.ocpp, OcppChargePointStatus::SuspendedEV);
        assert!(conn_c.status.vehicle_connected);
        assert!(!conn_c.status.charging);

        // 3. Charging active (Legrand State D, E for Type 2, and G, H for Schuko -> IEC C)
        for chg_state in &["D", "E", "G", "H"] {
            tel.greenup_state = chg_state.to_string();
            tel.current = 15.9;
            tel.power = 3736.0;
            let conn = tel.to_connector_data(&info);
            assert_eq!(conn.status.iec, "C");
            assert_eq!(conn.status.ocpp, OcppChargePointStatus::Charging);
            assert!(conn.status.vehicle_connected);
            assert!(conn.status.charging);
            assert_eq!(conn.meter.power_w, 3736.0);
            assert_eq!(conn.meter.current_a, 15.9);
        }

        // 4. Session stopped (State M / P -> session_stopped=true, SuspendedEVSE, active_socket)
        tel.greenup_state = "M".to_string();
        tel.update_iec_state();
        let conn = tel.to_connector_data(&info);
        assert_eq!(conn.status.ocpp, OcppChargePointStatus::SuspendedEVSE);
        assert!(conn.status.session_stopped);
        assert_eq!(conn.status.active_socket, "t2s");
        assert!(!conn.status.charging);
        assert!(!conn.status.charge_complete);

        tel.greenup_state = "P".to_string();
        tel.update_iec_state();
        let conn_p = tel.to_connector_data(&info);
        assert!(conn_p.status.session_stopped);
        assert_eq!(conn_p.status.active_socket, "domestic");

        // 4b. Charge complete (vehicle battery full, vehicle connected)
        tel.greenup_state = "B".to_string();
        tel.charge_complete = true;
        let conn_complete = tel.to_connector_data(&info);
        assert_eq!(
            conn_complete.status.ocpp,
            OcppChargePointStatus::SuspendedEV
        );
        assert!(conn_complete.status.charge_complete);
        tel.charge_complete = false;

        // 5. Hardware Fault code 0003
        tel.error_code = "0003".to_string();
        let conn = tel.to_connector_data(&info);
        assert_eq!(conn.status.ocpp, OcppChargePointStatus::Faulted);
        assert_eq!(conn.status.error_code, "0003");
        assert_eq!(
            conn.status.error_description,
            Some("Control pilot short-circuit (cable/vehicle)".to_string())
        );
        tel.error_code.clear();

        // 6. TIC modes (9600, 1200, detecting, 0)
        tel.tic_mode = "9600".to_string();
        let conn = tel.to_connector_data(&info);
        assert!(conn.grid.tic_connected);
        assert_eq!(conn.grid.tic_mode, "standard");
        assert_eq!(conn.grid.tic_baud_rate, Some(9600));

        tel.tic_mode = "1200".to_string();
        let conn = tel.to_connector_data(&info);
        assert!(conn.grid.tic_connected);
        assert_eq!(conn.grid.tic_mode, "historic");
        assert_eq!(conn.grid.tic_baud_rate, Some(1200));

        tel.tic_mode = "detecting".to_string();
        let conn = tel.to_connector_data(&info);
        assert!(!conn.grid.tic_connected);
        assert_eq!(conn.grid.tic_mode, "detecting");
        assert_eq!(conn.grid.tic_baud_rate, None);

        tel.tic_mode = "0".to_string();
        let conn = tel.to_connector_data(&info);
        assert!(!conn.grid.tic_connected);
        assert_eq!(conn.grid.tic_mode, "none");
        assert_eq!(conn.grid.tic_baud_rate, None);

        // 7. Sleep (State Y) & Production (State Z) -> IEC A, OCPP Unavailable
        tel.greenup_state = "Y".to_string();
        tel.update_iec_state();
        let conn_y = tel.to_connector_data(&info);
        assert_eq!(conn_y.status.iec, "A");
        assert_eq!(conn_y.status.ocpp, OcppChargePointStatus::Unavailable);
        assert!(!conn_y.status.vehicle_connected);

        tel.greenup_state = "Z".to_string();
        tel.update_iec_state();
        let conn_z = tel.to_connector_data(&info);
        assert_eq!(conn_z.status.iec, "A");
        assert_eq!(conn_z.status.ocpp, OcppChargePointStatus::Unavailable);
        assert!(!conn_z.status.vehicle_connected);

        // 8. Disconnected driver state -> IEC E, OCPP Unavailable
        tel.greenup_state = "DISCONNECTED".to_string();
        tel.update_iec_state();
        let conn_disc = tel.to_connector_data(&info);
        assert_eq!(conn_disc.status.iec, "E");
        assert_eq!(conn_disc.status.ocpp, OcppChargePointStatus::Unavailable);
        assert!(!conn_disc.status.vehicle_connected);
    }

    #[test]
    fn test_local_override_matrix_evaluation() {
        let mut tel = Telemetry::default();
        tel.serial.status = SerialStatus::UsbConnected;

        // 1. Vehicle connected in State B, software disabled (FM2=true, D=false)
        tel.greenup_state = "B".to_string();
        tel.fm2_state = Some(true);
        tel.d_state = Some(false);
        tel.update_charge_status();
        assert!(!tel.local_override);
        assert!(!tel.charge_authorized);

        // 2. Physical long press emits EM:XX1 -> local_override becomes true, charge_authorized becomes true
        tel.em_mask = Some("XX1".to_string());
        tel.update_charge_status();
        assert!(tel.local_override);
        assert!(tel.local_override_started_at.is_some());
        assert!(tel.charge_authorized);

        // 3. Transitions to State:C and State:D while EM:XX1 remains -> stays active
        tel.greenup_state = "D".to_string();
        tel.update_charge_status();
        assert!(tel.local_override);
        assert!(tel.charge_authorized);

        // 4. EM:XX0 clears local_override
        tel.em_mask = Some("XX0".to_string());
        tel.update_charge_status();
        assert!(!tel.local_override);
        assert!(tel.local_override_started_at.is_none());
        assert!(!tel.charge_authorized);

        // 5. Re-trigger EM:XX1, then physical button pause (State:M) clears it
        tel.greenup_state = "D".to_string();
        tel.em_mask = Some("XX1".to_string());
        tel.update_charge_status();
        assert!(tel.local_override);

        tel.greenup_state = "M".to_string();
        tel.update_charge_status();
        assert!(!tel.local_override);

        // 6. Long press in State:A (before plug-in) with merged 3-digit mask ("011")
        let mut tel_pre = Telemetry::default();
        tel_pre.serial.status = SerialStatus::UsbConnected;
        tel_pre.greenup_state = "A".to_string();
        tel_pre.fm2_state = Some(true);
        tel_pre.em_mask = Some("011".to_string());
        tel_pre.update_charge_status();
        assert!(tel_pre.local_override);
        assert!(tel_pre.charge_authorized);

        // Plugging in (A -> B -> D) preserves local_override
        tel_pre.greenup_state = "B".to_string();
        tel_pre.update_charge_status();
        assert!(tel_pre.local_override);
        tel_pre.greenup_state = "D".to_string();
        tel_pre.update_charge_status();
        assert!(tel_pre.local_override);

        // Clearing via merged mask "010" resets local_override
        tel_pre.em_mask = Some("010".to_string());
        tel_pre.update_charge_status();
        assert!(!tel_pre.local_override);
    }

    #[test]
    fn test_charge_authorized_matrix() {
        let mut tel = Telemetry::default();
        tel.serial.status = SerialStatus::UsbConnected;
        tel.greenup_state = "A".to_string();
        tel.fm2_state = Some(false);
        tel.d_state = Some(true);
        tel.update_charge_status();
        assert!(tel.charge_authorized);

        // T2C disabled blocks charge_authorized unless T2F is forced
        tel.t2c_enabled = Some(false);
        tel.update_charge_status();
        assert!(!tel.charge_authorized);

        tel.t2f_forced = Some(true);
        tel.update_charge_status();
        assert!(tel.charge_authorized);
        tel.t2f_forced = Some(false);
        tel.t2c_enabled = Some(true);

        // CAU=false blocks charge_authorized only when TIC is not active
        tel.cau_authorized = Some(false);
        tel.tic_active = false;
        tel.update_charge_status();
        assert!(!tel.charge_authorized);

        tel.tic_active = true;
        tel.update_charge_status();
        assert!(tel.charge_authorized);
    }

    #[test]
    fn test_phase_currents_and_lifetime_energy_in_connector_meter() {
        let mut tel = Telemetry::default();
        let info = BoardInfo {
            capabilities: Some(crate::hardware_specs::HardwareCapabilities::from_reference(
                "058002",
            )),
            ..Default::default()
        };
        tel.serial.status = SerialStatus::UsbConnected;
        tel.greenup_state = "D".to_string();
        tel.current = 10.2;
        tel.current_l1 = 10.2;
        tel.current_l2 = 10.5;
        tel.current_l3 = 9.8;
        tel.energy = 1234.5;
        tel.lifetime_energy_wh = 123456.78;

        // External voltage recomputation uses sum of all 3 phases
        tel.set_external_voltage(232.0, 60);
        let expected_power = 232.0 * (10.2 + 10.5 + 9.8);
        assert!((tel.power - expected_power).abs() < 0.1);

        let conn = tel.to_connector_data(&info);
        assert_eq!(conn.meter.current_a, 10.2);
        assert_eq!(conn.meter.currents_a, [10.2, 10.5, 9.8]);
        assert!((conn.meter.energy_kwh - 1.235).abs() < 0.001);
        assert!((conn.meter.lifetime_energy_kwh - 123.457).abs() < 0.001);
        assert!((conn.meter.lifetime_energy_wh - 123456.8).abs() < 0.1);
    }
}
