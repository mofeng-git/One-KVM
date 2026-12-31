//! Screenshot options and JPEG downscaling owned by the MCP layer.
use rmcp::schemars::{self, JsonSchema};
use serde::Deserialize;

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScreenshotParams {
    /// Optional JPEG quality, 1 to 100. Without resizing, omitting it returns the native JPEG unchanged.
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

pub(super) struct ProcessedScreenshot {
    pub jpeg: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

pub(super) fn process(
    source: &[u8],
    params: &ScreenshotParams,
) -> Result<ProcessedScreenshot, String> {
    let header = turbojpeg::read_header(source).map_err(jpeg_error)?;
    let source_width = header.width;
    let source_height = header.height;
    let (target_width, target_height) =
        target_dimensions(source_width, source_height, params.max_width);
    if target_width == source_width && target_height == source_height && params.quality.is_none() {
        return Ok(ProcessedScreenshot {
            jpeg: source.to_vec(),
            width: source_width as u32,
            height: source_height as u32,
        });
    }

    let image = turbojpeg::decompress(source, turbojpeg::PixelFormat::RGB).map_err(jpeg_error)?;
    let image = image.as_deref();
    let row_bytes = source_width * 3;
    let mut rgb = Vec::with_capacity(row_bytes * source_height);
    for row in 0..source_height {
        let start = row * image.pitch;
        rgb.extend_from_slice(&image.pixels[start..start + row_bytes]);
    }
    let rgb = if target_width != source_width || target_height != source_height {
        resize_rgb_bilinear(
            &rgb,
            source_width,
            source_height,
            target_width,
            target_height,
        )
    } else {
        rgb
    };
    let output = turbojpeg::Image {
        pixels: rgb.as_slice(),
        width: target_width,
        height: target_height,
        pitch: target_width * 3,
        format: turbojpeg::PixelFormat::RGB,
    };
    let jpeg = turbojpeg::compress(
        output,
        params.quality.unwrap_or(80) as i32,
        turbojpeg::Subsamp::Sub2x2,
    )
    .map_err(jpeg_error)?
    .to_vec();
    Ok(ProcessedScreenshot {
        jpeg,
        width: target_width as u32,
        height: target_height as u32,
    })
}

fn jpeg_error(error: turbojpeg::Error) -> String {
    format!("Screenshot JPEG: {error}")
}

fn target_dimensions(width: usize, height: usize, max_width: Option<u32>) -> (usize, usize) {
    let Some(max_width) = max_width else {
        return (width, height);
    };
    let max_width = max_width as usize;
    if width <= max_width {
        return (width, height);
    }
    let target_width = max_width.max(1);
    let target_height =
        ((height as f64 * target_width as f64 / width as f64).round() as usize).clamp(1, height);
    (target_width, target_height)
}

fn resize_rgb_bilinear(
    source: &[u8],
    source_width: usize,
    source_height: usize,
    target_width: usize,
    target_height: usize,
) -> Vec<u8> {
    let mut output = vec![0u8; target_width * target_height * 3];
    let x_scale = source_width as f64 / target_width as f64;
    let y_scale = source_height as f64 / target_height as f64;
    for dy in 0..target_height {
        let sy = ((dy as f64 + 0.5) * y_scale - 0.5).clamp(0.0, (source_height - 1) as f64);
        let y0 = sy.floor() as usize;
        let y1 = (y0 + 1).min(source_height - 1);
        let fy = sy - y0 as f64;
        for dx in 0..target_width {
            let sx = ((dx as f64 + 0.5) * x_scale - 0.5).clamp(0.0, (source_width - 1) as f64);
            let x0 = sx.floor() as usize;
            let x1 = (x0 + 1).min(source_width - 1);
            let fx = sx - x0 as f64;
            let p00 = (y0 * source_width + x0) * 3;
            let p01 = (y0 * source_width + x1) * 3;
            let p10 = (y1 * source_width + x0) * 3;
            let p11 = (y1 * source_width + x1) * 3;
            let out = (dy * target_width + dx) * 3;
            for channel in 0..3 {
                let top =
                    source[p00 + channel] as f64 * (1.0 - fx) + source[p01 + channel] as f64 * fx;
                let bottom =
                    source[p10 + channel] as f64 * (1.0 - fx) + source[p11 + channel] as f64 * fx;
                output[out + channel] = (top * (1.0 - fy) + bottom * fy).round() as u8;
            }
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_jpeg(width: usize, height: usize) -> Vec<u8> {
        let mut pixels = vec![0u8; width * height * 3];
        for y in 0..height {
            for x in 0..width {
                let offset = (y * width + x) * 3;
                pixels[offset] = (x * 17) as u8;
                pixels[offset + 1] = (y * 23) as u8;
                pixels[offset + 2] = 96;
            }
        }
        let image = turbojpeg::Image {
            pixels: pixels.as_slice(),
            width,
            height,
            pitch: width * 3,
            format: turbojpeg::PixelFormat::RGB,
        };
        turbojpeg::compress(image, 90, turbojpeg::Subsamp::Sub2x2)
            .unwrap()
            .to_vec()
    }

    #[test]
    fn passthrough_keeps_original_jpeg_without_options() {
        let source = test_jpeg(16, 8);
        let processed = process(
            &source,
            &ScreenshotParams {
                quality: None,
                max_width: None,
            },
        )
        .unwrap();
        assert_eq!(processed.jpeg, source);
        assert_eq!((processed.width, processed.height), (16, 8));
    }

    #[test]
    fn max_width_preserves_aspect_ratio_and_never_upscales() {
        let source = test_jpeg(16, 8);
        let params = ScreenshotParams {
            quality: Some(70),
            max_width: Some(4),
        };
        params.validate().unwrap();
        let processed = process(&source, &params).unwrap();
        let header = turbojpeg::read_header(&processed.jpeg).unwrap();
        assert_eq!((header.width, header.height), (4, 2));
        assert_eq!((processed.width, processed.height), (4, 2));

        let larger = ScreenshotParams {
            quality: None,
            max_width: Some(100),
        };
        let processed = process(&source, &larger).unwrap();
        assert_eq!(processed.jpeg, source);
        assert_eq!((processed.width, processed.height), (16, 8));
    }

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
