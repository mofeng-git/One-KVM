use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use std::sync::Arc;
use tracing::info;

use super::super::schema::*;
use super::{
    empty_collection, get_power_state, resource_not_found, service_unavailable, validate_id,
    RESOURCE_ID,
};
use crate::atx::{AtxAction, PowerStatus};
use crate::config::{AppConfig, TargetConfig};
use crate::error::AppError;
use crate::state::AppState;

/// System ids: `1` for a single-target controller, otherwise one per target.
pub(crate) fn system_ids(config: &AppConfig) -> Vec<String> {
    match config.targets.as_ref() {
        Some(targets) => targets.items.iter().map(|target| target.id.clone()).collect(),
        None => vec![RESOURCE_ID.to_string()],
    }
}

/// The target behind a system id in multi-target mode. `1` keeps meaning the
/// active target for clients written for a single system.
fn resolve_target(state: &AppState, system_id: &str) -> Result<Option<TargetConfig>, Response> {
    let config = state.config.get();
    let Some(targets) = config.targets.as_ref() else {
        return validate_id(system_id).map_or(Ok(None), Err);
    };
    let target = if system_id == RESOURCE_ID {
        targets.active()
    } else {
        targets.get(system_id)
    };
    target.cloned().map(Some).ok_or_else(resource_not_found)
}

fn power_state_name(status: PowerStatus) -> &'static str {
    match status {
        PowerStatus::On => "On",
        PowerStatus::Off => "Off",
        PowerStatus::Unknown => "Unknown",
    }
}

async fn system_power_state(state: &Arc<AppState>, target: Option<&TargetConfig>) -> &'static str {
    match target {
        Some(target) => power_state_name(crate::targets::power::power_status(state, &target.id).await),
        None => get_power_state(state).await,
    }
}

fn error_response(error: AppError) -> Response {
    let status = match &error {
        AppError::BadRequest(_) => StatusCode::BAD_REQUEST,
        AppError::NotFound(_) => StatusCode::NOT_FOUND,
        AppError::ServiceUnavailable(_) => StatusCode::SERVICE_UNAVAILABLE,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    (status, Json(RedfishError::general_error(&error.to_string()))).into_response()
}

pub(crate) fn router(state: Arc<AppState>) -> Router<Arc<AppState>> {
    Router::new()
        .route("/v1/Systems", get(systems_collection))
        .route(
            "/v1/Systems/{system_id}",
            get(system_detail).patch(system_patch),
        )
        .route(
            "/v1/Systems/{system_id}/Actions/ComputerSystem.Reset",
            post(system_reset),
        )
        .route(
            "/v1/Systems/{system_id}/Actions/ComputerSystem.SetDefaultBootOrder",
            post(system_set_default_boot_order),
        )
        .with_state(state)
}

fn build_computer_system(
    system_id: &str,
    target: Option<&TargetConfig>,
    power_state: &str,
    boot: Boot,
) -> ComputerSystem {
    ComputerSystem {
        odata_type: "#ComputerSystem.v1_20_0.ComputerSystem".to_string(),
        odata_id: format!("/redfish/v1/Systems/{}", system_id),
        odata_context: "/redfish/v1/$metadata#ComputerSystem.ComputerSystem".to_string(),
        odata_etag: "W/\"168\"".to_string(),
        id: system_id.to_string(),
        name: target.map_or_else(|| "Managed System".to_string(), |target| target.name.clone()),
        description: "The managed computer system connected via One-KVM".to_string(),
        system_type: "Physical".to_string(),
        asset_tag: String::new(),
        manufacturer: "Unknown".to_string(),
        model: "Unknown".to_string(),
        serial_number: String::new(),
        part_number: String::new(),
        power_state: power_state.to_string(),
        bios_version: "Unknown".to_string(),
        status: Status::enabled_ok(),
        boot,
        processor_summary: ProcessorSummary {
            count: None,
            logical_processor_count: None,
            model: "Unknown".to_string(),
            status: Status::enabled_ok(),
        },
        memory_summary: MemorySummary {
            total_system_memory_gi_b: None,
            status: Status::enabled_ok(),
        },
        trusted_modules: vec![],
        actions: ComputerSystemActions {
            reset: ActionTarget {
                target: format!(
                    "/redfish/v1/Systems/{}/Actions/ComputerSystem.Reset",
                    system_id
                ),
            },
            set_default_boot_order: ActionTarget {
                target: format!(
                    "/redfish/v1/Systems/{}/Actions/ComputerSystem.SetDefaultBootOrder",
                    system_id
                ),
            },
        },
        links: ComputerSystemLinks {
            chassis: vec![odata_ref(&format!("/redfish/v1/Chassis/{}", RESOURCE_ID))],
            managed_by: vec![odata_ref(&format!("/redfish/v1/Managers/{}", RESOURCE_ID))],
        },
    }
}

async fn systems_collection(State(state): State<Arc<AppState>>) -> Json<Collection<ODataLink>> {
    let members = system_ids(&state.config.get())
        .iter()
        .map(|id| odata_ref(&format!("/redfish/v1/Systems/{}", id)))
        .collect();
    Json(empty_collection(
        "#ComputerSystemCollection.ComputerSystemCollection",
        "/redfish/v1/Systems",
        "/redfish/v1/$metadata#ComputerSystemCollection.ComputerSystemCollection",
        "Computer System Collection",
        "Collection of Computer Systems",
        members,
    ))
}

async fn system_detail(
    State(state): State<Arc<AppState>>,
    Path(system_id): Path<String>,
) -> Response {
    let target = match resolve_target(&state, &system_id) {
        Ok(target) => target,
        Err(resp) => return resp,
    };

    let power_state = system_power_state(&state, target.as_ref()).await;
    let system = build_computer_system(
        &system_id,
        target.as_ref(),
        power_state,
        Boot {
            boot_source_override_enabled: "Disabled".to_string(),
            boot_source_override_mode: None,
            boot_source_override_target: None,
            uefi_target_boot_source_override: None,
        },
    );

    Json(system).into_response()
}

async fn system_patch(
    State(state): State<Arc<AppState>>,
    Path(system_id): Path<String>,
    Json(req): Json<ComputerSystemPatchRequest>,
) -> Response {
    let target = match resolve_target(&state, &system_id) {
        Ok(target) => target,
        Err(resp) => return resp,
    };

    if let Some(boot) = &req.boot {
        if let Some(target) = &boot.boot_source_override_target {
            info!(
                "Redfish: PATCH Systems/{} BootSourceOverrideTarget='{}' (accepted, no-op)",
                system_id, target
            );
        }
    }

    let power_state = system_power_state(&state, target.as_ref()).await;
    let boot = match req.boot {
        Some(b) => Boot {
            boot_source_override_enabled: b
                .boot_source_override_enabled
                .unwrap_or_else(|| "Disabled".to_string()),
            boot_source_override_mode: b.boot_source_override_mode,
            boot_source_override_target: b.boot_source_override_target,
            uefi_target_boot_source_override: b.uefi_target_boot_source_override,
        },
        None => Boot {
            boot_source_override_enabled: "Disabled".to_string(),
            boot_source_override_mode: None,
            boot_source_override_target: None,
            uefi_target_boot_source_override: None,
        },
    };

    let system = build_computer_system(&system_id, target.as_ref(), power_state, boot);
    Json(system).into_response()
}

async fn system_reset(
    State(state): State<Arc<AppState>>,
    Path(system_id): Path<String>,
    Json(req): Json<ResetRequest>,
) -> Response {
    let target = match resolve_target(&state, &system_id) {
        Ok(target) => target,
        Err(resp) => return resp,
    };
    if let Some(target) = target {
        return target_reset(&state, &target, &req.reset_type).await;
    }

    let result = {
        let guard = state.atx.read().await;
        let atx = match guard.as_ref() {
            Some(atx) => atx,
            None => return service_unavailable("ATX power control not available"),
        };

        match req.reset_type.as_str() {
            "On" | "ForceOn" | "PushPowerButton" => atx.power_short().await,
            "ForceOff" | "GracefulShutdown" => atx.power_long().await,
            "ForceRestart" | "GracefulRestart" | "PowerCycle" => atx.reset().await,
            "Nmi" => {
                return (
                    StatusCode::NOT_ACCEPTABLE,
                    Json(RedfishError::action_not_supported("Nmi")),
                )
                    .into_response()
            }
            _ => {
                return (
                    StatusCode::NOT_ACCEPTABLE,
                    Json(RedfishError::action_not_supported(&req.reset_type)),
                )
                    .into_response()
            }
        }
    };

    match result {
        Ok(()) => {
            info!("Redfish: System reset '{}' executed", req.reset_type);
            StatusCode::NO_CONTENT.into_response()
        }
        Err(e) => {
            tracing::warn!("Redfish: System reset failed: {}", e);
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(RedfishError::general_error(&e.to_string())),
            )
                .into_response()
        }
    }
}

/// Reset action for a target in multi-target mode, without switching to it.
async fn target_reset(state: &AppState, target: &TargetConfig, reset_type: &str) -> Response {
    use crate::targets::power;
    let result = match reset_type {
        // Power on through ATX when wired, otherwise Wake-on-LAN.
        "On" | "ForceOn" => power::power_on(state, &target.id).await,
        "PushPowerButton" => power::press(state, &target.id, AtxAction::Short).await,
        "ForceOff" | "GracefulShutdown" => power::press(state, &target.id, AtxAction::Long).await,
        "ForceRestart" | "GracefulRestart" | "PowerCycle" => {
            power::press(state, &target.id, AtxAction::Reset).await
        }
        other => {
            return (
                StatusCode::NOT_ACCEPTABLE,
                Json(RedfishError::action_not_supported(other)),
            )
                .into_response()
        }
    };
    match result {
        Ok(()) => {
            info!(
                "Redfish: System reset '{}' executed for target {} ({})",
                reset_type, target.id, target.name
            );
            StatusCode::NO_CONTENT.into_response()
        }
        Err(error) => {
            tracing::warn!("Redfish: System reset for target {} failed: {}", target.id, error);
            error_response(error)
        }
    }
}

async fn system_set_default_boot_order(
    State(state): State<Arc<AppState>>,
    Path(system_id): Path<String>,
) -> Response {
    if let Err(resp) = resolve_target(&state, &system_id) {
        return resp;
    }

    info!(
        "Redfish: SetDefaultBootOrder for system {} (accepted, no-op)",
        system_id
    );
    StatusCode::NO_CONTENT.into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::TargetsConfig;

    #[test]
    fn system_ids_follow_targets() {
        assert_eq!(system_ids(&AppConfig::default()), vec!["1"]);
        let target = |id: &str| TargetConfig {
            id: id.into(),
            name: id.into(),
            ..Default::default()
        };
        let config = AppConfig {
            targets: Some(TargetsConfig {
                items: vec![target("a1"), target("b2")],
                active_id: Some("b2".into()),
            }),
            ..Default::default()
        };
        assert_eq!(system_ids(&config), vec!["a1", "b2"]);
    }

    #[test]
    fn system_name_is_the_target_name() {
        let target = TargetConfig {
            id: "a1".into(),
            name: "NUC 1".into(),
            ..Default::default()
        };
        let boot = || Boot {
            boot_source_override_enabled: "Disabled".to_string(),
            boot_source_override_mode: None,
            boot_source_override_target: None,
            uefi_target_boot_source_override: None,
        };
        assert_eq!(build_computer_system("a1", Some(&target), "On", boot()).name, "NUC 1");
        assert_eq!(build_computer_system("1", None, "On", boot()).name, "Managed System");
    }
}
