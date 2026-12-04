//! Native MPP JPEG decoding with a tightly packed NV12 output.

use std::ffi::{CStr, c_char, c_void};
use std::ptr::NonNull;

use crate::error::{AppError, Result};
use crate::video::format::Resolution;

unsafe extern "C" {
    fn rkmpp_jpeg_decoder_new(width: u32, height: u32) -> *mut c_void;
    fn rkmpp_jpeg_decoder_decode(
        decoder: *mut c_void,
        jpeg: *const u8,
        len: usize,
        nv12: *mut u8,
    ) -> *const c_char;
    fn rkmpp_jpeg_decoder_free(decoder: *mut c_void);
}

pub(super) struct MjpegRkmppDecoder {
    decoder: NonNull<c_void>,
    output_len: usize,
}

// The MPP context has one owner and decode requires exclusive access.
unsafe impl Send for MjpegRkmppDecoder {}

impl MjpegRkmppDecoder {
    pub(super) fn new(resolution: Resolution) -> Result<Self> {
        let decoder = unsafe { rkmpp_jpeg_decoder_new(resolution.width, resolution.height) };
        let decoder = NonNull::new(decoder).ok_or_else(|| {
            AppError::VideoError("Could not initialize the MPP JPEG decoder".into())
        })?;
        Ok(Self {
            decoder,
            output_len: resolution.width as usize * resolution.height as usize * 3 / 2,
        })
    }

    pub(super) fn decode_into(&mut self, jpeg: &[u8], nv12: &mut Vec<u8>) -> Result<()> {
        nv12.resize(self.output_len, 0);
        let error = unsafe {
            rkmpp_jpeg_decoder_decode(
                self.decoder.as_ptr(),
                jpeg.as_ptr(),
                jpeg.len(),
                nv12.as_mut_ptr(),
            )
        };
        if error.is_null() {
            Ok(())
        } else {
            let detail = unsafe { CStr::from_ptr(error) };
            Err(AppError::VideoError(detail.to_string_lossy().into_owned()))
        }
    }
}

impl Drop for MjpegRkmppDecoder {
    fn drop(&mut self) {
        unsafe { rkmpp_jpeg_decoder_free(self.decoder.as_ptr()) }
    }
}
