//! Experimental userspace UVC bulk and isochronous capture with early JPEG chunk delivery.
//!
//! The default V4L2/uvcvideo path only returns a frame after uvcvideo has seen
//! the end of the frame.  The capture card used here sends a 1080p MJPEG frame
//! over almost the whole frame interval as a sequence of UVC bulk payloads.
//! Reading the bulk endpoint directly lets us forward already-received JPEG
//! bytes to HTTP clients while the rest of the frame is still arriving on USB.

use std::collections::VecDeque;
use std::ffi::{c_char, c_int, c_uint, c_void, CStr, CString};
use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use bytes::Bytes;
use parking_lot::Mutex;
use tracing::{debug, info};

use crate::video::format::{PixelFormat, Resolution};

const UVC_STREAM_EOH: u8 = 1 << 7;
const UVC_STREAM_ERR: u8 = 1 << 6;
const UVC_STREAM_SCR: u8 = 1 << 3;
const UVC_STREAM_PTS: u8 = 1 << 2;
const UVC_STREAM_EOF: u8 = 1 << 1;
const UVC_STREAM_FID: u8 = 1;

const LIBUSB_TRANSFER_COMPLETED: c_int = 0;
const LIBUSB_TRANSFER_TYPE_ISO: u8 = 1;
// 16 high-speed microframes per callback (2 ms).
const ISO_PACKETS: usize = 16;
const LIBUSB_TRANSFER_TYPE_BULK: u8 = 2;
const LIBUSB_ERROR_INTERRUPTED: c_int = -10;

const DEFAULT_VID: u16 = 0x345f;
const DEFAULT_PID: u16 = 0x2131;
const STREAMING_INTERFACE: c_int = 1;
const STREAMING_ENDPOINT: u8 = 0x83;
const VIDEO_CONTROL_INTERFACE: u16 = 1;

/// 8 KiB matches the chunk size validated in the previous MS2109 experiment:
/// small enough to overlap a growing share of network transfer, large enough
/// that callback/HTTP overhead stays modest on the ARMv7/AArch64 target.
const URB_BUFFER_SIZE: usize = 8192;

#[derive(Debug, Clone)]
pub enum UsbBulkEvent {
    FrameStart { sequence: u64 },
    Chunk { sequence: u64, data: Bytes },
    FrameComplete { sequence: u64, jpeg: Vec<u8> },
    FrameAborted { sequence: u64 },
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct IsoPacket {
    length: c_uint,
    actual_length: c_uint,
    status: c_int,
}

#[repr(C)]
struct LibusbTransfer {
    dev_handle: *mut c_void,
    flags: u8,
    endpoint: u8,
    type_: u8,
    timeout: c_uint,
    status: c_int,
    length: c_int,
    actual_length: c_int,
    callback: Option<unsafe extern "C" fn(*mut LibusbTransfer)>,
    user_data: *mut c_void,
    buffer: *mut u8,
    num_iso_packets: c_int,
    // Flexible array begins before the struct's trailing alignment padding.
    iso_packet_desc: [IsoPacket; 0],
}

struct LibusbApi {
    // Keep the dlopen handle alive for the process lifetime.
    _handle: *mut c_void,
    init: unsafe extern "C" fn(*mut *mut c_void) -> c_int,
    exit: unsafe extern "C" fn(*mut c_void),
    get_device_list: unsafe extern "C" fn(*mut c_void, *mut *mut *mut c_void) -> isize,
    free_device_list: unsafe extern "C" fn(*mut *mut c_void, c_int),
    open: unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> c_int,
    get_bus_number: unsafe extern "C" fn(*mut c_void) -> u8,
    get_device_address: unsafe extern "C" fn(*mut c_void) -> u8,
    close: unsafe extern "C" fn(*mut c_void),
    set_auto_detach_kernel_driver: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
    claim_interface: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
    release_interface: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
    set_interface_alt_setting: unsafe extern "C" fn(*mut c_void, c_int, c_int) -> c_int,
    control_transfer:
        unsafe extern "C" fn(*mut c_void, u8, u8, u16, u16, *mut c_void, u16, c_uint) -> c_int,
    alloc_transfer: unsafe extern "C" fn(c_int) -> *mut LibusbTransfer,
    free_transfer: unsafe extern "C" fn(*mut LibusbTransfer),
    submit_transfer: unsafe extern "C" fn(*mut LibusbTransfer) -> c_int,
    cancel_transfer: unsafe extern "C" fn(*mut LibusbTransfer) -> c_int,
    handle_events_timeout: unsafe extern "C" fn(*mut c_void, *mut libc::timeval) -> c_int,
    error_name: unsafe extern "C" fn(c_int) -> *const c_char,
}

// All entries are immutable function pointers after dlopen; libusb itself is
// designed to be called from multiple threads.
unsafe impl Send for LibusbApi {}
unsafe impl Sync for LibusbApi {}

static LIBUSB: OnceLock<Result<Arc<LibusbApi>, String>> = OnceLock::new();

fn libusb_api() -> Result<&'static Arc<LibusbApi>, String> {
    match LIBUSB.get_or_init(load_libusb) {
        Ok(api) => Ok(api),
        Err(error) => Err(error.clone()),
    }
}

fn load_symbol<T: Copy>(handle: *mut c_void, name: &str) -> Result<T, String> {
    let c_name = CString::new(name).map_err(|_| "invalid libusb symbol".to_string())?;
    let symbol = unsafe { libc::dlsym(handle, c_name.as_ptr()) };
    if symbol.is_null() {
        return Err(format!("libusb symbol not found: {name}"));
    }
    Ok(unsafe { std::mem::transmute_copy::<*mut c_void, T>(&symbol) })
}

fn load_libusb() -> Result<Arc<LibusbApi>, String> {
    let library = CString::new("libusb-1.0.so.0").expect("static string");
    let handle = unsafe { libc::dlopen(library.as_ptr(), libc::RTLD_NOW) };
    if handle.is_null() {
        return Err("libusb-1.0.so.0 not found".to_string());
    }
    let api = LibusbApi {
        _handle: handle,
        init: load_symbol(handle, "libusb_init")?,
        exit: load_symbol(handle, "libusb_exit")?,
        get_device_list: load_symbol(handle, "libusb_get_device_list")?,
        free_device_list: load_symbol(handle, "libusb_free_device_list")?,
        open: load_symbol(handle, "libusb_open")?,
        get_bus_number: load_symbol(handle, "libusb_get_bus_number")?,
        get_device_address: load_symbol(handle, "libusb_get_device_address")?,
        close: load_symbol(handle, "libusb_close")?,
        set_auto_detach_kernel_driver: load_symbol(handle, "libusb_set_auto_detach_kernel_driver")?,
        claim_interface: load_symbol(handle, "libusb_claim_interface")?,
        release_interface: load_symbol(handle, "libusb_release_interface")?,
        set_interface_alt_setting: load_symbol(handle, "libusb_set_interface_alt_setting")?,
        control_transfer: load_symbol(handle, "libusb_control_transfer")?,
        alloc_transfer: load_symbol(handle, "libusb_alloc_transfer")?,
        free_transfer: load_symbol(handle, "libusb_free_transfer")?,
        submit_transfer: load_symbol(handle, "libusb_submit_transfer")?,
        cancel_transfer: load_symbol(handle, "libusb_cancel_transfer")?,
        handle_events_timeout: load_symbol(handle, "libusb_handle_events_timeout")?,
        error_name: load_symbol(handle, "libusb_error_name")?,
    };
    Ok(Arc::new(api))
}

fn error_name(api: &LibusbApi, code: c_int) -> String {
    let ptr = unsafe { (api.error_name)(code) };
    if ptr.is_null() {
        return code.to_string();
    }
    unsafe { CStr::from_ptr(ptr) }
        .to_string_lossy()
        .into_owned()
}

fn env_truthy(name: &str) -> bool {
    std::env::var(name).is_ok_and(|value| {
        let value = value.trim();
        !value.is_empty()
            && !matches!(
                value.to_ascii_lowercase().as_str(),
                "0" | "false" | "no" | "off"
            )
    })
}

fn configured_vid_pid() -> (u16, u16) {
    let parse = |name: &str, default: u16| {
        std::env::var(name)
            .ok()
            .and_then(|value| u16::from_str_radix(value.trim().trim_start_matches("0x"), 16).ok())
            .unwrap_or(default)
    };
    (
        parse("ONE_KVM_USB_BULK_VID", DEFAULT_VID),
        parse("ONE_KVM_USB_BULK_PID", DEFAULT_PID),
    )
}

fn usb_parent(path: &Path) -> Option<std::path::PathBuf> {
    let node = path.canonicalize().ok()?;
    let sys = Path::new("/sys/class/video4linux").join(node.file_name()?);
    Some(sys.join("device").canonicalize().ok()?.parent()?.to_owned())
}

fn read_attr(base: &Path, attr: &str) -> Option<String> {
    Some(
        std::fs::read_to_string(base.join(attr))
            .ok()?
            .trim()
            .to_owned(),
    )
}

// MS2109 exposes no active endpoint at alt 0. Check the raw USB
// descriptors for its streaming interface before detaching uvcvideo.
fn iso_alt(descriptors: &[u8], size: usize) -> Option<u8> {
    let mut rest = descriptors;
    let mut alt = None;
    while rest.len() >= 2 {
        let n = usize::from(rest[0]);
        if n < 2 || n > rest.len() {
            return None;
        }
        let (d, next) = rest.split_at(n);
        rest = next;
        match d[1] {
            4 if n >= 9 => alt = (d[2] == 1 && d[3] != 0 && d[5..7] == [14, 2]).then_some(d[3]),
            5 if n >= 7
                && alt.is_some()
                && d[2] == STREAMING_ENDPOINT
                && d[3] & 3 == 1
                && d[6] == 1 =>
            {
                let w = u16::from_le_bytes([d[4], d[5]]);
                if matches!((w, size), (0x1400, 3072) | (0x0c00, 2048)) {
                    return alt;
                }
            }
            _ => {}
        }
    }
    None
}

fn ids(base: &Path) -> Option<(u16, u16)> {
    let hex = |name| u16::from_str_radix(&read_attr(base, name)?, 16).ok();
    Some((hex("idVendor")?, hex("idProduct")?))
}

pub(crate) fn supported(path: &Path) -> bool {
    let Some(base) = usb_parent(path) else {
        return false;
    };
    if read_attr(&base, "speed").as_deref() != Some("480")
        || read_attr(&base, "bcdDevice").as_deref() != Some("2100")
        || libusb_api().is_err()
    {
        return false;
    }
    match ids(&base) {
        Some((0x534d, 0x2109)) => std::fs::read(base.join("descriptors"))
            .is_ok_and(|d| iso_alt(&d, 3072).is_some() && iso_alt(&d, 2048).is_some()),
        Some((DEFAULT_VID, DEFAULT_PID)) => {
            let Some(port) = base.file_name().and_then(|s| s.to_str()) else {
                return false;
            };
            let ep = base.join(format!("{port}:1.1/ep_83"));
            read_attr(&ep, "type").as_deref() == Some("Bulk")
                && read_attr(&ep, "wMaxPacketSize").as_deref() == Some("0200")
        }
        _ => false,
    }
}

pub fn should_use(
    device_path: &Path,
    format: PixelFormat,
    resolution: Resolution,
    enabled: bool,
) -> bool {
    if format != PixelFormat::Mjpeg {
        return false;
    }
    if env_truthy("ONE_KVM_USB_BULK")
        && (env_truthy("ONE_KVM_USB_BULK_FORCE")
            || usb_parent(device_path).and_then(|base| ids(&base)) == Some(configured_vid_pid()))
    {
        return true;
    }
    enabled
        && matches!(
            (resolution.width, resolution.height),
            (1920, 1080) | (1280, 720)
        )
        && supported(device_path)
}

fn frame_index_for(resolution: Resolution) -> Option<u8> {
    match (resolution.width, resolution.height) {
        (1920, 1080) => Some(1),
        (1600, 1200) => Some(2),
        (1360, 768) => Some(3),
        (1280, 1024) => Some(4),
        (1280, 960) => Some(5),
        (1280, 720) => Some(6),
        (1024, 768) => Some(7),
        (800, 600) => Some(8),
        (720, 576) => Some(9),
        (720, 480) => Some(10),
        (640, 480) => Some(11),
        _ => None,
    }
}

fn warmup_frames() -> usize {
    std::env::var("ONE_KVM_USB_BULK_WARMUP_FRAMES")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(2)
}

struct FrameState {
    active: bool,
    skip: bool,
    validated: bool,
    error: bool,
    fid: u8,
    sequence: u64,
    sent: usize,
    buf: Vec<u8>,
}

impl FrameState {
    fn idle() -> Self {
        Self {
            active: false,
            skip: false,
            validated: false,
            error: false,
            fid: 0,
            sequence: 0,
            sent: 0,
            buf: Vec::new(),
        }
    }
}

struct BulkParser {
    max_payload: usize,
    synced: bool,
    sync_tail: Vec<u8>,
    in_payload: bool,
    payload_flags: u8,
    payload_pts: Option<[u8; 4]>,
    payload_remaining: usize,
    partial_header: Vec<u8>,
    frame: FrameState,
    next_sequence: u64,
    skip_frames: usize,
}

impl BulkParser {
    fn new(max_payload: usize, skip_frames: usize) -> Self {
        Self {
            max_payload: max_payload.max(2),
            synced: false,
            sync_tail: Vec::new(),
            in_payload: false,
            payload_flags: 0,
            payload_pts: None,
            payload_remaining: 0,
            partial_header: Vec::new(),
            frame: FrameState::idle(),
            next_sequence: 0,
            skip_frames,
        }
    }

    fn process_iso(&mut self, packet: &[u8], status: c_int, events: &mut VecDeque<UsbBulkEvent>) {
        if status != 0 {
            self.frame.error = true;
            return;
        }
        if packet.is_empty() {
            return;
        }
        let n = usize::from(packet[0]);
        if n < 2 || n > packet.len() {
            self.frame.error = true;
            return;
        }
        self.start_payload(&packet[..n], events);
        self.process_payload_data(&packet[n..], false, events);
        self.end_payload(events);
    }

    fn process_urb(&mut self, data: &[u8], short: bool, events: &mut VecDeque<UsbBulkEvent>) {
        if !self.synced {
            self.try_sync(data, short, events);
        } else {
            self.process_synced(data, short, events);
        }
        self.flush_chunk(events);
    }

    fn try_sync(&mut self, data: &[u8], short: bool, events: &mut VecDeque<UsbBulkEvent>) {
        let mut combined = Vec::with_capacity(self.sync_tail.len() + data.len());
        combined.extend_from_slice(&self.sync_tail);
        self.sync_tail.clear();
        combined.extend_from_slice(data);

        // A frame always starts with a UVC payload header followed directly by
        // the JPEG SOI marker.  The header length is 12 bytes for this device's
        // UVC 1.0 PTS+SCR header.  Requiring both avoids matching compressed
        // data containing a byte pair that resembles a header.
        let mut found = None;
        if combined.len() >= 14 {
            for index in 0..=combined.len() - 14 {
                let header = &combined[index..index + 12];
                let flags = header[1];
                let valid_header = header[0] == 12
                    && (flags & (UVC_STREAM_EOH | UVC_STREAM_PTS | UVC_STREAM_SCR))
                        == (UVC_STREAM_EOH | UVC_STREAM_PTS | UVC_STREAM_SCR)
                    && (flags & UVC_STREAM_EOF) == 0
                    && (flags & UVC_STREAM_ERR) == 0;
                if valid_header && combined[index + 12] == 0xFF && combined[index + 13] == 0xD8 {
                    found = Some(index);
                    break;
                }
            }
        }

        let Some(index) = found else {
            if !short {
                let keep = combined.len().min(13);
                self.sync_tail
                    .extend_from_slice(&combined[combined.len() - keep..]);
            } else {
                self.sync_tail.clear();
            }
            return;
        };

        debug!("USB bulk capture synchronized on UVC header + JPEG SOI");
        self.synced = true;
        let header = combined[index..index + 12].to_vec();
        self.start_payload(&header, events);
        let rest = &combined[index + 12..];
        self.process_synced(rest, short, events);
    }

    fn process_synced(&mut self, data: &[u8], short: bool, events: &mut VecDeque<UsbBulkEvent>) {
        let mut cursor = 0usize;
        while cursor < data.len() {
            if !self.in_payload {
                // Finish/collect a header that may straddle a bulk URB boundary.
                if self.partial_header.is_empty() {
                    let remaining = &data[cursor..];
                    let header_len = remaining[0] as usize;
                    if header_len < 2 || header_len > 64 {
                        debug!(
                            "USB bulk capture lost UVC header sync (len={}), resyncing",
                            header_len
                        );
                        self.synced = false;
                        self.sync_tail.extend_from_slice(&data[cursor..]);
                        return;
                    }
                    if remaining.len() < header_len {
                        self.partial_header.extend_from_slice(remaining);
                        break;
                    }
                    let header = remaining[..header_len].to_vec();
                    self.start_payload(&header, events);
                    cursor += header_len;
                } else {
                    let need = self.partial_header[0] as usize;
                    if self.partial_header.len() < need {
                        let take = (need - self.partial_header.len()).min(data.len() - cursor);
                        self.partial_header
                            .extend_from_slice(&data[cursor..cursor + take]);
                        cursor += take;
                        if self.partial_header.len() < need {
                            break;
                        }
                    }
                    let header = std::mem::take(&mut self.partial_header);
                    self.start_payload(&header, events);
                }
                continue;
            }

            if self.payload_remaining == 0 {
                self.end_payload(events);
                continue;
            }
            let take = self.payload_remaining.min(data.len() - cursor);
            self.process_payload_data(
                &data[cursor..cursor + take],
                short && cursor + take == data.len(),
                events,
            );
            cursor += take;
            self.payload_remaining -= take;
            if self.payload_remaining == 0 {
                self.end_payload(events);
            }
        }

        if short {
            if self.in_payload {
                self.end_payload(events);
            }
            self.partial_header.clear();
        }
    }

    fn start_payload(&mut self, header: &[u8], events: &mut VecDeque<UsbBulkEvent>) {
        let header_len = header[0] as usize;
        let flags = header[1];
        let fid = flags & UVC_STREAM_FID;
        self.in_payload = true;
        self.payload_flags = flags;
        self.payload_pts = if header.len() == 12 && flags & !1 == 0x8c {
            Some(header[2..6].try_into().unwrap())
        } else {
            None
        };
        self.payload_remaining = self.max_payload.saturating_sub(header_len);

        if self.frame.active && fid != self.frame.fid {
            self.finish_frame(events);
        }
        if !self.frame.active {
            self.begin_frame(fid);
        }
        if flags & UVC_STREAM_ERR != 0 {
            self.frame.error = true;
        }
    }

    fn begin_frame(&mut self, fid: u8) {
        if self.skip_frames > 0 {
            self.skip_frames -= 1;
            self.frame = FrameState {
                active: true,
                skip: true,
                validated: false,
                error: false,
                fid,
                sequence: 0,
                sent: 0,
                buf: Vec::new(),
            };
            return;
        }
        self.next_sequence = self.next_sequence.wrapping_add(1).max(1);
        self.frame = FrameState {
            active: true,
            skip: false,
            validated: false,
            error: false,
            fid,
            sequence: self.next_sequence,
            sent: 0,
            buf: Vec::with_capacity(220 * 1024),
        };
    }

    fn process_payload_data(
        &mut self,
        data: &[u8],
        short_end: bool,
        events: &mut VecDeque<UsbBulkEvent>,
    ) {
        let frame = &mut self.frame;
        if data.is_empty() || !frame.active || frame.skip || frame.error {
            return;
        }
        if frame.buf.len().saturating_add(data.len()) > 8 * 1024 * 1024 {
            frame.error = true;
            return;
        }
        frame.buf.extend_from_slice(data);
        if !frame.validated {
            if frame.buf.len() < 2 {
                return;
            }
            if !frame.buf.starts_with(&[0xff, 0xd8]) {
                frame.buf.clear();
                frame.skip = true;
                return;
            }
            frame.validated = true;
            events.push_back(UsbBulkEvent::FrameStart {
                sequence: frame.sequence,
            });
        }
        // An appended EOF is a single short USB packet. It may be the
        // entire final URB, with the EOI in the preceding full URB.
        if short_end && data.len() >= 12 {
            if let Some(tail) = crate::video::ms21xx::appended_eof(&frame.buf) {
                if tail[1] & UVC_STREAM_FID != frame.fid
                    || self.payload_pts.as_ref().map(|p| &p[..]) != Some(&tail[2..6])
                {
                    frame.error = true;
                    return;
                }
                frame.buf.truncate(frame.buf.len() - 12);
                self.payload_flags |= UVC_STREAM_EOF;
            }
        }
    }

    // Batch ISO microframes into a single chunk per URB, flushing any
    // complete frame before bytes belonging to the next frame.
    fn flush_chunk(&mut self, events: &mut VecDeque<UsbBulkEvent>) {
        let frame = &mut self.frame;
        if frame.validated && !frame.error && frame.buf.len() > frame.sent {
            events.push_back(UsbBulkEvent::Chunk {
                sequence: frame.sequence,
                data: Bytes::copy_from_slice(&frame.buf[frame.sent..]),
            });
            frame.sent = frame.buf.len();
        }
    }

    fn end_payload(&mut self, events: &mut VecDeque<UsbBulkEvent>) {
        self.in_payload = false;
        if self.payload_flags & UVC_STREAM_EOF != 0 {
            self.finish_frame(events);
        }
    }

    fn finish_frame(&mut self, events: &mut VecDeque<UsbBulkEvent>) {
        if !self.frame.active {
            return;
        }
        self.flush_chunk(events);
        let frame = std::mem::replace(&mut self.frame, FrameState::idle());
        if frame.skip {
            return;
        }
        if !frame.validated {
            return;
        }
        let valid = !frame.error && frame.buf.len() >= 4 && frame.buf.ends_with(&[0xFF, 0xD9]);
        if valid {
            events.push_back(UsbBulkEvent::FrameComplete {
                sequence: frame.sequence,
                jpeg: frame.buf,
            });
        } else {
            events.push_back(UsbBulkEvent::FrameAborted {
                sequence: frame.sequence,
            });
        }
    }
}

struct BulkState {
    parser: BulkParser,
    events: VecDeque<UsbBulkEvent>,
    pending: usize,
    stopping: bool,
    failed: Option<String>,
}

unsafe extern "C" fn bulk_callback(transfer: *mut LibusbTransfer) {
    let Ok(api) = libusb_api() else {
        return;
    };
    let api = api.clone();
    let Some(transfer_ref) = transfer.as_mut() else {
        return;
    };
    let state_ptr = transfer_ref.user_data as *const Mutex<BulkState>;
    if state_ptr.is_null() {
        return;
    }
    let state = &*state_ptr;
    let mut guard = state.lock();
    guard.pending = guard.pending.saturating_sub(1);

    if transfer_ref.status != LIBUSB_TRANSFER_COMPLETED {
        if !guard.stopping {
            guard.failed = Some(format!("USB bulk transfer status {}", transfer_ref.status));
        }
        return;
    }
    if guard.stopping {
        return;
    }

    let requested = transfer_ref.length.max(0) as usize;
    let actual = (transfer_ref.actual_length.max(0) as usize).min(requested);
    if (actual > 0 || transfer_ref.num_iso_packets > 0) && !transfer_ref.buffer.is_null() {
        let data = std::slice::from_raw_parts(transfer_ref.buffer, requested);
        let BulkState {
            parser,
            events,
            failed,
            ..
        } = &mut *guard;
        if transfer_ref.num_iso_packets > 0 {
            // libusb reports actual_length per packet, not for the whole URB.
            // The buffer slots have fixed stride, even for empty packets.
            let descriptors = std::slice::from_raw_parts(
                std::ptr::addr_of!((*transfer).iso_packet_desc).cast::<IsoPacket>(),
                ISO_PACKETS,
            );
            for (slot, desc) in data.chunks_exact(requested / ISO_PACKETS).zip(descriptors) {
                if let Some(bytes) = slot.get(..desc.actual_length as usize) {
                    parser.process_iso(bytes, desc.status, events);
                } else {
                    parser.frame.error = true;
                }
            }
            parser.flush_chunk(events);
        } else {
            parser.process_urb(&data[..actual], actual < requested, events);
        }
        // Keep memory bounded if the consumer temporarily stops draining.
        if events.len() > 4096 {
            while events.len() > 2048 {
                if matches!(
                    events.front(),
                    Some(UsbBulkEvent::Chunk { .. }) | Some(UsbBulkEvent::FrameStart { .. })
                ) {
                    events.pop_front();
                } else {
                    break;
                }
            }
            if failed.is_none() {
                *failed = Some("USB bulk event queue overflow".to_string());
            }
        }
    }

    let result = (api.submit_transfer)(transfer);
    if result < 0 {
        guard.failed = Some(format!(
            "USB bulk resubmit failed: {}",
            error_name(&api, result)
        ));
    } else {
        guard.pending += 1;
    }
}

pub struct UsbBulkCapture {
    api: Arc<LibusbApi>,
    ctx: *mut c_void,
    handle: *mut c_void,
    claimed_interface: bool,
    transfers: Vec<*mut LibusbTransfer>,
    buffers: Vec<Box<[u8]>>,
    state: Arc<Mutex<BulkState>>,
    resolution: Resolution,
}

unsafe impl Send for UsbBulkCapture {}

impl UsbBulkCapture {
    pub fn open(device_path: &Path, resolution: Resolution, fps: u32) -> Result<Self, String> {
        let api = libusb_api()?.clone();
        let frame_index = frame_index_for(resolution).ok_or_else(|| {
            format!(
                "no UVC frame index mapping for {}x{}",
                resolution.width, resolution.height
            )
        })?;
        if fps == 0 {
            return Err("capture fps must be non-zero".to_string());
        }
        let path = usb_parent(device_path).ok_or("USB video node disappeared")?;
        let selected = ids(&path).ok_or("Missing USB identity")?;
        let iso = selected == (0x534d, 0x2109);
        let override_enabled = env_truthy("ONE_KVM_USB_BULK") && selected == configured_vid_pid();
        if !supported(device_path) && !override_enabled {
            return Err("Unsupported USB capture device".into());
        }
        let number = |attr| read_attr(&path, attr).and_then(|v| v.parse::<u8>().ok());
        let bus = number("busnum").ok_or("Missing USB bus")?;
        let addr = number("devnum").ok_or("Missing USB address")?;
        let descriptors = if iso {
            std::fs::read(path.join("descriptors")).map_err(|e| e.to_string())?
        } else {
            Vec::new()
        };
        let mut ctx: *mut c_void = std::ptr::null_mut();
        let rc = unsafe { (api.init)(&mut ctx) };
        if rc < 0 {
            return Err(format!("libusb_init failed: {}", error_name(&api, rc)));
        }

        // Select by bus/address before opening. Identical cards share VID/PID.
        let mut list = std::ptr::null_mut();
        let mut handle = std::ptr::null_mut();
        unsafe {
            let count = (api.get_device_list)(ctx, &mut list);
            if count >= 0 {
                for i in 0..count as usize {
                    let dev = *list.add(i);
                    if (api.get_bus_number)(dev) == bus && (api.get_device_address)(dev) == addr {
                        (api.open)(dev, &mut handle);
                        break;
                    }
                }
                (api.free_device_list)(list, 1);
            }
            if handle.is_null() {
                (api.exit)(ctx);
                return Err(format!("Cannot open USB device {bus}:{addr}"));
            }
        }

        let mut capture = Self {
            api,
            ctx,
            handle,
            claimed_interface: false,
            transfers: Vec::new(),
            buffers: Vec::new(),
            state: Arc::new(Mutex::new(BulkState {
                parser: BulkParser::new(2, warmup_frames()),
                events: VecDeque::new(),
                pending: 0,
                stopping: false,
                failed: None,
            })),
            resolution,
        };

        if usb_parent(device_path).as_ref() != Some(&path)
            || ids(&path) != Some(selected)
            || number("busnum") != Some(bus)
            || number("devnum") != Some(addr)
        {
            return Err("USB device changed before claim".into());
        }

        capture.check(
            unsafe { (capture.api.set_auto_detach_kernel_driver)(capture.handle, 1) },
            "set_auto_detach_kernel_driver",
        )?;
        capture.check(
            unsafe { (capture.api.claim_interface)(capture.handle, STREAMING_INTERFACE) },
            "claim interface 1",
        )?;
        capture.claimed_interface = true;
        capture.check(
            unsafe {
                (capture.api.set_interface_alt_setting)(capture.handle, STREAMING_INTERFACE, 0)
            },
            "set interface 1 alt 0",
        )?;

        let mut probe = [0u8; 26];
        probe[0] = 1; // bmHint
        probe[2] = 1; // MJPEG format index
        probe[3] = frame_index;
        let interval = 10_000_000u32
            .checked_div(fps)
            .ok_or_else(|| "invalid capture fps".to_string())?;
        probe[4..8].copy_from_slice(&interval.to_le_bytes());

        capture.control(false, 1, &mut probe)?;
        capture.control(true, 1, &mut probe)?;
        if probe[2] != 1 || probe[3] != frame_index {
            return Err(format!(
                "UVC probe negotiated unexpected format/frame: {} / {}",
                probe[2], probe[3]
            ));
        }
        if u32::from_le_bytes(probe[4..8].try_into().unwrap()).abs_diff(interval) > 1 {
            return Err("Unexpected UVC frame interval".into());
        }
        let max_payload = u32::from_le_bytes(probe[22..26].try_into().unwrap()) as usize;
        if max_payload == 0 || max_payload > 1024 * 1024 {
            return Err(format!("invalid UVC max payload size: {max_payload}"));
        }
        capture.state.lock().parser.max_payload = max_payload;

        capture.control(false, 2, &mut probe)?;

        let (packets, urb_size) = if iso {
            let alt = iso_alt(&descriptors, max_payload).ok_or("Unsupported ISO payload")?;
            capture.check(
                unsafe {
                    (capture.api.set_interface_alt_setting)(
                        capture.handle,
                        STREAMING_INTERFACE,
                        alt.into(),
                    )
                },
                "set ISO alternate interface",
            )?;
            (ISO_PACKETS, ISO_PACKETS * max_payload)
        } else {
            (0, URB_BUFFER_SIZE.min(max_payload))
        };
        let transfer_count = 8usize;
        info!(
            "USB {} capture: {}x{} @ {} fps, max_payload={}, urb_size={}, transfers={}",
            if iso { "iso" } else { "bulk" },
            resolution.width,
            resolution.height,
            fps,
            max_payload,
            urb_size,
            transfer_count
        );
        for _ in 0..transfer_count {
            let transfer = unsafe { (capture.api.alloc_transfer)(packets as c_int) };
            if transfer.is_null() {
                return Err("libusb_alloc_transfer failed".to_string());
            }
            let mut buffer = vec![0u8; urb_size].into_boxed_slice();
            let buffer_ptr = buffer.as_mut_ptr();
            let transfer_ref = unsafe { &mut *transfer };
            transfer_ref.dev_handle = capture.handle;
            transfer_ref.flags = 0;
            transfer_ref.endpoint = STREAMING_ENDPOINT;
            transfer_ref.type_ = if iso {
                LIBUSB_TRANSFER_TYPE_ISO
            } else {
                LIBUSB_TRANSFER_TYPE_BULK
            };
            transfer_ref.timeout = 0;
            transfer_ref.status = 0;
            transfer_ref.length = urb_size as c_int;
            transfer_ref.actual_length = 0;
            transfer_ref.callback = Some(bulk_callback);
            transfer_ref.user_data = Arc::as_ptr(&capture.state) as *mut c_void;
            transfer_ref.buffer = buffer_ptr;
            transfer_ref.num_iso_packets = packets as c_int;
            // libusb_alloc_transfer allocated exactly this many trailing descriptors.
            for i in 0..packets {
                unsafe {
                    std::ptr::addr_of_mut!((*transfer).iso_packet_desc)
                        .cast::<IsoPacket>()
                        .add(i)
                        .write(IsoPacket {
                            length: max_payload as u32,
                            ..Default::default()
                        });
                }
            }
            capture.buffers.push(buffer);
            capture.transfers.push(transfer);
        }

        {
            let mut state = capture.state.lock();
            for &transfer in &capture.transfers {
                let rc = unsafe { (capture.api.submit_transfer)(transfer) };
                if rc < 0 {
                    state.failed = Some(format!(
                        "USB bulk submit failed: {}",
                        error_name(&capture.api, rc)
                    ));
                    return Err(state.failed.clone().unwrap());
                }
                state.pending += 1;
            }
        }
        Ok(capture)
    }

    fn check(&self, rc: c_int, action: &str) -> Result<(), String> {
        if rc < 0 {
            Err(format!("{action} failed: {}", error_name(&self.api, rc)))
        } else {
            Ok(())
        }
    }

    fn control(&self, get: bool, selector: u8, data: &mut [u8; 26]) -> Result<(), String> {
        let request_type = if get { 0xa1 } else { 0x21 };
        let request = if get { 0x81 } else { 0x01 };
        let rc = unsafe {
            (self.api.control_transfer)(
                self.handle,
                request_type,
                request,
                (selector as u16) << 8,
                VIDEO_CONTROL_INTERFACE,
                data.as_mut_ptr() as *mut c_void,
                data.len() as u16,
                2000,
            )
        };
        if rc < 0 {
            return Err(format!(
                "UVC control {} selector {selector} failed: {}",
                if get { "GET_CUR" } else { "SET_CUR" },
                error_name(&self.api, rc)
            ));
        }
        if rc as usize != data.len() {
            return Err(format!(
                "UVC control selector {selector} short response: {rc}"
            ));
        }
        Ok(())
    }

    pub fn resolution(&self) -> Resolution {
        self.resolution
    }

    /// MS2131 commits F620 at a frame boundary. Without re-submitting
    /// completed URBs the device stalls before that boundary. Drain on the
    /// capture thread while a scoped worker performs only the HID operation.
    /// Discard the partial frame at the caller before resuming live delivery.
    pub fn drain_during(&mut self, operation: impl FnOnce() + Send) {
        std::thread::scope(|scope| {
            let worker = scope.spawn(operation);
            while !worker.is_finished() {
                if let Err(error) = self.next_event(Duration::from_millis(10)) {
                    self.state.lock().failed = Some(error);
                    break;
                }
            }
        });
    }

    pub fn next_event(&mut self, timeout: Duration) -> Result<Option<UsbBulkEvent>, String> {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            {
                let mut state = self.state.lock();
                if let Some(event) = state.events.pop_front() {
                    return Ok(Some(event));
                }
                if let Some(error) = state.failed.take() {
                    return Err(error);
                }
            }
            let now = std::time::Instant::now();
            if now >= deadline {
                return Ok(None);
            }
            let remaining = deadline.saturating_duration_since(now);
            let mut tv = libc::timeval {
                tv_sec: remaining.as_secs() as _,
                tv_usec: remaining.subsec_micros() as _,
            };
            let rc = unsafe { (self.api.handle_events_timeout)(self.ctx, &mut tv) };
            if rc < 0 && rc != LIBUSB_ERROR_INTERRUPTED {
                return Err(format!(
                    "libusb event handling failed: {}",
                    error_name(&self.api, rc)
                ));
            }
        }
    }
}

impl Drop for UsbBulkCapture {
    fn drop(&mut self) {
        {
            let mut state = self.state.lock();
            state.stopping = true;
            for &transfer in &self.transfers {
                unsafe {
                    (self.api.cancel_transfer)(transfer);
                }
            }
        }
        // Drain cancelled transfers so callbacks stop touching transfer buffers
        // and the state Arc before we free them.
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while self.state.lock().pending > 0 && std::time::Instant::now() < deadline {
            let mut tv = libc::timeval {
                tv_sec: 0,
                tv_usec: 20_000,
            };
            let rc = unsafe { (self.api.handle_events_timeout)(self.ctx, &mut tv) };
            if rc < 0 && rc != LIBUSB_ERROR_INTERRUPTED {
                break;
            }
        }
        for transfer in self.transfers.drain(..) {
            unsafe { (self.api.free_transfer)(transfer) };
        }
        self.buffers.clear();
        if self.claimed_interface {
            // uvcvideo matches the control interface; its streaming interface
            // was claimed by uvcvideo internally and remains usable by the
            // control-side video node after this release.  A replug or driver
            // reload restores the default binding during normal operation.
            unsafe {
                (self.api.release_interface)(self.handle, STREAMING_INTERFACE);
            }
        }
        unsafe {
            (self.api.close)(self.handle);
            (self.api.exit)(self.ctx);
        }
        debug!("USB bulk capture released");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payload(header_len: u8, flags: u8, data: &[u8]) -> Vec<u8> {
        let mut out = vec![0u8; header_len as usize];
        out[0] = header_len;
        out[1] = flags;
        out.extend_from_slice(data);
        out
    }

    fn run_parser(chunks: &[Vec<u8>]) -> Vec<UsbBulkEvent> {
        let mut parser = BulkParser::new(32, 0);
        let mut events = VecDeque::new();
        for chunk in chunks {
            parser.process_urb(chunk, chunk.len() < 32, &mut events);
        }
        events.into_iter().collect()
    }

    #[test]
    fn iso_alternate_setting_requires_matching_endpoint_and_packet_size() {
        let d = [9, 4, 1, 3, 1, 14, 2, 0, 0, 7, 5, 0x83, 5, 0, 0x14, 1];
        assert_eq!(iso_alt(&d, 3072), Some(3));
        assert_eq!(iso_alt(&d, 2048), None);
        assert_eq!(iso_alt(&d[..15], 3072), None);
        let mut other = d;
        other[11] = 0x82;
        assert_eq!(iso_alt(&other, 3072), None);
        other[11] = 0x83;
        other[12] = 2;
        assert_eq!(iso_alt(&other, 3072), None);
    }

    #[test]
    fn iso_batches_packets_but_never_mixes_frames_after_packet_loss() {
        let mut p = BulkParser::new(3072, 0);
        let mut q = VecDeque::new();
        p.process_iso(&payload(12, 0x8c, &[0xff, 0xd8]), 0, &mut q);
        p.process_iso(&[], 0, &mut q);
        p.process_iso(&payload(12, 0x8c, &[42]), 0, &mut q);
        p.flush_chunk(&mut q);
        assert!(matches!(
            q.pop_front(),
            Some(UsbBulkEvent::FrameStart { sequence: 1 })
        ));
        assert!(
            matches!(q.pop_front(),Some(UsbBulkEvent::Chunk{data,..}) if data[..]==[255,216,42])
        );
        p.process_iso(&[], 1, &mut q);
        p.process_iso(&payload(12, 0x8e, &[255, 217]), 0, &mut q);
        assert!(matches!(
            q.pop_front(),
            Some(UsbBulkEvent::FrameAborted { sequence: 1 })
        ));
        p.process_iso(&payload(12, 0x8f, &[255, 216, 255, 217]), 0, &mut q);
        assert!(
            matches!(q.pop_back(),Some(UsbBulkEvent::FrameComplete{sequence:2,jpeg}) if jpeg==[255,216,255,217])
        );
    }

    #[test]
    fn eof_inside_short_urb_is_not_forwarded_or_mixed_with_next_frame() {
        for split in [false, true] {
            let mut parser = BulkParser::new(15360, 0);
            let mut events = VecDeque::new();
            let jpeg = b"\xff\xd8image\xff\xd9";
            let mut first = payload(12, 0x8d, jpeg);
            let tail = payload(12, 0x8f, &[]);
            if split {
                parser.process_urb(&first, false, &mut events);
                first.clear();
            }
            first.extend(tail);
            parser.process_urb(&first, true, &mut events);
            assert!(
                matches!(events.back(), Some(UsbBulkEvent::FrameComplete{jpeg:j,..}) if j==jpeg)
            );
            let sent: Vec<u8> = events
                .iter()
                .filter_map(|e| {
                    if let UsbBulkEvent::Chunk { data, .. } = e {
                        Some(&data[..])
                    } else {
                        None
                    }
                })
                .flatten()
                .copied()
                .collect();
            assert_eq!(sent, jpeg);
            let mut bad = payload(12, 0x8c, jpeg);
            bad.extend(payload(12, 0x8f, &[]));
            parser.process_urb(&bad, true, &mut events);
            parser.process_urb(&payload(12, 0x8e, &[]), true, &mut events);
            assert!(matches!(
                events.back(),
                Some(UsbBulkEvent::FrameAborted { .. })
            ));
        }
    }

    #[test]
    fn syncs_on_header_and_emits_chunks_before_frame_end() {
        let first = payload(12, 0x80 | 0x04 | 0x08, b"\xff\xd8first");
        let second = payload(12, 0x80 | 0x04 | 0x08 | UVC_STREAM_EOF, b"second\xff\xd9");
        let events = run_parser(&[b"junk".to_vec(), first, second]);
        assert!(matches!(
            events.first(),
            Some(UsbBulkEvent::FrameStart { .. })
        ));
        assert!(matches!(events.get(1), Some(UsbBulkEvent::Chunk { .. })));
        assert!(matches!(
            events.last(),
            Some(UsbBulkEvent::FrameComplete { .. })
        ));
        let Some(UsbBulkEvent::FrameComplete { jpeg, .. }) = events.last() else {
            unreachable!()
        };
        assert_eq!(jpeg, b"\xff\xd8firstsecond\xff\xd9");
    }

    #[test]
    fn splits_payload_across_urbs_without_losing_header() {
        // Use a max payload which does not align with the URB size so the next
        // header crosses an URB boundary.
        let mut parser = BulkParser::new(20, 0);
        let mut events = VecDeque::new();
        let mut stream = payload(12, 0x80 | 0x04 | 0x08, b"\xff\xd8abcdef");
        let second = payload(12, 0x80 | 0x04 | 0x08 | UVC_STREAM_EOF, b"gh\xff\xd9");
        stream.extend_from_slice(&second);
        // Split into arbitrary 7-byte URBs (not matching max payload).
        for part in stream.chunks(7) {
            parser.process_urb(part, part.len() < 7, &mut events);
        }
        assert!(matches!(
            events.back(),
            Some(UsbBulkEvent::FrameComplete { .. })
        ));
        let Some(UsbBulkEvent::FrameComplete { jpeg, .. }) = events.back() else {
            unreachable!()
        };
        assert_eq!(jpeg, b"\xff\xd8abcdefgh\xff\xd9");
    }
}
