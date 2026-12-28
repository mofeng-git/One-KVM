use axum::Json;
use serde::{Deserialize, Serialize};

use crate::clipboard;
use crate::error::{AppError, Result};

#[derive(Debug, Serialize)]
pub struct ClipboardLatestResponse {
    pub success: bool,
    pub text: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ClipboardSendRequest {
    pub text: String,
}

#[derive(Debug, Serialize)]
pub struct ClipboardSendResponse {
    pub success: bool,
    pub message: Option<String>,
}

pub async fn clipboard_status() -> Json<clipboard::ClipboardStatus> {
    Json(clipboard::service().status())
}

pub async fn clipboard_latest() -> Json<ClipboardLatestResponse> {
    Json(ClipboardLatestResponse {
        success: true,
        text: clipboard::service().latest_text(),
    })
}

pub async fn clipboard_send(
    Json(request): Json<ClipboardSendRequest>,
) -> Result<Json<ClipboardSendResponse>> {
    clipboard::service()
        .send_text(request.text)
        .await
        .map_err(AppError::BadRequest)?;
    Ok(Json(ClipboardSendResponse {
        success: true,
        message: None,
    }))
}
