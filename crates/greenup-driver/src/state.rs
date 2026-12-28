//! Low-level driver state container (`DriverHandle`) managing a single USB serial port
//! and broadcasting [`DriverSnapshot`] updates over a `tokio::sync::watch` channel.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering},
};
use tokio::sync::{mpsc, watch};

pub use crate::raw_state::{AtmegaRawState, DriverSnapshot, SerialStatus, UsbLinkState};

#[derive(Default, Debug, Clone)]
pub struct TicDetectionState {
    pub is_active: bool,
    pub zero_count: u32,
}

/// Per-port baseline state for serial RX log deduplication (`CCI:`, `CC:`, `CPh:`).
#[derive(Default, Debug, Clone)]
pub struct SerialLogFilters {
    pub last_cci: Option<f32>,
    pub last_cc: Option<u32>,
    pub last_cph: Option<String>,
}

impl SerialLogFilters {
    pub fn reset(&mut self) {
        self.last_cci = None;
        self.last_cc = None;
        self.last_cph = None;
    }
}

/// Low-level handle to a single ATmega2560 USB serial connection.
///
/// Holds only raw ATmega registers ([`AtmegaRawState`]) and USB link status ([`UsbLinkState`]),
/// and notifies upper layers on every modification via a `tokio::sync::watch` channel.
pub struct DriverHandle {
    /// Physical charge point side (`1` or `2`).
    pub side: AtomicU8,
    /// Passive UART listen-only mode (`true` = Sniffer mode, zero TX commands).
    pub sniffer_mode: AtomicBool,
    /// Safety interlock: must be `true` (and firmware validated as custom `V00.X.X`)
    /// before any `Command::Custom(...)` is transmitted over UART.
    pub allow_custom_firmware: AtomicBool,
    /// Versioned custom-firmware capability bitmask (`greenup_protocol::custom::caps::*`).
    /// `0` when custom firmware is disabled or on stock `V01.X.X` boards.
    pub allowed_custom_caps: AtomicU32,
    /// Monotonic sequence counter incremented on every state change.
    pub seq: AtomicU64,
    /// Raw ATmega2560 registers reported over serial.
    pub raw: Mutex<AtmegaRawState>,
    /// Physical USB serial link status and counters.
    pub usb: Mutex<UsbLinkState>,
    /// Internal state for the `TICTM:1` / `TICTM:0` baudrate detection sequence.
    pub tic_detection: Mutex<TicDetectionState>,
    /// Per-port log deduplication filters (`CCI:`, `CC:`, `CPh:`).
    pub log_filters: Mutex<SerialLogFilters>,
    /// Channel used to send TX commands to the serial worker thread.
    pub serial_tx: mpsc::Sender<greenup_protocol::Command>,
    /// Optional shutdown signal (used by tests / managed clean stops to exit supervisor loop).
    shutdown_requested: AtomicBool,
    /// Set to `true` once the serial supervisor thread exits cleanly.
    shutdown_complete: AtomicBool,
    /// Watch sender broadcasting a [`DriverSnapshot`] on every state update.
    watch_tx: watch::Sender<DriverSnapshot>,
    /// Watch receiver template cloned by subscribers.
    watch_rx: watch::Receiver<DriverSnapshot>,
}

impl DriverHandle {
    pub fn new(serial_tx: mpsc::Sender<greenup_protocol::Command>) -> Self {
        Self::new_with_side(1, serial_tx)
    }

    pub fn new_with_side(side: u8, serial_tx: mpsc::Sender<greenup_protocol::Command>) -> Self {
        Self::new_with_side_and_sniffer(side, false, serial_tx)
    }

    pub fn new_with_side_and_sniffer(
        side: u8,
        sniffer_mode: bool,
        serial_tx: mpsc::Sender<greenup_protocol::Command>,
    ) -> Self {
        let raw = AtmegaRawState {
            side: Some(side),
            ..Default::default()
        };

        let usb = UsbLinkState {
            sniffer_mode,
            ..Default::default()
        };

        let initial_snap = DriverSnapshot {
            seq: 0,
            atmega: raw.clone(),
            usb: usb.clone(),
        };
        let (watch_tx, watch_rx) = watch::channel(initial_snap);

        Self {
            side: AtomicU8::new(side),
            sniffer_mode: AtomicBool::new(sniffer_mode),
            allow_custom_firmware: AtomicBool::new(false),
            allowed_custom_caps: AtomicU32::new(0),
            seq: AtomicU64::new(0),
            raw: Mutex::new(raw),
            usb: Mutex::new(usb),
            tic_detection: Mutex::new(TicDetectionState::default()),
            log_filters: Mutex::new(SerialLogFilters::default()),
            serial_tx,
            shutdown_requested: AtomicBool::new(false),
            shutdown_complete: AtomicBool::new(false),
            watch_tx,
            watch_rx,
        }
    }

    /// Returns the active side number (`1` or `2`).
    pub fn side(&self) -> u8 {
        self.side.load(Ordering::Relaxed)
    }

    /// Updates the side number once discovered from `Side:`.
    pub fn set_side(&self, s: u8) {
        self.side.store(s, Ordering::Relaxed);
        self.update_raw(|raw| {
            raw.side = Some(s);
        });
    }

    /// Returns `true` if the driver is configured in Sniffer mode (passive listen-only, zero TX).
    pub fn sniffer_mode(&self) -> bool {
        self.sniffer_mode.load(Ordering::Relaxed)
    }

    /// Enables or disables transmission of `Command::Custom(...)` frames on this port.
    /// Prefer [`Self::set_allowed_custom_caps`] to enforce per-version custom capabilities.
    pub fn set_allow_custom_firmware(&self, allow: bool) {
        self.allow_custom_firmware.store(allow, Ordering::Relaxed);
        if allow {
            let _ = self.allowed_custom_caps.compare_exchange(
                0,
                greenup_protocol::custom::caps::V00_11_90,
                Ordering::Relaxed,
                Ordering::Relaxed,
            );
        } else {
            self.allowed_custom_caps.store(0, Ordering::Relaxed);
        }
    }

    /// Sets the exact custom-firmware capability bitmask permitted on this port.
    /// Passing `0` disarms all custom firmware commands.
    pub fn set_allowed_custom_caps(&self, mask: u32) {
        self.allowed_custom_caps.store(mask, Ordering::Relaxed);
        self.allow_custom_firmware
            .store(mask != 0, Ordering::Relaxed);
    }

    /// Returns the active custom-firmware capability bitmask (`0` when disabled or stock).
    pub fn allowed_custom_caps(&self) -> u32 {
        self.allowed_custom_caps.load(Ordering::Relaxed)
    }

    /// Returns `true` if any custom firmware commands are permitted on this port.
    pub fn allows_custom_firmware(&self) -> bool {
        self.allow_custom_firmware.load(Ordering::Relaxed)
            && self.allowed_custom_caps.load(Ordering::Relaxed) != 0
    }

    /// Returns `true` if the specific [`greenup_protocol::custom::CustomCommand`] is permitted
    /// by the detected custom firmware's capability mask on this port.
    pub fn allows_custom_command(&self, cmd: &greenup_protocol::custom::CustomCommand) -> bool {
        self.allow_custom_firmware.load(Ordering::Relaxed)
            && (self.allowed_custom_caps.load(Ordering::Relaxed) & cmd.required_capability()) != 0
    }

    /// Requests clean termination of the serial supervisor loop for this driver handle.
    pub fn request_shutdown(&self) {
        self.shutdown_requested.store(true, Ordering::SeqCst);
    }

    /// Returns `true` if shutdown was requested on this driver handle.
    pub fn is_shutdown(&self) -> bool {
        self.shutdown_requested.load(Ordering::Relaxed)
    }

    /// Marks the serial supervisor loop as exited.
    pub(crate) fn mark_shutdown_complete(&self) {
        self.shutdown_complete.store(true, Ordering::SeqCst);
    }

    /// Returns `true` once the serial supervisor loop has terminated and closed the port.
    pub fn is_shutdown_complete(&self) -> bool {
        self.shutdown_complete.load(Ordering::Acquire)
    }

    /// Resets per-port serial RX log deduplication filters.
    pub fn reset_log_filters(&self) {
        if let Ok(mut f) = self.log_filters.lock() {
            f.reset();
        }
    }

    /// Returns `true` if the USB serial link is actively communicating with the ATmega.
    pub fn is_serial_connected(&self) -> bool {
        self.usb
            .lock()
            .map(|u| u.status == SerialStatus::UsbConnected)
            .unwrap_or(false)
    }

    /// Returns a clone of the current [`AtmegaRawState`].
    pub fn get_raw_state(&self) -> AtmegaRawState {
        self.raw.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Returns a clone of the current [`UsbLinkState`].
    pub fn get_usb_state(&self) -> UsbLinkState {
        self.usb.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Returns a clone of the latest combined [`DriverSnapshot`].
    pub fn get_snapshot(&self) -> DriverSnapshot {
        self.watch_rx.borrow().clone()
    }

    /// Returns the current [`DriverSnapshot`] serialized as a `serde_json::Value`.
    pub fn get_snapshot_json(&self) -> serde_json::Value {
        self.get_snapshot().to_json()
    }

    /// Subscribes to real-time [`DriverSnapshot`] updates via a `tokio::sync::watch::Receiver`.
    pub fn subscribe(&self) -> watch::Receiver<DriverSnapshot> {
        self.watch_rx.clone()
    }

    /// Mutates [`AtmegaRawState`] and immediately broadcasts the new [`DriverSnapshot`].
    /// Returns the value returned by closure `f`.
    pub fn update_raw<F, R>(&self, f: F) -> R
    where
        F: FnOnce(&mut AtmegaRawState) -> R,
    {
        let res = {
            let mut raw_guard = self.raw.lock().unwrap_or_else(|e| e.into_inner());
            f(&mut raw_guard)
        };
        self.publish_snapshot();
        res
    }

    /// Mutates [`UsbLinkState`] and immediately broadcasts the new [`DriverSnapshot`].
    pub fn update_usb<F>(&self, f: F)
    where
        F: FnOnce(&mut UsbLinkState),
    {
        {
            let mut usb_guard = self.usb.lock().unwrap_or_else(|e| e.into_inner());
            f(&mut usb_guard);
        }
        self.publish_snapshot();
    }

    /// Mutates both [`AtmegaRawState`] and [`UsbLinkState`] atomically and broadcasts a single [`DriverSnapshot`].
    pub fn update_both<F>(&self, f: F)
    where
        F: FnOnce(&mut AtmegaRawState, &mut UsbLinkState),
    {
        {
            let mut raw_guard = self.raw.lock().unwrap_or_else(|e| e.into_inner());
            let mut usb_guard = self.usb.lock().unwrap_or_else(|e| e.into_inner());
            f(&mut raw_guard, &mut usb_guard);
        }
        self.publish_snapshot();
    }

    /// Publishes the current `raw` and `usb` states to all `watch` subscribers.
    pub fn publish_snapshot(&self) {
        let raw_clone = self.raw.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let usb_clone = self.usb.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let next_seq = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
        let snap = DriverSnapshot {
            seq: next_seq,
            atmega: raw_clone,
            usb: usb_clone,
        };
        let _ = self.watch_tx.send_replace(snap);
    }

    /// Queues a command to be transmitted over the serial link.
    pub async fn send_command(
        &self,
        cmd: greenup_protocol::Command,
    ) -> Result<(), mpsc::error::SendError<greenup_protocol::Command>> {
        self.serial_tx.send(cmd).await
    }

    /// Attempts to queue a command without awaiting.
    pub fn try_send_command(
        &self,
        cmd: greenup_protocol::Command,
    ) -> Result<(), mpsc::error::TrySendError<greenup_protocol::Command>> {
        self.serial_tx.try_send(cmd)
    }
}

pub type SharedDriver = Arc<DriverHandle>;

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_driver_handle_watch_notifications() {
        let (tx, _rx) = mpsc::channel(8);
        let driver = Arc::new(DriverHandle::new_with_side_and_sniffer(1, false, tx));
        let mut sub = driver.subscribe();

        assert_eq!(sub.borrow().seq, 0);
        assert!(!driver.sniffer_mode());
        assert!(!sub.borrow().usb.sniffer_mode);

        driver.update_raw(|raw| {
            raw.reference = Some("058001".to_string());
            raw.state = Some("A".to_string());
        });

        sub.changed().await.unwrap();
        let snap = sub.borrow().clone();
        assert_eq!(snap.seq, 1);
        assert_eq!(snap.atmega.reference.as_deref(), Some("058001"));
        assert_eq!(snap.atmega.state.as_deref(), Some("A"));
    }

    #[test]
    fn test_driver_handle_custom_capability_gating() {
        use greenup_protocol::custom::{CustomCommand, caps};

        let (tx, _rx) = mpsc::channel(8);
        let driver = DriverHandle::new_with_side_and_sniffer(1, false, tx);

        // Default: stock / disabled -> all custom commands blocked
        assert!(!driver.allows_custom_firmware());
        assert_eq!(driver.allowed_custom_caps(), 0);
        assert!(!driver.allows_custom_command(&CustomCommand::GetAbout));
        assert!(!driver.allows_custom_command(&CustomCommand::GetTicInfo));
        assert!(!driver.allows_custom_command(&CustomCommand::GetSessionCount));
        assert!(!driver.allows_custom_command(&CustomCommand::GetTotalEnergy));

        // V00.11.91 mask: allows About/TIC, blocks V00.11.92 EEPROM counters
        driver.set_allowed_custom_caps(caps::V00_11_91);
        assert!(driver.allows_custom_firmware());
        assert!(driver.allows_custom_command(&CustomCommand::GetAbout));
        assert!(driver.allows_custom_command(&CustomCommand::GetTicMode));
        assert!(driver.allows_custom_command(&CustomCommand::GetTicInfo));
        assert!(!driver.allows_custom_command(&CustomCommand::GetSessionCount));
        assert!(!driver.allows_custom_command(&CustomCommand::GetTotalEnergy));

        // V00.11.92 mask: allows everything including EEPROM counters
        driver.set_allowed_custom_caps(caps::V00_11_92);
        assert!(driver.allows_custom_command(&CustomCommand::GetSessionCount));
        assert!(driver.allows_custom_command(&CustomCommand::GetTotalEnergy));

        // Disarming with 0 blocks everything again
        driver.set_allowed_custom_caps(0);
        assert!(!driver.allows_custom_firmware());
        assert!(!driver.allows_custom_command(&CustomCommand::GetAbout));
        assert!(!driver.allows_custom_command(&CustomCommand::GetSessionCount));
    }
}
