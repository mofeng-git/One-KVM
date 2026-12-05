//! MJPEG decoder for Amlogic kernels exposing a V4L2 memory-to-memory device.

use std::fs::{self, File, OpenOptions};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use nix::poll::{poll, PollFd, PollFlags, PollTimeout};
use v4l2r::ioctl::{
    self, BufferFlags, Capabilities, Capability, ExpbufFlags, FormatFlags, FormatIterator,
    IntoErrno, MemoryConsistency, PlaneMapping, QBufPlane, QBuffer, QueryBuffer, V4l2Buffer,
};
use v4l2r::memory::{MemoryType, MmapHandle};
use v4l2r::{Format, PixelFormat, PlaneLayout, QueueType};

use crate::error::{AppError, Result};
use crate::video::format::Resolution;

// Meson8b VDEC1 planar YUV420 with each eight-byte group reversed.
const MESON_YUV420M_SWAP64: &[u8; 4] = b"AM12";
const RAW_FORMATS: [[u8; 4]; 8] = [
    *b"NV12",
    *b"NM12",
    *b"YU12",
    *b"YM12",
    *b"NV21",
    *b"NM21",
    *b"YV12",
    *MESON_YUV420M_SWAP64,
];
const MESON_VDEC_CARD: &str = "meson-video-decoder";
const MESON_VDEC_BUFFERS: usize = 4;

pub(super) struct MjpegV4l2Decoder {
    fd: File,
    input: Queue,
    output: Queue,
    output_format: Format,
    resolution: Resolution,
    started: bool,
    usable: bool,
    next_timestamp_us: u64,
    exported: Option<ExportedCapture>,
}

struct ExportedCapture {
    buffers: Vec<Arc<[OwnedFd; 3]>>,
    recycle: mpsc::Sender<usize>,
    released: mpsc::Receiver<usize>,
}

/// The CAPTURE slot stays dequeued until the encoder or the mailbox releases it.
pub(crate) struct MjpegDmaFrame {
    pub(super) planes: Arc<[OwnedFd; 3]>,
    pub(super) lengths: [usize; 3],
    pub(super) payloads: [u32; 3],
    recycle: mpsc::Sender<usize>,
    index: usize,
}

impl Drop for MjpegDmaFrame {
    fn drop(&mut self) {
        let _ = self.recycle.send(self.index);
    }
}

struct Queue {
    kind: QueueType,
    buffers: Vec<Vec<PlaneMapping>>,
}

fn video_error(error: impl std::fmt::Display) -> AppError {
    AppError::VideoError(format!("Amlogic MJPEG: {error}"))
}

fn amlogic_decoder_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    [
        MESON_VDEC_CARD,
        "meson-vdec",
        "aml-vdec",
        "aml_vdec",
        "amlogic-vdec",
    ]
    .iter()
    .any(|prefix| name.trim().starts_with(prefix))
}

impl MjpegV4l2Decoder {
    pub(super) fn new(resolution: Resolution) -> Result<Self> {
        let devices = fs::read_dir("/sys/class/video4linux").map_err(video_error)?;
        let mut error = video_error("no V4L2 decoder with JPEG or MJPEG input was found");
        for entry in devices.flatten() {
            let path = entry.path();
            let name = fs::read_to_string(path.join("name")).unwrap_or_default();
            let driver = fs::read_link(path.join("device/driver")).unwrap_or_default();
            if !amlogic_decoder_name(&name)
                && !driver
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(amlogic_decoder_name)
            {
                continue;
            }
            let device = Path::new("/dev").join(entry.file_name());
            match Self::open(&device, resolution, name.trim()) {
                Ok(decoder) => {
                    tracing::debug!("Opened Amlogic MJPEG decoder {}", device.display());
                    return Ok(decoder);
                }
                Err(err) => error = err,
            }
        }
        Err(error)
    }

    fn open(device: &Path, resolution: Resolution, name: &str) -> Result<Self> {
        let mut fd = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(nix::libc::O_NONBLOCK)
            .open(device)
            .map_err(video_error)?;
        let capability: Capability = ioctl::querycap(&fd).map_err(video_error)?;
        let caps = capability.device_caps();
        let (input, output) = if caps.contains(Capabilities::VIDEO_M2M_MPLANE) {
            (QueueType::VideoOutputMplane, QueueType::VideoCaptureMplane)
        } else if caps.contains(Capabilities::VIDEO_M2M) {
            (QueueType::VideoOutput, QueueType::VideoCapture)
        } else {
            return Err(video_error(
                "decoder does not support memory-to-memory queues",
            ));
        };
        if !caps.contains(Capabilities::STREAMING) {
            return Err(video_error("decoder does not support streaming"));
        }

        let jpeg_format = FormatIterator::new(&fd, input)
            .find(|fmt| {
                (fmt.pixelformat == b"MJPG".into() || fmt.pixelformat == b"JPEG".into())
                    && !fmt.flags.contains(FormatFlags::EMULATED)
            })
            .ok_or_else(|| video_error("device does not advertise JPEG or MJPEG input"))?;
        let requested = Format {
            width: resolution.width,
            height: resolution.height,
            pixelformat: jpeg_format.pixelformat,
            plane_fmt: vec![PlaneLayout {
                sizeimage: resolution.width * resolution.height * 2,
                bytesperline: 0,
            }],
        };
        let input_format: Format =
            ioctl::s_fmt(&mut fd, (input, &requested)).map_err(video_error)?;
        if input_format.pixelformat != requested.pixelformat
            || input_format.width < requested.width
            || input_format.height < requested.height
            || input_format.plane_fmt.len() != 1
        {
            return Err(video_error("could not negotiate the JPEG input format"));
        }

        let formats: Vec<PixelFormat> = FormatIterator::new(&fd, output)
            .filter(|fmt| !fmt.flags.contains(FormatFlags::EMULATED))
            .map(|fmt| fmt.pixelformat)
            .collect();
        let output_pixel = RAW_FORMATS
            .iter()
            .map(PixelFormat::from)
            .find(|format| formats.contains(format))
            .ok_or_else(|| video_error("no supported decoded output format"))?;
        let requested = Format {
            pixelformat: output_pixel,
            plane_fmt: vec![],
            ..requested
        };
        let output_format: Format =
            ioctl::s_fmt(&mut fd, (output, &requested)).map_err(video_error)?;
        if output_format.pixelformat != output_pixel
            || output_format.width < resolution.width
            || output_format.height < resolution.height
            || !output_format.height.is_multiple_of(2)
        {
            return Err(video_error("could not negotiate the decoded output format"));
        }

        let capture_buffers = if name.eq_ignore_ascii_case(MESON_VDEC_CARD)
            || capability.card.eq_ignore_ascii_case(MESON_VDEC_CARD)
            || capability.driver == "meson-vdec"
        {
            // The Meson8b firmware cycles through four decoded picture slots.
            MESON_VDEC_BUFFERS
        } else {
            1
        };
        let input = Queue::new(&fd, input, &input_format, 1)?;
        let output = Queue::new(&fd, output, &output_format, capture_buffers)?;
        Ok(Self {
            fd,
            input,
            output,
            output_format,
            resolution,
            started: false,
            usable: true,
            next_timestamp_us: 1,
            exported: None,
        })
    }

    pub(super) fn dma_format(&self) -> Option<&Format> {
        ((self.output_format.pixelformat == b"YM12".into()
            || self.output_format.pixelformat == MESON_YUV420M_SWAP64.into())
            && self.output.kind == QueueType::VideoCaptureMplane
            && self.output.buffers.len() == MESON_VDEC_BUFFERS
            && self.output_format.plane_fmt.len() == 3)
            .then_some(&self.output_format)
    }

    pub(super) fn enable_dmabuf(&mut self) -> Result<()> {
        let flags = ExpbufFlags::CLOEXEC | ExpbufFlags::RDWR;
        let mut buffers = Vec::with_capacity(self.output.buffers.len());
        for index in 0..self.output.buffers.len() {
            buffers.push(Arc::new([
                ioctl::expbuf(&self.fd, self.output.kind, index, 0, flags).map_err(video_error)?,
                ioctl::expbuf(&self.fd, self.output.kind, index, 1, flags).map_err(video_error)?,
                ioctl::expbuf(&self.fd, self.output.kind, index, 2, flags).map_err(video_error)?,
            ]));
        }
        let (recycle, released) = mpsc::channel();
        self.exported = Some(ExportedCapture {
            buffers,
            recycle,
            released,
        });
        Ok(())
    }

    pub(super) fn decode_into(&mut self, jpeg: &[u8], nv12: &mut Vec<u8>) -> Result<()> {
        let (output, _) = self.decode_frame(jpeg)?;
        let result = self.copy_nv12(&output, nv12);
        self.recycle_capture(output.index() as usize)?;
        result
    }

    pub(super) fn decode_dmabuf(&mut self, jpeg: &[u8]) -> Result<MjpegDmaFrame> {
        let Some(exported) = &self.exported else {
            return Err(video_error("DMA-BUF capture is not initialized"));
        };
        for index in exported.released.try_iter() {
            if let Err(error) = self.output.enqueue(&self.fd, index, 0, None) {
                self.usable = false;
                return Err(error);
            }
        }

        let (output, timestamp) = self.decode_frame(jpeg)?;
        let index = output.index() as usize;
        let lengths = std::array::from_fn(|plane| self.output.buffers[index][plane].len());
        let mut payloads = [0; 3];
        let valid = buffer_timestamp_us(&output) == timestamp
            && output.planes_iter().count() == payloads.len()
            && output.planes_iter().zip(&mut payloads).zip(lengths).all(
                |((plane, payload), length)| {
                    *payload = *plane.bytesused;
                    plane.data_offset.copied().unwrap_or(0) == 0
                        && (*payload as usize) <= length
                        && *payload != 0
                },
            );
        if !valid {
            self.recycle_capture(index)?;
            return Err(video_error(
                "decoded DMA-BUF frame has an invalid timestamp or layout",
            ));
        }

        let exported = self.exported.as_ref().expect("DMA-BUF capture initialized");
        self.usable = true;
        Ok(MjpegDmaFrame {
            planes: exported.buffers[index].clone(),
            lengths,
            payloads,
            recycle: exported.recycle.clone(),
            index,
        })
    }

    fn recycle_capture(&mut self, index: usize) -> Result<()> {
        self.output.enqueue(&self.fd, index, 0, None)?;
        self.usable = true;
        Ok(())
    }

    fn decode_frame(&mut self, jpeg: &[u8]) -> Result<(V4l2Buffer, u64)> {
        if !self.usable {
            return Err(video_error("decoder queue is unusable after an I/O error"));
        }
        let input = self.input.buffers[0][0]
            .get_mut(..jpeg.len())
            .ok_or_else(|| video_error("JPEG frame exceeds the input buffer"))?;
        input.copy_from_slice(jpeg);

        // If an I/O operation fails, the driver may still own the queued
        // buffers. Leave them untouched until this decoder is dropped.
        self.usable = false;
        if !self.started {
            for index in 0..self.output.buffers.len() {
                self.output.enqueue(&self.fd, index, 0, None)?;
            }
        }
        let timestamp = self.next_timestamp_us;
        self.next_timestamp_us += 1;
        self.input.enqueue(
            &self.fd,
            0,
            jpeg.len(),
            Some(Duration::from_micros(timestamp)),
        )?;
        if !self.started {
            ioctl::streamon(&self.fd, self.output.kind).map_err(video_error)?;
            self.started = true;
            ioctl::streamon(&self.fd, self.input.kind).map_err(video_error)?;
        }
        let deadline = Instant::now() + Duration::from_millis(500);
        let output = self.output.dequeue(&self.fd, deadline, PollFlags::POLLIN)?;
        let input = self.input.dequeue(&self.fd, deadline, PollFlags::POLLOUT)?;
        if output.flags().contains(BufferFlags::ERROR) || input.flags().contains(BufferFlags::ERROR)
        {
            self.recycle_capture(output.index() as usize)?;
            return Err(video_error("decoder rejected the JPEG frame"));
        }
        Ok((output, timestamp))
    }

    fn copy_nv12(&self, output: &V4l2Buffer, nv12: &mut Vec<u8>) -> Result<()> {
        let mappings = &self.output.buffers[output.index() as usize];
        if output.planes_iter().count() != mappings.len() {
            return Err(video_error("unexpected decoded plane count"));
        }
        let planes: Vec<&[u8]> = output
            .planes_iter()
            .zip(mappings)
            .map(|(plane, mapping)| {
                mapping
                    .get(
                        plane.data_offset.copied().unwrap_or(0) as usize..*plane.bytesused as usize,
                    )
                    .ok_or_else(|| video_error("invalid decoded plane length"))
            })
            .collect::<Result<_>>()?;

        copy_nv12(&self.output_format, self.resolution, &planes, nv12)
    }
}

impl Drop for MjpegV4l2Decoder {
    fn drop(&mut self) {
        if self.started {
            let _ = ioctl::streamoff(&self.fd, self.input.kind);
            let _ = ioctl::streamoff(&self.fd, self.output.kind);
        }
    }
}

fn copy_nv12(
    format: &Format,
    resolution: Resolution,
    planes: &[&[u8]],
    nv12: &mut Vec<u8>,
) -> Result<()> {
    let width = resolution.width as usize;
    let height = resolution.height as usize;
    let coded_height = format.height as usize;
    let strides: Vec<usize> = format
        .plane_fmt
        .iter()
        .map(|plane| plane.bytesperline as usize)
        .collect();
    let layout = || video_error("invalid decoded plane layout");
    let [first, rest @ ..] = planes else {
        return Err(layout());
    };
    let [y_stride, strides @ ..] = strides.as_slice() else {
        return Err(layout());
    };
    let y_len = y_stride.checked_mul(coded_height).ok_or_else(layout)?;

    nv12.resize(width * height * 3 / 2, 0);
    let (luma, chroma) = nv12.split_at_mut(width * height);
    if format.pixelformat == MESON_YUV420M_SWAP64.into() {
        let ([u, v], [u_stride, v_stride]) = (rest, strides) else {
            return Err(layout());
        };
        validate_plane(first, *y_stride, width.next_multiple_of(8), height)?;
        validate_plane(u, *u_stride, (width / 2).next_multiple_of(8), height / 2)?;
        validate_plane(v, *v_stride, (width / 2).next_multiple_of(8), height / 2)?;
        for (source, target) in first.chunks(*y_stride).zip(luma.chunks_exact_mut(width)) {
            for (x, value) in target.iter_mut().enumerate() {
                *value = source[x ^ 7];
            }
        }
        for ((u, v), target) in u
            .chunks(*u_stride)
            .zip(v.chunks(*v_stride))
            .zip(chroma.chunks_exact_mut(width))
        {
            for (x, pair) in target.chunks_exact_mut(2).enumerate() {
                pair.copy_from_slice(&[u[x ^ 7], v[x ^ 7]]);
            }
        }
        return Ok(());
    }
    let planar = [b"YU12", b"YM12", b"YV12"]
        .iter()
        .any(|fourcc| format.pixelformat == (*fourcc).into());
    if planar {
        let ([u, v], [u_stride, v_stride]) = match (rest, strides) {
            ([u, v], [u_stride, v_stride]) => ([*u, *v], [*u_stride, *v_stride]),
            ([], []) => {
                let uv_stride = y_stride / 2;
                let tail = first.get(y_len..).ok_or_else(layout)?;
                let (u, v) = tail
                    .split_at_checked(uv_stride * (coded_height / 2))
                    .ok_or_else(layout)?;
                ([u, v], [uv_stride, uv_stride])
            }
            _ => return Err(layout()),
        };
        let (u, v, u_stride, v_stride) = if format.pixelformat == b"YV12".into() {
            (v, u, v_stride, u_stride)
        } else {
            (u, v, u_stride, v_stride)
        };
        validate_plane(first, *y_stride, width, height)?;
        validate_plane(u, u_stride, width / 2, height / 2)?;
        validate_plane(v, v_stride, width / 2, height / 2)?;
        return libyuv::i420_to_nv12_planar(
            first,
            *y_stride as i32,
            u,
            u_stride as i32,
            v,
            v_stride as i32,
            nv12,
            width as i32,
            height as i32,
        )
        .map_err(video_error);
    }

    let (uv, uv_stride) = match (rest, strides) {
        ([uv], [stride]) => (*uv, *stride),
        ([], []) => (first.get(y_len..).ok_or_else(layout)?, *y_stride),
        _ => return Err(layout()),
    };
    validate_plane(first, *y_stride, width, height)?;
    for (source, target) in first.chunks(*y_stride).zip(luma.chunks_exact_mut(width)) {
        target.copy_from_slice(&source[..width]);
    }
    let vu = format.pixelformat == b"NV21".into() || format.pixelformat == b"NM21".into();
    validate_plane(uv, uv_stride, width, height / 2)?;
    for (source, target) in uv.chunks(uv_stride).zip(chroma.chunks_exact_mut(width)) {
        target.copy_from_slice(&source[..width]);
        if vu {
            for pair in target.chunks_exact_mut(2) {
                pair.swap(0, 1);
            }
        }
    }
    Ok(())
}

fn validate_plane(data: &[u8], stride: usize, width: usize, height: usize) -> Result<()> {
    if stride < width
        || stride > i32::MAX as usize
        || (height - 1)
            .checked_mul(stride)
            .and_then(|last| last.checked_add(width))
            .is_none_or(|bytes| bytes > data.len())
    {
        return Err(video_error("decoded plane is truncated"));
    }
    Ok(())
}

impl Queue {
    fn new(fd: &File, kind: QueueType, format: &Format, requested: usize) -> Result<Self> {
        let count: usize = ioctl::reqbufs(
            fd,
            kind,
            MemoryType::Mmap,
            requested as u32,
            MemoryConsistency::empty(),
        )
        .map_err(video_error)?;
        if count < requested {
            return Err(video_error(format!(
                "decoder allocated {count} of {requested} required buffers"
            )));
        }
        let mut buffers = Vec::with_capacity(count);
        for index in 0..count {
            let query: QueryBuffer = ioctl::querybuf(fd, kind, index).map_err(video_error)?;
            if query.planes.is_empty() || query.planes.len() != format.plane_fmt.len() {
                return Err(video_error("unexpected decoder plane count"));
            }
            let planes = query
                .planes
                .iter()
                .map(|plane| ioctl::mmap(fd, plane.mem_offset, plane.length).map_err(video_error))
                .collect::<Result<_>>()?;
            buffers.push(planes);
        }
        Ok(Self { kind, buffers })
    }

    fn enqueue(
        &self,
        fd: &File,
        index: usize,
        bytes_used: usize,
        timestamp: Option<Duration>,
    ) -> Result<()> {
        let mut buffer = QBuffer::<MmapHandle>::new(self.kind, index as u32);
        if let Some(timestamp) = timestamp {
            buffer.flags.insert(BufferFlags::TIMESTAMP_COPY);
            buffer = buffer.set_timestamp(timestamp.as_secs() as _, timestamp.subsec_micros() as _);
        }
        buffer.planes = self.buffers[index]
            .iter()
            .map(|mapping| {
                let mut plane = QBufPlane::new(bytes_used);
                plane.0.length = mapping.len() as u32;
                plane
            })
            .collect();
        ioctl::qbuf::<_, ()>(fd, buffer).map_err(video_error)
    }

    fn dequeue(&self, fd: &File, deadline: Instant, flags: PollFlags) -> Result<V4l2Buffer> {
        dequeue_buffer(fd, self.kind, MemoryType::Mmap, deadline, flags)
            .map_err(video_error)
            .and_then(|buffer| {
                if (buffer.index() as usize) < self.buffers.len() {
                    Ok(buffer)
                } else {
                    Err(video_error("unexpected buffer index"))
                }
            })
    }
}

pub(super) fn buffer_timestamp_us(buffer: &V4l2Buffer) -> u64 {
    let timestamp = buffer.timestamp();
    timestamp.tv_sec.max(0) as u64 * 1_000_000 + timestamp.tv_usec.max(0) as u64
}

pub(super) fn dequeue_buffer(
    fd: &File,
    kind: QueueType,
    memory: MemoryType,
    deadline: Instant,
    flags: PollFlags,
) -> std::result::Result<V4l2Buffer, String> {
    loop {
        match ioctl::dqbuf::<V4l2Buffer>(fd, kind, memory) {
            Ok(buffer) => return Ok(buffer),
            Err(err) => {
                let message = err.to_string();
                if err.into_errno() != nix::errno::Errno::EAGAIN as i32 {
                    return Err(message);
                }
            }
        }
        let timeout = PollTimeout::try_from(deadline.saturating_duration_since(Instant::now()))
            .map_err(|err| err.to_string())?;
        let mut fds = [PollFd::new(fd.as_fd(), flags)];
        if timeout == PollTimeout::ZERO
            || poll(&mut fds, timeout).map_err(|err| err.to_string())? == 0
        {
            return Err(format!("{kind:?} timed out"));
        }
        if fds[0].revents().is_some_and(|ready| !ready.contains(flags)) {
            return Err(format!("{kind:?} reported a queue error"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dmabuf_capture_slot_is_recycled_when_the_last_owner_releases_the_frame() {
        let (recycle, released) = mpsc::channel();
        let planes = std::array::from_fn(|_| File::open("/dev/null").unwrap().into());
        let frame = MjpegDmaFrame {
            planes: Arc::new(planes),
            lengths: [0; 3],
            payloads: [0; 3],
            recycle,
            index: 2,
        };

        assert!(matches!(
            released.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
        drop(frame);
        assert_eq!(released.try_recv().unwrap(), 2);
    }

    #[test]
    fn recognizes_the_meson8b_decoder_without_probing_capture_or_encoder_nodes() {
        assert!(amlogic_decoder_name("meson-video-decoder\n"));
        assert!(amlogic_decoder_name("meson-vdec"));
        assert!(!amlogic_decoder_name("meson-venc"));
        assert!(!amlogic_decoder_name("USB3 PLUS Video"));
    }

    #[test]
    fn copies_meson8b_multiplanar_formats_with_padding() {
        let resolution = Resolution::new(2, 2);
        let luma = [1, 2, 0, 0, 3, 4, 0, 0];
        let uv = [5, 6, 0, 0];
        let u = [5, 0];
        let v = [6, 0];
        let mut nv12 = Vec::new();

        for (pixel, planes, strides) in [
            (b"NM12", [&luma[..], &uv].as_slice(), &[4, 4][..]),
            (b"YM12", [&luma[..], &u, &v].as_slice(), &[4, 2, 2][..]),
        ] {
            let format = Format {
                pixelformat: pixel.into(),
                width: 4,
                height: 2,
                plane_fmt: strides
                    .iter()
                    .map(|&bytesperline| PlaneLayout {
                        bytesperline,
                        sizeimage: 0,
                    })
                    .collect(),
            };
            copy_nv12(&format, resolution, planes, &mut nv12).unwrap();
            assert_eq!(nv12, [1, 2, 3, 4, 5, 6]);
        }
    }

    #[test]
    fn copies_meson8b_native_byte_order_with_cropped_rows() {
        let format = Format {
            width: 16,
            height: 2,
            pixelformat: MESON_YUV420M_SWAP64.into(),
            plane_fmt: [16, 8, 8]
                .map(|bytesperline| PlaneLayout {
                    bytesperline,
                    sizeimage: 0,
                })
                .to_vec(),
        };
        let mut y = [0; 32];
        y[..8].copy_from_slice(&[8, 7, 6, 5, 4, 3, 2, 1]);
        y[16..24].copy_from_slice(&[18, 17, 16, 15, 14, 13, 12, 11]);
        let u = [0, 0, 0, 0, 0, 0, 22, 21];
        let v = [0, 0, 0, 0, 0, 0, 32, 31];
        let resolution = Resolution::new(4, 2);
        let mut nv12 = Vec::new();

        copy_nv12(&format, resolution, &[&y, &u, &v], &mut nv12).unwrap();
        assert_eq!(nv12, [1, 2, 3, 4, 11, 12, 13, 14, 21, 31, 22, 32]);
        assert!(copy_nv12(&format, resolution, &[&y, &u[..7], &v], &mut nv12).is_err());
    }

    #[test]
    fn converts_strided_planar_output_and_rejects_missing_chroma() {
        let format = Format {
            width: 4,
            height: 4,
            pixelformat: b"YU12".into(),
            plane_fmt: vec![PlaneLayout {
                bytesperline: 4,
                sizeimage: 24,
            }],
        };
        let plane = [
            1, 2, 0, 0, 3, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 5, 0, 0, 0, 6, 0, 0, 0,
        ];
        let resolution = Resolution::new(2, 2);
        let mut nv12 = Vec::new();
        copy_nv12(&format, resolution, &[&plane], &mut nv12).unwrap();
        assert_eq!(nv12, [1, 2, 3, 4, 5, 6]);
        assert!(copy_nv12(&format, resolution, &[&plane[..20]], &mut nv12).is_err());
    }
}
