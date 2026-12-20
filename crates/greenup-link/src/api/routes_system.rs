use axum::{
    extract::{Query, State},
    http::StatusCode,
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse,
    },
    Json,
};
use greenup_driver::logger;
use greenup_protocol::Command;
use serde_json::json;
use std::convert::Infallible;
use tokio_stream::wrappers::BroadcastStream;
use tokio_stream::StreamExt;

use super::{check_mode_allows_commands, check_serial_connected, SideQuery};
use crate::station::SharedStation;

/// GET /api/logs
pub(super) async fn get_logs() -> impl IntoResponse {
    let logs = logger::get_recent_logs();
    logger::trace(
        "API",
        &format!("Fetching recent logs buffer ({} entries)", logs.len()),
    );
    Json(logs)
}

/// GET /api/logs/stream (SSE)
pub(super) async fn stream_logs() -> Sse<impl tokio_stream::Stream<Item = Result<Event, Infallible>>>
{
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
pub(super) async fn export_logs() -> impl IntoResponse {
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
pub(super) async fn get_log_level_handler() -> impl IntoResponse {
    let current = logger::get_log_level();
    let max_console_logs = logger::get_max_recent_logs();
    logger::debug("API", &format!("Log level requested: {}", current.as_str()));
    Json(json!({ "level": current.as_str(), "max_console_logs": max_console_logs }))
}

/// POST /api/logs/level
pub(super) async fn set_log_level_handler(
    Json(payload): Json<LogLevelPayload>,
) -> impl IntoResponse {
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

/// POST /api/update/check
/// Triggers an immediate GitHub release check (subject to a 30s cooldown).
pub(super) async fn check_updates_handler(
    State(station): State<SharedStation>,
) -> impl IntoResponse {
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

/// POST /api/init
pub(super) async fn init_sequence(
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
pub(super) async fn reset_board(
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
