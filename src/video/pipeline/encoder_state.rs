use crate::error::{AppError, Result};
use crate::video::codec::convert::{MjpegToNv12Decoder, Nv12Converter, PixelConverter};
use crate::video::codec::h264::{H264Config, H264Encoder, H264InputFormat};
use crate::video::codec::h265::{H265Config, H265Encoder, H265InputFormat};
use crate::video::codec::registry::{EncoderBackend, EncoderRegistry, VideoEncoderType};
use crate::video::codec::traits::EncoderConfig;
use crate::video::codec::vp8::{VP8Config, VP8Encoder};
use crate::video::codec::vp9::{VP9Config, VP9Encoder};
#[cfg(target_os = "linux")]
use crate::video::codec::{
    meson_h264::MesonH264Encoder, mjpeg_hardware::HardwareMjpegDecoder, MjpegDmaFrame,
};
use crate::video::format::{PixelFormat, Resolution};
use bytes::Bytes;
#[cfg(feature = "rkmpp")]
use hwcodec::ffmpeg_hw::{HwMjpegH26xConfig, HwMjpegH26xPipeline};
#[cfg(all(target_os = "linux", feature = "rkmpp"))]
use hwcodec::rkmpp_native::{
    NativeMppConfig, NativeMppEncoder, NativeMppMjpegH264, NativeMppPixelFormat,
};
use tracing::info;
#[cfg(feature = "rkmpp")]
use tracing::warn;

use super::shared::SharedVideoPipelineConfig;

#[cfg(feature = "rkmpp")]
enum RkmppMjpegMode {
    Ffmpeg,
    #[cfg(target_os = "linux")]
    Native,
}

#[cfg(feature = "rkmpp")]
fn rkmpp_mjpeg_mode(config: &SharedVideoPipelineConfig) -> Option<RkmppMjpegMode> {
    if config.input_format != PixelFormat::Mjpeg
        || config.decoder == crate::config::VideoDecoderMode::Hardware
    {
        return None;
    }
    // Use the configured decoder unless a deployment opts into an integrated
    // transcoder through the legacy environment setting.
    match (
        std::env::var("ONE_KVM_RKMPP_MODE").as_deref(),
        config.output_codec,
    ) {
        (Ok("ffmpeg"), VideoEncoderType::H264 | VideoEncoderType::H265) => {
            Some(RkmppMjpegMode::Ffmpeg)
        }
        #[cfg(target_os = "linux")]
        (Ok("native"), VideoEncoderType::H264) => Some(RkmppMjpegMode::Native),
        _ => None,
    }
}

#[cfg(feature = "rkmpp")]
enum HwMjpegPipeline {
    Ffmpeg(HwMjpegH26xPipeline),
    #[cfg(target_os = "linux")]
    Native(NativeMppMjpegH264),
}

#[cfg(feature = "rkmpp")]
pub(super) struct HwMjpegEncoder {
    pipeline: HwMjpegPipeline,
    config: SharedVideoPipelineConfig,
}

#[cfg(feature = "rkmpp")]
impl HwMjpegEncoder {
    fn new(
        config: &SharedVideoPipelineConfig,
        codec_name: &str,
        mode: RkmppMjpegMode,
    ) -> std::result::Result<Self, String> {
        let pipeline = match mode {
            RkmppMjpegMode::Ffmpeg => {
                HwMjpegPipeline::Ffmpeg(HwMjpegH26xPipeline::new(HwMjpegH26xConfig {
                    decoder: "mjpeg_rkmpp".into(),
                    encoder: codec_name.into(),
                    width: config.resolution.width as i32,
                    height: config.resolution.height as i32,
                    fps: config.fps as i32,
                    bitrate_kbps: config.bitrate_kbps() as i32,
                    gop: config.gop_size() as i32,
                    thread_count: 1,
                })?)
            }
            #[cfg(target_os = "linux")]
            RkmppMjpegMode::Native => {
                HwMjpegPipeline::Native(NativeMppMjpegH264::new(NativeMppConfig {
                    width: config.resolution.width,
                    height: config.resolution.height,
                    fps: config.fps,
                    bitrate_kbps: config.bitrate_kbps(),
                    gop: config.gop_size().max(1),
                })?)
            }
        };
        Ok(Self {
            pipeline,
            config: config.clone(),
        })
    }

    pub(super) fn encode(
        &mut self,
        data: &[u8],
        pts_ms: i64,
        force_idr: bool,
    ) -> std::result::Result<Vec<EncodedFrame>, String> {
        let packet = match &mut self.pipeline {
            HwMjpegPipeline::Ffmpeg(pipeline) => {
                if force_idr {
                    pipeline.request_keyframe();
                }
                pipeline.encode(data, pts_ms)?
            }
            #[cfg(target_os = "linux")]
            HwMjpegPipeline::Native(pipeline) => pipeline.encode(data, pts_ms, force_idr)?,
        };
        Ok(packet
            .map(|(data, keyframe, pts)| EncodedFrame {
                data: Bytes::from(data),
                key: i32::from(keyframe),
                pts,
            })
            .into_iter()
            .collect())
    }

    pub(super) fn set_bitrate(&mut self, preset: crate::video::codec::BitratePreset) -> Result<()> {
        let bitrate_kbps = preset.bitrate_kbps();
        let gop = preset.gop_size(self.config.fps);
        match &mut self.pipeline {
            HwMjpegPipeline::Ffmpeg(pipeline) => {
                pipeline.reconfigure(bitrate_kbps as i32, gop as i32)
            }
            #[cfg(target_os = "linux")]
            HwMjpegPipeline::Native(pipeline) => pipeline.reconfigure(bitrate_kbps, gop),
        }
        .map_err(|error| AppError::VideoError(format!("HW MJPEG reconfigure failed: {error}")))?;
        self.config.bitrate_preset = preset;
        Ok(())
    }

    pub(super) fn fallback(&self, reason: &str) -> Result<EncoderThreadState> {
        warn!("Hardware MJPEG pipeline failed ({reason}), using software MJPEG decode");
        build_encoder_state_inner(&self.config, false).or_else(|error| {
            warn!("Copy pipeline failed ({error}), using software encoding");
            let mut config = self.config.clone();
            config.encoder_backend = Some(EncoderBackend::Software);
            build_encoder_state_inner(&config, false)
        })
    }
}

pub(super) struct EncoderThreadState {
    pub(super) encoder: Option<Box<dyn VideoEncoderTrait + Send>>,
    pub(super) mjpeg_decoder: Option<MjpegToNv12Decoder>,
    pub(super) nv12_converter: Option<Nv12Converter>,
    pub(super) yuv420p_converter: Option<PixelConverter>,
    pub(super) encoder_needs_yuv420p: bool,
    #[cfg(feature = "rkmpp")]
    pub(super) hw_mjpeg_encoder: Option<HwMjpegEncoder>,
    pub(super) fps: u32,
    pub(super) codec: VideoEncoderType,
    pub(super) input_format: PixelFormat,
}

pub(super) trait VideoEncoderTrait: Send {
    fn encode_raw(&mut self, data: &[u8], pts_ms: i64) -> Result<Vec<EncodedFrame>>;
    fn supports_owned_nv12_input(&self) -> bool {
        false
    }
    fn encode_owned_nv12(&mut self, data: Bytes, pts_ms: i64) -> Result<Vec<EncodedFrame>> {
        self.encode_raw(data.as_ref(), pts_ms)
    }
    #[cfg(target_os = "linux")]
    fn encode_dmabuf(&mut self, _frame: &MjpegDmaFrame, _pts_ms: i64) -> Result<Vec<EncodedFrame>> {
        Err(AppError::VideoError(
            "Encoder does not accept DMA-BUF planes".into(),
        ))
    }
    fn set_bitrate(&mut self, bitrate_kbps: u32) -> Result<()>;
    fn codec_name(&self) -> &str;
    fn request_keyframe(&mut self);
}

pub(super) struct EncodedFrame {
    pub(super) data: Bytes,
    pub(super) key: i32,
    /// Packet pts in milliseconds, stamped by the encoder when the input
    /// frame was accepted. With a pipelined encoder a packet can be handed
    /// back one call later than its input frame, so consumers must use this
    /// instead of the wall clock time of the current call.
    pub(super) pts: i64,
}

#[cfg(target_os = "linux")]
impl VideoEncoderTrait for MesonH264Encoder {
    fn encode_raw(&mut self, _data: &[u8], _pts_ms: i64) -> Result<Vec<EncodedFrame>> {
        Err(AppError::VideoError(
            "Meson DMA encoder requires three DMA-BUF planes".into(),
        ))
    }

    fn encode_dmabuf(&mut self, frame: &MjpegDmaFrame, pts_ms: i64) -> Result<Vec<EncodedFrame>> {
        let (data, keyframe) = self.encode(frame, pts_ms)?;
        Ok(vec![EncodedFrame {
            data,
            key: i32::from(keyframe),
            pts: pts_ms,
        }])
    }

    fn set_bitrate(&mut self, _bitrate_kbps: u32) -> Result<()> {
        // The Meson8b driver encodes with a fixed QP.
        Ok(())
    }

    fn codec_name(&self) -> &str {
        "h264_v4l2m2m"
    }

    fn request_keyframe(&mut self) {
        MesonH264Encoder::request_keyframe(self);
    }
}

#[cfg(target_os = "linux")]
pub(super) fn prepare_meson_dma(
    config: &SharedVideoPipelineConfig,
    decoder: &mut HardwareMjpegDecoder,
) -> Result<Option<EncoderThreadState>> {
    let Some(format) = decoder.dma_format() else {
        return Ok(None);
    };
    if config.output_codec != VideoEncoderType::H264 {
        return Ok(None);
    }
    let registry = EncoderRegistry::global();
    let selected = match config.encoder_backend {
        Some(backend) => registry.encoder_with_backend(config.output_codec, backend),
        None => registry.best_available_encoder(config.output_codec),
    };
    if !selected.is_some_and(|encoder| encoder.backend == EncoderBackend::V4l2m2m) {
        return Ok(None);
    }
    let Some(encoder) = MesonH264Encoder::try_new(format, config.gop_size())? else {
        return Ok(None);
    };

    let pixel_format = format.pixelformat;
    decoder.enable_dmabuf()?;
    info!("Using Meson {pixel_format} DMA-BUF for hardware MJPEG decode and H.264 encode");
    Ok(Some(EncoderThreadState {
        encoder: Some(Box::new(encoder)),
        mjpeg_decoder: None,
        nv12_converter: None,
        yuv420p_converter: None,
        encoder_needs_yuv420p: false,
        #[cfg(feature = "rkmpp")]
        hw_mjpeg_encoder: None,
        fps: config.fps,
        codec: config.output_codec,
        input_format: PixelFormat::Yuv420,
    }))
}

struct H264EncoderWrapper(H264Encoder);

impl VideoEncoderTrait for H264EncoderWrapper {
    fn encode_raw(&mut self, data: &[u8], pts_ms: i64) -> Result<Vec<EncodedFrame>> {
        let frames = self.0.encode_raw(data, pts_ms)?;
        Ok(frames
            .into_iter()
            .map(|f| EncodedFrame {
                data: f.data,
                key: f.key,
                pts: f.pts,
            })
            .collect())
    }

    fn set_bitrate(&mut self, bitrate_kbps: u32) -> Result<()> {
        self.0.set_bitrate(bitrate_kbps)
    }

    fn supports_owned_nv12_input(&self) -> bool {
        self.0.supports_owned_nv12_input()
    }

    fn encode_owned_nv12(&mut self, data: Bytes, pts_ms: i64) -> Result<Vec<EncodedFrame>> {
        Ok(self
            .0
            .encode_owned_nv12(data, pts_ms)?
            .into_iter()
            .map(|frame| EncodedFrame {
                data: frame.data,
                key: frame.key,
                pts: frame.pts,
            })
            .collect())
    }

    fn codec_name(&self) -> &str {
        self.0.codec_name()
    }

    fn request_keyframe(&mut self) {
        self.0.request_keyframe()
    }
}

#[cfg(all(target_os = "linux", feature = "rkmpp"))]
struct NativeMppEncoderWrapper {
    inner: NativeMppEncoder,
    force_idr: bool,
    gop: u32,
}

#[cfg(all(target_os = "linux", feature = "rkmpp"))]
impl NativeMppEncoderWrapper {
    fn new(config: &SharedVideoPipelineConfig, input_format: H264InputFormat) -> Result<Self> {
        let fmt = match input_format {
            H264InputFormat::Yuyv422 => NativeMppPixelFormat::Yuyv422,
            H264InputFormat::Yuv420p => NativeMppPixelFormat::Yuv420p,
            H264InputFormat::Nv12 => NativeMppPixelFormat::Nv12,
            _ => {
                return Err(AppError::VideoError(
                    "Unsupported native MPP input format".into(),
                ))
            }
        };
        let inner = NativeMppEncoder::new(
            NativeMppConfig {
                width: config.resolution.width,
                height: config.resolution.height,
                fps: config.fps,
                bitrate_kbps: config.bitrate_kbps(),
                gop: config.gop_size().max(1),
            },
            fmt,
        )
        .map_err(|e| AppError::VideoError(format!("Native MPP H264 init failed: {}", e)))?;
        Ok(Self {
            inner,
            force_idr: false,
            gop: config.gop_size().max(1),
        })
    }
}

#[cfg(all(target_os = "linux", feature = "rkmpp"))]
impl VideoEncoderTrait for NativeMppEncoderWrapper {
    fn encode_raw(&mut self, data: &[u8], pts_ms: i64) -> Result<Vec<EncodedFrame>> {
        let force_idr = std::mem::take(&mut self.force_idr);
        match self.inner.encode(data, pts_ms, force_idr) {
            Ok(Some((packet, is_key))) => Ok(vec![EncodedFrame {
                data: Bytes::from(packet),
                key: if is_key { 1 } else { 0 },
                pts: pts_ms,
            }]),
            Ok(None) => Ok(Vec::new()),
            Err(e) => {
                self.force_idr = true;
                Err(AppError::VideoError(format!(
                    "Native MPP H264 encode failed: {e}"
                )))
            }
        }
    }

    fn set_bitrate(&mut self, bitrate_kbps: u32) -> Result<()> {
        self.inner
            .reconfigure(bitrate_kbps, self.gop)
            .map_err(|e| AppError::VideoError(format!("Native MPP reconfigure failed: {}", e)))
    }

    fn codec_name(&self) -> &str {
        "h264_rkmpp_native"
    }

    fn request_keyframe(&mut self) {
        self.force_idr = true;
    }
}

#[cfg(all(target_os = "linux", feature = "rkmpp"))]
fn is_rk33xx_soc() -> bool {
    use std::sync::OnceLock;
    static IS_RK33XX: OnceLock<bool> = OnceLock::new();
    *IS_RK33XX.get_or_init(|| {
        for path in [
            "/proc/device-tree/compatible",
            "/sys/firmware/devicetree/base/compatible",
        ] {
            if let Ok(bytes) = std::fs::read(path) {
                if bytes.windows(4).any(|w| w == b"rk33") {
                    return true;
                }
            }
        }
        false
    })
}

fn create_h264_encoder(
    config: &SharedVideoPipelineConfig,
    input_format: H264InputFormat,
    codec_name: &str,
) -> Result<Box<dyn VideoEncoderTrait + Send>> {
    // On RK33xx (e.g. RK3399 VEPU), FFmpeg's h264_rkmpp passes unaligned ver_stride
    // for 1080p raw frames (0x3f4800 < 0x3fc000). Prefer NativeMppEncoder which
    // allocates 16-aligned planes cleanly unless explicitly forced to ffmpeg mode.
    #[cfg(all(target_os = "linux", feature = "rkmpp"))]
    if codec_name.contains("rkmpp")
        && is_rk33xx_soc()
        && std::env::var("ONE_KVM_RKMPP_MODE").as_deref() != Ok("ffmpeg")
    {
        if let Ok(native) = NativeMppEncoderWrapper::new(config, input_format) {
            info!(
                "Created H264 encoder: {} (RK33xx aligned native MPP)",
                native.codec_name()
            );
            return Ok(Box::new(native));
        }
    }

    match H264Encoder::with_codec(
        H264Config {
            base: EncoderConfig::h264(config.resolution, config.bitrate_kbps()),
            bitrate_kbps: config.bitrate_kbps(),
            gop_size: config.gop_size(),
            fps: config.fps,
            input_format,
        },
        codec_name,
    ) {
        Ok(encoder) => {
            info!(
                "Created H264 encoder: {} owned_nv12_input={}",
                encoder.codec_name(),
                encoder.supports_owned_nv12_input()
            );
            Ok(Box::new(H264EncoderWrapper(encoder)))
        }
        Err(err) => {
            #[cfg(all(target_os = "linux", feature = "rkmpp"))]
            if codec_name.contains("rkmpp")
                && std::env::var("ONE_KVM_RKMPP_MODE").as_deref() != Ok("ffmpeg")
            {
                warn!(
                    "FFmpeg RKMPP encoder ({}) failed ({}), falling back to native MPP C API",
                    codec_name, err
                );
                if let Ok(native) = NativeMppEncoderWrapper::new(config, input_format) {
                    info!("Created H264 encoder: {}", native.codec_name());
                    return Ok(Box::new(native));
                }
            }
            Err(err)
        }
    }
}

struct H265EncoderWrapper(H265Encoder);

impl VideoEncoderTrait for H265EncoderWrapper {
    fn encode_raw(&mut self, data: &[u8], pts_ms: i64) -> Result<Vec<EncodedFrame>> {
        let frames = self.0.encode_raw(data, pts_ms)?;
        Ok(frames
            .into_iter()
            .map(|f| EncodedFrame {
                data: f.data,
                key: f.key,
                pts: f.pts,
            })
            .collect())
    }

    fn set_bitrate(&mut self, bitrate_kbps: u32) -> Result<()> {
        self.0.set_bitrate(bitrate_kbps)
    }

    fn codec_name(&self) -> &str {
        self.0.codec_name()
    }

    fn request_keyframe(&mut self) {
        self.0.request_keyframe()
    }
}

struct VP8EncoderWrapper(VP8Encoder);

impl VideoEncoderTrait for VP8EncoderWrapper {
    fn encode_raw(&mut self, data: &[u8], pts_ms: i64) -> Result<Vec<EncodedFrame>> {
        let frames = self.0.encode_raw(data, pts_ms)?;
        Ok(frames
            .into_iter()
            .map(|f| EncodedFrame {
                data: f.data.into(),
                key: f.key,
                pts: f.pts,
            })
            .collect())
    }

    fn set_bitrate(&mut self, bitrate_kbps: u32) -> Result<()> {
        self.0.set_bitrate(bitrate_kbps)
    }

    fn codec_name(&self) -> &str {
        self.0.codec_name()
    }

    fn request_keyframe(&mut self) {}
}

struct VP9EncoderWrapper(VP9Encoder);

impl VideoEncoderTrait for VP9EncoderWrapper {
    fn encode_raw(&mut self, data: &[u8], pts_ms: i64) -> Result<Vec<EncodedFrame>> {
        let frames = self.0.encode_raw(data, pts_ms)?;
        Ok(frames
            .into_iter()
            .map(|f| EncodedFrame {
                data: f.data.into(),
                key: f.key,
                pts: f.pts,
            })
            .collect())
    }

    fn set_bitrate(&mut self, bitrate_kbps: u32) -> Result<()> {
        self.0.set_bitrate(bitrate_kbps)
    }

    fn codec_name(&self) -> &str {
        self.0.codec_name()
    }

    fn request_keyframe(&mut self) {}
}

/// Hardware encoding and libjpeg-turbo use independent CPU/hardware
/// resources. Decode MJPEG outside the encoder worker so encoding the previous
/// NV12 frame can overlap with decoding subsequent frames.
pub(super) fn should_parallel_decode_mjpeg(config: &SharedVideoPipelineConfig) -> bool {
    if !config.input_format.is_compressed()
        || !matches!(
            config.output_codec,
            VideoEncoderType::H264 | VideoEncoderType::H265
        )
    {
        return false;
    }
    let registry = EncoderRegistry::global();
    let selected = match config.encoder_backend {
        Some(backend) => registry.encoder_with_backend(config.output_codec, backend),
        None => registry.best_available_encoder(config.output_codec),
    };
    selected.is_some_and(|encoder| {
        #[cfg(feature = "rkmpp")]
        if encoder.backend == EncoderBackend::Rkmpp && rkmpp_mjpeg_mode(config).is_some() {
            return false;
        }
        matches!(
            encoder.backend,
            EncoderBackend::V4l2m2m | EncoderBackend::Rkmpp
        )
    })
}

pub(super) fn build_encoder_state(
    config: &SharedVideoPipelineConfig,
) -> Result<EncoderThreadState> {
    build_encoder_state_inner(
        config,
        #[cfg(feature = "rkmpp")]
        true,
    )
}

fn build_encoder_state_inner(
    config: &SharedVideoPipelineConfig,
    #[cfg(feature = "rkmpp")] allow_hw_mjpeg: bool,
) -> Result<EncoderThreadState> {
    let registry = EncoderRegistry::global();

    let get_codec_name =
        |format: VideoEncoderType, backend: Option<EncoderBackend>| -> Option<String> {
            match backend {
                Some(b) => registry
                    .encoder_with_backend(format, b)
                    .map(|e| e.codec_name.clone()),
                None => registry
                    .best_available_encoder(format)
                    .map(|e| e.codec_name.clone()),
            }
        };

    let needs_mjpeg_decode = config.input_format.is_compressed();
    let is_rkmpp_available = registry
        .encoder_with_backend(VideoEncoderType::H264, EncoderBackend::Rkmpp)
        .is_some();
    let rkmpp_is_allowed =
        config.encoder_backend.is_none() || config.encoder_backend == Some(EncoderBackend::Rkmpp);
    let use_yuyv_direct = is_rkmpp_available
        && rkmpp_is_allowed
        && !needs_mjpeg_decode
        && config.input_format == PixelFormat::Yuyv;
    let use_rkmpp_direct = is_rkmpp_available
        && rkmpp_is_allowed
        && !needs_mjpeg_decode
        && matches!(
            config.input_format,
            PixelFormat::Yuyv
                | PixelFormat::Yuv420
                | PixelFormat::Rgb24
                | PixelFormat::Bgr24
                | PixelFormat::Nv12
                | PixelFormat::Nv16
                | PixelFormat::Nv21
                | PixelFormat::Nv24
        );

    if use_yuyv_direct {
        info!("RKMPP backend detected with YUYV input, enabling YUYV direct input optimization");
    } else if use_rkmpp_direct {
        info!(
            "RKMPP backend detected with {} input, enabling direct input optimization",
            config.input_format
        );
    }

    let selected_codec_name = match config.output_codec {
        VideoEncoderType::H264 => {
            if use_rkmpp_direct {
                get_codec_name(VideoEncoderType::H264, Some(EncoderBackend::Rkmpp)).ok_or_else(
                    || AppError::VideoError("RKMPP backend not available for H.264".to_string()),
                )?
            } else if let Some(ref backend) = config.encoder_backend {
                get_codec_name(VideoEncoderType::H264, Some(*backend)).ok_or_else(|| {
                    AppError::VideoError(format!("Backend {:?} does not support H.264", backend))
                })?
            } else {
                get_codec_name(VideoEncoderType::H264, None)
                    .ok_or_else(|| AppError::VideoError("No H.264 encoder available".to_string()))?
            }
        }
        VideoEncoderType::H265 => {
            if use_rkmpp_direct {
                get_codec_name(VideoEncoderType::H265, Some(EncoderBackend::Rkmpp)).ok_or_else(
                    || AppError::VideoError("RKMPP backend not available for H.265".to_string()),
                )?
            } else if let Some(ref backend) = config.encoder_backend {
                get_codec_name(VideoEncoderType::H265, Some(*backend)).ok_or_else(|| {
                    AppError::VideoError(format!("Backend {:?} does not support H.265", backend))
                })?
            } else {
                get_codec_name(VideoEncoderType::H265, None)
                    .ok_or_else(|| AppError::VideoError("No H.265 encoder available".to_string()))?
            }
        }
        VideoEncoderType::VP8 => {
            if let Some(ref backend) = config.encoder_backend {
                get_codec_name(VideoEncoderType::VP8, Some(*backend)).ok_or_else(|| {
                    AppError::VideoError(format!("Backend {:?} does not support VP8", backend))
                })?
            } else {
                get_codec_name(VideoEncoderType::VP8, None)
                    .ok_or_else(|| AppError::VideoError("No VP8 encoder available".to_string()))?
            }
        }
        VideoEncoderType::VP9 => {
            if let Some(ref backend) = config.encoder_backend {
                get_codec_name(VideoEncoderType::VP9, Some(*backend)).ok_or_else(|| {
                    AppError::VideoError(format!("Backend {:?} does not support VP9", backend))
                })?
            } else {
                get_codec_name(VideoEncoderType::VP9, None)
                    .ok_or_else(|| AppError::VideoError("No VP9 encoder available".to_string()))?
            }
        }
    };

    #[cfg(feature = "rkmpp")]
    if allow_hw_mjpeg && selected_codec_name.contains("rkmpp") {
        if let Some(mode) = rkmpp_mjpeg_mode(config) {
            match HwMjpegEncoder::new(config, &selected_codec_name, mode) {
                Ok(encoder) => {
                    info!(
                        "Using integrated hardware MJPEG->{} pipeline",
                        config.output_codec
                    );
                    return Ok(EncoderThreadState {
                        encoder: None,
                        mjpeg_decoder: None,
                        nv12_converter: None,
                        yuv420p_converter: None,
                        encoder_needs_yuv420p: false,
                        hw_mjpeg_encoder: Some(encoder),
                        fps: config.fps,
                        codec: config.output_codec,
                        input_format: config.input_format,
                    });
                }
                Err(error) => {
                    warn!("Hardware MJPEG init failed ({error}), using software MJPEG decode");
                }
            }
        }
    }

    let (mjpeg_decoder, pipeline_input_format) = if needs_mjpeg_decode {
        info!("Using libyuv MJPEG decoder");
        (
            Some(MjpegToNv12Decoder::new(config.resolution)),
            PixelFormat::Nv12,
        )
    } else {
        (None, config.input_format)
    };

    let encoder: Box<dyn VideoEncoderTrait + Send> = match config.output_codec {
        VideoEncoderType::H264 => {
            let codec_name = selected_codec_name.clone();
            let direct_input_format = h264_direct_input_format(&codec_name, pipeline_input_format);
            let input_format = direct_input_format.unwrap_or_else(|| {
                if codec_name.contains("libx264") {
                    H264InputFormat::Yuv420p
                } else {
                    H264InputFormat::Nv12
                }
            });

            if use_rkmpp_direct {
                info!(
                    "Creating H264 encoder with RKMPP backend for {} direct input (codec: {})",
                    config.input_format, codec_name
                );
            } else if let Some(ref backend) = config.encoder_backend {
                info!(
                    "Creating H264 encoder with backend {:?} (codec: {})",
                    backend, codec_name
                );
            }

            create_h264_encoder(config, input_format, &codec_name)?
        }
        VideoEncoderType::H265 => {
            let codec_name = selected_codec_name.clone();
            let direct_input_format = h265_direct_input_format(&codec_name, pipeline_input_format);
            let input_format = direct_input_format.unwrap_or_else(|| {
                if codec_name.contains("libx265") {
                    H265InputFormat::Yuv420p
                } else {
                    H265InputFormat::Nv12
                }
            });

            if use_rkmpp_direct {
                info!(
                    "Creating H265 encoder with RKMPP backend for {} direct input (codec: {})",
                    config.input_format, codec_name
                );
            } else if let Some(ref backend) = config.encoder_backend {
                info!(
                    "Creating H265 encoder with backend {:?} (codec: {})",
                    backend, codec_name
                );
            }

            let encoder = H265Encoder::with_codec(
                H265Config {
                    base: EncoderConfig {
                        resolution: config.resolution,
                        input_format: config.input_format,
                        quality: config.bitrate_kbps(),
                        fps: config.fps,
                        gop_size: config.gop_size(),
                    },
                    bitrate_kbps: config.bitrate_kbps(),
                    gop_size: config.gop_size(),
                    fps: config.fps,
                    input_format,
                },
                &codec_name,
            )?;
            info!("Created H265 encoder: {}", encoder.codec_name());
            Box::new(H265EncoderWrapper(encoder))
        }
        VideoEncoderType::VP8 => {
            let codec_name = selected_codec_name.clone();
            if let Some(ref backend) = config.encoder_backend {
                info!(
                    "Creating VP8 encoder with backend {:?} (codec: {})",
                    backend, codec_name
                );
            }
            let encoder = VP8Encoder::with_codec(
                VP8Config::low_latency(config.resolution, config.bitrate_kbps()),
                &codec_name,
            )?;
            info!("Created VP8 encoder: {}", encoder.codec_name());
            Box::new(VP8EncoderWrapper(encoder))
        }
        VideoEncoderType::VP9 => {
            let codec_name = selected_codec_name.clone();
            if let Some(ref backend) = config.encoder_backend {
                info!(
                    "Creating VP9 encoder with backend {:?} (codec: {})",
                    backend, codec_name
                );
            }
            let encoder = VP9Encoder::with_codec(
                VP9Config::low_latency(config.resolution, config.bitrate_kbps()),
                &codec_name,
            )?;
            info!("Created VP9 encoder: {}", encoder.codec_name());
            Box::new(VP9EncoderWrapper(encoder))
        }
    };

    let codec_name = encoder.codec_name();
    let use_direct_input = if codec_name.contains("rkmpp") {
        matches!(
            pipeline_input_format,
            PixelFormat::Yuyv
                | PixelFormat::Yuv420
                | PixelFormat::Rgb24
                | PixelFormat::Bgr24
                | PixelFormat::Nv12
                | PixelFormat::Nv16
                | PixelFormat::Nv21
                | PixelFormat::Nv24
        )
    } else if codec_name.contains("libx264") {
        matches!(
            pipeline_input_format,
            PixelFormat::Nv12 | PixelFormat::Nv16 | PixelFormat::Nv21 | PixelFormat::Yuv420
        )
    } else {
        false
    };
    let needs_yuv420p = if codec_name.contains("libx264") {
        !matches!(
            pipeline_input_format,
            PixelFormat::Nv12 | PixelFormat::Nv16 | PixelFormat::Nv21 | PixelFormat::Yuv420
        )
    } else {
        codec_name.contains("libvpx") || codec_name.contains("libx265")
    };

    info!(
        "Encoder {} needs {} format",
        codec_name,
        if use_direct_input {
            "direct"
        } else if needs_yuv420p {
            "YUV420P"
        } else {
            "NV12"
        }
    );
    info!(
        "Initializing input format handler for: {} -> {}",
        pipeline_input_format,
        if use_direct_input {
            "direct"
        } else if needs_yuv420p {
            "YUV420P"
        } else {
            "NV12"
        }
    );

    let (nv12_converter, yuv420p_converter) = converters_for_pipeline(
        config.resolution,
        pipeline_input_format,
        use_yuyv_direct,
        use_direct_input,
        needs_yuv420p,
    )?;

    Ok(EncoderThreadState {
        encoder: Some(encoder),
        mjpeg_decoder,
        nv12_converter,
        yuv420p_converter,
        encoder_needs_yuv420p: needs_yuv420p,
        #[cfg(feature = "rkmpp")]
        hw_mjpeg_encoder: None,
        fps: config.fps,
        codec: config.output_codec,
        input_format: config.input_format,
    })
}

fn h264_direct_input_format(
    codec_name: &str,
    input_format: PixelFormat,
) -> Option<H264InputFormat> {
    if codec_name.contains("rkmpp") {
        match input_format {
            PixelFormat::Yuyv => Some(H264InputFormat::Yuyv422),
            PixelFormat::Yuv420 => Some(H264InputFormat::Yuv420p),
            PixelFormat::Rgb24 => Some(H264InputFormat::Rgb24),
            PixelFormat::Bgr24 => Some(H264InputFormat::Bgr24),
            PixelFormat::Nv12 => Some(H264InputFormat::Nv12),
            PixelFormat::Nv16 => Some(H264InputFormat::Nv16),
            PixelFormat::Nv21 => Some(H264InputFormat::Nv21),
            PixelFormat::Nv24 => Some(H264InputFormat::Nv24),
            _ => None,
        }
    } else if codec_name.contains("libx264") {
        match input_format {
            PixelFormat::Nv12 => Some(H264InputFormat::Nv12),
            PixelFormat::Nv16 => Some(H264InputFormat::Nv16),
            PixelFormat::Nv21 => Some(H264InputFormat::Nv21),
            PixelFormat::Yuv420 => Some(H264InputFormat::Yuv420p),
            _ => None,
        }
    } else {
        None
    }
}

fn h265_direct_input_format(
    codec_name: &str,
    input_format: PixelFormat,
) -> Option<H265InputFormat> {
    if codec_name.contains("rkmpp") {
        match input_format {
            PixelFormat::Yuyv => Some(H265InputFormat::Yuyv422),
            PixelFormat::Yuv420 => Some(H265InputFormat::Yuv420p),
            PixelFormat::Rgb24 => Some(H265InputFormat::Rgb24),
            PixelFormat::Bgr24 => Some(H265InputFormat::Bgr24),
            PixelFormat::Nv12 => Some(H265InputFormat::Nv12),
            PixelFormat::Nv16 => Some(H265InputFormat::Nv16),
            PixelFormat::Nv21 => Some(H265InputFormat::Nv21),
            PixelFormat::Nv24 => Some(H265InputFormat::Nv24),
            _ => None,
        }
    } else if codec_name.contains("libx265") {
        match input_format {
            PixelFormat::Yuv420 => Some(H265InputFormat::Yuv420p),
            _ => None,
        }
    } else {
        None
    }
}

fn converters_for_pipeline(
    resolution: Resolution,
    input_format: PixelFormat,
    use_yuyv_direct: bool,
    use_direct_input: bool,
    needs_yuv420p: bool,
) -> Result<(Option<Nv12Converter>, Option<PixelConverter>)> {
    if use_yuyv_direct {
        info!("YUYV direct input enabled for RKMPP, skipping format conversion");
        return Ok((None, None));
    }
    if use_direct_input {
        info!("Direct input enabled, skipping format conversion");
        return Ok((None, None));
    }
    if needs_yuv420p {
        return match input_format {
            PixelFormat::Yuv420 => {
                info!("Using direct YUV420P input (no conversion)");
                Ok((None, None))
            }
            PixelFormat::Yuyv => {
                info!("Using YUYV->YUV420P converter");
                Ok((None, Some(PixelConverter::yuyv_to_yuv420p(resolution))))
            }
            PixelFormat::Nv12 => {
                info!("Using NV12->YUV420P converter");
                Ok((None, Some(PixelConverter::nv12_to_yuv420p(resolution))))
            }
            PixelFormat::Nv21 => {
                info!("Using NV21->YUV420P converter");
                Ok((None, Some(PixelConverter::nv21_to_yuv420p(resolution))))
            }
            PixelFormat::Nv16 => {
                info!("Using NV16->YUV420P converter");
                Ok((None, Some(PixelConverter::nv16_to_yuv420p(resolution))))
            }
            PixelFormat::Nv24 => {
                info!("Using NV24->YUV420P converter");
                Ok((None, Some(PixelConverter::nv24_to_yuv420p(resolution))))
            }
            PixelFormat::Rgb24 => {
                info!("Using RGB24->YUV420P converter");
                Ok((None, Some(PixelConverter::rgb24_to_yuv420p(resolution))))
            }
            PixelFormat::Bgr24 => {
                info!("Using BGR24->YUV420P converter");
                Ok((None, Some(PixelConverter::bgr24_to_yuv420p(resolution))))
            }
            _ => Err(AppError::VideoError(format!(
                "Unsupported input format for software encoding: {}",
                input_format
            ))),
        };
    }

    match input_format {
        PixelFormat::Nv12 => {
            info!("Using direct NV12 input (no conversion)");
            Ok((None, None))
        }
        PixelFormat::Yuyv => {
            info!("Using YUYV->NV12 converter");
            Ok((Some(Nv12Converter::yuyv_to_nv12(resolution)), None))
        }
        PixelFormat::Nv21 => {
            info!("Using NV21->NV12 converter");
            Ok((Some(Nv12Converter::nv21_to_nv12(resolution)), None))
        }
        PixelFormat::Nv16 => {
            info!("Using NV16->NV12 converter");
            Ok((Some(Nv12Converter::nv16_to_nv12(resolution)), None))
        }
        PixelFormat::Nv24 => {
            info!("Using NV24->NV12 converter");
            Ok((Some(Nv12Converter::nv24_to_nv12(resolution)), None))
        }
        PixelFormat::Yuv420 => {
            info!("Using YUV420P->NV12 converter");
            Ok((Some(Nv12Converter::yuv420_to_nv12(resolution)), None))
        }
        PixelFormat::Rgb24 => {
            info!("Using RGB24->NV12 converter");
            Ok((Some(Nv12Converter::rgb24_to_nv12(resolution)), None))
        }
        PixelFormat::Bgr24 => {
            info!("Using BGR24->NV12 converter");
            Ok((Some(Nv12Converter::bgr24_to_nv12(resolution)), None))
        }
        _ => Err(AppError::VideoError(format!(
            "Unsupported input format for hardware encoding: {}",
            input_format
        ))),
    }
}
