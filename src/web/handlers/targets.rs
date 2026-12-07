//! `/api/targets`: manage and switch between target computers.

use axum::{
    extract::{Path, Query, State},
    Json,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use typeshare::typeshare;

use crate::config::{
    TargetAtxConfig, TargetAudioConfig, TargetConfig, TargetHidConfig, TargetWolConfig,
    VideoConfig,
};
use crate::error::Result;
use crate::state::AppState;
use crate::targets::{self, TargetChanges};

#[typeshare]
#[derive(Debug, Serialize)]
pub struct TargetView {
    pub target: TargetConfig,
    /// Kernel node of the capture device (`/dev/videoN`), `None` if missing.
    pub video_node: Option<String>,
    /// Kernel node of the CH9329 port (`/dev/ttyUSBn`), `None` if missing.
    pub serial_node: Option<String>,
    /// Kernel node of the ATX relay device, `None` if missing or unused.
    pub atx_node: Option<String>,
}

#[typeshare]
#[derive(Debug, Serialize)]
pub struct TargetsResponse {
    /// Multi-target mode is on.
    pub enabled: bool,
    /// Active target, `None` in single-target mode.
    pub active_id: Option<String>,
    /// Empty in single-target mode.
    pub targets: Vec<TargetView>,
}

#[typeshare]
#[derive(Debug, Serialize)]
pub struct TargetActivateResponse {
    pub active: TargetConfig,
    /// Non-fatal problems, e.g. audio disabled because no sound card was found.
    pub warnings: Vec<String>,
}

#[typeshare]
#[derive(Debug, Serialize)]
pub struct TargetWakeResponse {
    pub mac_address: String,
}

/// Create (`name` required) or update (all fields optional) a target.
#[typeshare]
#[derive(Debug, Default, Deserialize)]
pub struct TargetRequest {
    pub name: Option<String>,
    pub video: Option<VideoConfig>,
    pub hid: Option<TargetHidConfig>,
    pub audio: Option<TargetAudioConfig>,
    pub wol: Option<TargetWolConfig>,
    pub atx: Option<TargetAtxConfig>,
}

impl From<TargetRequest> for TargetChanges {
    fn from(req: TargetRequest) -> Self {
        Self {
            name: req.name,
            video: req.video,
            hid: req.hid,
            audio: req.audio,
            wol: req.wol,
            atx: req.atx,
        }
    }
}

#[typeshare]
#[derive(Debug, Deserialize)]
pub struct TargetModeRequest {
    pub enabled: bool,
}

#[derive(Debug, Default, Deserialize)]
pub struct ActivateQuery {
    /// Switch even if the target's devices are missing.
    #[serde(default)]
    pub force: bool,
}

pub async fn list_targets(State(state): State<Arc<AppState>>) -> Json<TargetsResponse> {
    let config = state.config.get();
    Json(TargetsResponse {
        enabled: config.targets.is_some(),
        active_id: config
            .targets
            .as_ref()
            .and_then(|targets| targets.active_id.clone()),
        targets: targets::targets_view(&config)
            .into_iter()
            .map(|target| {
                let roots = targets::DeviceRoots::default();
                let node = |path: &str| {
                    roots
                        .kernel_path(path)
                        .map(|node| node.to_string_lossy().into_owned())
                };
                TargetView {
                    video_node: target.video.device.as_deref().and_then(node),
                    serial_node: node(&target.hid.ch9329_port),
                    atx_node: node(&target.atx.device),
                    target,
                }
            })
            .collect(),
    })
}

pub async fn create_target(
    State(state): State<Arc<AppState>>,
    Json(req): Json<TargetRequest>,
) -> Result<Json<TargetConfig>> {
    if req.name.as_deref().is_none_or(|name| name.trim().is_empty()) {
        return Err(crate::error::AppError::BadRequest(
            "Target name is required".into(),
        ));
    }
    Ok(Json(targets::create_target(&state, req.into()).await?))
}

pub async fn update_target(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<TargetRequest>,
) -> Result<Json<TargetActivateResponse>> {
    let outcome = targets::update_target(&state, &id, req.into()).await?;
    Ok(Json(TargetActivateResponse {
        active: outcome.active,
        warnings: outcome.warnings,
    }))
}

pub async fn delete_target(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<TargetsResponse>> {
    targets::delete_target(&state, &id).await?;
    Ok(list_targets(State(state)).await)
}

pub async fn activate_target(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(query): Query<ActivateQuery>,
) -> Result<Json<TargetActivateResponse>> {
    let outcome = targets::switch_target(&state, &id, query.force).await?;
    Ok(Json(TargetActivateResponse {
        active: outcome.active,
        warnings: outcome.warnings,
    }))
}

pub async fn wake_target(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<TargetWakeResponse>> {
    let mac_address = targets::wake_target(&state, &id).await?;
    Ok(Json(TargetWakeResponse { mac_address }))
}

/// Turn multi-target mode on (current settings become the first target) or
/// off (back to single-target mode with the active target's settings).
pub async fn set_target_mode(
    State(state): State<Arc<AppState>>,
    Json(req): Json<TargetModeRequest>,
) -> Result<Json<TargetsResponse>> {
    targets::set_enabled(&state, req.enabled).await?;
    Ok(list_targets(State(state)).await)
}

/// Press an ATX button of a target without switching to it.
pub async fn power_target(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<crate::atx::AtxPowerRequest>,
) -> Result<Json<serde_json::Value>> {
    targets::power::press(&state, &id, req.action).await?;
    Ok(Json(serde_json::json!({ "success": true })))
}
