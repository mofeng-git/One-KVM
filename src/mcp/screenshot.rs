//! MCP screenshot parameters.
use rmcp::schemars::{self, JsonSchema};
use serde::Deserialize;

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScreenshotParams {
    /// JPEG quality (1-100). Defaults to 80 when encoding, otherwise passes through native JPEG.
    #[serde(default)]
    pub quality: Option<u8>,
    /// Optional maximum output width in pixels; preserves aspect ratio and never upscales.
    #[serde(default)]
    pub max_width: Option<u32>,
}

impl ScreenshotParams {
    pub(super) fn validate(&self) -> Result<(), String> {
        if self
            .quality
            .is_some_and(|quality| !(1..=100).contains(&quality))
        {
            return Err("quality must be between 1 and 100".into());
        }
        if self
            .max_width
            .is_some_and(|width| !(1..=8192).contains(&width))
        {
            return Err("max_width must be between 1 and 8192".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validates_quality_and_max_width_bounds() {
        let base = ScreenshotParams {
            quality: None,
            max_width: None,
        };
        assert!(base.validate().is_ok());
        assert!(ScreenshotParams {
            quality: Some(0),
            ..base.clone()
        }
        .validate()
        .is_err());
        assert!(ScreenshotParams {
            max_width: Some(0),
            ..base.clone()
        }
        .validate()
        .is_err());
        assert!(ScreenshotParams {
            max_width: Some(8193),
            ..base
        }
        .validate()
        .is_err());
    }
}
