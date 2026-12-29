//! Buffers for pictures: from the allocator that Windows provides, otherwise from one of our own. Both reuse them.

use windows::Win32::Foundation::E_POINTER;
use windows::Win32::Media::MediaFoundation::{
    IMF2DBuffer, IMF2DBuffer2, IMFMediaBuffer, IMFSample, IMFVideoSampleAllocator,
    MF_E_BUFFERTOOSMALL, MF_E_SAMPLEALLOCATOR_EMPTY, MF2DBuffer_LockFlags_Write,
};
use windows::core::{IUnknown, Interface, Result};

use super::api::{Api, Shared};
use super::frame::{Painter, len_with_pitch, row_len};
use super::types::Kind;
use crate::format::Format;
use crate::protocol::Picture;

/// A program can hold on to this many pictures at a time.
const COUNT: u32 = 10;

/// What Windows provides, both optional.
#[derive(Clone, Default)]
pub struct Provided {
    pub allocator: Option<Shared<IMFVideoSampleAllocator>>,
    /// For pictures in the memory of the graphics card.
    pub manager: Option<Shared<IUnknown>>,
}

pub struct Samples<'a> {
    allocator: IMFVideoSampleAllocator,
    is_own: bool,
    api: &'a Api,
    kind: &'a Kind,
}

impl<'a> Samples<'a> {
    pub fn new(api: &'a Api, kind: &'a Kind, provided: &Provided) -> Result<Self> {
        if let Some(allocator) = &provided.allocator
            && prepare(allocator, provided.manager.as_deref(), kind).is_ok()
        {
            return Ok(Self {
                allocator: allocator.0.clone(),
                is_own: false,
                api,
                kind,
            });
        }
        Self::own(api, kind)
    }

    fn own(api: &'a Api, kind: &'a Kind) -> Result<Self> {
        let allocator = api.allocator()?;
        prepare(&allocator, None, kind)?;
        Ok(Self {
            allocator,
            is_own: true,
            api,
            kind,
        })
    }

    /// None while the program still has all of them.
    pub fn next(&mut self) -> Result<Option<IMFSample>> {
        loop {
            // SAFETY: a plain call.
            match unsafe { self.allocator.AllocateSample() } {
                Ok(sample) => return Ok(Some(sample)),
                Err(e) if e.code() == MF_E_SAMPLEALLOCATOR_EMPTY => return Ok(None),
                Err(e) => self.replace(e)?,
            }
        }
    }

    /// Gives up on an allocator that does not work any more, for example because the graphics card was reset. Fails if it is
    /// our own.
    pub fn replace(&mut self, problem: windows::core::Error) -> Result<()> {
        if self.is_own {
            return Err(problem);
        }
        *self = Self::own(self.api, self.kind)?;
        Ok(())
    }
}

impl Drop for Samples<'_> {
    fn drop(&mut self) {
        // SAFETY: a plain call. Samples that are still in use live on.
        let _ = unsafe { self.allocator.UninitializeSampleAllocator() };
    }
}

fn prepare(
    allocator: &IMFVideoSampleAllocator,
    manager: Option<&IUnknown>,
    kind: &Kind,
) -> Result<()> {
    // SAFETY: plain calls.
    unsafe {
        let initialize = || allocator.InitializeSampleAllocator(COUNT, &*kind.media_type);
        if let Some(manager) = manager {
            if allocator.SetDirectXManager(manager).is_ok() && initialize().is_ok() {
                return Ok(());
            }
            // Not every graphics card can do every format.
            allocator.SetDirectXManager(None)?;
        }
        initialize()
    }
}

/// Fills a sample with the picture, or a dark one.
pub fn fill(
    sample: &IMFSample,
    painter: &mut Painter,
    format: Format,
    picture: Option<&Picture>,
) -> Result<()> {
    // SAFETY: plain calls.
    unsafe {
        let buffer = sample.GetBufferByIndex(0)?;
        write(&buffer, painter, format, picture)?;
        // Two-dimensional buffers know it already.
        let _ = buffer.SetCurrentLength(format.len() as u32);
    }
    Ok(())
}

/// Fills a buffer, whatever kind of buffer it is.
pub fn write(
    buffer: &IMFMediaBuffer,
    painter: &mut Painter,
    format: Format,
    picture: Option<&Picture>,
) -> Result<()> {
    let mut paint = |to: *mut u8, len: usize, pitch: i32| {
        if to.is_null() {
            return Err(E_POINTER.into());
        }
        // SAFETY: locked for writing, and as long as promised by the buffer or by the layout of all such buffers.
        let to = unsafe { std::slice::from_raw_parts_mut(to, len) };
        // Pictures in these formats never have their bottom row first.
        let pitch = usize::try_from(pitch).unwrap_or(0);
        if painter.paint(format, picture, to, pitch) {
            Ok(())
        } else {
            Err(MF_E_BUFFERTOOSMALL.into())
        }
    };
    let mut top = std::ptr::null_mut();
    let mut pitch = 0;
    // SAFETY: the pointers are to locals, and each lock is undone after its only use.
    unsafe {
        if let Ok(buffer) = buffer.cast::<IMF2DBuffer2>() {
            let (mut start, mut len) = (std::ptr::null_mut(), 0);
            buffer.Lock2DSize(
                MF2DBuffer_LockFlags_Write,
                &mut top,
                &mut pitch,
                &mut start,
                &mut len,
            )?;
            let skipped = (top as usize).wrapping_sub(start as usize);
            let result = paint(top, (len as usize).saturating_sub(skipped), pitch);
            return buffer.Unlock2D().and(result);
        }
        if let Ok(buffer) = buffer.cast::<IMF2DBuffer>() {
            buffer.Lock2D(&mut top, &mut pitch)?;
            // It does not say how long it is, but it has all rows of the format.
            let len = usize::try_from(pitch)
                .ok()
                .and_then(|pitch| len_with_pitch(format, pitch));
            let result = paint(top, len.unwrap_or(0), pitch);
            return buffer.Unlock2D().and(result);
        }
        let mut len = 0;
        buffer.Lock(&mut top, Some(&mut len), None)?;
        let result = paint(top, len as usize, row_len(format) as i32);
        buffer.Unlock().and(result)
    }
}
