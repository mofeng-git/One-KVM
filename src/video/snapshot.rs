//! One-shot capture with optional proportional downscaling before JPEG encoding.
use super::codec::{Encoder, EncoderConfig, JpegEncoder, PixelConverter};
use super::{
    format::{PixelFormat, Resolution},
    frame::VideoFrame,
    VideoStreamManager,
};
use crate::config::StreamMode;
use crate::error::{AppError, Result};
use bytes::Bytes;
use parking_lot::Mutex;
use std::time::Duration;
use tokio::sync::oneshot;

#[derive(Default)]
pub(crate) struct SnapshotSlot(Mutex<Option<oneshot::Sender<VideoFrame>>>);
impl SnapshotSlot {
    pub fn request(&self) -> Result<oneshot::Receiver<VideoFrame>> {
        let mut slot = self.0.lock();
        if slot.as_ref().is_some_and(|tx| !tx.is_closed()) {
            return Err(AppError::ServiceUnavailable(
                "Snapshot already pending".into(),
            ));
        }
        let (tx, rx) = oneshot::channel();
        *slot = Some(tx);
        Ok(rx)
    }
    pub fn pending(&self) -> bool {
        self.0.lock().as_ref().is_some_and(|tx| !tx.is_closed())
    }
    pub fn publish(&self, frame: &VideoFrame) {
        let mut slot = self.0.lock();
        if !slot.as_ref().is_some_and(|tx| !tx.is_closed()) {
            *slot = None;
            return;
        }
        // UVC devices can start with both partial JPEGs and structurally valid
        // but noisy JPEGs. Skip the initial capture frames and keep waiting for
        // a valid frame within the existing timeout, without reopening capture.
        if frame.online
            && frame.format.is_compressed()
            && (frame.sequence < 3 || turbojpeg::read_header(frame.data()).is_err())
        {
            return;
        }
        if let Some(tx) = slot.take() {
            let _ = tx.send(frame.clone());
        }
    }
}

pub struct Snapshot {
    pub jpeg: Bytes,
    pub width: u32,
    pub height: u32,
    pub age_ms: u64,
}

impl VideoStreamManager {
    pub async fn capture_snapshot(&self, quality: Option<u8>) -> Result<Snapshot> {
        self.capture_snapshot_with_width(quality, None).await
    }

    pub(crate) async fn capture_snapshot_with_width(
        &self,
        quality: Option<u8>,
        max_width: Option<u32>,
    ) -> Result<Snapshot> {
        if self.is_switching() || self.is_config_changing() {
            return Err(AppError::ServiceUnavailable(
                "Video configuration is changing; retry later".into(),
            ));
        }
        if quality.is_some_and(|q| !(1..=100).contains(&q)) {
            return Err(AppError::BadRequest(
                "quality must be between 1 and 100".into(),
            ));
        }
        if max_width.is_some_and(|w| !(1..=8192).contains(&w)) {
            return Err(AppError::BadRequest(
                "max_width must be between 1 and 8192".into(),
            ));
        }
        let capture = async {
            let frame = match self.current_mode().await {
                StreamMode::Mjpeg => {
                    let streamer = self.streamer();
                    let handler = self.mjpeg_handler();
                    let _guard = crate::stream::ClientGuard::new(
                        format!("snapshot-{}", uuid::Uuid::new_v4()),
                        handler,
                    );
                    let rx = streamer.snapshot_slot.request()?;
                    streamer.start().await?;
                    rx.await.map_err(|_| {
                        AppError::ServiceUnavailable("Capture stopped before snapshot".into())
                    })?
                }
                StreamMode::WebRTC => {
                    let pipeline = self.snapshot_pipeline().await?;
                    // Keeps the shared capture pipeline alive without opening another video device.
                    let _consumer = pipeline.subscribe();
                    let rx = pipeline.snapshot_slot.request()?;
                    rx.await.map_err(|_| {
                        AppError::ServiceUnavailable("Capture stopped before snapshot".into())
                    })?
                }
            };
            tokio::task::spawn_blocking(move || encode_snapshot(frame, quality, max_width))
                .await
                .map_err(|_| AppError::VideoError("Snapshot encoder failed".into()))?
        };
        tokio::time::timeout(Duration::from_secs(10), capture)
            .await
            .map_err(|_| {
                AppError::ServiceUnavailable("Timed out waiting for a fresh video frame".into())
            })?
    }
}

fn fit_width(input: Resolution, max_width: Option<u32>) -> Resolution {
    let Some(width) = max_width.filter(|&w| w < input.width) else {
        return input;
    };
    let height = (u64::from(input.height) * u64::from(width) + u64::from(input.width / 2))
        / u64::from(input.width);
    Resolution::new(width, height.max(1) as u32)
}

fn encode_snapshot(
    frame: VideoFrame,
    quality: Option<u8>,
    max_width: Option<u32>,
) -> Result<Snapshot> {
    if !frame.online {
        return Err(AppError::ServiceUnavailable("No video signal".into()));
    }
    let age = frame.capture_ts;
    let (jpeg, output) = if frame.format.is_compressed() {
        encode_mjpeg(&frame, quality, max_width)?
    } else {
        let output = fit_width(frame.resolution, max_width);
        (encode_raw(&frame, quality.unwrap_or(80), output)?, output)
    };
    Ok(Snapshot {
        jpeg,
        width: output.width,
        height: output.height,
        age_ms: age.elapsed().as_millis() as u64,
    })
}

fn encode_mjpeg(
    frame: &VideoFrame,
    quality: Option<u8>,
    max_width: Option<u32>,
) -> Result<(Bytes, Resolution)> {
    // Source-following mode can change dimensions before frame metadata catches up.
    let mut decoder = turbojpeg::Decompressor::new().map_err(jpeg_error)?;
    let header = decoder.read_header(frame.data()).map_err(jpeg_error)?;
    let source = Resolution::new(header.width as u32, header.height as u32);
    let output = fit_width(source, max_width);
    if source == output && quality.is_none() {
        return Ok((frame.owned_data_bytes(), output));
    }

    // Decode at the smallest supported DCT scale covering both axes.
    // Only the remaining fractional resize needs a second pixel buffer.
    if source != output && !header.is_lossless {
        let factor = turbojpeg::Decompressor::supported_scaling_factors()
            .into_iter()
            .filter(|f| {
                f.num() <= f.denom()
                    && f.scale(header.width) >= output.width as usize
                    && f.scale(header.height) >= output.height as usize
            })
            .min_by_key(|f| (f.scale(header.width), f.scale(header.height)))
            .unwrap_or(turbojpeg::ScalingFactor::ONE);
        decoder.set_scaling_factor(factor).map_err(jpeg_error)?;
    }
    let scaled = header.scaled(decoder.scaling_factor());

    let decoded = Resolution::new(scaled.width as u32, scaled.height as u32);
    // Exact DCT sizes go straight to JPEG. libyuv uses packed BGRA for other sizes.
    let format = if decoded == output {
        turbojpeg::PixelFormat::RGB
    } else {
        turbojpeg::PixelFormat::BGRA
    };
    let pitch = scaled.width * format.size();
    let len = pitch
        .checked_mul(scaled.height)
        .filter(|&n| n <= isize::MAX as usize)
        .ok_or_else(|| AppError::VideoError("Snapshot dimensions overflow".into()))?;
    let mut image = turbojpeg::Image {
        pixels: vec![0; len],
        width: scaled.width,
        height: scaled.height,
        pitch,
        format,
    };
    decoder
        .decompress(frame.data(), image.as_deref_mut())
        .map_err(jpeg_error)?;
    let quality = quality.unwrap_or(80);
    let jpeg = if decoded == output {
        Bytes::from(
            turbojpeg::compress(image.as_deref(), quality as i32, turbojpeg::Subsamp::Sub2x2)
                .map_err(jpeg_error)?
                .to_vec(),
        )
    } else {
        JpegEncoder::for_snapshot(EncoderConfig::jpeg(decoded, quality as u32), output)?
            .snapshot_bgra(image.pixels)?
    };
    Ok((jpeg, output))
}

fn encode_raw(frame: &VideoFrame, quality: u8, output: Resolution) -> Result<Bytes> {
    let resolution = frame.resolution;

    let compact = super::pipeline::compact_strided_frame_for_encoder(frame, frame.data())?;
    let data = compact.as_deref().unwrap_or(frame.data());

    let mut config = EncoderConfig::jpeg(resolution, quality as u32);
    config.input_format = frame.format;
    let mut encoder = JpegEncoder::for_snapshot(config, output)?;
    if encoder.supports_format(frame.format) {
        Ok(encoder.encode(data, frame.sequence)?.data)
    } else {
        let mut converter = match frame.format {
            PixelFormat::Uyvy => Some(PixelConverter::uyvy_to_yuv420p(resolution)),
            PixelFormat::Nv21 => Some(PixelConverter::nv21_to_yuv420p(resolution)),
            PixelFormat::Yvu420 => Some(PixelConverter::yvu420_to_yuv420p(resolution)),
            PixelFormat::Yuv420 => None,
            other => {
                return Err(AppError::VideoError(format!(
                    "Snapshot format unsupported: {other}"
                )))
            }
        };
        let i420 = match converter.as_mut() {
            Some(c) => c.convert(data)?,
            None => data,
        };
        encoder.snapshot_i420(i420)
    }
}

fn jpeg_error(error: turbojpeg::Error) -> AppError {
    AppError::VideoError(format!("Snapshot JPEG: {error}"))
}

#[cfg(test)]
mod tests {

    use super::*;
    #[test]
    fn snapshot_preserves_native_resolution_and_padded_rows() {
        let width = 2048;
        let height = 4;
        let stride = width * 3 + 32;
        let frame = VideoFrame::from_vec(
            vec![90; stride * height],
            Resolution::new(width as u32, height as u32),
            PixelFormat::Rgb24,
            stride as u32,
            1,
        );
        let snapshot = encode_snapshot(frame, Some(80), None).unwrap();
        let header = turbojpeg::read_header(&snapshot.jpeg).unwrap();
        assert_eq!((header.width, header.height), (width, height));
        assert_eq!(
            (snapshot.width, snapshot.height),
            (width as u32, height as u32)
        );
    }
    #[test]
    fn jpeg_passthrough_and_quality_change_preserve_dimensions() {
        let resolution = Resolution::new(2048, 4);
        let raw = VideoFrame::from_vec(
            vec![80; 2048 * 4 * 3],
            resolution,
            PixelFormat::Rgb24,
            2048 * 3,
            1,
        );
        let first = encode_snapshot(raw, Some(80), None).unwrap();
        let source = VideoFrame::new(first.jpeg.clone(), resolution, PixelFormat::Mjpeg, 0, 2);
        let copied = encode_snapshot(source.clone(), None, None).unwrap();
        assert_eq!(copied.jpeg, first.jpeg);
        let changed = encode_snapshot(source, Some(60), None).unwrap();
        let header = turbojpeg::read_header(&changed.jpeg).unwrap();
        assert_eq!((header.width, header.height), (2048, 4));
    }
    #[test]
    fn width_limit_is_a_noop_at_native_size_including_explicit_quality() {
        let raw = VideoFrame::from_vec(
            (0..64 * 32 * 3).map(|n| (n * 37) as u8).collect(),
            Resolution::new(64, 32),
            PixelFormat::Rgb24,
            64 * 3,
            1,
        );
        let native = encode_snapshot(raw.clone(), Some(97), None).unwrap();
        assert_eq!(
            encode_snapshot(raw, Some(97), Some(64)).unwrap().jpeg,
            native.jpeg
        );
        let jpeg = VideoFrame::new(
            native.jpeg.clone(),
            Resolution::new(1920, 1080),
            PixelFormat::Mjpeg,
            0,
            4,
        );
        let result = encode_snapshot(jpeg, None, Some(128)).unwrap();
        assert_eq!(result.jpeg, native.jpeg);
        assert_eq!((result.width, result.height), (64, 32));
    }

    #[test]
    fn raw_and_mjpeg_resize_to_exact_width_including_odd_and_single_pixels() {
        let raw = VideoFrame::from_vec(
            vec![128; 208 * 48],
            Resolution::new(96, 48),
            PixelFormat::Yuyv,
            208,
            1,
        );
        let jpeg = encode_snapshot(raw.clone(), None, None).unwrap();
        let mjpeg = VideoFrame::new(
            jpeg.jpeg,
            Resolution::new(1920, 1080),
            PixelFormat::Mjpeg,
            0,
            4,
        );
        for frame in [raw, mjpeg] {
            for (width, height) in [(48, 24), (33, 17), (1, 1), (95, 48)] {
                let result = encode_snapshot(frame.clone(), Some(93), Some(width)).unwrap();
                let header = turbojpeg::read_header(&result.jpeg).unwrap();
                assert_eq!((result.width, result.height), (width, height));
                assert_eq!(
                    (header.width, header.height),
                    (width as usize, height as usize)
                );
                let image =
                    turbojpeg::decompress(&result.jpeg, turbojpeg::PixelFormat::RGB).unwrap();
                assert!(image.pixels.iter().all(|&v| v.abs_diff(128) < 12));
            }
        }
    }

    #[test]
    fn raw_scaling_encodes_once_at_requested_quality() {
        // Non-uniform luma makes a lossy intermediate JPEG observable.
        let mut pixels = vec![128; 64 * 32 * 3 / 2];
        for (i, y) in pixels[..64 * 32].iter_mut().enumerate() {
            *y = (i * 37 + i / 64 * 53) as u8;
        }
        let mut expected = vec![0; 32 * 16 * 3 / 2];
        libyuv::i420_scale(
            &pixels,
            64,
            32,
            &mut expected,
            32,
            16,
            libyuv::FilterMode::kFilterBox,
        )
        .unwrap();
        let reference = turbojpeg::compress_yuv(
            turbojpeg::YuvImage {
                pixels: &expected,
                width: 32,
                height: 16,
                align: 1,
                subsamp: turbojpeg::Subsamp::Sub2x2,
            },
            97,
        )
        .unwrap();
        let frame =
            VideoFrame::from_vec(pixels, Resolution::new(64, 32), PixelFormat::Yuv420, 64, 1);
        let result = encode_snapshot(frame, Some(97), Some(32)).unwrap();
        assert_eq!(result.jpeg.as_ref(), &reference[..]);
    }

    #[tokio::test]
    async fn slot_delivers_only_a_requested_new_frame() {
        let slot = SnapshotSlot::default();
        assert!(!slot.pending());
        let rx = slot.request().unwrap();
        assert!(slot.request().is_err());
        let frame = VideoFrame::from_vec(
            vec![0; 24],
            Resolution::new(4, 2),
            PixelFormat::Rgb24,
            12,
            7,
        );
        slot.publish(&frame);
        assert_eq!(rx.await.unwrap().sequence, 7);
        assert!(!slot.pending());
        let abandoned = slot.request().unwrap();
        drop(abandoned);
        assert!(slot.request().is_ok());
    }

    #[tokio::test]
    async fn snapshot_waits_past_invalid_and_unsettled_startup_jpeg() {
        let slot = SnapshotSlot::default();
        let mut rx = slot.request().unwrap();
        let resolution = Resolution::new(4, 2);
        let partial = VideoFrame::from_vec(vec![0; 128], resolution, PixelFormat::Mjpeg, 0, 3);
        slot.publish(&partial);
        assert!(matches!(
            rx.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        assert!(slot.pending());
        let raw = VideoFrame::from_vec(vec![80; 24], resolution, PixelFormat::Rgb24, 12, 2);
        let jpeg = encode_snapshot(raw, None, None).unwrap();
        let startup = VideoFrame::new(jpeg.jpeg.clone(), resolution, PixelFormat::Mjpeg, 0, 2);
        slot.publish(&startup);
        assert!(matches!(
            rx.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        let complete = VideoFrame::new(jpeg.jpeg, resolution, PixelFormat::Mjpeg, 0, 3);
        slot.publish(&complete);
        assert_eq!(rx.await.unwrap().sequence, 3);
        assert!(!slot.pending());
    }
}
