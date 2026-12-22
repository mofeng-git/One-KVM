//! Power control for any target, without switching the live target.
//!
//! The active target's ATX controller stays loaded in `AppState::atx`. For any
//! other target a short-lived controller is built from that target's stored
//! ATX settings, used for one button press or LED read, and released again.
//! A serial relay board can only be opened once, so when another target's
//! relay is on the same serial port as the live controller, the live
//! controller is paused for the duration of the press and restored afterwards.

use tracing::{info, warn};

use crate::atx::{AtxAction, AtxController, AtxDriverType, PowerStatus};
use crate::config::{AppConfig, AtxConfig, TargetConfig};
use crate::error::{AppError, Result};
use crate::runtime::try_apply_lock;
use crate::state::AppState;

use super::{find_target, DeviceRoots};

/// ATX settings of `target` with kernel device names, ready for a controller.
fn resolved_atx(config: &AppConfig, target: &TargetConfig, roots: &DeviceRoots) -> AtxConfig {
    let mut atx = target.atx.to_atx_config(&config.atx);
    if atx.driver == AtxDriverType::Serial {
        if let Some(node) = roots.kernel_path(&atx.device) {
            atx.device = node.to_string_lossy().into_owned();
        }
    }
    atx
}

fn is_active(config: &AppConfig, id: &str) -> bool {
    config
        .targets
        .as_ref()
        .and_then(|targets| targets.active_id.as_deref())
        == Some(id)
}

/// Whether `target` needs the serial port the live ATX controller holds.
fn shares_live_serial(live: &AtxConfig, target: &AtxConfig) -> bool {
    live.enabled
        && target.enabled
        && live.driver == AtxDriverType::Serial
        && target.driver == AtxDriverType::Serial
        && live.device == target.device
}

/// Press an ATX button of target `id`.
pub async fn press(state: &AppState, id: &str, action: AtxAction) -> Result<()> {
    let config = state.config.get();
    let target = find_target(&config, id)?;
    if is_active(&config, id) {
        let guard = state.atx.read().await;
        let atx = guard
            .as_ref()
            .ok_or_else(|| AppError::ServiceUnavailable("ATX power control not available".into()))?;
        return atx.trigger_power_action(action).await;
    }

    let atx = resolved_atx(&config, &target, &DeviceRoots::default());
    if !atx.enabled {
        return Err(AppError::BadRequest(format!(
            "Target '{}' has no ATX power control",
            target.name
        )));
    }
    // Keep config changes and target switches out while devices are borrowed.
    let _guard = try_apply_lock(&state.config_apply_locks.atx, "atx")?;
    let pause_live = shares_live_serial(&config.atx, &atx);
    if pause_live {
        if let Some(live) = state.atx.read().await.as_ref() {
            live.shutdown().await?;
        }
    }

    let controller = AtxController::new(atx.to_controller_config());
    let result = async {
        controller.init().await?;
        controller.trigger_power_action(action).await
    }
    .await;
    if let Err(error) = controller.shutdown().await {
        warn!("Failed to release ATX devices of target {}: {}", target.name, error);
    }

    if pause_live {
        if let Some(live) = state.atx.read().await.as_ref() {
            if let Err(error) = live.reload(config.atx.to_controller_config()).await {
                warn!("Failed to restore the live ATX controller: {}", error);
            }
        }
    }
    if result.is_ok() {
        info!("ATX {:?} sent to target {} ({})", action, target.id, target.name);
    }
    result
}

/// Power LED state of target `id`, `Unknown` when it has no LED input.
pub async fn power_status(state: &AppState, id: &str) -> PowerStatus {
    let config = state.config.get();
    let Ok(target) = find_target(&config, id) else {
        return PowerStatus::Unknown;
    };
    if is_active(&config, id) {
        return match state.atx.read().await.as_ref() {
            Some(atx) => atx.power_status().await,
            None => PowerStatus::Unknown,
        };
    }
    let atx = resolved_atx(&config, &target, &DeviceRoots::default());
    if !atx.enabled || atx.driver != AtxDriverType::Gpio || !atx.led.enabled {
        return PowerStatus::Unknown;
    }
    // Only the LED input is needed; leave the outputs alone.
    let mut sensing = atx.clone();
    sensing.power.enabled = false;
    sensing.reset.enabled = false;
    sensing.hdd.enabled = false;
    let controller = AtxController::new(sensing.to_controller_config());
    let status = match controller.init().await {
        Ok(()) => controller.power_status().await,
        Err(_) => PowerStatus::Unknown,
    };
    let _ = controller.shutdown().await;
    status
}

/// Turn target `id` on: ATX power button when wired, else Wake-on-LAN.
pub async fn power_on(state: &AppState, id: &str) -> Result<()> {
    let config = state.config.get();
    let target = find_target(&config, id)?;
    if target.atx.enabled && target.atx.power.enabled {
        return press(state, id, AtxAction::Short).await;
    }
    if target.wol.mac.is_some() {
        return super::wake_target(state, id).await.map(|_| ());
    }
    Err(AppError::BadRequest(format!(
        "Target '{}' has neither ATX power control nor Wake-on-LAN",
        target.name
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn serial(device: &str) -> AtxConfig {
        AtxConfig {
            enabled: true,
            driver: AtxDriverType::Serial,
            device: device.into(),
            ..Default::default()
        }
    }

    #[test]
    fn live_controller_is_paused_only_for_the_same_serial_board() {
        assert!(shares_live_serial(&serial("/dev/ttyUSB3"), &serial("/dev/ttyUSB3")));
        assert!(!shares_live_serial(&serial("/dev/ttyUSB3"), &serial("/dev/ttyUSB4")));
        let mut gpio = serial("/dev/ttyUSB3");
        gpio.driver = AtxDriverType::Gpio;
        assert!(!shares_live_serial(&gpio, &serial("/dev/ttyUSB3")));
        let mut disabled = serial("/dev/ttyUSB3");
        disabled.enabled = false;
        assert!(!shares_live_serial(&disabled, &serial("/dev/ttyUSB3")));
    }
}
