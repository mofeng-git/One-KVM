//! Process-wide device recovery policy.
//!
//! When a capture device disappears, the video and audio recovery loops try to
//! find it again. By default they fall back to "something similar" (same driver
//! and card name, or the first capture card / HDMI audio device), which suits a
//! controller with a single capture device. With several identical capture
//! devices attached, those fallbacks can pick up the wrong one, so strict mode
//! only accepts the exact same device.

use std::sync::atomic::{AtomicUsize, Ordering};

static MANAGED_TARGETS: AtomicUsize = AtomicUsize::new(0);

pub fn set_managed_target_count(count: usize) {
    MANAGED_TARGETS.store(count, Ordering::Relaxed);
}

/// Even the first managed computer must use its own capture device.
pub fn requires_bound_video() -> bool {
    MANAGED_TARGETS.load(Ordering::Relaxed) > 0
}

/// Whether audio recovery must only reattach to the exact same device.
pub fn strict_device_recovery() -> bool {
    MANAGED_TARGETS.load(Ordering::Relaxed) > 1
}
