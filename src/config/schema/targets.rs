//! Multiple target computers behind one controller.
//!
//! A *target* is one controlled computer with its own capture device, CH9329
//! serial HID cable, optional audio device and Wake-on-LAN address. Only one
//! target is live at a time: the top-level `video`, `hid` and `audio` sections
//! of [`super::AppConfig`] always hold the live settings of the active target,
//! and the stored copy of the active target is refreshed from them whenever
//! another target is activated.
//!
//! With no targets configured (`AppConfig::targets == None`) One-KVM behaves
//! exactly as a single-target controller.

use serde::{Deserialize, Serialize};
use typeshare::typeshare;

use super::{
    AtxConfig, AudioConfig, BluetoothHidConfig, HidBackend, HidConfig, MouseJigglerConfig,
    VideoConfig,
};
use crate::atx::{AtxDriverType, AtxInputBinding, AtxOutputBinding};

#[typeshare]
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TargetsConfig {
    /// Targets in display order.
    pub items: Vec<TargetConfig>,
    /// Id of the target whose settings are live in `video`, `hid` and `audio`.
    pub active_id: Option<String>,
}

#[typeshare]
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TargetConfig {
    pub id: String,
    pub name: String,
    /// Video settings. `device` should be a stable path such as
    /// `/dev/v4l/by-path/...` so it survives device renumbering.
    pub video: VideoConfig,
    pub hid: TargetHidConfig,
    /// Audio settings. An empty `device` selects the sound card that belongs
    /// to the same USB device as the video capture card.
    pub audio: TargetAudioConfig,
    pub wol: TargetWolConfig,
    /// Power control (ATX relays or GPIO) wired to this target.
    pub atx: TargetAtxConfig,
}

/// Per-target HID settings: the driver and device chosen for this target plus
/// the input options set from the console while it is active. The USB OTG
/// gadget descriptor/functions and CH9329 chip identity stay controller-wide.
#[typeshare]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TargetHidConfig {
    /// How keyboard and mouse reach this target.
    pub backend: HidBackend,
    /// CH9329 serial port. Should be a stable path such as
    /// `/dev/serial/by-path/...`.
    pub ch9329_port: String,
    pub ch9329_baudrate: u32,
    pub ch9329_hybrid_mouse: bool,
    pub mouse_absolute: bool,
    pub mouse_macos_drag: bool,
    pub jiggler: MouseJigglerConfig,
    /// USB device controller for OTG-based backends.
    pub otg_udc: Option<String>,
    /// Bluetooth adapter, advertised name and paired host.
    pub bluetooth: BluetoothHidConfig,
    /// USB OTG functions used with an OTG-based backend.
    pub usb_functions: TargetUsbFunctions,
}

impl Default for TargetHidConfig {
    fn default() -> Self {
        let hid = HidConfig::default();
        Self {
            backend: HidBackend::None,
            ch9329_port: String::new(),
            ch9329_baudrate: hid.ch9329_baudrate,
            ch9329_hybrid_mouse: hid.ch9329_hybrid_mouse,
            mouse_absolute: hid.mouse_absolute,
            mouse_macos_drag: hid.mouse_macos_drag,
            jiggler: hid.jiggler,
            otg_udc: None,
            bluetooth: hid.bluetooth,
            usb_functions: TargetUsbFunctions::default(),
        }
    }
}

impl TargetHidConfig {
    /// Per-target part of the live HID settings.
    pub fn from_live(hid: &HidConfig, usb_functions: TargetUsbFunctions) -> Self {
        Self {
            backend: hid.backend.clone(),
            ch9329_port: hid.ch9329_port.clone(),
            ch9329_baudrate: hid.ch9329_baudrate,
            ch9329_hybrid_mouse: hid.ch9329_hybrid_mouse,
            mouse_absolute: hid.mouse_absolute,
            mouse_macos_drag: hid.mouse_macos_drag,
            jiggler: hid.jiggler.clone(),
            otg_udc: hid.otg_udc.clone(),
            bluetooth: hid.bluetooth.clone(),
            usb_functions,
        }
    }

    /// Live HID settings for this target, keeping the shared parts of `live`.
    pub fn to_hid_config(&self, live: &HidConfig) -> HidConfig {
        let mut hid = live.clone();
        hid.backend = self.backend.clone();
        hid.ch9329_port = self.ch9329_port.clone();
        hid.ch9329_baudrate = self.ch9329_baudrate;
        hid.ch9329_hybrid_mouse = self.ch9329_hybrid_mouse;
        hid.mouse_absolute = self.mouse_absolute;
        hid.mouse_macos_drag = self.mouse_macos_drag;
        hid.jiggler = self.jiggler.clone();
        if self.otg_udc.is_some() {
            hid.otg_udc = self.otg_udc.clone();
        }
        hid.bluetooth = self.bluetooth.clone();
        hid
    }
}

/// USB gadget functions (virtual media, network, audio) a target uses when
/// its HID backend runs over USB OTG.
#[typeshare]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TargetUsbFunctions {
    pub msd: bool,
    pub network: bool,
    pub audio: bool,
}

#[typeshare]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TargetAudioConfig {
    pub enabled: bool,
    pub device: String,
    pub quality: String,
}

impl Default for TargetAudioConfig {
    fn default() -> Self {
        let audio = AudioConfig::default();
        Self {
            enabled: audio.enabled,
            device: audio.device,
            quality: audio.quality,
        }
    }
}

impl From<&AudioConfig> for TargetAudioConfig {
    fn from(audio: &AudioConfig) -> Self {
        Self {
            enabled: audio.enabled,
            device: audio.device.clone(),
            quality: audio.quality.clone(),
        }
    }
}

impl From<&TargetAudioConfig> for AudioConfig {
    fn from(audio: &TargetAudioConfig) -> Self {
        Self {
            enabled: audio.enabled,
            device: audio.device.clone(),
            quality: audio.quality.clone(),
        }
    }
}

/// Per-target ATX settings: [`AtxConfig`] without the controller-wide
/// Wake-on-LAN interface.
#[typeshare]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TargetAtxConfig {
    pub enabled: bool,
    pub driver: AtxDriverType,
    /// Relay device. Should be a stable path such as `/dev/serial/by-path/...`.
    pub device: String,
    pub baud_rate: u32,
    pub power: AtxOutputBinding,
    pub reset: AtxOutputBinding,
    pub led: AtxInputBinding,
    pub hdd: AtxInputBinding,
}

impl Default for TargetAtxConfig {
    fn default() -> Self {
        Self::from(&AtxConfig::default())
    }
}

impl From<&AtxConfig> for TargetAtxConfig {
    fn from(atx: &AtxConfig) -> Self {
        Self {
            enabled: atx.enabled,
            driver: atx.driver,
            device: atx.device.clone(),
            baud_rate: atx.baud_rate,
            power: atx.power.clone(),
            reset: atx.reset.clone(),
            led: atx.led.clone(),
            hdd: atx.hdd.clone(),
        }
    }
}

impl TargetAtxConfig {
    /// Live ATX config for this target, keeping the controller-wide
    /// Wake-on-LAN interface from `live`.
    pub fn to_atx_config(&self, live: &AtxConfig) -> AtxConfig {
        let mut atx = AtxConfig {
            enabled: self.enabled,
            driver: self.driver,
            device: self.device.clone(),
            baud_rate: self.baud_rate,
            power: self.power.clone(),
            reset: self.reset.clone(),
            led: self.led.clone(),
            hdd: self.hdd.clone(),
            wol_interface: live.wol_interface.clone(),
        };
        atx.normalize();
        atx
    }
}

#[typeshare]
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TargetWolConfig {
    /// MAC address of the target, e.g. `aa:bb:cc:dd:ee:ff`.
    pub mac: Option<String>,
    /// Network interface to send the magic packet from. Falls back to
    /// `atx.wol_interface` when unset.
    pub interface: Option<String>,
}

impl TargetsConfig {
    pub fn get(&self, id: &str) -> Option<&TargetConfig> {
        self.items.iter().find(|target| target.id == id)
    }

    pub fn get_mut(&mut self, id: &str) -> Option<&mut TargetConfig> {
        self.items.iter_mut().find(|target| target.id == id)
    }

    pub fn active(&self) -> Option<&TargetConfig> {
        self.active_id.as_deref().and_then(|id| self.get(id))
    }

    /// Whether more than one target is configured.
    pub fn is_multi(&self) -> bool {
        self.items.len() > 1
    }

    /// Keep `active_id` pointing at an existing target.
    pub fn normalize(&mut self) {
        let active_valid = self
            .active_id
            .as_deref()
            .is_some_and(|id| self.items.iter().any(|target| target.id == id));
        if !active_valid {
            self.active_id = self.items.first().map(|target| target.id.clone());
        }
    }
}

/// Collapse an empty target list to `None` so the persisted configuration of a
/// single-target controller stays unchanged.
pub fn normalize_targets(targets: &mut Option<TargetsConfig>) {
    if let Some(config) = targets {
        config.normalize();
        if config.items.is_empty() {
            *targets = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(id: &str) -> TargetConfig {
        TargetConfig {
            id: id.to_string(),
            name: id.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn empty_target_list_collapses_to_none() {
        let mut targets = Some(TargetsConfig::default());
        normalize_targets(&mut targets);
        assert!(targets.is_none());
    }

    #[test]
    fn active_id_falls_back_to_first_target() {
        let mut targets = Some(TargetsConfig {
            items: vec![target("a"), target("b")],
            active_id: Some("gone".to_string()),
        });
        normalize_targets(&mut targets);
        let targets = targets.unwrap();
        assert_eq!(targets.active_id.as_deref(), Some("a"));
        assert_eq!(targets.active().unwrap().id, "a");
        assert!(targets.is_multi());
    }

    #[test]
    fn valid_active_id_is_kept() {
        let mut config = TargetsConfig {
            items: vec![target("a"), target("b")],
            active_id: Some("b".to_string()),
        };
        config.normalize();
        assert_eq!(config.active_id.as_deref(), Some("b"));
    }

    #[test]
    fn atx_config_round_trips_and_keeps_live_wol_interface() {
        let live = AtxConfig {
            enabled: true,
            driver: AtxDriverType::Serial,
            device: "/dev/ttyUSB3".to_string(),
            wol_interface: "eth0".to_string(),
            ..Default::default()
        };
        let target = TargetAtxConfig::from(&live);
        let mut other_live = AtxConfig::default();
        other_live.wol_interface = "wlan0".to_string();
        let back = target.to_atx_config(&other_live);
        assert_eq!(back.driver, AtxDriverType::Serial);
        assert_eq!(back.device, "/dev/ttyUSB3");
        assert_eq!(back.wol_interface, "wlan0");
        assert!(!TargetAtxConfig::default().enabled);
    }

    #[test]
    fn hid_config_keeps_shared_parts_of_live() {
        let mut live = HidConfig::default();
        live.backend = HidBackend::Otg;
        live.otg_udc = Some("fe980000.usb".to_string());
        live.otg_descriptor.product = "Shared gadget".to_string();
        let mut target = TargetHidConfig {
            backend: HidBackend::Bluetooth,
            mouse_absolute: false,
            ..Default::default()
        };
        target.bluetooth.adapter = "hci1".to_string();
        target.bluetooth.peer = Some("AA:BB:CC:DD:EE:FF".to_string());
        let hid = target.to_hid_config(&live);
        assert_eq!(hid.backend, HidBackend::Bluetooth);
        assert_eq!(hid.bluetooth.peer.as_deref(), Some("AA:BB:CC:DD:EE:FF"));
        assert_eq!(hid.bluetooth.adapter, "hci1");
        // Unset UDC keeps the live one; the gadget descriptor stays shared.
        assert_eq!(hid.otg_udc.as_deref(), Some("fe980000.usb"));
        assert_eq!(hid.otg_descriptor.product, "Shared gadget");
        assert!(!hid.mouse_absolute);
        let back = TargetHidConfig::from_live(&hid, TargetUsbFunctions::default());
        assert_eq!(
            back,
            TargetHidConfig {
                otg_udc: Some("fe980000.usb".to_string()),
                ..target
            }
        );
    }

    #[test]
    fn audio_config_round_trips() {
        let audio = AudioConfig {
            enabled: true,
            device: "hw:2,0".to_string(),
            quality: "high".to_string(),
        };
        let target_audio = TargetAudioConfig::from(&audio);
        let back = AudioConfig::from(&target_audio);
        assert_eq!(back.enabled, audio.enabled);
        assert_eq!(back.device, audio.device);
        assert_eq!(back.quality, audio.quality);
    }
}
