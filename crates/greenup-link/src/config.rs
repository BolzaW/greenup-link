use greenup_driver::logger;
use std::env;
use std::fs;
use std::path::Path;

pub const DEFAULT_CONFIG_FILENAME: &str = "greenup.toml";

pub const DEFAULT_CONFIG_TEMPLATE: &str = include_str!("../../../deploy/greenup.toml.example");

#[derive(Debug, Clone)]
pub struct HttpConfig {
    pub bind: String,
    pub api_token: Option<String>,
    pub kiosk_mode: bool,
}

impl Default for HttpConfig {
    fn default() -> Self {
        Self {
            bind: "0.0.0.0:8080".to_string(),
            api_token: None,
            kiosk_mode: false,
        }
    }
}

pub const DEFAULT_MAX_SESSIONS: i64 = 365;
pub const DEFAULT_LOG_RETENTION_DAYS: i64 = greenup_driver::logger::DEFAULT_LOG_RETENTION_DAYS;
pub const DEFAULT_MAX_CONSOLE_LOGS: usize = 500;

#[derive(Debug, Clone)]
pub struct StorageConfig {
    pub log_dir: String,
    pub sessions_dir: String,
    pub log_level: Option<String>,
    pub max_sessions: i64,
    pub log_retention_days: i64,
    pub max_console_logs: usize,
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            log_dir: "logs".to_string(),
            sessions_dir: "sessions".to_string(),
            log_level: None,
            max_sessions: DEFAULT_MAX_SESSIONS,
            log_retention_days: DEFAULT_LOG_RETENTION_DAYS,
            max_console_logs: DEFAULT_MAX_CONSOLE_LOGS,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DualPointMode {
    #[default]
    Auto,
    True,
    False,
}

impl DualPointMode {
    #[allow(dead_code)]
    pub fn as_str(&self) -> &'static str {
        match self {
            DualPointMode::Auto => "auto",
            DualPointMode::True => "true",
            DualPointMode::False => "false",
        }
    }
}

#[derive(Debug, Clone)]
pub struct SerialConfig {
    pub dual_point: DualPointMode,
    pub port: Option<String>,
    pub port2: Option<String>,
    pub watchdog_timeout_secs: u64,
}

impl Default for SerialConfig {
    fn default() -> Self {
        Self {
            dual_point: DualPointMode::Auto,
            port: None,
            port2: None,
            watchdog_timeout_secs: 60,
        }
    }
}

pub const DEFAULT_TIC_PULL_INTERVAL_SECS: u64 = 10;
pub const DEFAULT_TIC_PHASE_ORDER: [u8; 3] = [1, 2, 3];

/// Parses `[station] tic_phase_order` from TOML.
/// Accepts either:
/// - a 3-element permutation of `[1, 2, 3]` (e.g. `[2, 3, 1]`: station L1->URMS2, L2->URMS3, L3->URMS1)
/// - a 1-element array `[p]` with `p` in `1..=3` (convenient for single-phase stations wired on L2 or L3;
///   remaining phases are filled in ascending order).
pub fn parse_tic_phase_order(raw: &str) -> Option<[u8; 3]> {
    let trimmed = raw.trim();
    let inner = trimmed.strip_prefix('[')?.strip_suffix(']')?.trim();
    if inner.is_empty() {
        return None;
    }
    let parts: Vec<u8> = inner
        .split(',')
        .map(|s| s.trim().parse::<u8>().ok())
        .collect::<Option<Vec<u8>>>()?;

    match parts.as_slice() {
        [p1] if (1..=3).contains(p1) => {
            let mut order = [*p1, 0, 0];
            let mut idx = 1;
            for candidate in 1..=3 {
                if candidate != *p1 {
                    order[idx] = candidate;
                    idx += 1;
                }
            }
            Some(order)
        }
        [p1, p2, p3]
            if (1..=3).contains(p1)
                && (1..=3).contains(p2)
                && (1..=3).contains(p3)
                && p1 != p2
                && p1 != p3
                && p2 != p3 =>
        {
            Some([*p1, *p2, *p3])
        }
        _ => None,
    }
}

#[derive(Debug, Clone)]
pub struct StationConfig {
    pub sniffer_mode: bool,
    pub local_override_disable_lock_secs: i64,
    pub check_updates: bool,
    pub custom_firmware: bool,
    pub auto_pull_tic: bool,
    pub tic_pull_interval_secs: u64,
    pub force_fm1: bool,
    pub auto_voltage_from_tic: bool,
    pub tic_phase_order: [u8; 3],
    pub auto_sync_eeprom_energy: bool,
}

impl Default for StationConfig {
    fn default() -> Self {
        Self {
            sniffer_mode: false,
            local_override_disable_lock_secs: 30,
            check_updates: true,
            custom_firmware: false,
            auto_pull_tic: false,
            tic_pull_interval_secs: DEFAULT_TIC_PULL_INTERVAL_SECS,
            force_fm1: true,
            auto_voltage_from_tic: true,
            tic_phase_order: DEFAULT_TIC_PHASE_ORDER,
            auto_sync_eeprom_energy: true,
        }
    }
}

#[derive(Debug, Clone)]
pub struct MqttConfig {
    pub enabled: bool,
    pub broker: String,
    pub username: Option<String>,
    pub password: Option<String>,
    pub base_topic: String,
    pub ha_discovery: bool,
}

impl Default for MqttConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            broker: "127.0.0.1:1883".to_string(),
            username: None,
            password: None,
            base_topic: "greenup".to_string(),
            ha_discovery: true,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct AppConfig {
    pub http: HttpConfig,
    pub storage: StorageConfig,
    pub serial: SerialConfig,
    pub station: StationConfig,
    pub mqtt: MqttConfig,
    pub config_path: String,
}

impl AppConfig {
    /// Loads configuration from `greenup.toml` (or path in `GREENUP_CONFIG`)
    /// and applies environment variable overrides (`GREENUP_API_TOKEN`).
    pub fn load() -> Self {
        let config_path = env::var("GREENUP_CONFIG").unwrap_or_else(|_| {
            if Path::new(DEFAULT_CONFIG_FILENAME).exists() {
                DEFAULT_CONFIG_FILENAME.to_string()
            } else if Path::new("/opt/greenup-link/greenup.toml").exists() {
                "/opt/greenup-link/greenup.toml".to_string()
            } else {
                DEFAULT_CONFIG_FILENAME.to_string()
            }
        });
        let path = Path::new(&config_path);

        let mut config = if path.exists() {
            match fs::read_to_string(path) {
                Ok(content) => Self::parse_toml(&content),
                Err(err) => {
                    logger::log(
                        "SYS",
                        &format!("Failed to read '{}': {}. Using defaults.", config_path, err),
                    );
                    Self::default()
                }
            }
        } else {
            // Create default configuration file on disk for user convenience
            if let Err(err) = fs::write(path, DEFAULT_CONFIG_TEMPLATE) {
                logger::log(
                    "DEBUG",
                    &format!("Could not write default '{}': {}", config_path, err),
                );
            } else {
                logger::log(
                    "SYS",
                    &format!("Created default configuration file '{}'", config_path),
                );
            }
            Self::default()
        };

        config.config_path = config_path;

        // Environment variable override (API token only, for security/secrets injection)
        if let Ok(env_token) = env::var("GREENUP_API_TOKEN") {
            let trimmed = env_token.trim();
            if trimmed.is_empty() {
                config.http.api_token = None;
            } else {
                config.http.api_token = Some(trimmed.to_string());
            }
        }

        config
    }

    /// Minimal, zero-dependency parser for `greenup.toml`.
    pub fn parse_toml(content: &str) -> Self {
        let mut config = Self::default();
        let mut current_section = String::new();

        for raw_line in content.lines() {
            let line = strip_toml_comment(raw_line).trim();
            if line.is_empty() {
                continue;
            }

            if line.starts_with('[') && line.ends_with(']') {
                current_section = line[1..line.len() - 1].trim().to_lowercase();
                continue;
            }

            if let Some((raw_key, raw_val)) = line.split_once('=') {
                let key = raw_key.trim().to_lowercase();
                let val = parse_toml_string_value(raw_val.trim());

                if current_section.is_empty() || current_section == "http" {
                    match key.as_str() {
                        "bind" => {
                            if !val.is_empty() {
                                config.http.bind = val;
                            }
                        }
                        "api_token" => {
                            let trimmed = val.trim();
                            if trimmed.is_empty() {
                                config.http.api_token = None;
                            } else {
                                config.http.api_token = Some(trimmed.to_string());
                            }
                        }
                        "kiosk_mode" => match val.trim().to_lowercase().as_str() {
                            "true" | "1" | "yes" => config.http.kiosk_mode = true,
                            "false" | "0" | "no" => config.http.kiosk_mode = false,
                            _ => {}
                        },
                        _ => logger::warn(
                            "CONFIG",
                            &format!(
                                "Unknown key '{}' in section [{}]",
                                key,
                                if current_section.is_empty() {
                                    "http"
                                } else {
                                    &current_section
                                }
                            ),
                        ),
                    }
                } else if current_section == "storage" || current_section == "logging" {
                    match key.as_str() {
                        "log_dir" => {
                            if !val.is_empty() {
                                config.storage.log_dir = val;
                            }
                        }
                        "sessions_dir" => {
                            if !val.is_empty() {
                                config.storage.sessions_dir = val;
                            }
                        }
                        "log_level" | "level" => {
                            let trimmed = val.trim();
                            if !trimmed.is_empty() {
                                config.storage.log_level = Some(trimmed.to_string());
                            }
                        }
                        "max_sessions" => {
                            if let Ok(max_sessions) = val.trim().parse::<i64>() {
                                if max_sessions == -1 || max_sessions >= 0 {
                                    config.storage.max_sessions = max_sessions;
                                }
                            }
                        }
                        "log_retention_days" => {
                            if let Ok(days) = val.trim().parse::<i64>() {
                                if days >= 0 {
                                    config.storage.log_retention_days = days;
                                }
                            }
                        }
                        "max_console_logs" => {
                            if let Ok(max_logs) = val.trim().parse::<usize>() {
                                config.storage.max_console_logs = max_logs;
                            }
                        }
                        _ => logger::warn(
                            "CONFIG",
                            &format!("Unknown key '{}' in section [{}]", key, current_section),
                        ),
                    }
                } else if current_section == "serial" {
                    match key.as_str() {
                        "dual_point" => match val.trim().to_lowercase().as_str() {
                            "true" | "1" | "yes" => config.serial.dual_point = DualPointMode::True,
                            "false" | "0" | "no" => config.serial.dual_point = DualPointMode::False,
                            _ => config.serial.dual_point = DualPointMode::Auto,
                        },
                        "port" => {
                            let trimmed = val.trim();
                            if trimmed.is_empty() || trimmed == "auto" {
                                config.serial.port = None;
                            } else {
                                config.serial.port = Some(trimmed.to_string());
                            }
                        }
                        "port2" => {
                            let trimmed = val.trim();
                            if trimmed.is_empty() || trimmed == "auto" {
                                config.serial.port2 = None;
                            } else {
                                config.serial.port2 = Some(trimmed.to_string());
                            }
                        }
                        "watchdog_timeout_secs" => {
                            if let Ok(w) = val.parse::<u64>() {
                                config.serial.watchdog_timeout_secs = w;
                            }
                        }
                        _ => logger::warn(
                            "CONFIG",
                            &format!("Unknown key '{}' in section [serial]", key),
                        ),
                    }
                } else if current_section == "station" {
                    match key.as_str() {
                        "sniffer_mode" => match val.trim().to_lowercase().as_str() {
                            "true" | "1" | "yes" => config.station.sniffer_mode = true,
                            "false" | "0" | "no" => config.station.sniffer_mode = false,
                            _ => {}
                        },
                        "local_override_disable_lock_secs" => {
                            if let Ok(secs) = val.trim().parse::<i64>() {
                                if secs >= -1 {
                                    config.station.local_override_disable_lock_secs = secs;
                                }
                            }
                        }
                        "check_updates" => match val.trim().to_lowercase().as_str() {
                            "true" | "1" | "yes" => config.station.check_updates = true,
                            "false" | "0" | "no" => config.station.check_updates = false,
                            _ => {}
                        },
                        "custom_firmware" => match val.trim().to_lowercase().as_str() {
                            "true" | "1" | "yes" => config.station.custom_firmware = true,
                            "false" | "0" | "no" => config.station.custom_firmware = false,
                            _ => {}
                        },
                        "auto_pull_tic" => match val.trim().to_lowercase().as_str() {
                            "true" | "1" | "yes" => config.station.auto_pull_tic = true,
                            "false" | "0" | "no" => config.station.auto_pull_tic = false,
                            _ => {}
                        },
                        "tic_pull_interval_secs" => {
                            if let Ok(secs) = val.trim().parse::<u64>() {
                                if secs >= 1 {
                                    config.station.tic_pull_interval_secs = secs;
                                }
                            }
                        }
                        "force_fm1" => match val.trim().to_lowercase().as_str() {
                            "true" | "1" | "yes" => config.station.force_fm1 = true,
                            "false" | "0" | "no" => config.station.force_fm1 = false,
                            _ => {}
                        },
                        "auto_voltage_from_tic" => match val.trim().to_lowercase().as_str() {
                            "true" | "1" | "yes" => config.station.auto_voltage_from_tic = true,
                            "false" | "0" | "no" => config.station.auto_voltage_from_tic = false,
                            _ => {}
                        },
                        "tic_phase_order" => match parse_tic_phase_order(&val) {
                            Some(order) => config.station.tic_phase_order = order,
                            None => logger::warn(
                                "CONFIG",
                                &format!(
                                    "Invalid tic_phase_order '{}' (expected permutation of [1, 2, 3] or single [p] in 1..=3); keeping default [1, 2, 3]",
                                    val
                                ),
                            ),
                        },
                        "auto_sync_eeprom_energy" => match val.trim().to_lowercase().as_str() {
                            "true" | "1" | "yes" => config.station.auto_sync_eeprom_energy = true,
                            "false" | "0" | "no" => config.station.auto_sync_eeprom_energy = false,
                            _ => {}
                        },
                        _ => logger::warn(
                            "CONFIG",
                            &format!("Unknown key '{}' in section [station]", key),
                        ),
                    }
                } else if current_section == "custom_firmware" {
                    match key.as_str() {
                        "enabled" | "custom_firmware" => match val.trim().to_lowercase().as_str() {
                            "true" | "1" | "yes" => config.station.custom_firmware = true,
                            "false" | "0" | "no" => config.station.custom_firmware = false,
                            _ => {}
                        },
                        "auto_pull_tic" => match val.trim().to_lowercase().as_str() {
                            "true" | "1" | "yes" => config.station.auto_pull_tic = true,
                            "false" | "0" | "no" => config.station.auto_pull_tic = false,
                            _ => {}
                        },
                        "tic_pull_interval_secs" => {
                            if let Ok(secs) = val.trim().parse::<u64>() {
                                if secs >= 1 {
                                    config.station.tic_pull_interval_secs = secs;
                                }
                            }
                        }
                        "auto_voltage_from_tic" => match val.trim().to_lowercase().as_str() {
                            "true" | "1" | "yes" => config.station.auto_voltage_from_tic = true,
                            "false" | "0" | "no" => config.station.auto_voltage_from_tic = false,
                            _ => {}
                        },
                        "tic_phase_order" => match parse_tic_phase_order(&val) {
                            Some(order) => config.station.tic_phase_order = order,
                            None => logger::warn(
                                "CONFIG",
                                &format!(
                                    "Invalid tic_phase_order '{}' (expected permutation of [1, 2, 3] or single [p] in 1..=3); keeping default [1, 2, 3]",
                                    val
                                ),
                            ),
                        },
                        "auto_sync_eeprom_energy" => match val.trim().to_lowercase().as_str() {
                            "true" | "1" | "yes" => config.station.auto_sync_eeprom_energy = true,
                            "false" | "0" | "no" => config.station.auto_sync_eeprom_energy = false,
                            _ => {}
                        },
                        _ => logger::warn(
                            "CONFIG",
                            &format!("Unknown key '{}' in section [custom_firmware]", key),
                        ),
                    }
                } else if current_section == "mqtt" {
                    match key.as_str() {
                        "enabled" => match val.trim().to_lowercase().as_str() {
                            "true" | "1" | "yes" => config.mqtt.enabled = true,
                            "false" | "0" | "no" => config.mqtt.enabled = false,
                            _ => {}
                        },
                        "broker" => {
                            let trimmed = val.trim();
                            if !trimmed.is_empty() {
                                config.mqtt.broker = trimmed.to_string();
                            }
                        }
                        "username" => {
                            let trimmed = val.trim();
                            if trimmed.is_empty() {
                                config.mqtt.username = None;
                            } else {
                                config.mqtt.username = Some(trimmed.to_string());
                            }
                        }
                        "password" => {
                            let trimmed = val.trim();
                            if trimmed.is_empty() {
                                config.mqtt.password = None;
                            } else {
                                config.mqtt.password = Some(trimmed.to_string());
                            }
                        }
                        "base_topic" => {
                            let trimmed = val.trim().trim_matches('/');
                            if !trimmed.is_empty() {
                                config.mqtt.base_topic = trimmed.to_string();
                            }
                        }
                        "ha_discovery" => match val.trim().to_lowercase().as_str() {
                            "true" | "1" | "yes" => config.mqtt.ha_discovery = true,
                            "false" | "0" | "no" => config.mqtt.ha_discovery = false,
                            _ => {}
                        },
                        _ => logger::warn(
                            "CONFIG",
                            &format!("Unknown key '{}' in section [mqtt]", key),
                        ),
                    }
                } else {
                    logger::warn(
                        "CONFIG",
                        &format!(
                            "Unknown section [{}] (ignoring key '{}')",
                            current_section, key
                        ),
                    );
                }
            }
        }

        config
    }
}

/// Strips `#` comments that occur outside of quoted strings.
fn strip_toml_comment(line: &str) -> &str {
    let mut in_single_quote = false;
    let mut in_double_quote = false;
    let mut escaped = false;

    for (idx, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' && in_double_quote {
            escaped = true;
            continue;
        }
        if ch == '\'' && !in_double_quote {
            in_single_quote = !in_single_quote;
        } else if ch == '"' && !in_single_quote {
            in_double_quote = !in_double_quote;
        } else if ch == '#' && !in_single_quote && !in_double_quote {
            return &line[..idx];
        }
    }
    line
}

/// Extracts string value from `"..."`, `'...'`, or unquoted value.
fn parse_toml_string_value(raw: &str) -> String {
    if raw.len() >= 2 && raw.starts_with('"') && raw.ends_with('"') {
        let inner = &raw[1..raw.len() - 1];
        inner.replace("\\\"", "\"").replace("\\\\", "\\")
    } else if raw.len() >= 2 && raw.starts_with('\'') && raw.ends_with('\'') {
        raw[1..raw.len() - 1].to_string()
    } else {
        raw.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_template_parses_cleanly() {
        let cfg = AppConfig::parse_toml(DEFAULT_CONFIG_TEMPLATE);
        assert_eq!(cfg.http.bind, "0.0.0.0:8080");
        assert_eq!(cfg.http.api_token, None);
        assert!(!cfg.http.kiosk_mode, "Default kiosk_mode should be false");
        assert!(
            !cfg.station.sniffer_mode,
            "Default sniffer_mode should be false"
        );
        assert_eq!(
            cfg.station.tic_pull_interval_secs,
            DEFAULT_TIC_PULL_INTERVAL_SECS
        );
        assert!(cfg.station.force_fm1, "Default force_fm1 should be true");
        assert!(
            cfg.station.auto_voltage_from_tic,
            "Default auto_voltage_from_tic should be true"
        );
        assert_eq!(cfg.station.tic_phase_order, DEFAULT_TIC_PHASE_ORDER);
        assert!(
            cfg.station.auto_sync_eeprom_energy,
            "Default auto_sync_eeprom_energy should be true"
        );
        assert_eq!(cfg.storage.log_dir, "logs");
        assert_eq!(cfg.storage.sessions_dir, "sessions");
        assert_eq!(cfg.storage.max_sessions, DEFAULT_MAX_SESSIONS);
        assert!(!cfg.mqtt.enabled, "Default mqtt.enabled should be false");
        assert_eq!(cfg.mqtt.broker, "127.0.0.1:1883");
        assert_eq!(cfg.mqtt.username, None);
        assert_eq!(cfg.mqtt.base_topic, "greenup");
        assert!(
            cfg.mqtt.ha_discovery,
            "Default mqtt.ha_discovery should be true"
        );
    }

    #[test]
    fn test_tic_phase_order_parsing() {
        assert_eq!(
            AppConfig::parse_toml(
                r#"
                [station]
                tic_phase_order = [2, 3, 1]
                "#
            )
            .station
            .tic_phase_order,
            [2, 3, 1]
        );
        assert_eq!(
            AppConfig::parse_toml(
                r#"
                [station]
                tic_phase_order = [2]
                "#
            )
            .station
            .tic_phase_order,
            [2, 1, 3]
        );
        assert_eq!(
            AppConfig::parse_toml(
                r#"
                [station]
                tic_phase_order = [3]
                "#
            )
            .station
            .tic_phase_order,
            [3, 1, 2]
        );
        // Invalid values fall back to default [1, 2, 3]
        for bad in ["[1, 1, 2]", "[1, 4, 3]", "[1, 2]", "[]", "invalid"] {
            let cfg = AppConfig::parse_toml(&format!("[station]\ntic_phase_order = {}", bad));
            assert_eq!(
                cfg.station.tic_phase_order,
                [1, 2, 3],
                "invalid '{}' should fall back to default",
                bad
            );
        }
    }

    #[test]
    fn test_mqtt_config_parsing() {
        let toml = r#"
        [mqtt]
        enabled = true
        broker = "192.168.1.50:1883"
        username = "my_mqtt_user"
        base_topic = "home/evse"
        ha_discovery = false
        "#;
        let cfg = AppConfig::parse_toml(toml);
        assert!(cfg.mqtt.enabled);
        assert_eq!(cfg.mqtt.broker, "192.168.1.50:1883");
        assert_eq!(cfg.mqtt.username.as_deref(), Some("my_mqtt_user"));
        assert_eq!(cfg.mqtt.base_topic, "home/evse");
        assert!(!cfg.mqtt.ha_discovery);
    }

    #[test]
    fn test_storage_config_parsing() {
        let toml = r#"
        [storage]
        log_dir = "/var/log/greenup-link"
        sessions_dir = "/var/lib/greenup-link/sessions"
        "#;
        let cfg = AppConfig::parse_toml(toml);
        assert_eq!(cfg.storage.log_dir, "/var/log/greenup-link");
        assert_eq!(cfg.storage.sessions_dir, "/var/lib/greenup-link/sessions");
    }

    #[test]
    fn test_kiosk_and_sniffer_mode_parsing() {
        let toml_true = r#"
        [http]
        api_token = "secret123"
        kiosk_mode = true

        [station]
        sniffer_mode = true
        "#;
        let cfg1 = AppConfig::parse_toml(toml_true);
        assert_eq!(cfg1.http.api_token.as_deref(), Some("secret123"));
        assert!(cfg1.http.kiosk_mode);
        assert!(cfg1.station.sniffer_mode);

        let toml_false = r#"
        [http]
        kiosk_mode = "false"

        [station]
        sniffer_mode = "0"
        "#;
        let cfg2 = AppConfig::parse_toml(toml_false);
        assert!(!cfg2.http.kiosk_mode);
        assert!(!cfg2.station.sniffer_mode);

        let toml_one = r#"
        [http]
        kiosk_mode = "1"
        "#;
        let cfg3 = AppConfig::parse_toml(toml_one);
        assert!(cfg3.http.kiosk_mode);
    }

    #[test]
    fn test_custom_token_and_bind() {
        let toml = r#"
        [http]
        bind = "127.0.0.1:3000" # local only
        api_token = "my_super_secret#token" # inline comment
        "#;
        let cfg = AppConfig::parse_toml(toml);
        assert_eq!(cfg.http.bind, "127.0.0.1:3000");
        assert_eq!(cfg.http.api_token.as_deref(), Some("my_super_secret#token"));
    }

    #[test]
    fn test_single_quotes_and_empty_token() {
        let toml = r#"
        [http]
        api_token = '   '
        "#;
        let cfg = AppConfig::parse_toml(toml);
        assert_eq!(cfg.http.api_token, None);
    }

    #[test]
    fn test_dual_port_config_parsing() {
        let toml = r#"
        [serial]
        dual_point = "true"
        port = "/dev/ttyUSB0"
        port2 = "/dev/ttyUSB1"
        "#;
        let cfg = AppConfig::parse_toml(toml);
        assert_eq!(cfg.serial.dual_point, DualPointMode::True);
        assert_eq!(cfg.serial.port.as_deref(), Some("/dev/ttyUSB0"));
        assert_eq!(cfg.serial.port2.as_deref(), Some("/dev/ttyUSB1"));

        let toml_auto = r#"
        [serial]
        dual_point = "auto"
        "#;
        let cfg_auto = AppConfig::parse_toml(toml_auto);
        assert_eq!(cfg_auto.serial.dual_point, DualPointMode::Auto);
        assert_eq!(cfg_auto.serial.port, None);
        assert_eq!(cfg_auto.serial.port2, None);
    }

    #[test]
    fn test_storage_log_level_parsing() {
        let toml = r#"
        [storage]
        log_dir = "/var/log/greenup"
        sessions_dir = "/var/lib/greenup/sessions"
        log_level = "DEBUG"
        "#;
        let cfg = AppConfig::parse_toml(toml);
        assert_eq!(cfg.storage.log_dir, "/var/log/greenup");
        assert_eq!(cfg.storage.sessions_dir, "/var/lib/greenup/sessions");
        assert_eq!(cfg.storage.log_level.as_deref(), Some("DEBUG"));

        let toml_logging = r#"
        [logging]
        level = "warn"
        "#;
        let cfg2 = AppConfig::parse_toml(toml_logging);
        assert_eq!(cfg2.storage.log_level.as_deref(), Some("warn"));
    }

    #[test]
    fn test_local_override_disable_lock_secs_parsing() {
        let default_cfg = AppConfig::default();
        assert_eq!(default_cfg.station.local_override_disable_lock_secs, 30);

        let toml_inf = r#"
        [station]
        local_override_disable_lock_secs = -1
        "#;
        assert_eq!(
            AppConfig::parse_toml(toml_inf)
                .station
                .local_override_disable_lock_secs,
            -1
        );

        let toml_zero = r#"
        [station]
        local_override_disable_lock_secs = 0
        "#;
        assert_eq!(
            AppConfig::parse_toml(toml_zero)
                .station
                .local_override_disable_lock_secs,
            0
        );

        let toml_custom = r#"
        [station]
        local_override_disable_lock_secs = 45
        "#;
        assert_eq!(
            AppConfig::parse_toml(toml_custom)
                .station
                .local_override_disable_lock_secs,
            45
        );

        let toml_invalid = r#"
        [station]
        local_override_disable_lock_secs = -5
        "#;
        assert_eq!(
            AppConfig::parse_toml(toml_invalid)
                .station
                .local_override_disable_lock_secs,
            30
        );
    }

    #[test]
    fn test_storage_max_sessions_parsing() {
        let default_cfg = AppConfig::default();
        assert_eq!(default_cfg.storage.max_sessions, DEFAULT_MAX_SESSIONS);

        let toml_unlimited = r#"
        [storage]
        max_sessions = -1
        "#;
        assert_eq!(
            AppConfig::parse_toml(toml_unlimited).storage.max_sessions,
            -1
        );

        let toml_custom = r#"
        [storage]
        max_sessions = 120
        "#;
        assert_eq!(AppConfig::parse_toml(toml_custom).storage.max_sessions, 120);

        let toml_zero = r#"
        [storage]
        max_sessions = 0
        "#;
        assert_eq!(AppConfig::parse_toml(toml_zero).storage.max_sessions, 0);

        let toml_invalid = r#"
        [storage]
        max_sessions = -42
        "#;
        assert_eq!(
            AppConfig::parse_toml(toml_invalid).storage.max_sessions,
            DEFAULT_MAX_SESSIONS
        );
    }

    #[test]
    fn test_storage_log_retention_days_parsing() {
        let default_cfg = AppConfig::default();
        assert_eq!(
            default_cfg.storage.log_retention_days,
            DEFAULT_LOG_RETENTION_DAYS
        );

        let toml_zero = r#"
        [storage]
        log_retention_days = 0
        "#;
        assert_eq!(
            AppConfig::parse_toml(toml_zero).storage.log_retention_days,
            0
        );

        let toml_custom = r#"
        [storage]
        log_retention_days = 2
        "#;
        assert_eq!(
            AppConfig::parse_toml(toml_custom)
                .storage
                .log_retention_days,
            2
        );

        let toml_invalid = r#"
        [storage]
        log_retention_days = -3
        "#;
        assert_eq!(
            AppConfig::parse_toml(toml_invalid)
                .storage
                .log_retention_days,
            DEFAULT_LOG_RETENTION_DAYS
        );
    }

    #[test]
    fn test_storage_max_console_logs_parsing() {
        let default_cfg = AppConfig::default();
        assert_eq!(
            default_cfg.storage.max_console_logs,
            DEFAULT_MAX_CONSOLE_LOGS
        );

        let toml_zero = r#"
        [storage]
        max_console_logs = 0
        "#;
        assert_eq!(AppConfig::parse_toml(toml_zero).storage.max_console_logs, 0);

        let toml_custom = r#"
        [storage]
        max_console_logs = 1200
        "#;
        assert_eq!(
            AppConfig::parse_toml(toml_custom).storage.max_console_logs,
            1200
        );

        let toml_invalid = r#"
        [storage]
        max_console_logs = -5
        "#;
        assert_eq!(
            AppConfig::parse_toml(toml_invalid).storage.max_console_logs,
            DEFAULT_MAX_CONSOLE_LOGS
        );
    }

    #[test]
    fn test_station_tic_pull_interval_secs_parsing() {
        let default_cfg = AppConfig::default();
        assert_eq!(
            default_cfg.station.tic_pull_interval_secs,
            DEFAULT_TIC_PULL_INTERVAL_SECS
        );

        let toml_custom = r#"
        [station]
        auto_pull_tic = true
        tic_pull_interval_secs = 25
        "#;
        let cfg_custom = AppConfig::parse_toml(toml_custom);
        assert!(cfg_custom.station.auto_pull_tic);
        assert_eq!(cfg_custom.station.tic_pull_interval_secs, 25);

        let toml_min = r#"
        [station]
        tic_pull_interval_secs = 1
        "#;
        assert_eq!(
            AppConfig::parse_toml(toml_min)
                .station
                .tic_pull_interval_secs,
            1
        );

        let toml_zero = r#"
        [station]
        tic_pull_interval_secs = 0
        "#;
        assert_eq!(
            AppConfig::parse_toml(toml_zero)
                .station
                .tic_pull_interval_secs,
            DEFAULT_TIC_PULL_INTERVAL_SECS
        );

        let toml_negative = r#"
        [station]
        tic_pull_interval_secs = -5
        "#;
        assert_eq!(
            AppConfig::parse_toml(toml_negative)
                .station
                .tic_pull_interval_secs,
            DEFAULT_TIC_PULL_INTERVAL_SECS
        );
    }

    #[test]
    fn test_station_force_fm1_parsing() {
        let default_cfg = AppConfig::default();
        assert!(default_cfg.station.force_fm1);

        let toml_false = r#"
        [station]
        force_fm1 = false
        "#;
        assert!(!AppConfig::parse_toml(toml_false).station.force_fm1);

        let toml_zero = r#"
        [station]
        force_fm1 = "0"
        "#;
        assert!(!AppConfig::parse_toml(toml_zero).station.force_fm1);

        let toml_true = r#"
        [station]
        force_fm1 = "true"
        "#;
        assert!(AppConfig::parse_toml(toml_true).station.force_fm1);
    }

    #[test]
    fn test_custom_firmware_section_and_auto_sync_eeprom_energy() {
        let default_cfg = AppConfig::default();
        assert!(default_cfg.station.auto_sync_eeprom_energy);

        let toml_station = r#"
        [station]
        custom_firmware = true
        auto_sync_eeprom_energy = false
        "#;
        let cfg1 = AppConfig::parse_toml(toml_station);
        assert!(cfg1.station.custom_firmware);
        assert!(!cfg1.station.auto_sync_eeprom_energy);

        // Also supported under dedicated [custom_firmware] alias section
        let toml_custom_section = r#"
        [custom_firmware]
        custom_firmware = true
        auto_pull_tic = true
        tic_pull_interval_secs = 5
        auto_voltage_from_tic = false
        auto_sync_eeprom_energy = false
        "#;
        let cfg2 = AppConfig::parse_toml(toml_custom_section);
        assert!(cfg2.station.custom_firmware);
        assert!(cfg2.station.auto_pull_tic);
        assert_eq!(cfg2.station.tic_pull_interval_secs, 5);
        assert!(!cfg2.station.auto_voltage_from_tic);
        assert!(!cfg2.station.auto_sync_eeprom_energy);
    }
}
