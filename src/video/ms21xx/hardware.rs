//! Only XDATA feature reports. No EEPROM commands or caller-supplied addresses.
use super::{quantization, Strategy};
use crate::config::CapturePerformance;
use std::{
    fs::{self, File},
    io::{self, Result},
    os::fd::AsRawFd,
    path::{Path, PathBuf},
    time::Duration,
};

fn invalid(reason: &str) -> io::Error {
    io::Error::other(reason)
}

pub(super) struct Device {
    pub key: String,
    pub model: &'static str,
    pub strategy: Strategy,
    usb: PathBuf,
}

impl Device {
    fn identify(vid: &str, pid: &str, speed: &str, usb: &Path) -> Option<Self> {
        let model = match (vid, pid) {
            ("534d", "2109") => "MS2109",
            ("345f" | "534d", "2130") => "MS2130",
            ("345f", "2131") => "MS2131",
            _ => return None,
        };
        // sysfs speed is the negotiated link in Mbit/s, even behind a hub.
        let strategy = match (model, speed) {
            ("MS2109", "480") => Strategy::A7,
            ("MS2109", _) => return None,
            (_, "480") => Strategy::HighSpeed,
            (_, "5000" | "10000" | "20000") => Strategy::SuperSpeed,
            _ => return None,
        };
        let port = usb.to_str()?;
        let key = match strategy {
            Strategy::A7 => port.to_owned(),
            _ => format!("{port}/{model}/usb{}", strategy.usb_version()),
        };
        Some(Self {
            model,
            strategy,
            key,
            usb: usb.to_owned(),
        })
    }

    fn from_usb(usb: &Path) -> Option<Self> {
        let attr = |name: &str| fs::read_to_string(usb.join(name)).ok();
        Self::identify(
            attr("idVendor")?.trim(),
            attr("idProduct")?.trim(),
            attr("speed")?.trim(),
            usb,
        )
    }

    pub fn find(video: &Path) -> Option<Self> {
        let video = video.canonicalize().ok()?;
        let name = video.file_name()?.to_str()?;
        if video.parent()? != Path::new("/dev")
            || name.strip_prefix("video")?.parse::<u32>().is_err()
        {
            return None;
        }
        let interface = Path::new("/sys/class/video4linux")
            .join(name)
            .join("device")
            .canonicalize()
            .ok()?;
        Self::from_usb(interface.parent()?)
    }

    pub fn verified_ms2131(&self) -> bool {
        self.model == "MS2131"
            && self.strategy == Strategy::HighSpeed
            && fs::read_to_string(self.usb.join("bcdDevice")).is_ok_and(|v| v.trim() == "2100")
    }

    fn hid_node(&self) -> Option<PathBuf> {
        let usb = self.usb.as_path();
        let mut nodes = fs::read_dir("/sys/class/hidraw")
            .ok()?
            .flatten()
            .filter_map(|entry| {
                let path = entry.path().join("device").canonicalize().ok()?;
                if path.parent()?.parent()? != usb {
                    return None;
                }
                Some(Path::new("/dev").join(entry.file_name()))
            });
        let node = nodes.next()?;
        if nodes.next().is_some() {
            return None;
        }
        Some(node)
    }

    fn supports_tuning(&self) -> bool {
        self.strategy != Strategy::SuperSpeed && matches!(self.model, "MS2109" | "MS2131")
    }

    pub fn can_tune(&self) -> bool {
        self.supports_tuning() && self.open().is_ok()
    }

    pub fn open(&self) -> Result<Card> {
        if self.strategy == Strategy::SuperSpeed {
            return Err(invalid("SuperSpeed tuning does not use HID"));
        }
        self.open_hid()
    }

    pub fn edid_session(&self) -> Result<String> {
        // devnum changes when a different card is plugged into the same port.
        let boot = fs::read_to_string("/proc/sys/kernel/random/boot_id")?;
        let number = fs::read_to_string(self.usb.join("devnum"))?;
        Ok(format!("{}:{}", boot.trim(), number.trim()))
    }

    fn supports_edid(&self) -> bool {
        self.strategy == Strategy::A7
            || fs::read_to_string(self.usb.join("bcdDevice"))
                .is_ok_and(|rev| matches!(rev.trim(), "2100" | "3100"))
    }

    pub fn open_edid(&self) -> Result<Card> {
        if !self.supports_edid() {
            return Err(invalid("Unsupported MS213x revision"));
        }
        self.open_hid()
    }

    // Both capabilities use the same HID node and firmware signature.
    pub fn probe_hid(&self) -> (bool, bool) {
        let tuning = self.supports_tuning();
        let edid = self.supports_edid() && self.edid_session().is_ok();
        if (tuning || edid) && self.open_hid().is_ok() {
            (tuning, edid)
        } else {
            (false, false)
        }
    }

    fn open_hid(&self) -> Result<Card> {
        use std::os::unix::{fs::MetadataExt, fs::OpenOptionsExt};
        let fd = File::options()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(
                self.hid_node()
                    .ok_or_else(|| invalid("Capture HID unavailable"))?,
            )?;
        let dev = fd.metadata()?.rdev();
        let sysfs = PathBuf::from(format!(
            "/sys/dev/char/{}:{}/device",
            libc::major(dev),
            libc::minor(dev)
        ))
        .canonicalize()?;
        if sysfs.parent().and_then(Path::parent) != Some(self.usb.as_path())
            || Self::from_usb(&self.usb).is_none_or(|current| current.key != self.key)
        {
            return Err(invalid("Capture device changed"));
        }
        let card = Card(fd, self.strategy, self.verified_ms2131());
        if self.strategy == Strategy::SuperSpeed {
            card.expect(0xf000, &[0xff, 0xff, 0xff, 0x00])?;
            return Ok(card);
        }
        if self.strategy == Strategy::HighSpeed {
            card.expect(0xf000, &[0xff, 0xff, 0xff, 0xfc])?;
            return Ok(card);
        }
        card.expect(0xf800, &[0xa7, 0x10, 0x9a])?;
        // Verify the factory A7 firmware signature before writing timing registers.
        card.expect(
            0xd120,
            &[0x7b, 0xff, 0x7a, 0xcd, 0x79, 0x52, 0x02, 0xcc, 0x10],
        )?;
        Ok(card)
    }
}

// The third field permits PLL writes only on the tested USB 2.0 revision.
pub(super) struct Card(File, Strategy, bool);
impl Card {
    fn report(&self, nr: u32, buf: &mut [u8; 9]) -> Result<()> {
        // SAFETY: HIDIOCSFEATURE/HIDIOCGFEATURE use a nine-byte, in/out report.
        let n = unsafe {
            libc::ioctl(
                self.0.as_raw_fd(),
                libc::_IOWR::<[u8; 9]>(b'H' as u32, nr),
                buf.as_mut_ptr(),
            )
        };
        if n < 0 {
            return Err(io::Error::last_os_error());
        }
        if n != 9 {
            return Err(invalid("Short capture HID report"));
        }
        Ok(())
    }
    fn read(&self, a: u16) -> Result<u8> {
        let [h, l] = a.to_be_bytes();
        let mut req = [0, 0xb5, h, l, 0, 0, 0, 0, 0];
        self.report(6, &mut req)?;
        let mut reply = [0; 9];
        self.report(7, &mut reply)?;
        if req[..4] != reply[..4] {
            return Err(invalid("Unexpected capture HID reply"));
        }
        Ok(reply[4])
    }
    fn write(&self, a: u16, v: u8) -> Result<()> {
        let [h, l] = a.to_be_bytes();
        self.report(6, &mut [0, 0xb6, h, l, v, 0, 0, 0, 0])
    }
    fn expect(&self, a: u16, values: &[u8]) -> Result<()> {
        for (i, v) in values.iter().enumerate() {
            if self.read(a + i as u16)? != *v {
                return Err(invalid(&format!(
                    "Capture register mismatch at {:04x}",
                    a + i as u16
                )));
            }
        }
        Ok(())
    }
    // Only the volatile DDC window is writable. The MS213x flash EDID
    // address is unrelated to this XDATA window. No firmware commands.
    pub fn edid(&self, change: Option<(&[u8], &[u8])>) -> Result<Vec<u8>> {
        let (gate, bit, base) = match self.1 {
            Strategy::A7 => (0xf819, 1, 0xfb00),
            Strategy::HighSpeed | Strategy::SuperSpeed => (0xf062, 0x80, 0xf900),
        };
        let old = self.read(gate)?;
        if old & bit != 0 {
            return Err(invalid("EDID RAM busy"));
        }
        let result = (|| {
            self.write(gate, old | bit)?;
            self.expect(gate, &[old | bit])?;
            let before: Vec<u8> = (0..256)
                .map(|i| self.read(base + i))
                .collect::<Result<_>>()?;
            crate::video::edid::validate_bytes(&before).map_err(io::Error::other)?;
            let Some((expected, next)) = change else {
                return Ok(before);
            };
            if before != expected {
                return Err(invalid("Device EDID changed. Refresh before applying."));
            }
            crate::video::edid::validate_bytes(next).map_err(io::Error::other)?;
            let replace = |data: &[u8]| {
                for (i, (&a, &b)) in before.iter().zip(next).enumerate() {
                    if a != b {
                        self.write(base + i as u16, data[i])?;
                    }
                }
                self.expect(base, data)
            };
            if let Err(e) = replace(next) {
                replace(&before).map_err(|_| invalid("EDID rollback failed. Reconnect USB."))?;
                return Err(e);
            }
            Ok(next.to_vec())
        })();
        let release = || {
            self.write(gate, old)
                .and_then(|_| self.expect(gate, &[old]))
        };
        release()
            .or_else(|_| release())
            .map_err(|_| invalid("EDID gate restore failed. Reconnect USB."))?;
        result
    }

    fn latch(&self) -> Result<()> {
        self.write(0xfd00, 1)?;
        std::thread::sleep(Duration::from_millis(80));
        self.expect(0xfd00, &[0])
    }
    fn window(&self, shift: u8) -> Result<()> {
        for base in [0xfd12, 0xfd1e, 0xfd2a] {
            self.write(base, 41 - shift)?;
            self.write(base + 2, 97 - shift)?;
        }
        Ok(())
    }
    pub fn standard_timing(&self) -> Result<()> {
        if self.1 == Strategy::HighSpeed {
            if self.2 {
                self.expect(0xd145, &[2, 1, 32, 80])?;
                // F821 is not a stable mode identifier on 21.00. Verify
                // the scaler window and active dimensions below instead.
                self.expect(0xd149, &[0, 0, 0])?;
                self.pll_locked()?;
            }
            self.expect(0xf006, &[3, 3])?;
            self.expect(0xf621, &[0x0c, 0x55, 8, 0x65, 4, 44, 0, 5, 0])?;
            self.expect(0xf62e, &[96, 0, 224, 7, 20, 0, 76, 4])?;
            return self.expect(0xf660, &[128, 7, 56, 4]);
        }
        self.expect(0xf806, &[32, 5])?;
        self.expect(0xf817, &[10])?;
        self.expect(0xf840, &[0])?;
        self.expect(0xfd02, &[66, 9, 101, 4])?;
        self.expect(0xc6af, &[7, 128, 4, 56])?;
        for base in [0xfd12, 0xfd1e, 0xfd2a] {
            self.expect(base, &[41, 0, 97, 4])?
        }
        Ok(())
    }
    pub fn timing(&self, mode: CapturePerformance) -> Result<()> {
        if self.1 == Strategy::HighSpeed {
            return self.ms213x_timing(mode);
        }
        match mode {
            CapturePerformance::Standard => {
                self.write(0xf807, 5)?;
                self.write(0xfd04, 101)?;
                self.write(0xfd02, 66)?;
                self.window(0)?;
                self.write(0xf840, 0)?;
                self.write(0xf817, 10)?;
                self.latch()?;
                self.standard_timing()
            }
            _ => {
                self.write(0xf817, 2)?;
                self.write(0xf840, 1)?;
                if mode == CapturePerformance::Extreme {
                    self.window(24)?
                }
                self.latch()?;
                self.expect(0xf817, &[2])?;
                self.expect(0xf840, &[1])?;
                if mode == CapturePerformance::Extreme {
                    for base in [0xfd12, 0xfd1e, 0xfd2a] {
                        self.expect(base, &[17, 0, 73, 4])?
                    }
                    self.write(0xfd04, 75)?;
                    self.write(0xfd02, 1)?;
                    self.expect(0xfd02, &[1, 9, 75, 4])?;
                }
                self.write(0xf807, 4)?;
                self.expect(0xf807, &[4])
            }
        }
    }
    fn pll_locked(&self) -> Result<()> {
        if self.read(0xd156)? & 1 == 0 {
            return Err(invalid("Video PLL did not lock"));
        }
        Ok(())
    }

    // E160 counts 24 MHz ticks per HDMI input frame. Reject torn reads,
    // disconnected inputs and other rates before touching the PLL.
    fn input_period(&self) -> Result<u32> {
        self.expect(0xe150, &[128, 7])?;
        self.expect(0xe14e, &[0x98, 0x08])?;
        let sample = || -> Result<u32> {
            Ok(u32::from_le_bytes([
                self.read(0xe160)?,
                self.read(0xe161)?,
                self.read(0xe162)?,
                self.read(0xe163)?,
            ]))
        };
        let first = sample()?;
        std::thread::sleep(Duration::from_millis(20));
        let second = sample()?;
        if first.abs_diff(second) > 32 {
            return Err(invalid("Unstable HDMI input clock"));
        }
        Ok(second)
    }

    fn set_pll(&self, mul: u8) -> Result<()> {
        // Slow the output clock before switching VPLL. Always attempt to
        // restore the factory multiplier and divider on a failed transition.
        let program = |value| -> Result<()> {
            self.write(0xd148, value)?;
            self.write(0xd150, 1)?;
            std::thread::sleep(Duration::from_millis(3));
            self.pll_locked()?;
            self.expect(0xd148, &[value])
        };
        self.write(0xf006, 0xf0)?;
        let result = program(mul);
        if result.is_err() {
            let _ = program(80);
        }
        self.write(0xf006, 3)?;
        result?;
        std::thread::sleep(Duration::from_millis(70));
        Ok(())
    }

    fn ms213x_timing(&self, mode: CapturePerformance) -> Result<()> {
        let period = if self.2 && mode == CapturePerformance::Extreme {
            Some(self.input_period()?)
        } else {
            None
        };
        let (divider, total, lines, mul) = high_speed_timing(mode, self.2, period)?;
        self.write(0xf006, 3)?;
        self.expect(0xf006, &[3])?;
        if self.2 {
            std::thread::sleep(Duration::from_millis(22));
            if self.read(0xd148)? != mul || self.pll_locked().is_err() {
                self.set_pll(mul)?;
            }
        }
        let [lo, hi] = total.to_le_bytes();
        let [vlo, vhi] = lines.to_le_bytes();
        self.write(0xf622, lo)?;
        self.write(0xf623, hi)?;
        if self.2 {
            self.write(0xf624, vlo)?;
        }
        self.expect(0xf622, &[lo, hi, vlo, vhi])?;
        self.write(0xf620, 1)?;
        for _ in 0..12 {
            std::thread::sleep(Duration::from_millis(10));
            if self.read(0xf620)? == 0 {
                self.expect(0xf622, &[lo, hi, vlo, vhi])?;
                if divider == 2 {
                    self.write(0xf006, 2)?;
                }
                if self.2 {
                    self.expect(0xd148, &[mul])?;
                    self.pll_locked()?;
                }
                return self.expect(0xf006, &[divider, 3]);
            }
        }
        Err(invalid("Capture timing latch timed out"))
    }

    pub fn quality(&self, q: u8) -> Result<()> {
        if self.1 != Strategy::A7 {
            return Err(invalid("Quality unsupported"));
        }
        self.write(0xf526, 0)?;
        for v in quantization(q) {
            self.write(0xf527, v)?
        }
        Ok(())
    }
}

// Output divider, horizontal and vertical totals, VPLL multiplier.
// Keep the original presets on MS2130 and unverified MS2131 revisions.
fn high_speed_timing(
    mode: CapturePerformance,
    verified: bool,
    ticks: Option<u32>,
) -> Result<(u8, u16, u16, u8)> {
    use CapturePerformance::*;
    Ok(match (mode, verified) {
        (Standard, _) => (3, 2133, 1125, 80),
        (Enhanced, false) => (3, 2050, 1125, 80),
        (Extreme, false) => (2, 2586, 1125, 80),
        // 2586 left little margin on moving, ~348 kB frames at the stock PLL.
        (Enhanced, true) => (2, 2634, 1125, 80),
        (Extreme, true) => match ticks {
            Some(400_300..=400_500) => (2, 2356, 1133, 96),
            Some(399_900..=400_100) => (2, 2362, 1129, 96),
            _ => {
                return Err(invalid(
                    "Extreme mode requires stable 1080p59.94/60 HDMI input",
                ))
            }
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn negotiated_speed_and_model_isolate_profiles() {
        let port = Path::new("/sys/test/1-1");
        let identify = |vid, pid, speed| Device::identify(vid, pid, speed, port);
        let a7 = identify("534d", "2109", "480").unwrap();
        assert_eq!(a7.key, port.to_str().unwrap());
        let mut keys = std::collections::HashSet::from([a7.key]);
        for pid in ["2130", "2131"] {
            let high = identify("345f", pid, "480").unwrap();
            let superspeed = identify("345f", pid, "5000").unwrap();
            assert_eq!(high.strategy, Strategy::HighSpeed);
            assert_eq!(superspeed.strategy, Strategy::SuperSpeed);
            assert!(!superspeed.can_tune());
            assert!(superspeed.open().is_err());
            assert!(keys.insert(high.key));
            assert!(keys.insert(superspeed.key));
            for speed in ["", "12", "unknown", "0"] {
                assert!(identify("345f", pid, speed).is_none());
            }
        }
        assert!(identify("534d", "2130", "5000").is_some());
        assert!(identify("345f", "2133", "480").is_none());
        assert!(identify("534d", "2109", "5000").is_none());
    }
    #[test]
    fn high_speed_presets_keep_the_full_window() {
        use CapturePerformance::*;
        for verified in [false, true] {
            let mut previous = 0.;
            for mode in [Standard, Enhanced, Extreme] {
                let (div, total, lines, mul) =
                    high_speed_timing(mode, verified, Some(400400)).unwrap();
                assert!(total > 2016 && lines >= 1125);
                assert_eq!(mul == 96, verified && mode == Extreme);
                let rate = 480e6 / (div + 1) as f64 / total as f64 / lines as f64;
                assert!(rate > previous && rate < 60.1);
                previous = rate;
            }
        }
        for invalid in [None, Some(0), Some(400200), Some(480000)] {
            assert!(high_speed_timing(Extreme, true, invalid).is_err());
        }
        for ticks in [400000, 400400, 400401] {
            let (_, h, v, _) = high_speed_timing(Extreme, true, Some(ticks)).unwrap();
            assert!((160e6 / h as f64 / v as f64 - 24e6 / ticks as f64).abs() < 0.005);
        }
    }
}
