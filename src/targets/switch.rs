//! Applying a target activation to the running services, with rollback.

use async_trait::async_trait;
use std::time::Duration;
use tracing::{info, warn};

use crate::config::{AppConfig, AtxConfig, AudioConfig, VideoConfig};
use crate::error::{AppError, Result};

/// The services a target switch reconfigures. Implemented by `AppState`;
/// abstracted so ordering and rollback can be tested without hardware.
#[async_trait]
pub trait TargetRuntime: Send + Sync {
    /// Release held keys and mouse buttons on the outgoing target.
    async fn release_input(&self);
    async fn apply_hid(&self, old: &AppConfig, new: &AppConfig) -> Result<()>;
    async fn apply_video(&self, video: &VideoConfig) -> Result<()>;
    async fn apply_audio(&self, audio: &AudioConfig) -> Result<()>;
    async fn apply_atx(&self, atx: &AtxConfig) -> Result<()>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Hid,
    Video,
    Audio,
    Atx,
}

/// Reconfigure HID, then video, audio and power control from `old` to `new`.
///
/// HID goes first so input is usable as soon as possible. If a step fails,
/// the steps already applied are reverted in reverse order (best effort) and
/// the original error is returned, annotated with any rollback failures.
pub async fn apply_activation<R: TargetRuntime + ?Sized>(
    runtime: &R,
    old: &AppConfig,
    new: &AppConfig,
) -> Result<()> {
    runtime.release_input().await;

    let mut applied = Vec::new();
    for step in [Step::Hid, Step::Video, Step::Audio, Step::Atx] {
        let result = match step {
            Step::Hid => runtime.apply_hid(old, new).await,
            Step::Video => runtime.apply_video(&new.video).await,
            Step::Audio => runtime.apply_audio(&new.audio).await,
            Step::Atx => runtime.apply_atx(&new.atx).await,
        };
        match result {
            Ok(()) => applied.push(step),
            Err(error) => {
                warn!("Target switch failed at {:?}: {}", step, error);
                // The failed step may have partially applied; revert it too.
                applied.push(step);
                let rollback_errors = rollback(runtime, old, new, &applied).await;
                if rollback_errors.is_empty() {
                    return Err(error);
                }
                return Err(AppError::ServiceUnavailable(format!(
                    "{error}; rollback failed: {}",
                    rollback_errors.join("; ")
                )));
            }
        }
    }
    info!("Target activation applied");
    Ok(())
}

async fn rollback<R: TargetRuntime + ?Sized>(
    runtime: &R,
    old: &AppConfig,
    new: &AppConfig,
    applied: &[Step],
) -> Vec<String> {
    let mut errors = Vec::new();
    for step in applied.iter().rev() {
        let result = match step {
            Step::Hid => runtime.apply_hid(new, old).await,
            Step::Video => runtime.apply_video(&old.video).await,
            Step::Audio => runtime.apply_audio(&old.audio).await,
            Step::Atx => runtime.apply_atx(&old.atx).await,
        };
        if let Err(error) = result {
            errors.push(format!("{step:?}: {error}"));
        }
    }
    errors
}

#[async_trait]
impl TargetRuntime for crate::state::AppState {
    async fn release_input(&self) {
        match tokio::time::timeout(Duration::from_secs(1), self.hid.reset_confirmed()).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => warn!("Failed to release input before target switch: {}", error),
            Err(_) => warn!("Timed out releasing input before target switch"),
        }
    }

    async fn apply_hid(&self, old: &AppConfig, new: &AppConfig) -> Result<()> {
        self.usb.apply_config(old, new).await
    }

    async fn apply_video(&self, video: &VideoConfig) -> Result<()> {
        crate::runtime::apply_video_config(self, video).await
    }

    async fn apply_audio(&self, audio: &AudioConfig) -> Result<()> {
        crate::runtime::apply_audio_config(self, audio).await
    }

    async fn apply_atx(&self, atx: &AtxConfig) -> Result<()> {
        crate::runtime::apply_atx_config(self, atx).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct FakeRuntime {
        calls: Mutex<Vec<String>>,
        fail_video_device: Option<String>,
        fail_rollback: bool,
    }

    impl FakeRuntime {
        fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }
        fn record(&self, call: String) {
            self.calls.lock().unwrap().push(call);
        }
    }

    #[async_trait]
    impl TargetRuntime for FakeRuntime {
        async fn release_input(&self) {
            self.record("release".into());
        }
        async fn apply_hid(&self, _old: &AppConfig, new: &AppConfig) -> Result<()> {
            self.record(format!("hid {}", new.hid.ch9329_port));
            Ok(())
        }
        async fn apply_video(&self, video: &VideoConfig) -> Result<()> {
            let device = video.device.clone().unwrap_or_default();
            self.record(format!("video {device}"));
            if self.fail_video_device.as_deref() == Some(device.as_str()) {
                return Err(AppError::VideoError("device busy".into()));
            }
            if self.fail_rollback && device == "/dev/video0" {
                return Err(AppError::VideoError("gone".into()));
            }
            Ok(())
        }
        async fn apply_audio(&self, audio: &AudioConfig) -> Result<()> {
            self.record(format!("audio {}", audio.device));
            Ok(())
        }
        async fn apply_atx(&self, atx: &AtxConfig) -> Result<()> {
            self.record(format!("atx {}", atx.device));
            Ok(())
        }
    }

    fn configs() -> (AppConfig, AppConfig) {
        let mut old = AppConfig::default();
        old.video.device = Some("/dev/video0".into());
        old.hid.ch9329_port = "/dev/ttyUSB0".into();
        old.audio.device = "hw:1,0".into();
        let mut new = old.clone();
        new.video.device = Some("/dev/video2".into());
        new.hid.ch9329_port = "/dev/ttyUSB1".into();
        new.audio.device = "hw:2,0".into();
        new.atx.device = "/dev/ttyUSB3".into();
        (old, new)
    }

    #[tokio::test]
    async fn applies_in_order() {
        let (old, new) = configs();
        let runtime = FakeRuntime::default();
        apply_activation(&runtime, &old, &new).await.unwrap();
        assert_eq!(
            runtime.calls(),
            vec![
                "release",
                "hid /dev/ttyUSB1",
                "video /dev/video2",
                "audio hw:2,0",
                "atx /dev/ttyUSB3"
            ]
        );
    }

    #[tokio::test]
    async fn failure_rolls_back_applied_steps_in_reverse() {
        let (old, new) = configs();
        let runtime = FakeRuntime {
            fail_video_device: Some("/dev/video2".into()),
            ..Default::default()
        };
        let err = apply_activation(&runtime, &old, &new).await.unwrap_err();
        assert!(matches!(err, AppError::VideoError(_)), "{err:?}");
        assert_eq!(
            runtime.calls(),
            vec![
                "release",
                "hid /dev/ttyUSB1",
                "video /dev/video2",
                "video /dev/video0",
                "hid /dev/ttyUSB0",
            ]
        );
    }

    #[tokio::test]
    async fn rollback_failures_are_reported() {
        let (old, new) = configs();
        let runtime = FakeRuntime {
            fail_video_device: Some("/dev/video2".into()),
            fail_rollback: true,
            ..Default::default()
        };
        let err = apply_activation(&runtime, &old, &new).await.unwrap_err();
        let message = err.to_string();
        assert!(message.contains("rollback failed"), "{message}");
    }
}
