//! Multiple target computers behind one controller.
//!
//! See [`crate::config::TargetsConfig`] for the data model. Only one target is
//! live at a time; [`switch_target`] moves the live `video`, `hid` and `audio`
//! settings and the running services over to another target.

pub mod plan;
pub mod power;
pub mod resolve;
pub mod switch;

use tokio::sync::OwnedMutexGuard;
use tracing::{info, warn};

use crate::config::{AppConfig, ConfigStore, TargetConfig};
use crate::error::{AppError, Result};
use crate::events::SystemEvent;
use crate::runtime::try_apply_lock;
use crate::state::AppState;

pub use plan::{ensure_seeded, new_target_id, validate_target, Activation, TargetChanges};
pub use resolve::DeviceRoots;

/// Late-bound reference to the application state, for services created
/// before `AppState` exists (e.g. the MCP worker).
pub type AppHandle = std::sync::Arc<std::sync::OnceLock<std::sync::Weak<AppState>>>;

/// Find a target by id, or by name (case-insensitive) when the name is unique.
pub fn find_by_id_or_name(config: &AppConfig, query: &str) -> Result<TargetConfig> {
    let targets = config
        .targets
        .as_ref()
        .ok_or_else(|| AppError::BadRequest("Multi-target mode is off".into()))?;
    if let Some(target) = targets.get(query) {
        return Ok(target.clone());
    }
    let query = query.trim();
    let mut matches = targets
        .items
        .iter()
        .filter(|target| target.name.eq_ignore_ascii_case(query));
    match (matches.next(), matches.next()) {
        (Some(target), None) => Ok(target.clone()),
        (Some(_), Some(_)) => Err(AppError::BadRequest(format!(
            "Several targets are named '{query}'; use the target id"
        ))),
        _ => Err(AppError::NotFound(format!("Target '{query}' not found"))),
    }
}

/// Result of a successful target switch.
#[derive(Debug, Clone)]
pub struct SwitchOutcome {
    pub active: TargetConfig,
    pub warnings: Vec<String>,
}

/// Use strict device recovery whenever several targets share the controller,
/// so a recovering capture or audio device never attaches to another target's.
pub fn apply_recovery_policy(config: &AppConfig) {
    let strict = config
        .targets
        .as_ref()
        .is_some_and(|targets| targets.is_multi());
    crate::utils::recovery::set_strict_device_recovery(strict);
}

/// Startup hook: re-resolve the active target's devices into the live config
/// before any service opens them. No-op without targets.
pub fn prepare_boot_config(config: &mut AppConfig) {
    apply_recovery_policy(config);
    for warning in plan::reconcile_active(config, &DeviceRoots::default()) {
        warn!("Active target: {}", warning);
    }
}

/// Copy the live settings into the active target record. Call after the
/// live `video`, `hid` or `audio` settings were changed directly.
pub async fn sync_active_target(config: &ConfigStore) {
    if config.get().targets.is_none() {
        return;
    }
    let roots = DeviceRoots::default();
    if let Err(error) = config
        .update(|config| plan::sync_active_from_live(config, &roots))
        .await
    {
        warn!("Failed to store live settings in the active target: {}", error);
    }
}

/// Config-apply locks held while targets or the live devices change.
struct SwitchGuards {
    _target: OwnedMutexGuard<()>,
    _otg: OwnedMutexGuard<()>,
    _video: OwnedMutexGuard<()>,
    _audio: OwnedMutexGuard<()>,
    _atx: OwnedMutexGuard<()>,
}

fn lock_all(state: &AppState) -> Result<SwitchGuards> {
    let locks = &state.config_apply_locks;
    Ok(SwitchGuards {
        _target: try_apply_lock(&locks.target, "target")?,
        _otg: try_apply_lock(&locks.otg, "otg")?,
        _video: try_apply_lock(&locks.video, "video")?,
        _audio: try_apply_lock(&locks.audio, "audio")?,
        _atx: try_apply_lock(&locks.atx, "atx")?,
    })
}

fn find_target(config: &AppConfig, id: &str) -> Result<TargetConfig> {
    config
        .targets
        .as_ref()
        .and_then(|targets| targets.get(id))
        .cloned()
        .ok_or_else(|| AppError::NotFound(format!("Target {id} not found")))
}

/// Make `id` the live target.
pub async fn switch_target(state: &AppState, id: &str, force: bool) -> Result<SwitchOutcome> {
    let _guards = lock_all(state)?;
    let current = state.config.get();
    if current
        .targets
        .as_ref()
        .and_then(|targets| targets.active_id.as_deref())
        == Some(id)
    {
        return Ok(SwitchOutcome {
            active: find_target(&current, id)?,
            warnings: Vec::new(),
        });
    }
    activate_locked(state, &current, &current, id, force).await
}

/// Plan the activation of `id` from `staged` and apply it to the services,
/// which currently run with `current`. Caller holds the switch locks.
async fn activate_locked(
    state: &AppState,
    current: &AppConfig,
    staged: &AppConfig,
    id: &str,
    force: bool,
) -> Result<SwitchOutcome> {
    let activation = plan::plan_activation(staged, id, &DeviceRoots::default(), force)?;
    let new = activation.config;
    let active = find_target(&new, id)?;
    let from_id = current
        .targets
        .as_ref()
        .and_then(|targets| targets.active_id.clone());

    info!("Activating target {} ({}), was {:?}", id, active.name, from_id);
    state.events.publish(SystemEvent::TargetSwitching {
        from_id: from_id.clone(),
        to_id: id.to_string(),
    });

    if let Err(error) = switch::apply_activation(state, current, &new).await {
        let from_name = from_id
            .as_deref()
            .and_then(|from| find_target(current, from).ok())
            .map(|target| target.name);
        state.events.publish(SystemEvent::TargetChanged {
            active_id: from_id,
            name: from_name,
            error: Some(error.to_string()),
        });
        state.events.mark_device_info_dirty();
        return Err(error);
    }

    state
        .config
        .update(|config| {
            config.video = new.video.clone();
            config.hid = new.hid.clone();
            config.audio = new.audio.clone();
            config.atx = new.atx.clone();
            config.targets = new.targets.clone();
        })
        .await?;
    apply_recovery_policy(&state.config.get());

    state.events.publish(SystemEvent::TargetChanged {
        active_id: Some(id.to_string()),
        name: Some(active.name.clone()),
        error: None,
    });
    state.events.mark_device_info_dirty();
    for warning in &activation.warnings {
        warn!("Target {}: {}", active.name, warning);
    }
    Ok(SwitchOutcome {
        active,
        warnings: activation.warnings,
    })
}

/// Add a target. The first call turns the existing live settings into a
/// target named [`plan::DEFAULT_TARGET_NAME`], which stays active.
pub async fn create_target(state: &AppState, changes: TargetChanges) -> Result<TargetConfig> {
    let _guards = lock_all(state)?;
    let mut config = (*state.config.get()).clone();
    let target = plan::add_target(&mut config, &DeviceRoots::default(), changes)?;
    store_targets(state, &config).await?;
    info!("Created target {} ({})", target.id, target.name);
    Ok(target)
}

async fn store_targets(state: &AppState, config: &AppConfig) -> Result<()> {
    let targets = config.targets.clone();
    state
        .config
        .update(|stored| stored.targets = targets.clone())
        .await?;
    apply_recovery_policy(&state.config.get());
    Ok(())
}

/// Update a target. Changes to the active target are applied immediately.
pub async fn update_target(
    state: &AppState,
    id: &str,
    changes: TargetChanges,
) -> Result<SwitchOutcome> {
    let _guards = lock_all(state)?;
    let current = state.config.get();
    let mut staged = (*current).clone();
    let update = plan::update_target(&mut staged, &DeviceRoots::default(), id, changes)?;

    if update.is_active && update.devices_changed {
        return activate_locked(state, &current, &staged, id, false).await;
    }

    store_targets(state, &staged).await?;
    if update.is_active {
        // Name or Wake-on-LAN changed; let clients refresh the label.
        state.events.publish(SystemEvent::TargetChanged {
            active_id: Some(id.to_string()),
            name: Some(update.target.name.clone()),
            error: None,
        });
    }
    Ok(SwitchOutcome {
        active: update.target,
        warnings: Vec::new(),
    })
}

/// Remove a target. The active target can only be removed when it is the
/// last one; removing the last target returns to single-target mode and keeps
/// the live settings.
pub async fn delete_target(state: &AppState, id: &str) -> Result<()> {
    let _guards = lock_all(state)?;
    let mut config = (*state.config.get()).clone();
    plan::remove_target(&mut config, id)?;
    store_targets(state, &config).await?;
    info!("Deleted target {}", id);
    Ok(())
}

/// Turn multi-target mode on or off.
///
/// Enabling turns the live settings into the first target. Disabling drops
/// the target list and keeps the active target's settings live, which is
/// exactly the single-target configuration.
pub async fn set_enabled(state: &AppState, enabled: bool) -> Result<()> {
    let _guards = lock_all(state)?;
    let mut config = (*state.config.get()).clone();
    if enabled {
        plan::ensure_seeded(&mut config, &DeviceRoots::default(), plan::DEFAULT_TARGET_NAME);
    } else {
        config.targets = None;
    }
    store_targets(state, &config).await?;
    info!(
        "Multi-target mode {}",
        if enabled { "enabled" } else { "disabled" }
    );
    Ok(())
}

/// Send a Wake-on-LAN packet to a target. Returns the normalized MAC address.
pub async fn wake_target(state: &AppState, id: &str) -> Result<String> {
    let config = state.config.get();
    let target = find_target(&config, id)?;
    let mac = target
        .wol
        .mac
        .as_deref()
        .ok_or_else(|| AppError::BadRequest(format!("Target '{}' has no MAC address", target.name)))?;
    let mac = crate::atx::normalize_wol_mac_address(mac)?;
    let interface = target
        .wol
        .interface
        .as_deref()
        .or(Some(config.atx.wol_interface.as_str()))
        .filter(|iface| !iface.is_empty());
    crate::atx::send_wol(&mac, interface)?;
    if let Err(error) = state.db.wol_history().record(&mac).await {
        warn!("Failed to persist WOL history: {}", error);
    }
    Ok(mac)
}

/// Targets as shown to API clients: the active target reflects the live
/// settings, including changes made on the regular settings pages.
pub fn targets_view(config: &AppConfig) -> Vec<TargetConfig> {
    let mut config = config.clone();
    plan::sync_active_from_live(&mut config, &DeviceRoots::default());
    config
        .targets
        .map(|targets| targets.items)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::TargetsConfig;

    fn config() -> AppConfig {
        let target = |id: &str, name: &str| TargetConfig {
            id: id.into(),
            name: name.into(),
            ..Default::default()
        };
        AppConfig {
            targets: Some(TargetsConfig {
                items: vec![target("a1", "NUC 1"), target("b2", "Mac"), target("c3", "mac")],
                active_id: Some("a1".into()),
            }),
            ..Default::default()
        }
    }

    #[test]
    fn finds_targets_by_id_or_unique_name() {
        let config = config();
        assert_eq!(find_by_id_or_name(&config, "b2").unwrap().name, "Mac");
        assert_eq!(find_by_id_or_name(&config, "nuc 1").unwrap().id, "a1");
        assert!(matches!(
            find_by_id_or_name(&config, "MAC"),
            Err(AppError::BadRequest(_))
        ));
        assert!(matches!(
            find_by_id_or_name(&config, "nope"),
            Err(AppError::NotFound(_))
        ));
        assert!(matches!(
            find_by_id_or_name(&AppConfig::default(), "a1"),
            Err(AppError::BadRequest(_))
        ));
    }
}
