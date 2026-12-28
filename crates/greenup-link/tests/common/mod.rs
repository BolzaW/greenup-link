#![allow(dead_code)]

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Once};
use std::time::{Duration, Instant};

use greenup_driver::{logger, SerialOptions, SerialStatus, SharedDriver};
use greenup_link::config::{HttpConfig, MqttConfig};
use greenup_link::session::SessionStore;
use greenup_link::station::{AppState, StationManager, StationSnapshot};
use greenup_simulator::engine::EngineConfig;
use greenup_simulator::profile::FirmwareProfile;
use greenup_simulator::pty::PtyPair;
use greenup_simulator::worker::{AtmegaWorker, UserEvent};
use serde::de::DeserializeOwned;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, Notify};
use tokio::task::JoinHandle;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(1);
static LOGGER_INIT: Once = Once::new();

pub struct TempDirGuard {
    pub path: PathBuf,
    pub sessions_dir: PathBuf,
}

impl TempDirGuard {
    pub fn new(prefix: &str) -> Self {
        let id = TEMP_COUNTER.fetch_add(1, Ordering::SeqCst);
        let path = std::env::temp_dir().join(format!(
            "greenup_e2e_{}_{}_{}",
            prefix,
            std::process::id(),
            id
        ));
        let sessions_dir = path.join("sessions");
        let _ = std::fs::create_dir_all(&sessions_dir);
        Self { path, sessions_dir }
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

#[derive(Debug, Clone)]
pub struct TestRigOptions {
    pub reference: String,
    pub custom_firmware: bool,
    pub firmware_profile: Option<FirmwareProfile>,
    pub initial_eeprom_sessions: u32,
    pub initial_eeprom_energy_wh: u32,
    pub auto_sync_eeprom_energy: bool,
    pub link_custom_firmware: Option<bool>,
    pub auto_pull_tic: bool,
    pub tic_pull_interval_secs: u64,
    pub force_fm1: bool,
    pub auto_voltage_from_tic: bool,
    pub tic_phase_order: [u8; 3],
    pub dual_port: bool,
    pub auto_dual_port: bool,
    pub sniffer_mode: bool,
    pub api_token: Option<String>,
    pub kiosk_mode: bool,
    pub local_override_disable_lock_secs: i64,
    pub watchdog_timeout_secs: u64,
    pub enable_sessions: bool,
    pub enable_mqtt: bool,
    pub mqtt_username: Option<String>,
    pub mqtt_password: Option<String>,
    pub mqtt_base_topic: String,
    pub mqtt_ha_discovery: bool,
    pub dip_switches: Option<[bool; 4]>,
}

impl Default for TestRigOptions {
    fn default() -> Self {
        Self {
            reference: "058042".to_string(),
            custom_firmware: false,
            firmware_profile: None,
            initial_eeprom_sessions: 0,
            initial_eeprom_energy_wh: 0,
            auto_sync_eeprom_energy: true,
            link_custom_firmware: None,
            auto_pull_tic: false,
            tic_pull_interval_secs: greenup_link::config::DEFAULT_TIC_PULL_INTERVAL_SECS,
            force_fm1: true,
            auto_voltage_from_tic: true,
            tic_phase_order: greenup_link::config::DEFAULT_TIC_PHASE_ORDER,
            dual_port: false,
            auto_dual_port: false,
            sniffer_mode: false,
            api_token: None,
            kiosk_mode: false,
            local_override_disable_lock_secs: 30,
            watchdog_timeout_secs: 15,
            enable_sessions: true,
            enable_mqtt: false,
            mqtt_username: None,
            mqtt_password: None,
            mqtt_base_topic: "greenup".to_string(),
            mqtt_ha_discovery: true,
            dip_switches: None,
        }
    }
}

impl TestRigOptions {
    pub fn stock(reference: &str) -> Self {
        Self {
            reference: reference.to_string(),
            ..Default::default()
        }
    }

    pub fn custom(reference: &str) -> Self {
        Self {
            reference: reference.to_string(),
            custom_firmware: true,
            ..Default::default()
        }
    }

    pub fn custom_v00_11_92(reference: &str) -> Self {
        Self {
            reference: reference.to_string(),
            custom_firmware: true,
            firmware_profile: Some(FirmwareProfile::CustomV00_11_92),
            ..Default::default()
        }
    }
}

pub struct TestRig {
    pub temp: TempDirGuard,
    pub sessions: Arc<SessionStore>,
    pub station: Arc<StationManager>,
    pub driver1: SharedDriver,
    pub driver2: Option<SharedDriver>,
    pub worker1: AtmegaWorker,
    pub worker2: Option<AtmegaWorker>,
    pub http_addr: SocketAddr,
    pub http_cfg: HttpConfig,
    pub mqtt_broker: Option<TestMqttBroker>,
    handles: Vec<JoinHandle<()>>,
    _worker_handles: Vec<JoinHandle<()>>,
    _dual_p2_pty_guard: Option<PtyPair>,
    stopped: Arc<AtomicBool>,
}

impl TestRig {
    pub async fn start(opts: TestRigOptions) -> Self {
        LOGGER_INIT.call_once(|| {
            logger::set_log_retention_days(0);
            logger::set_max_recent_logs(500);
            logger::set_log_level(logger::LogLevel::Debug);
        });

        let temp = TempDirGuard::new("rig");
        let sessions = SessionStore::new_isolated(temp.sessions_dir.clone(), opts.enable_sessions);

        let build_cfg = |side: u8| -> EngineConfig {
            let mut cfg = EngineConfig::for_reference(&opts.reference, side)
                .with_custom_firmware(opts.custom_firmware)
                .with_deterministic_noise(false);
            if let Some(profile) = opts.firmware_profile {
                cfg = cfg.with_firmware_profile(profile);
            }
            if opts.initial_eeprom_sessions > 0 || opts.initial_eeprom_energy_wh > 0 {
                cfg = cfg.with_initial_eeprom_counters(
                    opts.initial_eeprom_sessions,
                    opts.initial_eeprom_energy_wh,
                );
            }
            if let Some(dips) = opts.dip_switches {
                cfg.dip_switches = dips;
            }
            cfg
        };

        let pty1 = PtyPair::new_anonymous().expect("create anonymous pty1");
        let pty1_path = pty1.slave_path.to_string_lossy().into_owned();
        let (worker1, worker1_handle) =
            AtmegaWorker::spawn(pty1, build_cfg(1)).expect("spawn worker1");

        let driver1 = greenup_driver::spawn_port(
            1,
            opts.sniffer_mode,
            SerialOptions {
                port: pty1_path.clone(),
                baud_rate: greenup_driver::ATMEGA_BAUD_RATE,
                timeout_ms: 100,
                watchdog_timeout_secs: opts.watchdog_timeout_secs,
            },
        );
        let p1 = Arc::new(AppState::from_driver_with_sessions(
            driver1.clone(),
            env!("CARGO_PKG_VERSION"),
            sessions.clone(),
        ));
        let link_custom_fw = opts.link_custom_firmware.unwrap_or(opts.custom_firmware);
        p1.set_local_override_disable_lock_secs(opts.local_override_disable_lock_secs);
        p1.set_custom_firmware_enabled(link_custom_fw);
        p1.set_tic_pull_interval_secs(opts.tic_pull_interval_secs);
        p1.set_force_fm1(opts.force_fm1);
        p1.set_auto_voltage_from_tic(opts.auto_voltage_from_tic);
        p1.set_tic_phase_order(opts.tic_phase_order);
        p1.set_auto_sync_eeprom_energy(opts.auto_sync_eeprom_energy);
        p1.start_driver_watcher();

        let mut worker_handles = vec![worker1_handle];
        let mut driver2 = None;
        let mut worker2 = None;
        let mut p2_state = None;
        let dual_p2_pty_guard = None;
        let mut p2_configured_path = None;

        if opts.dual_port {
            let pty2 = PtyPair::new_anonymous().expect("create anonymous pty2");
            let pty2_path = pty2.slave_path.to_string_lossy().into_owned();
            let (w2, w2_handle) = AtmegaWorker::spawn(pty2, build_cfg(2)).expect("spawn worker2");
            worker_handles.push(w2_handle);
            worker2 = Some(w2);

            if opts.auto_dual_port {
                p2_configured_path = Some(pty2_path);
            } else {
                let d2 = greenup_driver::spawn_port(
                    2,
                    opts.sniffer_mode,
                    SerialOptions {
                        port: pty2_path,
                        baud_rate: greenup_driver::ATMEGA_BAUD_RATE,
                        timeout_ms: 100,
                        watchdog_timeout_secs: opts.watchdog_timeout_secs,
                    },
                );
                let p2 = Arc::new(AppState::from_driver_with_sessions(
                    d2.clone(),
                    env!("CARGO_PKG_VERSION"),
                    sessions.clone(),
                ));
                p2.set_local_override_disable_lock_secs(opts.local_override_disable_lock_secs);
                p2.set_custom_firmware_enabled(link_custom_fw);
                p2.set_tic_pull_interval_secs(opts.tic_pull_interval_secs);
                p2.set_force_fm1(opts.force_fm1);
                p2.set_auto_voltage_from_tic(opts.auto_voltage_from_tic);
                p2.set_tic_phase_order(opts.tic_phase_order);
                p2.set_auto_sync_eeprom_energy(opts.auto_sync_eeprom_energy);
                p2.start_driver_watcher();
                driver2 = Some(d2);
                p2_state = Some(p2);
            }
        }

        let station = Arc::new(StationManager::new(p1.clone(), p2_state));

        if opts.dual_port && opts.auto_dual_port {
            station.watch_auto_dual_port(
                Some(pty1_path),
                p2_configured_path,
                opts.watchdog_timeout_secs,
                env!("CARGO_PKG_VERSION").to_string(),
            );
        }

        let mut handles = Vec::new();
        station.set_tic_pull_interval_secs(opts.tic_pull_interval_secs);
        station.set_force_fm1(opts.force_fm1);
        station.set_auto_voltage_from_tic(opts.auto_voltage_from_tic);
        station.set_tic_phase_order(opts.tic_phase_order);
        station.set_auto_sync_eeprom_energy(opts.auto_sync_eeprom_energy);
        if link_custom_fw && opts.auto_pull_tic {
            greenup_link::custom_ext::spawn_tic_info_poller(station.clone());
        }

        let mqtt_broker = if opts.enable_mqtt {
            let broker = TestMqttBroker::start().await;
            let mqtt_cfg = MqttConfig {
                enabled: true,
                broker: format!("127.0.0.1:{}", broker.port),
                username: opts.mqtt_username.clone(),
                password: opts.mqtt_password.clone(),
                base_topic: opts.mqtt_base_topic.clone(),
                ha_discovery: opts.mqtt_ha_discovery,
            };
            greenup_link::mqtt::spawn_mqtt_service(
                station.clone(),
                mqtt_cfg,
                opts.api_token.clone(),
            );
            Some(broker)
        } else {
            None
        };

        let http_cfg = HttpConfig {
            bind: "127.0.0.1:0".to_string(),
            api_token: opts.api_token.clone(),
            kiosk_mode: opts.kiosk_mode,
        };
        let app = greenup_link::api::build_router(station.clone(), http_cfg.clone());
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind ephemeral HTTP port");
        let http_addr = listener.local_addr().expect("http local addr");
        let server_handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        handles.push(server_handle);

        Self {
            temp,
            sessions,
            station,
            driver1,
            driver2,
            worker1,
            worker2,
            http_addr,
            http_cfg,
            mqtt_broker,
            handles,
            _worker_handles: worker_handles,
            _dual_p2_pty_guard: dual_p2_pty_guard,
            stopped: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn is_dual(&self) -> bool {
        self.station.is_dual()
    }

    /// Waits until Point 1 has USB connected, completed its init query burst, and (if dual) Point 2 too.
    pub async fn wait_ready(&self, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        loop {
            let d1_ok = {
                let s = self.driver1.get_snapshot();
                s.usb.status == SerialStatus::UsbConnected && s.usb.init_completed
            };
            let snap = self.station.snapshot();
            let model_ok =
                !snap.station.model.is_empty() && !snap.station.firmware_version.is_empty();
            let d2_ok = if let Some(ref d2) = self.driver2 {
                let s2 = d2.get_snapshot();
                s2.usb.status == SerialStatus::UsbConnected && s2.usb.init_completed
            } else {
                true
            };
            if d1_ok && d2_ok && model_ok {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "Timed out waiting for TestRig readiness (d1={}, model='{}', fw='{}')",
                d1_ok,
                snap.station.model,
                snap.station.firmware_version
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// Waits until TIC baud detection completes on Point 1 (either detected or timed out).
    pub async fn wait_tic_detection_done(&self, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        loop {
            let done = {
                let s = self.driver1.get_snapshot();
                let active = self
                    .driver1
                    .tic_detection
                    .lock()
                    .map(|g| g.is_active)
                    .unwrap_or(false);
                !active && s.atmega.tic_test_b.is_some()
            };
            if done {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "Timed out waiting for TIC detection completion"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Waits until an arbitrary predicate over `StationSnapshot` becomes true.
    pub async fn wait_snapshot<F>(
        &self,
        timeout: Duration,
        description: &str,
        mut pred: F,
    ) -> StationSnapshot
    where
        F: FnMut(&StationSnapshot) -> bool,
    {
        let deadline = Instant::now() + timeout;
        loop {
            let snap = self.station.snapshot();
            if pred(&snap) {
                return snap;
            }
            assert!(
                Instant::now() < deadline,
                "Timed out waiting for snapshot condition '{}'. Last snapshot: {:?}",
                description,
                snap
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    pub async fn wait_connector_state(
        &self,
        side: u8,
        expected: &str,
        timeout: Duration,
    ) -> StationSnapshot {
        self.wait_snapshot(
            timeout,
            &format!("side {} state == {}", side, expected),
            |snap| {
                snap.connectors
                    .iter()
                    .find(|c| c.id == side)
                    .map(|c| c.status.raw_code == expected)
                    .unwrap_or(false)
            },
        )
        .await
    }

    pub async fn wait_connector_charging(&self, side: u8, timeout: Duration) -> StationSnapshot {
        self.wait_snapshot(
            timeout,
            &format!("side {} charging == true", side),
            |snap| {
                snap.connectors
                    .iter()
                    .find(|c| c.id == side)
                    .map(|c| c.status.charging && c.meter.current_a > 1.0)
                    .unwrap_or(false)
            },
        )
        .await
    }

    pub async fn trigger_p1(&self, event: UserEvent) {
        self.worker1
            .trigger(event)
            .await
            .expect("trigger user event on worker1");
    }

    pub async fn trigger_p2(&self, event: UserEvent) {
        self.worker2
            .as_ref()
            .expect("worker2 not started")
            .trigger(event)
            .await
            .expect("trigger user event on worker2");
    }

    pub fn snapshot(&self) -> StationSnapshot {
        self.station.snapshot()
    }

    pub async fn http_request(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> HttpResponse {
        http_request_raw(self.http_addr, method, path, headers, body).await
    }

    pub async fn http_get(&self, path: &str) -> HttpResponse {
        self.http_request("GET", path, &[], &[]).await
    }

    pub async fn http_get_auth(&self, path: &str, headers: &[(&str, &str)]) -> HttpResponse {
        self.http_request("GET", path, headers, &[]).await
    }

    pub async fn http_post_json(
        &self,
        path: &str,
        json_body: &str,
        headers: &[(&str, &str)],
    ) -> HttpResponse {
        let mut all_headers = vec![("Content-Type", "application/json")];
        all_headers.extend_from_slice(headers);
        self.http_request("POST", path, &all_headers, json_body.as_bytes())
            .await
    }

    pub async fn http_post_text(
        &self,
        path: &str,
        text_body: &str,
        headers: &[(&str, &str)],
    ) -> HttpResponse {
        let mut all_headers = vec![("Content-Type", "text/plain")];
        all_headers.extend_from_slice(headers);
        self.http_request("POST", path, &all_headers, text_body.as_bytes())
            .await
    }

    pub async fn http_delete(&self, path: &str, headers: &[(&str, &str)]) -> HttpResponse {
        self.http_request("DELETE", path, headers, &[]).await
    }

    pub async fn open_sse(&self, path: &str, headers: &[(&str, &str)]) -> SseClient {
        SseClient::connect(self.http_addr, path, headers).await
    }

    pub fn shutdown(&mut self) {
        if self.stopped.swap(true, Ordering::SeqCst) {
            return;
        }
        self.driver1.request_shutdown();
        if let Some(ref d2) = self.driver2 {
            d2.request_shutdown();
        }
        if let Some(p2) = self.station.point2.read().unwrap().as_ref() {
            p2.driver.request_shutdown();
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            let d1_done = self.driver1.is_shutdown_complete();
            let d2_done = self
                .driver2
                .as_ref()
                .map(|d| d.is_shutdown_complete())
                .unwrap_or(true);
            let p2_done = self
                .station
                .point2
                .read()
                .unwrap()
                .as_ref()
                .map(|p| p.driver.is_shutdown_complete())
                .unwrap_or(true);
            if d1_done && d2_done && p2_done {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        for h in self.handles.drain(..) {
            h.abort();
        }
        for h in self._worker_handles.drain(..) {
            h.abort();
        }
        if let Some(ref b) = self.mqtt_broker {
            b.stop();
        }
    }

    pub async fn shutdown_wait(&mut self) {
        self.shutdown();
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    /// Aborts only the simulated ATmega worker tasks while keeping `greenup-driver` active
    /// (used for testing serial silence / watchdog disconnection behavior).
    pub fn abort_worker_only(&mut self) {
        for h in self._worker_handles.drain(..) {
            h.abort();
        }
    }
}

impl Drop for TestRig {
    fn drop(&mut self) {
        self.shutdown();
    }
}

// ============================================================================
// HTTP/1.1 + SSE Client Helpers (Zero External Dependencies)
// ============================================================================

#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: HashMap<String, String>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    pub fn json<T: DeserializeOwned>(&self) -> T {
        serde_json::from_slice(&self.body).unwrap_or_else(|e| {
            panic!(
                "Failed to parse JSON body (status {}): {}\nBody: {}",
                self.status,
                e,
                self.text()
            )
        })
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .get(&name.to_ascii_lowercase())
            .map(|s| s.as_str())
    }
}

pub async fn http_request_raw(
    addr: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> HttpResponse {
    let mut stream = TcpStream::connect(addr)
        .await
        .expect("connect to test HTTP server");

    let mut req = format!(
        "{} {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nContent-Length: {}\r\n",
        method,
        path,
        addr,
        body.len()
    );
    for (k, v) in headers {
        req.push_str(&format!("{}: {}\r\n", k, v));
    }
    req.push_str("\r\n");
    stream
        .write_all(req.as_bytes())
        .await
        .expect("write HTTP request headers");
    if !body.is_empty() {
        stream.write_all(body).await.expect("write HTTP body");
    }
    stream.flush().await.expect("flush HTTP request");

    let mut raw = Vec::new();
    stream
        .read_to_end(&mut raw)
        .await
        .expect("read HTTP response");

    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("valid HTTP response headers delimiter");
    let header_str = String::from_utf8_lossy(&raw[..split]);
    let mut lines = header_str.split("\r\n");
    let status_line = lines.next().expect("HTTP status line");
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .expect("HTTP numeric status");

    let mut resp_headers = HashMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            resp_headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    let raw_body = &raw[split + 4..];
    let body_bytes = if resp_headers
        .get("transfer-encoding")
        .map(|s| s.to_ascii_lowercase().contains("chunked"))
        .unwrap_or(false)
    {
        decode_chunked(raw_body)
    } else if let Some(len) = resp_headers
        .get("content-length")
        .and_then(|s| s.parse::<usize>().ok())
    {
        raw_body[..len.min(raw_body.len())].to_vec()
    } else {
        raw_body.to_vec()
    };

    HttpResponse {
        status,
        headers: resp_headers,
        body: body_bytes,
    }
}

fn decode_chunked(mut data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(pos) = data.windows(2).position(|w| w == b"\r\n") {
        let len_hex = String::from_utf8_lossy(&data[..pos]);
        let size_str = len_hex.split(';').next().unwrap_or("").trim();
        let Ok(size) = usize::from_str_radix(size_str, 16) else {
            break;
        };
        data = &data[pos + 2..];
        if size == 0 {
            break;
        }
        let take = size.min(data.len());
        out.extend_from_slice(&data[..take]);
        data = &data[take..];
        if data.starts_with(b"\r\n") {
            data = &data[2..];
        }
    }
    out
}

#[derive(Debug, Clone)]
pub struct SseEvent {
    pub event: Option<String>,
    pub data: String,
}

pub struct SseClient {
    reader: BufReader<TcpStream>,
}

impl SseClient {
    pub async fn connect(addr: SocketAddr, path: &str, headers: &[(&str, &str)]) -> Self {
        let mut stream = TcpStream::connect(addr).await.expect("connect SSE");
        let mut req = format!(
            "GET {} HTTP/1.1\r\nHost: {}\r\nAccept: text/event-stream\r\nConnection: keep-alive\r\n",
            path, addr
        );
        for (k, v) in headers {
            req.push_str(&format!("{}: {}\r\n", k, v));
        }
        req.push_str("\r\n");
        stream
            .write_all(req.as_bytes())
            .await
            .expect("write SSE request");
        stream.flush().await.expect("flush SSE request");

        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        // Read status line + headers until empty line
        let mut status = 0u16;
        loop {
            line.clear();
            let n = reader.read_line(&mut line).await.expect("read SSE header");
            assert!(n > 0, "SSE connection closed during handshake");
            if status == 0 {
                status = line
                    .split_whitespace()
                    .nth(1)
                    .and_then(|s| s.parse::<u16>().ok())
                    .unwrap_or(0);
            }
            if line == "\r\n" || line == "\n" {
                break;
            }
        }
        assert_eq!(
            status, 200,
            "Expected 200 OK from SSE endpoint, got {}",
            status
        );
        Self { reader }
    }

    pub async fn next_event(&mut self, timeout: Duration) -> Option<SseEvent> {
        let deadline = tokio::time::Instant::from_std(Instant::now() + timeout);
        let mut event_name: Option<String> = None;
        let mut data_lines: Vec<String> = Vec::new();
        let mut line = String::new();

        loop {
            line.clear();
            let res = tokio::time::timeout_at(deadline, self.reader.read_line(&mut line)).await;
            let Ok(Ok(n)) = res else {
                return None;
            };
            if n == 0 {
                return None;
            }
            let trimmed = line.trim_end_matches(['\r', '\n']);
            if trimmed.is_empty() {
                if !data_lines.is_empty() || event_name.is_some() {
                    return Some(SseEvent {
                        event: event_name.take(),
                        data: data_lines.join("\n"),
                    });
                }
                continue;
            }
            if trimmed.starts_with(':') {
                continue; // SSE comment / keepalive
            }
            if let Some(ev) = trimmed.strip_prefix("event:") {
                event_name = Some(ev.trim().to_string());
            } else if let Some(d) = trimmed.strip_prefix("data:") {
                data_lines.push(d.trim_start().to_string());
            }
        }
    }
}

// ============================================================================
// Embedded Minimal MQTT 3.1.1 Broker (For Real TCP MQTT/HA E2E Tests)
// ============================================================================

#[derive(Debug, Clone)]
pub struct MqttConnectInfo {
    pub client_id: String,
    pub username: Option<String>,
    pub password: Option<String>,
    pub will_topic: Option<String>,
    pub will_payload: Option<String>,
}

#[derive(Debug, Clone)]
pub struct MqttMessage {
    pub topic: String,
    pub payload: String,
    pub qos: u8,
    pub retain: bool,
}

#[derive(Clone)]
pub struct TestMqttBroker {
    pub port: u16,
    inner: Arc<MqttBrokerInner>,
    server_task: Arc<Mutex<Option<JoinHandle<()>>>>,
}

struct MqttBrokerInner {
    connections: Mutex<Vec<MqttConnectInfo>>,
    publishes: Mutex<Vec<MqttMessage>>,
    retained: Mutex<HashMap<String, String>>,
    subscriptions: Mutex<Vec<String>>,
    client_txs: Mutex<Vec<mpsc::UnboundedSender<Vec<u8>>>>,
    client_drop_txs: Mutex<Vec<tokio::sync::watch::Sender<bool>>>,
    notify: Notify,
}

impl TestMqttBroker {
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind MQTT test broker");
        let port = listener.local_addr().expect("MQTT local addr").port();

        let inner = Arc::new(MqttBrokerInner {
            connections: Mutex::new(Vec::new()),
            publishes: Mutex::new(Vec::new()),
            retained: Mutex::new(HashMap::new()),
            subscriptions: Mutex::new(Vec::new()),
            client_txs: Mutex::new(Vec::new()),
            client_drop_txs: Mutex::new(Vec::new()),
            notify: Notify::new(),
        });

        let inner_srv = inner.clone();
        let server_task = tokio::spawn(async move {
            while let Ok((stream, _peer)) = listener.accept().await {
                let conn_inner = inner_srv.clone();
                tokio::spawn(async move {
                    handle_mqtt_client(stream, conn_inner).await;
                });
            }
        });

        Self {
            port,
            inner,
            server_task: Arc::new(Mutex::new(Some(server_task))),
        }
    }

    pub fn connections(&self) -> Vec<MqttConnectInfo> {
        self.inner.connections.lock().unwrap().clone()
    }

    pub fn publishes(&self) -> Vec<MqttMessage> {
        self.inner.publishes.lock().unwrap().clone()
    }

    pub fn retained(&self) -> HashMap<String, String> {
        self.inner.retained.lock().unwrap().clone()
    }

    pub fn subscriptions(&self) -> Vec<String> {
        self.inner.subscriptions.lock().unwrap().clone()
    }

    pub async fn wait_for_topic(&self, topic: &str, timeout: Duration) -> String {
        self.wait_for_publish(timeout, |m| m.topic == topic)
            .await
            .payload
    }

    pub async fn wait_for_topic_value(
        &self,
        topic: &str,
        expected: &str,
        timeout: Duration,
    ) -> MqttMessage {
        self.wait_for_publish(timeout, |m| m.topic == topic && m.payload == expected)
            .await
    }

    pub async fn wait_for_publish<F>(&self, timeout: Duration, mut pred: F) -> MqttMessage
    where
        F: FnMut(&MqttMessage) -> bool,
    {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(found) = self
                .inner
                .publishes
                .lock()
                .unwrap()
                .iter()
                .rev()
                .find(|m| pred(m))
                .cloned()
            {
                return found;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                let guard = self.inner.publishes.lock().unwrap();
                let total = guard.len();
                let last5: Vec<_> = guard.iter().rev().take(5).cloned().collect();
                panic!(
                    "Timed out waiting for matching MQTT publish; total seen: {}, last 5: {:?}",
                    total, last5
                );
            }
            let _ = tokio::time::timeout(
                remaining.min(Duration::from_millis(100)),
                self.inner.notify.notified(),
            )
            .await;
        }
    }

    pub async fn wait_for_subscription(&self, filter: &str, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        loop {
            if self
                .inner
                .subscriptions
                .lock()
                .unwrap()
                .iter()
                .any(|s| s == filter)
            {
                return;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            assert!(
                !remaining.is_zero(),
                "Timed out waiting for MQTT subscription '{}'. Seen: {:?}",
                filter,
                self.inner.subscriptions.lock().unwrap().clone()
            );
            let _ = tokio::time::timeout(
                remaining.min(Duration::from_millis(100)),
                self.inner.notify.notified(),
            )
            .await;
        }
    }

    /// Pushes an incoming MQTT PUBLISH packet (QoS 0) to all currently connected clients.
    pub fn send_publish(&self, topic: &str, payload: &str) {
        let pkt = encode_mqtt_publish(topic, payload.as_bytes());
        let mut txs = self.inner.client_txs.lock().unwrap();
        txs.retain(|tx| tx.send(pkt.clone()).is_ok());
    }

    /// Forces all currently connected client sockets closed without DISCONNECT (triggers LWT).
    pub fn force_drop_clients(&self) {
        self.inner.client_txs.lock().unwrap().clear();
        let drops: Vec<_> = self
            .inner
            .client_drop_txs
            .lock()
            .unwrap()
            .drain(..)
            .collect();
        for d in drops {
            let _ = d.send(true);
        }
    }

    pub fn stop(&self) {
        if let Some(h) = self.server_task.lock().unwrap().take() {
            h.abort();
        }
    }
}

async fn handle_mqtt_client(stream: TcpStream, inner: Arc<MqttBrokerInner>) {
    let (mut reader, mut writer) = stream.into_split();
    let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();
    let (drop_tx, mut drop_rx) = tokio::sync::watch::channel(false);
    inner.client_txs.lock().unwrap().push(tx.clone());
    inner.client_drop_txs.lock().unwrap().push(drop_tx);

    let writer_task = tokio::spawn(async move {
        while let Some(bytes) = rx.recv().await {
            if writer.write_all(&bytes).await.is_err() || writer.flush().await.is_err() {
                break;
            }
        }
    });

    let mut clean_disconnect = false;
    let mut last_will: Option<(String, String, bool)> = None;

    loop {
        let pkt = tokio::select! {
            _ = drop_rx.changed() => break,
            pkt = read_mqtt_packet(&mut reader) => pkt,
        };
        let Some((hdr, payload)) = pkt else {
            break;
        };
        let pkt_type = hdr >> 4;
        match pkt_type {
            1 => {
                // CONNECT
                if let Some((info, will_retain)) = parse_mqtt_connect(&payload) {
                    if let (Some(wt), Some(wp)) = (&info.will_topic, &info.will_payload) {
                        last_will = Some((wt.clone(), wp.clone(), will_retain));
                    }
                    inner.connections.lock().unwrap().push(info);
                }
                // CONNACK: Accepted (0x00)
                let _ = tx.send(vec![0x20, 0x02, 0x00, 0x00]);
                inner.notify.notify_waiters();
            }
            3 => {
                // PUBLISH
                let qos = (hdr >> 1) & 0x03;
                let retain = (hdr & 0x01) != 0;
                if let Some((topic, body, pid)) = parse_mqtt_publish(&payload, qos) {
                    let body_str = String::from_utf8_lossy(&body).into_owned();
                    if retain {
                        inner
                            .retained
                            .lock()
                            .unwrap()
                            .insert(topic.clone(), body_str.clone());
                    }
                    inner.publishes.lock().unwrap().push(MqttMessage {
                        topic,
                        payload: body_str,
                        qos,
                        retain,
                    });
                    if qos == 1 {
                        if let Some(pid) = pid {
                            let _ = tx.send(vec![0x40, 0x02, (pid >> 8) as u8, (pid & 0xff) as u8]);
                        }
                    }
                    inner.notify.notify_waiters();
                }
            }
            8 => {
                // SUBSCRIBE
                if payload.len() >= 2 {
                    let pid_hi = payload[0];
                    let pid_lo = payload[1];
                    let mut idx = 2usize;
                    let mut granted = Vec::new();
                    while let Some((filter, next_idx)) = read_mqtt_string(&payload, idx) {
                        idx = next_idx;
                        let req_qos = *payload.get(idx).unwrap_or(&0);
                        idx += 1;
                        inner.subscriptions.lock().unwrap().push(filter);
                        granted.push(req_qos.min(1));
                    }
                    let rem_len = (2 + granted.len()) as u8;
                    let mut suback = vec![0x90, rem_len, pid_hi, pid_lo];
                    suback.extend(granted);
                    let _ = tx.send(suback);
                    inner.notify.notify_waiters();
                }
            }
            12 => {
                // PINGREQ -> PINGRESP
                let _ = tx.send(vec![0xD0, 0x00]);
            }
            14 => {
                // DISCONNECT
                clean_disconnect = true;
                break;
            }
            _ => {}
        }
    }

    writer_task.abort();
    if !clean_disconnect {
        if let Some((wt, wp, retain)) = last_will {
            if retain {
                inner
                    .retained
                    .lock()
                    .unwrap()
                    .insert(wt.clone(), wp.clone());
            }
            inner.publishes.lock().unwrap().push(MqttMessage {
                topic: wt,
                payload: wp,
                qos: 1,
                retain,
            });
            inner.notify.notify_waiters();
        }
    }
}

async fn read_mqtt_packet<R: AsyncReadExt + Unpin>(reader: &mut R) -> Option<(u8, Vec<u8>)> {
    let hdr = reader.read_u8().await.ok()?;
    let mut multiplier = 1usize;
    let mut rem_len = 0usize;
    for _ in 0..4 {
        let byte = reader.read_u8().await.ok()?;
        rem_len += ((byte & 0x7f) as usize) * multiplier;
        if (byte & 0x80) == 0 {
            break;
        }
        multiplier *= 128;
    }
    let mut payload = vec![0u8; rem_len];
    reader.read_exact(&mut payload).await.ok()?;
    Some((hdr, payload))
}

fn read_mqtt_string(buf: &[u8], idx: usize) -> Option<(String, usize)> {
    if idx + 2 > buf.len() {
        return None;
    }
    let len = u16::from_be_bytes([buf[idx], buf[idx + 1]]) as usize;
    let end = idx + 2 + len;
    if end > buf.len() {
        return None;
    }
    let s = String::from_utf8_lossy(&buf[idx + 2..end]).into_owned();
    Some((s, end))
}

fn parse_mqtt_connect(buf: &[u8]) -> Option<(MqttConnectInfo, bool)> {
    let (_proto, mut idx) = read_mqtt_string(buf, 0)?;
    if idx + 4 > buf.len() {
        return None;
    }
    let _proto_level = buf[idx];
    let flags = buf[idx + 1];
    idx += 4; // level + flags + 2-byte keepalive

    let (client_id, next) = read_mqtt_string(buf, idx)?;
    idx = next;

    let will_flag = (flags & 0x04) != 0;
    let will_retain = (flags & 0x20) != 0;
    let pass_flag = (flags & 0x40) != 0;
    let user_flag = (flags & 0x80) != 0;

    let (will_topic, will_payload) = if will_flag {
        let (wt, next) = read_mqtt_string(buf, idx)?;
        idx = next;
        let (wp, next) = read_mqtt_string(buf, idx)?;
        idx = next;
        (Some(wt), Some(wp))
    } else {
        (None, None)
    };

    let username = if user_flag {
        let (u, next) = read_mqtt_string(buf, idx)?;
        idx = next;
        Some(u)
    } else {
        None
    };

    let password = if pass_flag {
        let (p, _next) = read_mqtt_string(buf, idx)?;
        Some(p)
    } else {
        None
    };

    Some((
        MqttConnectInfo {
            client_id,
            username,
            password,
            will_topic,
            will_payload,
        },
        will_retain,
    ))
}

fn parse_mqtt_publish(buf: &[u8], qos: u8) -> Option<(String, Vec<u8>, Option<u16>)> {
    let (topic, mut idx) = read_mqtt_string(buf, 0)?;
    let pid = if qos > 0 {
        if idx + 2 > buf.len() {
            return None;
        }
        let id = u16::from_be_bytes([buf[idx], buf[idx + 1]]);
        idx += 2;
        Some(id)
    } else {
        None
    };
    Some((topic, buf[idx..].to_vec(), pid))
}

fn encode_mqtt_publish(topic: &str, payload: &[u8]) -> Vec<u8> {
    let t = topic.as_bytes();
    let rem_len = 2 + t.len() + payload.len();
    let mut out = vec![0x30u8];
    let mut n = rem_len;
    loop {
        let mut b = (n % 128) as u8;
        n /= 128;
        if n > 0 {
            b |= 0x80;
        }
        out.push(b);
        if n == 0 {
            break;
        }
    }
    out.extend_from_slice(&(t.len() as u16).to_be_bytes());
    out.extend_from_slice(t);
    out.extend_from_slice(payload);
    out
}
