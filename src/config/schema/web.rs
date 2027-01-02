use serde::{Deserialize, Serialize};
use typeshare::typeshare;

#[typeshare]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AuthConfig {
    pub session_timeout_secs: u32,
    pub single_user_allow_multiple_sessions: bool,
}

impl Default for AuthConfig {
    fn default() -> Self {
        Self {
            session_timeout_secs: 3600 * 24,
            single_user_allow_multiple_sessions: false,
        }
    }
}

pub(crate) const MIN_VIDEO_FPS: u32 = 1;
pub(crate) const MAX_VIDEO_FPS: u32 = 240;

pub(crate) fn round_video_fps(fps: f64) -> u32 {
    (fps.round() as u32).clamp(MIN_VIDEO_FPS, MAX_VIDEO_FPS)
}

pub(crate) fn validate_video_fps(fps: Option<u32>) -> crate::error::Result<()> {
    if fps.is_some_and(|fps| !(MIN_VIDEO_FPS..=MAX_VIDEO_FPS).contains(&fps)) {
        return Err(crate::error::AppError::BadRequest(format!(
            "Invalid fps: must be {MIN_VIDEO_FPS}-{MAX_VIDEO_FPS}"
        )));
    }
    Ok(())
}

#[typeshare]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct VideoConfig {
    pub device: Option<String>,
    pub format: Option<String>,
    pub width: u32,
    pub height: u32,
    /// Requested frame rate for configurable inputs (1–240 FPS, default 30).
    pub fps: u32,
    pub quality: u32,
    #[serde(default)]
    pub edid: String,
}

impl VideoConfig {
    pub(crate) fn capture_format(
        &self,
    ) -> (crate::video::PixelFormat, crate::video::format::Resolution) {
        use crate::video::format::{PixelFormat, Resolution};
        let format = self
            .format
            .as_deref()
            .and_then(|s| s.parse().ok())
            .unwrap_or(PixelFormat::Mjpeg);
        (format, Resolution::new(self.width, self.height))
    }

    /// Managed computers need a specific capture device, including on older configs.
    pub(crate) fn explicit_device(&self) -> Option<&str> {
        self.device
            .as_deref()
            .filter(|path| !path.trim().is_empty() && !path.trim().eq_ignore_ascii_case("auto"))
    }
}

impl Default for VideoConfig {
    fn default() -> Self {
        Self {
            device: None,
            format: None,
            width: 1920,
            height: 1080,
            fps: 30,
            quality: 80,
            edid: String::new(),
        }
    }
}

#[typeshare]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MsdConfig {
    pub enabled: bool,
    pub msd_dir: String,
    pub flash_inquiry_string: String,
    pub cdrom_inquiry_string: String,
}

pub const DEFAULT_FLASH_INQUIRY_STRING: &str = "One-KVM Virtual Flash";
pub const DEFAULT_CDROM_INQUIRY_STRING: &str = "One-KVM Virtual CD-ROM";
pub const MAX_INQUIRY_STRING_BYTES: usize = 28;

impl Default for MsdConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            msd_dir: String::new(),
            flash_inquiry_string: DEFAULT_FLASH_INQUIRY_STRING.to_string(),
            cdrom_inquiry_string: DEFAULT_CDROM_INQUIRY_STRING.to_string(),
        }
    }
}

impl MsdConfig {
    pub fn validate(&self) -> crate::error::Result<()> {
        Self::validate_inquiry_string("Flash", &self.flash_inquiry_string)?;
        Self::validate_inquiry_string("CD-ROM", &self.cdrom_inquiry_string)
    }

    pub fn validate_inquiry_string(kind: &str, value: &str) -> crate::error::Result<()> {
        let value = value.trim();
        if value.is_empty() {
            return Err(crate::error::AppError::BadRequest(format!(
                "MSD {kind} inquiry string cannot be empty"
            )));
        }
        if value.len() > MAX_INQUIRY_STRING_BYTES {
            return Err(crate::error::AppError::BadRequest(format!(
                "MSD {kind} inquiry string must be at most {MAX_INQUIRY_STRING_BYTES} bytes"
            )));
        }
        if !value.bytes().all(|byte| (0x20..=0x7e).contains(&byte)) {
            return Err(crate::error::AppError::BadRequest(format!(
                "MSD {kind} inquiry string must contain printable ASCII characters only"
            )));
        }
        Ok(())
    }

    pub fn msd_dir_path(&self) -> std::path::PathBuf {
        std::path::PathBuf::from(&self.msd_dir)
    }

    pub fn images_dir(&self) -> std::path::PathBuf {
        self.msd_dir_path().join("images")
    }

    pub fn ventoy_dir(&self) -> std::path::PathBuf {
        self.msd_dir_path().join("ventoy")
    }

    pub fn drive_path(&self) -> std::path::PathBuf {
        self.ventoy_dir().join("ventoy.img")
    }
}

#[typeshare]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioConfig {
    pub enabled: bool,
    pub device: String,
    pub quality: String,
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            device: String::new(),
            quality: "balanced".to_string(),
        }
    }
}

#[typeshare]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct WebConfig {
    pub http_port: u16,
    pub https_port: u16,
    pub bind_addresses: Vec<String>,
    pub bind_address: String,
    pub https_enabled: bool,
    pub ssl_cert_path: Option<String>,
    pub ssl_key_path: Option<String>,
}

impl Default for WebConfig {
    fn default() -> Self {
        Self {
            http_port: 8080,
            https_port: 8443,
            bind_addresses: Vec::new(),
            bind_address: "0.0.0.0".to_string(),
            https_enabled: false,
            ssl_cert_path: None,
            ssl_key_path: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn msd_inquiry_strings_default_and_validate() {
        assert!(MsdConfig::default().validate().is_ok());
        assert!(MsdConfig::validate_inquiry_string("Flash", "  Custom Drive  ").is_ok());
        assert!(MsdConfig::validate_inquiry_string("Flash", "").is_err());
        assert!(MsdConfig::validate_inquiry_string("Flash", &"x".repeat(29)).is_err());
        assert!(MsdConfig::validate_inquiry_string("CD-ROM", "虚拟光驱").is_err());
        assert!(MsdConfig::validate_inquiry_string("CD-ROM", "bad\tname").is_err());
    }
}

/// Per physical USB port. The main video format remains in VideoConfig.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapturePerformance {
    #[default]
    Standard,
    Enhanced,
    Extreme,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaptureProfile {
    pub performance: CapturePerformance,
    pub quality: u8,
}

impl Default for CaptureProfile {
    fn default() -> Self {
        Self {
            performance: CapturePerformance::Standard,
            quality: 75,
        }
    }
}
