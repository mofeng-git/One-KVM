//! Translation between stable device paths stored per target and the kernel
//! device names used by the live configuration.
//!
//! Targets store stable paths (`/dev/v4l/by-path/...`, `/dev/serial/by-path/...`)
//! because `/dev/videoN`, `/dev/ttyUSBn` and ALSA card numbers change with
//! plug order. The live configuration keeps kernel names so the existing
//! settings pages, which list kernel names, keep working.

use std::path::{Path, PathBuf};

/// Filesystem roots, overridable in tests.
#[derive(Debug, Clone)]
pub struct DeviceRoots {
    pub dev: PathBuf,
    pub sys: PathBuf,
}

impl Default for DeviceRoots {
    fn default() -> Self {
        Self {
            dev: PathBuf::from("/dev"),
            sys: PathBuf::from("/sys"),
        }
    }
}

impl DeviceRoots {
    fn video_alias_dirs(&self) -> [PathBuf; 2] {
        [
            self.dev.join("v4l/by-path"),
            self.dev.join("v4l/by-id"),
        ]
    }

    fn serial_alias_dirs(&self) -> [PathBuf; 2] {
        [
            self.dev.join("serial/by-path"),
            self.dev.join("serial/by-id"),
        ]
    }

    /// Kernel device node for a stored path (follows symlinks).
    pub fn kernel_path(&self, stored: &str) -> Option<PathBuf> {
        if stored.trim().is_empty() {
            return None;
        }
        std::fs::canonicalize(stored).ok()
    }

    /// Stable alias for a video device node, or `None` if there is none.
    pub fn stable_video_path(&self, device: &str) -> Option<String> {
        stable_alias(&self.video_alias_dirs(), device)
    }

    /// Stable alias for a serial device node, or `None` if there is none.
    pub fn stable_serial_path(&self, device: &str) -> Option<String> {
        stable_alias(&self.serial_alias_dirs(), device)
    }

    /// ALSA capture device (`hw:N,0`) of the sound card that belongs to the same
    /// USB device as the given video device node.
    pub fn audio_for_video(&self, video_node: &Path) -> Option<String> {
        let name = video_node.file_name()?.to_str()?;
        let interface = std::fs::canonicalize(
            self.sys
                .join("class/video4linux")
                .join(name)
                .join("device"),
        )
        .ok()?;
        // `device` points at the USB interface (e.g. `1-1.2:1.0`); the sound card
        // hangs off a sibling interface of the same USB device.
        let usb_device = interface.parent()?;
        let mut cards = Vec::new();
        for entry in std::fs::read_dir(usb_device).ok()?.flatten() {
            let sound = entry.path().join("sound");
            let Ok(sound_entries) = std::fs::read_dir(&sound) else {
                continue;
            };
            for card in sound_entries.flatten() {
                let file_name = card.file_name();
                let Some(index) = file_name
                    .to_str()
                    .and_then(|card| card.strip_prefix("card"))
                    .and_then(|index| index.parse::<u32>().ok())
                else {
                    continue;
                };
                cards.push(index);
            }
        }
        cards.sort_unstable();
        cards.first().map(|index| format!("hw:{},0", index))
    }
}

/// Find a symlink in `dirs` that resolves to the same node as `device`.
/// Returns `device` unchanged when it already is a symlink in one of `dirs`.
fn stable_alias(dirs: &[PathBuf], device: &str) -> Option<String> {
    let device_path = Path::new(device);
    if dirs.iter().any(|dir| device_path.parent() == Some(dir.as_path())) {
        return Some(device.to_string());
    }
    let target = std::fs::canonicalize(device_path).ok()?;
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        let mut aliases: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|alias| std::fs::canonicalize(alias).ok().as_ref() == Some(&target))
            .collect();
        // by-path holds one link per node for V4L2 (`-video-index0`), keep the
        // order deterministic.
        aliases.sort();
        if let Some(alias) = aliases.into_iter().next() {
            return Some(alias.to_string_lossy().into_owned());
        }
    }
    None
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    struct Fixture {
        _dir: tempfile::TempDir,
        roots: DeviceRoots,
    }

    /// Two identical USB capture dongles with sound cards and two CH340 cables.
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
            std::fs::create_dir_all(usb.join(format!("1-{port}:1.0/video4linux/{video}")))
                .unwrap();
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

    #[test]
    fn finds_stable_aliases_for_kernel_nodes() {
        let f = fixture();
        let video2 = f.roots.dev.join("video2");
        let alias = f
            .roots
            .stable_video_path(video2.to_str().unwrap())
            .unwrap();
        assert!(alias.ends_with("usb-0:1.3:1.0-video-index0"), "{alias}");
        assert_eq!(f.roots.kernel_path(&alias).unwrap(), video2.canonicalize().unwrap());

        let tty0 = f.roots.dev.join("ttyUSB0");
        let serial = f
            .roots
            .stable_serial_path(tty0.to_str().unwrap())
            .unwrap();
        assert!(serial.ends_with("usb-0:1.4:1.0-port0"), "{serial}");
    }

    #[test]
    fn stable_path_is_returned_unchanged() {
        let f = fixture();
        let alias = f
            .roots
            .dev
            .join("v4l/by-path/platform-usb-usb-0:1.2:1.0-video-index0");
        let alias = alias.to_str().unwrap();
        assert_eq!(f.roots.stable_video_path(alias).as_deref(), Some(alias));
    }

    #[test]
    fn missing_devices_resolve_to_none() {
        let f = fixture();
        assert!(f.roots.kernel_path("").is_none());
        assert!(f.roots.kernel_path("/nonexistent/video9").is_none());
        let unknown = f.roots.dev.join("video9");
        assert!(f.roots.stable_video_path(unknown.to_str().unwrap()).is_none());
    }

    #[test]
    fn audio_card_follows_the_video_dongle() {
        let f = fixture();
        assert_eq!(
            f.roots.audio_for_video(Path::new("/dev/video0")).as_deref(),
            Some("hw:1,0")
        );
        assert_eq!(
            f.roots.audio_for_video(Path::new("/dev/video2")).as_deref(),
            Some("hw:2,0")
        );
        assert!(f.roots.audio_for_video(Path::new("/dev/video9")).is_none());
    }
}
