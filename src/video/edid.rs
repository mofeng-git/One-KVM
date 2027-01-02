//! 运行时 EDID 切换。
//!
//! 支持两类采集后端：
//! - RK628：内核补丁 0009 提供 `/sys/bus/i2c/devices/1-0050/rk628_edid`，写入后
//!   驱动会把 HPD 拉低 2 秒再拉起。
//! - RK3588 原生 HDMI RX（`rk_hdmirx`）：通过 video 节点的
//!   `VIDIOC_G_EDID` / `VIDIOC_S_EDID`（最多 2 block = 256 字节）读写；驱动在
//!   `s_edid` 中自行拉低 HPD 并延迟 1 秒重新 hotplug。空 EDID 表示恢复驱动
//!   内置 EDID（写 sysfs `edid=2`，即 600M / 4K60 内置档）。
use std::fs::{self, File, OpenOptions};
use std::os::fd::AsRawFd;
use std::path::Path;

const RK628_SYSFS: &str = "/sys/bus/i2c/devices/1-0050/rk628_edid";
const RK_HDMIRX_SYSFS_EDID: &str = "/sys/class/hdmirx/hdmirx/edid";
/// rk_hdmirx 驱动 `hdmirx_write_edid` 支持的最大 block 数（2 * 128 = 256 字节）。
const HDMIRX_MAX_BLOCKS: usize = 2;
const EDID_BLOCK_SIZE: usize = 128;

/// `struct v4l2_edid`（linux/v4l2-common.h）。v4l2r 的 bindings 尚未导出该结构。
#[repr(C)]
#[derive(Clone, Copy)]
struct V4l2Edid {
    pad: u32,
    start_block: u32,
    blocks: u32,
    reserved: [u32; 5],
    edid: *mut u8,
}

// VIDIOC_G_EDID / VIDIOC_S_EDID 均为 _IOWR('V', 40/41, struct v4l2_edid)。
nix::ioctl_readwrite!(vidioc_g_edid, b'V', 40, V4l2Edid);
nix::ioctl_readwrite!(vidioc_s_edid, b'V', 41, V4l2Edid);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EdidBackend {
    Rk628Sysfs,
    RkHdmirxV4l2,
}

/// RK628 sysfs EDID 节点是否存在（兼容旧调用/兜底）。
pub fn rk628_available() -> bool {
    Path::new(RK628_SYSFS).exists()
}

fn backend_for(video_path: &Path, bridge_kind: Option<&str>) -> Option<EdidBackend> {
    match bridge_kind {
        Some(kind) if kind.eq_ignore_ascii_case("rk628") => {
            rk628_available().then_some(EdidBackend::Rk628Sysfs)
        }
        Some(kind) if kind.eq_ignore_ascii_case("rkhdmirx") => {
            hdmirx_supported(video_path).then_some(EdidBackend::RkHdmirxV4l2)
        }
        _ => None,
    }
}

/// 前端/接口用：指定采集设备是否支持 EDID 注入（硬件类型匹配且驱动能力可用）。
pub fn supported_for_device(video_path: &Path, bridge_kind: Option<&str>) -> bool {
    backend_for(video_path, bridge_kind).is_some()
}

/// 当前 EDID（256 字节 hex），读不到返回 None。
pub fn current_for_device(video_path: &Path, bridge_kind: Option<&str>) -> Option<String> {
    match backend_for(video_path, bridge_kind)? {
        EdidBackend::Rk628Sysfs => fs::read_to_string(RK628_SYSFS)
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        EdidBackend::RkHdmirxV4l2 => hdmirx_read_edid(video_path).ok().flatten(),
    }
}

/// 校验并归一化：空串表示恢复驱动内置 EDID；否则必须是 512 个 hex 字符、
/// 每 128 字节块校验和为 0。
pub fn normalize(edid: &str) -> Result<String, String> {
    if edid.is_empty() {
        return Ok(String::new());
    }
    let t: String = edid.chars().filter(|c| !c.is_whitespace()).collect();
    if t.len() != 512 {
        return Err(format!(
            "需要 512 个十六进制字符（256 字节 EDID），当前 {}",
            t.len()
        ));
    }
    validate_bytes(&decode_hex(&t)?)?;
    Ok(t.to_ascii_lowercase())
}

pub(crate) fn validate_bytes(bytes: &[u8]) -> Result<(), String> {
    if bytes.len() != 256 || bytes[..8] != [0, 255, 255, 255, 255, 255, 255, 0] || bytes[126] != 1 {
        return Err("Expected a 256-byte EDID with one extension".into());
    }
    for (i, block) in bytes.chunks(128).enumerate() {
        if block.iter().map(|b| *b as u32).sum::<u32>() % 256 != 0 {
            return Err(format!("EDID 第 {} 块校验和错误", i));
        }
    }
    Ok(())
}

/// 应用 EDID 到指定采集设备。空串恢复驱动内置 EDID。
pub fn apply_for_device(
    video_path: &Path,
    bridge_kind: Option<&str>,
    edid: &str,
) -> Result<(), String> {
    let normalized = normalize(edid)?;
    let backend = backend_for(video_path, bridge_kind).ok_or_else(|| {
        format!(
            "设备 {} ({}) 不支持 EDID 写入",
            video_path.display(),
            bridge_kind.unwrap_or("unknown")
        )
    })?;
    match backend {
        EdidBackend::Rk628Sysfs => apply_rk628(&normalized),
        EdidBackend::RkHdmirxV4l2 => apply_hdmirx(video_path, &normalized),
    }
}

fn apply_rk628(normalized: &str) -> Result<(), String> {
    let payload = if normalized.is_empty() {
        "default"
    } else {
        normalized
    };
    fs::write(RK628_SYSFS, payload).map_err(|error| format!("写入 {RK628_SYSFS} 失败: {error}"))
}

fn apply_hdmirx(video_path: &Path, normalized: &str) -> Result<(), String> {
    if normalized.is_empty() {
        // 驱动 sysfs 只接受 1=340M / 2=600M 内置 EDID；2 为 4K60 内置档。
        return fs::write(RK_HDMIRX_SYSFS_EDID, "2")
            .map_err(|error| format!("写入 {RK_HDMIRX_SYSFS_EDID} 失败: {error}"));
    }
    let mut bytes = decode_hex(normalized)?;
    let blocks = bytes.len() / EDID_BLOCK_SIZE;
    if blocks == 0 || blocks > HDMIRX_MAX_BLOCKS {
        return Err(format!(
            "rk_hdmirx 仅支持 1~{HDMIRX_MAX_BLOCKS} 个 EDID block，当前 {blocks}"
        ));
    }
    let file = open_video_device(video_path)?;
    let mut request = V4l2Edid {
        pad: 0,
        start_block: 0,
        blocks: blocks as u32,
        reserved: [0; 5],
        edid: bytes.as_mut_ptr(),
    };
    // SAFETY: `request` 符合 v4l2_edid UAPI；`edid` 指向的缓冲区在 ioctl 期间有效。
    match unsafe { vidioc_s_edid(file.as_raw_fd(), &mut request) } {
        Ok(_) => Ok(()),
        Err(error) => Err(format!(
            "VIDIOC_S_EDID {} 失败: {}",
            video_path.display(),
            error
        )),
    }
}

fn hdmirx_probe_blocks(video_path: &Path) -> Result<u32, String> {
    let file = open_video_device(video_path)?;
    let mut request = V4l2Edid {
        pad: 0,
        start_block: 0,
        blocks: 0,
        reserved: [0; 5],
        edid: std::ptr::null_mut(),
    };
    // SAFETY: blocks=0 时驱动只返回已写入的 block 数，不解引用 edid 指针。
    match unsafe { vidioc_g_edid(file.as_raw_fd(), &mut request) } {
        Ok(_) => Ok(request.blocks),
        Err(error) => Err(format!(
            "VIDIOC_G_EDID {} 失败: {}",
            video_path.display(),
            error
        )),
    }
}

fn hdmirx_supported(video_path: &Path) -> bool {
    hdmirx_probe_blocks(video_path).is_ok()
}

fn hdmirx_read_edid(video_path: &Path) -> Result<Option<String>, String> {
    let blocks = hdmirx_probe_blocks(video_path)? as usize;
    if blocks == 0 {
        return Ok(None);
    }
    let blocks = blocks.min(HDMIRX_MAX_BLOCKS);
    let mut bytes = vec![0u8; blocks * EDID_BLOCK_SIZE];
    let file = open_video_device(video_path)?;
    let mut request = V4l2Edid {
        pad: 0,
        start_block: 0,
        blocks: blocks as u32,
        reserved: [0; 5],
        edid: bytes.as_mut_ptr(),
    };
    // SAFETY: `bytes` 足够容纳 blocks*128 字节，且在 ioctl 期间保持有效。
    match unsafe { vidioc_g_edid(file.as_raw_fd(), &mut request) } {
        Ok(_) => {
            let len = (request.blocks as usize).min(blocks) * EDID_BLOCK_SIZE;
            bytes.truncate(len);
            Ok(Some(encode_hex(&bytes)))
        }
        Err(error) => Err(format!(
            "VIDIOC_G_EDID {} 失败: {}",
            video_path.display(),
            error
        )),
    }
}

fn open_video_device(video_path: &Path) -> Result<File, String> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .open(video_path)
        .map_err(|error| format!("打开 {} 失败: {error}", video_path.display()))
}

pub(crate) fn encode_hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut hex = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(hex, "{byte:02x}").unwrap();
    }
    hex
}

pub(crate) fn decode_hex(hex: &str) -> Result<Vec<u8>, String> {
    if hex.len() % 2 != 0 {
        return Err("EDID hex 长度必须为偶数".to_string());
    }
    let digit = |b: u8| (b as char).to_digit(16).ok_or("EDID 含非十六进制字符");
    hex.as_bytes()
        .chunks_exact(2)
        .map(|pair| Ok(((digit(pair[0])? << 4) | digit(pair[1])?) as u8))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v4l2_edid_struct_layout() {
        assert_eq!(
            std::mem::size_of::<V4l2Edid>(),
            32 + std::mem::size_of::<*mut u8>()
        );
        assert_eq!(
            std::mem::align_of::<V4l2Edid>(),
            std::mem::align_of::<*mut u8>()
        );
    }

    fn valid_edid() -> [u8; 256] {
        let mut bytes = [0u8; 256];
        bytes[1..7].fill(255);
        bytes[126] = 1;
        bytes[127] = 5;
        bytes
    }

    #[test]
    fn normalize_accepts_valid_256_byte_edid() {
        let hex = encode_hex(&valid_edid());
        assert_eq!(
            normalize(&format!(" {}\n", hex.to_uppercase())).unwrap(),
            hex
        );
        assert_eq!(normalize("").unwrap(), "");
        assert!(normalize("  ").is_err());
    }

    #[test]
    fn normalize_rejects_bad_checksum() {
        let bytes = valid_edid();
        assert!(validate_bytes(&bytes).is_ok());
        for offset in [20, 180] {
            let mut invalid = bytes;
            invalid[offset] ^= 1;
            assert!(validate_bytes(&invalid).is_err());
        }
    }

    #[test]
    fn invalid_header_and_extension_count_are_rejected_even_with_valid_checksums() {
        assert!(normalize(&"00".repeat(256)).is_err());
        let mut bytes = [0u8; 256];
        bytes[1..7].fill(255);
        bytes[127] = 6;
        assert!(validate_bytes(&bytes).is_err());
        assert!(decode_hex("a中").is_err());
        assert!(decode_hex("+1").is_err());
    }

    #[test]
    fn unsupported_bridge_kind_has_no_backend() {
        assert!(!supported_for_device(
            Path::new("/dev/video0"),
            Some("tc358743")
        ));
        assert!(!supported_for_device(Path::new("/dev/video0"), None));
    }
}
