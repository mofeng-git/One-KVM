//! Pure configuration transforms for target management.
//!
//! These functions only read the filesystem through [`DeviceRoots`] and never
//! touch running services, so they can be unit tested on a fake `/dev` + `/sys`.

use crate::config::{
    AppConfig, AtxDriverType, AudioConfig, HidBackend, TargetAtxConfig, TargetAudioConfig,
    TargetConfig, TargetHidConfig, TargetUsbFunctions, TargetWolConfig, TargetsConfig,
    VideoConfig,
};
use crate::error::{AppError, Result};

use super::resolve::DeviceRoots;

/// Live configuration produced for activating a target.
#[derive(Debug, Clone)]
pub struct Activation {
    /// Full application config with the target's settings made live.
    pub config: AppConfig,
    /// Non-fatal problems, e.g. audio disabled because no sound card was found.
    pub warnings: Vec<String>,
}

/// The per-target parts of the live configuration.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveDevices {
    pub video: VideoConfig,
    pub hid: TargetHidConfig,
    pub audio: TargetAudioConfig,
    pub atx: TargetAtxConfig,
}

impl LiveDevices {
    fn of(target: &TargetConfig) -> Self {
        Self {
            video: target.video.clone(),
            hid: target.hid.clone(),
            audio: target.audio.clone(),
            atx: target.atx.clone(),
        }
    }

    fn store_in(self, target: &mut TargetConfig) {
        target.video = self.video;
        target.hid = self.hid;
        target.audio = self.audio;
        target.atx = self.atx;
    }
}

/// Build the per-target settings from the live `video`/`hid`/`audio`/`atx`
/// sections, translating kernel device names into stable paths where possible.
pub fn capture_live(
    config: &AppConfig,
    roots: &DeviceRoots,
    previous: Option<&TargetConfig>,
) -> LiveDevices {
    let mut video = config.video.clone();
    if let Some(device) = video.device.as_deref() {
        if let Some(stable) = roots.stable_video_path(device) {
            video.device = Some(stable);
        }
    }

    let mut hid = TargetHidConfig::from_live(&config.hid, live_usb_functions(config));
    if let Some(stable) = roots.stable_serial_path(&hid.ch9329_port) {
        hid.ch9329_port = stable;
    }

    let mut audio = TargetAudioConfig::from(&config.audio);
    // Keep "follow the video device" when the live device is what it resolved to.
    if previous.is_some_and(|target| target.audio.device.is_empty()) {
        let auto = config
            .video
            .device
            .as_deref()
            .and_then(|device| roots.kernel_path(device))
            .and_then(|node| roots.audio_for_video(&node));
        if auto.as_deref() == Some(audio.device.as_str()) || audio.device.is_empty() {
            audio.device = String::new();
        }
    }

    let mut atx = TargetAtxConfig::from(&config.atx);
    if matches!(atx.driver, AtxDriverType::Serial | AtxDriverType::UsbRelay) {
        if let Some(stable) = roots.stable_serial_path(&atx.device) {
            atx.device = stable;
        }
    }

    LiveDevices {
        video,
        hid,
        audio,
        atx,
    }
}

fn live_usb_functions(config: &AppConfig) -> TargetUsbFunctions {
    TargetUsbFunctions {
        msd: config.msd.enabled,
        network: config.otg_network.enabled,
        audio: config.uac.enabled,
    }
}

/// Write the live settings back into the active target record.
pub fn sync_active_from_live(config: &mut AppConfig, roots: &DeviceRoots) {
    let Some(active_id) = config
        .targets
        .as_ref()
        .and_then(|targets| targets.active_id.clone())
    else {
        return;
    };
    let previous = config
        .targets
        .as_ref()
        .and_then(|targets| targets.get(&active_id))
        .cloned();
    let live = capture_live(config, roots, previous.as_ref());
    if let Some(target) = config
        .targets
        .as_mut()
        .and_then(|targets| targets.get_mut(&active_id))
    {
        live.store_in(target);
    }
}

/// Start managing targets: turn the current live settings into the first,
/// active target. No-op if targets already exist.
pub fn ensure_seeded(config: &mut AppConfig, roots: &DeviceRoots, name: &str) {
    if config.targets.is_some() {
        return;
    }
    let mut target = TargetConfig {
        id: new_target_id(),
        name: name.to_string(),
        ..Default::default()
    };
    capture_live(config, roots, None).store_in(&mut target);
    config.targets = Some(TargetsConfig {
        active_id: Some(target.id.clone()),
        items: vec![target],
    });
}

pub fn new_target_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..12].to_string()
}

/// Validate a target record before storing it, normalizing the MAC address.
pub fn validate_target(target: &mut TargetConfig) -> Result<()> {
    if target.name.trim().is_empty() {
        return Err(AppError::BadRequest("Target name is required".into()));
    }
    if let Some(mac) = target.wol.mac.as_deref() {
        target.wol.mac = Some(crate::atx::normalize_wol_mac_address(mac)?);
    }
    Ok(())
}

/// Hardware that can only belong to one target.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Claim {
    Video(String),
    Ch9329(String),
    UsbOtg,
    BluetoothPeer(String),
    AtxOutput(String, u32),
    AtxInput(String, u32),
}

impl Claim {
    fn describe(&self) -> String {
        match self {
            Self::Video(device) => format!("capture device {device}"),
            Self::Ch9329(port) => format!("CH9329 port {port}"),
            Self::UsbOtg => "the USB OTG port".to_string(),
            Self::BluetoothPeer(peer) => format!("Bluetooth host {peer}"),
            Self::AtxOutput(device, pin) | Self::AtxInput(device, pin) => {
                format!("ATX {device} channel/pin {pin}")
            }
        }
    }
}

/// Identify a device by its kernel node when present, so a stable path and a
/// kernel name for the same device compare equal.
fn device_key(roots: &DeviceRoots, path: &str) -> String {
    roots
        .kernel_path(path)
        .map(|node| node.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string())
}

fn claims(target: &TargetConfig, roots: &DeviceRoots) -> Vec<Claim> {
    let mut claims = Vec::new();
    if let Some(device) = target.video.explicit_device() {
        claims.push(Claim::Video(device_key(roots, device)));
    }
    let hid = &target.hid;
    if hid.backend.uses_ch9329() && !hid.ch9329_port.trim().is_empty() {
        claims.push(Claim::Ch9329(device_key(roots, &hid.ch9329_port)));
    }
    if hid.backend.supports_otg_functions() {
        claims.push(Claim::UsbOtg);
    }
    if hid.backend == HidBackend::Bluetooth {
        if let Some(peer) = hid.bluetooth.peer.as_deref() {
            claims.push(Claim::BluetoothPeer(peer.to_ascii_uppercase()));
        }
    }
    let atx = &target.atx;
    if atx.enabled {
        match atx.driver {
            AtxDriverType::Serial | AtxDriverType::UsbRelay => {
                let device = device_key(roots, &atx.device);
                for binding in [&atx.power, &atx.reset] {
                    if binding.enabled {
                        claims.push(Claim::AtxOutput(device.clone(), binding.pin));
                    }
                }
            }
            AtxDriverType::Gpio => {
                for binding in [&atx.power, &atx.reset] {
                    if binding.enabled && !binding.device.is_empty() {
                        claims.push(Claim::AtxOutput(binding.device.clone(), binding.pin));
                    }
                }
                for binding in [&atx.led, &atx.hdd] {
                    if binding.enabled && !binding.device.is_empty() {
                        claims.push(Claim::AtxInput(binding.device.clone(), binding.pin));
                    }
                }
            }
            _ => {}
        }
    }
    claims
}

/// Reject a target that uses hardware another target already uses: a capture
/// device, CH9329 cable, the USB OTG port, a Bluetooth host or an ATX channel.
pub fn check_conflicts(
    targets: &TargetsConfig,
    target: &TargetConfig,
    roots: &DeviceRoots,
) -> Result<()> {
    let wanted = claims(target, roots);
    for other in targets.items.iter().filter(|other| other.id != target.id) {
        let taken = claims(other, roots);
        if let Some(claim) = wanted.iter().find(|claim| taken.contains(claim)) {
            return Err(AppError::Conflict(format!(
                "{} is already used by '{}'",
                claim.describe(),
                other.name
            )));
        }
    }
    Ok(())
}

/// Name given to the target created from the existing settings when the
/// first additional target is added.
pub const DEFAULT_TARGET_NAME: &str = "Default";

/// Fields of a target that can be set on create or update. `None` keeps the
/// current value (or the default on create).
#[derive(Debug, Clone, Default)]
pub struct TargetChanges {
    pub name: Option<String>,
    pub video: Option<VideoConfig>,
    pub hid: Option<TargetHidConfig>,
    pub audio: Option<TargetAudioConfig>,
    pub wol: Option<TargetWolConfig>,
    pub atx: Option<TargetAtxConfig>,
}

impl TargetChanges {
    /// Apply to `target`, storing stable device paths where they exist.
    fn apply_to(self, target: &mut TargetConfig, roots: &DeviceRoots) -> Result<()> {
        if let Some(mut video) = self.video {
            let device = video.explicit_device().ok_or_else(|| {
                AppError::BadRequest("Select a capture device for this computer".into())
            })?;
            if let Some(stable) = roots.stable_video_path(device) {
                video.device = Some(stable);
            }
            target.video = video;
        }
        if let Some(name) = self.name {
            target.name = name.trim().to_string();
        }
        if let Some(mut hid) = self.hid {
            if let Some(stable) = roots.stable_serial_path(&hid.ch9329_port) {
                hid.ch9329_port = stable;
            }
            hid.bluetooth.peer = hid.bluetooth.peer.filter(|peer| !peer.trim().is_empty());
            target.hid = hid;
        }
        if let Some(audio) = self.audio {
            target.audio = audio;
        }
        if let Some(mut wol) = self.wol {
            wol.mac = wol.mac.filter(|mac| !mac.trim().is_empty());
            wol.interface = wol.interface.filter(|iface| !iface.trim().is_empty());
            target.wol = wol;
        }
        if let Some(mut atx) = self.atx {
            if atx.driver == AtxDriverType::Serial {
                if let Some(stable) = roots.stable_serial_path(&atx.device) {
                    atx.device = stable;
                }
            }
            target.atx = atx;
        }
        Ok(())
    }
}

/// Add a target to `config`, seeding the first target from the live settings
/// when targets are not managed yet.
pub fn add_target(
    config: &mut AppConfig,
    roots: &DeviceRoots,
    changes: TargetChanges,
) -> Result<TargetConfig> {
    ensure_seeded(config, roots, DEFAULT_TARGET_NAME);
    let mut target = TargetConfig {
        id: new_target_id(),
        // Inherit the live video settings except the device.
        video: VideoConfig {
            device: None,
            ..config.video.clone()
        },
        // Inherit the HID backend, except the USB OTG port, which only one
        // target can use.
        hid: TargetHidConfig {
            backend: match config.hid.backend {
                HidBackend::Otg => HidBackend::None,
                HidBackend::Ch9329Otg => HidBackend::Ch9329,
                ref backend => backend.clone(),
            },
            ch9329_port: String::new(),
            bluetooth: crate::config::BluetoothHidConfig {
                peer: None,
                ..config.hid.bluetooth.clone()
            },
            usb_functions: TargetUsbFunctions::default(),
            ..TargetHidConfig::from_live(&config.hid, TargetUsbFunctions::default())
        },
        ..Default::default()
    };
    let changed_bluetooth = changes.hid.is_some();
    changes.apply_to(&mut target, roots)?;
    if !changed_bluetooth {
        // Each target appears as its own Bluetooth device to its host.
        target.hid.bluetooth.name = bluetooth_name(&target.name);
    }
    validate_target(&mut target)?;
    if let Some(targets) = config.targets.as_ref() {
        check_conflicts(targets, &target, roots)?;
    }
    config
        .targets
        .get_or_insert_with(Default::default)
        .items
        .push(target.clone());
    Ok(target)
}

/// Default advertised Bluetooth name for a target: "One-KVM <name>", cut to
/// the 64-byte limit at a character boundary.
pub fn bluetooth_name(target_name: &str) -> String {
    let mut name = format!("One-KVM {}", target_name.trim());
    while name.len() > 64 {
        name.pop();
    }
    name
}

/// Outcome of [`update_target`].
#[derive(Debug, Clone)]
pub struct TargetUpdate {
    pub target: TargetConfig,
    pub is_active: bool,
    /// Video, HID or audio settings changed and must be applied if active.
    pub devices_changed: bool,
}

/// Update a target record in `config`.
pub fn update_target(
    config: &mut AppConfig,
    roots: &DeviceRoots,
    id: &str,
    changes: TargetChanges,
) -> Result<TargetUpdate> {
    let is_active = config
        .targets
        .as_ref()
        .and_then(|targets| targets.active_id.as_deref())
        == Some(id);
    if is_active {
        // Keep changes made through the live settings pages.
        sync_active_from_live(config, roots);
    }
    let target = config
        .targets
        .as_mut()
        .and_then(|targets| targets.get_mut(id))
        .ok_or_else(|| AppError::NotFound(format!("Target {id} not found")))?;
    let before = LiveDevices::of(target);
    changes.apply_to(target, roots)?;
    validate_target(target)?;
    let updated = target.clone();
    if let Some(targets) = config.targets.as_ref() {
        check_conflicts(targets, &updated, roots)?;
    }
    let target = config
        .targets
        .as_mut()
        .and_then(|targets| targets.get_mut(id))
        .ok_or_else(|| AppError::NotFound(format!("Target {id} not found")))?;
    // Clients may resend unchanged device settings with a rename; only real
    // changes need to be applied to the running services.
    let devices_changed = before != LiveDevices::of(target);
    Ok(TargetUpdate {
        target: target.clone(),
        is_active,
        devices_changed,
    })
}

/// Remove a target from `config`. The active target can only be removed when
/// it is the last one; removing the last target returns to single-target mode
/// and keeps the live settings.
pub fn remove_target(config: &mut AppConfig, id: &str) -> Result<()> {
    let targets = config
        .targets
        .as_mut()
        .filter(|targets| targets.get(id).is_some())
        .ok_or_else(|| AppError::NotFound(format!("Target {id} not found")))?;
    if targets.active_id.as_deref() == Some(id) && targets.items.len() > 1 {
        return Err(AppError::Conflict(
            "Switch to another target before deleting the active one".into(),
        ));
    }
    targets.items.retain(|target| target.id != id);
    config.enforce_invariants();
    Ok(())
}

/// Compute the live configuration for activating `id`.
///
/// Fails without side effects when the target's capture device or CH9329
/// port is not present, unless `force` is set.
pub fn plan_activation(
    current: &AppConfig,
    id: &str,
    roots: &DeviceRoots,
    force: bool,
) -> Result<Activation> {
    let targets = current
        .targets
        .as_ref()
        .ok_or_else(|| AppError::NotFound(format!("Target {id} not found")))?;
    let target = targets
        .get(id)
        .ok_or_else(|| AppError::NotFound(format!("Target {id} not found")))?;

    if target.video.explicit_device().is_none() {
        return Err(AppError::Conflict(format!(
            "No capture device configured for target '{}'",
            target.name
        )));
    }

    resolve_activation(current, target, roots, force)
}

/// Boot can restore the other devices of an unconfigured target without
/// borrowing a capture device from a different computer.
fn resolve_activation(
    current: &AppConfig,
    target: &TargetConfig,
    roots: &DeviceRoots,
    force: bool,
) -> Result<Activation> {
    let mut config = current.clone();
    let mut warnings = Vec::new();

    // Store the outgoing target's live settings before replacing them. When
    // re-activating the active target, its stored record is the source of truth.
    if current
        .targets
        .as_ref()
        .and_then(|targets| targets.active_id.as_ref())
        != Some(&target.id)
    {
        sync_active_from_live(&mut config, roots);
    }

    // Video
    config.video = target.video.clone();
    let device = target.video.explicit_device();
    let video_node = device.and_then(|path| roots.kernel_path(path));
    match (&video_node, device) {
        (Some(node), _) => config.video.device = Some(node.to_string_lossy().into_owned()),
        (None, Some(path)) if !force => {
            return Err(AppError::Conflict(format!(
                "Capture device for target '{}' not found: {path}",
                target.name
            )));
        }
        (None, Some(_)) => warnings.push(format!(
            "Capture device for target '{}' not found",
            target.name
        )),
        (None, None) => {
            config.video.device = None;
            warnings.push(format!(
                "No capture device configured for target '{}'",
                target.name
            ));
        }
    }

    // HID: the target's backend and settings over the shared OTG gadget and
    // Bluetooth adapter settings.
    config.hid = target.hid.to_hid_config(&current.hid);
    if target.hid.backend.uses_ch9329() {
        match roots.kernel_path(&target.hid.ch9329_port) {
            Some(node) => config.hid.ch9329_port = node.to_string_lossy().into_owned(),
            None if !force => {
                return Err(AppError::Conflict(format!(
                    "CH9329 port for target '{}' not found: {}",
                    target.name, target.hid.ch9329_port
                )));
            }
            None => {
                warnings.push(format!("CH9329 port for target '{}' not found", target.name));
            }
        }
    }
    if target.hid.backend.supports_otg_functions() {
        config.msd.enabled = target.hid.usb_functions.msd;
        config.otg_network.enabled = target.hid.usb_functions.network;
        config.uac.enabled = target.hid.usb_functions.audio;
    }
    config.hid.validate_platform()?;
    config.hid.validate_composite_selection()?;
    config.hid.validate_otg_functions()?;

    // Audio
    config.audio = AudioConfig::from(&target.audio);
    if config.audio.enabled && config.audio.device.is_empty() {
        match video_node
            .as_deref()
            .and_then(|node| roots.audio_for_video(node))
        {
            Some(device) => config.audio.device = device,
            None => {
                config.audio.enabled = false;
                warnings.push(format!(
                    "No sound card found for target '{}', audio disabled",
                    target.name
                ));
            }
        }
    }

    // Power control
    config.atx = target.atx.to_atx_config(&current.atx);
    if config.atx.enabled && config.atx.driver == AtxDriverType::Serial {
        match roots.kernel_path(&config.atx.device) {
            Some(node) => config.atx.device = node.to_string_lossy().into_owned(),
            None => {
                config.atx.enabled = false;
                warnings.push(format!(
                    "ATX relay for target '{}' not found, power control disabled",
                    target.name
                ));
            }
        }
    }
    if config.hid.backend.uses_ch9329()
        && config.atx.enabled
        && config.atx.driver == AtxDriverType::Serial
        && config.atx.device == config.hid.ch9329_port
    {
        return Err(AppError::Conflict(format!(
            "Target '{}' uses {} for both CH9329 and the ATX relay",
            target.name, config.atx.device
        )));
    }

    if let Some(targets) = config.targets.as_mut() {
        targets.active_id = Some(target.id.clone());
    }
    config.enforce_invariants();
    Ok(Activation { config, warnings })
}

/// Recompute live device names for the active target at startup, when kernel
/// device numbering may have changed since the config was saved.
pub fn reconcile_active(config: &mut AppConfig, roots: &DeviceRoots) -> Vec<String> {
    let Some(active) = config.targets.as_ref().and_then(TargetsConfig::active) else {
        return Vec::new();
    };
    match resolve_activation(config, active, roots, true) {
        Ok(activation) => {
            *config = activation.config;
            activation.warnings
        }
        Err(e) => vec![e.to_string()],
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::config::HidBackend;
    use std::os::unix::fs::symlink;
    use std::path::Path;

    struct Fixture {
        _dir: tempfile::TempDir,
        roots: DeviceRoots,
    }

    impl Fixture {
        fn dev(&self, name: &str) -> String {
            self.roots.dev.join(name).to_string_lossy().into_owned()
        }
        fn video_alias(&self, port: &str) -> String {
            self.dev(&format!(
                "v4l/by-path/platform-usb-usb-0:{port}:1.0-video-index0"
            ))
        }
        fn serial_alias(&self, port: &str) -> String {
            self.dev(&format!("serial/by-path/platform-usb-usb-0:{port}:1.0-port0"))
        }
        fn node(&self, name: &str) -> String {
            Path::new(&self.dev(name))
                .canonicalize()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        }
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let dev = dir.path().join("dev");
        let sys = dir.path().join("sys");
        std::fs::create_dir_all(dev.join("v4l/by-path")).unwrap();
        std::fs::create_dir_all(dev.join("serial/by-path")).unwrap();
        std::fs::create_dir_all(sys.join("class/video4linux")).unwrap();
        for (video, port, card) in [("video0", "1.2", 1), ("video2", "1.3", 2)] {
            std::fs::write(dev.join(video), b"").unwrap();
            symlink(
                dev.join(video),
                dev.join(format!(
                    "v4l/by-path/platform-usb-usb-0:{port}:1.0-video-index0"
                )),
            )
            .unwrap();
            let usb = sys.join(format!("devices/usb1/1-{port}"));
            std::fs::create_dir_all(usb.join(format!("1-{port}:1.0"))).unwrap();
            std::fs::create_dir_all(usb.join(format!("1-{port}:1.2/sound/card{card}")))
                .unwrap();
            std::fs::create_dir_all(sys.join("class/video4linux").join(video)).unwrap();
            symlink(
                usb.join(format!("1-{port}:1.0")),
                sys.join("class/video4linux").join(video).join("device"),
            )
            .unwrap();
        }
        for (tty, port) in [("ttyUSB0", "1.4"), ("ttyUSB1", "1.5")] {
            std::fs::write(dev.join(tty), b"").unwrap();
            symlink(
                dev.join(tty),
                dev.join(format!("serial/by-path/platform-usb-usb-0:{port}:1.0-port0")),
            )
            .unwrap();
        }
        Fixture {
            roots: DeviceRoots { dev, sys },
            _dir: dir,
        }
    }

    /// Live config on target A (video0 + ttyUSB0), plus target B (video2 + ttyUSB1).
    fn two_targets(f: &Fixture) -> AppConfig {
        let mut config = AppConfig::default();
        config.hid.backend = HidBackend::Ch9329;
        config.video.device = Some(f.node("video0"));
        config.hid.ch9329_port = f.node("ttyUSB0");
        config.audio.enabled = true;
        config.audio.device = "hw:1,0".into();
        ensure_seeded(&mut config, &f.roots, "A");
        let b = TargetConfig {
            id: "b".into(),
            name: "B".into(),
            video: VideoConfig {
                device: Some(f.video_alias("1.3")),
                width: 1280,
                height: 720,
                ..Default::default()
            },
            hid: TargetHidConfig {
                backend: HidBackend::Ch9329,
                ch9329_port: f.serial_alias("1.5"),
                ch9329_baudrate: 115200,
                ..Default::default()
            },
            audio: TargetAudioConfig {
                enabled: true,
                device: String::new(),
                quality: "balanced".into(),
            },
            wol: TargetWolConfig::default(),
            atx: TargetAtxConfig::default(),
        };
        config.targets.as_mut().unwrap().items.push(b);
        config
    }

    #[test]
    fn seeding_converts_live_devices_to_stable_paths() {
        let f = fixture();
        let config = two_targets(&f);
        let targets = config.targets.as_ref().unwrap();
        let a = &targets.items[0];
        assert_eq!(targets.active_id.as_deref(), Some(a.id.as_str()));
        assert_eq!(a.name, "A");
        assert_eq!(a.video.device.as_deref(), Some(f.video_alias("1.2").as_str()));
        assert_eq!(a.hid.ch9329_port, f.serial_alias("1.4"));
        assert_eq!(a.audio.device, "hw:1,0");
    }

    #[test]
    fn activation_makes_target_live_with_kernel_names() {
        let f = fixture();
        let config = two_targets(&f);
        let activation = plan_activation(&config, "b", &f.roots, false).unwrap();
        let live = &activation.config;
        assert!(activation.warnings.is_empty(), "{:?}", activation.warnings);
        assert_eq!(live.video.device.as_deref(), Some(f.node("video2").as_str()));
        assert_eq!((live.video.width, live.video.height), (1280, 720));
        assert_eq!(live.hid.ch9329_port, f.node("ttyUSB1"));
        assert_eq!(live.hid.ch9329_baudrate, 115200);
        assert_eq!(live.audio.device, "hw:2,0");
        assert!(live.audio.enabled);
        assert_eq!(
            live.targets.as_ref().unwrap().active_id.as_deref(),
            Some("b")
        );
    }

    #[test]
    fn activation_saves_outgoing_live_settings() {
        let f = fixture();
        let mut config = two_targets(&f);
        // User changed the resolution on target A through /api/config/video.
        config.video.width = 1024;
        config.video.height = 768;
        let activation = plan_activation(&config, "b", &f.roots, false).unwrap();
        let a = &activation.config.targets.as_ref().unwrap().items[0];
        assert_eq!((a.video.width, a.video.height), (1024, 768));
        assert_eq!(a.video.device.as_deref(), Some(f.video_alias("1.2").as_str()));
    }

    #[test]
    fn unbound_video_cannot_be_saved_or_activated_even_with_force() {
        let f = fixture();
        for device in [None, Some("  "), Some("Auto")] {
            let mut config = two_targets(&f);
            let video = VideoConfig {
                device: device.map(str::to_owned),
                ..Default::default()
            };
            let changes = TargetChanges {
                video: Some(video.clone()),
                ..Default::default()
            };
            let err = update_target(&mut config, &f.roots, "b", changes).unwrap_err();
            assert!(matches!(err, AppError::BadRequest(_)));
            let targets = config.targets.as_mut().unwrap();
            targets.get_mut("b").unwrap().video = video;
            for force in [false, true] {
                let err = plan_activation(&config, "b", &f.roots, force).unwrap_err();
                assert!(matches!(err, AppError::Conflict(_)));
            }
        }
    }

    #[test]
    fn boot_with_legacy_auto_does_not_reuse_another_computers_video() {
        let f = fixture();
        let mut config = two_targets(&f);
        let targets = config.targets.as_mut().unwrap();
        targets.active_id = Some("b".into());
        targets.get_mut("b").unwrap().video.device = Some("auto".into());
        let warnings = reconcile_active(&mut config, &f.roots);
        assert!(warnings
            .iter()
            .any(|message| message.contains("No capture device")));
        assert!(config.video.device.is_none());
        assert_eq!(config.hid.ch9329_port, f.node("ttyUSB1"));
    }

    #[test]
    fn missing_devices_reject_activation_unless_forced() {
        let f = fixture();
        let mut config = two_targets(&f);
        config.targets.as_mut().unwrap().items[1].video.device =
            Some(f.video_alias("9.9"));
        let err = plan_activation(&config, "b", &f.roots, false).unwrap_err();
        assert!(matches!(err, AppError::Conflict(_)), "{err:?}");

        let forced = plan_activation(&config, "b", &f.roots, true).unwrap();
        assert!(!forced.warnings.is_empty());
        assert!(!forced.config.audio.enabled);

        let mut config = two_targets(&f);
        config.targets.as_mut().unwrap().items[1].hid.ch9329_port = f.serial_alias("9.9");
        let err = plan_activation(&config, "b", &f.roots, false).unwrap_err();
        assert!(matches!(err, AppError::Conflict(_)), "{err:?}");
    }

    #[test]
    fn unknown_target_is_not_found() {
        let f = fixture();
        let config = two_targets(&f);
        let err = plan_activation(&config, "nope", &f.roots, false).unwrap_err();
        assert!(matches!(err, AppError::NotFound(_)));
        let err = plan_activation(&AppConfig::default(), "b", &f.roots, false).unwrap_err();
        assert!(matches!(err, AppError::NotFound(_)));
    }

    #[test]
    fn each_target_uses_its_own_hid_backend() {
        let f = fixture();
        let mut config = two_targets(&f);
        config.hid.otg_udc = Some("fe980000.usb".into());
        config.msd.enabled = true;
        {
            let b = &mut config.targets.as_mut().unwrap().items[1].hid;
            b.backend = HidBackend::Bluetooth;
            b.bluetooth.peer = Some("AA:BB:CC:DD:EE:FF".into());
            b.mouse_absolute = false;
            // Not checked for Bluetooth targets.
            b.ch9329_port = f.serial_alias("9.9");
        }
        let live = plan_activation(&config, "b", &f.roots, false).unwrap().config;
        assert_eq!(live.hid.backend, HidBackend::Bluetooth);
        assert_eq!(live.hid.bluetooth.peer.as_deref(), Some("AA:BB:CC:DD:EE:FF"));
        assert!(!live.hid.mouse_absolute);
        // Shared OTG gadget settings stay; OTG-only functions are off.
        assert_eq!(live.hid.otg_udc.as_deref(), Some("fe980000.usb"));
        assert!(!live.msd.enabled);
        // A's CH9329 setup is kept in its record.
        let a = &live.targets.as_ref().unwrap().items[0];
        assert_eq!(a.hid.backend, HidBackend::Ch9329);
    }

    #[test]
    fn otg_target_restores_its_usb_functions() {
        let f = fixture();
        let mut config = two_targets(&f);
        {
            let b = &mut config.targets.as_mut().unwrap().items[1].hid;
            b.backend = HidBackend::Otg;
            b.usb_functions = TargetUsbFunctions {
                msd: true,
                network: false,
                audio: false,
            };
        }
        let live = plan_activation(&config, "b", &f.roots, false).unwrap().config;
        assert_eq!(live.hid.backend, HidBackend::Otg);
        assert!(live.msd.enabled);
        // Switching back to the CH9329 target turns OTG functions off and
        // keeps B's choice in its record.
        let a = live.targets.as_ref().unwrap().items[0].id.clone();
        let back = plan_activation(&live, &a, &f.roots, false).unwrap().config;
        assert_eq!(back.hid.backend, HidBackend::Ch9329);
        assert!(!back.msd.enabled);
        assert!(back.targets.as_ref().unwrap().items[1].hid.usb_functions.msd);
    }

    #[test]
    fn conflicting_hardware_is_rejected() {
        let f = fixture();
        let mut config = two_targets(&f);
        let a = config.targets.as_ref().unwrap().items[0].id.clone();
        let roots = &f.roots;

        // Same CH9329 cable (kernel name vs stable path).
        let err = update_target(
            &mut config.clone(),
            roots,
            "b",
            TargetChanges {
                hid: Some(TargetHidConfig {
                    backend: HidBackend::Ch9329,
                    ch9329_port: f.node("ttyUSB0"),
                    ..Default::default()
                }),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(err.to_string().contains("CH9329 port"), "{err}");

        // Same capture device.
        let err = update_target(
            &mut config.clone(),
            roots,
            "b",
            TargetChanges {
                video: Some(VideoConfig {
                    device: Some(f.video_alias("1.2")),
                    ..Default::default()
                }),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(err.to_string().contains("capture device"), "{err}");

        // Only one target can use the USB OTG port.
        let otg = TargetHidConfig {
            backend: HidBackend::Otg,
            ..Default::default()
        };
        update_target(
            &mut config,
            roots,
            &a,
            TargetChanges {
                hid: Some(otg.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        let err = update_target(
            &mut config.clone(),
            roots,
            "b",
            TargetChanges {
                hid: Some(TargetHidConfig {
                    backend: HidBackend::Ch9329Otg,
                    ch9329_port: f.serial_alias("1.5"),
                    ..Default::default()
                }),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(err.to_string().contains("USB OTG"), "{err}");

        // Same relay board on different channels is fine, same channel is not.
        let relay = |pin| TargetAtxConfig {
            enabled: true,
            driver: AtxDriverType::UsbRelay,
            device: "/dev/hidraw0".into(),
            power: crate::atx::AtxOutputBinding {
                enabled: true,
                pin,
                ..Default::default()
            },
            ..Default::default()
        };
        let atx_change = |pin| TargetChanges {
            atx: Some(relay(pin)),
            ..Default::default()
        };
        update_target(&mut config, roots, &a, atx_change(1)).unwrap();
        update_target(&mut config.clone(), roots, "b", atx_change(2)).unwrap();
        let err = update_target(&mut config.clone(), roots, "b", atx_change(1)).unwrap_err();
        assert!(err.to_string().contains("ATX"), "{err}");
    }

    #[test]
    fn reconcile_reresolves_renumbered_devices_from_the_stored_record() {
        let f = fixture();
        let mut config = plan_activation(&two_targets(&f), "b", &f.roots, false)
            .unwrap()
            .config;
        // Stale kernel names from before a reboot.
        config.video.device = Some("/dev/video7".into());
        config.hid.ch9329_port = "/dev/ttyUSB7".into();
        let warnings = reconcile_active(&mut config, &f.roots);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(config.video.device.as_deref(), Some(f.node("video2").as_str()));
        assert_eq!(config.hid.ch9329_port, f.node("ttyUSB1"));
        let b = config.targets.as_ref().unwrap().get("b").unwrap();
        assert_eq!(b.video.device.as_deref(), Some(f.video_alias("1.3").as_str()));
    }

    #[test]
    fn auto_audio_is_kept_when_syncing_back() {
        let f = fixture();
        let config = two_targets(&f);
        let mut live = plan_activation(&config, "b", &f.roots, false)
            .unwrap()
            .config;
        sync_active_from_live(&mut live, &f.roots);
        let b = live.targets.as_ref().unwrap().get("b").unwrap();
        assert_eq!(b.audio.device, "");
    }

    #[test]
    fn single_target_config_is_untouched() {
        let f = fixture();
        let mut config = AppConfig::default();
        assert!(reconcile_active(&mut config, &f.roots).is_empty());
        sync_active_from_live(&mut config, &f.roots);
        assert!(config.targets.is_none());
    }

    #[test]
    fn validation_rejects_empty_names_and_bad_macs() {
        let mut target = TargetConfig {
            name: "NUC".into(),
            ..Default::default()
        };
        assert!(validate_target(&mut target).is_ok());
        target.wol.mac = Some("not-a-mac".into());
        assert!(validate_target(&mut target).is_err());
        target.wol.mac = Some("aa-bb-cc-dd-ee-ff".into());
        assert!(validate_target(&mut target).is_ok());
        assert_eq!(target.wol.mac.as_deref(), Some("AA:BB:CC:DD:EE:FF"));
        target.name = " ".into();
        assert!(validate_target(&mut target).is_err());
    }

    #[test]
    fn first_add_seeds_default_from_live_settings() {
        let f = fixture();
        let mut config = AppConfig::default();
        config.hid.backend = HidBackend::Ch9329;
        config.video.device = Some(f.node("video0"));
        config.hid.ch9329_port = f.node("ttyUSB0");
        config.hid.ch9329_baudrate = 57600;

        let added = add_target(
            &mut config,
            &f.roots,
            TargetChanges {
                name: Some(" NUC 2 ".into()),
                video: Some(VideoConfig {
                    device: Some(f.node("video2")),
                    ..Default::default()
                }),
                hid: Some(TargetHidConfig {
                    backend: HidBackend::Ch9329,
                    ch9329_port: f.node("ttyUSB1"),
                    ch9329_baudrate: 9600,
                    ..Default::default()
                }),
                ..Default::default()
            },
        )
        .unwrap();

        let targets = config.targets.as_ref().unwrap();
        assert_eq!(targets.items.len(), 2);
        assert_eq!(targets.items[0].name, DEFAULT_TARGET_NAME);
        assert_eq!(targets.active_id.as_deref(), Some(targets.items[0].id.as_str()));
        assert_eq!(added.name, "NUC 2");
        assert_eq!(added.video.device.as_deref(), Some(f.video_alias("1.3").as_str()));
        assert_eq!(added.hid.ch9329_port, f.serial_alias("1.5"));
        // Live settings untouched.
        assert_eq!(config.video.device.as_deref(), Some(f.node("video0").as_str()));
    }

    #[test]
    fn add_inherits_live_video_settings_but_not_the_device() {
        let f = fixture();
        let mut config = two_targets(&f);
        config.video.width = 1280;
        config.hid.ch9329_baudrate = 115200;
        let added = add_target(
            &mut config,
            &f.roots,
            TargetChanges {
                name: Some("Mac".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(added.video.width, 1280);
        assert_eq!(added.hid.bluetooth.name, "One-KVM Mac");
        assert!(added.video.device.is_none());
        assert_eq!(added.hid.ch9329_baudrate, 115200);
        assert_eq!(config.targets.as_ref().unwrap().items.len(), 3);
    }

    #[test]
    fn add_rejects_invalid_targets() {
        let f = fixture();
        let mut config = two_targets(&f);
        let err = add_target(
            &mut config,
            &f.roots,
            TargetChanges {
                name: Some("".into()),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(matches!(err, AppError::BadRequest(_)));
        assert_eq!(config.targets.as_ref().unwrap().items.len(), 2);
    }

    #[test]
    fn update_reports_whether_devices_must_be_reapplied() {
        let f = fixture();
        let mut config = two_targets(&f);
        let a = config.targets.as_ref().unwrap().items[0].id.clone();

        let rename = update_target(
            &mut config,
            &f.roots,
            &a,
            TargetChanges {
                name: Some("Office".into()),
                wol: Some(TargetWolConfig {
                    mac: Some("AA-BB-CC-DD-EE-FF".into()),
                    interface: Some("".into()),
                }),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(rename.is_active);
        assert!(!rename.devices_changed);
        assert_eq!(rename.target.name, "Office");
        assert!(rename.target.wol.interface.is_none());

        let inactive = update_target(
            &mut config,
            &f.roots,
            "b",
            TargetChanges {
                audio: Some(TargetAudioConfig::default()),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(!inactive.is_active);
        assert!(inactive.devices_changed);

        // Resending the unchanged devices (kernel names) with a rename.
        let a_target = config.targets.as_ref().unwrap().get(&a).unwrap().clone();
        let resend = update_target(
            &mut config,
            &f.roots,
            &a,
            TargetChanges {
                name: Some("Office 2".into()),
                video: Some(VideoConfig {
                    device: Some(f.node("video0")),
                    ..a_target.video.clone()
                }),
                hid: Some(TargetHidConfig {
                    ch9329_port: f.node("ttyUSB0"),
                    ..a_target.hid.clone()
                }),
                audio: Some(a_target.audio.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(!resend.devices_changed);

        let missing = update_target(&mut config, &f.roots, "nope", TargetChanges::default());
        assert!(matches!(missing, Err(AppError::NotFound(_))));
    }

    #[test]
    fn update_of_active_target_keeps_live_changes() {
        let f = fixture();
        let mut config = two_targets(&f);
        let a = config.targets.as_ref().unwrap().items[0].id.clone();
        config.video.fps = 60;
        let update = update_target(
            &mut config,
            &f.roots,
            &a,
            TargetChanges {
                name: Some("Office".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(update.target.video.fps, 60);
    }

    #[test]
    fn remove_rules() {
        let f = fixture();
        let mut config = two_targets(&f);
        let a = config.targets.as_ref().unwrap().items[0].id.clone();

        let err = remove_target(&mut config, &a).unwrap_err();
        assert!(matches!(err, AppError::Conflict(_)));
        assert!(matches!(
            remove_target(&mut config, "nope"),
            Err(AppError::NotFound(_))
        ));

        remove_target(&mut config, "b").unwrap();
        assert_eq!(config.targets.as_ref().unwrap().items.len(), 1);

        // Removing the last target returns to single-target mode.
        let live_video = config.video.clone();
        remove_target(&mut config, &a).unwrap();
        assert!(config.targets.is_none());
        assert_eq!(config.video, live_video);
        assert!(matches!(
            remove_target(&mut config, &a),
            Err(AppError::NotFound(_))
        ));
    }

    #[test]
    fn atx_follows_the_active_target() {
        let f = fixture();
        let mut config = two_targets(&f);
        config.atx.wol_interface = "eth0".into();
        config.atx.enabled = true;
        config.atx.driver = AtxDriverType::Gpio;
        config.atx.device = "/dev/gpiochip0".into();
        {
            let b = &mut config.targets.as_mut().unwrap().items[1];
            b.atx.enabled = true;
            b.atx.driver = AtxDriverType::Serial;
            b.atx.device = f.serial_alias("1.4");
        }
        // B's relay shares ttyUSB0 with A's CH9329 cable, but B uses ttyUSB1.
        let activation = plan_activation(&config, "b", &f.roots, false).unwrap();
        let live = &activation.config;
        assert!(live.atx.enabled);
        assert_eq!(live.atx.driver, AtxDriverType::Serial);
        assert_eq!(live.atx.device, f.node("ttyUSB0"));
        assert_eq!(live.atx.wol_interface, "eth0");
        // A's GPIO setup is kept in its record.
        let a = &live.targets.as_ref().unwrap().items[0];
        assert_eq!(a.atx.driver, AtxDriverType::Gpio);
        assert_eq!(a.atx.device, "/dev/gpiochip0");
    }

    #[test]
    fn atx_relay_on_the_ch9329_port_is_rejected() {
        let f = fixture();
        let mut config = two_targets(&f);
        let b = &mut config.targets.as_mut().unwrap().items[1];
        b.atx.enabled = true;
        b.atx.driver = AtxDriverType::Serial;
        b.atx.device = f.serial_alias("1.5");
        let err = plan_activation(&config, "b", &f.roots, false).unwrap_err();
        assert!(matches!(err, AppError::Conflict(_)), "{err:?}");
    }

    #[test]
    fn missing_atx_relay_only_disables_power_control() {
        let f = fixture();
        let mut config = two_targets(&f);
        let b = &mut config.targets.as_mut().unwrap().items[1];
        b.atx.enabled = true;
        b.atx.driver = AtxDriverType::Serial;
        b.atx.device = f.serial_alias("9.9");
        let activation = plan_activation(&config, "b", &f.roots, false).unwrap();
        assert!(!activation.config.atx.enabled);
        assert_eq!(activation.warnings.len(), 1);
    }

    #[test]
    fn bluetooth_names_fit_the_limit() {
        assert_eq!(bluetooth_name(" NUC 1 "), "One-KVM NUC 1");
        let long = bluetooth_name(&"ü".repeat(60));
        assert!(long.len() <= 64 && long.starts_with("One-KVM "));
    }
}
