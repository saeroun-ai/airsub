//! The source: a live camera with one stream.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use windows::Win32::Foundation::{E_INVALIDARG, E_POINTER, ERROR_SET_NOT_FOUND, S_OK};
use windows::Win32::Media::KernelStreaming::{IKsControl, IKsControl_Impl, KSIDENTIFIER};
use windows::Win32::Media::MediaFoundation::{
    IMFAsyncCallback, IMFAsyncResult, IMFAttributes, IMFGetService, IMFGetService_Impl,
    IMFMediaEvent, IMFMediaEventGenerator_Impl, IMFMediaEventQueue, IMFMediaSource,
    IMFMediaSource_Impl, IMFMediaSourceEx, IMFMediaSourceEx_Impl, IMFMediaStream2,
    IMFPresentationDescriptor, IMFSampleAllocatorControl, IMFSampleAllocatorControl_Impl,
    MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS, MENewStream, MESourceStarted, MESourceStopped,
    MEStreamStarted, MEUpdatedStream, MF_E_INVALID_STATE_TRANSITION, MF_E_INVALIDSTREAMNUMBER,
    MF_E_UNSUPPORTED_SERVICE, MF_E_UNSUPPORTED_TIME_FORMAT, MFMEDIASOURCE_IS_LIVE,
    MFSampleAllocatorUsage, MFSampleAllocatorUsage_UsesProvidedAllocator,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::core::{BOOL, ComObject, GUID, HRESULT, IUnknown, Interface, Ref, Result, implement};

use super::api::{Api, Shared};
use super::stream::{Core, STREAM_ID, Stream, tell};
use super::worker::Open;
use crate::Alive;
use crate::bridge::Endpoint;

#[implement(IMFMediaSourceEx, IMFGetService, IKsControl, IMFSampleAllocatorControl)]
pub struct Source {
    core: Arc<Core>,
    events: Shared<IMFMediaEventQueue>,
    attributes: Shared<IMFAttributes>,
    presentation: Shared<IMFPresentationDescriptor>,
    /// Set right after the source itself exists.
    stream: OnceLock<Shared<IMFMediaStream2>>,
    /// The program got the stream already.
    is_known: AtomicBool,
    _alive: Alive,
}

impl Source {
    /// Without a connection to airsub: the endpoint says what its pictures are like. `attributes` are copied.
    pub fn create(
        endpoint: Endpoint,
        attributes: &IMFAttributes,
        open: Open,
    ) -> Result<ComObject<Self>> {
        let api = Api::get()?;
        let core = Arc::new(Core::new(api, endpoint, open)?);
        let own_attributes = api.attributes()?;
        let presentation = api.presentation(&core.descriptor)?;
        // SAFETY: plain calls.
        unsafe {
            attributes.CopyAllItems(&own_attributes)?;
            presentation.SelectStream(0)?;
        }
        let source = ComObject::new(Self {
            core: core.clone(),
            events: Shared(api.event_queue()?),
            attributes: Shared(own_attributes),
            presentation: Shared(presentation),
            stream: OnceLock::new(),
            is_known: AtomicBool::new(false),
            _alive: Alive::new(),
        });
        let weak = source.cast::<IMFMediaSource>()?.downgrade()?;
        let stream: IMFMediaStream2 = Stream::new(core, weak).into();
        let _ = source.stream.set(Shared(stream));
        Ok(source)
    }

    pub fn is_shut_down(&self) -> bool {
        self.core.is_shut_down()
    }

    /// Any number of times.
    pub fn shut_down(&self) {
        if self.core.shut_down() {
            // SAFETY: a plain call.
            let _ = unsafe { self.events.Shutdown() };
        }
    }

    fn check_stream(&self, id: u32) -> Result<()> {
        self.core.check()?;
        if id != STREAM_ID {
            return Err(MF_E_INVALIDSTREAMNUMBER.into());
        }
        Ok(())
    }

    fn no_such_control(&self, returned: *mut u32) -> Result<()> {
        self.core.check()?;
        if !returned.is_null() {
            // SAFETY: not null, and the caller's to write to.
            unsafe { returned.write(0) };
        }
        // Not just any error: Windows takes this one for a camera without the control.
        Err(ERROR_SET_NOT_FOUND.to_hresult().into())
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        // In case the program did not.
        self.shut_down();
    }
}

impl IMFMediaEventGenerator_Impl for Source_Impl {
    fn GetEvent(&self, flags: MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS) -> Result<IMFMediaEvent> {
        // SAFETY: a plain call.
        unsafe { self.events.GetEvent(flags.0) }
    }

    fn BeginGetEvent(&self, callback: Ref<IMFAsyncCallback>, state: Ref<IUnknown>) -> Result<()> {
        // SAFETY: a plain call.
        unsafe { self.events.BeginGetEvent(callback.as_ref(), state.as_ref()) }
    }

    fn EndGetEvent(&self, result: Ref<IMFAsyncResult>) -> Result<IMFMediaEvent> {
        // SAFETY: a plain call.
        unsafe { self.events.EndGetEvent(result.as_ref()) }
    }

    fn QueueEvent(
        &self,
        what: u32,
        extended: *const GUID,
        status: HRESULT,
        value: *const PROPVARIANT,
    ) -> Result<()> {
        // SAFETY: the pointers are the caller's, for a function that takes the same ones.
        unsafe {
            self.events
                .QueueEventParamVar(what, extended, status, value)
        }
    }
}

impl IMFMediaSource_Impl for Source_Impl {
    fn GetCharacteristics(&self) -> Result<u32> {
        self.core.check()?;
        Ok(MFMEDIASOURCE_IS_LIVE.0 as u32)
    }

    fn CreatePresentationDescriptor(&self) -> Result<IMFPresentationDescriptor> {
        self.core.check()?;
        // SAFETY: a plain call.
        unsafe { self.presentation.Clone() }
    }

    fn Start(
        &self,
        presentation: Ref<IMFPresentationDescriptor>,
        time_format: *const GUID,
        position: *const PROPVARIANT,
    ) -> Result<()> {
        self.core.check()?;
        let presentation = presentation.as_ref().ok_or(E_INVALIDARG)?;
        if position.is_null() {
            return Err(E_INVALIDARG.into());
        }
        let (mut is_selected, mut descriptor) = (BOOL::default(), None);
        // SAFETY: the pointers are to locals, or not null and the caller's.
        unsafe {
            // The position does not matter: a live camera only has the present.
            if !time_format.is_null() && *time_format != GUID::zeroed() {
                return Err(MF_E_UNSUPPORTED_TIME_FORMAT.into());
            }
            if presentation.GetStreamDescriptorCount()? != 1 {
                return Err(MF_E_INVALIDSTREAMNUMBER.into());
            }
            presentation.GetStreamDescriptorByIndex(0, &mut is_selected, &mut descriptor)?;
        }
        let descriptor = descriptor.ok_or(E_INVALIDARG)?;
        // SAFETY: a plain call.
        self.check_stream(unsafe { descriptor.GetStreamIdentifier()? })?;

        let mut requests = None;
        if is_selected.as_bool() {
            requests = Some(self.core.start(self.core.choose(&descriptor)?)?);
            let what = if self.is_known.swap(true, Ordering::AcqRel) {
                MEUpdatedStream
            } else {
                MENewStream
            };
            let stream = self.stream.get().ok_or(E_POINTER)?;
            // SAFETY: the pointer is to a constant.
            unsafe {
                self.events
                    .QueueEventParamUnk(what.0 as u32, &GUID::zeroed(), S_OK, &**stream)?;
            }
        } else {
            self.core.stop_and_tell()?;
        }
        let time = PROPVARIANT::from(self.core.api.now());
        tell(&self.events, MESourceStarted, Some(&time))?;
        if let Some(requests) = requests {
            self.core.tell(MEStreamStarted, Some(&time))?;
            requests.hold(false);
        }
        Ok(())
    }

    fn Stop(&self) -> Result<()> {
        self.core.check()?;
        self.core.stop_and_tell()?;
        tell(&self.events, MESourceStopped, None)
    }

    fn Pause(&self) -> Result<()> {
        self.core.check()?;
        // As documented for live sources.
        Err(MF_E_INVALID_STATE_TRANSITION.into())
    }

    fn Shutdown(&self) -> Result<()> {
        self.shut_down();
        Ok(())
    }
}

impl IMFMediaSourceEx_Impl for Source_Impl {
    fn GetSourceAttributes(&self) -> Result<IMFAttributes> {
        self.core.check()?;
        Ok(self.attributes.0.clone())
    }

    fn GetStreamAttributes(&self, id: u32) -> Result<IMFAttributes> {
        self.check_stream(id)?;
        Ok(self.core.attributes.0.clone())
    }

    fn SetD3DManager(&self, manager: Ref<IUnknown>) -> Result<()> {
        let manager = manager.cloned().map(Shared);
        self.core.provide(|provided| provided.manager = manager)
    }
}

impl IMFGetService_Impl for Source_Impl {
    fn GetService(&self, _: *const GUID, _: *const GUID, to: *mut *mut c_void) -> Result<()> {
        if to.is_null() {
            return Err(E_POINTER.into());
        }
        // SAFETY: not null, and the caller's to write to.
        unsafe { to.write(std::ptr::null_mut()) };
        self.core.check()?;
        Err(MF_E_UNSUPPORTED_SERVICE.into())
    }
}

impl IKsControl_Impl for Source_Impl {
    fn KsProperty(
        &self,
        _: *const KSIDENTIFIER,
        _: u32,
        _: *mut c_void,
        _: u32,
        returned: *mut u32,
    ) -> Result<()> {
        self.no_such_control(returned)
    }

    fn KsMethod(
        &self,
        _: *const KSIDENTIFIER,
        _: u32,
        _: *mut c_void,
        _: u32,
        returned: *mut u32,
    ) -> Result<()> {
        self.no_such_control(returned)
    }

    fn KsEvent(
        &self,
        _: *const KSIDENTIFIER,
        _: u32,
        _: *mut c_void,
        _: u32,
        returned: *mut u32,
    ) -> Result<()> {
        self.no_such_control(returned)
    }
}

impl IMFSampleAllocatorControl_Impl for Source_Impl {
    /// Used from the next start on. Without one, the source has its own.
    fn SetDefaultAllocator(&self, id: u32, allocator: Ref<IUnknown>) -> Result<()> {
        self.check_stream(id)?;
        let allocator = allocator.as_ref().map(Interface::cast).transpose()?;
        let allocator = allocator.map(Shared);
        self.core.provide(|provided| provided.allocator = allocator)
    }

    fn GetAllocatorUsage(
        &self,
        id: u32,
        input: *mut u32,
        usage: *mut MFSampleAllocatorUsage,
    ) -> Result<()> {
        if input.is_null() || usage.is_null() {
            return Err(E_POINTER.into());
        }
        self.check_stream(id)?;
        // SAFETY: not null, and the caller's to write to.
        unsafe {
            input.write(id);
            usage.write(MFSampleAllocatorUsage_UsesProvidedAllocator);
        }
        Ok(())
    }
}
