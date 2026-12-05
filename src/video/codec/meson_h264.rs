//! Meson8b H.264 encoder importing MJPEG decoder planes without a CPU copy.

use std::fs::{self, File, OpenOptions};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::time::{Duration, Instant};

use bytes::Bytes;
use nix::poll::PollFlags;
use v4l2r::bindings;
use v4l2r::ioctl::{
    self, BufferFlags, FormatIterator, MemoryConsistency, PlaneMapping, QBufPlane, QBuffer,
    QueryBuffer,
};
use v4l2r::memory::{DmaBufHandle, MemoryType, MmapHandle};
use v4l2r::{Format, QueueType};

use crate::error::{AppError, Result};

use super::mjpeg_v4l2::{buffer_timestamp_us, dequeue_buffer, MjpegDmaFrame};

const INPUT: QueueType = QueueType::VideoOutputMplane;
const OUTPUT: QueueType = QueueType::VideoCaptureMplane;
const BITSTREAM_BUFFERS: u32 = 2;
const TIMEOUT: Duration = Duration::from_millis(500);

v4l2r::nix::ioctl_readwrite!(vidioc_s_ctrl, b'V', 28, bindings::v4l2_control);

pub(crate) struct MesonH264Encoder {
    fd: Option<File>,
    output: Vec<PlaneMapping>,
    input_streaming: bool,
    output_streaming: bool,
    keyframe_requested: bool,
}

fn encoder_error(error: impl std::fmt::Display) -> AppError {
    AppError::VideoError(format!("Meson H.264 DMA-BUF: {error}"))
}

impl MesonH264Encoder {
    pub(crate) fn try_new(decoded: &Format, gop: u32) -> Result<Option<Self>> {
        for entry in fs::read_dir("/sys/class/video4linux")
            .map_err(encoder_error)?
            .flatten()
        {
            if !fs::read_to_string(entry.path().join("name"))
                .is_ok_and(|name| name.trim() == "meson-venc")
            {
                continue;
            }
            let path = Path::new("/dev").join(entry.file_name());
            let mut fd = OpenOptions::new()
                .read(true)
                .write(true)
                .custom_flags(nix::libc::O_NONBLOCK)
                .open(path)
                .map_err(encoder_error)?;
            if !FormatIterator::new(&fd, INPUT).any(|fmt| fmt.pixelformat == decoded.pixelformat) {
                continue;
            }

            let input: Format = ioctl::s_fmt(&mut fd, (INPUT, decoded)).map_err(encoder_error)?;
            if input.pixelformat != decoded.pixelformat
                || input.width != decoded.width
                || input.height != decoded.height
                || input.plane_fmt.len() != decoded.plane_fmt.len()
                || input
                    .plane_fmt
                    .iter()
                    .zip(&decoded.plane_fmt)
                    .any(|(input, decoded)| {
                        input.bytesperline != decoded.bytesperline
                            || input.sizeimage > decoded.sizeimage
                    })
            {
                return Err(encoder_error(
                    "encoder and decoder negotiated different plane layouts",
                ));
            }
            let h264 = Format {
                width: input.width,
                height: input.height,
                pixelformat: b"H264".into(),
                plane_fmt: Vec::new(),
            };
            let output: Format = ioctl::s_fmt(&mut fd, (OUTPUT, &h264)).map_err(encoder_error)?;
            if output.pixelformat != h264.pixelformat
                || output.width != input.width
                || output.height != input.height
                || output.plane_fmt.len() != 1
            {
                return Err(encoder_error("could not negotiate H.264 output"));
            }

            Self::set_control(
                &fd,
                bindings::V4L2_CID_MPEG_VIDEO_GOP_SIZE,
                gop.clamp(1, 300) as i32,
            )?;

            let input_slots: usize = ioctl::reqbufs(
                &fd,
                INPUT,
                MemoryType::DmaBuf,
                1,
                MemoryConsistency::empty(),
            )
            .map_err(encoder_error)?;
            let output_slots: usize = ioctl::reqbufs(
                &fd,
                OUTPUT,
                MemoryType::Mmap,
                BITSTREAM_BUFFERS,
                MemoryConsistency::empty(),
            )
            .map_err(encoder_error)?;
            if input_slots == 0 || output_slots == 0 {
                return Err(encoder_error("driver did not allocate encoder buffers"));
            }
            let mut mapping = Vec::with_capacity(output_slots);
            for index in 0..output_slots {
                let buf: QueryBuffer =
                    ioctl::querybuf(&fd, OUTPUT, index).map_err(encoder_error)?;
                let [plane] = buf.planes.as_slice() else {
                    return Err(encoder_error("unexpected number of bitstream planes"));
                };
                mapping
                    .push(ioctl::mmap(&fd, plane.mem_offset, plane.length).map_err(encoder_error)?);
            }

            return Ok(Some(Self {
                fd: Some(fd),
                output: mapping,
                input_streaming: false,
                output_streaming: false,
                keyframe_requested: false,
            }));
        }
        Ok(None)
    }

    fn set_control(fd: &File, id: u32, value: i32) -> Result<()> {
        let mut control = bindings::v4l2_control { id, value };
        // The fd stays open for the ioctl, and control is the matching V4L2 structure.
        unsafe { vidioc_s_ctrl(fd.as_raw_fd(), &mut control) }.map_err(encoder_error)?;
        Ok(())
    }

    pub(crate) fn request_keyframe(&mut self) {
        self.keyframe_requested = true;
    }

    fn queue_bitstream(&self, fd: &File, index: usize) -> Result<()> {
        let mut buf = QBuffer::<MmapHandle>::new(OUTPUT, index as u32);
        let mut plane = QBufPlane::new(0);
        plane.0.length = self.output[index].len() as u32;
        buf.planes.push(plane);
        ioctl::qbuf::<_, ()>(fd, buf).map_err(encoder_error)
    }

    pub(crate) fn encode(&mut self, frame: &MjpegDmaFrame, pts_ms: i64) -> Result<(Bytes, bool)> {
        let result = self.encode_inner(frame, pts_ms);
        if result.is_err() {
            // The caller may release this frame after the function returns.
            // Close the hardware queues before allowing VDEC to reuse it.
            self.close();
        }
        result
    }

    fn encode_inner(&mut self, frame: &MjpegDmaFrame, pts_ms: i64) -> Result<(Bytes, bool)> {
        let fd = self
            .fd
            .as_ref()
            .ok_or_else(|| encoder_error("encoder queues stopped"))?;
        if !self.output_streaming {
            for index in 0..self.output.len() {
                self.queue_bitstream(fd, index)?;
            }
            ioctl::streamon(fd, OUTPUT).map_err(encoder_error)?;
            self.output_streaming = true;
            ioctl::streamon(fd, INPUT).map_err(encoder_error)?;
            self.input_streaming = true;
        }
        if self.keyframe_requested {
            Self::set_control(fd, bindings::V4L2_CID_MPEG_VIDEO_FORCE_KEY_FRAME, 0)?;
            self.keyframe_requested = false;
        }

        let mut input = QBuffer::<DmaBufHandle<File>>::new(INPUT, 0)
            .set_timestamp((pts_ms / 1000) as _, ((pts_ms % 1000) * 1000) as _);
        input.flags.insert(BufferFlags::TIMESTAMP_COPY);
        for (index, fd) in frame.planes.iter().enumerate() {
            let mut plane = QBufPlane::new(frame.payloads[index] as usize);
            plane.0.length = frame.lengths[index] as u32;
            plane.0.m.fd = fd.as_raw_fd();
            input.planes.push(plane);
        }
        ioctl::qbuf::<_, ()>(fd, input).map_err(encoder_error)?;

        let deadline = Instant::now() + TIMEOUT;
        let bitstream = dequeue_buffer(fd, OUTPUT, MemoryType::Mmap, deadline, PollFlags::POLLIN)
            .map_err(encoder_error)?;
        let consumed = dequeue_buffer(fd, INPUT, MemoryType::DmaBuf, deadline, PollFlags::POLLOUT)
            .map_err(encoder_error)?;
        if consumed.index() != 0
            || (consumed.flags() | bitstream.flags()).contains(BufferFlags::ERROR)
            || buffer_timestamp_us(&bitstream) != pts_ms as u64 * 1000
        {
            return Err(encoder_error("unexpected encoder completion"));
        }
        let index = bitstream.index() as usize;
        let plane = bitstream
            .planes_iter()
            .next()
            .ok_or_else(|| encoder_error("empty bitstream"))?;
        let start = plane.data_offset.copied().unwrap_or(0) as usize;
        let end = *plane.bytesused as usize;
        let data = self
            .output
            .get(index)
            .and_then(|mapping| mapping.get(start..end))
            .filter(|data| !data.is_empty())
            .ok_or_else(|| encoder_error("invalid H.264 payload"))?;
        let data = Bytes::copy_from_slice(data);
        self.queue_bitstream(fd, index)?;
        Ok((data, bitstream.flags().contains(BufferFlags::KEYFRAME)))
    }

    fn close(&mut self) {
        let Some(fd) = self.fd.take() else {
            return;
        };
        if self.input_streaming {
            let _ = ioctl::streamoff(&fd, INPUT);
        }
        if self.output_streaming {
            let _ = ioctl::streamoff(&fd, OUTPUT);
        }
        self.output.clear();
    }
}

impl Drop for MesonH264Encoder {
    fn drop(&mut self) {
        self.close();
    }
}
