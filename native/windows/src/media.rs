//! Between [`Format`] and how DirectShow describes it.

use std::mem::forget;
use std::ptr;

use windows::Win32::Foundation::E_OUTOFMEMORY;
use windows::Win32::Graphics::Gdi::{BI_RGB, BITMAPINFOHEADER};
use windows::Win32::Media::MediaFoundation::{
    AM_MEDIA_TYPE, FORMAT_VideoInfo, MEDIASUBTYPE_NV12, MEDIASUBTYPE_RGB32, MEDIASUBTYPE_YUY2,
    MEDIATYPE_Video, VIDEOINFOHEADER,
};
use windows::Win32::System::Com::{CoTaskMemAlloc, CoTaskMemFree};
use windows::core::{GUID, Result};

use crate::format::{Format, Pixels, SECOND};

pub fn subtype(pixels: Pixels) -> GUID {
    match pixels {
        Pixels::Nv12 => MEDIASUBTYPE_NV12,
        Pixels::Yuy2 => MEDIASUBTYPE_YUY2,
        Pixels::Rgb32 => MEDIASUBTYPE_RGB32,
    }
}

/// Owns the memory that it points to, which comes from COM so that other programs can free it.
pub struct MediaType(AM_MEDIA_TYPE);

impl MediaType {
    pub fn new(format: Format) -> Result<Self> {
        let len = format.len() as u32;
        let bits = i64::from(len) * 8 * SECOND / format.interval;
        let compression = match format.pixels {
            Pixels::Nv12 => u32::from_le_bytes(*b"NV12"),
            Pixels::Yuy2 => u32::from_le_bytes(*b"YUY2"),
            Pixels::Rgb32 => BI_RGB.0,
        };
        let info = VIDEOINFOHEADER {
            dwBitRate: u32::try_from(bits).unwrap_or(u32::MAX),
            AvgTimePerFrame: format.interval,
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: format.width as i32,
                biHeight: format.height as i32,
                biPlanes: 1,
                biBitCount: format.pixels.bits(),
                biCompression: compression,
                biSizeImage: len,
                ..Default::default()
            },
            ..Default::default()
        };
        Ok(Self(AM_MEDIA_TYPE {
            majortype: MEDIATYPE_Video,
            subtype: subtype(format.pixels),
            bFixedSizeSamples: true.into(),
            bTemporalCompression: false.into(),
            lSampleSize: len,
            formattype: FORMAT_VideoInfo,
            pUnk: Default::default(),
            cbFormat: size_of::<VIDEOINFOHEADER>() as u32,
            pbFormat: allocate(info)?.cast(),
        }))
    }

    pub fn as_ptr(&self) -> *const AM_MEDIA_TYPE {
        &self.0
    }

    /// The receiver frees what it points to.
    ///
    /// # Safety
    /// `to` can be written to.
    pub unsafe fn write_to(self, to: *mut AM_MEDIA_TYPE) {
        // SAFETY: a move, and what is overwritten is garbage by convention.
        unsafe { ptr::copy_nonoverlapping(&self.0, to, 1) };
        forget(self);
    }

    /// For receivers that call `DeleteMediaType`.
    pub fn into_raw(self) -> Result<*mut AM_MEDIA_TYPE> {
        // SAFETY: a move.
        let copy = allocate(unsafe { ptr::read(&self.0) })?;
        forget(self);
        Ok(copy)
    }
}

impl Drop for MediaType {
    fn drop(&mut self) {
        // SAFETY: from `allocate`, and not given away.
        unsafe { CoTaskMemFree(Some(self.0.pbFormat.cast())) };
    }
}

fn allocate<T>(value: T) -> Result<*mut T> {
    // SAFETY: checked for null, and aligned to at least 8 bytes.
    unsafe {
        let memory: *mut T = CoTaskMemAlloc(size_of::<T>()).cast();
        if memory.is_null() {
            return Err(E_OUTOFMEMORY.into());
        }
        memory.write(value);
        Ok(memory)
    }
}

/// What another program describes, if this camera can deliver it.
///
/// # Safety
/// `from` is null or a complete media type.
pub unsafe fn parse(from: *const AM_MEDIA_TYPE) -> Option<Format> {
    // SAFETY: promised by the caller. The size of the format block is checked, its alignment does not matter.
    let (from, info) = unsafe {
        let from = from.as_ref()?;
        if from.majortype != MEDIATYPE_Video
            || from.formattype != FORMAT_VideoInfo
            || from.pbFormat.is_null()
            || (from.cbFormat as usize) < size_of::<VIDEOINFOHEADER>()
        {
            return None;
        }
        let info = ptr::read_unaligned(from.pbFormat.cast::<VIDEOINFOHEADER>());
        (from, info)
    };
    let pixels = Pixels::ALL
        .into_iter()
        .find(|p| subtype(*p) == from.subtype)?;
    let header = info.bmiHeader;
    // Only RGB pictures have two possible row orders, and the other one is not supported.
    let height = match pixels {
        Pixels::Rgb32 => header.biHeight,
        _ => header.biHeight.checked_abs()?,
    };
    // A renderer that wants padding or a part of the picture says so here.
    for rect in [info.rcSource, info.rcTarget] {
        let is_whole = (rect.left, rect.top) == (0, 0)
            && [(0, 0), (header.biWidth, height)].contains(&(rect.right, rect.bottom));
        if !is_whole {
            return None;
        }
    }
    Format::new(
        pixels,
        u32::try_from(header.biWidth).ok()?,
        u32::try_from(height).ok()?,
        info.AvgTimePerFrame,
    )
}
