//! MacroSilicon device settings for Linux UVC. No polling task or permanent device writes.
mod hardware;
use crate::config::{CapturePerformance as Mode, CaptureProfile as Profile};
use hardware::{Card, Device};
use parking_lot::Mutex;
use std::{
    collections::{BTreeMap, HashMap},
    io::{self, Result},
    path::Path,
    sync::{Arc, LazyLock},
    time::{Duration, Instant},
};

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum Strategy {
    A7,
    HighSpeed,
    SuperSpeed,
}

impl Strategy {
    fn usb_version(self) -> u8 {
        if self == Self::SuperSpeed {
            3
        } else {
            2
        }
    }
    fn eligible(self, mjpeg_1080_fps: Option<u32>, independent_frames: bool) -> bool {
        match self {
            Self::A7 => mjpeg_1080_fps == Some(30),
            Self::HighSpeed => mjpeg_1080_fps == Some(50),
            Self::SuperSpeed => independent_frames,
        }
    }
    fn validate(self, p: &Profile) -> Result<()> {
        validate(p)?;
        if self != Self::A7 && (p.quality != 75 || p.edid.is_some()) {
            return Err(io::Error::other(
                "Only performance mode is supported on MS213x",
            ));
        }
        Ok(())
    }
}

#[derive(Default)]
struct State {
    profile: Profile,
    revision: u64,
    error: Option<String>,
    running: bool,
    applied: bool,
}
type Slot = Arc<Mutex<State>>;
// Both capture pipelines open the same V4L2 wrapper. Serialize HID transactions
// per physical USB device, not per /dev/videoN (which can change on reconnect).
static DEVICES: LazyLock<Mutex<HashMap<String, Slot>>> = LazyLock::new(Default::default);
fn slot(key: &str) -> Slot {
    DEVICES.lock().entry(key.to_owned()).or_default().clone()
}
pub(crate) fn initialize(profiles: &BTreeMap<String, Profile>) {
    for (key, p) in profiles {
        if validate(p).is_ok() {
            slot(key).lock().profile = p.clone()
        }
    }
}

pub(crate) fn supported(path: &Path) -> Option<&'static str> {
    let device = Device::find(path)?;
    let s = slot(&device.key);
    let _guard = s.lock();
    device.check().ok()?;
    Some(device.model)
}

fn validate_edid(data: &[u8]) -> Result<()> {
    if data.len() != 256
        || !data.starts_with(&[0, 255, 255, 255, 255, 255, 255, 0])
        || data[18] != 1
        || data[126] != 1
        || data
            .chunks_exact(128)
            .any(|block| block.iter().fold(0u8, |sum, n| sum.wrapping_add(*n)) != 0)
    {
        return Err(io::Error::other("Invalid 256-byte EDID or checksum"));
    }
    Ok(())
}

pub(crate) fn validate(p: &Profile) -> Result<()> {
    if !(35..=85).contains(&p.quality) {
        return Err(io::Error::other("JPEG quality must be 35–85"));
    }
    if let Some(data) = &p.edid {
        validate_edid(data)?
    }
    Ok(())
}
// DQT payloads measured on this A7, in JPEG zigzag order.
const ORIGINAL: [u8; 128] = [
    8, 6, 6, 7, 6, 5, 8, 7, 7, 7, 9, 9, 8, 10, 12, 20, 13, 12, 11, 11, 12, 25, 18, 19, 15, 20, 29,
    26, 31, 30, 29, 26, 28, 28, 32, 36, 46, 39, 32, 34, 44, 35, 28, 28, 40, 55, 41, 44, 48, 49, 52,
    52, 52, 31, 39, 57, 61, 56, 50, 60, 46, 51, 52, 50, 1, 9, 9, 9, 12, 11, 12, 24, 13, 13, 24, 50,
    33, 28, 33, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50,
    50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50,
    50, 50, 50, 50,
];
const COMPACT: [u8; 128] = [
    23, 16, 17, 20, 17, 14, 23, 20, 18, 20, 26, 24, 23, 27, 34, 57, 37, 34, 31, 31, 34, 70, 50, 53,
    41, 57, 82, 72, 87, 85, 81, 72, 80, 78, 91, 102, 131, 111, 91, 97, 124, 98, 78, 80, 114, 155,
    115, 124, 135, 139, 146, 148, 146, 88, 109, 160, 172, 159, 142, 170, 131, 143, 146, 141, 1, 24,
    26, 26, 34, 30, 34, 67, 37, 37, 67, 141, 94, 80, 94, 141, 141, 141, 141, 141, 141, 141, 141,
    141, 141, 141, 141, 141, 141, 141, 141, 141, 141, 141, 141, 141, 141, 141, 141, 141, 141, 141,
    141, 141, 141, 141, 141, 141, 141, 141, 141, 141, 141, 141, 141, 141, 141, 141, 141, 141, 141,
    141, 141, 141,
];
// Interpolate between the two verified hardware tables. Above the factory
// setting, reduce the step size to 70% at the top of the slider.
fn quantization(q: u8) -> [u8; 128] {
    std::array::from_fn(|i| {
        let a = ORIGINAL[i] as u32;
        let b = COMPACT[i] as u32;
        let q = q.clamp(35, 85) as u32;
        if q <= 75 {
            ((a * (q - 35) + b * (75 - q) + 20) / 40) as u8
        } else {
            ((a * (100 - 3 * (q - 75)) + 50) / 100).max(1) as u8
        }
    })
}

#[derive(serde::Serialize)]
pub(crate) struct Details {
    pub key: String,
    pub profile: Profile,
    pub model: &'static str,
    pub usb_version: u8,
    pub current: Option<Vec<u8>>,
    pub running: bool,
    pub applied: bool,
    pub error: Option<String>,
}
pub(crate) fn inspect(path: &Path) -> Result<Details> {
    let dev = Device::find(path).ok_or_else(|| io::Error::other("Capture device unavailable"))?;
    let s = slot(&dev.key);
    let state = s.lock();
    let current = if dev.strategy == Strategy::A7 {
        Some(dev.open()?.edid(None)?)
    } else {
        dev.check()?;
        None
    };
    Ok(Details {
        model: dev.model,
        usb_version: dev.strategy.usb_version(),
        key: dev.key,
        profile: state.profile.clone(),
        current,
        running: state.running,
        applied: state.applied,
        error: state.error.clone(),
    })
}

// Return the previous RAM contents for rollback if the configuration cannot be saved.
pub(crate) fn configure(
    path: &Path,
    key: &str,
    p: &Profile,
    write_edid: Option<&[u8]>,
) -> Result<Option<Vec<u8>>> {
    let dev = Device::find(path)
        .filter(|device| device.key == key)
        .ok_or_else(|| io::Error::other("Capture device changed"))?;
    let s = slot(key);
    let mut state = s.lock();
    dev.strategy.validate(p)?;
    let previous = if let Some(bytes) = write_edid {
        Some(dev.open()?.edid(Some(bytes))?)
    } else {
        dev.check()?;
        None
    };
    if p.performance != state.profile.performance
        || p.quality != state.profile.quality
        || state.error.is_some()
    {
        state.revision += 1;
        state.applied = false;
    }
    state.profile = p.clone();
    state.error = None;
    Ok(previous)
}

pub(crate) struct Session {
    slot: Slot,
    device: Device,
    card: Option<Card>,
    started: Instant,
    eligible: bool,
    repair_eof: bool,
    seen: u64,
    boosted: bool,
    tuned: bool,
    pending: Option<[u8; 128]>,
    consecutive: u8,
    attempts: u8,
    queue_mode: Mode,
    window: Option<(Instant, u8)>,
    since_truncation: u8,
}
impl Session {
    pub fn new(path: &Path, mjpeg_1080_fps: Option<u32>, independent_frames: bool) -> Option<Self> {
        let device = Device::find(path)?;
        let eligible = device.strategy.eligible(mjpeg_1080_fps, independent_frames);
        let slot = slot(&device.key);
        let mut state = slot.lock();
        state.running = eligible;
        state.applied = false;
        state.error = None;
        device.strategy.validate(&state.profile).ok()?;
        if let Some(edid) = &state.profile.edid {
            if let Err(err) = device.open().and_then(|card| card.edid(Some(edid))) {
                state.error = Some(err.to_string());
                tracing::warn!("MS2109 EDID restore failed: {err}");
            }
        }
        drop(state);
        Some(Self {
            slot,
            repair_eof: device.verified_ms2131() && mjpeg_1080_fps.is_some(),
            device,
            card: None,
            started: Instant::now(),
            eligible,
            seen: u64::MAX,
            boosted: false,
            tuned: false,
            pending: None,
            consecutive: 0,
            attempts: 0,
            queue_mode: Mode::Standard,
            window: None,
            since_truncation: 60,
        })
    }

    fn restore(&mut self) -> Result<()> {
        if let Some(card) = &self.card {
            let timing = if self.boosted {
                card.timing(Mode::Standard)
            } else {
                Ok(())
            };
            if self.tuned {
                card.quality(75)?
            }
            timing?;
        }
        self.boosted = false;
        self.tuned = false;
        Ok(())
    }

    fn apply(&mut self, p: &Profile) -> Result<()> {
        self.device.strategy.validate(p)?;
        if self.device.strategy == Strategy::SuperSpeed {
            self.queue_mode = p.performance;
            return Ok(());
        }
        self.window = None;
        let was_active = self.tuned || self.boosted;
        self.restore()?;
        self.pending = None;
        if p.performance != Mode::Standard || p.quality != 75 {
            let card = self.card.insert(self.device.open()?);
            card.standard_timing()?;
            if p.performance != Mode::Standard {
                self.boosted = true;
                card.timing(p.performance)?;
            }
            if p.quality != 75 {
                self.tuned = true;
                card.quality(p.quality)?;
            }
        } else if !was_active {
            return Ok(());
        }
        self.pending = Some(quantization(p.quality));
        self.consecutive = 0;
        self.attempts = 0;
        Ok(())
    }

    fn fail(&mut self, state: &mut State, error: io::Error) {
        let mut msg = error.to_string();
        if let Err(e) = self.restore() {
            msg.push_str(&format!(" (restore: {e})"))
        }
        tracing::warn!("Capture tuning suspended: {msg}");
        state.applied = false;
        state.error = Some(msg);
        self.window = None;
        self.pending = None;
    }

    fn ready(&self) -> bool {
        self.eligible
            && (self.device.strategy == Strategy::SuperSpeed
                || self.started.elapsed() >= Duration::from_secs(2))
    }

    // Only start the temporary bulk drain when HID commands may be needed.
    pub fn timing_change_pending(&self) -> bool {
        self.ready()
            && self
                .slot
                .try_lock()
                .is_some_and(|state| self.seen != state.revision)
    }

    pub fn needs_restore(&self) -> bool {
        self.boosted || self.tuned
    }

    // Called before DQBUF or at a complete USB frame boundary.
    pub fn update(&mut self) -> bool {
        if !self.ready() {
            return false;
        }
        let slot = self.slot.clone();
        let Some(mut state) = slot.try_lock() else {
            return false;
        };
        if self.seen == state.revision {
            return false;
        }
        self.seen = state.revision;
        state.error = None;
        match self.apply(&state.profile) {
            Ok(()) => {
                state.applied = self.pending.is_none();
                self.pending.is_some()
            }
            Err(err) => {
                self.fail(&mut state, err);
                true
            }
        }
    }
    pub fn skip_budget(&self, buffers: usize) -> usize {
        skip_budget(self.queue_mode, buffers)
    }

    pub fn repair_eof(&self) -> bool {
        self.repair_eof
    }

    // A second truncated JPEG was observed up to ~0.52 s after the first
    // on a clock transition. Drain buffers before starting validation.
    pub fn transition_frames(&self, queued: usize) -> usize {
        if self.repair_eof {
            queued + 32
        } else {
            queued + 2
        }
    }

    pub fn settling(&self) -> bool {
        self.pending.is_some()
    }

    pub fn verifying(&self) -> bool {
        self.pending.is_some() || self.window.is_some()
    }

    pub fn accept(&mut self, jpeg: &[u8]) -> bool {
        self.check_frame(jpeg).unwrap_or_else(|e| {
            self.reject(e);
            false
        })
    }

    pub fn reject(&mut self, error: io::Error) {
        let slot = self.slot.clone();
        self.fail(&mut slot.lock(), error);
    }

    // Validation itself never blocks on HID. Bulk callers must keep
    // submitting transfers during the rollback triggered by an error.
    pub fn check_frame(&mut self, jpeg: &[u8]) -> Result<bool> {
        // A broken timing may still produce well-framed JPEGs at a fraction
        // of the original throughput. Revert if sustained delivery collapses.
        if let Some((start, n)) = &mut self.window {
            if !matches_table(jpeg, &ORIGINAL) {
                tracing::warn!(
                    length = jpeg.len(),
                    eoi = jpeg.ends_with(&[255, 217]),
                    "Discarding invalid MS213x frame"
                );
                // A single interrupted transfer is not sufficient evidence of
                // unstable timing. Never publish it. Repeated damage, driver
                // errors and unexpected quantization still trigger rollback.
                if self.repair_eof && isolated_truncation(jpeg, self.since_truncation) {
                    self.since_truncation = 0;
                    return Ok(false);
                }
                return Err(io::Error::other("Invalid MS213x JPEG"));
            }
            self.since_truncation = self.since_truncation.saturating_add(1);
            *n += 1;
            if *n >= 24 {
                let slow = start.elapsed() > Duration::from_millis(750);
                *start = Instant::now();
                *n = 0;
                if slow {
                    return Err(io::Error::other("Capture throughput dropped"));
                }
            }
        }
        let Some(q) = &self.pending else {
            return Ok(true);
        };
        self.attempts += 1;
        if matches_table(jpeg, q) {
            self.consecutive += 1
        } else {
            self.consecutive = 0
        }
        if self.consecutive >= 2 {
            self.pending = None;
            if self.device.strategy == Strategy::HighSpeed && self.boosted {
                self.window = Some((Instant::now(), 0));
                self.since_truncation = 60;
            }
            let mut state = self.slot.lock();
            if state.revision == self.seen {
                state.applied = true;
            }
            return Ok(true);
        }
        if self.attempts >= 16 {
            return Err(io::Error::other("JPEG verification failed"));
        }
        Ok(false)
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        let slot = self.slot.clone();
        let mut state = slot.lock();
        state.running = false;
        state.applied = false;
        if let Err(e) = self.restore() {
            state.error = Some(e.to_string());
            tracing::warn!("Capture reset failed: {e}")
        }
    }
}

fn skip_budget(mode: Mode, buffers: usize) -> usize {
    let available = buffers.saturating_sub(1);
    match mode {
        Mode::Standard => 0,
        Mode::Enhanced => available.min(1),
        Mode::Extreme => available,
    }
}

// MS2131 HS sometimes sends a standalone EOF header immediately after
// a 512-byte-aligned last packet. uvcvideo includes it in bytesused.
// Never scan backwards or combine buffers to rescue an incomplete image.
pub(crate) fn appended_eof(jpeg: &[u8]) -> Option<&[u8]> {
    let (image, tail) = jpeg.split_at_checked(jpeg.len().checked_sub(12)?)?;
    (image.starts_with(&[0xff, 0xd8])
        && image.ends_with(&[0xff, 0xd9])
        && tail[0] == 12
        && matches!(tail[1], 0x8e | 0x8f)
        && tail[11] & 0xf8 == 0)
        .then_some(tail)
}

fn isolated_truncation(j: &[u8], valid_since: u8) -> bool {
    valid_since >= 60 && !j.ends_with(&[255, 217]) && has_table(j, &ORIGINAL)
}

fn matches_table(j: &[u8], q: &[u8; 128]) -> bool {
    j.ends_with(&[255, 217]) && has_table(j, q)
}

fn has_table(j: &[u8], q: &[u8; 128]) -> bool {
    j.len() >= 142
        && j.starts_with(&[255, 216, 255, 219, 0, 67, 0])
        && j[7..71] == q[..64]
        && j[71..76] == [255, 219, 0, 67, 1]
        && j[76..140] == q[64..]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transport_specific_modes_and_guards() {
        use Strategy::*;
        assert!(A7.eligible(Some(30), true));
        assert!(!A7.eligible(Some(50), true));
        assert!(HighSpeed.eligible(Some(50), true));
        for rate in [None, Some(30), Some(60)] {
            assert!(!HighSpeed.eligible(rate, true));
        }
        assert!(SuperSpeed.eligible(None, true));
        assert!(!SuperSpeed.eligible(None, false));
        for strategy in [HighSpeed, SuperSpeed] {
            let mut profile = Profile::default();
            assert!(strategy.validate(&profile).is_ok());
            profile.quality = 65;
            assert!(strategy.validate(&profile).is_err());
            profile.quality = 75;
            profile.edid = Some(test_edid());
            assert!(strategy.validate(&profile).is_err());
        }
        assert_eq!(skip_budget(Mode::Standard, 4), 0);
        assert_eq!(skip_budget(Mode::Enhanced, 4), 1);
        assert_eq!(skip_budget(Mode::Extreme, 4), 3);
        assert_eq!(skip_budget(Mode::Extreme, 1), 0);
    }

    #[tokio::test]
    async fn old_config_and_per_port_settings_survive_restart() {
        use crate::config::ConfigStore;
        use crate::db::DatabasePool;

        let dir = tempfile::tempdir().unwrap();
        let db = DatabasePool::new(&dir.path().join("capture.db"))
            .await
            .unwrap();
        db.init_schema().await.unwrap();
        let store = ConfigStore::new(db.clone_pool());
        store.load().await.unwrap();
        assert!(serde_json::to_value(&*store.get())
            .unwrap()
            .get("capture_profiles")
            .is_none());
        let key = "test-usb-port";
        let profile = Profile {
            performance: Mode::Enhanced,
            quality: 65,
            edid: Some(test_edid()),
        };
        store
            .update(|c| {
                c.capture_profiles.insert(key.into(), profile.clone());
            })
            .await
            .unwrap();
        let restarted = ConfigStore::new(db.clone_pool());
        restarted.load().await.unwrap();
        initialize(&restarted.get().capture_profiles);
        assert_eq!(slot(key).lock().profile, profile);
        assert_eq!(slot("other-test-port").lock().profile, Profile::default());
    }

    #[test]
    fn exact_eof_only() {
        let mut bytes = vec![
            255, 216, 1, 2, 255, 217, 12, 0x8f, 0xac, 0x9a, 0x15, 0x8b, 0x65, 0x91, 0x3b, 0x8b,
            0x2b, 6,
        ];
        assert_eq!(appended_eof(&bytes), Some(&bytes[6..]));
        bytes[7] = 0x8e;
        assert!(appended_eof(&bytes).is_some());
        for i in [0, 5, 6, 7, 17] {
            bytes[i] ^= 64;
            assert!(appended_eof(&bytes).is_none());
            bytes[i] ^= 64;
        }
        for i in 0..bytes.len() {
            assert!(appended_eof(&bytes[..i]).is_none());
        }
        bytes.push(0);
        assert!(appended_eof(&bytes).is_none());
    }

    #[test]
    fn profile_boundaries_and_table_transition() {
        assert_eq!(quantization(75), ORIGINAL);
        assert_eq!(quantization(35), COMPACT);
        let mut profile = Profile::default();
        for q in 0..=255 {
            profile.quality = q;
            assert_eq!(validate(&profile).is_ok(), (35..=85).contains(&q));
            assert!(quantization(q).iter().all(|v| *v > 0));
        }
        let mut frame = vec![255, 216, 255, 219, 0, 67, 0];
        frame.extend_from_slice(&ORIGINAL[..64]);
        frame.extend_from_slice(&[255, 219, 0, 67, 1]);
        frame.extend_from_slice(&ORIGINAL[64..]);
        frame.extend_from_slice(&[255, 217]);
        assert!(matches_table(&frame, &ORIGINAL));
        let mut truncated = frame.clone();
        truncated[141] = 0;
        assert!(!matches_table(&truncated, &ORIGINAL));
        assert!(isolated_truncation(&truncated, 60));
        assert!(!isolated_truncation(&truncated, 59));
        assert!(!isolated_truncation(&[], 60));
        truncated[20] ^= 1;
        assert!(!isolated_truncation(&truncated, 60));
        assert!(!matches_table(&frame[..100], &ORIGINAL));
        frame[76..140].copy_from_slice(&COMPACT[64..]);
        assert!(!matches_table(&frame, &ORIGINAL));
        assert!(!matches_table(&frame, &COMPACT));
    }
    fn test_edid() -> Vec<u8> {
        let mut edid = vec![0u8; 256];
        edid[1..7].fill(255);
        edid[18] = 1;
        edid[126] = 1;
        edid[127] = 4;
        edid[128] = 2;
        edid[255] = 254;
        edid
    }
    #[test]
    fn verify_both_edid_blocks_and_length() {
        let mut edid = test_edid();
        assert!(validate_edid(&edid).is_ok());
        for n in [0, 128, 255] {
            assert!(validate_edid(&edid[..n]).is_err())
        }
        for i in 0..256 {
            edid[i] ^= 1;
            assert!(validate_edid(&edid).is_err());
            edid[i] ^= 1;
        }
    }
}
