//! MQTT 3.1.1 client service for Green'up Link (`rumqttc`).
//!
//! Features:
//! - Autonomous async MQTT client connecting to an external broker (e.g. Mosquitto, Home Assistant).
//! - Automatic reconnection and Last Will & Testament (`<base_topic>/availability` -> `"offline"`).
//! - Shared authentication using `http.api_token` as MQTT password and configurable username.
//! - Atomic unitary scalar topics (`<base_topic>/...`) published with Report-by-Exception and periodic 60s refresh.
//! - Home Assistant MQTT Auto-Discovery payloads published to `homeassistant/<component>/greenup_<serial>/.../config`.
//! - Incoming command topics (`.../set`) for remote charging control, current limits, and external grid voltage injection.
//! - Strict sniffer mode protection (rejects all hardware TX commands when `sniffer_mode = true`).

mod client;
mod commands;
mod discovery_ha;
mod publisher;
#[cfg(test)]
mod tests;

pub use client::spawn_mqtt_service;
pub use commands::parse_command_topic;
pub use discovery_ha::generate_ha_discovery_payloads;
pub use publisher::{generate_telemetry_topics, generate_telemetry_topics_with_sessions};

/// Parsed incoming MQTT command.
#[derive(Debug, PartialEq)]
pub enum MqttCommand {
    SetCharge {
        side: u8,
        action: String,
    },
    SetCurrentLimit {
        side: u8,
        amps: f64,
    },
    SetVoltage {
        side: Option<u8>,
        phases: [Option<f32>; 3],
        ttl_seconds: Option<u64>,
    },
    SetTicMode {
        side: u8,
        mode: String,
    },
    PullTicInfo {
        side: u8,
    },
    SetLifetimeEnergy {
        side: u8,
        energy_wh: f64,
        force: bool,
    },
}

/// Parses a broker string (e.g. `"127.0.0.1:1883"` or `"homeassistant.local"`) into host and port.
pub fn parse_broker_address(broker: &str) -> (String, u16) {
    let trimmed = broker.trim();
    if let Some((host, port_str)) = trimmed.split_once(':') {
        let port = port_str.parse::<u16>().unwrap_or(1883);
        (host.trim().to_string(), port)
    } else {
        (trimmed.to_string(), 1883)
    }
}

/// Resolves MQTT credentials using configured username and password (with fallback to `http.api_token`).
pub fn resolve_credentials(
    config_user: Option<&str>,
    config_pass: Option<&str>,
    api_token: Option<&str>,
) -> Option<(String, String)> {
    let pass = config_pass
        .or(api_token)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let user = config_user.map(str::trim).filter(|s| !s.is_empty());

    match (user, pass) {
        (Some(u), Some(p)) => Some((u.to_string(), p.to_string())),
        (None, Some(p)) => Some(("greenup-link".to_string(), p.to_string())),
        (Some(u), None) => Some((u.to_string(), String::new())),
        (None, None) => None,
    }
}

/// Sanitizes an identifier for safe use in MQTT topics and Home Assistant entity IDs.
pub fn sanitize_identifier(s: &str) -> String {
    let sanitized: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = sanitized.trim_matches('_');
    if trimmed.is_empty() {
        "station".to_string()
    } else {
        trimmed.to_string()
    }
}
