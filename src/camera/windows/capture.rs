//! Pictures from a physical camera, by way of Media Foundation.
//!
//! Reading blocks for as long as the driver likes, so it happens on a thread of its own, which only ever keeps the latest
//! picture. Whoever waits for one waits for a limited time.

use std::ffi::c_void;
use std::mem::transmute;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use crossbeam_channel::{Receiver, RecvTimeoutError, bounded};
use windows::Win32::Foundation::{E_ACCESSDENIED, RPC_E_CHANGED_MODE};
use windows::Win32::Media::MediaFoundation::{
    IMF2DBuffer2, IMFActivate, IMFAttributes, IMFMediaBuffer, IMFMediaSource, IMFMediaType,
    IMFSample, IMFSourceReader, IMFSourceReaderEx, MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME,
    MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE, MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
    MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_HW_SOURCE,
    MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK, MF_E_HW_MFT_FAILED_START_STREAMING,
    MF_E_VIDEO_RECORDING_DEVICE_INVALIDATED, MF_E_VIDEO_RECORDING_DEVICE_PREEMPTED, MF_LOW_LATENCY,
    MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE,
    MF_SOURCE_READER_ALL_STREAMS, MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING,
    MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED,
    MF_SOURCE_READERF_ENDOFSTREAM, MF_SOURCE_READERF_ERROR, MF_VERSION, MF2DBuffer_LockFlags_Read,
    MFMediaType_Video, MFSTARTUP_LITE, MFVideoFormat_I420, MFVideoFormat_IYUV, MFVideoFormat_MJPG,
    MFVideoFormat_NV12, MFVideoFormat_RGB24, MFVideoFormat_RGB32, MFVideoFormat_UYVY,
    MFVideoFormat_YUY2, MFVideoFormat_YV12,
};
use windows::Win32::System::Com::{
    COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::core::{Error, GUID, HRESULT, Interface, PCSTR, PCWSTR, PWSTR, s, w};

use super::fit::Source;
use super::protocol::Shape;
use super::select::{Device, Mode, cost, find, is_own};

const STREAM: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
/// How long to wait for the driver at the end. After that, the thread is left to itself.
const PATIENCE: Duration = Duration::from_secs(2);

pub type Function = unsafe extern "system" fn() -> isize;
type Startup = unsafe extern "system" fn(u32, u32) -> HRESULT;
type Shutdown = unsafe extern "system" fn() -> HRESULT;
type CreateAttributes = unsafe extern "system" fn(*mut Option<IMFAttributes>, u32) -> HRESULT;
type CreateMediaType = unsafe extern "system" fn(*mut Option<IMFMediaType>) -> HRESULT;
type Enumerate =
    unsafe extern "system" fn(*mut c_void, *mut *mut Option<IMFActivate>, *mut u32) -> HRESULT;
type CreateReader =
    unsafe extern "system" fn(*mut c_void, *mut c_void, *mut Option<IMFSourceReader>) -> HRESULT;

/// The functions of Media Foundation. Not linked: the N editions of Windows come without it, and airsub without a camera
/// must start there as well.
struct Api {
    startup: Startup,
    shutdown: Shutdown,
    create_attributes: CreateAttributes,
    create_media_type: CreateMediaType,
    enumerate: Enumerate,
    create_reader: CreateReader,
}

impl Api {
    fn get() -> Result<&'static Self> {
        static API: OnceLock<Option<Api>> = OnceLock::new();
        API.get_or_init(|| Self::load().ok()).as_ref().context(
            "Media Foundation is missing: on an N edition of Windows, install the Media Feature Pack",
        )
    }

    fn load() -> windows::core::Result<Self> {
        let platform = |name| function(w!("mfplat.dll"), name);
        let core = |name| function(w!("mf.dll"), name);
        let reader = |name| function(w!("mfreadwrite.dll"), name);
        // SAFETY: the signatures are those in mfapi.h, mfidl.h and mfreadwrite.h.
        unsafe {
            Ok(Self {
                startup: transmute::<Function, Startup>(platform(s!("MFStartup"))?),
                shutdown: transmute::<Function, Shutdown>(platform(s!("MFShutdown"))?),
                create_attributes: transmute::<Function, CreateAttributes>(platform(s!(
                    "MFCreateAttributes"
                ))?),
                create_media_type: transmute::<Function, CreateMediaType>(platform(s!(
                    "MFCreateMediaType"
                ))?),
                enumerate: transmute::<Function, Enumerate>(core(s!("MFEnumDeviceSources"))?),
                create_reader: transmute::<Function, CreateReader>(reader(s!(
                    "MFCreateSourceReaderFromMediaSource"
                ))?),
            })
        }
    }
}

/// A function that some versions or editions of Windows do not have. Linked, it would keep airsub from starting there.
pub fn function(library: PCWSTR, name: PCSTR) -> windows::core::Result<Function> {
    // SAFETY: plain calls. The libraries of Windows itself, never unloaded.
    unsafe {
        let library = LoadLibraryExW(library, None, LOAD_LIBRARY_SEARCH_SYSTEM32)?;
        GetProcAddress(library, name).ok_or_else(Error::from_thread)
    }
}

/// Media Foundation, ready for use on this thread. Outlives everything that was made with it.
pub struct Session {
    api: &'static Api,
    has_com: bool,
}

impl Session {
    pub fn new() -> Result<Self> {
        let api = Api::get()?;
        // SAFETY: balanced in `drop`.
        unsafe {
            let com = CoInitializeEx(None, COINIT_MULTITHREADED);
            // A thread that already has windows is fine as well.
            if com.is_err() && com != RPC_E_CHANGED_MODE {
                com.ok().context("cannot start COM")?;
            }
            let session = Self {
                api,
                has_com: com.is_ok(),
            };
            if let Err(e) = (api.startup)(MF_VERSION, MFSTARTUP_LITE).ok() {
                if session.has_com {
                    CoUninitialize();
                }
                std::mem::forget(session);
                return Err(e).context("cannot start Media Foundation");
            }
            Ok(session)
        }
    }

    /// All cameras but airsub's own.
    pub fn devices(&self) -> Result<Vec<Device>> {
        let devices = self.enumerate().context("cannot list the cameras")?;
        Ok(devices.into_iter().map(|(device, _)| device).collect())
    }

    fn enumerate(&self) -> windows::core::Result<Vec<(Device, IMFActivate)>> {
        let attributes = self.attributes()?;
        let mut found = Vec::new();
        // SAFETY: the array and the references in it are ours, and each is taken out once.
        unsafe {
            attributes.SetGUID(
                &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
                &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
            )?;
            let mut list = std::ptr::null_mut();
            let mut count = 0;
            (self.api.enumerate)(attributes.as_raw(), &mut list, &mut count).ok()?;
            for i in 0..count as usize {
                found.extend(list.add(i).read());
            }
            CoTaskMemFree(Some(list.cast()));
        }
        let describe = |activate: IMFActivate| {
            let text = |key| text(&activate, key).unwrap_or_default();
            let device = Device {
                id: text(&MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK),
                name: text(&MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME),
                // SAFETY: a plain call. Cameras that do not say are taken for real ones.
                is_hardware: unsafe {
                    activate.GetUINT32(&MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_HW_SOURCE)
                } != Ok(0),
            };
            (device, activate)
        };
        Ok(found
            .into_iter()
            .map(describe)
            .filter(|(device, _)| !is_own(&device.name))
            .collect())
    }

    fn attributes(&self) -> windows::core::Result<IMFAttributes> {
        let mut attributes = None;
        // SAFETY: the pointer is to a local.
        unsafe { (self.api.create_attributes)(&mut attributes, 4).ok()? };
        attributes.ok_or_else(Error::empty)
    }

    fn rgb_type(&self) -> windows::core::Result<IMFMediaType> {
        let mut media_type = None;
        // SAFETY: the pointers are to a local and to constants.
        unsafe {
            (self.api.create_media_type)(&mut media_type).ok()?;
            let media_type = media_type.ok_or_else(Error::empty)?;
            media_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            media_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
            Ok(media_type)
        }
    }

    /// Opens a camera in the mode that suits `shape` best, with conversion to 32 bits per pixel.
    fn open(&self, device: &IMFActivate, shape: Shape) -> Result<Opened<'_>> {
        // SAFETY: plain calls with pointers to locals.
        unsafe {
            let source: IMFMediaSource = device.ActivateObject().map_err(explain)?;
            let mut opened = Opened {
                source,
                reader: None,
                _session: self,
            };
            let attributes = self.attributes()?;
            attributes.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
            // Older versions of Windows may not know it.
            let _ = attributes.SetUINT32(&MF_LOW_LATENCY, 1);
            let mut reader = None;
            (self.api.create_reader)(opened.source.as_raw(), attributes.as_raw(), &mut reader)
                .ok()
                .map_err(explain)?;
            let reader = reader.context("cannot read from the camera")?;
            opened.reader = Some(reader.clone());
            // Some cameras also have a microphone or a stream for photos.
            reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
            reader.SetStreamSelection(STREAM, true)?;

            let mut modes = Vec::new();
            for i in 0.. {
                // The end of the list is an error, too.
                let Ok(native) = reader.GetNativeMediaType(STREAM, i) else {
                    break;
                };
                if let Some(mode) = mode(&native) {
                    let cost = cost(&mode, shape.width, shape.height, shape.fps);
                    modes.push((cost, mode, native));
                }
            }
            modes.sort_by(|a, b| a.0.total_cmp(&b.0));
            let rgb = self.rgb_type()?;
            let extended: IMFSourceReaderEx = reader.cast()?;
            let mut problem = None;
            for (_, mode, native) in modes {
                let result = extended
                    .SetNativeMediaType(STREAM, &native)
                    .and_then(|_| reader.SetCurrentMediaType(STREAM, None, &rgb));
                match result {
                    Ok(()) => {
                        log::info!(
                            "camera picture: {}x{}, {:.0} per second{}",
                            mode.width,
                            mode.height,
                            mode.fps,
                            if mode.is_compressed {
                                ", compressed"
                            } else {
                                ""
                            }
                        );
                        return Ok(opened);
                    }
                    Err(e) => problem = Some(e),
                }
            }
            match problem {
                Some(e) => Err(explain(e)),
                None => bail!("the camera offers no picture format that airsub can read"),
            }
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: balances `new`.
        unsafe {
            let _ = (self.api.shutdown)();
            if self.has_com {
                CoUninitialize();
            }
        }
    }
}

/// Lets go of the camera when dropped, so that its light goes out.
struct Opened<'a> {
    source: IMFMediaSource,
    reader: Option<IMFSourceReader>,
    _session: &'a Session,
}

impl Drop for Opened<'_> {
    fn drop(&mut self) {
        self.reader = None;
        // SAFETY: a plain call.
        let _ = unsafe { self.source.Shutdown() };
    }
}

fn text(from: &IMFAttributes, key: &GUID) -> windows::core::Result<String> {
    let mut text = PWSTR::null();
    let mut len = 0;
    // SAFETY: the string is ours to free, and not null after success.
    unsafe {
        from.GetAllocatedString(key, &mut text, &mut len)?;
        let copy = String::from_utf16_lossy(text.as_wide());
        CoTaskMemFree(Some(text.0.cast()));
        Ok(copy)
    }
}

/// None for formats that need more time than video in a meeting has, and for nonsense.
fn mode(native: &IMFMediaType) -> Option<Mode> {
    // SAFETY: plain calls.
    let (subtype, size, rate) = unsafe {
        (
            native.GetGUID(&MF_MT_SUBTYPE).ok()?,
            native.GetUINT64(&MF_MT_FRAME_SIZE).ok()?,
            native.GetUINT64(&MF_MT_FRAME_RATE).unwrap_or(30 << 32 | 1),
        )
    };
    let is_compressed = subtype == MFVideoFormat_MJPG;
    let is_raw = [
        MFVideoFormat_NV12,
        MFVideoFormat_YUY2,
        MFVideoFormat_UYVY,
        MFVideoFormat_I420,
        MFVideoFormat_IYUV,
        MFVideoFormat_YV12,
        MFVideoFormat_RGB24,
        MFVideoFormat_RGB32,
    ]
    .contains(&subtype);
    let (width, height) = halves(size);
    let (pictures, seconds) = halves(rate);
    ((is_raw || is_compressed) && width > 0 && height > 0).then(|| Mode {
        width,
        height,
        fps: pictures as f32 / seconds.max(1) as f32,
        is_compressed,
    })
}

fn halves(both: u64) -> (u32, u32) {
    ((both >> 32) as u32, both as u32)
}

fn explain(e: Error) -> anyhow::Error {
    let reason = match e.code() {
        E_ACCESSDENIED => {
            "Windows does not let airsub use the camera: \
             allow it for desktop apps in Settings > Privacy & security > Camera"
        }
        MF_E_VIDEO_RECORDING_DEVICE_INVALIDATED => "the camera was disconnected",
        MF_E_VIDEO_RECORDING_DEVICE_PREEMPTED | MF_E_HW_MFT_FAILED_START_STREAMING => {
            "the camera is busy: close other programs that use it"
        }
        _ => "the camera does not work",
    };
    anyhow!(e).context(reason)
}

/// Where the pixels are in a buffer.
#[derive(Clone, Copy)]
struct Layout {
    width: usize,
    height: usize,
    /// Of a buffer that is not two-dimensional itself.
    pitch: isize,
}

impl Layout {
    fn of(reader: &IMFSourceReader) -> windows::core::Result<Self> {
        // SAFETY: plain calls.
        unsafe {
            let current = reader.GetCurrentMediaType(STREAM)?;
            let (width, height) = halves(current.GetUINT64(&MF_MT_FRAME_SIZE)?);
            let pitch = match current.GetUINT32(&MF_MT_DEFAULT_STRIDE) {
                Ok(pitch) => pitch as i32 as isize,
                // By convention, RGB pictures start at the bottom.
                Err(_) => -(width as isize * 4),
            };
            Ok(Self {
                width: width as usize,
                height: height as usize,
                pitch,
            })
        }
    }
}

/// A picture that still is where the camera or the decoder put it.
pub struct Picture {
    sample: IMFSample,
    layout: Layout,
}

// SAFETY: samples and buffers of Media Foundation can be used from any thread.
unsafe impl Send for Picture {}

impl Picture {
    pub fn read<T>(&self, read: impl FnOnce(&Source) -> T) -> Result<T> {
        let Layout {
            width,
            height,
            pitch,
        } = self.layout;
        // SAFETY: Windows says how long the memory is, and `Source` checks that everything is inside. It is unlocked on
        // every way out.
        unsafe {
            let buffer = if self.sample.GetBufferCount()? == 1 {
                self.sample.GetBufferByIndex(0)?
            } else {
                self.sample.ConvertToContiguousBuffer()?
            };
            if let Ok(buffer) = buffer.cast::<IMF2DBuffer2>() {
                let (mut top, mut start) = (std::ptr::null_mut(), std::ptr::null_mut());
                let (mut pitch, mut len) = (0, 0);
                buffer.Lock2DSize(
                    MF2DBuffer_LockFlags_Read,
                    &mut top,
                    &mut pitch,
                    &mut start,
                    &mut len,
                )?;
                let _unlock = Unlock(|| {
                    let _ = buffer.Unlock2D();
                });
                let bytes = slice(start, len);
                let top = (top as usize).wrapping_sub(start as usize);
                let source = Source::new(bytes, top, pitch as isize, width, height);
                return source.as_ref().map(read).context(CUT_OFF);
            }
            let buffer: IMFMediaBuffer = buffer;
            let (mut start, mut len) = (std::ptr::null_mut(), 0);
            buffer.Lock(&mut start, None, Some(&mut len))?;
            let _unlock = Unlock(|| {
                let _ = buffer.Unlock();
            });
            let bytes = slice(start, len);
            let top = if pitch < 0 {
                pitch.unsigned_abs() * height.saturating_sub(1)
            } else {
                0
            };
            let source = Source::new(bytes, top, pitch, width, height);
            source.as_ref().map(read).context(CUT_OFF)
        }
    }
}

const CUT_OFF: &str = "the camera sends pictures that are smaller than announced";

/// # Safety
/// `start` is null or has `len` bytes that do not change during `'a`.
unsafe fn slice<'a>(start: *const u8, len: u32) -> &'a [u8] {
    if start.is_null() {
        return &[];
    }
    // SAFETY: promised by the caller.
    unsafe { std::slice::from_raw_parts(start, len as usize) }
}

struct Unlock<F: FnMut()>(F);

impl<F: FnMut()> Drop for Unlock<F> {
    fn drop(&mut self) {
        (self.0)();
    }
}

/// A running camera. Stops when dropped.
pub struct Capture {
    shared: Arc<Shared>,
    /// Disconnected when the thread has let go of the camera.
    running: Receiver<()>,
}

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    latest: Mutex<Latest>,
    arrived: Condvar,
}

#[derive(Default)]
struct Latest {
    picture: Option<Picture>,
    problem: Option<anyhow::Error>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Latest> {
        self.latest.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Capture {
    /// Returns right away. Problems with the device come from [`Self::next`].
    pub fn start(device: &str, shape: Shape) -> Result<Self> {
        let shared = Arc::new(Shared::default());
        let (ended, running) = bounded(0);
        let capture = Self {
            shared: shared.clone(),
            running,
        };
        let device = device.to_owned();
        std::thread::Builder::new()
            .name("airsub-camera-in".into())
            .spawn(move || {
                let _ended = ended;
                if let Err(e) = capture_until_stopped(&device, shape, &shared) {
                    shared.lock().problem = Some(e);
                    shared.arrived.notify_one();
                }
            })
            .context("cannot start the thread for the camera")?;
        Ok(capture)
    }

    /// The latest picture that was not returned yet. Waits up to `timeout` for one.
    pub fn next(&self, timeout: Duration) -> Result<Option<Picture>> {
        let is_idle = |latest: &mut Latest| latest.picture.is_none() && latest.problem.is_none();
        let (mut latest, _) = self
            .shared
            .arrived
            .wait_timeout_while(self.shared.lock(), timeout, is_idle)
            .unwrap_or_else(PoisonError::into_inner);
        match latest.problem.take() {
            Some(problem) => Err(problem),
            None => Ok(latest.picture.take()),
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        if self.running.recv_timeout(PATIENCE) == Err(RecvTimeoutError::Timeout) {
            log::warn!("the camera's driver does not respond; not waiting for it any longer");
        }
    }
}

fn capture_until_stopped(device: &str, shape: Shape, shared: &Shared) -> Result<()> {
    let is_stopped = || shared.stop.load(Ordering::Relaxed);
    let session = Session::new()?;
    let mut devices = session.enumerate().context("cannot list the cameras")?;
    let names: Vec<_> = devices.iter().map(|(device, _)| device.clone()).collect();
    let (device, activate) = devices.swap_remove(find(&names, device)?);
    drop(devices);
    log::info!("camera: {}", device.name);
    if is_stopped() {
        return Ok(());
    }
    let opened = session
        .open(&activate, shape)
        .with_context(|| format!("cannot open the camera \"{}\"", device.name))?;
    let reader = opened.reader.as_ref().context("no reader")?;
    let mut layout = Layout::of(reader)?;
    while !is_stopped() {
        let (mut flags, mut sample) = (0, None);
        // SAFETY: the pointers are to locals.
        unsafe {
            reader
                .ReadSample(STREAM, 0, None, Some(&mut flags), None, Some(&mut sample))
                .map_err(explain)?;
        }
        let has = |flag: i32| flags & flag as u32 != 0;
        if has(MF_SOURCE_READERF_ERROR.0) || has(MF_SOURCE_READERF_ENDOFSTREAM.0) {
            bail!("the camera stopped sending pictures");
        }
        if has(MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0) {
            layout = Layout::of(reader)?;
        }
        // Without a sample, there is just a gap in the stream.
        if let Some(sample) = sample {
            let picture = Picture { sample, layout };
            let old = shared.lock().picture.replace(picture);
            shared.arrived.notify_one();
            drop(old); // back to the camera, without the lock
        }
    }
    shared.lock().picture = None;
    Ok(())
}
