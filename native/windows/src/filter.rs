//! The filter and its only pin, as DirectShow wants them.
//!
//! The lock on [`State`] is never held during calls into other filters or the graph, because they call back.

use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicI64, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use windows::Win32::Foundation::{
    CLASS_E_NOAGGREGATION, E_INVALIDARG, E_NOTIMPL, E_OUTOFMEMORY, E_POINTER, E_UNEXPECTED,
    S_FALSE, S_OK, SIZE,
};
use windows::Win32::Media::DirectShow::{
    ALLOCATOR_PROPERTIES, AMPROPERTY_PIN_CATEGORY, FILTER_INFO, FILTER_STATE, IAMStreamConfig,
    IAMStreamConfig_Impl, IBaseFilter, IBaseFilter_Impl, IEnumMediaTypes, IEnumMediaTypes_Impl,
    IEnumPins, IEnumPins_Impl, IFilterGraph, IMediaFilter_Impl, IMemAllocator, IMemInputPin, IPin,
    IPin_Impl, PIN_DIRECTION, PIN_INFO, PINDIR_INPUT, PINDIR_OUTPUT, State_Paused, State_Running,
    State_Stopped, VFW_E_ALREADY_CONNECTED, VFW_E_INVALID_DIRECTION, VFW_E_INVALIDMEDIATYPE,
    VFW_E_NO_ACCEPTABLE_TYPES, VFW_E_NO_ALLOCATOR, VFW_E_NO_CLOCK, VFW_E_NO_TRANSPORT,
    VFW_E_NOT_CONNECTED, VFW_E_NOT_FOUND, VFW_E_NOT_STOPPED, VIDEO_STREAM_CONFIG_CAPS,
};
use windows::Win32::Media::IReferenceClock;
use windows::Win32::Media::KernelStreaming::{IKsPropertySet, IKsPropertySet_Impl};
use windows::Win32::Media::MediaFoundation::{
    AM_MEDIA_TYPE, AMPROPSETID_Pin, CLSID_MemoryAllocator, FORMAT_VideoInfo, MEDIATYPE_Video,
    PIN_CATEGORY_CAPTURE,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemAlloc, IClassFactory, IClassFactory_Impl,
    IPersist_Impl,
};
use windows::core::{
    BOOL, Error, GUID, HRESULT, IUnknown, Interface, OutRef, PCWSTR, PWSTR, Ref, Result, Weak,
    implement,
};
use windows_core::IUnknownImpl;

use crate::Alive;
use crate::client::Client;
use crate::format::{Format, SECOND};
use crate::media::{MediaType, parse, subtype};
use crate::protocol::{CLASS_ID, NAME};
use crate::stream::{PAUSED, Sink, Stream};

const PIN_NAME: &str = "Capture";
/// More would only make the picture older.
const BUFFERS: i32 = 3;

const E_PROP_SET_UNSUPPORTED: HRESULT = HRESULT(0x8007_0492_u32 as i32);
const E_PROP_ID_UNSUPPORTED: HRESULT = HRESULT(0x8007_0490_u32 as i32);
const KSPROPERTY_SUPPORT_GET: u32 = 1;

/// Creates the filter with one reference.
pub fn create() -> Result<IBaseFilter> {
    let formats = Format::offered(Client::open().map(|c| c.shape()));
    let core = Arc::new(Core {
        state: Mutex::new(State {
            filter: Weak::new(),
            name: [0; 128],
            graph: std::ptr::null_mut(),
            clock: None,
            activity: State_Stopped,
            format: formats[0],
            is_format_set: false,
            link: None,
            stream: None,
        }),
        formats,
        start: Arc::new(AtomicI64::new(PAUSED)),
    });
    let pin = Pin {
        core: core.clone(),
        _alive: Alive::new(),
    };
    let filter: IBaseFilter = Filter {
        core: core.clone(),
        pin: pin.into(),
        _alive: Alive::new(),
    }
    .into();
    core.lock().filter = filter.downgrade()?;
    Ok(filter)
}

struct Core {
    state: Mutex<State>,
    /// Fixed, so that the numbers of the formats stay the same.
    formats: Vec<Format>,
    start: Arc<AtomicI64>,
}

struct State {
    /// The pin can outlive the filter.
    filter: Weak<IBaseFilter>,
    name: [u16; 128],
    /// Not counted, as the graph demands, to avoid a cycle. The graph takes it back before it goes away.
    graph: *mut c_void,
    clock: Option<IReferenceClock>,
    activity: FILTER_STATE,
    /// What `GetFormat` reports.
    format: Format,
    /// The program chose `format`, so no other one will do.
    is_format_set: bool,
    link: Option<Link>,
    stream: Option<Stream>,
}

// SAFETY: DirectShow requires that all of these can be used from any thread, without marshaling.
unsafe impl Send for State {}

/// The connection to the pin of another filter.
#[derive(Clone)]
struct Link {
    peer: IPin,
    input: IMemInputPin,
    allocator: IMemAllocator,
    format: Format,
}

impl Core {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn graph(&self) -> Option<IFilterGraph> {
        let state = self.lock();
        // SAFETY: valid until the graph calls JoinFilterGraph again, which waits for the lock.
        unsafe { IFilterGraph::from_raw_borrowed(&state.graph).cloned() }
    }

    fn ensure_stopped(&self) -> Result<()> {
        if self.lock().activity == State_Stopped {
            Ok(())
        } else {
            Err(VFW_E_NOT_STOPPED.into())
        }
    }

    /// Pictures already flow while the graph is paused, so that others can prepare.
    fn activate(&self, activity: FILTER_STATE, start: i64) -> Result<()> {
        let mut state = self.lock();
        self.start.store(start, Ordering::Release);
        if state.stream.is_none()
            && let Some(link) = state.link.clone()
        {
            // Calls the allocator, which does not call back.
            state.stream = Some(Stream::start(Sink {
                input: link.input,
                allocator: link.allocator,
                clock: state.clock.clone(),
                format: link.format,
                start: self.start.clone(),
            })?);
        }
        state.activity = activity;
        Ok(())
    }

    fn stop(&self) {
        let stream = {
            let mut state = self.lock();
            state.activity = State_Stopped;
            state.stream.take()
        };
        if let Some(stream) = stream {
            stream.stop();
        }
        self.start.store(PAUSED, Ordering::Release);
    }

    /// The formats to try, in this order, for a request that may be incomplete.
    ///
    /// # Safety
    /// `wanted` is null or points to a media type.
    unsafe fn candidates(&self, wanted: *const AM_MEDIA_TYPE) -> Vec<Format> {
        // SAFETY: promised by the caller.
        if let Some(format) = unsafe { parse(wanted) } {
            return vec![format];
        }
        let mut formats = {
            let state = self.lock();
            if state.is_format_set {
                vec![state.format]
            } else {
                self.formats.clone()
            }
        };
        // SAFETY: promised by the caller.
        if let Some(wanted) = unsafe { wanted.as_ref() } {
            let any = GUID::zeroed();
            // With details that could not be parsed, there is no guessing what is wanted.
            if ![any, MEDIATYPE_Video].contains(&wanted.majortype)
                || ![any, FORMAT_VideoInfo].contains(&wanted.formattype)
                || !wanted.pbFormat.is_null()
            {
                return Vec::new();
            }
            formats.retain(|f| [any, subtype(f.pixels)].contains(&wanted.subtype));
        }
        formats
    }
}

/// Agrees with the other pin on a buffer for pictures.
fn negotiate(input: &IMemInputPin, format: Format) -> Result<IMemAllocator> {
    let len = i32::try_from(format.len()).map_err(|_| Error::from(E_INVALIDARG))?;
    // SAFETY: plain calls.
    unsafe {
        let wanted = input.GetAllocatorRequirements().unwrap_or_default();
        let wanted = ALLOCATOR_PROPERTIES {
            cBuffers: wanted.cBuffers.clamp(BUFFERS, 16),
            cbBuffer: wanted.cbBuffer.max(len),
            cbAlign: wanted.cbAlign.max(1),
            cbPrefix: wanted.cbPrefix.max(0),
        };
        let agree = |allocator: IMemAllocator| {
            let actual = allocator.SetProperties(&wanted)?;
            if actual.cbBuffer < len || actual.cBuffers < 1 {
                return Err(Error::from(VFW_E_NO_ALLOCATOR));
            }
            input.NotifyAllocator(&allocator, false)?;
            Ok(allocator)
        };
        input.GetAllocator().and_then(agree).or_else(|_| {
            agree(CoCreateInstance(
                &CLSID_MemoryAllocator,
                None,
                CLSCTX_INPROC_SERVER,
            )?)
        })
    }
}

fn utf16<const N: usize>(text: &str) -> [u16; N] {
    let mut buffer = [0; N];
    for (to, from) in buffer[..N - 1].iter_mut().zip(text.encode_utf16()) {
        *to = from;
    }
    buffer
}

#[implement(IBaseFilter)]
struct Filter {
    core: Arc<Core>,
    pin: IPin,
    _alive: Alive,
}

impl Drop for Filter {
    fn drop(&mut self) {
        // Graphs stop their filters first, but nobody has to use a graph.
        self.core.stop();
    }
}

impl IPersist_Impl for Filter_Impl {
    fn GetClassID(&self) -> Result<GUID> {
        Ok(GUID::from_u128(CLASS_ID))
    }
}

impl IMediaFilter_Impl for Filter_Impl {
    fn Stop(&self) -> Result<()> {
        self.core.stop();
        Ok(())
    }

    fn Pause(&self) -> Result<()> {
        self.core.activate(State_Paused, PAUSED)
    }

    fn Run(&self, start: i64) -> Result<()> {
        self.core.activate(State_Running, start)
    }

    fn GetState(&self, _timeout: u32) -> Result<FILTER_STATE> {
        Ok(self.core.lock().activity)
    }

    fn SetSyncSource(&self, clock: Ref<IReferenceClock>) -> Result<()> {
        let old = std::mem::replace(&mut self.core.lock().clock, clock.cloned());
        drop(old); // without the lock
        Ok(())
    }

    fn GetSyncSource(&self) -> Result<IReferenceClock> {
        let clock = self.core.lock().clock.clone();
        clock.ok_or_else(|| VFW_E_NO_CLOCK.into())
    }
}

impl IBaseFilter_Impl for Filter_Impl {
    fn EnumPins(&self) -> Result<IEnumPins> {
        Ok(Pins::create(self.pin.clone(), 0))
    }

    fn FindPin(&self, id: &PCWSTR) -> Result<IPin> {
        if id.is_null() {
            return Err(E_POINTER.into());
        }
        // SAFETY: not null, and strings from COM are terminated.
        if unsafe { id.as_wide() }
            .iter()
            .copied()
            .eq(PIN_NAME.encode_utf16())
        {
            Ok(self.pin.clone())
        } else {
            Err(VFW_E_NOT_FOUND.into())
        }
    }

    fn QueryFilterInfo(&self, info: *mut FILTER_INFO) -> Result<()> {
        if info.is_null() {
            return Err(E_POINTER.into());
        }
        let graph = self.core.graph();
        let info_of_this = FILTER_INFO {
            achName: self.core.lock().name,
            pGraph: ManuallyDrop::new(graph), // the caller releases it
        };
        // SAFETY: not null.
        unsafe { info.write(info_of_this) };
        Ok(())
    }

    fn JoinFilterGraph(&self, graph: Ref<IFilterGraph>, name: &PCWSTR) -> Result<()> {
        let mut state = self.core.lock();
        state.graph = graph
            .as_ref()
            .map_or(std::ptr::null_mut(), |graph| graph.as_raw());
        state.name = [0; 128];
        if !name.is_null() {
            // SAFETY: not null, and strings from COM are terminated.
            let name = unsafe { name.as_wide() };
            let len = name.len().min(127);
            state.name[..len].copy_from_slice(&name[..len]);
        }
        Ok(())
    }

    fn QueryVendorInfo(&self) -> Result<PWSTR> {
        Err(E_NOTIMPL.into())
    }
}

#[implement(IPin, IAMStreamConfig, IKsPropertySet)]
struct Pin {
    core: Arc<Core>,
    _alive: Alive,
}

impl IPin_Impl for Pin_Impl {
    fn Connect(&self, peer: Ref<IPin>, wanted: *const AM_MEDIA_TYPE) -> Result<()> {
        let peer = peer.ok()?;
        self.core.ensure_stopped()?;
        if self.core.lock().link.is_some() {
            return Err(VFW_E_ALREADY_CONNECTED.into());
        }
        // SAFETY: the pointers come from the graph, and `media_type` outlives the calls.
        unsafe {
            if peer.QueryDirection()? != PINDIR_INPUT {
                return Err(VFW_E_INVALID_DIRECTION.into());
            }
            let input: IMemInputPin = peer.cast().map_err(|_| Error::from(VFW_E_NO_TRANSPORT))?;
            let this: IPin = self.to_interface();
            let mut problem = Error::from(VFW_E_NO_ACCEPTABLE_TYPES);
            for format in self.core.candidates(wanted) {
                let media_type = MediaType::new(format)?;
                if peer.ReceiveConnection(&this, media_type.as_ptr()).is_err() {
                    continue;
                }
                match negotiate(&input, format) {
                    Ok(allocator) => {
                        let mut state = self.core.lock();
                        state.format = format;
                        state.link = Some(Link {
                            peer: peer.clone(),
                            input,
                            allocator,
                            format,
                        });
                        return Ok(());
                    }
                    Err(e) => {
                        let _ = peer.Disconnect();
                        problem = e;
                    }
                }
            }
            Err(problem)
        }
    }

    fn ReceiveConnection(&self, _: Ref<IPin>, _: *const AM_MEDIA_TYPE) -> Result<()> {
        Err(E_UNEXPECTED.into()) // only input pins do that
    }

    fn Disconnect(&self) -> Result<()> {
        self.core.ensure_stopped()?;
        let link = self.core.lock().link.take();
        match link {
            Some(_) => Ok(()),
            None => Err(Error::from_hresult(S_FALSE)),
        }
    }

    fn ConnectedTo(&self) -> Result<IPin> {
        let state = self.core.lock();
        let link = state.link.as_ref();
        link.map(|l| l.peer.clone())
            .ok_or_else(|| VFW_E_NOT_CONNECTED.into())
    }

    fn ConnectionMediaType(&self, to: *mut AM_MEDIA_TYPE) -> Result<()> {
        if to.is_null() {
            return Err(E_POINTER.into());
        }
        let format = self.core.lock().link.as_ref().map(|l| l.format);
        // SAFETY: not null.
        unsafe {
            match format {
                Some(format) => {
                    MediaType::new(format)?.write_to(to);
                    Ok(())
                }
                None => {
                    // As documented. Callers free what it points to.
                    to.write_bytes(0, 1);
                    Err(VFW_E_NOT_CONNECTED.into())
                }
            }
        }
    }

    fn QueryPinInfo(&self, info: *mut PIN_INFO) -> Result<()> {
        if info.is_null() {
            return Err(E_POINTER.into());
        }
        let info_of_this = PIN_INFO {
            pFilter: ManuallyDrop::new(self.core.lock().filter.upgrade()), // the caller releases it
            dir: PINDIR_OUTPUT,
            achName: utf16(PIN_NAME),
        };
        // SAFETY: not null.
        unsafe { info.write(info_of_this) };
        Ok(())
    }

    fn QueryDirection(&self) -> Result<PIN_DIRECTION> {
        Ok(PINDIR_OUTPUT)
    }

    fn QueryId(&self) -> Result<PWSTR> {
        let id: Vec<u16> = PIN_NAME.encode_utf16().chain([0]).collect();
        // SAFETY: checked for null, and as long as the string.
        unsafe {
            let copy: *mut u16 = CoTaskMemAlloc(id.len() * 2).cast();
            if copy.is_null() {
                return Err(E_OUTOFMEMORY.into());
            }
            copy.copy_from_nonoverlapping(id.as_ptr(), id.len());
            Ok(PWSTR(copy))
        }
    }

    fn QueryAccept(&self, wanted: *const AM_MEDIA_TYPE) -> HRESULT {
        // SAFETY: comes from the program that uses the camera.
        let wanted = unsafe { parse(wanted) };
        let is_accepted = match (&self.core.lock().link, wanted) {
            // The format stays the same for the whole connection.
            (Some(link), Some(wanted)) => {
                let interval = link.format.interval;
                link.format == Format { interval, ..wanted }
            }
            (None, Some(_)) => true,
            (_, None) => false,
        };
        if is_accepted { S_OK } else { S_FALSE }
    }

    fn EnumMediaTypes(&self) -> Result<IEnumMediaTypes> {
        let state = self.core.lock();
        let formats = if state.is_format_set {
            vec![state.format]
        } else {
            self.core.formats.clone()
        };
        Ok(MediaTypes::create(formats, 0))
    }

    fn QueryInternalConnections(&self, _: OutRef<IPin>, _: *mut u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    // These go from outputs to inputs, not the other way round.

    fn EndOfStream(&self) -> Result<()> {
        Err(E_UNEXPECTED.into())
    }

    fn BeginFlush(&self) -> Result<()> {
        Err(E_UNEXPECTED.into())
    }

    fn EndFlush(&self) -> Result<()> {
        Err(E_UNEXPECTED.into())
    }

    fn NewSegment(&self, _: i64, _: i64, _: f64) -> Result<()> {
        Err(E_UNEXPECTED.into())
    }
}

impl IAMStreamConfig_Impl for Pin_Impl {
    fn SetFormat(&self, wanted: *const AM_MEDIA_TYPE) -> Result<()> {
        let format = if wanted.is_null() {
            None
        } else {
            // SAFETY: comes from the program that uses the camera.
            Some(unsafe { parse(wanted) }.ok_or(Error::from(VFW_E_INVALIDMEDIATYPE))?)
        };
        let peer = {
            let mut state = self.core.lock();
            let current = state.link.as_ref().map(|l| l.format);
            if format.is_some() && format == current {
                state.is_format_set = true;
                return Ok(());
            }
            if state.activity != State_Stopped {
                return Err(VFW_E_NOT_STOPPED.into());
            }
            match &state.link {
                Some(link) => link.peer.clone(),
                None => {
                    state.format = format.unwrap_or(self.core.formats[0]);
                    state.is_format_set = format.is_some();
                    return Ok(());
                }
            }
        };
        // Connected, so the other side has to agree, and the graph has to connect the two again.
        let format_or_default = format.unwrap_or(self.core.formats[0]);
        let media_type = MediaType::new(format_or_default)?;
        // SAFETY: `media_type` outlives the call.
        if unsafe { peer.QueryAccept(media_type.as_ptr()) } != S_OK {
            return Err(VFW_E_INVALIDMEDIATYPE.into());
        }
        let graph = self.core.graph().ok_or(Error::from(E_UNEXPECTED))?;
        {
            let mut state = self.core.lock();
            state.format = format_or_default;
            state.is_format_set = format.is_some();
        }
        let this: IPin = self.to_interface();
        // SAFETY: a plain call.
        unsafe { graph.Reconnect(&this) }
    }

    fn GetFormat(&self) -> Result<*mut AM_MEDIA_TYPE> {
        let format = self.core.lock().format;
        MediaType::new(format)?.into_raw()
    }

    fn GetNumberOfCapabilities(&self, count: *mut i32, size: *mut i32) -> Result<()> {
        if count.is_null() || size.is_null() {
            return Err(E_POINTER.into());
        }
        // SAFETY: not null.
        unsafe {
            count.write(self.core.formats.len() as i32);
            size.write(size_of::<VIDEO_STREAM_CONFIG_CAPS>() as i32);
        }
        Ok(())
    }

    fn GetStreamCaps(&self, i: i32, to: *mut *mut AM_MEDIA_TYPE, caps: *mut u8) -> Result<()> {
        if to.is_null() || caps.is_null() {
            return Err(E_POINTER.into());
        }
        let i = usize::try_from(i).map_err(|_| Error::from(E_INVALIDARG))?;
        let Some(format) = self.core.formats.get(i) else {
            return Err(Error::from_hresult(S_FALSE));
        };
        let size = SIZE {
            cx: format.width as i32,
            cy: format.height as i32,
        };
        let bits = |interval| {
            let bits = format.len() as i64 * 8 * SECOND / interval;
            i32::try_from(bits).unwrap_or(i32::MAX)
        };
        let (fastest, slowest) = (SECOND / 60, SECOND);
        let caps_of_this = VIDEO_STREAM_CONFIG_CAPS {
            guid: FORMAT_VideoInfo,
            InputSize: size,
            MinCroppingSize: size,
            MaxCroppingSize: size,
            CropGranularityX: 1,
            CropGranularityY: 1,
            CropAlignX: 1,
            CropAlignY: 1,
            MinOutputSize: size,
            MaxOutputSize: size,
            OutputGranularityX: 1,
            OutputGranularityY: 1,
            MinFrameInterval: fastest,
            MaxFrameInterval: slowest,
            MinBitsPerSecond: bits(slowest),
            MaxBitsPerSecond: bits(fastest),
            ..Default::default()
        };
        // SAFETY: not null, and `caps` has the size from GetNumberOfCapabilities.
        unsafe {
            to.write(MediaType::new(*format)?.into_raw()?);
            caps.cast::<VIDEO_STREAM_CONFIG_CAPS>()
                .write_unaligned(caps_of_this);
        }
        Ok(())
    }
}

/// Only there to say that the pin is one of a camera.
impl IKsPropertySet_Impl for Pin_Impl {
    fn Set(
        &self,
        _: *const GUID,
        _: u32,
        _: *const c_void,
        _: u32,
        _: *const c_void,
        _: u32,
    ) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn Get(
        &self,
        set: *const GUID,
        id: u32,
        _: *const c_void,
        _: u32,
        to: *mut c_void,
        size: u32,
        written: *mut u32,
    ) -> Result<()> {
        self.QuerySupported(set, id)?;
        if to.is_null() && written.is_null() {
            return Err(E_POINTER.into());
        }
        // SAFETY: written to only if not null and large enough.
        unsafe {
            if !written.is_null() {
                written.write(size_of::<GUID>() as u32);
            }
            if !to.is_null() {
                if (size as usize) < size_of::<GUID>() {
                    return Err(E_UNEXPECTED.into());
                }
                to.cast::<GUID>().write_unaligned(PIN_CATEGORY_CAPTURE);
            }
        }
        Ok(())
    }

    fn QuerySupported(&self, set: *const GUID, id: u32) -> Result<u32> {
        // SAFETY: null or a GUID.
        if unsafe { set.as_ref() } != Some(&AMPROPSETID_Pin) {
            Err(E_PROP_SET_UNSUPPORTED.into())
        } else if id != AMPROPERTY_PIN_CATEGORY.0 as u32 {
            Err(E_PROP_ID_UNSUPPORTED.into())
        } else {
            Ok(KSPROPERTY_SUPPORT_GET)
        }
    }
}

/// The position in a list, for the enumerators.
struct Cursor {
    next: AtomicU32,
    len: u32,
}

impl Cursor {
    fn new(next: u32, len: usize) -> Self {
        Self {
            next: next.into(),
            len: len as u32,
        }
    }

    fn position(&self) -> u32 {
        self.next.load(Ordering::Relaxed)
    }

    /// Moves on by up to `count` and returns what was passed.
    fn take(&self, count: u32) -> std::ops::Range<usize> {
        let end = |next: u32| next.saturating_add(count).min(self.len);
        let update = |next| Some(end(next));
        let start = self
            .next
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, update)
            .unwrap_or_else(|next| next);
        start as usize..end(start) as usize
    }

    fn skip(&self, count: u32) -> Result<()> {
        if self.take(count).len() == count as usize {
            Ok(())
        } else {
            Err(Error::from_hresult(S_FALSE))
        }
    }

    /// What `Next` has in common: `write` puts item `.0` into place `.1`.
    ///
    /// # Safety
    /// `fetched` is null or can be written to.
    unsafe fn next(
        &self,
        count: u32,
        to_is_null: bool,
        fetched: *mut u32,
        mut write: impl FnMut(usize, usize) -> Result<()>,
    ) -> HRESULT {
        if to_is_null || (fetched.is_null() && count != 1) {
            return E_POINTER;
        }
        let mut written = 0;
        let mut result = Ok(());
        for (place, item) in self.take(count).enumerate() {
            result = write(item, place);
            if result.is_err() {
                break;
            }
            written += 1;
        }
        if !fetched.is_null() {
            // SAFETY: promised by the caller.
            unsafe { fetched.write(written) };
        }
        match result {
            Err(e) if written == 0 => e.code(),
            _ if written == count => S_OK,
            _ => S_FALSE,
        }
    }
}

#[implement(IEnumPins)]
struct Pins {
    pin: IPin,
    cursor: Cursor,
    _alive: Alive,
}

impl Pins {
    fn create(pin: IPin, next: u32) -> IEnumPins {
        let pins = Self {
            pin,
            cursor: Cursor::new(next, 1),
            _alive: Alive::new(),
        };
        pins.into()
    }
}

impl IEnumPins_Impl for Pins_Impl {
    fn Next(&self, count: u32, to: *mut Option<IPin>, fetched: *mut u32) -> HRESULT {
        // SAFETY: `to` has room for `count` pins, and what is there is garbage.
        unsafe {
            self.cursor.next(count, to.is_null(), fetched, |_, place| {
                to.add(place).write(Some(self.pin.clone()));
                Ok(())
            })
        }
    }

    fn Skip(&self, count: u32) -> Result<()> {
        self.cursor.skip(count)
    }

    fn Reset(&self) -> Result<()> {
        self.cursor.next.store(0, Ordering::Relaxed);
        Ok(())
    }

    fn Clone(&self) -> Result<IEnumPins> {
        Ok(Pins::create(self.pin.clone(), self.cursor.position()))
    }
}

#[implement(IEnumMediaTypes)]
struct MediaTypes {
    formats: Vec<Format>,
    cursor: Cursor,
    _alive: Alive,
}

impl MediaTypes {
    fn create(formats: Vec<Format>, next: u32) -> IEnumMediaTypes {
        let types = Self {
            cursor: Cursor::new(next, formats.len()),
            formats,
            _alive: Alive::new(),
        };
        types.into()
    }
}

impl IEnumMediaTypes_Impl for MediaTypes_Impl {
    fn Next(&self, count: u32, to: *mut *mut AM_MEDIA_TYPE, fetched: *mut u32) -> HRESULT {
        // SAFETY: `to` has room for `count` pointers.
        unsafe {
            self.cursor
                .next(count, to.is_null(), fetched, |item, place| {
                    let media_type = MediaType::new(self.formats[item])?.into_raw()?;
                    to.add(place).write(media_type);
                    Ok(())
                })
        }
    }

    fn Skip(&self, count: u32) -> Result<()> {
        self.cursor.skip(count)
    }

    fn Reset(&self) -> Result<()> {
        self.cursor.next.store(0, Ordering::Relaxed);
        Ok(())
    }

    fn Clone(&self) -> Result<IEnumMediaTypes> {
        let formats = self.formats.clone();
        Ok(MediaTypes::create(formats, self.cursor.position()))
    }
}

/// Makes filters for `CoCreateInstance`.
#[implement(IClassFactory)]
pub struct Factory {
    pub(crate) _alive: Alive,
}

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(
        &self,
        outer: Ref<IUnknown>,
        id: *const GUID,
        to: *mut *mut c_void,
    ) -> Result<()> {
        if id.is_null() || to.is_null() {
            return Err(E_POINTER.into());
        }
        // SAFETY: not null.
        unsafe {
            to.write(std::ptr::null_mut());
            if !outer.is_null() {
                return Err(CLASS_E_NOAGGREGATION.into());
            }
            create()?.query(id, to).ok()
        }
    }

    fn LockServer(&self, is_locked: BOOL) -> Result<()> {
        Alive::lock(is_locked.as_bool());
        Ok(())
    }
}

/// For the entry in the registry.
pub fn name() -> [u16; 128] {
    utf16(NAME)
}

pub fn pin_name() -> [u16; 128] {
    utf16(PIN_NAME)
}
