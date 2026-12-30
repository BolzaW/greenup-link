use std::sync::{
    atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, AtomicU8, Ordering},
    Arc, Mutex,
};
use tokio::sync::mpsc;

use crate::hardware_specs::HardwareCapabilities;
use crate::telemetry::{BoardInfo, ConnectorData, SerialConnection, SerialStatus, Telemetry};
use greenup_driver::{logger, DriverHandle, DriverSnapshot, SharedDriver};
use greenup_protocol::{commands::FunctioningMode, Command};

use super::control::build_restore_cc_command;
use super::init::run_post_init_checks;
use super::manager::compute_board_code;

#[derive(Default, Debug)]
pub(super) struct SyncCursor {
    last_seq: u64,
    last_state: String,
    last_cci_count: u64,
    last_termination_count: u64,
    last_ticket_count: u64,
    last_cph: Option<String>,
    auto_tic_triggered: bool,
    last_cc_el_reset_attempt: Option<std::time::Instant>,
    last_fm_reset_attempt: Option<std::time::Instant>,
    last_rfid_reset_attempt: Option<std::time::Instant>,
    last_modbus_reset_attempt: Option<std::time::Instant>,
    last_lifetime_energy_persisted_wh: f64,
    last_lifetime_energy_persisted_at: Option<std::time::Instant>,
}

fn pack_phase_order(order: [u8; 3]) -> u32 {
    (order[0] as u32) | ((order[1] as u32) << 8) | ((order[2] as u32) << 16)
}

fn unpack_phase_order(packed: u32) -> [u8; 3] {
    let o = [
        (packed & 0xFF) as u8,
        ((packed >> 8) & 0xFF) as u8,
        ((packed >> 16) & 0xFF) as u8,
    ];
    if (1..=3).contains(&o[0]) && (1..=3).contains(&o[1]) && (1..=3).contains(&o[2]) {
        o
    } else {
        crate::config::DEFAULT_TIC_PHASE_ORDER
    }
}

/// High-level supervisor state for a single charge point (Side 1 or Side 2).
/// Wraps a low-level [`SharedDriver`] and maintains the interpreted domain model.
pub struct AppState {
    /// Underlying low-level serial/USB driver handle.
    pub driver: SharedDriver,
    /// Charge point side: 1 for Side 1 (Right), 2 for Side 2 (Left).
    pub side: AtomicU8,
    /// Passive UART listen-only mode (`true` = Sniffer mode, zero TX commands).
    pub sniffer_mode: AtomicBool,
    /// Duration (in seconds) to ignore external `disable` commands during `local_override`.
    /// `-1` = locked until end of charge, `0` = disabled, `> 0` = grace period in seconds.
    pub local_override_disable_lock_secs: AtomicI64,
    /// Configuration flag from `[station] custom_firmware` (default `false`).
    pub custom_firmware_enabled: AtomicBool,
    /// Interval and freshness cache TTL (in seconds) for `TICInfo?` pulls
    /// (`[station] tic_pull_interval_secs`, default `10`).
    pub tic_pull_interval_secs: AtomicU64,
    /// Configuration flag from `[station] force_fm1` (default `true`).
    /// When `false`, disables automatic `FM:1` enforcement on `FM:4/5/6` for debugging.
    pub force_fm1: AtomicBool,
    /// Configuration flag from `[station] auto_voltage_from_tic` (default `true`).
    /// When `true`, fresh Linky TIC `URMS1..3` voltages are used automatically whenever
    /// no external voltage override is active.
    pub auto_voltage_from_tic: AtomicBool,
    /// Packed phase mapping `[L1, L2, L3] -> URMS{1..3}` from `[station] tic_phase_order`.
    tic_phase_order: AtomicU32,
    /// Configuration flag from `[station] auto_sync_eeprom_energy` (default `true`).
    /// When `true` on `V00.11.92+`, monotonically raises `lifetime_energy_wh` from ATmega EEPROM
    /// (`TotalEnergy?`) once at startup.
    pub auto_sync_eeprom_energy: AtomicBool,
    /// High-level interpreted telemetry (power, energy, IEC/OCPP state, external voltage).
    pub telemetry: Mutex<Telemetry>,
    /// High-level board metadata and hardware capabilities deduced from `Reference:`.
    pub info: Mutex<BoardInfo>,
    /// Command sender to the underlying serial driver thread.
    pub serial_tx: mpsc::Sender<Command>,
    /// Session storage/lifecycle manager for this charge point (and station).
    pub sessions: Arc<crate::session::SessionStore>,
    /// Incremental cursor tracking synchronized driver snapshots.
    cursor: Mutex<SyncCursor>,
}

impl AppState {
    pub fn new(serial_tx: mpsc::Sender<Command>) -> Self {
        Self::new_with_side(1, serial_tx)
    }

    pub fn new_with_side(side: u8, serial_tx: mpsc::Sender<Command>) -> Self {
        Self::new_with_side_and_sniffer(side, false, serial_tx)
    }

    pub fn new_with_side_and_sniffer(
        side: u8,
        sniffer_mode: bool,
        serial_tx: mpsc::Sender<Command>,
    ) -> Self {
        let driver = Arc::new(DriverHandle::new_with_side_and_sniffer(
            side,
            sniffer_mode,
            serial_tx,
        ));
        Self::from_driver(driver, env!("CARGO_PKG_VERSION"))
    }

    pub fn new_with_sessions(
        side: u8,
        sniffer_mode: bool,
        serial_tx: mpsc::Sender<Command>,
        sessions: Arc<crate::session::SessionStore>,
    ) -> Self {
        let driver = Arc::new(DriverHandle::new_with_side_and_sniffer(
            side,
            sniffer_mode,
            serial_tx,
        ));
        Self::from_driver_with_sessions(driver, env!("CARGO_PKG_VERSION"), sessions)
    }

    /// Creates a high-level `AppState` attached to an existing low-level [`SharedDriver`].
    pub fn from_driver(driver: SharedDriver, link_version: &str) -> Self {
        #[cfg(not(test))]
        let sessions = crate::session::SessionStore::global().clone();
        #[cfg(test)]
        let sessions = crate::session::SessionStore::new_isolated(
            std::env::temp_dir().join(format!("greenup-unit-sessions-{}", std::process::id())),
            false,
        );
        Self::from_driver_with_sessions(driver, link_version, sessions)
    }

    /// Creates a high-level `AppState` attached to a [`SharedDriver`] and explicit [`SessionStore`].
    pub fn from_driver_with_sessions(
        driver: SharedDriver,
        link_version: &str,
        sessions: Arc<crate::session::SessionStore>,
    ) -> Self {
        let side = driver.side();
        let sniffer_mode = driver.sniffer_mode();
        let serial_tx = driver.serial_tx.clone();

        let initial_lifetime_wh = sessions.load_lifetime_energy_wh(side);

        let tel = Telemetry {
            side,
            serial: SerialConnection {
                sniffer_mode,
                ..Default::default()
            },
            lifetime_energy_wh: initial_lifetime_wh,
            ..Default::default()
        };

        let info = BoardInfo {
            side: Some(side),
            link_version: link_version.to_string(),
            ..Default::default()
        };

        let cursor = SyncCursor {
            last_lifetime_energy_persisted_wh: initial_lifetime_wh,
            ..Default::default()
        };

        Self {
            driver,
            side: AtomicU8::new(side),
            sniffer_mode: AtomicBool::new(sniffer_mode),
            local_override_disable_lock_secs: AtomicI64::new(30),
            custom_firmware_enabled: AtomicBool::new(false),
            tic_pull_interval_secs: AtomicU64::new(crate::config::DEFAULT_TIC_PULL_INTERVAL_SECS),
            force_fm1: AtomicBool::new(true),
            auto_voltage_from_tic: AtomicBool::new(true),
            tic_phase_order: AtomicU32::new(pack_phase_order(
                crate::config::DEFAULT_TIC_PHASE_ORDER,
            )),
            auto_sync_eeprom_energy: AtomicBool::new(true),
            telemetry: Mutex::new(tel),
            info: Mutex::new(info),
            serial_tx,
            sessions,
            cursor: Mutex::new(cursor),
        }
    }

    /// Spawns a background task that listens to the driver's `tokio::sync::watch` channel
    /// and immediately interprets every low-level state change.
    pub fn start_driver_watcher(self: &Arc<Self>) {
        let state = self.clone();
        let mut watch_rx = self.driver.subscribe();
        tokio::spawn(async move {
            loop {
                if watch_rx.changed().await.is_err() {
                    break;
                }
                let snap = watch_rx.borrow().clone();
                state.apply_driver_snapshot(&snap);
            }
        });
    }

    /// Synchronizes the high-level state with the latest snapshot from `self.driver` if newer.
    pub fn sync_from_driver(&self) {
        let snap = self.driver.get_snapshot();
        self.apply_driver_snapshot(&snap);
    }

    /// Interprets a low-level [`DriverSnapshot`] (`AtmegaRawState` + `UsbLinkState`) into
    /// high-level [`BoardInfo`], [`Telemetry`], power/energy integration, and session events.
    pub fn apply_driver_snapshot(&self, snap: &DriverSnapshot) {
        let mut should_run_post_init = false;
        let mut should_query_session_count = false;
        let mut state_transition: Option<(u8, String, String)> = None;

        {
            let mut cursor = self.cursor.lock().unwrap_or_else(|e| e.into_inner());
            if snap.seq == 0 || snap.seq <= cursor.last_seq {
                return;
            }
            cursor.last_seq = snap.seq;

            let raw = &snap.atmega;
            let usb = &snap.usb;

            // 1. Update side if reported by ATmega
            if let Some(s) = raw.side {
                self.side.store(s, Ordering::Relaxed);
            }
            let side = self.side();

            // 2. Update BoardInfo & HardwareCapabilities from Reference
            let is_three_phase = {
                let mut info = self.info.lock().unwrap_or_else(|e| e.into_inner());
                info.side = Some(side);
                if let Some(ref v) = raw.software_version {
                    info.software_version = v.clone();
                }
                if let Some(ref v) = raw.hardware_version {
                    info.hardware_version = v.clone();
                }
                if let Some(ref v) = raw.serial_number {
                    info.serial_number = v.clone();
                }
                if let Some(ref v) = raw.week_year_production {
                    info.week_year_production = v.clone();
                }
                if let Some(bt) = raw.bt {
                    info.bluetooth_enabled = Some(bt);
                }
                if let Some(ref mac) = raw.mac_adr {
                    info.mac_address = Some(mac.clone());
                }
                if let Some(ref r) = raw.reference {
                    if info.reference != *r {
                        let spec = HardwareCapabilities::from_reference(r);
                        if !spec.is_known {
                            logger::log(
                                "SERIAL",
                                &format!(
                                    "Unknown reference ({}), assuming basic model (Single-phase 4.6kW)",
                                    r
                                ),
                            );
                        } else {
                            logger::log("SERIAL", &format!("Model identified: {}", spec.name));
                        }
                        info.reference = r.clone();
                        info.capabilities = Some(spec);
                    }
                }
                info.board_code = compute_board_code(
                    &info.week_year_production,
                    &info.software_version,
                    &info.serial_number,
                    &info.hardware_version,
                    &info.reference,
                );
                info.capabilities.as_ref().is_some_and(|c| c.phases == 3)
            };
            if let Some(ref v) = raw.software_version {
                crate::custom_ext::handle_software_version(self, v);
            }

            // 3. Update Telemetry, State transitions, Power/Energy, and Sessions
            let mut should_clear_raw_em_derogation = false;
            let mut should_clear_raw_fcs = false;
            let mut should_reset_cc_to_max = false;
            {
                let mut tel = self.telemetry.lock().unwrap_or_else(|e| e.into_inner());
                tel.side = side;
                tel.is_three_phase = is_three_phase;
                tel.auto_voltage_from_tic = self.auto_voltage_from_tic();
                tel.tic_phase_order = self.tic_phase_order();
                tel.serial.sniffer_mode = usb.sniffer_mode;
                self.sniffer_mode.store(usb.sniffer_mode, Ordering::Relaxed);

                let prev_usb_status = tel.serial.status.clone();
                tel.serial.status = usb.status.clone();
                tel.serial.port = usb.port.clone();
                tel.serial.message = usb.message.clone();
                tel.serial.last_rx_secs_ago = usb.last_rx_secs_ago;

                if prev_usb_status != SerialStatus::UsbConnected
                    && usb.status == SerialStatus::UsbConnected
                    && tel.voltage == 0.0
                {
                    tel.evaluate_voltage();
                }

                // Check 60s State:A grace period timeout
                if self.sessions.check_state_a_timeout_for_side(side, &tel) {
                    tel.energy = 0.0;
                    tel.current = 0.0;
                    tel.current_l1 = 0.0;
                    tel.current_l2 = 0.0;
                    tel.current_l3 = 0.0;
                    tel.power = 0.0;
                    tel.last_power_update = None;
                    tel.charge_complete = false;
                }

                if let Some(cc) = raw.cc {
                    tel.limit_amps = cc;
                    if tel.desired_limit_amps.is_none() {
                        tel.desired_limit_amps = Some(cc);
                    }
                }
                if let Some(cc_el) = raw.cc_el {
                    tel.eliot_limit_amps = Some(cc_el);
                }
                if let Some(cp) = raw.cp {
                    tel.cp_voltage = Some(cp);
                }
                if let Some(t2c) = raw.t2c {
                    tel.t2c_enabled = Some(t2c);
                }
                if let Some(dom_2pc) = raw.dom_2pc {
                    tel.dom_2pc_enabled = Some(dom_2pc);
                }
                if let Some(t2f) = raw.t2f {
                    tel.t2f_forced = Some(t2f);
                }
                if let Some(dom_2pf) = raw.dom_2pf {
                    tel.dom_2pf_forced = Some(dom_2pf);
                }
                if let Some(cau) = raw.cau {
                    tel.cau_authorized = Some(cau);
                }
                if let Some(fm2) = raw.fm2 {
                    tel.fm2_state = Some(fm2);
                }
                if let Some(d) = raw.d {
                    tel.d_state = Some(d);
                }
                if let Some(ref em) = raw.em {
                    tel.em_mask = Some(em.clone());
                }
                if let Some(fcs) = raw.fcs {
                    tel.charge_complete = fcs;
                }
                if let Some(ref err) = raw.error {
                    tel.error_code = err.clone();
                }
                if raw.tic_tm == Some(true) {
                    tel.tic_mode = "detecting".to_string();
                } else if let Some(ref baud) = raw.tic_test_b {
                    tel.tic_mode = baud.clone();
                }
                tel.tic_active = matches!(tel.tic_mode.as_str(), "1200" | "9600");

                if let Some(ref phase) = raw.cph {
                    if cursor.last_cph.as_ref() != Some(phase) {
                        cursor.last_cph = Some(phase.clone());
                        self.sessions.update_phase_for_side(side, phase);
                    }
                }

                // State machine transition handling
                if let Some(ref state_val) = raw.state {
                    if *state_val != cursor.last_state {
                        let prev_state = cursor.last_state.clone();
                        let was_charging =
                            matches!(tel.greenup_state.as_str(), "D" | "E" | "G" | "H");
                        let is_charging = matches!(state_val.as_str(), "D" | "E" | "G" | "H");
                        tel.greenup_state = state_val.clone();
                        cursor.last_state = state_val.clone();
                        state_transition = Some((side, prev_state.clone(), state_val.clone()));

                        if is_charging && !was_charging {
                            tel.last_power_update = Some(std::time::Instant::now());
                            tel.charge_complete = false;
                            should_clear_raw_fcs = true;
                        } else if was_charging && !is_charging {
                            tel.current = 0.0;
                            tel.current_l1 = 0.0;
                            tel.current_l2 = 0.0;
                            tel.current_l3 = 0.0;
                            tel.power = 0.0;
                            tel.last_power_update = None;
                        }

                        if state_val == "DISCONNECTED" {
                            if self.sessions.is_active_for_side(side) {
                                self.sessions.end_session_for_side(
                                    side,
                                    "Driver shutdown / Serial disconnected",
                                    &tel,
                                );
                            }
                            tel.iec_state = None;
                            tel.voltage = 0.0;
                            tel.voltages = [0.0, 0.0, 0.0];
                            tel.current = 0.0;
                            tel.current_l1 = 0.0;
                            tel.current_l2 = 0.0;
                            tel.current_l3 = 0.0;
                            tel.power = 0.0;
                            tel.last_power_update = None;
                            tel.charge_complete = false;
                            should_clear_raw_fcs = true;
                            tel.em_mask = Some(greenup_driver::raw_state::clear_em_derogation_bit(
                                tel.em_mask.as_deref(),
                            ));
                            tel.local_override = false;
                            tel.local_override_started_at = None;
                            should_clear_raw_em_derogation = true;
                        } else if crate::session::is_immediate_termination_state(state_val) {
                            cursor.last_termination_count = raw.immediate_termination_count;
                            if self.sessions.is_active_for_side(side) {
                                let reason = match state_val.as_str() {
                                    "L" => "Cable unlocked / unlatched (State: L)".to_string(),
                                    _ => {
                                        format!("Safety / fault termination (State: {})", state_val)
                                    }
                                };
                                self.sessions.end_session_for_side(side, &reason, &tel);
                            }
                            tel.current = 0.0;
                            tel.current_l1 = 0.0;
                            tel.current_l2 = 0.0;
                            tel.current_l3 = 0.0;
                            tel.power = 0.0;
                            tel.energy = 0.0;
                            tel.last_power_update = None;
                            tel.charge_complete = false;
                            should_clear_raw_fcs = true;
                            tel.em_mask = Some(greenup_driver::raw_state::clear_em_derogation_bit(
                                tel.em_mask.as_deref(),
                            ));
                            tel.local_override = false;
                            tel.local_override_started_at = None;
                            should_clear_raw_em_derogation = true;
                            should_reset_cc_to_max = true;
                        } else if state_val == "A" {
                            if raw.immediate_termination_count > cursor.last_termination_count {
                                cursor.last_termination_count = raw.immediate_termination_count;
                                if self.sessions.is_active_for_side(side) {
                                    let term_state = raw
                                        .last_immediate_termination_state
                                        .as_deref()
                                        .unwrap_or("L");
                                    let reason = match term_state {
                                        "L" => "Cable unlocked / unlatched (State: L)".to_string(),
                                        _ => format!(
                                            "Safety / fault termination (State: {})",
                                            term_state
                                        ),
                                    };
                                    self.sessions.end_session_for_side(side, &reason, &tel);
                                }
                            }
                            tel.current = 0.0;
                            tel.current_l1 = 0.0;
                            tel.current_l2 = 0.0;
                            tel.current_l3 = 0.0;
                            tel.power = 0.0;
                            tel.last_power_update = None;
                            tel.em_mask = Some(greenup_driver::raw_state::clear_em_derogation_bit(
                                tel.em_mask.as_deref(),
                            ));
                            tel.local_override = false;
                            tel.local_override_started_at = None;
                            should_clear_raw_em_derogation = true;
                            should_reset_cc_to_max = true;

                            if self.sessions.is_active_for_side(side) {
                                self.sessions
                                    .on_state_change_for_side(side, state_val, &tel);
                            } else {
                                tel.energy = 0.0;
                                tel.charge_complete = false;
                                should_clear_raw_fcs = true;
                            }
                        } else if crate::session::is_connected_state(state_val) {
                            if self.sessions.is_active_for_side(side) {
                                self.sessions
                                    .on_state_change_for_side(side, state_val, &tel);
                                // Type 2S preemption over an active domestic (Schuko) session
                                // increments ATmega EEPROM SessionCount again.
                                if state_val == "B"
                                    && crate::session::is_domestic_state(&prev_state)
                                    && !usb.sniffer_mode
                                {
                                    should_query_session_count = true;
                                }
                            } else if crate::session::is_session_start_state(state_val) {
                                self.sessions.start_session_for_side(side, state_val, &tel);
                                if prev_state == "A" && !usb.sniffer_mode {
                                    should_query_session_count = true;
                                }
                            }
                        }
                    }
                }

                tel.update_iec_state();
                tel.update_charge_status();

                // Instantaneous phase current update & trapezoidal energy integration
                if raw.cci_updates_count > cursor.last_cci_count {
                    cursor.last_cci_count = raw.cci_updates_count;
                    let l1 = raw.cci.unwrap_or(0.0);
                    let l2 = raw.cci_l2.unwrap_or(0.0);
                    let l3 = raw.cci_l3.unwrap_or(0.0);
                    tel.evaluate_voltage();
                    if matches!(tel.greenup_state.as_str(), "D" | "E" | "G" | "H") {
                        let previous_power = tel.power;
                        tel.current = l1;
                        tel.current_l1 = l1;
                        tel.current_l2 = l2;
                        tel.current_l3 = l3;
                        tel.power =
                            tel.voltages[0] * l1 + tel.voltages[1] * l2 + tel.voltages[2] * l3;
                        let now = std::time::Instant::now();
                        if let Some(last_time) = tel.last_power_update {
                            let elapsed_hours = last_time.elapsed().as_secs_f32() / 3600.0;
                            let energy_wh = ((previous_power + tel.power) / 2.0) * elapsed_hours;
                            if energy_wh > 0.0 && energy_wh.is_finite() {
                                tel.energy += energy_wh;
                                tel.lifetime_energy_wh += energy_wh as f64;
                            }
                        }
                        tel.last_power_update = Some(now);
                    } else {
                        tel.current = 0.0;
                        tel.current_l1 = 0.0;
                        tel.current_l2 = 0.0;
                        tel.current_l3 = 0.0;
                        tel.power = 0.0;
                        tel.last_power_update = None;
                    }
                    self.sessions.on_telemetry_tick_for_side(side, &tel);
                }

                // Persist cumulative lifetime energy to disk (throttled during charge, immediate flush when idle/stopped)
                let lifetime_delta_wh =
                    tel.lifetime_energy_wh - cursor.last_lifetime_energy_persisted_wh;
                if lifetime_delta_wh > 0.0 {
                    let is_charging_now =
                        matches!(tel.greenup_state.as_str(), "D" | "E" | "G" | "H");
                    let should_flush = !is_charging_now
                        || lifetime_delta_wh >= 50.0
                        || cursor
                            .last_lifetime_energy_persisted_at
                            .is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(60));
                    if should_flush {
                        let wh_to_save = tel.lifetime_energy_wh;
                        if self.sessions.save_lifetime_energy_wh(side, wh_to_save) {
                            cursor.last_lifetime_energy_persisted_wh = wh_to_save;
                            cursor.last_lifetime_energy_persisted_at =
                                Some(std::time::Instant::now());
                        }
                    }
                }

                if raw.wt_updates_count > cursor.last_ticket_count {
                    cursor.last_ticket_count = raw.wt_updates_count;
                    if let Some(ref ticket) = raw.wt {
                        self.sessions.record_ticket_for_side(side, ticket);
                    }
                }
            }

            if should_clear_raw_em_derogation || (should_clear_raw_fcs && raw.fcs.is_some()) {
                let cleared_em =
                    greenup_driver::raw_state::clear_em_derogation_bit(raw.em.as_deref());
                let update_em = should_clear_raw_em_derogation
                    && raw.em.as_deref() != Some(cleared_em.as_str());
                let update_fcs = should_clear_raw_fcs && raw.fcs.is_some();
                if update_em || update_fcs {
                    self.driver.update_raw(|r| {
                        if update_em {
                            r.em = Some(cleared_em);
                        }
                        if update_fcs {
                            r.fcs = None;
                        }
                    });
                }
            }

            // Reset RAM-only direct current limit (CC:32) on idle / end-of-session
            if should_reset_cc_to_max
                && !usb.sniffer_mode
                && usb.status == SerialStatus::UsbConnected
                && raw.cc.is_some_and(|v| v != 32)
            {
                logger::debug(
                    "SERIAL",
                    &format!(
                        "Side {}: Idle / end-of-session state reached with CC={}A → resetting CC:32",
                        side,
                        raw.cc.unwrap_or(0)
                    ),
                );
                if self
                    .serial_tx
                    .try_send(Command::SetDirectCurrentLimit(32))
                    .is_ok()
                {
                    if let Ok(mut tel) = self.telemetry.lock() {
                        tel.desired_limit_amps = Some(32);
                    }
                }
            }

            // Ensure EEPROM-backed CCEl stays aligned with the station's CCS baseline
            // (never hardcoded to 32A): the ATmega clamps CCEl to CCS on boot/factory reset
            // (`productConfigFromReference`), so forcing CCEl:32 on a 16/20/25A station would
            // rewrite EEPROM on every startup/init sequence. Retry with 5s cooldown until confirmed.
            if let Some(target_cc_el) = raw.ccs.filter(|&v| (8..=32).contains(&v)) {
                if raw.cc_el == Some(target_cc_el) {
                    cursor.last_cc_el_reset_attempt = None;
                } else if !usb.sniffer_mode
                    && usb.status == SerialStatus::UsbConnected
                    && usb.init_completed
                    && raw.cc_el.is_some_and(|v| v != target_cc_el)
                {
                    let should_retry = cursor
                        .last_cc_el_reset_attempt
                        .is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(5));
                    if should_retry {
                        logger::debug(
                            "SERIAL",
                            &format!(
                                "Side {}: CCEl={}A != CCS={}A → enforcing CCEl:{:02} (non-limiting EEPROM baseline)",
                                side,
                                raw.cc_el.unwrap_or(0),
                                target_cc_el,
                                target_cc_el
                            ),
                        );
                        if self
                            .serial_tx
                            .try_send(Command::SetCurrentLimit(target_cc_el as u8))
                            .is_ok()
                        {
                            cursor.last_cc_el_reset_attempt = Some(std::time::Instant::now());
                        }
                    }
                }
            }

            // Ensure functioning mode remains in FM:1/2 (Direct / Contact Conditioning);
            // exit unsupported modes (FM:4/5/6) when not actively charging, preserving CC.
            if matches!(raw.fm.as_deref(), Some("1") | Some("2")) {
                cursor.last_fm_reset_attempt = None;
            } else if self.force_fm1()
                && !usb.sniffer_mode
                && usb.status == SerialStatus::UsbConnected
                && usb.init_completed
                && matches!(raw.fm.as_deref(), Some("4") | Some("5") | Some("6"))
                && !matches!(
                    raw.state.as_deref(),
                    Some("D") | Some("E") | Some("G") | Some("H")
                )
            {
                let should_retry = cursor
                    .last_fm_reset_attempt
                    .is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(5));
                if should_retry {
                    logger::warn(
                        "SERIAL",
                        &format!(
                            "Side {}: Unsupported functioning mode FM:{} detected (expected FM:1/2) -> enforcing FM:1",
                            side,
                            raw.fm.as_deref().unwrap_or("?")
                        ),
                    );
                    if self
                        .serial_tx
                        .try_send(Command::SetFunctioningMode(FunctioningMode::DirectCharge))
                        .is_ok()
                    {
                        cursor.last_fm_reset_attempt = Some(std::time::Instant::now());
                        if let Some(cmd) =
                            build_restore_cc_command(raw, self.custom_firmware_enabled())
                        {
                            let _ = self.serial_tx.try_send(cmd);
                        }
                    }
                }
            }

            // Ensure RFID badge gating stays disabled (`RFIDE:0`) when `force_fm1` is enabled:
            // On stock Legrand firmware, booting from OCPP (`FM:6`) arms `RFIDE=1` in RAM and
            // switching back to `FM:1` does NOT clear it, leaving the board trapped in badge-wait
            // states (`State:K` / `State:O`). `RFIDENOK` is RAM-only (zero EEPROM wear) and
            // clears `RFIDInhibitUnlock`, releasing any cable held in `State:K` / `State:O`.
            let rfid_trapped_state = matches!(raw.state.as_deref(), Some("K") | Some("O"));
            if raw.rfide == Some(false) && !rfid_trapped_state {
                cursor.last_rfid_reset_attempt = None;
            } else if self.force_fm1()
                && !usb.sniffer_mode
                && usb.status == SerialStatus::UsbConnected
                && usb.init_completed
                && (raw.rfide == Some(true) || rfid_trapped_state)
            {
                let should_retry = cursor
                    .last_rfid_reset_attempt
                    .is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(5));
                if should_retry {
                    logger::warn(
                        "SERIAL",
                        &format!(
                            "Side {}: RFID gating active (RFIDE={:?}, State={}) -> enforcing RFIDENOK",
                            side,
                            raw.rfide,
                            raw.state.as_deref().unwrap_or("?")
                        ),
                    );
                    if self
                        .serial_tx
                        .try_send(Command::SetRfidEnabled(false))
                        .is_ok()
                    {
                        cursor.last_rfid_reset_attempt = Some(std::time::Instant::now());
                    }
                }
            }

            // Ensure external Modbus Energy Meter / DLM polling stays disabled (`ModbusEMA:0`,
            // `ModbusDLMA:0`) when `force_fm1` is enabled: `ModbusEMA:1` is persisted in EEPROM,
            // survives `FM:1`, and keeps hardware pin 10 (MUX) switched to RS485 instead of Linky TIC.
            let modbus_ema_active = raw.modbus_ema.as_deref() == Some("1");
            let modbus_dlma_active = raw.modbus_dlma.as_deref() == Some("1");
            if !modbus_ema_active && !modbus_dlma_active {
                cursor.last_modbus_reset_attempt = None;
            } else if self.force_fm1()
                && !usb.sniffer_mode
                && usb.status == SerialStatus::UsbConnected
                && usb.init_completed
                && !matches!(
                    raw.state.as_deref(),
                    Some("D") | Some("E") | Some("G") | Some("H")
                )
            {
                let should_retry = cursor
                    .last_modbus_reset_attempt
                    .is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(5));
                if should_retry {
                    logger::warn(
                        "SERIAL",
                        &format!(
                            "Side {}: Unsupported external Modbus meter/DLM enabled (ModbusEMA={:?}, ModbusDLMA={:?}) -> disabling to preserve Linky TIC",
                            side,
                            raw.modbus_ema.as_deref().unwrap_or("?"),
                            raw.modbus_dlma.as_deref().unwrap_or("?")
                        ),
                    );
                    let cmd = if modbus_ema_active {
                        // ModbusEMA:0 clears both ModbusEMA and ModbusDLMA in ATmega EEPROM
                        Command::SetModbusEnergyMeterEnabled(false)
                    } else {
                        Command::SetModbusDlmEnabled(false)
                    };
                    if self.serial_tx.try_send(cmd).is_ok() {
                        cursor.last_modbus_reset_attempt = Some(std::time::Instant::now());
                        // Re-apply FM:1/FM:2 after ModbusEMA:0 so the ATmega immediately flips
                        // the hardware Serial3 MUX (pin 10) back from RS485 to Linky TIC.
                        if modbus_ema_active {
                            let fm_rearm = match raw.fm.as_deref() {
                                Some("2") => Some(FunctioningMode::RemoteControl),
                                Some("1") => Some(FunctioningMode::DirectCharge),
                                _ => None,
                            };
                            if let Some(mode) = fm_rearm {
                                let _ = self.serial_tx.try_send(Command::SetFunctioningMode(mode));
                                if let Some(cc_cmd) =
                                    build_restore_cc_command(raw, self.custom_firmware_enabled())
                                {
                                    let _ = self.serial_tx.try_send(cc_cmd);
                                }
                            }
                        }
                    }
                }
            }

            // 4. High-level post-init checks (safe CAU? + TIC refresh/detection) after driver init completes
            if !usb.init_completed {
                cursor.auto_tic_triggered = false;
            } else if usb.init_completed && !cursor.auto_tic_triggered && !usb.sniffer_mode {
                cursor.auto_tic_triggered = true;
                should_run_post_init = true;
            }
        }

        // Sync custom firmware telemetry AFTER stock telemetry block so `TICInfo` is authoritative
        // over stock `TICTestB`/`TICTM` fields when custom firmware is active.
        crate::custom_ext::sync_custom_raw_state(self, &snap.atmega);

        if let Some((side, prev_state, new_state)) = state_transition {
            let status = self.to_connector_data().status;
            logger::log_with_level_side(
                "SERIAL",
                Some(side),
                logger::LogLevel::Info,
                &format!(
                    "State transition: {} → {} (Legrand: {}, IEC: {}, OCPP: {:?})",
                    prev_state, new_state, status.raw_code, status.iec, status.ocpp
                ),
            );
        }

        if should_run_post_init {
            run_post_init_checks(self, false);
        }

        if should_query_session_count {
            crate::custom_ext::on_session_started(self);
        }
    }

    /// Returns current active side number (1 or 2).
    pub fn side(&self) -> u8 {
        self.side.load(Ordering::Relaxed)
    }

    /// Sets the side number once discovered or reconfigured.
    pub fn set_side(&self, s: u8) {
        self.side.store(s, Ordering::Relaxed);
        self.driver.set_side(s);
    }

    /// Records the desired current setpoint (from TX `CC:XX`).
    pub fn set_desired_limit_amps(&self, amps: u32) {
        if let Ok(mut tel) = self.telemetry.lock() {
            tel.desired_limit_amps = Some(amps);
        }
    }

    /// Returns `true` if the station is operating in Sniffer mode (passive listen-only, zero TX).
    pub fn sniffer_mode(&self) -> bool {
        self.sniffer_mode.load(Ordering::Relaxed)
    }

    /// Enables or disables custom firmware detection/extensions (`[station] custom_firmware`).
    pub fn set_custom_firmware_enabled(&self, enabled: bool) {
        self.custom_firmware_enabled
            .store(enabled, Ordering::Relaxed);
        let sw = self
            .info
            .lock()
            .ok()
            .map(|i| i.software_version.clone())
            .unwrap_or_default();
        if !sw.is_empty() {
            let was_active = self.is_custom_firmware_active();
            let now_active = crate::custom_ext::handle_software_version(self, &sw);
            if !was_active && now_active && self.driver.get_usb_state().init_completed {
                crate::custom_ext::queue_custom_init_queries(self);
            }
        } else if !enabled {
            self.driver.set_allow_custom_firmware(false);
        }
    }

    pub fn custom_firmware_enabled(&self) -> bool {
        self.custom_firmware_enabled.load(Ordering::Relaxed)
    }

    pub fn is_custom_firmware_active(&self) -> bool {
        self.custom_firmware_enabled()
            && self
                .info
                .lock()
                .ok()
                .and_then(|i| i.custom_firmware_active)
                .unwrap_or(false)
    }

    /// Returns `true` when custom firmware is active and supports `SessionCount?` / `TotalEnergy?` (`V00.11.92+`).
    pub fn has_custom_eeprom_counters(&self) -> bool {
        self.is_custom_firmware_active()
            && self
                .info
                .lock()
                .ok()
                .and_then(|i| i.custom_spec.as_ref().map(|s| s.has_eeprom_counters))
                .unwrap_or(false)
    }

    /// Configures automatic startup monotonic sync of `lifetime_energy_wh` from ATmega EEPROM (`TotalEnergy?`).
    pub fn set_auto_sync_eeprom_energy(&self, enabled: bool) {
        self.auto_sync_eeprom_energy
            .store(enabled, Ordering::Relaxed);
    }

    /// Returns `true` if automatic startup EEPROM lifetime energy sync is enabled (default `true`).
    pub fn auto_sync_eeprom_energy(&self) -> bool {
        self.auto_sync_eeprom_energy.load(Ordering::Relaxed)
    }

    /// Configures the Linky TIC pull interval and refresh cache TTL in seconds (minimum `1`).
    pub fn set_tic_pull_interval_secs(&self, secs: u64) {
        self.tic_pull_interval_secs
            .store(secs.max(1), Ordering::Relaxed);
    }

    /// Returns the configured Linky TIC pull interval and refresh cache TTL in seconds (minimum `1`).
    pub fn tic_pull_interval_secs(&self) -> u64 {
        self.tic_pull_interval_secs.load(Ordering::Relaxed).max(1)
    }

    /// Configures automatic `FM:1` enforcement when unsupported modes (`FM:4/5/6`) are detected.
    pub fn set_force_fm1(&self, enabled: bool) {
        self.force_fm1.store(enabled, Ordering::Relaxed);
    }

    /// Returns `true` if automatic `FM:1` enforcement is enabled (default `true`).
    pub fn force_fm1(&self) -> bool {
        self.force_fm1.load(Ordering::Relaxed)
    }

    /// Configures automatic voltage updates from fresh Linky TIC `URMS1..3` telemetry.
    pub fn set_auto_voltage_from_tic(&self, enabled: bool) {
        self.auto_voltage_from_tic.store(enabled, Ordering::Relaxed);
        if let Ok(mut tel) = self.telemetry.lock() {
            tel.auto_voltage_from_tic = enabled;
            tel.evaluate_voltage();
            tel.recalculate_charging_power();
        }
    }

    /// Returns `true` if automatic TIC `URMS1..3` voltage usage is enabled (default `true`).
    pub fn auto_voltage_from_tic(&self) -> bool {
        self.auto_voltage_from_tic.load(Ordering::Relaxed)
    }

    /// Configures the mapping from station phases `[L1, L2, L3]` to Linky TIC phases `URMS1..3`.
    pub fn set_tic_phase_order(&self, order: [u8; 3]) {
        self.tic_phase_order
            .store(pack_phase_order(order), Ordering::Relaxed);
        if let Ok(mut tel) = self.telemetry.lock() {
            tel.tic_phase_order = order;
        }
    }

    /// Returns the configured mapping from station phases `[L1, L2, L3]` to Linky TIC phases `URMS1..3`.
    pub fn tic_phase_order(&self) -> [u8; 3] {
        unpack_phase_order(self.tic_phase_order.load(Ordering::Relaxed))
    }

    /// Returns `true` if an active TIC interface has been detected (baudrate `"1200"` or `"9600"`).
    pub fn is_tic_active(&self) -> bool {
        self.sync_from_driver();
        if let Ok(tel) = self.telemetry.lock() {
            if matches!(tel.tic_mode.as_str(), "1200" | "9600") {
                return true;
            }
        }
        self.driver
            .get_snapshot()
            .atmega
            .tic_test_b
            .as_deref()
            .is_some_and(|b| !b.is_empty() && b != "0")
    }

    /// Configures the `local_override` disable lock duration in seconds (`-1`, `0`, or `> 0`).
    pub fn set_local_override_disable_lock_secs(&self, secs: i64) {
        self.local_override_disable_lock_secs
            .store(secs, Ordering::Relaxed);
    }

    /// Checks whether an external `disable` command should be ignored due to `local_override`.
    /// Returns `Some(-1)` if locked for the whole charge, `Some(remaining_secs)` if within the
    /// grace period, or `None` if `disable` is allowed.
    pub fn is_disable_locked_by_local_override(&self) -> Option<i64> {
        self.sync_from_driver();
        let lock_secs = self
            .local_override_disable_lock_secs
            .load(Ordering::Relaxed);
        if lock_secs == 0 {
            return None;
        }
        let tel = self.telemetry.lock().unwrap_or_else(|e| e.into_inner());
        if !tel.local_override {
            return None;
        }
        if lock_secs < 0 {
            return Some(-1);
        }
        if let Some(started_at) = tel.local_override_started_at {
            let elapsed = started_at.elapsed().as_secs() as i64;
            if elapsed < lock_secs {
                return Some(lock_secs - elapsed);
            }
        }
        None
    }

    /// Clears `local_override` when an authorized software `disable` is executed.
    pub fn clear_local_override(&self) {
        let current_em = self.driver.get_raw_state().em;
        let cleared_em = greenup_driver::raw_state::clear_em_derogation_bit(current_em.as_deref());
        if current_em.as_deref() != Some(cleared_em.as_str()) {
            self.driver.update_raw(|raw| {
                raw.em = Some(cleared_em);
            });
        }
        if let Ok(mut tel) = self.telemetry.lock() {
            tel.em_mask = Some(greenup_driver::raw_state::clear_em_derogation_bit(
                tel.em_mask.as_deref(),
            ));
            tel.local_override = false;
            tel.local_override_started_at = None;
            tel.update_charge_status();
        }
    }

    /// Returns true if the USB serial link is active and actively communicating with the ATmega.
    pub fn is_serial_connected(&self) -> bool {
        self.sync_from_driver();
        self.telemetry
            .lock()
            .map(|t| t.serial.status == SerialStatus::UsbConnected)
            .unwrap_or(false)
    }

    /// Updates (or restores) the cumulative lifetime energy counter (in Wh) in RAM and on disk.
    ///
    /// Locks `self.cursor` before `self.telemetry` to match `apply_driver_snapshot` lock ordering.
    /// Rejects decreases unless `force` is `true` so accidental rollbacks or stale retained MQTT
    /// messages cannot corrupt `total_increasing` counters in Home Assistant or EVCC.
    pub fn set_lifetime_energy_wh(
        &self,
        new_wh: f64,
        force: bool,
    ) -> Result<LifetimeEnergyUpdate, LifetimeEnergyError> {
        if !new_wh.is_finite() || !(0.0..=MAX_LIFETIME_ENERGY_WH).contains(&new_wh) {
            return Err(LifetimeEnergyError::InvalidValue);
        }

        let mut cursor = self.cursor.lock().unwrap_or_else(|e| e.into_inner());
        let mut tel = self.telemetry.lock().unwrap_or_else(|e| e.into_inner());

        let previous_wh = tel.lifetime_energy_wh;
        if new_wh < previous_wh && !force {
            return Err(LifetimeEnergyError::DecreaseRejected {
                current_wh: previous_wh,
                requested_wh: new_wh,
            });
        }

        tel.lifetime_energy_wh = new_wh;
        let persisted = self
            .sessions
            .set_lifetime_energy_wh(self.side(), new_wh, force);
        cursor.last_lifetime_energy_persisted_wh = new_wh;
        cursor.last_lifetime_energy_persisted_at = Some(std::time::Instant::now());

        Ok(LifetimeEnergyUpdate {
            previous_wh,
            new_wh,
            persisted,
        })
    }

    /// Converts the current charge point state into a standardized ConnectorData representation.
    pub fn to_connector_data(&self) -> ConnectorData {
        self.sync_from_driver();
        let info = self.info.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let tel = {
            let mut t = self.telemetry.lock().unwrap_or_else(|e| e.into_inner());
            t.evaluate_voltage();
            t.clone()
        };
        tel.to_connector_data(&info)
    }
}

/// Upper safety bound for manual lifetime energy restoration/calibration (10,000,000 kWh).
pub const MAX_LIFETIME_ENERGY_WH: f64 = 10_000_000_000.0;

/// Result of a successful [`AppState::set_lifetime_energy_wh`] update.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LifetimeEnergyUpdate {
    pub previous_wh: f64,
    pub new_wh: f64,
    pub persisted: bool,
}

/// Validation or monotonicity error returned by [`AppState::set_lifetime_energy_wh`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LifetimeEnergyError {
    InvalidValue,
    DecreaseRejected { current_wh: f64, requested_wh: f64 },
}

pub type SharedState = Arc<AppState>;
