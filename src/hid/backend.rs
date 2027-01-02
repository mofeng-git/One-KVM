//! `HidBackend` trait plus serde `HidBackendType` (OTG | CH9329 | disabled).

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use super::types::{ConsumerEvent, KeyboardEvent, MouseEvent};
use crate::config::{Ch9329DescriptorConfig, Ch9329DescriptorState};
use crate::error::Result;
use crate::events::LedState;

fn default_ch9329_baud_rate() -> u32 {
    9600
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
#[derive(Default)]
pub enum HidBackendType {
    Otg {
        #[serde(default)]
        macos_drag: bool,
    },
    Bluetooth {
        config: crate::config::BluetoothHidConfig,
    },
    Ch9329 {
        port: String,
        #[serde(default = "default_ch9329_baud_rate")]
        baud_rate: u32,
        #[serde(default)]
        hybrid_mouse: bool,
        #[serde(default)]
        macos_drag: bool,
    },
    #[default]
    None,
}

impl From<&crate::config::HidConfig> for HidBackendType {
    fn from(config: &crate::config::HidConfig) -> Self {
        use crate::config::HidBackend;
        match config.backend {
            HidBackend::Otg => Self::Otg {
                macos_drag: config.mouse_macos_drag,
            },
            HidBackend::Ch9329 | HidBackend::Ch9329Otg => Self::Ch9329 {
                port: config.ch9329_port.clone(),
                baud_rate: config.ch9329_baudrate,
                hybrid_mouse: config.ch9329_hybrid_mouse,
                macos_drag: config.mouse_macos_drag,
            },
            HidBackend::Bluetooth => Self::Bluetooth {
                config: config.bluetooth.clone(),
            },
            HidBackend::None => Self::None,
        }
    }
}

impl HidBackendType {
    pub fn name_str(&self) -> &str {
        match self {
            Self::Otg { .. } => "otg",
            Self::Bluetooth { .. } => "bluetooth",
            Self::Ch9329 { .. } => "ch9329",
            Self::None => "none",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HidBackendRuntimeSnapshot {
    pub initialized: bool,
    pub online: bool,
    pub supports_absolute_mouse: bool,
    pub keyboard_leds_enabled: bool,
    pub led_state: LedState,
    pub screen_resolution: Option<(u32, u32)>,
    pub device: Option<String>,
    pub error: Option<String>,
    pub error_code: Option<String>,
}

#[async_trait]
pub trait HidBackend: Send + Sync {
    async fn init(&self) -> Result<()>;

    async fn send_keyboard(&self, event: KeyboardEvent) -> Result<()>;

    async fn send_keyboard_batch(&self, events: &[KeyboardEvent]) -> Result<()> {
        for event in events {
            self.send_keyboard(event.clone()).await?;
        }
        Ok(())
    }

    async fn send_mouse(&self, event: MouseEvent) -> Result<()>;

    async fn send_consumer(&self, _event: ConsumerEvent) -> Result<()> {
        Err(crate::error::AppError::BadRequest(
            "Consumer control not supported by this backend".to_string(),
        ))
    }

    async fn send_gamepad(&self, _report: super::types::GamepadReport) -> Result<()> {
        Err(crate::error::AppError::BadRequest(
            "Gamepad is only supported by the OTG HID backend".to_string(),
        ))
    }

    async fn apply_ch9329_descriptor(
        &self,
        _descriptor: &Ch9329DescriptorConfig,
    ) -> Result<Ch9329DescriptorState> {
        Err(crate::error::AppError::BadRequest(
            "CH9329 descriptor configuration is not supported by this backend".to_string(),
        ))
    }

    async fn read_ch9329_descriptor(&self) -> Result<Ch9329DescriptorState> {
        Err(crate::error::AppError::BadRequest(
            "CH9329 descriptor reading is not supported by this backend".to_string(),
        ))
    }

    async fn bluetooth_status(&self) -> Result<serde_json::Value> {
        Err(crate::error::AppError::BadRequest(
            "Bluetooth HID is not active".into(),
        ))
    }
    async fn bluetooth_action(&self, _action: &str, _seconds: u32) -> Result<()> {
        Err(crate::error::AppError::BadRequest(
            "Bluetooth HID is not active".into(),
        ))
    }

    async fn reset(&self) -> Result<()>;

    async fn prepare_rebuild(&self) -> Result<()> {
        self.shutdown().await
    }

    async fn shutdown(&self) -> Result<()>;

    fn runtime_snapshot(&self) -> HidBackendRuntimeSnapshot;

    fn subscribe_runtime(&self) -> watch::Receiver<()>;

    fn set_screen_resolution(&self, _width: u32, _height: u32) {}
}
