//! The picture formats as Media Foundation describes them.

use windows::Win32::Media::MediaFoundation::{
    IMFMediaType, MF_MT_ALL_SAMPLES_INDEPENDENT, MF_MT_AVG_BITRATE, MF_MT_DEFAULT_STRIDE,
    MF_MT_FIXED_SIZE_SAMPLES, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE,
    MF_MT_MAJOR_TYPE, MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SAMPLE_SIZE, MF_MT_SUBTYPE,
    MF_MT_TRANSFER_FUNCTION, MF_MT_VIDEO_NOMINAL_RANGE, MF_MT_VIDEO_PRIMARIES, MF_MT_YUV_MATRIX,
    MFMediaType_Video, MFNominalRange_16_235, MFVideoFormat_NV12, MFVideoFormat_YUY2,
    MFVideoInterlace_Progressive, MFVideoPrimaries_BT709, MFVideoTransFunc_709,
    MFVideoTransferMatrix_BT601,
};
use windows::core::{GUID, Result};

use super::api::{Api, Shared};
use super::frame::{rate, row_len};
use crate::format::{Format, Pixels};
use crate::protocol::Shape;

#[derive(Clone)]
pub struct Kind {
    pub format: Format,
    pub media_type: Shared<IMFMediaType>,
}

/// What the camera offers, the best first.
pub fn kinds(api: &Api, shape: Shape) -> Result<Vec<Kind>> {
    Format::offered(Some(shape))
        .into_iter()
        .filter_map(|format| Some((format, subtype(format.pixels)?)))
        .map(|(format, subtype)| {
            Ok(Kind {
                format,
                media_type: Shared(describe(api, format, &subtype)?),
            })
        })
        .collect()
}

/// None for the format that only old programs want.
fn subtype(pixels: Pixels) -> Option<GUID> {
    match pixels {
        Pixels::Nv12 => Some(MFVideoFormat_NV12),
        Pixels::Yuy2 => Some(MFVideoFormat_YUY2),
        Pixels::Rgb32 => None,
    }
}

fn pair(high: u32, low: u32) -> u64 {
    u64::from(high) << 32 | u64::from(low)
}

fn describe(api: &Api, format: Format, subtype: &GUID) -> Result<IMFMediaType> {
    let to = api.media_type()?;
    let bits = format.len() as u64 * 8 * u64::from(rate(format));
    // SAFETY: the pointers are to constants and arguments.
    unsafe {
        to.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        to.SetGUID(&MF_MT_SUBTYPE, subtype)?;
        to.SetUINT64(&MF_MT_FRAME_SIZE, pair(format.width, format.height))?;
        to.SetUINT64(&MF_MT_FRAME_RATE, pair(rate(format), 1))?;
        to.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
        for (key, value) in [
            (&MF_MT_DEFAULT_STRIDE, row_len(format) as u32),
            (&MF_MT_SAMPLE_SIZE, format.len() as u32),
            (&MF_MT_AVG_BITRATE, u32::try_from(bits).unwrap_or(u32::MAX)),
            (&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32),
            (&MF_MT_ALL_SAMPLES_INDEPENDENT, 1),
            (&MF_MT_FIXED_SIZE_SAMPLES, 1),
            // What `Format::convert` does, and what USB cameras do that do not say anything else.
            (&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT601.0 as u32),
            (&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32),
            (&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32),
            (&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32),
        ] {
            to.SetUINT32(key, value)?;
        }
    }
    Ok(to)
}

/// The one of `kinds` that a program chose. It may have made its own description, and may leave the rate out.
pub fn find<'a>(kinds: &'a [Kind], wanted: &IMFMediaType) -> Option<&'a Kind> {
    // SAFETY: plain calls.
    let (major, minor, size, frames) = unsafe {
        (
            wanted.GetGUID(&MF_MT_MAJOR_TYPE).ok()?,
            wanted.GetGUID(&MF_MT_SUBTYPE).ok()?,
            wanted.GetUINT64(&MF_MT_FRAME_SIZE).ok()?,
            wanted.GetUINT64(&MF_MT_FRAME_RATE).ok(),
        )
    };
    kinds.iter().find(|Kind { format, .. }| {
        let has_rate = frames.is_none_or(|frames| {
            let (pictures, seconds) = (frames >> 32, frames & u64::from(u32::MAX));
            seconds > 0 && pictures == seconds * u64::from(rate(*format))
        });
        major == MFMediaType_Video
            && Some(minor) == subtype(format.pixels)
            && size == pair(format.width, format.height)
            && has_rate
    })
}
