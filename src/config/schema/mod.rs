use serde::{Deserialize, Serialize};
use typeshare::typeshare;

mod atx;
mod common;
mod hid;
mod mcp;
mod otg_network;
mod stream;
mod targets;
mod uac;
mod watchdog;
mod web;

pub use atx::*;
pub use common::*;
pub use hid::*;
pub use mcp::*;
pub use otg_network::*;
pub use stream::*;
pub use targets::*;
pub use uac::*;
pub use watchdog::*;
pub use web::*;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EdidProfile {
    pub session: String,
    pub original: String,
    pub selected: String,
}

#[typeshare]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
#[derive(Default)]
pub struct AppConfig {
    pub initialized: bool,
    pub auth: AuthConfig,
    pub video: VideoConfig,
    #[typeshare(skip)]
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub capture_profiles: std::collections::BTreeMap<String, CaptureProfile>,
    #[typeshare(skip)]
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub edid_profiles: std::collections::BTreeMap<String, EdidProfile>,
    #[typeshare(skip)]
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub edid_presets: std::collections::BTreeMap<String, String>,
    pub hid: HidConfig,
    pub otg_network: OtgNetworkConfig,
    pub msd: MsdConfig,
    pub atx: AtxConfig,
    pub audio: AudioConfig,
    pub stream: StreamConfig,
    pub web: WebConfig,
    pub mcp: McpConfig,
    pub redfish: RedfishConfig,
    pub watchdog: WatchdogConfig,
    pub uac: UacConfig,
    /// Additional target computers. `None` for a single-target controller.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub targets: Option<TargetsConfig>,
}

impl AppConfig {
    pub fn enforce_invariants(&mut self) {
        if !self.hid.backend.supports_otg_functions() {
            self.msd.enabled = false;
            self.otg_network.enabled = false;
            self.uac.enabled = false;
        }
        if self.hid.backend == HidBackend::Bluetooth {
            self.hid.mouse_absolute = false;
        }
        self.atx.normalize();
        self.mcp.requests_per_second = self.mcp.requests_per_second.clamp(1, 100);
        normalize_targets(&mut self.targets);
    }

    pub fn apply_platform_defaults(&mut self) {
        crate::platform::defaults::apply(self);
        self.enforce_invariants();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_target_config_does_not_serialize_targets() {
        let value = serde_json::to_value(AppConfig::default()).unwrap();
        assert!(value.get("targets").is_none());

        let legacy = serde_json::to_string(&AppConfig::default()).unwrap();
        let config: AppConfig = serde_json::from_str(&legacy).unwrap();
        assert!(config.targets.is_none());
        assert_eq!(serde_json::to_string(&config).unwrap(), legacy);
    }

    #[test]
    fn enforce_invariants_drops_empty_targets() {
        let mut config = AppConfig {
            targets: Some(TargetsConfig::default()),
            ..Default::default()
        };
        config.enforce_invariants();
        assert!(config.targets.is_none());
    }

    #[test]
    fn missing_watchdog_config_defaults_to_disabled() {
        let value = serde_json::to_value(AppConfig::default()).unwrap();
        let mut object = value.as_object().unwrap().clone();
        object.remove("watchdog");

        let config: AppConfig = serde_json::from_value(object.into()).unwrap();
        assert!(!config.watchdog.enabled);
    }
}
