use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use greenup_driver::logger;
use serde_json::json;

use super::SideQuery;
use crate::station::SharedStation;

// ==============================================================================
// SESSION HISTORY API HANDLERS
// ==============================================================================

/// GET /api/sessions
/// Returns the list of all saved sessions and the live summary of the currently active session (if any).
pub(super) async fn list_sessions_handler(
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
pub(super) async fn export_session_handler(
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
pub(super) async fn delete_session_handler(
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
