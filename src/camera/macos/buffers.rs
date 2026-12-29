//! Pixel and sample buffers of CoreVideo and CoreMedia. Shared with the camera extension in native/macos.

use std::ptr::{self, NonNull};

use objc2_core_foundation::{CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_core_media::{
    CMClock, CMSampleBuffer, CMSampleTimingInfo, CMTime, CMVideoFormatDescription,
    CMVideoFormatDescriptionCreateForImageBuffer, kCMTimeInvalid,
};
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow,
    CVPixelBufferGetHeight, CVPixelBufferGetPixelFormatType, CVPixelBufferGetWidth,
    CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferPool,
    CVPixelBufferUnlockBaseAddress, kCVPixelBufferHeightKey, kCVPixelBufferIOSurfacePropertiesKey,
    kCVPixelBufferPixelFormatTypeKey, kCVPixelBufferPoolAllocationThresholdKey,
    kCVPixelBufferWidthKey, kCVPixelFormatType_32BGRA,
};

use super::shared::Picture;

/// Buffers that other processes can see without copying: CoreMediaIO passes them on as IOSurfaces.
pub struct Pool {
    pool: CFRetained<CVPixelBufferPool>,
    limit: CFRetained<CFDictionary>,
    width: usize,
    height: usize,
}

impl Pool {
    /// More pictures than this are never on their way at once. If a receiver holds on to them, new ones are dropped.
    const MAX_BUFFERS: i32 = 8;

    pub fn new(width: usize, height: usize) -> Result<Self, String> {
        let number = |n: usize| {
            i32::try_from(n)
                .map(CFNumber::new_i32)
                .map_err(|_| format!("a picture size of {n} is too large"))
        };
        let (cf_width, cf_height) = (number(width)?, number(height)?);
        let format = CFNumber::new_i32(kCVPixelFormatType_32BGRA as i32);
        let surface = CFDictionary::<CFString, CFType>::empty();
        // SAFETY: the keys are constants of the system.
        let keys = unsafe {
            [
                kCVPixelBufferWidthKey,
                kCVPixelBufferHeightKey,
                kCVPixelBufferPixelFormatTypeKey,
                kCVPixelBufferIOSurfacePropertiesKey,
            ]
        };
        let values: [&CFType; 4] = [&cf_width, &cf_height, &format, surface.as_opaque()];
        let attributes = CFDictionary::from_slices(&keys, &values);
        // SAFETY: a constant of the system.
        let threshold = unsafe { kCVPixelBufferPoolAllocationThresholdKey };
        let most = CFNumber::new_i32(Self::MAX_BUFFERS);
        let limit = CFDictionary::<CFString, CFType>::from_slices(&[threshold], &[&most]);

        let mut pool = ptr::null_mut();
        // SAFETY: the attributes have the documented types, and `pool` is a valid place for the result.
        let status = unsafe {
            CVPixelBufferPool::create(
                None,
                None,
                Some(attributes.as_opaque()),
                NonNull::from(&mut pool),
            )
        };
        // SAFETY: the function gives us the ownership of what it returns.
        let pool = unsafe { created(pool, status, "CVPixelBufferPoolCreate") }?;
        // SAFETY: only forgets the types of the keys and values.
        let limit = unsafe { CFRetained::cast_unchecked(limit) };
        Ok(Self {
            pool,
            limit,
            width,
            height,
        })
    }

    pub fn size(&self) -> (usize, usize) {
        (self.width, self.height)
    }

    /// With undefined content. Fails while too many are in use.
    pub fn buffer(&self) -> Result<CFRetained<CVPixelBuffer>, String> {
        let mut buffer = ptr::null_mut();
        // SAFETY: the dictionary has the documented types, and `buffer` is a valid place for the result.
        let status = unsafe {
            CVPixelBufferPool::create_pixel_buffer_with_aux_attributes(
                None,
                &self.pool,
                Some(&self.limit),
                NonNull::from(&mut buffer),
            )
        };
        // SAFETY: the function gives us the ownership of what it returns.
        unsafe { created(buffer, status, "CVPixelBufferPoolCreatePixelBuffer") }
    }
}

/// # Safety
///
/// `object` must be null or owned by the caller.
unsafe fn created<T: objc2_core_foundation::Type>(
    object: *mut T,
    status: i32,
    function: &str,
) -> Result<CFRetained<T>, String> {
    match NonNull::new(object) {
        // SAFETY: up to the caller.
        Some(object) if status == 0 => Ok(unsafe { CFRetained::from_raw(object) }),
        _ => Err(format!("{function} failed ({status})")),
    }
}

/// The size, if airsub can read it: blue, green, red and alpha bytes.
pub fn size(buffer: &CVPixelBuffer) -> Option<(usize, usize)> {
    (CVPixelBufferGetPixelFormatType(buffer) == kCVPixelFormatType_32BGRA).then(|| {
        (
            CVPixelBufferGetWidth(buffer),
            CVPixelBufferGetHeight(buffer),
        )
    })
}

/// Unlocks when dropped, also if the code in between panics.
struct Locked<'a> {
    buffer: &'a CVPixelBuffer,
    flags: CVPixelBufferLockFlags,
    start: NonNull<u8>,
    stride: usize,
    len: usize,
}

impl<'a> Locked<'a> {
    fn new(buffer: &'a CVPixelBuffer, flags: CVPixelBufferLockFlags) -> Result<Self, String> {
        let (width, height) = size(buffer).ok_or("the picture is in an unknown format")?;
        // SAFETY: unlocked with the same flags below.
        let status = unsafe { CVPixelBufferLockBaseAddress(buffer, flags) };
        if status != 0 {
            return Err(format!("CVPixelBufferLockBaseAddress failed ({status})"));
        }
        let start = NonNull::new(CVPixelBufferGetBaseAddress(buffer).cast::<u8>());
        let stride = CVPixelBufferGetBytesPerRow(buffer);
        let locked = Self {
            buffer,
            flags,
            start: start.unwrap_or(NonNull::dangling()),
            stride,
            len: stride * height,
        };
        if start.is_none() || stride < width * 4 {
            return Err("the picture has no pixels".into());
        }
        Ok(locked)
    }
}

impl Drop for Locked<'_> {
    fn drop(&mut self) {
        // SAFETY: locked with the same flags in `new`.
        unsafe { CVPixelBufferUnlockBaseAddress(self.buffer, self.flags) };
    }
}

pub fn read<R>(buffer: &CVPixelBuffer, use_it: impl FnOnce(Picture) -> R) -> Result<R, String> {
    let locked = Locked::new(buffer, CVPixelBufferLockFlags::ReadOnly)?;
    // SAFETY: `len` bytes from `start` belong to the buffer, which stays locked until the end of this function.
    let pixels = unsafe { std::slice::from_raw_parts(locked.start.as_ptr(), locked.len) };
    Ok(use_it(Picture {
        pixels,
        stride: locked.stride,
        width: CVPixelBufferGetWidth(buffer),
        height: CVPixelBufferGetHeight(buffer),
    }))
}

/// `use_it` gets the pixels and the length of a row in bytes.
///
/// # Safety
///
/// Nothing else may use the pixels at the same time: `buffer` is fresh from a [`Pool`] and not sent anywhere yet.
pub unsafe fn write<R>(
    buffer: &CVPixelBuffer,
    use_it: impl FnOnce(&mut [u8], usize) -> R,
) -> Result<R, String> {
    let locked = Locked::new(buffer, CVPixelBufferLockFlags::empty())?;
    // SAFETY: as in `read`, and up to the caller.
    let pixels = unsafe { std::slice::from_raw_parts_mut(locked.start.as_ptr(), locked.len) };
    Ok(use_it(pixels, locked.stride))
}

/// The time by which macOS synchronizes pictures and sound.
pub fn now() -> CMTime {
    // SAFETY: no requirements.
    unsafe { CMClock::host_time_clock().time() }
}

/// A picture that is to be shown at `time`.
pub fn sample(buffer: &CVPixelBuffer, time: CMTime) -> Result<CFRetained<CMSampleBuffer>, String> {
    let mut format: *const CMVideoFormatDescription = ptr::null();
    // SAFETY: `format` is a valid place for the result.
    let status = unsafe {
        CMVideoFormatDescriptionCreateForImageBuffer(None, buffer, NonNull::from(&mut format))
    };
    // SAFETY: the function gives us the ownership of what it returns.
    let format = unsafe {
        created(
            format.cast_mut(),
            status,
            "CMVideoFormatDescriptionCreateForImageBuffer",
        )
    }?;
    // SAFETY: a constant of the system.
    let unknown = unsafe { kCMTimeInvalid };
    let mut timing = CMSampleTimingInfo {
        duration: unknown,
        presentationTimeStamp: time,
        decodeTimeStamp: unknown,
    };
    let mut sample = ptr::null_mut();
    // SAFETY: both pointers are valid, and the format is the one of the buffer.
    let status = unsafe {
        CMSampleBuffer::create_ready_with_image_buffer(
            None,
            buffer,
            &format,
            NonNull::from(&mut timing),
            NonNull::from(&mut sample),
        )
    };
    // SAFETY: the function gives us the ownership of what it returns.
    unsafe { created(sample, status, "CMSampleBufferCreateReadyWithImageBuffer") }
}
