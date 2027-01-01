use super::inventory::{validated_video_node, VideoInputStatusQuery};
use crate::{
    config::CaptureProfile,
    error::{AppError, Result},
    state::AppState,
    video::ms21xx,
};
use axum::{
    extract::{Query, State},
    Json,
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

fn path(device: &str) -> Result<PathBuf> {
    validated_video_node(device, Path::new("/sys/class/video4linux"))
        .ok_or_else(|| AppError::BadRequest("Invalid video device".into()))
}

fn failure(e: impl std::fmt::Display) -> AppError {
    AppError::VideoError(e.to_string())
}

pub(crate) async fn get(
    Query(query): Query<VideoInputStatusQuery>,
) -> Result<Json<ms21xx::Details>> {
    let path = path(&query.device)?;
    tokio::task::spawn_blocking(move || ms21xx::inspect(&path))
        .await
        .map_err(failure)?
        .map(Json)
        .map_err(failure)
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Request {
    device: String,
    key: String,
    profile: CaptureProfile,
}

pub(crate) async fn save(
    State(state): State<Arc<AppState>>,
    Json(req): Json<Request>,
) -> Result<Json<bool>> {
    let device = path(&req.device)?;
    ms21xx::validate(&req.profile).map_err(|e| AppError::BadRequest(e.to_string()))?;
    let guard = crate::runtime::try_apply_lock(&state.config_apply_locks.video, "video")?;
    // Finish persistence or rollback even if the browser disconnects during a mode change.
    tokio::spawn(async move {
        let _guard = guard;
        let Request {
            key, mut profile, ..
        } = req;
        let old = state
            .config
            .get()
            .capture_profiles
            .get(&key)
            .cloned()
            .unwrap_or_default();
        // An older browser tab changing only performance must not overwrite EDID.
        let imported = profile.edid.clone();
        if imported.is_none() {
            profile.edid = old.edid.clone();
        }
        let apply_path = device.clone();
        let id = key.clone();
        let next = profile.clone();
        let previous = tokio::task::spawn_blocking(move || {
            ms21xx::configure(&apply_path, &id, &next, imported.as_deref())
        })
        .await
        .map_err(failure)?
        .map_err(failure)?;
        if let Err(e) = state
            .config
            .update(|config| {
                if profile == CaptureProfile::default() {
                    config.capture_profiles.remove(&key);
                } else {
                    config.capture_profiles.insert(key.clone(), profile);
                }
            })
            .await
        {
            tokio::task::spawn_blocking(move || {
                ms21xx::configure(&device, &key, &old, previous.as_deref())
            })
            .await
            .map_err(failure)?
            .map_err(failure)?;
            return Err(e);
        }
        Ok(Json(true))
    })
    .await
    .map_err(failure)?
}
