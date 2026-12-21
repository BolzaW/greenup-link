mod assets;
mod routes_control;
mod routes_sessions;
mod routes_state;
mod routes_system;
#[cfg(test)]
mod tests;

use axum::{
    extract::{DefaultBodyLimit, Request},
    http::{
        header::{
            HeaderValue, CACHE_CONTROL, REFERRER_POLICY, X_CONTENT_TYPE_OPTIONS, X_FRAME_OPTIONS,
        },
        StatusCode,
    },
    middleware::Next,
    response::Response,
    routing::{get, post},
    Json, Router,
};
use greenup_driver::logger;
use serde_json::json;
use std::sync::Arc;

use crate::auth::{self, AuthState, SharedAuthState};
use crate::config::HttpConfig;
use crate::station::{SharedState, SharedStation};

pub use routes_control::{
    BluetoothPayload, ChargeActionPayload, SetLifetimeEnergyPayload, SetVoltagePayload,
};
pub use routes_sessions::ExportSessionQuery;
pub use routes_system::LogLevelPayload;

use routes_control::{
    get_tic_info_handler, pull_tic_info_handler, refresh_tic, send_raw_command, set_bluetooth,
    set_charge_state, set_current, set_lifetime_energy, set_tic_mode_handler, set_voltage,
};
use routes_sessions::{delete_session_handler, export_session_handler, list_sessions_handler};
use routes_state::{
    get_connector_by_id, get_connector_meter_by_id, get_connector_status_by_id, get_connectors,
    get_driver_raw, get_meter, get_state, get_station, get_status,
};
use routes_system::{
    check_updates_handler, export_logs, get_log_level_handler, get_logs, init_sequence,
    reset_board, set_log_level_handler, stream_logs,
};

const MAX_REQUEST_BODY_SIZE: usize = 4096;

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
        .route("/api/meter/lifetime-energy", post(set_lifetime_energy))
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

    assets::register_asset_routes(Router::new())
        .merge(api_router)
        .layer(axum::middleware::from_fn(security_headers_middleware))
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
