use axum::extract::Query;
use axum::{
    extract::{DefaultBodyLimit, Path, Request, State},
    http::StatusCode,
    middleware::Next,
    response::{
        sse::{Event, KeepAlive, Sse},
        Html, IntoResponse, Response,
    },
    routing::{get, post},
    Json, Router,
};
use greenup_driver::logger;
use greenup_driver::serial::TicStartError;
use greenup_protocol::Command;
use serde_json::json;
use std::convert::Infallible;
use tokio_stream::wrappers::BroadcastStream;
use tokio_stream::StreamExt;

use crate::station::{SharedState, SharedStation};

use crate::auth::{self, AuthState, SharedAuthState};
use crate::config::HttpConfig;
use axum::http::header::{
    HeaderValue, CACHE_CONTROL, REFERRER_POLICY, X_CONTENT_TYPE_OPTIONS, X_FRAME_OPTIONS,
};
use std::sync::Arc;

/// Axum middleware appending standard defensive HTTP security headers to all responses.
async fn security_headers_middleware(req: Request, next: Next) -> Response {
    let mut response = next.run(req).await;
    let headers = response.headers_mut();
    headers.insert(X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers.insert(REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    headers.insert(
        CACHE_CONTROL,
        HeaderValue::from_static("no-cache, must-revalidate"),
    );
    response
}

/// Axum middleware logging API requests at DEBUG level (or TRACE for read-only GET requests).
async fn api_debug_logger(req: Request, next: Next) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let is_read_only = method == axum::http::Method::GET;

    if is_read_only || path == "/api/voltage" {
        logger::trace("API", &format!("→ {} {}", method, path));
    } else {
        logger::debug("API", &format!("→ {} {}", method, path));
    }

    let response = next.run(req).await;
    let status = response.status();

    if status.is_client_error() || status.is_server_error() {
        logger::debug("API", &format!("← {} {} [{}]", method, path, status));
    } else if is_read_only || path == "/api/voltage" {
        logger::trace("API", &format!("← {} {} [{}]", method, path, status));
    } else {
        logger::debug("API", &format!("← {} {} [{}]", method, path, status));
    }

    response
}

#[derive(serde::Deserialize, Debug, Clone, Default)]
pub struct SideQuery {
    pub side: Option<u8>,
}

pub fn build_router(station: SharedStation, config: HttpConfig) -> Router {
    let auth_state: SharedAuthState = Arc::new(AuthState {
        api_token: config.api_token.map(Arc::new),
        kiosk_mode: config.kiosk_mode,
    });

    let protected_api = Router::new()
        .route("/api/sessions", get(list_sessions_handler))
        .route("/api/sessions/{id}/export", get(export_session_handler))
        .route(
            "/api/sessions/{id}",
            axum::routing::delete(delete_session_handler),
        )
        .route("/api/logs", get(get_logs))
        .route("/api/logs/stream", get(stream_logs))
        .route("/api/logs/export", get(export_logs))
        .route(
            "/api/logs/level",
            get(get_log_level_handler).post(set_log_level_handler),
        )
        .route("/api/current/{amps}", post(set_current))
        .route("/api/charge", post(set_charge_state))
        .route("/api/init", post(init_sequence))
        .route("/api/reset", post(reset_board))
        .route("/api/tic/refresh", post(refresh_tic))
        .route("/api/tic/mode", post(set_tic_mode_handler))
        .route(
            "/api/tic/info",
            get(get_tic_info_handler).post(pull_tic_info_handler),
        )
        .route("/api/update/check", post(check_updates_handler))
        .route("/api/bluetooth", post(set_bluetooth))
        .route("/api/command", post(send_raw_command))
        .route("/api/voltage", post(set_voltage))
        .route("/api/state", get(get_state))
        .route("/api/station", get(get_station))
        .route("/api/connectors", get(get_connectors))
        .route("/api/connectors/{id}", get(get_connector_by_id))
        .route("/api/connectors/{id}/meter", get(get_connector_meter_by_id))
        .route(
            "/api/connectors/{id}/status",
            get(get_connector_status_by_id),
        )
        .route("/api/meter", get(get_meter))
        .route("/api/status", get(get_status))
        .route("/api/driver/raw", get(get_driver_raw))
        .with_state(station)
        .route_layer(axum::middleware::from_fn_with_state(
            auth_state.clone(),
            auth::require_auth,
        ));

    let auth_router = Router::new()
        .route("/api/auth/status", get(auth::auth_status))
        .with_state(auth_state);

    let api_router = Router::new()
        .merge(auth_router)
        .merge(protected_api)
        .layer(DefaultBodyLimit::max(MAX_REQUEST_BODY_SIZE))
        .layer(axum::middleware::from_fn(api_debug_logger));

    Router::new()
        .route("/", get(serve_ui))
        .route("/favicon.ico", get(serve_favicon))
        .route("/manifest.json", get(serve_manifest))
        .route("/icons/icon-192.png", get(serve_icon_192))
        .route("/icons/icon-512.png", get(serve_icon_512))
        .route("/icons/apple-touch-icon.png", get(serve_apple_touch_icon))
        .route("/locales/fr.json", get(serve_fr_json))
        .route("/locales/en.json", get(serve_en_json))
        .route("/css/style.css", get(serve_css))
        .route("/js/dom.js", get(serve_js_dom))
        .route("/js/i18n.js", get(serve_js_i18n))
        .route("/js/linky.js", get(serve_js_linky))
        .route("/js/controls.js", get(serve_js_controls))
        .route("/js/visuals.js", get(serve_js_visuals))
        .route("/js/api.js", get(serve_js_api))
        .route("/js/console.js", get(serve_js_console))
        .route("/js/sessions.js", get(serve_js_sessions))
        .route("/js/config.js", get(serve_js_config))
        .route("/js/main.js", get(serve_js_main))
        .merge(api_router)
        .layer(axum::middleware::from_fn(security_headers_middleware))
}

#[derive(serde::Deserialize)]
pub struct BluetoothPayload {
    pub enabled: bool,
}

/// GET /
async fn serve_ui() -> Html<&'static str> {
    static RENDERED_HTML: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let html = RENDERED_HTML.get_or_init(|| {
        include_str!("web/index.html").replace("__GREENUP_VER__", env!("CARGO_PKG_VERSION"))
    });
    Html(html.as_str())
}

/// GET /favicon.ico
async fn serve_favicon() -> impl IntoResponse {
    (
        [(axum::http::header::CONTENT_TYPE, "image/x-icon")],
        include_bytes!("web/favicon.ico"),
    )
}

/// GET /manifest.json
async fn serve_manifest() -> impl IntoResponse {
    (
        [(
            axum::http::header::CONTENT_TYPE,
            "application/manifest+json; charset=utf-8",
        )],
        include_str!("web/manifest.json"),
    )
}

fn serve_png(bytes: &'static [u8]) -> impl IntoResponse {
    ([(axum::http::header::CONTENT_TYPE, "image/png")], bytes)
}

/// GET /icons/icon-192.png
async fn serve_icon_192() -> impl IntoResponse {
    serve_png(include_bytes!("web/icons/icon-192.png"))
}

/// GET /icons/icon-512.png
async fn serve_icon_512() -> impl IntoResponse {
    serve_png(include_bytes!("web/icons/icon-512.png"))
}

/// GET /icons/apple-touch-icon.png
async fn serve_apple_touch_icon() -> impl IntoResponse {
    serve_png(include_bytes!("web/icons/apple-touch-icon.png"))
}

/// GET /locales/fr.json
async fn serve_fr_json() -> impl IntoResponse {
    (
        [(axum::http::header::CONTENT_TYPE, "application/json")],
        include_str!("locales/fr.json"),
    )
}

/// GET /locales/en.json
async fn serve_en_json() -> impl IntoResponse {
    (
        [(axum::http::header::CONTENT_TYPE, "application/json")],
        include_str!("locales/en.json"),
    )
}

/// GET /css/style.css
async fn serve_css() -> impl IntoResponse {
    (
        [(axum::http::header::CONTENT_TYPE, "text/css; charset=utf-8")],
        include_str!("web/css/style.css"),
    )
}

/// GET /js/dom.js
async fn serve_js_dom() -> impl IntoResponse {
    (
        [(
            axum::http::header::CONTENT_TYPE,
            "application/javascript; charset=utf-8",
        )],
        include_str!("web/js/dom.js"),
    )
}

/// GET /js/i18n.js
async fn serve_js_i18n() -> impl IntoResponse {
    (
        [(
            axum::http::header::CONTENT_TYPE,
            "application/javascript; charset=utf-8",
        )],
        include_str!("web/js/i18n.js"),
    )
}

/// GET /js/linky.js
async fn serve_js_linky() -> impl IntoResponse {
    (
        [(
            axum::http::header::CONTENT_TYPE,
            "application/javascript; charset=utf-8",
        )],
        include_str!("web/js/linky.js"),
    )
}

/// GET /js/controls.js
async fn serve_js_controls() -> impl IntoResponse {
    (
        [(
            axum::http::header::CONTENT_TYPE,
            "application/javascript; charset=utf-8",
        )],
        include_str!("web/js/controls.js"),
    )
}

/// GET /js/visuals.js
async fn serve_js_visuals() -> impl IntoResponse {
    (
        [(
            axum::http::header::CONTENT_TYPE,
            "application/javascript; charset=utf-8",
        )],
        include_str!("web/js/visuals.js"),
    )
}

/// GET /js/api.js
async fn serve_js_api() -> impl IntoResponse {
    (
        [(
            axum::http::header::CONTENT_TYPE,
            "application/javascript; charset=utf-8",
        )],
        include_str!("web/js/api.js"),
    )
}

/// GET /js/sessions.js
async fn serve_js_sessions() -> impl IntoResponse {
    (
        [(
            axum::http::header::CONTENT_TYPE,
            "application/javascript; charset=utf-8",
        )],
        include_str!("web/js/sessions.js"),
    )
}

/// GET /js/config.js
async fn serve_js_config() -> impl IntoResponse {
    (
        [(
            axum::http::header::CONTENT_TYPE,
            "application/javascript; charset=utf-8",
        )],
        include_str!("web/js/config.js"),
    )
}

/// GET /js/main.js
async fn serve_js_main() -> impl IntoResponse {
    (
        [(
            axum::http::header::CONTENT_TYPE,
            "application/javascript; charset=utf-8",
        )],
        include_str!("web/js/main.js"),
    )
}

/// GET /js/console.js
async fn serve_js_console() -> impl IntoResponse {
    (
        [(
            axum::http::header::CONTENT_TYPE,
            "application/javascript; charset=utf-8",
        )],
        include_str!("web/js/console.js"),
    )
}

/// GET /api/logs
async fn get_logs() -> impl IntoResponse {
    let logs = logger::get_recent_logs();
    logger::trace(
        "API",
        &format!("Fetching recent logs buffer ({} entries)", logs.len()),
    );
    Json(logs)
}

/// GET /api/logs/stream (SSE)
async fn stream_logs() -> Sse<impl tokio_stream::Stream<Item = Result<Event, Infallible>>> {
    logger::debug("API", "SSE log stream client connected");
    let rx = logger::subscribe();
    let stream = BroadcastStream::new(rx).filter_map(|res| match res {
        Ok(entry) => {
            if let Ok(data) = serde_json::to_string(&entry) {
                Some(Ok(Event::default().data(data)))
            } else {
                None
            }
        }
        Err(_) => None,
    });

    Sse::new(stream).keep_alive(KeepAlive::default())
}

/// GET /api/logs/export
async fn export_logs() -> impl IntoResponse {
    let (filename, content) = logger::get_current_log_content();
    logger::debug(
        "API",
        &format!(
            "Exporting log archive: {} ({} bytes)",
            filename,
            content.len()
        ),
    );
    let mut headers = axum::http::HeaderMap::new();
    headers.insert(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    if let Ok(val) =
        axum::http::HeaderValue::from_str(&format!("attachment; filename=\"{}\"", filename))
    {
        headers.insert(axum::http::header::CONTENT_DISPOSITION, val);
    }
    (headers, content)
}

#[derive(serde::Deserialize, serde::Serialize)]
pub struct LogLevelPayload {
    pub level: String,
}

/// GET /api/logs/level
async fn get_log_level_handler() -> impl IntoResponse {
    let current = logger::get_log_level();
    let max_console_logs = logger::get_max_recent_logs();
    logger::debug("API", &format!("Log level requested: {}", current.as_str()));
    Json(json!({ "level": current.as_str(), "max_console_logs": max_console_logs }))
}

/// POST /api/logs/level
async fn set_log_level_handler(Json(payload): Json<LogLevelPayload>) -> impl IntoResponse {
    if let Some(level) = logger::LogLevel::from_str_loose(&payload.level) {
        logger::set_log_level(level);
        logger::log("API", &format!("Log level set to: {}", level.as_str()));
        (
            StatusCode::OK,
            Json(json!({ "status": "success", "level": level.as_str() })),
        )
    } else {
        logger::warn(
            "API",
            &format!("Invalid log level requested: '{}'", payload.level),
        );
        (
            StatusCode::BAD_REQUEST,
            Json(
                json!({ "error": format!("Invalid log level: '{}'. Expected ERROR, WARN, INFO, DEBUG, or TRACE", payload.level) }),
            ),
        )
    }
}

/// GET /api/state
/// Returns the full unified station snapshot (OCPP 1.6-J & EVCC aligned).
async fn get_state(State(station): State<SharedStation>) -> impl IntoResponse {
    logger::trace("API", "GET request /api/state");
    Json(station.snapshot())
}

/// GET /api/station
/// Returns the station hardware identity and system status.
async fn get_station(
    State(station): State<SharedStation>,
    Query(query): Query<SideQuery>,
) -> impl IntoResponse {
    logger::trace("API", "GET request /api/station");
    Json(station.station_for_side(query.side))
}

/// POST /api/update/check
/// Triggers an immediate GitHub release check (subject to a 30s cooldown).
async fn check_updates_handler(State(station): State<SharedStation>) -> impl IntoResponse {
    logger::debug("API", "POST request /api/update/check");
    match station.update_manager().check_manual().await {
        crate::update::ManualCheckResult::Checked(info) => (
            StatusCode::OK,
            Json(json!({
                "status": "checked",
                "update": info,
            })),
        ),
        crate::update::ManualCheckResult::Cooldown {
            remaining_secs,
            info,
        } => (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({
                "status": "cooldown",
                "retry_after_secs": remaining_secs,
                "update": info,
            })),
        ),
    }
}

/// GET /api/connectors
/// Returns all charge point connectors and their current states.
async fn get_connectors(State(station): State<SharedStation>) -> impl IntoResponse {
    logger::trace("API", "GET request /api/connectors");
    Json(station.snapshot().connectors)
}

/// GET /api/connectors/:id
/// Returns a specific charge point connector by its ID (1 or 2).
async fn get_connector_by_id(
    State(station): State<SharedStation>,
    axum::extract::Path(id): axum::extract::Path<u8>,
) -> impl IntoResponse {
    logger::trace("API", &format!("GET request /api/connectors/{}", id));
    let snap = station.snapshot();
    if let Some(conn) = snap.connectors.into_iter().find(|c| c.id == id) {
        (StatusCode::OK, Json(json!(conn)))
    } else {
        (
            StatusCode::NOT_FOUND,
            Json(json!({
                "status": "error",
                "error": format!("Connector {} not found. Available connectors: {:?}", id, snap.station.available_connectors)
            })),
        )
    }
}

/// GET /api/connectors/:id/meter
/// Returns electrical metering for a specific connector.
async fn get_connector_meter_by_id(
    State(station): State<SharedStation>,
    axum::extract::Path(id): axum::extract::Path<u8>,
) -> impl IntoResponse {
    let snap = station.snapshot();
    if let Some(conn) = snap.connectors.into_iter().find(|c| c.id == id) {
        (StatusCode::OK, Json(json!(conn.meter)))
    } else {
        (
            StatusCode::NOT_FOUND,
            Json(json!({
                "status": "error",
                "error": format!("Connector {} not found", id)
            })),
        )
    }
}

/// GET /api/connectors/:id/status
/// Returns charge automaton state (OCPP / IEC) for a specific connector.
async fn get_connector_status_by_id(
    State(station): State<SharedStation>,
    axum::extract::Path(id): axum::extract::Path<u8>,
) -> impl IntoResponse {
    let snap = station.snapshot();
    if let Some(conn) = snap.connectors.into_iter().find(|c| c.id == id) {
        (StatusCode::OK, Json(json!(conn.status)))
    } else {
        (
            StatusCode::NOT_FOUND,
            Json(json!({
                "status": "error",
                "error": format!("Connector {} not found", id)
            })),
        )
    }
}

/// GET /api/meter
/// Returns electrical metering for the primary (or queried ?side=X) connector.
/// Tailored for fast EVCC polling.
async fn get_meter(
    State(station): State<SharedStation>,
    Query(query): Query<SideQuery>,
) -> impl IntoResponse {
    let state = station.get_point(query.side);
    Json(state.to_connector_data().meter)
}

/// GET /api/status
/// Returns charge automaton status (OCPP / IEC) for the primary (or queried ?side=X) connector.
/// Tailored for fast EVCC / Home Assistant status polling.
async fn get_status(
    State(station): State<SharedStation>,
    Query(query): Query<SideQuery>,
) -> impl IntoResponse {
    let state = station.get_point(query.side);
    Json(state.to_connector_data().status)
}

/// GET /api/driver/raw
/// Returns the raw low-level JSON snapshot (`AtmegaRawState` + `UsbLinkState`) directly from `greenup-driver`.
async fn get_driver_raw(
    State(station): State<SharedStation>,
    Query(query): Query<SideQuery>,
) -> impl IntoResponse {
    if let Some(side) = query.side {
        let point = station.get_point(Some(side));
        Json(point.driver.get_snapshot_json())
    } else {
        Json(station.raw_driver_snapshot_json())
    }
}

fn check_serial_connected(
    state: &SharedState,
) -> Result<(), (StatusCode, Json<serde_json::Value>)> {
    state.sync_from_driver();
    let tel = state.telemetry.lock().unwrap_or_else(|e| e.into_inner());
    if tel.serial.status != crate::telemetry::SerialStatus::UsbConnected {
        let err_msg = match tel.serial.status {
            crate::telemetry::SerialStatus::UsbDisconnected => {
                "USB cable disconnected (no USB adapter detected)"
            }
            crate::telemetry::SerialStatus::UsbConnecting => {
                "USB serial link initializing (waiting for station board)"
            }
            crate::telemetry::SerialStatus::UsbNoResponse => {
                "No response from station board (station powered off or ATmega frozen)"
            }
            _ => "USB serial link unavailable",
        };
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "status": "error",
                "error": format!("Command unavailable: {}", err_msg),
                "serial_status": tel.serial.status,
            })),
        ));
    }
    Ok(())
}

fn check_mode_allows_commands(
    state: &SharedState,
) -> Result<(), (StatusCode, Json<serde_json::Value>)> {
    if state.sniffer_mode() {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({
                "status": "error",
                "error": "Station is operating in Sniffer (passive monitor) mode. Serial commands are disabled.",
                "sniffer_mode": true
            })),
        ));
    }
    Ok(())
}

/// POST /api/current/:amps
async fn set_current(
    State(station): State<SharedStation>,
    Path(amps): Path<f64>,
    Query(query): Query<SideQuery>,
) -> impl IntoResponse {
    let state = station.get_point(query.side);
    if let Err(res) = check_mode_allows_commands(&state) {
        return res;
    }
    if let Err(res) = check_serial_connected(&state) {
        return res;
    }
    state.sync_from_driver();
    match crate::custom_ext::send_current_limit(&state, amps).await {
        Ok((validated_amps, Some(amps_f))) => (
            StatusCode::OK,
            Json(json!({
                "status": "success",
                "message": format!("Current limit set to {:.1}A", amps_f),
                "amps": validated_amps,
                "amps_f": amps_f
            })),
        ),
        Ok((validated_amps, None)) => (
            StatusCode::OK,
            Json(json!({
                "status": "success",
                "message": format!("Current limit set to {}A", validated_amps)
            })),
        ),
        Err(err_msg) if err_msg == "Serial communication error" => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "Internal error: Failed to communicate with serial thread"})),
        ),
        Err(err_msg) => {
            logger::log(
                "API",
                &format!("Rejecting out of bounds current: {:.2}A", amps),
            );
            (StatusCode::BAD_REQUEST, Json(json!({"error": err_msg})))
        }
    }
}

/// POST /api/init
async fn init_sequence(
    State(station): State<SharedStation>,
    Query(query): Query<SideQuery>,
) -> impl IntoResponse {
    let state = station.get_point(query.side).clone();
    if let Err(res) = check_mode_allows_commands(&state) {
        return res;
    }
    if let Err(res) = check_serial_connected(&state) {
        return res;
    }
    logger::log(
        "API",
        &format!("Starting initialization sequence (Side {})", state.side()),
    );
    tokio::spawn(async move {
        // Runs driver handshake + startup queries, then factorized post-init checks
        // (`About?`/`TICMode?`/`TICInfo?` on custom firmware, or `TICTM:1` on stock when eligible).
        crate::station::trigger_init_sequence(&state).await;
    });
    (
        StatusCode::OK,
        Json(json!({"status": "success", "message": "Initialization sequence started"})),
    )
}

/// POST /api/reset
async fn reset_board(
    State(station): State<SharedStation>,
    Query(query): Query<SideQuery>,
) -> impl IntoResponse {
    let state = station.get_point(query.side);
    if let Err(res) = check_mode_allows_commands(&state) {
        return res;
    }
    if let Err(res) = check_serial_connected(&state) {
        return res;
    }
    logger::warn(
        "API",
        &format!("Hardware restart request (Reset) on Side {}", state.side()),
    );
    if state.serial_tx.send(Command::Reset).await.is_ok() {
        (
            StatusCode::OK,
            Json(json!({"status": "success", "message": "ATmega board restart requested"})),
        )
    } else {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "Serial communication error"})),
        )
    }
}

/// Maximum allowed HTTP request body size (4 KB).
const MAX_REQUEST_BODY_SIZE: usize = 4096;

const MAX_RAW_COMMAND_LEN: usize = 20;

fn is_valid_raw_command(cmd: &str) -> bool {
    !cmd.is_empty()
        && cmd.len() <= MAX_RAW_COMMAND_LEN
        && cmd
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == ':' || c == '?')
}

/// POST /api/command
async fn send_raw_command(
    State(station): State<SharedStation>,
    Query(query): Query<SideQuery>,
    body: String,
) -> impl IntoResponse {
    let state = station.get_point(query.side);
    if let Err(res) = check_mode_allows_commands(&state) {
        return res;
    }
    if let Err(res) = check_serial_connected(&state) {
        return res;
    }
    let cmd = body.trim();
    if !is_valid_raw_command(cmd) {
        logger::warn("API", &format!("Rejected invalid raw command: '{}'", cmd));
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "status": "error",
                "error": "Invalid command format. Allowed characters: [a-zA-Z0-9:?], length 1-20 characters."
            })),
        );
    }

    if cmd.eq_ignore_ascii_case("service") {
        logger::warn(
            "API",
            "Warning: ATmega interactive service menu triggered via raw command",
        );
    } else {
        logger::info("API", &format!("Raw command: {}", cmd));
    }

    if state
        .serial_tx
        .send(Command::Raw(cmd.to_string()))
        .await
        .is_ok()
    {
        (
            StatusCode::OK,
            Json(json!({"status": "success", "message": "Command sent"})),
        )
    } else {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "Serial communication error"})),
        )
    }
}

/// POST /api/tic/refresh
async fn refresh_tic(
    State(station): State<SharedStation>,
    Query(query): Query<SideQuery>,
) -> impl IntoResponse {
    let state = station.get_point(query.side);
    if let Err(res) = check_mode_allows_commands(&state) {
        return res;
    }
    if let Err(res) = check_serial_connected(&state) {
        return res;
    }
    state.sync_from_driver();
    if state.is_custom_firmware_active() {
        logger::debug(
            "API",
            &format!("Manual TIC refresh (TICInfo?) on Side {}", state.side()),
        );
        return match crate::custom_ext::pull_tic_info(&state).await {
            Ok(true) => (
                StatusCode::OK,
                Json(json!({"status": "success", "message": "TICInfo? query sent"})),
            ),
            Ok(false) => (
                StatusCode::OK,
                Json(json!({
                    "status": "success",
                    "cached": true,
                    "message": format!("TICInfo cache is fresh (< {}s)", state.tic_pull_interval_secs())
                })),
            ),
            Err(_) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": "Serial communication error"})),
            ),
        };
    }
    logger::log(
        "API",
        &format!(
            "Manual TIC detection request (TICTM:1) on Side {}",
            state.side()
        ),
    );
    match crate::station::start_tic_detection(&state).await {
        Ok(()) => (
            StatusCode::OK,
            Json(json!({"status": "success", "message": "TIC detection started"})),
        ),
        Err(TicStartError::NotSupported) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "TIC is not supported on this charging station model"})),
        ),
        Err(TicStartError::NotInStateA(current)) => (
            StatusCode::BAD_REQUEST,
            Json(
                json!({"error": format!("TIC detection can only be done when the charging station is free (State:A). Current state: {}", current)}),
            ),
        ),
        Err(TicStartError::Serial) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "Serial communication error"})),
        ),
    }
}

#[derive(serde::Deserialize, Debug, Clone)]
struct SetTicModePayload {
    mode: serde_json::Value,
}

fn parse_tic_mode_value(
    val: &serde_json::Value,
) -> Option<greenup_protocol::custom::TicOperatingMode> {
    if let Some(n) = val.as_u64() {
        return u8::try_from(n)
            .ok()
            .and_then(greenup_protocol::custom::TicOperatingMode::from_code);
    }
    if let Some(s) = val.as_str() {
        return greenup_protocol::custom::TicOperatingMode::from_str_loose(s);
    }
    None
}

/// POST /api/tic/mode (custom firmware only)
async fn set_tic_mode_handler(
    State(station): State<SharedStation>,
    Query(query): Query<SideQuery>,
    Json(payload): Json<SetTicModePayload>,
) -> impl IntoResponse {
    let state = station.get_point(query.side);
    state.sync_from_driver();
    if !state.is_custom_firmware_active() {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"error": "Custom firmware support is not active on this station"})),
        );
    }
    let Some(mode) = parse_tic_mode_value(&payload.mode) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(
                json!({"error": "Invalid TIC operating mode (expected 0..4 or disabled/normal/shed_only/hc_hp_only/telemetry_only)"}),
            ),
        );
    };
    match crate::custom_ext::set_tic_mode(&state, mode).await {
        Ok(()) => (
            StatusCode::OK,
            Json(json!({
                "status": "success",
                "operating_mode": mode,
                "code": mode.code()
            })),
        ),
        Err(crate::custom_ext::CustomActionError::SnifferMode) => (
            StatusCode::FORBIDDEN,
            Json(json!({"error": "Station is operating in Sniffer mode"})),
        ),
        Err(crate::custom_ext::CustomActionError::SerialDisconnected) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "USB serial link disconnected"})),
        ),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "Serial communication error"})),
        ),
    }
}

/// GET /api/tic/info (custom firmware only)
async fn get_tic_info_handler(
    State(station): State<SharedStation>,
    Query(query): Query<SideQuery>,
) -> impl IntoResponse {
    let state = station.get_point(query.side);
    state.sync_from_driver();
    if !state.is_custom_firmware_active() {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"error": "Custom firmware support is not active on this station"})),
        );
    }
    let (operating_mode, telemetry) = if let Ok(tel) = state.telemetry.lock() {
        (tel.custom_tic_mode, tel.custom_tic_info.clone())
    } else {
        (None, None)
    };
    (
        StatusCode::OK,
        Json(json!({
            "operating_mode": operating_mode,
            "telemetry": telemetry
        })),
    )
}

/// POST /api/tic/info (custom firmware only - triggers immediate TICInfo? pull)
async fn pull_tic_info_handler(
    State(station): State<SharedStation>,
    Query(query): Query<SideQuery>,
) -> impl IntoResponse {
    let state = station.get_point(query.side);
    state.sync_from_driver();
    match crate::custom_ext::pull_tic_info(&state).await {
        Ok(true) => (
            StatusCode::OK,
            Json(json!({"status": "success", "message": "TICInfo? query sent"})),
        ),
        Ok(false) => (
            StatusCode::OK,
            Json(json!({
                "status": "success",
                "cached": true,
                "message": format!("TICInfo cache is fresh (< {}s)", state.tic_pull_interval_secs())
            })),
        ),
        Err(crate::custom_ext::CustomActionError::NotActive) => (
            StatusCode::FORBIDDEN,
            Json(json!({"error": "Custom firmware support is not active on this station"})),
        ),
        Err(crate::custom_ext::CustomActionError::SnifferMode) => (
            StatusCode::FORBIDDEN,
            Json(json!({"error": "Station is operating in Sniffer mode"})),
        ),
        Err(crate::custom_ext::CustomActionError::SerialDisconnected) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "USB serial link disconnected"})),
        ),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "Serial communication error"})),
        ),
    }
}

#[derive(serde::Deserialize, Debug, Clone)]
pub struct SetVoltagePayload {
    pub voltage: f32,
    pub ttl_seconds: Option<u64>,
}

/// POST /api/voltage
/// Injects an externally measured grid voltage (e.g. from Home Assistant, Linky TIC, Shelly).
/// Applies globally to the station (all active charge points).
async fn set_voltage(
    State(station): State<SharedStation>,
    Json(payload): Json<SetVoltagePayload>,
) -> impl IntoResponse {
    if payload.voltage < 100.0 || payload.voltage > 300.0 {
        logger::log(
            "API",
            &format!(
                "Rejecting out of bounds external voltage: {:.1}V",
                payload.voltage
            ),
        );
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "status": "error",
                "error": "Voltage must be between 100.0 and 300.0 V"
            })),
        );
    }

    let ttl = payload.ttl_seconds.unwrap_or(60);
    logger::trace(
        "API",
        &format!(
            "External grid voltage updated → {:.1}V (TTL: {}s)",
            payload.voltage, ttl
        ),
    );

    // Apply to Point 1
    if let Ok(mut tel) = station.point1.telemetry.lock() {
        tel.set_external_voltage(payload.voltage, ttl);
    }

    // Apply to Point 2 if dual-point station
    if let Some(ref p2) = *station.point2.read().unwrap_or_else(|e| e.into_inner()) {
        if let Ok(mut tel) = p2.telemetry.lock() {
            tel.set_external_voltage(payload.voltage, ttl);
        }
    }

    (
        StatusCode::OK,
        Json(json!({
            "status": "success",
            "voltage": payload.voltage,
            "source": if ttl == 0 { "default" } else { "external" },
            "ttl_seconds": ttl
        })),
    )
}

/// POST /api/bluetooth
async fn set_bluetooth(
    State(station): State<SharedStation>,
    Query(query): Query<SideQuery>,
    Json(payload): Json<BluetoothPayload>,
) -> impl IntoResponse {
    let state = station.get_point(query.side);
    if let Err(res) = check_mode_allows_commands(&state) {
        return res;
    }
    if let Err(res) = check_serial_connected(&state) {
        return res;
    }
    let cmd = Command::SetBluetooth(payload.enabled);
    let log_msg = if payload.enabled {
        "Activating"
    } else {
        "Deactivating"
    };

    logger::log("API", &format!("{} Bluetooth requested", log_msg));

    if state.serial_tx.send(cmd).await.is_ok() {
        (
            StatusCode::OK,
            Json(
                json!({"status": "success", "message": format!("Bluetooth successfully {}", if payload.enabled { "activated" } else { "deactivated" })}),
            ),
        )
    } else {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "Serial communication error"})),
        )
    }
}

#[derive(serde::Deserialize)]
pub struct ChargeActionPayload {
    action: String,
}

/// POST /api/charge
async fn set_charge_state(
    State(station): State<SharedStation>,
    Query(query): Query<SideQuery>,
    Json(payload): Json<ChargeActionPayload>,
) -> impl IntoResponse {
    let state = station.get_point(query.side);
    if let Err(res) = check_mode_allows_commands(&state) {
        return res;
    }
    if let Err(res) = check_serial_connected(&state) {
        return res;
    }

    let action = match crate::station::ChargeAction::from_api_str(&payload.action) {
        Some(a) => a,
        None => {
            logger::warn(
                "API",
                &format!("Invalid charge action received: '{}'", payload.action),
            );
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"error": "Invalid action"})),
            );
        }
    };

    match crate::station::execute_charge_action(&state, action, "API").await {
        crate::station::ChargeActionOutcome::Executed => {
            (StatusCode::OK, Json(json!({"status": "success"})))
        }
        crate::station::ChargeActionOutcome::IgnoredLocalOverride { remaining_secs } => (
            StatusCode::OK,
            Json(json!({
                "status": "ignored",
                "reason": "local_override_active",
                "local_override": true,
                "lock_remaining_secs": remaining_secs
            })),
        ),
        crate::station::ChargeActionOutcome::NotSupportedWhileTicActive => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "not supported while TIC active"})),
        ),
        crate::station::ChargeActionOutcome::SerialError => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "Serial error"})),
        ),
    }
}

// ==============================================================================
// SESSION HISTORY API HANDLERS
// ==============================================================================

/// GET /api/sessions
/// Returns the list of all saved sessions and the live summary of the currently active session (if any).
async fn list_sessions_handler(
    State(station): State<SharedStation>,
    Query(query): Query<SideQuery>,
) -> impl IntoResponse {
    let target_side = query.side.unwrap_or(1);
    let state = station.get_point(Some(target_side));
    let active_summary = if let Ok(tel) = state.telemetry.lock() {
        station
            .sessions
            .get_active_session_summary_for_side(target_side, &tel)
    } else {
        None
    };

    let saved_sessions = station.sessions.list_saved_sessions_filtered(query.side);
    logger::debug(
        "API",
        &format!(
            "Listed {} saved sessions (active session for side {}: {})",
            saved_sessions.len(),
            target_side,
            active_summary.is_some()
        ),
    );

    Json(json!({
        "active_session": active_summary,
        "sessions": saved_sessions,
    }))
}

#[derive(serde::Deserialize)]
pub struct ExportSessionQuery {
    pub format: Option<String>,
}

/// GET /api/sessions/:id/export?format=csv|txt|zip
/// Exports a session file in the requested format (csv, txt, zip). Defaults to csv.
async fn export_session_handler(
    State(station): State<SharedStation>,
    Path(id): Path<String>,
    Query(query): Query<ExportSessionQuery>,
) -> Result<Response, (StatusCode, Json<serde_json::Value>)> {
    if !crate::session::is_valid_session_id(&id) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Invalid session ID format" })),
        ));
    }

    let sessions_dir = station.sessions.get_sessions_dir();
    let csv_path = sessions_dir.join(format!("{}.csv", id));
    let txt_path = sessions_dir.join(format!("{}.txt", id));

    let fmt = query
        .format
        .as_deref()
        .unwrap_or("csv")
        .trim()
        .to_lowercase();
    logger::debug(
        "API",
        &format!("Export requested for session '{}' in format '{}'", id, fmt),
    );

    match fmt.as_str() {
        "csv" => {
            let content = tokio::task::spawn_blocking(move || std::fs::read(&csv_path))
                .await
                .map_err(|e| {
                    logger::error("API", &format!("CSV export task failed: {}", e));
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(json!({ "error": "Failed to read CSV file from disk" })),
                    )
                })?
                .map_err(|e| {
                    if e.kind() == std::io::ErrorKind::NotFound {
                        (
                            StatusCode::NOT_FOUND,
                            Json(json!({ "error": format!("Session CSV file not found for {}", id) })),
                        )
                    } else {
                        logger::error("API", &format!("Failed to read CSV file: {}", e));
                        (
                            StatusCode::INTERNAL_SERVER_ERROR,
                            Json(json!({ "error": "Failed to read CSV file from disk" })),
                        )
                    }
                })?;

            let mut headers = axum::http::HeaderMap::new();
            headers.insert(
                axum::http::header::CONTENT_TYPE,
                axum::http::HeaderValue::from_static("text/csv; charset=utf-8"),
            );
            if let Ok(disp) =
                axum::http::HeaderValue::from_str(&format!("attachment; filename=\"{}.csv\"", id))
            {
                headers.insert(axum::http::header::CONTENT_DISPOSITION, disp);
            }
            Ok((headers, content).into_response())
        }
        "txt" => {
            let content = tokio::task::spawn_blocking(move || std::fs::read(&txt_path))
                .await
                .map_err(|e| {
                    logger::error("API", &format!("TXT export task failed: {}", e));
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(json!({ "error": "Failed to read TXT file from disk" })),
                    )
                })?
                .map_err(|e| {
                    if e.kind() == std::io::ErrorKind::NotFound {
                        (
                            StatusCode::NOT_FOUND,
                            Json(json!({ "error": format!("Session TXT file not found for {}", id) })),
                        )
                    } else {
                        logger::error("API", &format!("Failed to read TXT file: {}", e));
                        (
                            StatusCode::INTERNAL_SERVER_ERROR,
                            Json(json!({ "error": "Failed to read TXT file from disk" })),
                        )
                    }
                })?;

            let mut headers = axum::http::HeaderMap::new();
            headers.insert(
                axum::http::header::CONTENT_TYPE,
                axum::http::HeaderValue::from_static("text/plain; charset=utf-8"),
            );
            if let Ok(disp) =
                axum::http::HeaderValue::from_str(&format!("attachment; filename=\"{}.txt\"", id))
            {
                headers.insert(axum::http::header::CONTENT_DISPOSITION, disp);
            }
            Ok((headers, content).into_response())
        }
        "zip" => {
            let zip_id = id.clone();
            let zip_data = tokio::task::spawn_blocking(
                move || -> Result<Vec<u8>, (StatusCode, &'static str)> {
                    let has_csv = csv_path.exists();
                    let has_txt = txt_path.exists();
                    if !has_csv && !has_txt {
                        return Err((StatusCode::NOT_FOUND, "No session files found on disk"));
                    }

                    let mut buffer = std::io::Cursor::new(Vec::new());
                    {
                        let mut zip = zip::ZipWriter::new(&mut buffer);
                        let options = zip::write::SimpleFileOptions::default()
                            .compression_method(zip::CompressionMethod::Deflated);
                        use std::io::Write;

                        if has_csv {
                            let csv_bytes = std::fs::read(&csv_path).map_err(|e| {
                                logger::error("API", &format!("Failed to read CSV for ZIP: {}", e));
                                (
                                    StatusCode::INTERNAL_SERVER_ERROR,
                                    "Failed to read CSV for ZIP",
                                )
                            })?;
                            zip.start_file(format!("{}.csv", zip_id), options)
                                .map_err(|e| {
                                    logger::error(
                                        "API",
                                        &format!("Failed to start ZIP CSV entry: {}", e),
                                    );
                                    (
                                        StatusCode::INTERNAL_SERVER_ERROR,
                                        "Failed to create ZIP entry",
                                    )
                                })?;
                            zip.write_all(&csv_bytes).map_err(|e| {
                                logger::error(
                                    "API",
                                    &format!("Failed to write CSV bytes into ZIP: {}", e),
                                );
                                (
                                    StatusCode::INTERNAL_SERVER_ERROR,
                                    "Failed to write into ZIP archive",
                                )
                            })?;
                        }

                        if has_txt {
                            let txt_bytes = std::fs::read(&txt_path).map_err(|e| {
                                logger::error("API", &format!("Failed to read TXT for ZIP: {}", e));
                                (
                                    StatusCode::INTERNAL_SERVER_ERROR,
                                    "Failed to read TXT for ZIP",
                                )
                            })?;
                            zip.start_file(format!("{}.txt", zip_id), options)
                                .map_err(|e| {
                                    logger::error(
                                        "API",
                                        &format!("Failed to start ZIP TXT entry: {}", e),
                                    );
                                    (
                                        StatusCode::INTERNAL_SERVER_ERROR,
                                        "Failed to create ZIP entry",
                                    )
                                })?;
                            zip.write_all(&txt_bytes).map_err(|e| {
                                logger::error(
                                    "API",
                                    &format!("Failed to write TXT bytes into ZIP: {}", e),
                                );
                                (
                                    StatusCode::INTERNAL_SERVER_ERROR,
                                    "Failed to write into ZIP archive",
                                )
                            })?;
                        }

                        zip.finish().map_err(|e| {
                            logger::error("API", &format!("Failed to finalize ZIP archive: {}", e));
                            (
                                StatusCode::INTERNAL_SERVER_ERROR,
                                "Failed to finalize ZIP archive",
                            )
                        })?;
                    }
                    Ok(buffer.into_inner())
                },
            )
            .await
            .map_err(|e| {
                logger::error("API", &format!("ZIP export task failed: {}", e));
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": "Failed to build ZIP archive" })),
                )
            })?
            .map_err(|(status, msg)| (status, Json(json!({ "error": msg }))))?;

            let mut headers = axum::http::HeaderMap::new();
            headers.insert(
                axum::http::header::CONTENT_TYPE,
                axum::http::HeaderValue::from_static("application/zip"),
            );
            if let Ok(disp) =
                axum::http::HeaderValue::from_str(&format!("attachment; filename=\"{}.zip\"", id))
            {
                headers.insert(axum::http::header::CONTENT_DISPOSITION, disp);
            }
            Ok((headers, zip_data).into_response())
        }
        _ => Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Unsupported export format. Supported formats: csv, txt, zip" })),
        )),
    }
}

/// DELETE /api/sessions/:id
/// Deletes the session files from disk.
async fn delete_session_handler(
    State(station): State<SharedStation>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    if id.trim().is_empty() || id.eq_ignore_ascii_case("active") {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({ "error": "Cannot delete currently active charging session" })),
        ));
    }

    logger::info("API", &format!("Delete requested for session '{}'", id));
    match station.sessions.delete_session(&id) {
        Ok(true) => Ok(Json(json!({
            "message": "Session deleted successfully",
            "id": id,
        }))),
        Ok(false) => Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": format!("Session '{}' not found", id) })),
        )),
        Err(err_msg) => {
            let status = if err_msg.contains("active") {
                StatusCode::CONFLICT
            } else {
                StatusCode::BAD_REQUEST
            };
            Err((status, Json(json!({ "error": err_msg }))))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hardware_specs::HardwareCapabilities;
    use crate::station::{AppState, StationManager};
    use crate::telemetry::{OcppChargePointStatus, SerialStatus};
    use std::sync::Arc;
    use tokio::sync::mpsc;

    fn make_test_station() -> (Arc<StationManager>, Arc<AppState>, mpsc::Receiver<Command>) {
        let (tx, rx) = mpsc::channel(20);
        let point1 = Arc::new(AppState::new_with_side(1, tx));
        {
            let mut info = point1.info.lock().unwrap();
            info.reference = "058001".to_string();
            info.serial_number = "TEST12345".to_string();
            info.hardware_version = "A".to_string();
            info.software_version = "1.03.25".to_string();
            info.link_version = "0.5.0-dev".to_string();
            info.week_year_production = "42W22".to_string();
            info.bluetooth_enabled = Some(true);
            info.capabilities = Some(HardwareCapabilities::from_reference("058001"));

            let mut tel = point1.telemetry.lock().unwrap();
            tel.serial.status = SerialStatus::UsbConnected;
            tel.greenup_state = "A".to_string();
            tel.limit_amps = 16;
            tel.eliot_limit_amps = Some(16);
            tel.charge_authorized = true;
        }
        let station = Arc::new(StationManager::new(point1.clone(), None));
        (station, point1, rx)
    }

    type DualTestStation = (
        Arc<StationManager>,
        Arc<AppState>,
        Arc<AppState>,
        mpsc::Receiver<Command>,
        mpsc::Receiver<Command>,
    );

    fn make_dual_test_station() -> DualTestStation {
        let (tx1, rx1) = mpsc::channel(20);
        let (tx2, rx2) = mpsc::channel(20);
        let point1 = Arc::new(AppState::new_with_side(1, tx1));
        let point2 = Arc::new(AppState::new_with_side(2, tx2));
        {
            let mut info1 = point1.info.lock().unwrap();
            info1.reference = "058011".to_string();
            info1.serial_number = "DUAL1".to_string();
            let mut tel1 = point1.telemetry.lock().unwrap();
            tel1.serial.status = SerialStatus::UsbConnected;
            tel1.greenup_state = "A".to_string();
            tel1.voltage = 230.0;
            tel1.power = 0.0;

            let mut info2 = point2.info.lock().unwrap();
            info2.reference = "058011".to_string();
            info2.serial_number = "DUAL2".to_string();
            let mut tel2 = point2.telemetry.lock().unwrap();
            tel2.serial.status = SerialStatus::UsbConnected;
            tel2.greenup_state = "D".to_string();
            tel2.current = 16.0;
            tel2.power = 3680.0;
            tel2.voltage = 230.0;
        }
        let station = Arc::new(StationManager::new(point1.clone(), Some(point2.clone())));
        (station, point1, point2, rx1, rx2)
    }

    #[test]
    fn test_is_valid_raw_command() {
        // Valid commands
        assert!(is_valid_raw_command("service"));
        assert!(is_valid_raw_command("0"));
        assert!(is_valid_raw_command("1"));
        assert!(is_valid_raw_command("WeekYearProduction?"));
        assert!(is_valid_raw_command("FM2:0"));
        assert!(is_valid_raw_command("TICTM:1"));
        assert!(is_valid_raw_command("12345678901234567890"));

        // Invalid commands
        assert!(!is_valid_raw_command(""));
        assert!(!is_valid_raw_command("123456789012345678901"));
        assert!(!is_valid_raw_command("FM2: 0"));
        assert!(!is_valid_raw_command("cmd\n"));
        assert!(!is_valid_raw_command("cmd\r\n"));
        assert!(!is_valid_raw_command("test;rm"));
        assert!(!is_valid_raw_command("cmd|pipe"));
        assert!(!is_valid_raw_command("$VAR"));
        assert!(!is_valid_raw_command("cmd=val"));
    }

    #[tokio::test]
    async fn test_state_and_connector_endpoints() {
        let (station, _p1, _rx) = make_test_station();

        // 1. GET /api/state (single point)
        let res_state = get_state(State(station.clone())).await.into_response();
        assert_eq!(res_state.status(), StatusCode::OK);

        // 2. GET /api/station
        let res_station = get_station(State(station.clone()), Query(SideQuery::default()))
            .await
            .into_response();
        assert_eq!(res_station.status(), StatusCode::OK);

        // 3. GET /api/connectors
        let res_connectors = get_connectors(State(station.clone())).await.into_response();
        assert_eq!(res_connectors.status(), StatusCode::OK);

        // 4. GET /api/connectors/:id
        let res_c1 = get_connector_by_id(State(station.clone()), axum::extract::Path(1))
            .await
            .into_response();
        assert_eq!(res_c1.status(), StatusCode::OK);
        let res_c99 = get_connector_by_id(State(station.clone()), axum::extract::Path(99))
            .await
            .into_response();
        assert_eq!(res_c99.status(), StatusCode::NOT_FOUND);

        // 5. GET /api/connectors/:id/meter
        let res_m1 = get_connector_meter_by_id(State(station.clone()), axum::extract::Path(1))
            .await
            .into_response();
        assert_eq!(res_m1.status(), StatusCode::OK);
        let res_m99 = get_connector_meter_by_id(State(station.clone()), axum::extract::Path(99))
            .await
            .into_response();
        assert_eq!(res_m99.status(), StatusCode::NOT_FOUND);

        // 6. GET /api/connectors/:id/status
        let res_s1 = get_connector_status_by_id(State(station.clone()), axum::extract::Path(1))
            .await
            .into_response();
        assert_eq!(res_s1.status(), StatusCode::OK);
        let res_s99 = get_connector_status_by_id(State(station.clone()), axum::extract::Path(99))
            .await
            .into_response();
        assert_eq!(res_s99.status(), StatusCode::NOT_FOUND);

        // 7. GET /api/meter & GET /api/status (primary)
        let res_meter = get_meter(State(station.clone()), Query(SideQuery { side: None }))
            .await
            .into_response();
        assert_eq!(res_meter.status(), StatusCode::OK);
        let res_status = get_status(State(station.clone()), Query(SideQuery { side: None }))
            .await
            .into_response();
        assert_eq!(res_status.status(), StatusCode::OK);

        // Dual point station tests
        let (dual_station, _dp1, _dp2, _drx1, _drx2) = make_dual_test_station();
        let dual_meter_p1 = get_meter(
            State(dual_station.clone()),
            Query(SideQuery { side: Some(1) }),
        )
        .await
        .into_response();
        assert_eq!(dual_meter_p1.status(), StatusCode::OK);

        let dual_status_p2 = get_status(
            State(dual_station.clone()),
            Query(SideQuery { side: Some(2) }),
        )
        .await
        .into_response();
        assert_eq!(dual_status_p2.status(), StatusCode::OK);

        let snap_res = get_state(State(dual_station.clone())).await.into_response();
        assert_eq!(snap_res.status(), StatusCode::OK);
        let snap = dual_station.snapshot();
        assert_eq!(
            snap.connectors[0].status.ocpp,
            OcppChargePointStatus::Available
        );
        assert_eq!(
            snap.connectors[1].status.ocpp,
            OcppChargePointStatus::Charging
        );
    }

    #[tokio::test]
    async fn test_set_voltage_endpoint() {
        let (station, point1, _rx) = make_test_station();

        // 1. Out of bounds voltage (< 100V) -> 400 Bad Request
        let res = set_voltage(
            State(station.clone()),
            Json(SetVoltagePayload {
                voltage: 80.0,
                ttl_seconds: Some(60),
            }),
        )
        .await
        .into_response();
        assert_eq!(res.status(), StatusCode::BAD_REQUEST);

        // 2. Out of bounds voltage (> 300V) -> 400 Bad Request
        let res = set_voltage(
            State(station.clone()),
            Json(SetVoltagePayload {
                voltage: 350.0,
                ttl_seconds: Some(60),
            }),
        )
        .await
        .into_response();
        assert_eq!(res.status(), StatusCode::BAD_REQUEST);

        // 3. Valid voltage -> 200 OK
        let res = set_voltage(
            State(station.clone()),
            Json(SetVoltagePayload {
                voltage: 236.4,
                ttl_seconds: Some(120),
            }),
        )
        .await
        .into_response();
        assert_eq!(res.status(), StatusCode::OK);

        {
            let tel1 = point1.telemetry.lock().unwrap();
            assert_eq!(tel1.voltage, 236.4);
            assert_eq!(tel1.voltage_source, "external");
            assert!(tel1.voltage_ttl_remaining_s.is_some());
        }

        // 4. Reset voltage with ttl=0 -> falls back to default 230V
        let res = set_voltage(
            State(station.clone()),
            Json(SetVoltagePayload {
                voltage: 230.0,
                ttl_seconds: Some(0),
            }),
        )
        .await
        .into_response();
        assert_eq!(res.status(), StatusCode::OK);

        {
            let tel1 = point1.telemetry.lock().unwrap();
            assert_eq!(tel1.voltage, 230.0);
            assert_eq!(tel1.voltage_source, "default");
            assert_eq!(tel1.voltage_ttl_remaining_s, None);
        }
    }

    #[tokio::test]
    async fn test_refresh_tic_endpoint_guards() {
        let (station, point1, _rx) = make_test_station();

        // 1. When USB serial is disconnected -> SERVICE_UNAVAILABLE (503)
        {
            let mut tel = point1.telemetry.lock().unwrap();
            tel.serial.status = SerialStatus::UsbDisconnected;
        }
        let response = refresh_tic(State(station.clone()), Query(SideQuery { side: None }))
            .await
            .into_response();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);

        // Mark USB connected
        {
            let mut tel = point1.telemetry.lock().unwrap();
            tel.serial.status = SerialStatus::UsbConnected;
        }

        // 2. Hardware without TIC (e.g. 058030) -> BAD_REQUEST (400)
        {
            let mut info = point1.info.lock().unwrap();
            info.capabilities = Some(HardwareCapabilities::from_reference("058030"));
        }
        let response = refresh_tic(State(station.clone()), Query(SideQuery { side: None }))
            .await
            .into_response();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);

        // 3. Hardware with TIC (058001), but state is not "A" -> BAD_REQUEST (400)
        {
            let mut info = point1.info.lock().unwrap();
            info.capabilities = Some(HardwareCapabilities::from_reference("058001"));
            let mut tel = point1.telemetry.lock().unwrap();
            tel.greenup_state = "C".to_string();
        }
        let response = refresh_tic(State(station.clone()), Query(SideQuery { side: None }))
            .await
            .into_response();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);

        // 4. Hardware with TIC and state is "A" -> OK (200)
        {
            let mut tel = point1.telemetry.lock().unwrap();
            tel.greenup_state = "A".to_string();
        }
        let response = refresh_tic(State(station.clone()), Query(SideQuery { side: None }))
            .await
            .into_response();
        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn test_refresh_tic_custom_cache_uses_configured_interval() {
        let (station, point1, mut rx) = make_test_station();
        point1.set_custom_firmware_enabled(true);
        station.set_tic_pull_interval_secs(15);

        point1.driver.update_usb(|u| {
            u.status = SerialStatus::UsbConnected;
        });
        point1.driver.update_raw(|raw| {
            raw.apply_event(&greenup_protocol::parse_line("SoftwareVersion:V00.11.90"));
            raw.apply_event(&greenup_protocol::parse_line("TICInfo:STANDARD;URMS1:230"));
        });
        point1.sync_from_driver();
        while rx.try_recv().is_ok() {}

        let res_refresh = refresh_tic(State(station.clone()), Query(SideQuery { side: None }))
            .await
            .into_response();
        assert_eq!(res_refresh.status(), StatusCode::OK);
        let body = axum::body::to_bytes(res_refresh.into_body(), usize::MAX)
            .await
            .unwrap();
        let json_val: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json_val["cached"], true);
        assert_eq!(json_val["message"], "TICInfo cache is fresh (< 15s)");

        let res_info =
            pull_tic_info_handler(State(station.clone()), Query(SideQuery { side: None }))
                .await
                .into_response();
        assert_eq!(res_info.status(), StatusCode::OK);
        let body_info = axum::body::to_bytes(res_info.into_body(), usize::MAX)
            .await
            .unwrap();
        let json_info: serde_json::Value = serde_json::from_slice(&body_info).unwrap();
        assert_eq!(json_info["cached"], true);
        assert_eq!(json_info["message"], "TICInfo cache is fresh (< 15s)");
        assert!(rx.try_recv().is_err());

        // Expire cache beyond configured 15s -> triggers fresh TICInfo? query
        if let Ok(mut tel) = point1.telemetry.lock() {
            tel.last_tic_info_at =
                Some(std::time::Instant::now() - std::time::Duration::from_secs(16));
        }
        let res_expired = refresh_tic(State(station.clone()), Query(SideQuery { side: None }))
            .await
            .into_response();
        assert_eq!(res_expired.status(), StatusCode::OK);
        let body_expired = axum::body::to_bytes(res_expired.into_body(), usize::MAX)
            .await
            .unwrap();
        let json_expired: serde_json::Value = serde_json::from_slice(&body_expired).unwrap();
        assert!(json_expired.get("cached").is_none());
        assert_eq!(json_expired["message"], "TICInfo? query sent");
        assert_eq!(
            rx.try_recv().unwrap(),
            Command::Custom(greenup_protocol::custom::CustomCommand::GetTicInfo)
        );
    }

    #[tokio::test]
    async fn test_sniffer_mode_command_guards() {
        let (tx, _rx) = mpsc::channel(20);
        let point1 = Arc::new(AppState::new_with_side_and_sniffer(1, true, tx));
        {
            let mut tel = point1.telemetry.lock().unwrap();
            tel.serial.status = SerialStatus::UsbConnected;
            tel.greenup_state = "A".to_string();
        }
        let station = Arc::new(StationManager::new(point1.clone(), None));

        assert!(point1.sniffer_mode());
        assert!(station.snapshot().station.serial_connection.sniffer_mode);

        // In Sniffer mode, all TX command APIs must return 403 Forbidden
        let res_charge = set_charge_state(
            State(station.clone()),
            Query(SideQuery { side: None }),
            Json(ChargeActionPayload {
                action: "enable".to_string(),
            }),
        )
        .await
        .into_response();
        assert_eq!(res_charge.status(), StatusCode::FORBIDDEN);

        let res_current = set_current(
            State(station.clone()),
            axum::extract::Path(16.0),
            Query(SideQuery { side: None }),
        )
        .await
        .into_response();
        assert_eq!(res_current.status(), StatusCode::FORBIDDEN);

        let res_raw = send_raw_command(
            State(station.clone()),
            Query(SideQuery { side: None }),
            "RESET".to_string(),
        )
        .await
        .into_response();
        assert_eq!(res_raw.status(), StatusCode::FORBIDDEN);

        let res_init = init_sequence(State(station.clone()), Query(SideQuery { side: None }))
            .await
            .into_response();
        assert_eq!(res_init.status(), StatusCode::FORBIDDEN);

        let res_reset = reset_board(State(station.clone()), Query(SideQuery { side: None }))
            .await
            .into_response();
        assert_eq!(res_reset.status(), StatusCode::FORBIDDEN);

        let res_bt = set_bluetooth(
            State(station.clone()),
            Query(SideQuery { side: None }),
            Json(BluetoothPayload { enabled: true }),
        )
        .await
        .into_response();
        assert_eq!(res_bt.status(), StatusCode::FORBIDDEN);

        let res_tic = refresh_tic(State(station.clone()), Query(SideQuery { side: None }))
            .await
            .into_response();
        assert_eq!(res_tic.status(), StatusCode::FORBIDDEN);

        // In Sniffer mode, set_voltage (software-only calculation) must still succeed (200 OK)
        let res_voltage = set_voltage(
            State(station.clone()),
            Json(SetVoltagePayload {
                voltage: 235.0,
                ttl_seconds: Some(60),
            }),
        )
        .await
        .into_response();
        assert_eq!(res_voltage.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn test_charge_actions_and_guards() {
        let (station, point1, mut rx) = make_test_station();

        // 1. USB disconnected -> 503
        {
            let mut tel = point1.telemetry.lock().unwrap();
            tel.serial.status = SerialStatus::UsbDisconnected;
        }
        let res = set_charge_state(
            State(station.clone()),
            Query(SideQuery { side: None }),
            Json(ChargeActionPayload {
                action: "enable".to_string(),
            }),
        )
        .await
        .into_response();
        assert_eq!(res.status(), StatusCode::SERVICE_UNAVAILABLE);

        // Reconnect USB
        {
            let mut tel = point1.telemetry.lock().unwrap();
            tel.serial.status = SerialStatus::UsbConnected;
        }

        // 2. Invalid & removed legacy actions -> 400
        let res = set_charge_state(
            State(station.clone()),
            Query(SideQuery { side: None }),
            Json(ChargeActionPayload {
                action: "invalid_action".to_string(),
            }),
        )
        .await
        .into_response();
        assert_eq!(res.status(), StatusCode::BAD_REQUEST);
        let res_pause = set_charge_state(
            State(station.clone()),
            Query(SideQuery { side: None }),
            Json(ChargeActionPayload {
                action: "pause".to_string(),
            }),
        )
        .await
        .into_response();
        assert_eq!(res_pause.status(), StatusCode::BAD_REQUEST);
        let res_resume = set_charge_state(
            State(station.clone()),
            Query(SideQuery { side: None }),
            Json(ChargeActionPayload {
                action: "resume".to_string(),
            }),
        )
        .await
        .into_response();
        assert_eq!(res_resume.status(), StatusCode::BAD_REQUEST);

        // 3. Action enable -> sends SetExternalSignal(false), SetDerogation(true) (NO AuthorizeType2)
        let res = set_charge_state(
            State(station.clone()),
            Query(SideQuery { side: None }),
            Json(ChargeActionPayload {
                action: "enable".to_string(),
            }),
        )
        .await
        .into_response();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(rx.recv().await.unwrap(), Command::SetExternalSignal(false));
        assert_eq!(rx.recv().await.unwrap(), Command::SetDerogation(true));
        assert!(rx.try_recv().is_err());

        // 4. Action disable -> sends SetDerogation(false), SetExternalSignal(true)
        let res = set_charge_state(
            State(station.clone()),
            Query(SideQuery { side: None }),
            Json(ChargeActionPayload {
                action: "disable".to_string(),
            }),
        )
        .await
        .into_response();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(rx.recv().await.unwrap(), Command::SetDerogation(false));
        assert_eq!(rx.recv().await.unwrap(), Command::SetExternalSignal(true));

        // 5. Action suspend / authorize -> sends SetChargeAuthorization(false / true)
        let res = set_charge_state(
            State(station.clone()),
            Query(SideQuery { side: None }),
            Json(ChargeActionPayload {
                action: "suspend".to_string(),
            }),
        )
        .await
        .into_response();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(
            rx.recv().await.unwrap(),
            Command::SetChargeAuthorization(false)
        );

        let res = set_charge_state(
            State(station.clone()),
            Query(SideQuery { side: None }),
            Json(ChargeActionPayload {
                action: "authorize".to_string(),
            }),
        )
        .await
        .into_response();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(
            rx.recv().await.unwrap(),
            Command::SetChargeAuthorization(true)
        );

        // 6. Action stop_session / start_session -> sends SetStartButton(false / true)
        let res = set_charge_state(
            State(station.clone()),
            Query(SideQuery { side: None }),
            Json(ChargeActionPayload {
                action: "stop_session".to_string(),
            }),
        )
        .await
        .into_response();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(rx.recv().await.unwrap(), Command::SetStartButton(false));

        let res = set_charge_state(
            State(station.clone()),
            Query(SideQuery { side: None }),
            Json(ChargeActionPayload {
                action: "start_session".to_string(),
            }),
        )
        .await
        .into_response();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(rx.recv().await.unwrap(), Command::SetStartButton(true));

        // 7. Hardware socket / override / unlock / sleep actions
        let extra_cases = [
            ("enable_type2", Command::AuthorizeType2(true)),
            ("disable_type2", Command::AuthorizeType2(false)),
            ("enable_domestic", Command::AuthorizeDomestic(true)),
            ("disable_domestic", Command::AuthorizeDomestic(false)),
            ("force_type2", Command::ForceType2(true)),
            ("unforce_type2", Command::ForceType2(false)),
            ("force_domestic", Command::ForceDomestic(true)),
            ("unforce_domestic", Command::ForceDomestic(false)),
            ("enable_derogation", Command::SetDerogation(true)),
            ("disable_derogation", Command::SetDerogation(false)),
            ("unlock", Command::Unlock),
            ("sleep", Command::SetSleep(true)),
            ("wake", Command::SetSleep(false)),
        ];
        for (action_name, expected_cmd) in extra_cases {
            let res = set_charge_state(
                State(station.clone()),
                Query(SideQuery { side: None }),
                Json(ChargeActionPayload {
                    action: action_name.to_string(),
                }),
            )
            .await
            .into_response();
            assert_eq!(res.status(), StatusCode::OK, "action {}", action_name);
            assert_eq!(
                rx.recv().await.unwrap(),
                expected_cmd,
                "action {}",
                action_name
            );
        }

        // 8. Action disable while local_override is active -> 200 OK ignored, no serial command sent
        point1.driver.update_both(|raw, usb| {
            usb.status = SerialStatus::UsbConnected;
            raw.state = Some("D".to_string());
            raw.fm2 = Some(true);
            raw.em = Some("XX1".to_string());
        });
        point1.set_local_override_disable_lock_secs(30);
        let res = set_charge_state(
            State(station.clone()),
            Query(SideQuery { side: None }),
            Json(ChargeActionPayload {
                action: "disable".to_string(),
            }),
        )
        .await
        .into_response();
        assert_eq!(res.status(), StatusCode::OK);
        let body = axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap();
        let json_val: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json_val["status"], "ignored");
        assert_eq!(json_val["reason"], "local_override_active");
        assert_eq!(json_val["local_override"], true);
        assert!(rx.try_recv().is_err());

        // 9. Setting lock to 0 allows disable and clears local_override
        point1.set_local_override_disable_lock_secs(0);
        let res = set_charge_state(
            State(station.clone()),
            Query(SideQuery { side: None }),
            Json(ChargeActionPayload {
                action: "disable".to_string(),
            }),
        )
        .await
        .into_response();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(rx.recv().await.unwrap(), Command::SetDerogation(false));
        assert_eq!(rx.recv().await.unwrap(), Command::SetExternalSignal(true));
        assert!(!point1.to_connector_data().status.local_override);

        // 10. CAU actions (suspend / authorize) are rejected with 400 when TIC is active
        point1.driver.update_raw(|raw| {
            raw.tic_test_b = Some("9600".to_string());
        });
        for cau_action in ["suspend", "authorize"] {
            let res = set_charge_state(
                State(station.clone()),
                Query(SideQuery { side: None }),
                Json(ChargeActionPayload {
                    action: cau_action.to_string(),
                }),
            )
            .await
            .into_response();
            assert_eq!(
                res.status(),
                StatusCode::BAD_REQUEST,
                "action {}",
                cau_action
            );
            let body = axum::body::to_bytes(res.into_body(), usize::MAX)
                .await
                .unwrap();
            let json_val: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(json_val["error"], "not supported while TIC active");
            assert!(rx.try_recv().is_err());
        }
    }

    #[tokio::test]
    async fn test_current_limit_endpoints_and_guards() {
        let (station, point1, mut rx) = make_test_station();

        // 1. USB disconnected -> 503
        {
            let mut tel = point1.telemetry.lock().unwrap();
            tel.serial.status = SerialStatus::UsbDisconnected;
        }
        let res = set_current(
            State(station.clone()),
            axum::extract::Path(16.0),
            Query(SideQuery { side: None }),
        )
        .await
        .into_response();
        assert_eq!(res.status(), StatusCode::SERVICE_UNAVAILABLE);

        // Reconnect USB
        {
            let mut tel = point1.telemetry.lock().unwrap();
            tel.serial.status = SerialStatus::UsbConnected;
            tel.greenup_state = "A".to_string();
        }

        // 2. Out of bounds current (< 7 or > 32) -> 400
        let res_low = set_current(
            State(station.clone()),
            axum::extract::Path(6.0),
            Query(SideQuery { side: None }),
        )
        .await
        .into_response();
        assert_eq!(res_low.status(), StatusCode::BAD_REQUEST);

        let res_high = set_current(
            State(station.clone()),
            axum::extract::Path(33.0),
            Query(SideQuery { side: None }),
        )
        .await
        .into_response();
        assert_eq!(res_high.status(), StatusCode::BAD_REQUEST);

        // 3. Valid current limit in State A -> 200 OK, sends ONLY SetDirectCurrentLimit(24) (CC:24)
        let res = set_current(
            State(station.clone()),
            axum::extract::Path(24.0),
            Query(SideQuery { side: None }),
        )
        .await
        .into_response();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(rx.recv().await.unwrap(), Command::SetDirectCurrentLimit(24));
        assert!(rx.try_recv().is_err());

        // 4. Valid current limit in State C -> sends ONLY SetDirectCurrentLimit(16) (CC:16)
        {
            let mut tel = point1.telemetry.lock().unwrap();
            tel.greenup_state = "C".to_string();
        }
        let res = set_current(
            State(station.clone()),
            axum::extract::Path(16.0),
            Query(SideQuery { side: None }),
        )
        .await
        .into_response();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(rx.recv().await.unwrap(), Command::SetDirectCurrentLimit(16));
        assert!(rx.try_recv().is_err());

        // 5. Decimal inputs with round()
        // 16.7 -> rounded to 17
        let res_round_up = set_current(
            State(station.clone()),
            axum::extract::Path(16.7),
            Query(SideQuery { side: None }),
        )
        .await
        .into_response();
        assert_eq!(res_round_up.status(), StatusCode::OK);
        assert_eq!(rx.recv().await.unwrap(), Command::SetDirectCurrentLimit(17));

        // 16.2 -> rounded to 16
        let res_round_down = set_current(
            State(station.clone()),
            axum::extract::Path(16.2),
            Query(SideQuery { side: None }),
        )
        .await
        .into_response();
        assert_eq!(res_round_down.status(), StatusCode::OK);
        assert_eq!(rx.recv().await.unwrap(), Command::SetDirectCurrentLimit(16));

        // Bounds testing with decimals: 6.6 -> rounds to 7 (valid)
        let res_bound_ok = set_current(
            State(station.clone()),
            axum::extract::Path(6.6),
            Query(SideQuery { side: None }),
        )
        .await
        .into_response();
        assert_eq!(res_bound_ok.status(), StatusCode::OK);
        assert_eq!(rx.recv().await.unwrap(), Command::SetDirectCurrentLimit(7));

        // 6.4 -> rounds to 6 (out of bounds -> 400)
        let res_bound_nok = set_current(
            State(station.clone()),
            axum::extract::Path(6.4),
            Query(SideQuery { side: None }),
        )
        .await
        .into_response();
        assert_eq!(res_bound_nok.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn test_bluetooth_endpoint() {
        let (station, point1, mut rx) = make_test_station();

        // 1. Disconnected -> 503
        {
            let mut tel = point1.telemetry.lock().unwrap();
            tel.serial.status = SerialStatus::UsbDisconnected;
        }
        let res = set_bluetooth(
            State(station.clone()),
            Query(SideQuery { side: None }),
            Json(BluetoothPayload { enabled: true }),
        )
        .await
        .into_response();
        assert_eq!(res.status(), StatusCode::SERVICE_UNAVAILABLE);

        // Reconnect
        {
            let mut tel = point1.telemetry.lock().unwrap();
            tel.serial.status = SerialStatus::UsbConnected;
        }

        // 2. Enable Bluetooth -> 200 OK, sends SetBluetooth(true)
        let res = set_bluetooth(
            State(station.clone()),
            Query(SideQuery { side: None }),
            Json(BluetoothPayload { enabled: true }),
        )
        .await
        .into_response();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(rx.recv().await.unwrap(), Command::SetBluetooth(true));

        // 3. Disable Bluetooth -> 200 OK, sends SetBluetooth(false)
        let res = set_bluetooth(
            State(station.clone()),
            Query(SideQuery { side: None }),
            Json(BluetoothPayload { enabled: false }),
        )
        .await
        .into_response();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(rx.recv().await.unwrap(), Command::SetBluetooth(false));
    }

    #[tokio::test]
    async fn test_init_and_reset_endpoints() {
        let (station, point1, mut rx) = make_test_station();

        // 1. Disconnected -> 503
        {
            let mut tel = point1.telemetry.lock().unwrap();
            tel.serial.status = SerialStatus::UsbDisconnected;
        }
        let res_init = init_sequence(State(station.clone()), Query(SideQuery { side: None }))
            .await
            .into_response();
        assert_eq!(res_init.status(), StatusCode::SERVICE_UNAVAILABLE);
        let res_reset = reset_board(State(station.clone()), Query(SideQuery { side: None }))
            .await
            .into_response();
        assert_eq!(res_reset.status(), StatusCode::SERVICE_UNAVAILABLE);

        // Reconnect
        {
            let mut tel = point1.telemetry.lock().unwrap();
            tel.serial.status = SerialStatus::UsbConnected;
        }

        // 2. Init -> 200 OK
        let res_init = init_sequence(State(station.clone()), Query(SideQuery { side: None }))
            .await
            .into_response();
        assert_eq!(res_init.status(), StatusCode::OK);

        // 3. Reset -> 200 OK, sends Command::Reset
        let res_reset = reset_board(State(station.clone()), Query(SideQuery { side: None }))
            .await
            .into_response();
        assert_eq!(res_reset.status(), StatusCode::OK);
        assert_eq!(rx.recv().await.unwrap(), Command::Reset);
    }

    #[tokio::test]
    async fn test_raw_command_endpoint() {
        let (station, point1, mut rx) = make_test_station();

        // 1. Disconnected -> 503
        {
            let mut tel = point1.telemetry.lock().unwrap();
            tel.serial.status = SerialStatus::UsbDisconnected;
        }
        let res = send_raw_command(
            State(station.clone()),
            Query(SideQuery { side: None }),
            "State?".to_string(),
        )
        .await
        .into_response();
        assert_eq!(res.status(), StatusCode::SERVICE_UNAVAILABLE);

        // Reconnect
        {
            let mut tel = point1.telemetry.lock().unwrap();
            tel.serial.status = SerialStatus::UsbConnected;
        }

        // 2. Invalid format -> 400
        let res_bad = send_raw_command(
            State(station.clone()),
            Query(SideQuery { side: None }),
            "cmd with space".to_string(),
        )
        .await
        .into_response();
        assert_eq!(res_bad.status(), StatusCode::BAD_REQUEST);

        // 3. Valid command -> 200 OK, sends Raw
        let res_ok = send_raw_command(
            State(station.clone()),
            Query(SideQuery { side: None }),
            "State?".to_string(),
        )
        .await
        .into_response();
        assert_eq!(res_ok.status(), StatusCode::OK);
        assert_eq!(rx.recv().await.unwrap(), Command::Raw("State?".to_string()));
    }

    #[tokio::test]
    async fn test_logs_and_level_endpoints() {
        // 1. GET /api/logs
        let res_logs = get_logs().await.into_response();
        assert_eq!(res_logs.status(), StatusCode::OK);

        // 2. GET /api/logs/level
        let res_level = get_log_level_handler().await.into_response();
        assert_eq!(res_level.status(), StatusCode::OK);

        // 3. POST /api/logs/level (valid)
        let res_set_debug = set_log_level_handler(Json(LogLevelPayload {
            level: "DEBUG".to_string(),
        }))
        .await
        .into_response();
        assert_eq!(res_set_debug.status(), StatusCode::OK);

        // 4. POST /api/logs/level (invalid)
        let res_set_bad = set_log_level_handler(Json(LogLevelPayload {
            level: "INVALID_LEVEL_123".to_string(),
        }))
        .await
        .into_response();
        assert_eq!(res_set_bad.status(), StatusCode::BAD_REQUEST);

        // 5. GET /api/logs/export
        let res_export = export_logs().await.into_response();
        assert_eq!(res_export.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn test_sessions_endpoints() {
        let (station, _p1, _rx) = make_test_station();

        // 1. GET /api/sessions -> 200 OK
        let res_sessions =
            list_sessions_handler(State(station.clone()), Query(SideQuery { side: None }))
                .await
                .into_response();
        assert_eq!(res_sessions.status(), StatusCode::OK);

        // 2. DELETE /api/sessions/active -> 409 Conflict (cannot delete active session)
        let res_del_active =
            delete_session_handler(State(station.clone()), Path("active".to_string())).await;
        assert!(res_del_active.is_err());
        assert_eq!(res_del_active.unwrap_err().0, StatusCode::CONFLICT);

        // 3. DELETE /api/sessions/non_existent -> 404 Not Found
        let res_del_unknown = delete_session_handler(
            State(station.clone()),
            Path("non_existent_session_id_404".to_string()),
        )
        .await;
        assert!(res_del_unknown.is_err());
        assert_eq!(res_del_unknown.unwrap_err().0, StatusCode::NOT_FOUND);

        // 4. GET /api/sessions/:id/export with invalid format -> 400 Bad Request
        let res_export_bad = export_session_handler(
            State(station.clone()),
            Path("some_session".to_string()),
            Query(ExportSessionQuery {
                format: Some("invalid_format".to_string()),
            }),
        )
        .await;
        assert!(res_export_bad.is_err());
        assert_eq!(res_export_bad.unwrap_err().0, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn test_kiosk_mode_vs_standard_router() {
        use axum::body::Body;
        use tower::ServiceExt;

        let (station, _p1, _rx) = make_test_station();

        // 1. Standard Mode (kiosk_mode = false) with token
        let strict_config = HttpConfig {
            bind: "0.0.0.0:8080".to_string(),
            api_token: Some("secret_pass_123".to_string()),
            kiosk_mode: false,
        };
        let app_strict = build_router(station.clone(), strict_config);

        // GET /api/state without token -> 401 Unauthorized
        let res = app_strict
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .uri("/api/state")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

        // GET /api/auth/status without token -> 200 OK (public endpoint)
        let res = app_strict
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .uri("/api/auth/status")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);

        // GET /api/state WITH Bearer token -> 200 OK
        let res = app_strict
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .uri("/api/state")
                    .header("Authorization", "Bearer secret_pass_123")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);

        // 2. Kiosk Mode (kiosk_mode = true) with token
        let kiosk_config = HttpConfig {
            bind: "0.0.0.0:8080".to_string(),
            api_token: Some("secret_pass_123".to_string()),
            kiosk_mode: true,
        };
        let app_kiosk = build_router(station.clone(), kiosk_config);

        // GET /api/state without token -> 200 OK in Kiosk mode!
        let res = app_kiosk
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .uri("/api/state")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);

        // GET /api/station without token -> 200 OK in Kiosk mode!
        let res = app_kiosk
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .uri("/api/station")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);

        // GET /api/logs without token -> 200 OK in Kiosk mode!
        let res = app_kiosk
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .uri("/api/logs")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);

        // GET /api/sessions/2026-11-02_12-00-00_point1/export without token -> reaches handler (404 Not Found, NOT 401)
        let res = app_kiosk
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .uri("/api/sessions/2026-11-02_12-00-00_point1/export?format=csv")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::NOT_FOUND);

        // DELETE /api/sessions/2026-11-02_12-00-00_point1 without token -> 401 Unauthorized!
        let res = app_kiosk
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("DELETE")
                    .uri("/api/sessions/2026-11-02_12-00-00_point1")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

        // Sensitive GET /api/logs/export without token -> 401 Unauthorized!
        let res = app_kiosk
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .uri("/api/logs/export")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

        // Sensitive POST /api/charge without token -> 401 Unauthorized!
        let res = app_kiosk
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/api/charge")
                    .header("Content-Type", "application/json")
                    .body(Body::from(r#"{"action":"enable"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

        // Sensitive POST /api/current/16 without token -> 401 Unauthorized!
        let res = app_kiosk
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/api/current/16")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

        // Sensitive POST /api/charge WITH Bearer token -> 200 OK in Kiosk mode!
        let res = app_kiosk
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/api/charge")
                    .header("Content-Type", "application/json")
                    .header("Authorization", "Bearer secret_pass_123")
                    .body(Body::from(r#"{"action":"enable"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn test_pwa_assets_are_public() {
        use axum::body::Body;
        use tower::ServiceExt;

        let (station, _p1, _rx) = make_test_station();
        let strict_config = HttpConfig {
            bind: "0.0.0.0:8080".to_string(),
            api_token: Some("secret_pass_123".to_string()),
            kiosk_mode: false,
        };
        let app = build_router(station, strict_config);

        let res = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .uri("/manifest.json")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(
            res.headers().get(axum::http::header::CONTENT_TYPE).unwrap(),
            "application/manifest+json; charset=utf-8"
        );

        for icon_path in [
            "/icons/icon-192.png",
            "/icons/icon-512.png",
            "/icons/apple-touch-icon.png",
        ] {
            let res = app
                .clone()
                .oneshot(
                    axum::http::Request::builder()
                        .uri(icon_path)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::OK);
            assert_eq!(
                res.headers().get(axum::http::header::CONTENT_TYPE).unwrap(),
                "image/png"
            );
        }
    }

    #[tokio::test]
    async fn test_console_refresh_button_assets_and_logs_endpoint() {
        use axum::body::Body;
        use tower::ServiceExt;

        let (station, _point1, _rx) = make_test_station();
        let app = build_router(station, HttpConfig::default());

        let html_res = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .uri("/")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(html_res.status(), StatusCode::OK);
        let html = String::from_utf8(
            axum::body::to_bytes(html_res.into_body(), usize::MAX)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap();
        let idx_refresh = html
            .find("id=\"btnConsoleRefresh\"")
            .expect("btnConsoleRefresh present");
        let idx_copy = html
            .find("id=\"btnConsoleCopy\"")
            .expect("btnConsoleCopy present");
        assert!(
            idx_refresh < idx_copy,
            "btnConsoleRefresh must appear to the left of btnConsoleCopy"
        );
        assert!(html.contains("id=\"lblSliderMin\""));
        assert!(html.contains("id=\"lblSliderMax\""));

        let controls_res = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .uri("/js/controls.js")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(controls_res.status(), StatusCode::OK);
        let controls_js = String::from_utf8(
            axum::body::to_bytes(controls_res.into_body(), usize::MAX)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap();
        assert!(controls_js.contains("updateSliderBounds"));

        let js_res = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .uri("/js/console.js")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(js_res.status(), StatusCode::OK);
        let js = String::from_utf8(
            axum::body::to_bytes(js_res.into_body(), usize::MAX)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap();
        assert!(js.contains("refreshConsoleLogs"));
        assert!(js.contains("btnConsoleRefresh"));

        for path in ["/locales/fr.json", "/locales/en.json"] {
            let loc_res = app
                .clone()
                .oneshot(
                    axum::http::Request::builder()
                        .uri(path)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(loc_res.status(), StatusCode::OK);
            let loc: serde_json::Value = serde_json::from_slice(
                &axum::body::to_bytes(loc_res.into_body(), usize::MAX)
                    .await
                    .unwrap(),
            )
            .unwrap();
            assert!(
                loc["console"]["refresh_title"].is_string(),
                "missing console.refresh_title in {}",
                path
            );
        }

        let logs_res = app
            .oneshot(
                axum::http::Request::builder()
                    .uri("/api/logs")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(logs_res.status(), StatusCode::OK);
        let logs: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(logs_res.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        assert!(logs.is_array());
    }
}
