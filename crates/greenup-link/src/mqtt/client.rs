use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::time::sleep;

use greenup_driver::logger;
use rumqttc::{AsyncClient, Event, LastWill, MqttOptions, Packet, QoS};

use super::commands::{handle_mqtt_command, parse_command_topic};
use super::discovery_ha::{generate_ha_discovery_payloads, generate_ha_discovery_removals};
use super::publisher::generate_telemetry_topics_with_sessions;
use super::{parse_broker_address, resolve_credentials, sanitize_identifier, MqttCommand};
use crate::config::MqttConfig;
use crate::station::SharedStation;

/// Spawns the autonomous background MQTT service.
pub fn spawn_mqtt_service(station: SharedStation, config: MqttConfig, api_token: Option<String>) {
    tokio::spawn(async move {
        run_mqtt_loop(station, config, api_token).await;
    });
}

/// Main MQTT client loop.
async fn run_mqtt_loop(station: SharedStation, config: MqttConfig, api_token: Option<String>) {
    let (host, port) = parse_broker_address(&config.broker);
    let base_topic = config.base_topic.trim_matches('/').to_string();
    let credentials = resolve_credentials(
        config.username.as_deref(),
        config.password.as_deref(),
        api_token.as_deref(),
    );

    let client_id = format!("greenup-link-{}", std::process::id());
    let mut mqttoptions = MqttOptions::new(&client_id, &host, port);
    mqttoptions.set_keep_alive(Duration::from_secs(15));
    mqttoptions.set_clean_session(true);

    let availability_topic = format!("{}/availability", base_topic);
    let will = LastWill::new(
        availability_topic.clone(),
        "offline",
        QoS::AtLeastOnce,
        true,
    );
    mqttoptions.set_last_will(will);

    if let Some((ref user, ref pass)) = credentials {
        mqttoptions.set_credentials(user, pass);
        logger::log(
            "MQTT",
            &format!(
                "Authenticating to MQTT broker '{}:{}' as user '{}'",
                host, port, user
            ),
        );
    } else {
        logger::log(
            "MQTT",
            &format!("Connecting to MQTT broker '{}:{}' (anonymous)", host, port),
        );
    }

    let (client, mut eventloop) = AsyncClient::new(mqttoptions, 256);

    let is_connected = Arc::new(AtomicBool::new(false));
    let is_connected_el = is_connected.clone();
    let client_el = client.clone();
    let base_topic_el = base_topic.clone();
    let availability_topic_el = availability_topic.clone();
    let station_el = station.clone();
    let host_el = host.clone();
    let (reconnect_tx, mut reconnect_rx) = tokio::sync::mpsc::channel::<()>(4);

    // Dedicated asynchronous task running the MQTT event loop (network I/O, incoming packets & keepalives).
    // Decoupled from the telemetry publisher task so outbound publishes never deadlock internal channels.
    tokio::spawn(async move {
        loop {
            match eventloop.poll().await {
                Ok(Event::Incoming(Packet::ConnAck(_ack))) => {
                    let was_connected = is_connected_el.swap(true, Ordering::SeqCst);
                    if !was_connected {
                        logger::log(
                            "MQTT",
                            &format!("Connected to MQTT broker '{}:{}'", host_el, port),
                        );
                    }

                    // Publish availability: online
                    let _ = client_el
                        .publish(&availability_topic_el, QoS::AtLeastOnce, true, "online")
                        .await;

                    // Subscribe to incoming command topics
                    let cmd_patterns = [
                        format!("{}/connector/+/control/charge/set", base_topic_el),
                        format!("{}/connector/+/control/setpoint_amps/set", base_topic_el),
                        format!("{}/station/voltage/set", base_topic_el),
                        format!("{}/station/voltage_l1/set", base_topic_el),
                        format!("{}/station/voltage_l2/set", base_topic_el),
                        format!("{}/station/voltage_l3/set", base_topic_el),
                        format!("{}/connector/+/meter/voltage_v/set", base_topic_el),
                        format!("{}/connector/+/meter/voltage_l1_v/set", base_topic_el),
                        format!("{}/connector/+/meter/voltage_l2_v/set", base_topic_el),
                        format!("{}/connector/+/meter/voltage_l3_v/set", base_topic_el),
                        format!(
                            "{}/connector/+/meter/lifetime_energy_kwh/set",
                            base_topic_el
                        ),
                        format!("{}/connector/+/meter/lifetime_energy_wh/set", base_topic_el),
                        format!("{}/connector/+/grid/operating_mode/set", base_topic_el),
                        format!("{}/connector/+/grid/tic/pull/set", base_topic_el),
                    ];
                    for pattern in &cmd_patterns {
                        if let Err(e) = client_el.subscribe(pattern, QoS::AtLeastOnce).await {
                            logger::warn(
                                "MQTT",
                                &format!("Failed to subscribe to '{}': {}", pattern, e),
                            );
                        }
                    }

                    let _ = reconnect_tx.try_send(());
                }
                Ok(Event::Incoming(Packet::Publish(publish))) => {
                    let topic = &publish.topic;
                    let payload_str = String::from_utf8_lossy(&publish.payload);
                    let cmd = parse_command_topic(&base_topic_el, topic, &payload_str);

                    if matches!(cmd, Some(MqttCommand::SetVoltage { .. })) {
                        logger::trace(
                            "MQTT",
                            &format!("Incoming message on '{}': {}", topic, payload_str.trim()),
                        );
                    } else {
                        logger::debug(
                            "MQTT",
                            &format!("Incoming message on '{}': {}", topic, payload_str.trim()),
                        );
                    }

                    if let Some(cmd) = cmd {
                        handle_mqtt_command(&station_el, cmd).await;
                    }
                }
                Ok(Event::Incoming(Packet::Disconnect)) => {
                    is_connected_el.store(false, Ordering::SeqCst);
                    logger::warn("MQTT", "Disconnected from MQTT broker");
                }
                Err(e) => {
                    let was_connected = is_connected_el.swap(false, Ordering::SeqCst);
                    if was_connected {
                        logger::warn(
                            "MQTT",
                            &format!("MQTT connection error: {}. Reconnecting...", e),
                        );
                    }
                    sleep(Duration::from_secs(2)).await;
                }
                _ => {}
            }
        }
    });

    let mut last_published_topics: HashMap<String, String> = HashMap::new();
    let mut last_periodic_refresh = Instant::now();
    let mut last_ha_discovery_serial: Option<String> = None;
    let mut last_ha_discovery_custom_active: Option<bool> = None;
    let mut known_ha_discovery_tic_keys: BTreeSet<String> = BTreeSet::new();
    let mut last_ha_discovery_session_connectors: Vec<u8> = Vec::new();

    // Periodic telemetry and Home Assistant discovery evaluation ticker
    let mut poll_interval = tokio::time::interval(Duration::from_millis(500));

    loop {
        poll_interval.tick().await;

        if reconnect_rx.try_recv().is_ok() {
            last_published_topics.clear();
            last_ha_discovery_serial = None;
            last_ha_discovery_custom_active = None;
            known_ha_discovery_tic_keys.clear();
            last_ha_discovery_session_connectors.clear();
            last_periodic_refresh = Instant::now();
        }

        if !is_connected.load(Ordering::SeqCst) {
            continue;
        }

        let snapshot = station.snapshot();

        // 1. Home Assistant Auto-Discovery
        if config.ha_discovery {
            let station_id_raw = if !snapshot.station.serial_number.is_empty() {
                snapshot.station.serial_number.as_str()
            } else if station.is_init_completed() && !snapshot.station.model.is_empty() {
                snapshot.station.model.as_str()
            } else {
                ""
            };

            // Only publish discovery once hardware metadata has been identified from ATmega
            if !station_id_raw.is_empty() {
                let clean_serial = sanitize_identifier(station_id_raw);

                let mut new_tic_key_seen = false;
                for c in &snapshot.connectors {
                    if let Some(ref t) = c.grid.telemetry {
                        for k in t.fields.keys() {
                            if known_ha_discovery_tic_keys.insert(format!("{}:{}", c.id, k)) {
                                new_tic_key_seen = true;
                            }
                        }
                    }
                }
                let current_session_connectors: Vec<u8> = snapshot
                    .connectors
                    .iter()
                    .filter(|c| c.meter.lifetime_sessions.is_some())
                    .map(|c| c.id)
                    .collect();

                let current_custom_active = snapshot.station.custom_firmware_active == Some(true);

                if last_ha_discovery_serial.as_deref() != Some(&clean_serial)
                    || last_ha_discovery_custom_active != Some(current_custom_active)
                    || new_tic_key_seen
                    || current_session_connectors != last_ha_discovery_session_connectors
                {
                    logger::log(
                        "MQTT",
                        &format!(
                            "Publishing Home Assistant MQTT Discovery entities for station '{}'",
                            clean_serial
                        ),
                    );
                    let discovery_payloads = generate_ha_discovery_payloads(&base_topic, &snapshot);
                    for (topic, payload) in discovery_payloads {
                        if let Err(e) = client
                            .publish(&topic, QoS::AtLeastOnce, true, payload.into_bytes())
                            .await
                        {
                            logger::warn(
                                "MQTT",
                                &format!("Failed to publish discovery topic '{}': {}", topic, e),
                            );
                        }
                    }
                    for remove_topic in
                        generate_ha_discovery_removals(&snapshot, &known_ha_discovery_tic_keys)
                    {
                        let _ = client
                            .publish(&remove_topic, QoS::AtLeastOnce, true, Vec::new())
                            .await;
                    }
                    if !current_custom_active {
                        known_ha_discovery_tic_keys.clear();
                    }
                    last_ha_discovery_serial = Some(clean_serial);
                    last_ha_discovery_custom_active = Some(current_custom_active);
                    last_ha_discovery_session_connectors = current_session_connectors;
                }
            }
        }

        // 2. Periodic telemetry evaluation (Report-by-Exception + 60s full refresh)
        let now = Instant::now();
        let force_refresh = now.duration_since(last_periodic_refresh) >= Duration::from_secs(60);
        if force_refresh {
            last_periodic_refresh = now;
        }

        let topics =
            generate_telemetry_topics_with_sessions(&base_topic, &snapshot, &station.sessions);

        // Clear any previously retained `.../grid/tic/<field>` topics that disappeared
        // (e.g. after V00.11.92 30s TIC signal-loss expiration -> `TICInfo:AUCUN` or `TICMode:0`).
        for stale_topic in stale_tic_topics(&last_published_topics, &topics) {
            let _ = client
                .publish(&stale_topic, QoS::AtLeastOnce, true, Vec::new())
                .await;
            last_published_topics.remove(&stale_topic);
        }

        for (topic, value) in topics {
            let should_publish = force_refresh
                || match last_published_topics.get(&topic) {
                    Some(prev) => prev != &value,
                    None => true,
                };

            if should_publish {
                let _ = client
                    .publish(&topic, QoS::AtLeastOnce, true, value.clone().into_bytes())
                    .await;
                last_published_topics.insert(topic, value);
            }
        }
    }
}

/// Identifies previously published retained Linky TIC register topics (`.../grid/tic/<field>`,
/// excluding `.../grid/tic/mode`) that are no longer present in the latest telemetry snapshot.
pub(super) fn stale_tic_topics(
    last_published: &HashMap<String, String>,
    current_topics: &[(String, String)],
) -> Vec<String> {
    let current_set: HashSet<&str> = current_topics.iter().map(|(t, _)| t.as_str()).collect();
    let mut stale: Vec<String> = last_published
        .keys()
        .filter(|topic| {
            topic.contains("/grid/tic/")
                && !topic.ends_with("/grid/tic/mode")
                && !current_set.contains(topic.as_str())
        })
        .cloned()
        .collect();
    stale.sort();
    stale
}
