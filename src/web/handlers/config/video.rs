use axum::{extract::State, Json};
use std::sync::Arc;

use crate::config::VideoConfig;
use crate::error::{AppError, Result};
use crate::runtime::{apply_video_config, try_apply_lock};
use crate::state::AppState;

use super::types::VideoConfigUpdate;

pub async fn get_video_config(State(state): State<Arc<AppState>>) -> Json<VideoConfig> {
    Json(state.config.get().video.clone())
}

pub async fn update_video_config(
    State(state): State<Arc<AppState>>,
    Json(mut req): Json<VideoConfigUpdate>,
) -> Result<Json<VideoConfig>> {
    let selected_path = req
        .device
        .clone()
        .or_else(|| state.config.get().video.device.clone());
    #[cfg(not(target_os = "linux"))]
    if req.edid.as_deref().is_some_and(|value| !value.is_empty()) {
        return Err(AppError::BadRequest("EDID switching requires Linux".into()));
    }
    #[cfg(target_os = "linux")]
    if let Some(edid) = &mut req.edid {
        *edid = crate::video::edid::normalize(edid)
            .map_err(|error| AppError::BadRequest(format!("EDID: {error}")))?;
    }
    if let Some(path) = selected_path {
        let source_following = state
            .stream_manager
            .list_devices()
            .await
            .ok()
            .and_then(|devices| {
                devices
                    .into_iter()
                    .find(|device| crate::video::device::same_device_path(&device.path, &path))
            })
            .is_some_and(|device| {
                device.control_mode == crate::video::device::VideoControlMode::SourceFollowing
            });
        if source_following {
            req.ignore_source_following_parameters();
        }
    }
    req.validate()?;

    let _apply_guard = try_apply_lock(&state.config_apply_locks.video, "video")?;

    let current = state.config.get();
    let mut new_video_config = current.video.clone();
    req.apply_to(&mut new_video_config);
    if current.targets.is_some() && new_video_config.explicit_device().is_none() {
        return Err(AppError::BadRequest(
            "Select a capture device for this computer".into(),
        ));
    }
    // Compatibility for older clients. Never fall back to a different
    // capture device when the requested node is missing.
    #[cfg(target_os = "linux")]
    let legacy_bridge = if req.edid.is_some() && new_video_config.edid != current.video.edid {
        let devices = state.stream_manager.list_devices().await?;
        let device = devices
            .iter()
            .find(|d| {
                new_video_config
                    .device
                    .as_deref()
                    .is_none_or(|path| crate::video::device::same_device_path(&d.path, path))
                    && crate::video::edid::supported_for_device(&d.path, d.bridge_kind.as_deref())
            })
            .ok_or_else(|| AppError::BadRequest("EDID device unavailable".into()))?;
        crate::video::edid::apply_for_device(
            &device.path,
            device.bridge_kind.as_deref(),
            &new_video_config.edid,
        )
        .map_err(AppError::VideoError)?;
        device.bridge_kind.clone()
    } else {
        None
    };
    state
        .config
        .update(|config| {
            #[cfg(target_os = "linux")]
            if let Some(profile) = legacy_bridge.and_then(|key| config.edid_profiles.get_mut(&key))
            {
                profile.selected.clone_from(&new_video_config.edid);
            }
            config.video = new_video_config.clone();
        })
        .await?;

    apply_video_config(&state, &new_video_config).await?;
    crate::targets::sync_active_target(&state.config).await;

    Ok(Json(new_video_config))
}
