use axum::{
    extract::{Query, State},
    http::StatusCode,
    response::IntoResponse,
    Json,
};
use greenup_driver::logger;
use serde_json::json;

use super::SideQuery;
use crate::station::SharedStation;

/// GET /api/state
/// Returns the full unified station snapshot (OCPP 1.6-J & EVCC aligned).
pub(super) async fn get_state(State(station): State<SharedStation>) -> impl IntoResponse {
    logger::trace("API", "GET request /api/state");
    Json(station.snapshot())
}

/// GET /api/station
/// Returns the station hardware identity and system status.
pub(super) async fn get_station(
    State(station): State<SharedStation>,
    Query(query): Query<SideQuery>,
) -> impl IntoResponse {
    logger::trace("API", "GET request /api/station");
    Json(station.station_for_side(query.side))
}

/// Returns all charge point connectors and their current states.
pub(super) async fn get_connectors(State(station): State<SharedStation>) -> impl IntoResponse {
    logger::trace("API", "GET request /api/connectors");
    Json(station.snapshot().connectors)
}

/// GET /api/connectors/:id
/// Returns a specific charge point connector by its ID (1 or 2).
pub(super) async fn get_connector_by_id(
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
pub(super) async fn get_connector_meter_by_id(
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
pub(super) async fn get_connector_status_by_id(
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
pub(super) async fn get_meter(
    State(station): State<SharedStation>,
    Query(query): Query<SideQuery>,
) -> impl IntoResponse {
    let state = station.get_point(query.side);
    Json(state.to_connector_data().meter)
}

/// GET /api/status
/// Returns charge automaton status (OCPP / IEC) for the primary (or queried ?side=X) connector.
/// Tailored for fast EVCC / Home Assistant status polling.
pub(super) async fn get_status(
    State(station): State<SharedStation>,
    Query(query): Query<SideQuery>,
) -> impl IntoResponse {
    let state = station.get_point(query.side);
    Json(state.to_connector_data().status)
}

/// GET /api/driver/raw
/// Returns the raw low-level JSON snapshot (`AtmegaRawState` + `UsbLinkState`) directly from `greenup-driver`.
pub(super) async fn get_driver_raw(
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
