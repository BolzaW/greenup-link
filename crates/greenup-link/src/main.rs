use greenup_link::{api, config, custom_ext, mqtt, session, station, update};

use greenup_driver::SerialStatus;
use station::{AppState, StationManager};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn spawn_supervised_point(
    side: u8,
    sniffer_mode: bool,
    custom_firmware: bool,
    local_override_disable_lock_secs: i64,
    port_name: String,
    watchdog_timeout_secs: u64,
    link_version: &str,
) -> Arc<AppState> {
    let driver = greenup_driver::spawn_port(
        side,
        sniffer_mode,
        greenup_driver::SerialOptions {
            port: port_name,
            baud_rate: greenup_driver::ATMEGA_BAUD_RATE,
            timeout_ms: 100,
            watchdog_timeout_secs,
        },
    );
    let app_state = Arc::new(AppState::from_driver(driver, link_version));
    app_state.set_local_override_disable_lock_secs(local_override_disable_lock_secs);
    app_state.set_custom_firmware_enabled(custom_firmware);
    app_state.start_driver_watcher();
    app_state
}

/// Waits until ATmega initialization queries and Linky TIC detection finish (or fails/timeouts)
/// before starting public network services (Web server, REST API, MQTT client).
async fn wait_for_station_initialization(station: &Arc<StationManager>, timeout: Duration) {
    let start = Instant::now();
    let poll_interval = Duration::from_millis(100);

    while start.elapsed() < timeout {
        let status = station.usb_status();

        // Check if USB has failed with an explicit error / disconnected state after trying
        if status == SerialStatus::UsbDisconnected && start.elapsed() > Duration::from_secs(4) {
            greenup_driver::logger::warn(
                "SYS",
                "USB serial port inaccessible or disconnected. Proceeding with Web server and MQTT for diagnostics.",
            );
            return;
        }

        // Check if init queries are done
        if station.is_init_completed() {
            let snap = station.snapshot();
            // Check if TIC detection is currently running
            let tic_detecting = snap
                .connectors
                .iter()
                .any(|c| c.grid.tic_mode == "detecting");
            if !tic_detecting {
                let p1 = &snap.station;
                let model = if p1.model.is_empty() {
                    "Unknown"
                } else {
                    &p1.model
                };
                let serial = if p1.serial_number.is_empty() {
                    "None"
                } else {
                    &p1.serial_number
                };
                let tic_summary = snap
                    .connectors
                    .first()
                    .map(|c| {
                        if let Some(baud) = c.grid.tic_baud_rate {
                            format!("TIC: {} baud", baud)
                        } else if c.grid.tic_mode == "none" {
                            "TIC: absent".to_string()
                        } else {
                            format!("TIC: {}", c.grid.tic_mode)
                        }
                    })
                    .unwrap_or_else(|| "TIC: none".to_string());

                greenup_driver::logger::log(
                    "SYS",
                    &format!(
                        "Station initialization complete (Model: {}, SN: {}, {})",
                        model, serial, tic_summary
                    ),
                );
                return;
            }
        }

        tokio::time::sleep(poll_interval).await;
    }

    greenup_driver::logger::warn(
        "SYS",
        "Hardware initialization timeout (15s). Proceeding with Web server and MQTT.",
    );
}

/// Waits for USB port detection in sniffer mode before starting Web and MQTT.
async fn wait_for_sniffer_usb_connection(station: &Arc<StationManager>, timeout: Duration) {
    let start = Instant::now();
    let poll_interval = Duration::from_millis(100);

    while start.elapsed() < timeout {
        let status = station.usb_status();
        if matches!(
            status,
            SerialStatus::UsbConnecting | SerialStatus::UsbConnected
        ) {
            greenup_driver::logger::log("SYS", "USB serial port connected (Sniffer mode enabled).");
            return;
        }
        if status == SerialStatus::UsbDisconnected && start.elapsed() > Duration::from_secs(3) {
            greenup_driver::logger::warn(
                "SYS",
                "USB serial port not detected in sniffer mode. Proceeding with Web server and MQTT for diagnostics.",
            );
            return;
        }
        tokio::time::sleep(poll_interval).await;
    }
}

#[tokio::main]
async fn main() {
    let pkg_version = env!("CARGO_PKG_VERSION");

    // Load configuration first so storage paths and retention policies apply before logger initialization
    let app_config = config::AppConfig::load();

    // Configure storage directories & retention policies from greenup.toml
    greenup_driver::logger::set_custom_log_dir(Some(app_config.storage.log_dir.clone()));
    greenup_driver::logger::set_log_retention_days(app_config.storage.log_retention_days);
    greenup_driver::logger::set_max_recent_logs(app_config.storage.max_console_logs);
    let global_sessions = session::SessionStore::global();
    global_sessions.set_custom_sessions_dir(Some(std::path::PathBuf::from(
        &app_config.storage.sessions_dir,
    )));
    global_sessions.set_session_files_enabled(app_config.storage.max_sessions != 0);

    // Initialize logger and print application banner
    greenup_driver::logger::init();

    // Configure log level from greenup.toml (unless overridden by GREENUP_LOG_LEVEL / GREENUP_DEBUG)
    if std::env::var("GREENUP_LOG_LEVEL").is_err() && std::env::var("GREENUP_DEBUG").is_err() {
        if let Some(ref lvl_str) = app_config.storage.log_level {
            if let Some(level) = greenup_driver::logger::LogLevel::from_str_loose(lvl_str) {
                greenup_driver::logger::set_log_level(level);
            } else {
                greenup_driver::logger::warn(
                    "SYS",
                    &format!(
                        "Unknown log_level '{}' in config, keeping default INFO",
                        lvl_str
                    ),
                );
            }
        }
    }

    greenup_driver::logger::info(
        "SYS",
        "=======================================================",
    );
    greenup_driver::logger::info("SYS", "     ▄▄█▀     ");
    greenup_driver::logger::info(
        "SYS",
        &format!("   ▄██▀         GREEN'UP LINK v{}", pkg_version),
    );
    greenup_driver::logger::info(
        "SYS",
        "  ███████▄      ---------------------------------------",
    );
    greenup_driver::logger::info("SYS", "     ▄██▀       Legrand Green'Up Premium Supervisor");
    greenup_driver::logger::info("SYS", "   ▄█▀        ");
    greenup_driver::logger::info(
        "SYS",
        "=======================================================",
    );

    greenup_driver::logger::log(
        "SYS",
        &format!("Configuration loaded from '{}'", app_config.config_path),
    );

    // Reconcile any orphan session CSVs left from previous interrupted runs
    let recovered_sessions = global_sessions.reconcile_orphan_sessions();
    if recovered_sessions > 0 {
        greenup_driver::logger::log(
            "SYS",
            &format!(
                "Reconciled {} orphan charging session(s) from previous run",
                recovered_sessions
            ),
        );
    }

    // Backfill lifetime_energy.json from all existing sessions before retention pruning runs
    let _ = global_sessions.load_lifetime_energy_wh(1);

    // Enforce max_sessions retention policy at startup and schedule daily checks (every 24h)
    global_sessions.enforce_max_sessions(app_config.storage.max_sessions);
    session::spawn_session_cleanup_task(app_config.storage.max_sessions);

    let max_sessions_desc = if app_config.storage.max_sessions == 0 {
        "disabled (0)".to_string()
    } else if app_config.storage.max_sessions < 0 {
        "unlimited (-1)".to_string()
    } else {
        app_config.storage.max_sessions.to_string()
    };

    let log_retention_desc = if app_config.storage.log_retention_days == 0 {
        "disabled (0)".to_string()
    } else {
        format!("{}d", app_config.storage.log_retention_days)
    };

    greenup_driver::logger::log(
        "SYS",
        &format!(
            "Storage paths: logs = {} (retention: {}, max_console_logs: {}, level: {}), sessions = {} (max_sessions: {})",
            app_config.storage.log_dir,
            log_retention_desc,
            app_config.storage.max_console_logs,
            greenup_driver::logger::get_log_level().as_str(),
            app_config.storage.sessions_dir,
            max_sessions_desc,
        ),
    );
    if app_config.http.api_token.is_some() {
        let auth_desc = if app_config.http.kiosk_mode {
            "KIOSK (Web GUI & read-only GET APIs open, commands & settings protected)"
        } else {
            "STANDARD (Web GUI & all REST APIs protected)"
        };
        greenup_driver::logger::log(
            "SYS",
            &format!("API authentication: ENABLED [{}]", auth_desc),
        );
    } else {
        greenup_driver::logger::warn(
            "SYS",
            "API authentication: DISABLED (open LAN mode — set api_token in greenup.toml to secure)",
        );
    }

    if app_config.station.sniffer_mode {
        greenup_driver::logger::warn(
            "SYS",
            "Sniffer mode: ENABLED (passive monitoring — zero TX commands will be sent to ATmega)",
        );
    } else {
        greenup_driver::logger::log("SYS", "Sniffer mode: DISABLED (active supervision enabled)");
    }

    let (port1_name, port2_candidate) = greenup_driver::discover_candidate_ports(
        app_config.serial.port.as_deref(),
        app_config.serial.port2.as_deref(),
    );

    greenup_driver::logger::log(
        "SYS",
        &format!(
            "Serial port resolved: Point 1 = {} (Point 2 candidate = {})",
            port1_name, port2_candidate
        ),
    );

    let app_state_1 = spawn_supervised_point(
        1,
        app_config.station.sniffer_mode,
        app_config.station.custom_firmware,
        app_config.station.local_override_disable_lock_secs,
        port1_name,
        app_config.serial.watchdog_timeout_secs,
        pkg_version,
    );

    let station = match app_config.serial.dual_point {
        config::DualPointMode::True => {
            greenup_driver::logger::log(
                "SYS",
                &format!(
                    "Dual charge point mode: FORCED (Point 1: active, Point 2: {})",
                    port2_candidate
                ),
            );
            let app_state_2 = spawn_supervised_point(
                2,
                app_config.station.sniffer_mode,
                app_config.station.custom_firmware,
                app_config.station.local_override_disable_lock_secs,
                port2_candidate,
                app_config.serial.watchdog_timeout_secs,
                pkg_version,
            );
            greenup_driver::logger::set_dual_station(true);
            Arc::new(StationManager::new(app_state_1, Some(app_state_2)))
        }
        config::DualPointMode::False => {
            greenup_driver::logger::log("SYS", "Single charge point mode: FORCED");
            greenup_driver::logger::set_dual_station(false);
            Arc::new(StationManager::new(app_state_1, None))
        }
        config::DualPointMode::Auto => {
            greenup_driver::logger::log(
                "SYS",
                "Dual charge point mode: AUTO (detecting from board reference via driver watch)",
            );
            greenup_driver::logger::set_dual_station(false);
            let st = Arc::new(StationManager::new(app_state_1, None));
            st.watch_auto_dual_port(
                app_config.serial.port.clone(),
                app_config.serial.port2.clone(),
                app_config.serial.watchdog_timeout_secs,
                pkg_version.to_string(),
            );
            st
        }
    };

    station
        .set_local_override_disable_lock_secs(app_config.station.local_override_disable_lock_secs);
    station.set_custom_firmware_enabled(app_config.station.custom_firmware);
    station.set_tic_pull_interval_secs(app_config.station.tic_pull_interval_secs);
    station.set_force_fm1(app_config.station.force_fm1);
    station.set_auto_voltage_from_tic(app_config.station.auto_voltage_from_tic);
    station.set_tic_phase_order(app_config.station.tic_phase_order);
    station.set_auto_sync_eeprom_energy(app_config.station.auto_sync_eeprom_energy);
    if app_config.station.custom_firmware && app_config.station.auto_pull_tic {
        custom_ext::spawn_tic_info_poller(station.clone());
    }
    greenup_driver::logger::log(
        "SYS",
        &format!(
            "Local override disable lock: {}",
            match app_config.station.local_override_disable_lock_secs {
                -1 => "until end of charge (-1)".to_string(),
                0 => "disabled (0s)".to_string(),
                s => format!("{}s", s),
            }
        ),
    );

    // Synchronous hardware initialization phase before opening Web and MQTT services
    if app_config.station.sniffer_mode {
        greenup_driver::logger::log(
            "SYS",
            "Waiting for USB serial link connection (Sniffer mode)...",
        );
        wait_for_sniffer_usb_connection(&station, Duration::from_secs(5)).await;
    } else {
        greenup_driver::logger::log(
            "SYS",
            "Initializing station hardware (ATmega handshake, queries & Linky TIC)...",
        );
        wait_for_station_initialization(&station, Duration::from_secs(15)).await;
    }

    // Check GitHub for newer Green'Up Link releases in background after hardware init
    if app_config.station.check_updates {
        update::spawn_update_checker(station.update_manager());
    } else {
        greenup_driver::logger::log(
            "SYS",
            "Software update check: DISABLED (check_updates = false in greenup.toml)",
        );
    }

    // Start MQTT background client service if enabled in configuration
    if app_config.mqtt.enabled {
        greenup_driver::logger::log(
            "SYS",
            &format!(
                "MQTT client: ENABLED (broker: {}, base topic: '{}', HA discovery: {})",
                app_config.mqtt.broker, app_config.mqtt.base_topic, app_config.mqtt.ha_discovery
            ),
        );
        mqtt::spawn_mqtt_service(
            station.clone(),
            app_config.mqtt.clone(),
            app_config.http.api_token.clone(),
        );
    } else {
        greenup_driver::logger::log("SYS", "MQTT client: DISABLED (enable in greenup.toml)");
    }

    // Start the Axum HTTP server with graceful shutdown handling
    let router = api::build_router(station.clone(), app_config.http.clone());

    let addr = &app_config.http.bind;
    greenup_driver::logger::log("SYS", &format!("Web server started: http://{}", addr));

    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .unwrap_or_else(|e| panic!("Failed to bind {}: {}", addr, e));

    let shutdown_handle = async {
        shutdown_signal().await;
        greenup_driver::logger::log(
            "SYS",
            "Shutdown signal received (SIGTERM / Ctrl+C), terminating web server...",
        );
    };

    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown_handle)
        .await
        .expect("Fatal web server error");

    greenup_driver::logger::log("SYS", "Closing any active charging sessions before exit...");
    station
        .sessions
        .close_all_active_sessions("Service stopped (shutdown signal)", &station);
    greenup_driver::logger::log("SYS", "Green'up Link stopped cleanly");
}

async fn shutdown_signal() {
    let ctrl_c = async {
        tokio::signal::ctrl_c()
            .await
            .expect("Failed to install Ctrl+C signal handler");
    };

    #[cfg(unix)]
    let terminate = async {
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("Failed to install SIGTERM signal handler")
            .recv()
            .await;
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}
