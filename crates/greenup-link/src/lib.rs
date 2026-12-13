//! Green'Up Link library crate.
//!
//! Exposes the core telemetry, station orchestration, serial session recording,
//! HTTP/SSE API, authentication, MQTT integration, and custom-firmware modules
//! for the `greenup-link` binary and end-to-end integration tests.

pub mod api;
pub mod auth;
pub mod config;
pub mod custom_ext;
pub mod hardware_specs;
pub mod mqtt;
pub mod session;
pub mod station;
pub mod telemetry;
pub mod update;
