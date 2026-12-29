//! The only stream of the source.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use windows::Win32::Foundation::{E_INVALIDARG, S_OK};
use windows::Win32::Media::KernelStreaming::PINNAME_VIDEO_CAPTURE;
use windows::Win32::Media::MediaFoundation::{
    IMFAsyncCallback, IMFAsyncResult, IMFAttributes, IMFMediaEvent, IMFMediaEventGenerator_Impl,
    IMFMediaEventQueue, IMFMediaSource, IMFMediaStream_Impl, IMFMediaStream2, IMFMediaStream2_Impl,
    IMFStreamDescriptor, MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS, MEStreamPaused, MEStreamStarted,
    MEStreamStopped, MF_DEVICESTREAM_ATTRIBUTE_FRAMESOURCE_TYPES,
    MF_DEVICESTREAM_FRAMESERVER_SHARED, MF_DEVICESTREAM_STREAM_CATEGORY, MF_DEVICESTREAM_STREAM_ID,
    MF_E_INVALID_STATE_TRANSITION, MF_E_INVALIDMEDIATYPE, MF_E_INVALIDREQUEST,
    MF_E_MEDIA_SOURCE_WRONGSTATE, MF_E_SHUTDOWN, MF_EVENT_TYPE, MF_STREAM_STATE,
    MF_STREAM_STATE_PAUSED, MF_STREAM_STATE_RUNNING, MF_STREAM_STATE_STOPPED,
    MFFrameSourceTypes_Color,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::core::{GUID, HRESULT, IUnknown, Ref, Result, Weak, implement};

use super::api::{Api, Shared};
use super::sample::Provided;
use super::types::{Kind, find, kinds};
use super::worker::{Job, Open, Requests, Worker};
use crate::Alive;
use crate::bridge::Endpoint;

pub const STREAM_ID: u32 = 0;

/// What the source and the stream have in common. Refers to neither of them.
pub struct Core {
    pub api: &'static Api,
    pub descriptor: Shared<IMFStreamDescriptor>,
    pub attributes: Shared<IMFAttributes>,
    events: Shared<IMFMediaEventQueue>,
    kinds: Vec<Kind>,
    endpoint: Endpoint,
    open: Open,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    is_shut_down: bool,
    /// From the start to the end of the stream, also while it is paused.
    worker: Option<Worker>,
    provided: Provided,
}

impl Core {
    pub fn new(api: &'static Api, endpoint: Endpoint, open: Open) -> Result<Self> {
        let kinds = kinds(api, endpoint.shape)?;
        let types: Vec<_> = kinds
            .iter()
            .map(|kind| Some(kind.media_type.0.clone()))
            .collect();
        let descriptor = api.stream(STREAM_ID, &types)?;
        let attributes = api.attributes()?;
        // SAFETY: plain calls with pointers to constants.
        unsafe {
            let first = types.first().and_then(Option::as_ref);
            descriptor
                .GetMediaTypeHandler()?
                .SetCurrentMediaType(first)?;
            // The Frame Server reads them from either of the two.
            for to in [&attributes, &*descriptor] {
                to.SetGUID(&MF_DEVICESTREAM_STREAM_CATEGORY, &PINNAME_VIDEO_CAPTURE)?;
                to.SetUINT32(&MF_DEVICESTREAM_STREAM_ID, STREAM_ID)?;
                to.SetUINT32(&MF_DEVICESTREAM_FRAMESERVER_SHARED, 1)?;
                to.SetUINT32(
                    &MF_DEVICESTREAM_ATTRIBUTE_FRAMESOURCE_TYPES,
                    MFFrameSourceTypes_Color.0 as u32,
                )?;
            }
        }
        Ok(Self {
            api,
            descriptor: Shared(descriptor),
            attributes: Shared(attributes),
            events: Shared(api.event_queue()?),
            kinds,
            endpoint,
            open,
            state: Mutex::default(),
        })
    }

    /// Nothing foreign may be called while this is held.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn working(&self) -> Result<MutexGuard<'_, State>> {
        let state = self.lock();
        if state.is_shut_down {
            return Err(MF_E_SHUTDOWN.into());
        }
        Ok(state)
    }

    pub fn check(&self) -> Result<()> {
        self.working().map(drop)
    }

    pub fn is_shut_down(&self) -> bool {
        self.lock().is_shut_down
    }

    /// Changes what the next start uses.
    pub fn provide(&self, change: impl FnOnce(&mut Provided)) -> Result<()> {
        let mut state = self.working()?;
        let mut provided = state.provided.clone();
        change(&mut provided);
        let old = std::mem::replace(&mut state.provided, provided);
        drop(state);
        drop(old); // without the lock
        Ok(())
    }

    /// The format that a program chose in a descriptor, which is usually our own. It is the current one from now on.
    pub fn choose(&self, descriptor: &IMFStreamDescriptor) -> Result<&Kind> {
        // SAFETY: plain calls.
        unsafe {
            let wanted = descriptor.GetMediaTypeHandler()?.GetCurrentMediaType()?;
            let kind = find(&self.kinds, &wanted).ok_or(MF_E_INVALIDMEDIATYPE)?;
            self.descriptor
                .GetMediaTypeHandler()?
                .SetCurrentMediaType(&*kind.media_type)?;
            Ok(kind)
        }
    }

    /// Starts to accept requests, but delivers nothing before [`Requests::hold`] is told so. A stream that is running
    /// already goes on unless the format changes; a change drops the old requests.
    pub fn start(&self, kind: &Kind) -> Result<Arc<Requests>> {
        let old = {
            let mut state = self.working()?;
            match &state.worker {
                Some(worker) if worker.format == kind.format && worker.is_running() => {
                    return Ok(worker.requests.clone());
                }
                _ => state.worker.take(),
            }
        };
        if let Some(old) = old {
            old.stop();
        }
        let mut state = self.working()?;
        if state.worker.is_some() {
            // Another thread was faster.
            return Err(MF_E_INVALIDREQUEST.into());
        }
        let worker = Worker::start(Job {
            api: self.api,
            kind: kind.clone(),
            provided: state.provided.clone(),
            events: self.events.clone(),
            endpoint: self.endpoint.clone(),
            open: self.open.clone(),
        })?;
        let requests = worker.requests.clone();
        state.worker = Some(worker);
        Ok(requests)
    }

    /// Returns when no more pictures follow. False if the stream was not running.
    pub fn stop(&self) -> bool {
        let worker = self.lock().worker.take();
        let was_running = worker.is_some();
        if let Some(worker) = worker {
            worker.stop();
        }
        was_running
    }

    /// The same as [`Self::stop`], and tells the program.
    pub fn stop_and_tell(&self) -> Result<()> {
        if self.stop() {
            self.tell(MEStreamStopped, None)?;
        }
        Ok(())
    }

    /// False if that happened already.
    pub fn shut_down(&self) -> bool {
        let provided = {
            let mut state = self.lock();
            if std::mem::replace(&mut state.is_shut_down, true) {
                return false;
            }
            std::mem::take(&mut state.provided)
        };
        self.stop();
        drop(provided);
        // SAFETY: a plain call.
        let _ = unsafe { self.events.Shutdown() };
        true
    }

    pub fn tell(&self, what: MF_EVENT_TYPE, value: Option<&PROPVARIANT>) -> Result<()> {
        tell(&self.events, what, value)
    }

    fn requests(&self) -> Result<Option<Arc<Requests>>> {
        let state = self.working()?;
        let worker = state.worker.as_ref().filter(|w| w.is_running());
        Ok(worker.map(|worker| worker.requests.clone()))
    }
}

/// No lock must be held.
pub fn tell(
    events: &IMFMediaEventQueue,
    what: MF_EVENT_TYPE,
    value: Option<&PROPVARIANT>,
) -> Result<()> {
    let value = value.map_or(std::ptr::null(), |value| &raw const *value);
    // SAFETY: the pointers are to a constant and to an argument, or null, which is allowed.
    unsafe { events.QueueEventParamVar(what.0 as u32, &GUID::zeroed(), S_OK, value) }
}

#[implement(IMFMediaStream2)]
pub struct Stream {
    core: Arc<Core>,
    /// Weak: the source has the stream.
    source: Weak<IMFMediaSource>,
    _alive: Alive,
}

impl Stream {
    pub fn new(core: Arc<Core>, source: Weak<IMFMediaSource>) -> Self {
        Self {
            core,
            source,
            _alive: Alive::new(),
        }
    }
}

impl IMFMediaEventGenerator_Impl for Stream_Impl {
    fn GetEvent(&self, flags: MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS) -> Result<IMFMediaEvent> {
        // SAFETY: a plain call.
        unsafe { self.core.events.GetEvent(flags.0) }
    }

    fn BeginGetEvent(&self, callback: Ref<IMFAsyncCallback>, state: Ref<IUnknown>) -> Result<()> {
        // SAFETY: a plain call.
        unsafe {
            self.core
                .events
                .BeginGetEvent(callback.as_ref(), state.as_ref())
        }
    }

    fn EndGetEvent(&self, result: Ref<IMFAsyncResult>) -> Result<IMFMediaEvent> {
        // SAFETY: a plain call.
        unsafe { self.core.events.EndGetEvent(result.as_ref()) }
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
            self.core
                .events
                .QueueEventParamVar(what, extended, status, value)
        }
    }
}

impl IMFMediaStream_Impl for Stream_Impl {
    fn GetMediaSource(&self) -> Result<IMFMediaSource> {
        self.core.check()?;
        self.source.upgrade().ok_or(MF_E_SHUTDOWN.into())
    }

    fn GetStreamDescriptor(&self) -> Result<IMFStreamDescriptor> {
        self.core.check()?;
        Ok(self.core.descriptor.0.clone())
    }

    fn RequestSample(&self, token: Ref<IUnknown>) -> Result<()> {
        let requests = self.core.requests()?.ok_or(MF_E_MEDIA_SOURCE_WRONGSTATE)?;
        requests.push(token.cloned().map(Shared))
    }
}

impl IMFMediaStream2_Impl for Stream_Impl {
    fn SetStreamState(&self, value: MF_STREAM_STATE) -> Result<()> {
        let requests = self.core.requests()?;
        match (value, requests) {
            (MF_STREAM_STATE_RUNNING, Some(requests)) if !requests.is_held() => Ok(()),
            (MF_STREAM_STATE_RUNNING, _) => {
                let kind = self.core.choose(&self.core.descriptor)?;
                let requests = self.core.start(kind)?;
                let time = PROPVARIANT::from(self.core.api.now());
                self.core.tell(MEStreamStarted, Some(&time))?;
                requests.hold(false);
                Ok(())
            }
            (MF_STREAM_STATE_PAUSED, Some(requests)) => {
                if !requests.is_held() {
                    requests.hold(true);
                    self.core.tell(MEStreamPaused, None)?;
                }
                Ok(())
            }
            (MF_STREAM_STATE_PAUSED, None) => Err(MF_E_INVALID_STATE_TRANSITION.into()),
            (MF_STREAM_STATE_STOPPED, _) => self.core.stop_and_tell(),
            _ => Err(E_INVALIDARG.into()),
        }
    }

    fn GetStreamState(&self) -> Result<MF_STREAM_STATE> {
        Ok(match self.core.requests()? {
            Some(requests) if requests.is_held() => MF_STREAM_STATE_PAUSED,
            Some(_) => MF_STREAM_STATE_RUNNING,
            None => MF_STREAM_STATE_STOPPED,
        })
    }
}
