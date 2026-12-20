use chrono::{Duration, Local, NaiveDate};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::fs::{self, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::{
    Mutex, OnceLock,
    atomic::{AtomicBool, AtomicI64, AtomicU8, AtomicU64, AtomicUsize, Ordering},
};
use tokio::sync::broadcast;

/// Structured log entry suitable for real-time streaming and Web UI rendering.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LogEntry {
    pub id: u64,
    pub timestamp: String,
    pub category: String, // "SERIAL_RX", "SERIAL_TX", "API", "UI", "SYS", "DEBUG", "TRACE", etc.
    #[serde(default)]
    pub side: Option<u8>, // Some(1), Some(2), or None
    pub level: String,    // "INFO", "DEBUG", "WARN", "ERROR"
    pub message: String,
}

/// Hierarchical log levels for filtering.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[repr(u8)]
pub enum LogLevel {
    Error = 1,
    Warn = 2,
    Info = 3,
    Debug = 4,
    Trace = 5,
}

impl LogLevel {
    pub fn as_str(&self) -> &'static str {
        match self {
            LogLevel::Error => "ERROR",
            LogLevel::Warn => "WARN",
            LogLevel::Info => "INFO",
            LogLevel::Debug => "DEBUG",
            LogLevel::Trace => "TRACE",
        }
    }

    pub fn from_str_loose(s: &str) -> Option<Self> {
        match s.trim().to_uppercase().as_str() {
            "ERROR" => Some(LogLevel::Error),
            "WARN" | "WARNING" => Some(LogLevel::Warn),
            "INFO" => Some(LogLevel::Info),
            "DEBUG" => Some(LogLevel::Debug),
            "TRACE" => Some(LogLevel::Trace),
            _ => None,
        }
    }

    pub fn from_u8(val: u8) -> Self {
        match val {
            1 => LogLevel::Error,
            2 => LogLevel::Warn,
            4 => LogLevel::Debug,
            5 => LogLevel::Trace,
            _ => LogLevel::Info,
        }
    }
}

pub const DEFAULT_LOG_RETENTION_DAYS: i64 = 7;
static LOG_RETENTION_DAYS: AtomicI64 = AtomicI64::new(DEFAULT_LOG_RETENTION_DAYS);
/// File logging remains inactive until [`init`] is called so unit tests and
/// library callers never create `./logs` directories unexpectedly.
static FILE_LOGGING_ACTIVE: AtomicBool = AtomicBool::new(false);

fn is_file_logging_enabled() -> bool {
    FILE_LOGGING_ACTIVE.load(Ordering::Relaxed) && get_log_retention_days() > 0
}

/// Returns the configured log file retention in days (`0` means file logging is disabled).
pub fn get_log_retention_days() -> i64 {
    LOG_RETENTION_DAYS.load(Ordering::Relaxed)
}

/// Sets the log file retention in days (`0` disables writing daily log files to disk).
pub fn set_log_retention_days(days: i64) {
    LOG_RETENTION_DAYS.store(days.max(0), Ordering::Relaxed);
}
/// Threshold in bytes before warning that a daily log file is growing large (10 MB).
pub const LOG_WARN_THRESHOLD_BYTES: u64 = 10 * 1024 * 1024;

/// Evaluates whether a daily log file has exceeded the size warning threshold.
/// Returns `Some((warned_mb, size_mb))` if a warning should be emitted.
pub fn should_warn_file_size(len: u64, last_warned_mb: u64) -> Option<(u64, f64)> {
    if len >= LOG_WARN_THRESHOLD_BYTES {
        let current_mb = len / (1024 * 1024);
        if (last_warned_mb == 0 && current_mb >= 10) || current_mb >= last_warned_mb + 10 {
            let size_mb = len as f64 / (1024.0 * 1024.0);
            return Some((current_mb, size_mb));
        }
    }
    None
}

static IS_DUAL_STATION: AtomicBool = AtomicBool::new(false);

/// Sets whether the station is operating in dual charge point mode.
pub fn set_dual_station(dual: bool) {
    IS_DUAL_STATION.store(dual, Ordering::Relaxed);
}

/// Returns true if the station is operating in dual charge point mode.
pub fn is_dual_station() -> bool {
    IS_DUAL_STATION.load(Ordering::Relaxed)
}

static LAST_WARNED_MB: AtomicU64 = AtomicU64::new(0);
static WRITE_COUNT: AtomicU64 = AtomicU64::new(0);
static IS_CHECKING_SIZE: AtomicBool = AtomicBool::new(false);
static LOG_FILE_MUTEX: Mutex<()> = Mutex::new(());
static CONFIGURED_LOG_LEVEL: AtomicU8 = AtomicU8::new(LogLevel::Info as u8);
static CURRENT_LOG_DATE: Mutex<Option<String>> = Mutex::new(None);
static RECENT_LOGS: Mutex<VecDeque<LogEntry>> = Mutex::new(VecDeque::new());
static NEXT_ID: AtomicU64 = AtomicU64::new(1);
pub const DEFAULT_MAX_RECENT_LOGS: usize = 500;
static MAX_RECENT_LOGS: AtomicUsize = AtomicUsize::new(DEFAULT_MAX_RECENT_LOGS);

/// Configures the maximum number of log entries kept in RAM for the Web console.
/// When set to `0`, no logs are stored in RAM or broadcast to the Web console
/// (logs are still written to disk files).
pub fn set_max_recent_logs(max: usize) {
    MAX_RECENT_LOGS.store(max, Ordering::Relaxed);
    let mut guard = RECENT_LOGS.lock().unwrap_or_else(|e| e.into_inner());
    if max == 0 {
        guard.clear();
    } else {
        while guard.len() > max {
            guard.pop_front();
        }
    }
}

/// Returns the configured maximum number of log entries kept in RAM for the Web console.
pub fn get_max_recent_logs() -> usize {
    MAX_RECENT_LOGS.load(Ordering::Relaxed)
}

/// Returns current configured log level.
pub fn get_log_level() -> LogLevel {
    LogLevel::from_u8(CONFIGURED_LOG_LEVEL.load(Ordering::Relaxed))
}

/// Sets log level dynamically.
pub fn set_log_level(level: LogLevel) {
    CONFIGURED_LOG_LEVEL.store(level as u8, Ordering::Relaxed);
    println!("[Logger] Log level set to: {}", level.as_str());
}

fn get_broadcast_sender() -> &'static broadcast::Sender<LogEntry> {
    static SENDER: OnceLock<broadcast::Sender<LogEntry>> = OnceLock::new();
    SENDER.get_or_init(|| {
        let (tx, _rx) = broadcast::channel(500);
        tx
    })
}

/// Subscribes to the live log stream.
pub fn subscribe() -> broadcast::Receiver<LogEntry> {
    get_broadcast_sender().subscribe()
}

/// Retrieves a snapshot of the most recent in-memory logs.
pub fn get_recent_logs() -> Vec<LogEntry> {
    let guard = RECENT_LOGS.lock().unwrap_or_else(|e| e.into_inner());
    guard.iter().cloned().collect()
}

static CUSTOM_LOG_DIR: Mutex<Option<String>> = Mutex::new(None);

/// Overrides the log directory (primarily for testing or custom configuration from greenup.toml).
pub fn set_custom_log_dir(dir: Option<String>) {
    *CUSTOM_LOG_DIR.lock().unwrap_or_else(|e| e.into_inner()) = dir;
}

/// Returns the configured log directory.
/// Checks custom override, local `logs/`, or `/opt/greenup-link/logs/`.
pub fn get_log_dir() -> String {
    if let Some(ref dir) = *CUSTOM_LOG_DIR.lock().unwrap_or_else(|e| e.into_inner()) {
        return dir.clone();
    }
    if Path::new("logs").exists() {
        return "logs".to_string();
    }
    if Path::new("/opt/greenup-link/logs").exists() {
        return "/opt/greenup-link/logs".to_string();
    }
    "logs".to_string()
}

/// Returns the path of today's log file, or `None` if file logging is disabled (`log_retention_days == 0`).
pub fn get_log_file_path() -> Option<String> {
    if !is_file_logging_enabled() {
        return None;
    }
    let today = Local::now().format("%Y-%m-%d").to_string();
    let dir = get_log_dir();
    Some(format!("{}/greenup_{}.log", dir, today))
}

/// Reads the current daily log file content or returns recent in-memory logs formatted as text.
pub fn get_current_log_content() -> (String, String) {
    let today = Local::now().format("%Y-%m-%d").to_string();
    let filename = format!("greenup_{}.log", today);

    if is_file_logging_enabled() {
        let dir = get_log_dir();
        let path = format!("{}/{}", dir, filename);

        if let Ok(content) = fs::read_to_string(&path) {
            return (filename, content);
        }
    }

    // Fallback: format recent in-memory logs
    let recent = get_recent_logs();
    let mut out = String::new();
    for entry in recent {
        let side_tag = if is_dual_station() {
            entry
                .side
                .map(|s| format!(" [SIDE{}]", s))
                .unwrap_or_default()
        } else {
            String::new()
        };
        out.push_str(&format!(
            "[{}] [{}] [{}]{} {}\n",
            entry.timestamp, entry.level, entry.category, side_tag, entry.message
        ));
    }
    (filename, out)
}

/// Cleans up log files older than the configured retention period.
fn cleanup_old_logs(log_dir: &str) {
    let retention_days = get_log_retention_days();
    if retention_days <= 0 {
        return;
    }
    let cutoff = Local::now().date_naive() - Duration::days(retention_days);
    if let Ok(entries) = fs::read_dir(log_dir) {
        for entry in entries.flatten() {
            if let Ok(file_name) = entry.file_name().into_string()
                && file_name.starts_with("greenup_")
                && file_name.ends_with(".log")
            {
                let date_part = file_name
                    .trim_start_matches("greenup_")
                    .trim_end_matches(".log");
                if let Ok(file_date) = NaiveDate::parse_from_str(date_part, "%Y-%m-%d")
                    && file_date < cutoff
                {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
    }
}

/// Ensures the daily log file is open, rotating when midnight passes.
fn get_or_rotate_daily_file() -> String {
    let today = Local::now().format("%Y-%m-%d").to_string();
    let dir = get_log_dir();
    let path = format!("{}/greenup_{}.log", dir, today);

    let mut guard = CURRENT_LOG_DATE.lock().unwrap_or_else(|e| e.into_inner());
    let is_new_day = match *guard {
        Some(ref date) => date != &today,
        None => true,
    };

    if is_new_day {
        *guard = Some(today.clone());
        let _ = fs::create_dir_all(&dir);
        cleanup_old_logs(&dir);
        LAST_WARNED_MB.store(0, Ordering::Relaxed);

        // Write daily header if newly created
        if !Path::new(&path).exists()
            && let Ok(mut f) = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&path)
        {
            let _ = writeln!(f, "=== GreenUp Log started on {} ===", today);
        }
    }

    path
}

/// Parses a single formatted line from the daily log file into a [`LogEntry`].
pub fn parse_log_line(line: &str, id: u64) -> LogEntry {
    let trimmed = line.trim();
    if trimmed.starts_with('[')
        && let Some(first_end) = trimmed.find(']')
    {
        let full_ts = &trimmed[1..first_end];
        let time_str = if let Some(space_idx) = full_ts.find(' ') {
            full_ts[space_idx + 1..].to_string()
        } else {
            full_ts.to_string()
        };

        let rest = trimmed[first_end + 1..].trim();
        if rest.starts_with('[')
            && let Some(second_end) = rest.find(']')
        {
            let level_str = &rest[1..second_end];
            let rest2 = rest[second_end + 1..].trim();

            if rest2.starts_with('[')
                && let Some(third_end) = rest2.find(']')
            {
                let cat_str = &rest2[1..third_end];
                let mut remainder = rest2[third_end + 1..].trim_end();
                if let Some(after_space) = remainder.strip_prefix(' ') {
                    remainder = after_space;
                }

                let mut side = None;
                if remainder.starts_with("[SIDE")
                    && let Some(side_end) = remainder.find(']')
                {
                    let side_str = &remainder[5..side_end];
                    side = side_str.parse::<u8>().ok();
                    remainder = remainder[side_end + 1..].trim_end();
                    if let Some(after_space) = remainder.strip_prefix(' ') {
                        remainder = after_space;
                    }
                }

                return LogEntry {
                    id,
                    timestamp: time_str,
                    category: cat_str.to_string(),
                    side,
                    level: level_str.to_string(),
                    message: remainder.to_string(),
                };
            }
        }
    }

    // Fallback for non-standard lines
    LogEntry {
        id,
        timestamp: Local::now().format("%H:%M:%S%.3f").to_string(),
        category: "SYS".to_string(),
        side: None,
        level: "INFO".to_string(),
        message: trimmed.to_string(),
    }
}

/// Pre-populates the in-memory ring buffer with up to MAX_RECENT_LOGS from the daily log file.
/// Seeks directly to the last 128 KB of the file to guarantee instantaneous startup (< 1ms)
/// even if log files have grown large.
pub fn preload_recent_logs_from_file(path: &str) {
    let mut file = match fs::File::open(path) {
        Ok(f) => f,
        Err(_) => return,
    };

    let file_len = match file.metadata().map(|m| m.len()) {
        Ok(len) => len,
        Err(_) => return,
    };

    if file_len == 0 {
        return;
    }

    const TAIL_BUFFER_BYTES: u64 = 128 * 1024; // 128 KB
    let seek_offset = file_len.saturating_sub(TAIL_BUFFER_BYTES);

    if seek_offset > 0 && file.seek(SeekFrom::Start(seek_offset)).is_err() {
        return;
    }

    let mut buf = Vec::new();
    if file.read_to_end(&mut buf).is_err() {
        return;
    }

    let content = String::from_utf8_lossy(&buf);
    let mut lines_iter = content.lines();

    // If we seeked into the middle of the file, skip the partially-sliced first line
    if seek_offset > 0 {
        let _ = lines_iter.next();
    }

    let valid_lines: Vec<&str> = lines_iter
        .map(|l| l.trim())
        .filter(|l| !l.is_empty() && !l.starts_with("==="))
        .collect();

    let max_recent = MAX_RECENT_LOGS.load(Ordering::Relaxed);
    if max_recent == 0 {
        return;
    }

    if !valid_lines.is_empty() {
        let start = valid_lines.len().saturating_sub(max_recent);
        let slice = &valid_lines[start..];

        let mut guard = RECENT_LOGS.lock().unwrap_or_else(|e| e.into_inner());
        guard.clear();

        let mut current_id = 1;
        for line in slice {
            guard.push_back(parse_log_line(line, current_id));
            current_id += 1;
        }
        NEXT_ID.store(current_id, Ordering::Relaxed);
    }
}

/// Initializes the logger and sets initial log level from environment.
pub fn init() {
    // Initialize level from GREENUP_LOG_LEVEL or GREENUP_DEBUG
    if let Ok(val) = std::env::var("GREENUP_LOG_LEVEL") {
        if let Some(level) = LogLevel::from_str_loose(&val) {
            set_log_level(level);
        }
    } else if std::env::var("GREENUP_DEBUG").is_ok() {
        set_log_level(LogLevel::Debug);
    } else {
        set_log_level(LogLevel::Info);
    }

    let retention_days = get_log_retention_days();
    if retention_days <= 0 {
        FILE_LOGGING_ACTIVE.store(false, Ordering::Relaxed);
        println!(
            "[Logger] File logging disabled (log_retention_days=0, in-memory ring buffer & stdout only, level: {})",
            get_log_level().as_str()
        );
        return;
    }

    FILE_LOGGING_ACTIVE.store(true, Ordering::Relaxed);
    let dir = get_log_dir();
    let _ = fs::create_dir_all(&dir);

    let initial_path = get_or_rotate_daily_file();
    println!(
        "[Logger] Daily rolling log active: {} (level: {}, retention: {}d)",
        initial_path,
        get_log_level().as_str(),
        retention_days
    );

    // Preload recent logs from daily log file so Web UI console has history after reboot/restart
    preload_recent_logs_from_file(&initial_path);

    // Check if initial log file already exceeds threshold
    if let Ok(meta) = fs::metadata(&initial_path)
        && let Some((current_mb, size_mb)) =
            should_warn_file_size(meta.len(), LAST_WARNED_MB.load(Ordering::Relaxed))
    {
        LAST_WARNED_MB.store(current_mb, Ordering::Relaxed);
        warn(
            "SYS",
            &format!(
                "Daily log file exceeds {} MB ({:.1} MB). Storage usage will increase while DEBUG/TRACE is active.",
                current_mb, size_mb
            ),
        );
    }
}

/// Writes an entry with an optional charge point side (1 or 2).
pub fn log_with_level_side(category: &str, side: Option<u8>, level: LogLevel, message: &str) {
    let configured_level = get_log_level();
    if level > configured_level {
        return;
    }

    let now = Local::now();
    let time_str = now.format("%H:%M:%S%.3f").to_string();
    let full_timestamp = now.format("%Y-%m-%d %H:%M:%S%.3f");

    let side_tag = if is_dual_station() {
        side.map(|s| format!(" [SIDE{}]", s)).unwrap_or_default()
    } else {
        String::new()
    };
    let entry_text = format!(
        "[{}] [{}] [{}]{} {}",
        full_timestamp,
        level.as_str(),
        category,
        side_tag,
        message
    );

    // Console output
    println!("{}", entry_text);

    // Daily file output (skipped when log_retention_days == 0)
    let mut warning_to_emit: Option<(u64, f64)> = None;

    if is_file_logging_enabled() {
        let _file_guard = LOG_FILE_MUTEX.lock().unwrap_or_else(|e| e.into_inner());
        let path = get_or_rotate_daily_file();
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path) {
            let _ = writeln!(f, "{}", entry_text);
            let _ = f.flush();

            let count = WRITE_COUNT.fetch_add(1, Ordering::Relaxed);
            if count.is_multiple_of(256) && !IS_CHECKING_SIZE.swap(true, Ordering::SeqCst) {
                if let Ok(meta) = f.metadata()
                    && let Some((current_mb, size_mb)) =
                        should_warn_file_size(meta.len(), LAST_WARNED_MB.load(Ordering::Relaxed))
                {
                    LAST_WARNED_MB.store(current_mb, Ordering::Relaxed);
                    warning_to_emit = Some((current_mb, size_mb));
                }
                IS_CHECKING_SIZE.store(false, Ordering::SeqCst);
            }
        }
    }

    let max_recent = MAX_RECENT_LOGS.load(Ordering::Relaxed);
    if max_recent > 0 {
        let log_item = LogEntry {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            timestamp: time_str,
            category: category.to_string(),
            side,
            level: level.as_str().to_string(),
            message: message.to_string(),
        };

        // Store in in-memory ring buffer (up to max_recent lines for the Web console)
        {
            let mut guard = RECENT_LOGS.lock().unwrap_or_else(|e| e.into_inner());
            while guard.len() >= max_recent {
                guard.pop_front();
            }
            guard.push_back(log_item.clone());
        }

        // Broadcast to SSE subscribers
        let _ = get_broadcast_sender().send(log_item);
    }

    if let Some((warned_mb, size_mb)) = warning_to_emit {
        let warn_msg = format!(
            "Daily log file exceeds {} MB ({:.1} MB). Storage usage will increase while DEBUG/TRACE is active.",
            warned_mb, size_mb
        );
        log_with_level("SYS", LogLevel::Warn, &warn_msg);
    }
}

/// Writes an entry to stdout, daily log file, ring buffer, and live SSE broadcast with an explicit category and level.
pub fn log_with_level(category: &str, level: LogLevel, message: &str) {
    log_with_level_side(category, None, level, message);
}

/// Convenience logging for serial port communication tagged with a side (1 or 2).
pub fn log_side(category: &str, side: u8, message: &str) {
    let level = match category {
        "TRACE" => LogLevel::Trace,
        "DEBUG" | "SERIAL_TX" | "SERIAL_RX" => LogLevel::Debug,
        "WARN" => LogLevel::Warn,
        "ERROR" => LogLevel::Error,
        _ => LogLevel::Info,
    };
    log_with_level_side(category, Some(side), level, message);
}

/// Convenience function for logging at ERROR level.
pub fn error(category: &str, message: &str) {
    log_with_level(category, LogLevel::Error, message);
}

/// Convenience function for logging at WARN level.
pub fn warn(category: &str, message: &str) {
    log_with_level(category, LogLevel::Warn, message);
}

/// Convenience function for logging at INFO level.
pub fn info(category: &str, message: &str) {
    log_with_level(category, LogLevel::Info, message);
}

/// Convenience function for logging at DEBUG level.
pub fn debug(category: &str, message: &str) {
    log_with_level(category, LogLevel::Debug, message);
}

/// Convenience function for logging at TRACE level.
pub fn trace(category: &str, message: &str) {
    log_with_level(category, LogLevel::Trace, message);
}

/// Writes an entry to stdout, daily log file, ring buffer, and live SSE broadcast (inferring level from category/content).
pub fn log(category: &str, message: &str) {
    let level_enum = match category {
        "DEBUG" | "SERIAL_TX" | "SERIAL_RX" => LogLevel::Debug,
        "TRACE" => LogLevel::Trace,
        "ERROR" => LogLevel::Error,
        "WARN" => LogLevel::Warn,
        _ => {
            if message.to_lowercase().contains("error") {
                LogLevel::Error
            } else {
                LogLevel::Info
            }
        }
    };

    log_with_level(category, level_enum, message);
}
#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    static LOGGER_TEST_LOCK: Mutex<()> = Mutex::new(());

    pub(crate) struct LoggerTestGuard(#[allow(dead_code)] std::sync::MutexGuard<'static, ()>);

    impl LoggerTestGuard {
        pub(crate) fn acquire() -> Self {
            let guard = LOGGER_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            FILE_LOGGING_ACTIVE.store(false, Ordering::Relaxed);
            set_log_level(LogLevel::Info);
            set_log_retention_days(DEFAULT_LOG_RETENTION_DAYS);
            set_max_recent_logs(DEFAULT_MAX_RECENT_LOGS);
            set_custom_log_dir(None);
            RECENT_LOGS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear();
            Self(guard)
        }
    }

    impl Drop for LoggerTestGuard {
        fn drop(&mut self) {
            FILE_LOGGING_ACTIVE.store(false, Ordering::Relaxed);
            set_log_level(LogLevel::Info);
            set_log_retention_days(DEFAULT_LOG_RETENTION_DAYS);
            set_max_recent_logs(DEFAULT_MAX_RECENT_LOGS);
            set_custom_log_dir(None);
        }
    }

    #[test]
    fn test_should_warn_file_size() {
        // Below 10 MB: no warning
        assert_eq!(should_warn_file_size(5 * 1024 * 1024, 0), None);
        assert_eq!(should_warn_file_size(9 * 1024 * 1024 + 500_000, 0), None);

        // At or above 10 MB for the first time: warning emitted
        assert_eq!(should_warn_file_size(10 * 1024 * 1024, 0), Some((10, 10.0)));
        let warn_10_5 = should_warn_file_size((10.5 * 1024.0 * 1024.0) as u64, 0);
        assert!(warn_10_5.is_some());
        assert_eq!(warn_10_5.unwrap().0, 10);

        // Already warned at 10 MB, below next 10 MB step: no warning
        assert_eq!(should_warn_file_size(15 * 1024 * 1024, 10), None);
        assert_eq!(should_warn_file_size(19 * 1024 * 1024, 10), None);

        // Reaching next 10 MB step (20 MB): warning emitted
        assert_eq!(
            should_warn_file_size(20 * 1024 * 1024, 10),
            Some((20, 20.0))
        );
    }

    #[test]
    fn test_log_level_parsing() {
        assert_eq!(LogLevel::from_str_loose("info"), Some(LogLevel::Info));
        assert_eq!(LogLevel::from_str_loose("DEBUG"), Some(LogLevel::Debug));
        assert_eq!(LogLevel::from_str_loose("warn"), Some(LogLevel::Warn));
        assert_eq!(LogLevel::from_str_loose("warning"), Some(LogLevel::Warn));
        assert_eq!(LogLevel::from_str_loose("error"), Some(LogLevel::Error));
        assert_eq!(LogLevel::from_str_loose("trace"), Some(LogLevel::Trace));
        assert_eq!(LogLevel::from_str_loose("invalid"), None);
    }

    #[test]
    fn test_parse_log_line() {
        // Standard line without side
        let line1 = "[2026-11-02 20:04:26.927] [INFO] [SERIAL_TX] T2COK";
        let entry1 = parse_log_line(line1, 42);
        assert_eq!(entry1.id, 42);
        assert_eq!(entry1.timestamp, "20:04:26.927");
        assert_eq!(entry1.level, "INFO");
        assert_eq!(entry1.category, "SERIAL_TX");
        assert_eq!(entry1.side, None);
        assert_eq!(entry1.message, "T2COK");

        // Line with dual side tag
        let line2 = "[2026-11-02 20:04:27.010] [INFO] [SERIAL_RX] [SIDE2] State:C";
        let entry2 = parse_log_line(line2, 43);
        assert_eq!(entry2.id, 43);
        assert_eq!(entry2.timestamp, "20:04:27.010");
        assert_eq!(entry2.level, "INFO");
        assert_eq!(entry2.category, "SERIAL_RX");
        assert_eq!(entry2.side, Some(2));
        assert_eq!(entry2.message, "State:C");

        // Fallback for header line or non-bracketed line
        let line3 = "=== GreenUp Log started on 2026-11-02 ===";
        let entry3 = parse_log_line(line3, 44);
        assert_eq!(entry3.id, 44);
        assert_eq!(entry3.category, "SYS");
        assert_eq!(entry3.message, "=== GreenUp Log started on 2026-11-02 ===");

        // Preserves leading indentation in message (e.g. ASCII-art startup banner)
        let line4 = "[2026-12-07 23:32:29.383] [INFO] [SYS]      ▄▄█▀     ";
        let entry4 = parse_log_line(line4, 45);
        assert_eq!(entry4.message, "     ▄▄█▀");
    }

    #[test]
    fn test_preload_recent_logs_tail() {
        let _guard = LoggerTestGuard::acquire();
        let temp_dir = std::env::temp_dir();
        let test_file = temp_dir.join("test_greenup_seek_preload.log");

        // Write 600 lines
        let mut f = fs::File::create(&test_file).unwrap();
        writeln!(f, "=== GreenUp Log started on 2026-11-02 ===").unwrap();
        for i in 1..=600 {
            writeln!(
                f,
                "[2026-11-02 20:00:00.{:03}] [INFO] [SERIAL_TX] Message number {}",
                i % 1000,
                i
            )
            .unwrap();
        }
        drop(f);

        preload_recent_logs_from_file(test_file.to_str().unwrap());

        let logs = get_recent_logs();
        // Should keep at most 500 lines
        assert_eq!(logs.len(), 500);
        // The first kept log should be number 101
        assert_eq!(logs.first().unwrap().message, "Message number 101");
        // The last kept log should be number 600
        assert_eq!(logs.last().unwrap().message, "Message number 600");

        let _ = fs::remove_file(test_file);
    }

    #[test]
    fn test_in_memory_logs_filtered_by_log_level() {
        let _guard = LoggerTestGuard::acquire();
        set_log_level(LogLevel::Info);
        {
            let mut guard = RECENT_LOGS.lock().unwrap_or_else(|e| e.into_inner());
            guard.clear();
        }

        trace("TRACE_CAT", "Test filtered trace log message");
        debug("DEBUG_CAT", "Test filtered debug log message");
        info("INFO_CAT", "Test visible info log message");

        let logs = get_recent_logs();
        assert!(
            !logs
                .iter()
                .any(|l| l.message == "Test filtered trace log message")
        );
        assert!(
            !logs
                .iter()
                .any(|l| l.message == "Test filtered debug log message")
        );
        assert!(
            logs.iter()
                .any(|l| l.message == "Test visible info log message")
        );
    }

    #[test]
    fn test_log_retention_zero_disables_file_writing() {
        let _guard = LoggerTestGuard::acquire();
        let temp_dir = std::env::temp_dir().join("test_greenup_no_file_logs");
        let _ = fs::remove_dir_all(&temp_dir);

        set_custom_log_dir(Some(temp_dir.to_string_lossy().to_string()));
        set_log_retention_days(0);
        set_log_level(LogLevel::Info);

        assert_eq!(get_log_file_path(), None);
        info("SYS", "In-memory only log message");

        assert!(
            !temp_dir.exists(),
            "Log directory should not be created when log_retention_days is 0"
        );
        let logs = get_recent_logs();
        assert!(
            logs.iter()
                .any(|l| l.message == "In-memory only log message")
        );

        // Restore defaults for other tests
        set_log_retention_days(DEFAULT_LOG_RETENTION_DAYS);
        set_custom_log_dir(None);
    }

    #[test]
    fn test_max_recent_logs_zero_disables_ram_buffer() {
        let _guard = LoggerTestGuard::acquire();
        set_log_level(LogLevel::Info);
        set_max_recent_logs(0);

        info("TEST_CAT", "Should not be stored in RAM");
        assert!(get_recent_logs().is_empty());

        // Restore default for subsequent tests
        set_max_recent_logs(DEFAULT_MAX_RECENT_LOGS);
    }
}
