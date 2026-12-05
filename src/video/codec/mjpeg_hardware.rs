use crate::error::{AppError, Result};
use crate::video::format::Resolution;

#[cfg(all(target_os = "linux", feature = "rkmpp"))]
use super::mjpeg_rkmpp::MjpegRkmppDecoder;
#[cfg(target_os = "linux")]
use super::mjpeg_v4l2::{MjpegDmaFrame, MjpegV4l2Decoder};

pub(crate) struct HardwareMjpegDecoder {
    resolution: Resolution,
    backend: Backend,
}

enum Backend {
    #[cfg(all(target_os = "linux", feature = "rkmpp"))]
    Rkmpp(MjpegRkmppDecoder),
    #[cfg(target_os = "linux")]
    Amlogic(MjpegV4l2Decoder),
    #[cfg(not(target_os = "linux"))]
    Unsupported,
}

impl HardwareMjpegDecoder {
    pub(crate) fn new(resolution: Resolution) -> Result<Self> {
        if !resolution.is_valid()
            || !resolution.width.is_multiple_of(2)
            || !resolution.height.is_multiple_of(2)
        {
            return Err(AppError::VideoError(
                "Hardware MJPEG requires valid, even dimensions".into(),
            ));
        }

        #[cfg(target_os = "linux")]
        {
            use std::fs;
            let compatible = fs::read("/proc/device-tree/compatible")
                .or_else(|_| fs::read("/sys/firmware/devicetree/base/compatible"))
                .unwrap_or_default();
            let compatible = compatible.split(|byte| *byte == 0);

            #[cfg(feature = "rkmpp")]
            if compatible.clone().any(|id| id.starts_with(b"rockchip,"))
                || [
                    "/dev/mpp_service",
                    "/dev/mpp-service",
                    "/dev/vpu_service",
                    "/dev/vpu-service",
                ]
                .iter()
                .any(|path| std::path::Path::new(path).exists())
            {
                return Ok(Self {
                    resolution,
                    backend: Backend::Rkmpp(MjpegRkmppDecoder::new(resolution)?),
                });
            }

            if compatible.clone().any(|id| id.starts_with(b"amlogic,")) {
                return Ok(Self {
                    resolution,
                    backend: Backend::Amlogic(MjpegV4l2Decoder::new(resolution)?),
                });
            }
        }

        Err(AppError::VideoError(
            "No supported hardware MJPEG decoder on this platform".into(),
        ))
    }

    pub(crate) fn name(&self) -> &'static str {
        match &self.backend {
            #[cfg(all(target_os = "linux", feature = "rkmpp"))]
            Backend::Rkmpp(_) => "Rockchip MPP",
            #[cfg(target_os = "linux")]
            Backend::Amlogic(_) => "Amlogic V4L2 M2M",
            #[cfg(not(target_os = "linux"))]
            Backend::Unsupported => unreachable!(),
        }
    }

    fn validate_dimensions(&self, jpeg: &[u8]) -> Result<()> {
        let (width, height) = libyuv::mjpg_size(jpeg)
            .map_err(|err| AppError::VideoError(format!("Invalid MJPEG header: {err}")))?;
        if (width as u32, height as u32) != (self.resolution.width, self.resolution.height) {
            return Err(AppError::VideoError(format!(
                "MJPEG dimensions {width}x{height} do not match the configured dimensions"
            )));
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn dma_format(&self) -> Option<&v4l2r::Format> {
        match &self.backend {
            Backend::Amlogic(decoder) => decoder.dma_format(),
            #[cfg(feature = "rkmpp")]
            Backend::Rkmpp(_) => None,
        }
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn enable_dmabuf(&mut self) -> Result<()> {
        match &mut self.backend {
            Backend::Amlogic(decoder) => decoder.enable_dmabuf(),
            #[cfg(feature = "rkmpp")]
            Backend::Rkmpp(_) => Err(AppError::VideoError("No planar DMA-BUF decoder".into())),
        }
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn decode_dmabuf(&mut self, jpeg: &[u8]) -> Result<MjpegDmaFrame> {
        self.validate_dimensions(jpeg)?;
        match &mut self.backend {
            Backend::Amlogic(decoder) => decoder.decode_dmabuf(jpeg),
            #[cfg(feature = "rkmpp")]
            Backend::Rkmpp(_) => Err(AppError::VideoError("No planar DMA-BUF decoder".into())),
        }
    }

    pub(crate) fn decode_into(&mut self, jpeg: &[u8], nv12: &mut Vec<u8>) -> Result<()> {
        self.validate_dimensions(jpeg)?;
        match &mut self.backend {
            #[cfg(all(target_os = "linux", feature = "rkmpp"))]
            Backend::Rkmpp(decoder) => decoder.decode_into(jpeg, nv12),
            #[cfg(target_os = "linux")]
            Backend::Amlogic(decoder) => decoder.decode_into(jpeg, nv12),
            #[cfg(not(target_os = "linux"))]
            Backend::Unsupported => unreachable!(),
        }
    }
}
