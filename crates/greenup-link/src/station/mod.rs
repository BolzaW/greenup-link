//! High-level station supervisor and state interpreter (`AppState` & `StationManager`).
//!
//! Responsibilities:
//! - Subscribing to `greenup-driver`'s [`DriverSnapshot`] via `tokio::sync::watch`.
//! - Translating low-level [`AtmegaRawState`] and [`UsbLinkState`] into high-level [`Telemetry`],
//!   [`BoardInfo`], [`ConnectorData`], and [`StationSnapshot`].
//! - Resolving [`HardwareCapabilities`] from the Legrand commercial reference (`hardware_specs`).
//! - Requesting the discovery and initialization of the 2nd USB port from `greenup-driver`
//!   when a dual-socket reference (`charging_points == 2`) is identified.
//! - Checking hardware TIC eligibility (`has_tic && state == "A"`) and triggering TIC detection on the driver.
//! - Managing power/energy integration and driving [`crate::session`] CSV/TXT recording.

mod control;
mod init;
mod manager;
mod state;
#[cfg(test)]
mod tests;

pub use crate::telemetry::{
    BoardInfo, ConnectorData, OcppChargePointStatus, SerialConnection, SerialStatus, StationData,
    StationSnapshot, Telemetry,
};
pub use control::{execute_charge_action, ChargeAction, ChargeActionOutcome};
pub use init::{
    check_tic_eligibility, run_post_init_checks, start_tic_detection, trigger_init_sequence,
};
pub use manager::{compute_board_code, SharedStation, StationManager};
pub use state::{
    AppState, LifetimeEnergyError, LifetimeEnergyUpdate, SharedState, MAX_LIFETIME_ENERGY_WH,
};
