use std::sync::{atomic::Ordering, Arc, RwLock};

use crate::hardware_specs::HardwareCapabilities;
use crate::telemetry::{BoardInfo, StationData, StationSnapshot};
use greenup_driver::{logger, SerialOptions};

use super::state::{AppState, SharedState};

/// Manages multi-point charging stations (1 or 2 charge points).
pub struct StationManager {
    pub point1: SharedState,
    pub point2: RwLock<Option<SharedState>>,
    pub sessions: Arc<crate::session::SessionStore>,
    pub update_manager: Arc<crate::update::UpdateManager>,
}

impl StationManager {
    pub fn new(point1: SharedState, point2: Option<SharedState>) -> Self {
        let link_version = point1
            .info
            .lock()
            .map(|i| i.link_version.clone())
            .unwrap_or_else(|_| env!("CARGO_PKG_VERSION").to_string());
        let sessions = point1.sessions.clone();
        Self {
            point1,
            point2: RwLock::new(point2),
            sessions,
            update_manager: Arc::new(crate::update::UpdateManager::new(&link_version)),
        }
    }

    pub fn update_manager(&self) -> Arc<crate::update::UpdateManager> {
        self.update_manager.clone()
    }

    /// Attaches the second charge point dynamically after startup.
    pub fn attach_point2(&self, p2: SharedState) {
        let lock_secs = self
            .point1
            .local_override_disable_lock_secs
            .load(Ordering::Relaxed);
        p2.set_local_override_disable_lock_secs(lock_secs);
        p2.set_custom_firmware_enabled(self.point1.custom_firmware_enabled());
        p2.set_tic_pull_interval_secs(self.point1.tic_pull_interval_secs());
        p2.set_force_fm1(self.point1.force_fm1());
        p2.set_auto_voltage_from_tic(self.point1.auto_voltage_from_tic());
        p2.set_tic_phase_order(self.point1.tic_phase_order());
        p2.set_auto_sync_eeprom_energy(self.point1.auto_sync_eeprom_energy());
        let mut guard = self.point2.write().unwrap_or_else(|e| e.into_inner());
        *guard = Some(p2);
    }

    /// Configures `local_override_disable_lock_secs` on all active charge points.
    pub fn set_local_override_disable_lock_secs(&self, secs: i64) {
        self.point1.set_local_override_disable_lock_secs(secs);
        let guard = self.point2.read().unwrap_or_else(|e| e.into_inner());
        if let Some(ref p2) = *guard {
            p2.set_local_override_disable_lock_secs(secs);
        }
    }

    /// Configures `custom_firmware` support on all active charge points.
    pub fn set_custom_firmware_enabled(&self, enabled: bool) {
        self.point1.set_custom_firmware_enabled(enabled);
        let guard = self.point2.read().unwrap_or_else(|e| e.into_inner());
        if let Some(ref p2) = *guard {
            p2.set_custom_firmware_enabled(enabled);
        }
    }

    /// Configures `tic_pull_interval_secs` on all active charge points.
    pub fn set_tic_pull_interval_secs(&self, secs: u64) {
        self.point1.set_tic_pull_interval_secs(secs);
        let guard = self.point2.read().unwrap_or_else(|e| e.into_inner());
        if let Some(ref p2) = *guard {
            p2.set_tic_pull_interval_secs(secs);
        }
    }

    /// Returns the configured `tic_pull_interval_secs` for the station.
    pub fn tic_pull_interval_secs(&self) -> u64 {
        self.point1.tic_pull_interval_secs()
    }

    /// Configures automatic `FM:1` enforcement on all active charge points.
    pub fn set_force_fm1(&self, enabled: bool) {
        self.point1.set_force_fm1(enabled);
        let guard = self.point2.read().unwrap_or_else(|e| e.into_inner());
        if let Some(ref p2) = *guard {
            p2.set_force_fm1(enabled);
        }
    }

    /// Configures automatic TIC `URMS1..3` voltage usage on all active charge points.
    pub fn set_auto_voltage_from_tic(&self, enabled: bool) {
        self.point1.set_auto_voltage_from_tic(enabled);
        let guard = self.point2.read().unwrap_or_else(|e| e.into_inner());
        if let Some(ref p2) = *guard {
            p2.set_auto_voltage_from_tic(enabled);
        }
    }

    /// Configures Linky TIC phase order mapping `[L1, L2, L3] -> URMS{1..3}` on all active charge points.
    pub fn set_tic_phase_order(&self, order: [u8; 3]) {
        self.point1.set_tic_phase_order(order);
        let guard = self.point2.read().unwrap_or_else(|e| e.into_inner());
        if let Some(ref p2) = *guard {
            p2.set_tic_phase_order(order);
        }
    }

    /// Configures automatic startup EEPROM lifetime energy sync (`TotalEnergy?`) on all active charge points.
    pub fn set_auto_sync_eeprom_energy(&self, enabled: bool) {
        self.point1.set_auto_sync_eeprom_energy(enabled);
        let guard = self.point2.read().unwrap_or_else(|e| e.into_inner());
        if let Some(ref p2) = *guard {
            p2.set_auto_sync_eeprom_energy(enabled);
        }
    }

    /// Watches Point 1's low-level driver via `tokio::sync::watch` and automatically requests
    /// `greenup-driver` to discover and initialize the 2nd USB port if the Legrand reference
    /// corresponds to a Dual Charge Point (`charging_points == 2`).
    pub fn watch_auto_dual_port(
        self: &Arc<Self>,
        configured_port1: Option<String>,
        configured_port2: Option<String>,
        watchdog_timeout_secs: u64,
        link_version: String,
    ) {
        let station = self.clone();
        let mut rx = self.point1.driver.subscribe();

        tokio::spawn(async move {
            loop {
                let ref_opt = rx.borrow().atmega.reference.clone();
                if let Some(ref_str) = ref_opt {
                    if !ref_str.trim().is_empty() {
                        if station.is_dual() {
                            return;
                        }
                        let spec = HardwareCapabilities::from_reference(&ref_str);
                        if spec.charging_points == 2 {
                            let (_p1, port2_target) = greenup_driver::discover_candidate_ports(
                                configured_port1.as_deref(),
                                configured_port2.as_deref(),
                            );
                            logger::log(
                                "SYS",
                                &format!(
                                    "Station reference '{}' identified as Dual Charge Point: requesting driver to initialize Point 2 on {}",
                                    ref_str, port2_target
                                ),
                            );
                            let sniffer_mode = station.point1.sniffer_mode();
                            let driver2 = greenup_driver::spawn_port(
                                2,
                                sniffer_mode,
                                SerialOptions {
                                    port: port2_target,
                                    baud_rate: greenup_driver::ATMEGA_BAUD_RATE,
                                    timeout_ms: 100,
                                    watchdog_timeout_secs,
                                },
                            );
                            let app_state_2 = Arc::new(AppState::from_driver_with_sessions(
                                driver2,
                                &link_version,
                                station.sessions.clone(),
                            ));
                            app_state_2.set_local_override_disable_lock_secs(
                                station
                                    .point1
                                    .local_override_disable_lock_secs
                                    .load(Ordering::Relaxed),
                            );
                            app_state_2.set_custom_firmware_enabled(
                                station.point1.custom_firmware_enabled(),
                            );
                            app_state_2.set_tic_pull_interval_secs(
                                station.point1.tic_pull_interval_secs(),
                            );
                            app_state_2.set_force_fm1(station.point1.force_fm1());
                            app_state_2
                                .set_auto_voltage_from_tic(station.point1.auto_voltage_from_tic());
                            app_state_2.set_tic_phase_order(station.point1.tic_phase_order());
                            app_state_2.set_auto_sync_eeprom_energy(
                                station.point1.auto_sync_eeprom_energy(),
                            );
                            app_state_2.start_driver_watcher();
                            station.attach_point2(app_state_2);
                            logger::set_dual_station(true);
                        } else {
                            logger::log(
                                "SYS",
                                &format!(
                                    "Station reference '{}' confirmed Single Charge Point",
                                    ref_str
                                ),
                            );
                        }
                        return;
                    }
                }

                if rx.changed().await.is_err() {
                    return;
                }
            }
        });
    }

    /// Returns true if two charging points are configured / active.
    pub fn is_dual(&self) -> bool {
        self.point2
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }

    /// Returns the list of active point numbers: `[1]` for single-point, `[1, 2]` for dual-point.
    pub fn available_points(&self) -> Vec<u8> {
        if self.is_dual() {
            vec![1, 2]
        } else {
            vec![1]
        }
    }

    /// Resolves the state for the given side (`1` or `2`).
    pub fn get_point(&self, requested_side: Option<u8>) -> SharedState {
        self.point1.sync_from_driver();
        let guard = self.point2.read().unwrap_or_else(|e| e.into_inner());
        if let Some(ref p2) = *guard {
            p2.sync_from_driver();
        }

        let target = requested_side.unwrap_or(1);
        if self.point1.side() == target {
            return self.point1.clone();
        }
        if let Some(ref p2) = *guard {
            if p2.side() == target {
                return p2.clone();
            }
        }
        if target == 2 {
            guard
                .as_ref()
                .cloned()
                .unwrap_or_else(|| self.point1.clone())
        } else {
            self.point1.clone()
        }
    }

    /// Resolves an existing charge point strictly without falling back to Point 1 when
    /// `requested_side` is `Some(2)` on a single-point station or outside `{1, 2}`.
    pub fn resolve_existing_point(
        &self,
        requested_side: Option<u8>,
    ) -> Result<(u8, SharedState), &'static str> {
        let target = requested_side.unwrap_or(1);
        match target {
            1 => Ok((1, self.point1.clone())),
            2 => {
                let guard = self.point2.read().unwrap_or_else(|e| e.into_inner());
                if let Some(ref p2) = *guard {
                    Ok((2, p2.clone()))
                } else {
                    Err("not_found")
                }
            }
            _ => Err("invalid_side"),
        }
    }

    /// Returns whether the low-level hardware initialization sequence has completed on Point 1.
    pub fn is_init_completed(&self) -> bool {
        self.point1.driver.get_snapshot().usb.init_completed
    }

    /// Returns the current USB connection status of Point 1.
    pub fn usb_status(&self) -> greenup_driver::SerialStatus {
        self.point1.driver.get_snapshot().usb.status
    }

    /// Returns the raw low-level JSON snapshot (`AtmegaRawState` + `UsbLinkState`) for all active USB ports.
    pub fn raw_driver_snapshot_json(&self) -> serde_json::Value {
        let p1_snap = self.point1.driver.get_snapshot();
        let guard = self.point2.read().unwrap_or_else(|e| e.into_inner());
        let mut points = vec![p1_snap];
        if let Some(ref p2) = *guard {
            points.push(p2.driver.get_snapshot());
        }
        serde_json::json!({
            "is_dual": self.is_dual(),
            "ports": points,
        })
    }

    /// Produces a complete, unified `StationSnapshot` aggregating station-level
    /// metadata and all active charge point connectors (OCPP & EVCC aligned).
    pub fn snapshot(&self) -> StationSnapshot {
        self.point1.sync_from_driver();
        let p1_info = self
            .point1
            .info
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let p1_tel = {
            let mut tel = self
                .point1
                .telemetry
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            tel.evaluate_voltage();
            tel.clone()
        };

        let mut connectors = vec![p1_tel.to_connector_data(&p1_info)];

        let is_dual = self.is_dual();
        let available_connectors = self.available_points();

        let guard = self.point2.read().unwrap_or_else(|e| e.into_inner());
        if let Some(ref p2) = *guard {
            p2.sync_from_driver();
            let p2_info = p2.info.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let p2_tel = {
                let mut tel = p2.telemetry.lock().unwrap_or_else(|e| e.into_inner());
                tel.evaluate_voltage();
                tel.clone()
            };
            connectors.push(p2_tel.to_connector_data(&p2_info));
        }

        let station = StationData {
            vendor: "Legrand".to_string(),
            model: p1_info.reference.clone(),
            serial_number: p1_info.serial_number.clone(),
            hardware_version: p1_info.hardware_version.clone(),
            firmware_version: p1_info.software_version.clone(),
            link_version: p1_info.link_version.clone(),
            serial_connection: p1_tel.serial.clone(),
            is_dual,
            available_connectors,
            production_date: if p1_info.week_year_production.is_empty() {
                None
            } else {
                Some(p1_info.week_year_production.clone())
            },
            bluetooth_enabled: p1_info.bluetooth_enabled,
            mac_address: p1_info.mac_address.clone(),
            capabilities: effective_capabilities(&p1_info),
            board_code: p1_info.board_code.clone(),
            custom_firmware_active: p1_info.custom_firmware_active,
            custom_firmware_about: p1_info.custom_firmware_about.clone(),
            update: self.update_manager.snapshot(),
        };

        StationSnapshot {
            station,
            connectors,
        }
    }

    /// Produces `StationData` for a specific charge point side (`1` or `2`).
    pub fn station_for_side(&self, requested_side: Option<u8>) -> StationData {
        let point = self.get_point(requested_side);
        let info = point.info.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let tel = point
            .telemetry
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();

        StationData {
            vendor: "Legrand".to_string(),
            model: info.reference.clone(),
            serial_number: info.serial_number.clone(),
            hardware_version: info.hardware_version.clone(),
            firmware_version: info.software_version.clone(),
            link_version: info.link_version.clone(),
            serial_connection: tel.serial,
            is_dual: self.is_dual(),
            available_connectors: self.available_points(),
            production_date: if info.week_year_production.is_empty() {
                None
            } else {
                Some(info.week_year_production.clone())
            },
            bluetooth_enabled: info.bluetooth_enabled,
            mac_address: info.mac_address.clone(),
            capabilities: effective_capabilities(&info),
            board_code: info.board_code.clone(),
            custom_firmware_active: info.custom_firmware_active,
            custom_firmware_about: info.custom_firmware_about.clone(),
            update: self.update_manager.snapshot(),
        }
    }
}

pub(super) fn effective_capabilities(info: &BoardInfo) -> Option<HardwareCapabilities> {
    info.capabilities.as_ref().map(|caps| {
        if info
            .custom_spec
            .as_ref()
            .is_some_and(|spec| spec.has_16bit_pwm_6a)
        {
            caps.clone().with_min_current_amps(6)
        } else {
            caps.clone()
        }
    })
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

fn normalize_version_string(v: &str) -> String {
    let clean: String = v.trim().replace([':', ' '], "");
    if clean.is_empty() {
        return String::new();
    }
    if clean.starts_with('V') {
        clean
    } else if clean.contains('.') {
        format!("V{}", clean)
    } else if clean.len() == 6 {
        format!("V{}.{}.{}", &clean[0..2], &clean[2..4], &clean[4..6])
    } else {
        format!("V{}", clean)
    }
}

/// Computes the board identification CRC16 checksum from the hardware identity registers.
pub fn compute_board_code(
    week_year_production: &str,
    software_version: &str,
    serial_number: &str,
    hardware_version: &str,
    reference: &str,
) -> Option<String> {
    let prod = week_year_production.trim();
    let sw = normalize_version_string(software_version);
    let sn = serial_number.trim();
    let hw = normalize_version_string(hardware_version);
    let r = reference.trim();

    if !prod.is_ascii() || !sw.is_ascii() || !sn.is_ascii() || !hw.is_ascii() || !r.is_ascii() {
        return None;
    }

    let p = prod.as_bytes();
    let s = sw.as_bytes();
    let n = sn.as_bytes();
    let h = hw.as_bytes();
    let rf = r.as_bytes();

    if p.len() < 5 || s.len() < 9 || n.len() < 6 || h.len() < 9 || rf.len() < 6 {
        return None;
    }

    let buf = [
        p[0], s[8], n[2], h[8], rf[1], p[4], s[1], n[1], h[7], rf[3], p[1], s[4], n[5], h[1],
        rf[4], p[3], s[2], n[0], h[2], rf[5], s[5], n[4], h[4], rf[2], s[7], n[3], h[5], rf[0],
    ];

    Some(crc16_modbus(&buf).to_string())
}

pub type SharedStation = Arc<StationManager>;
