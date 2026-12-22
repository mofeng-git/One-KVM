//! Process-wide device recovery policy.
//!
//! When a capture device disappears, the video and audio recovery loops try to
//! find it again. By default they fall back to "something similar" (same driver
//! and card name, or the first capture card / HDMI audio device), which suits a
//! controller with a single capture device. With several identical capture
//! devices attached, those fallbacks can pick up the wrong one, so strict mode
//! only accepts the exact same device.

use std::sync::atomic::{AtomicBool, Ordering};

static STRICT_DEVICE_RECOVERY: AtomicBool = AtomicBool::new(false);

/// Enable or disable strict device recovery.
pub fn set_strict_device_recovery(strict: bool) {
    STRICT_DEVICE_RECOVERY.store(strict, Ordering::Relaxed);
}

/// Whether recovery must only reattach to the exact same device.
pub fn strict_device_recovery() -> bool {
    STRICT_DEVICE_RECOVERY.load(Ordering::Relaxed)
}
