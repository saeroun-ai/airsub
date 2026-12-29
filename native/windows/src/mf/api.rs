//! The functions of Media Foundation. Not linked: this library is also the camera of Windows 10 and of the N editions, which
//! come without them, and must load there as well.

use std::ffi::c_void;
use std::mem::transmute;
use std::ops::Deref;
use std::sync::OnceLock;

use windows::Win32::Foundation::E_UNEXPECTED;
use windows::Win32::Media::MediaFoundation::{
    IMFAttributes, IMFMediaEventQueue, IMFMediaType, IMFPresentationDescriptor,
    IMFStreamDescriptor, IMFVideoSampleAllocator,
};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::core::{Error, GUID, HRESULT, Interface, PCSTR, Result, s, w};

/// An object of Media Foundation, or one that programs hand to it.
pub struct Shared<T>(pub T);

// SAFETY: Media Foundation requires that all of these can be used from any thread, without marshaling.
unsafe impl<T: Interface> Send for Shared<T> {}
unsafe impl<T: Interface> Sync for Shared<T> {}

impl<T> Deref for Shared<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T: Clone> Clone for Shared<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

type Function = unsafe extern "system" fn() -> isize;
type CreateAttributes = unsafe extern "system" fn(*mut Option<IMFAttributes>, u32) -> HRESULT;
type CreateEventQueue = unsafe extern "system" fn(*mut Option<IMFMediaEventQueue>) -> HRESULT;
type CreateMediaType = unsafe extern "system" fn(*mut Option<IMFMediaType>) -> HRESULT;
type CreateStream = unsafe extern "system" fn(
    u32,
    u32,
    *const Option<IMFMediaType>,
    *mut Option<IMFStreamDescriptor>,
) -> HRESULT;
type CreatePresentation = unsafe extern "system" fn(
    u32,
    *const Option<IMFStreamDescriptor>,
    *mut Option<IMFPresentationDescriptor>,
) -> HRESULT;
type CreateAllocator = unsafe extern "system" fn(*const GUID, *mut *mut c_void) -> HRESULT;
type GetSystemTime = unsafe extern "system" fn() -> i64;

pub struct Api {
    create_attributes: CreateAttributes,
    create_event_queue: CreateEventQueue,
    create_media_type: CreateMediaType,
    create_stream: CreateStream,
    create_presentation: CreatePresentation,
    create_allocator: CreateAllocator,
    get_system_time: GetSystemTime,
}

impl Api {
    pub fn get() -> Result<&'static Self> {
        static API: OnceLock<std::result::Result<Api, HRESULT>> = OnceLock::new();
        API.get_or_init(|| Self::load().map_err(|e| e.code()))
            .as_ref()
            .map_err(|code| Error::from(*code))
    }

    fn load() -> Result<Self> {
        // SAFETY: plain calls. A library of Windows itself, never unloaded. The signatures are those in mfapi.h and mfidl.h.
        unsafe {
            let library = LoadLibraryExW(w!("mfplat.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)?;
            let find = |name: PCSTR| GetProcAddress(library, name).ok_or_else(Error::from_thread);
            Ok(Self {
                create_attributes: transmute::<Function, CreateAttributes>(find(s!(
                    "MFCreateAttributes"
                ))?),
                create_event_queue: transmute::<Function, CreateEventQueue>(find(s!(
                    "MFCreateEventQueue"
                ))?),
                create_media_type: transmute::<Function, CreateMediaType>(find(s!(
                    "MFCreateMediaType"
                ))?),
                create_stream: transmute::<Function, CreateStream>(find(s!(
                    "MFCreateStreamDescriptor"
                ))?),
                create_presentation: transmute::<Function, CreatePresentation>(find(s!(
                    "MFCreatePresentationDescriptor"
                ))?),
                create_allocator: transmute::<Function, CreateAllocator>(find(s!(
                    "MFCreateVideoSampleAllocatorEx"
                ))?),
                get_system_time: transmute::<Function, GetSystemTime>(find(s!("MFGetSystemTime"))?),
            })
        }
    }

    pub fn attributes(&self) -> Result<IMFAttributes> {
        // SAFETY: the pointer is to a local.
        made(|to| unsafe { (self.create_attributes)(to, 8) })
    }

    pub fn event_queue(&self) -> Result<IMFMediaEventQueue> {
        // SAFETY: the pointer is to a local.
        made(|to| unsafe { (self.create_event_queue)(to) })
    }

    pub fn media_type(&self) -> Result<IMFMediaType> {
        // SAFETY: the pointer is to a local.
        made(|to| unsafe { (self.create_media_type)(to) })
    }

    pub fn stream(&self, id: u32, types: &[Option<IMFMediaType>]) -> Result<IMFStreamDescriptor> {
        // SAFETY: the pointers are to a local and to as many types as it says.
        made(|to| unsafe { (self.create_stream)(id, types.len() as u32, types.as_ptr(), to) })
    }

    pub fn presentation(&self, stream: &IMFStreamDescriptor) -> Result<IMFPresentationDescriptor> {
        let streams = [Some(stream.clone())];
        // SAFETY: the pointers are to locals.
        made(|to| unsafe { (self.create_presentation)(1, streams.as_ptr(), to) })
    }

    /// Hands out samples in the memory of this process, and reuses them.
    pub fn allocator(&self) -> Result<IMFVideoSampleAllocator> {
        // SAFETY: the pointer is to a local with room for a pointer to this very interface.
        made(|to: *mut Option<IMFVideoSampleAllocator>| unsafe {
            (self.create_allocator)(&IMFVideoSampleAllocator::IID, to.cast())
        })
    }

    /// The clock of all live sources, in units of 100 ns.
    pub fn now(&self) -> i64 {
        // SAFETY: a plain call.
        unsafe { (self.get_system_time)() }
    }
}

fn made<T>(make: impl FnOnce(*mut Option<T>) -> HRESULT) -> Result<T> {
    let mut made = None;
    make(&mut made).ok()?;
    made.ok_or_else(|| E_UNEXPECTED.into())
}
