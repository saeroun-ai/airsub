//! A camera in PipeWire, the media server of current Linux desktops. Needs no kernel module.
//!
//! libpipewire is opened when the camera starts, so airsub also builds and runs without it. The declarations below are
//! from PipeWire's public headers. Its ABI is stable: structures only grow at their end.
//!
//! airsub drives the graph: whoever watches the camera runs once for each picture, right after it was made.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::marker::PhantomPinned;
use std::pin::Pin;
use std::ptr::{NonNull, null, null_mut};
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use anyhow::{Context, Result, anyhow, bail, ensure};

use super::convert::write_yuy2;
use super::pod::{self, Chosen, Pixels, Pod};
use super::{Draw, Sink, Size};
use crate::camera::NAME;

const LIBRARY: &CStr = c"libpipewire-0.3.so.0";
/// What the node is called in scripts and configuration files.
const NODE: &CStr = c"airsub-camera";

const DIRECTION_OUTPUT: c_int = 1;
const ID_ANY: u32 = u32::MAX;
const FLAG_MAP_BUFFERS: c_int = 1 << 2;
const FLAG_DRIVER: c_int = 1 << 3;

const STATE_ERROR: c_int = -1;
const STATE_UNCONNECTED: c_int = 0;
const STATE_PAUSED: c_int = 2;
const STATE_STREAMING: c_int = 3;

/// Types that only libpipewire looks into.
#[repr(C)]
struct ThreadLoop([u8; 0]);
#[repr(C)]
struct Loop([u8; 0]);
#[repr(C)]
struct Stream([u8; 0]);
#[repr(C)]
struct Properties([u8; 0]);

#[repr(C)]
struct DictItem {
    key: *const c_char,
    value: *const c_char,
}

#[repr(C)]
struct Dict {
    flags: u32,
    n_items: u32,
    items: *const DictItem,
}

#[repr(C)]
struct PwBuffer {
    buffer: *mut SpaBuffer,
    // More follows.
}

#[repr(C)]
struct SpaBuffer {
    n_metas: u32,
    n_datas: u32,
    metas: *mut Meta,
    datas: *mut Data,
}

#[repr(C)]
struct Meta {
    kind: u32,
    size: u32,
    data: *mut c_void,
}

#[repr(C)]
struct Header {
    flags: u32,
    offset: u32,
    pts: i64,
    dts_offset: i64,
    seq: u64,
}

#[repr(C)]
struct Data {
    kind: u32,
    flags: u32,
    fd: i64,
    mapoffset: u32,
    maxsize: u32,
    data: *mut c_void,
    chunk: *mut Chunk,
}

#[repr(C)]
struct Chunk {
    offset: u32,
    size: u32,
    stride: i32,
    flags: i32,
}

type OnState = unsafe extern "C" fn(*mut c_void, c_int, c_int, *const c_char);
type OnParam = unsafe extern "C" fn(*mut c_void, u32, *const u32);

/// `struct pw_stream_events`. Those that are not used have no type here.
#[repr(C)]
struct Events {
    version: u32,
    destroy: *const c_void,
    state_changed: OnState,
    control_info: *const c_void,
    io_changed: *const c_void,
    param_changed: OnParam,
    add_buffer: *const c_void,
    remove_buffer: *const c_void,
    process: *const c_void,
    drained: *const c_void,
    command: *const c_void,
    trigger_done: *const c_void,
}

// SAFETY: never changed, and the pointers in it are null.
unsafe impl Sync for Events {}

static EVENTS: Events = Events {
    version: 2,
    destroy: null(),
    state_changed: on_state,
    control_info: null(),
    io_changed: null(),
    param_changed: on_param,
    add_buffer: null(),
    remove_buffer: null(),
    process: null(),
    drained: null(),
    command: null(),
    trigger_done: null(),
};

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(size_of::<Events>() == 96);
    assert!(std::mem::offset_of!(Events, param_changed) == 40);
    assert!(size_of::<SpaBuffer>() == 24);
    assert!(size_of::<Data>() == 40);
    assert!(size_of::<Chunk>() == 16);
    assert!(size_of::<Meta>() == 16);
    assert!(size_of::<Header>() == pod::META_HEADER_SIZE);
    assert!(size_of::<Dict>() == 16);
};

macro_rules! api {
    ($($name:ident = $symbol:literal: fn($($argument:ty),*) $(-> $result:ty)?;)*) => {
        /// The functions of libpipewire that are used here.
        struct Api {
            $($name: unsafe extern "C" fn($($argument),*) $(-> $result)?,)*
        }

        impl Api {
            fn load() -> Result<Self, String> {
                // SAFETY: the library's initialization has no requirements. It is never closed.
                let library = unsafe { libc::dlopen(LIBRARY.as_ptr(), libc::RTLD_NOW) };
                if library.is_null() {
                    return Err(last_error());
                }
                Ok(Self {
                    $($name: {
                        // SAFETY: the library is open, and the name is a C string.
                        let symbol = unsafe { libc::dlsym(library, $symbol.as_ptr()) };
                        if symbol.is_null() {
                            return Err(last_error());
                        }
                        // SAFETY: this is the function's type in the library's header.
                        unsafe {
                            std::mem::transmute::<
                                *mut c_void,
                                unsafe extern "C" fn($($argument),*) $(-> $result)?,
                            >(symbol)
                        }
                    },)*
                })
            }
        }
    };
}

api! {
    init = c"pw_init": fn(*mut c_int, *mut *mut *mut c_char);
    loop_new = c"pw_thread_loop_new": fn(*const c_char, *const Dict) -> *mut ThreadLoop;
    loop_get = c"pw_thread_loop_get_loop": fn(*mut ThreadLoop) -> *mut Loop;
    loop_start = c"pw_thread_loop_start": fn(*mut ThreadLoop) -> c_int;
    loop_stop = c"pw_thread_loop_stop": fn(*mut ThreadLoop);
    loop_lock = c"pw_thread_loop_lock": fn(*mut ThreadLoop);
    loop_unlock = c"pw_thread_loop_unlock": fn(*mut ThreadLoop);
    loop_destroy = c"pw_thread_loop_destroy": fn(*mut ThreadLoop);
    properties_new = c"pw_properties_new_dict": fn(*const Dict) -> *mut Properties;
    stream_new = c"pw_stream_new_simple":
        fn(*mut Loop, *const c_char, *mut Properties, *const Events, *mut c_void) -> *mut Stream;
    stream_destroy = c"pw_stream_destroy": fn(*mut Stream);
    stream_connect = c"pw_stream_connect":
        fn(*mut Stream, c_int, u32, c_int, *const *const u64, u32) -> c_int;
    stream_update_params = c"pw_stream_update_params":
        fn(*mut Stream, *const *const u64, u32) -> c_int;
    stream_dequeue = c"pw_stream_dequeue_buffer": fn(*mut Stream) -> *mut PwBuffer;
    stream_queue = c"pw_stream_queue_buffer": fn(*mut Stream, *mut PwBuffer) -> c_int;
    stream_is_driving = c"pw_stream_is_driving": fn(*mut Stream) -> bool;
    stream_trigger = c"pw_stream_trigger_process": fn(*mut Stream) -> c_int;
}

fn last_error() -> String {
    // SAFETY: returns null or a string that is valid until the next call on this thread.
    let error = unsafe { libc::dlerror() };
    if error.is_null() {
        return "unknown error".into();
    }
    // SAFETY: not null, see above.
    unsafe { CStr::from_ptr(error) }
        .to_string_lossy()
        .into_owned()
}

fn api() -> Result<&'static Api> {
    static API: OnceLock<Result<Api, String>> = OnceLock::new();
    let api = API.get_or_init(|| {
        let api = Api::load()?;
        // SAFETY: both may be null. Called once.
        unsafe { (api.init)(null_mut(), null_mut()) };
        Ok(api)
    });
    api.as_ref()
        .map_err(|e| anyhow!("PipeWire is not installed or too old: {e}"))
}

/// What the library's thread reports.
struct Shared {
    api: &'static Api,
    stream: AtomicPtr<Stream>,
    size: Size,
    status: Mutex<Status>,
    /// The library keeps a pointer to this.
    _pinned: PhantomPinned,
}

#[derive(Debug, PartialEq)]
struct Status {
    state: c_int,
    /// It was connected before.
    is_known: bool,
    /// Set while a program is connected to the camera.
    pixels: Option<Pixels>,
    error: Option<String>,
}

impl Status {
    const NEW: Self = Self {
        state: STATE_UNCONNECTED,
        is_known: false,
        pixels: None,
        error: None,
    };

    fn change(&mut self, state: c_int, error: Option<String>) {
        self.state = state;
        if state >= STATE_PAUSED {
            self.is_known = true;
        }
        if state == STATE_ERROR {
            self.error = Some(error.unwrap_or_else(|| "unknown error".into()));
        } else if state == STATE_UNCONNECTED && self.is_known {
            self.error = Some("the connection was closed".into());
        }
    }

    /// The format to send pictures in, if anyone wants them now.
    fn wanted(&self) -> Result<Option<Pixels>> {
        if let Some(error) = &self.error {
            bail!("PipeWire: {error}");
        }
        Ok(self.pixels.filter(|_| self.state == STATE_STREAMING))
    }
}

impl Shared {
    fn status(&self) -> MutexGuard<'_, Status> {
        self.status.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

unsafe extern "C" fn on_state(data: *mut c_void, _: c_int, state: c_int, error: *const c_char) {
    // SAFETY: `data` is the pinned Shared, which outlives the stream.
    let shared = unsafe { &*data.cast::<Shared>() };
    let error = (!error.is_null()).then(|| {
        // SAFETY: a C string that is valid during this call.
        let error = unsafe { CStr::from_ptr(error) };
        error.to_string_lossy().into_owned()
    });
    let mut status = shared.status();
    let is_first = !status.is_known;
    status.change(state, error);
    if is_first && status.is_known {
        log::info!("virtual camera: \"{NAME}\" is available in PipeWire");
    }
}

unsafe extern "C" fn on_param(data: *mut c_void, id: u32, param: *const u32) {
    if id != pod::PARAM_FORMAT {
        return;
    }
    // SAFETY: as in on_state.
    let shared = unsafe { &*data.cast::<Shared>() };
    if param.is_null() {
        shared.status().pixels = None;
        return;
    }
    // SAFETY: every parameter starts with the size of what follows after the first 8 bytes.
    let bytes = unsafe { std::slice::from_raw_parts(param.cast(), 8 + *param as usize) };
    let chosen = pod::parse_format(bytes);
    let size = shared.size;
    let is_offered = |c: &Chosen| (c.width, c.height) == (size.width, size.height);
    let Some(Chosen { pixels, .. }) = chosen.filter(is_offered) else {
        shared.status().pixels = None;
        log::warn!("PipeWire chose a format that was not offered: {chosen:?}");
        return;
    };
    let stride = size.width as usize * pixels.bytes_per_pixel();
    let params = [
        Pod::buffers(stride * size.height as usize, stride),
        Pod::header(),
    ];
    let pointers = params.each_ref().map(Pod::as_ptr);
    let stream = shared.stream.load(Ordering::Acquire);
    // SAFETY: called by the stream, so it exists. The parameters are copied.
    let result = unsafe { (shared.api.stream_update_params)(stream, pointers.as_ptr(), 2) };
    if result < 0 {
        log::warn!("PipeWire: {}", os_error(result));
    }
    log::debug!("a program uses the virtual camera, with {pixels:?} pictures");
    shared.status().pixels = Some(pixels);
}

fn os_error(result: c_int) -> std::io::Error {
    std::io::Error::from_raw_os_error(-result)
}

pub struct PipeWire {
    shared: Pin<Box<Shared>>,
    thread: NonNull<ThreadLoop>,
    /// Null until it is created.
    stream: *mut Stream,
    size: Size,
    /// Pictures so far.
    count: u64,
    /// For formats that `compose` cannot draw on.
    picture: Vec<u8>,
}

/// Keeps the library's own thread out as long as it exists.
struct Lock<'a>(&'a PipeWire);

impl Drop for Lock<'_> {
    fn drop(&mut self) {
        // SAFETY: locked by this thread in PipeWire::lock.
        unsafe { (self.0.shared.api.loop_unlock)(self.0.thread.as_ptr()) };
    }
}

impl PipeWire {
    pub fn open(size: Size) -> Result<Self> {
        let api = api()?;
        // SAFETY: the name is a C string, and the dictionary may be null.
        let thread = unsafe { (api.loop_new)(c"airsub-pipewire".as_ptr(), null()) };
        let thread = NonNull::new(thread).context("PipeWire cannot create a thread")?;
        // From here on, dropping it cleans up.
        let mut this = Self {
            shared: Box::pin(Shared {
                api,
                stream: AtomicPtr::new(null_mut()),
                size,
                status: Mutex::new(Status::NEW),
                _pinned: PhantomPinned,
            }),
            thread,
            stream: null_mut(),
            size,
            count: 0,
            picture: Vec::new(),
        };
        this.connect(api)?;
        Ok(this)
    }

    fn connect(&mut self, api: &Api) -> Result<()> {
        let name = CString::new(NAME).context("the camera's name")?;
        let item = |key: &'static CStr, value: &CStr| DictItem {
            key: key.as_ptr(),
            value: value.as_ptr(),
        };
        let items = [
            // This and the role are what portals and browsers look for.
            item(c"media.class", c"Video/Source"),
            item(c"media.role", c"Camera"),
            item(c"media.type", c"Video"),
            item(c"media.category", c"Capture"),
            item(c"media.name", &name),
            item(c"node.name", NODE),
            item(c"node.description", &name),
            item(c"node.nick", &name),
            item(c"node.virtual", c"true"),
        ];
        let dict = Dict {
            flags: 0,
            n_items: items.len() as u32,
            items: items.as_ptr(),
        };
        let data: *const Shared = &*self.shared;
        // SAFETY: the thread does not run yet, so there is nothing to lock. The dictionary is copied, the stream takes
        // the properties, and the events and the data outlive the stream, see Drop.
        self.stream = unsafe {
            (api.stream_new)(
                (api.loop_get)(self.thread.as_ptr()),
                name.as_ptr(),
                (api.properties_new)(&dict),
                &EVENTS,
                data.cast_mut().cast(),
            )
        };
        ensure!(
            !self.stream.is_null(),
            "PipeWire cannot create a stream: {}",
            std::io::Error::last_os_error()
        );
        self.shared.stream.store(self.stream, Ordering::Release);

        let Size { width, height, fps } = self.size;
        let formats = Pixels::ALL.map(|pixels| Pod::format(pixels, width, height, fps));
        let pointers = formats.each_ref().map(Pod::as_ptr);
        // SAFETY: the stream was just created, and the formats are copied.
        let result = unsafe {
            (api.stream_connect)(
                self.stream,
                DIRECTION_OUTPUT,
                ID_ANY,
                FLAG_DRIVER | FLAG_MAP_BUFFERS,
                pointers.as_ptr(),
                pointers.len() as u32,
            )
        };
        if result < 0 {
            return Err(os_error(result)).context("cannot connect to PipeWire. Is it running?");
        }
        // SAFETY: the thread exists and does not run yet.
        let result = unsafe { (api.loop_start)(self.thread.as_ptr()) };
        if result < 0 {
            return Err(os_error(result)).context("PipeWire cannot start its thread");
        }
        Ok(())
    }

    fn lock(&self) -> Lock<'_> {
        // SAFETY: the thread runs. This thread does not have the lock, as only `present` takes it.
        unsafe { (self.shared.api.loop_lock)(self.thread.as_ptr()) };
        Lock(self)
    }

    /// Fills the buffer, if its memory is as agreed.
    ///
    /// # Safety
    /// The buffer must be dequeued, and the lock must be held.
    unsafe fn fill(
        size: Size,
        count: u64,
        picture: &mut Vec<u8>,
        buffer: *mut PwBuffer,
        pixels: Pixels,
        draw: Draw,
    ) -> Result<()> {
        // SAFETY: a dequeued buffer is valid until it is queued, and so are the structures that it points to. Nothing
        // else accesses them in the meantime.
        let (data, metas) = unsafe {
            let buffer = &*(*buffer).buffer;
            ensure!(buffer.n_datas >= 1, "PipeWire returned an empty buffer");
            let metas: &[Meta] = match buffer.n_metas {
                0 => &[],
                n => std::slice::from_raw_parts(buffer.metas, n as usize),
            };
            (&*buffer.datas, metas)
        };
        let width = size.width as usize;
        let stride = width * pixels.bytes_per_pixel();
        let length = stride * size.height as usize;
        ensure!(
            !data.chunk.is_null() && !data.data.is_null() && data.maxsize as usize >= length,
            "PipeWire returned a buffer without enough memory"
        );
        // SAFETY: MAP_BUFFERS maps `maxsize` bytes for writing. It is this buffer's own memory.
        let out = unsafe { std::slice::from_raw_parts_mut(data.data.cast::<u8>(), length) };
        match pixels {
            Pixels::Bgrx => draw(out, stride),
            Pixels::Yuy2 => {
                picture.resize(size.bytes(), 0);
                draw(picture, width * 4);
                write_yuy2(picture, width, out, stride);
            }
        }
        let chunk = Chunk {
            offset: 0,
            size: length as u32,
            stride: stride as i32,
            flags: 0,
        };
        // SAFETY: not null, see above.
        unsafe { data.chunk.write(chunk) };
        for meta in metas {
            if meta.kind == pod::META_HEADER && meta.size as usize >= size_of::<Header>() {
                let header = Header {
                    flags: 0,
                    offset: 0,
                    pts: now(),
                    dts_offset: 0,
                    seq: count,
                };
                // SAFETY: there is enough room, and it is aligned to 8 bytes.
                unsafe { meta.data.cast::<Header>().write(header) };
            }
        }
        Ok(())
    }
}

/// The clock that PipeWire uses, in nanoseconds.
fn now() -> i64 {
    // SAFETY: a zeroed timespec is valid, and the call only writes to it.
    let time = unsafe {
        let mut time: libc::timespec = std::mem::zeroed();
        libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut time);
        time
    };
    #[allow(clippy::unnecessary_cast)] // they are shorter on 32-bit systems
    let (seconds, nanoseconds) = (time.tv_sec as i64, time.tv_nsec as i64);
    seconds * 1_000_000_000 + nanoseconds
}

impl Sink for PipeWire {
    fn is_ready(&mut self) -> Result<bool> {
        Ok(self.shared.status().wanted()?.is_some())
    }

    fn present(&mut self, draw: Draw) -> Result<()> {
        let api = self.shared.api;
        let mut picture = std::mem::take(&mut self.picture);
        // Buffers disappear when the other program does. That happens on the library's thread, which waits for this.
        let lock = self.lock();
        // It may have left in the meantime.
        let Some(pixels) = self.shared.status().wanted()? else {
            return Ok(());
        };
        // SAFETY: the stream exists and the lock is held.
        let buffer = unsafe { (api.stream_dequeue)(self.stream) };
        if buffer.is_null() {
            // The other program is still busy with all of them. This picture is dropped; the next one is more recent.
            return Ok(());
        }
        // SAFETY: just dequeued, and the lock is held.
        let filled =
            unsafe { Self::fill(self.size, self.count, &mut picture, buffer, pixels, draw) };
        // SAFETY: as above. Triggering is for the one that drives the graph.
        let result = unsafe {
            let result = (api.stream_queue)(self.stream, buffer);
            if result >= 0 && (api.stream_is_driving)(self.stream) {
                (api.stream_trigger)(self.stream)
            } else {
                result
            }
        };
        drop(lock);
        self.picture = picture;
        self.count += 1;
        filled?;
        if result < 0 {
            log::debug!("PipeWire did not take a picture: {}", os_error(result));
        }
        Ok(())
    }
}

impl Drop for PipeWire {
    fn drop(&mut self) {
        let api = self.shared.api;
        // SAFETY: this thread does not have the lock. Once the library's thread has ended, nothing else uses the stream,
        // and both pointers are used for the last time.
        unsafe {
            (api.loop_stop)(self.thread.as_ptr());
            if !self.stream.is_null() {
                (api.stream_destroy)(self.stream);
            }
            (api.loop_destroy)(self.thread.as_ptr());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_are_only_wanted_while_a_program_watches() {
        let mut status = Status::NEW;
        assert_eq!(status.wanted().unwrap(), None);
        status.change(1, None);
        status.change(STATE_PAUSED, None);
        status.pixels = Some(Pixels::Yuy2);
        assert_eq!(status.wanted().unwrap(), None);
        status.change(STATE_STREAMING, None);
        assert_eq!(status.wanted().unwrap(), Some(Pixels::Yuy2));
        // It pauses, forgets the format, and another program comes.
        status.change(STATE_PAUSED, None);
        status.pixels = None;
        assert_eq!(status.wanted().unwrap(), None);
        status.pixels = Some(Pixels::Bgrx);
        status.change(STATE_STREAMING, None);
        assert_eq!(status.wanted().unwrap(), Some(Pixels::Bgrx));
    }

    #[test]
    fn a_lost_server_is_an_error() {
        let mut status = Status::NEW;
        status.change(STATE_UNCONNECTED, None);
        assert!(status.wanted().is_ok(), "not connected yet");
        status.change(STATE_PAUSED, None);
        status.change(STATE_UNCONNECTED, None);
        assert!(status.wanted().is_err());

        let mut status = Status::NEW;
        status.change(STATE_ERROR, Some("no such thing".into()));
        // The state that follows does not hide the reason.
        status.change(STATE_UNCONNECTED, None);
        let error = status.wanted().unwrap_err().to_string();
        assert!(error.contains("no such thing"), "{error}");
    }

    /// Fake memory in place of PipeWire's.
    fn fill(pixels: Pixels, maxsize: u32) -> (Result<()>, Vec<u8>, Chunk, Header) {
        let size = Size {
            width: 4,
            height: 2,
            fps: 30,
        };
        let mut memory = vec![7u8; 64];
        // SAFETY: integers, for which zeros are valid.
        let (mut chunk, mut header): (Chunk, Header) = unsafe { std::mem::zeroed() };
        let mut meta = Meta {
            kind: pod::META_HEADER,
            size: size_of::<Header>() as u32,
            data: (&raw mut header).cast(),
        };
        let mut data = Data {
            kind: 2,
            flags: 0,
            fd: -1,
            mapoffset: 0,
            maxsize,
            data: memory.as_mut_ptr().cast(),
            chunk: &mut chunk,
        };
        let mut buffer = SpaBuffer {
            n_metas: 1,
            n_datas: 1,
            metas: &mut meta,
            datas: &mut data,
        };
        let mut buffer = PwBuffer {
            buffer: &mut buffer,
        };
        let mut draw = |out: &mut [u8], stride: usize| {
            assert_eq!((out.len(), stride), (32, 16));
            out.fill(255);
        };
        // SAFETY: all pointers are to the variables above.
        let result =
            unsafe { PipeWire::fill(size, 5, &mut Vec::new(), &mut buffer, pixels, &mut draw) };
        (result, memory, chunk, header)
    }

    #[test]
    fn buffers_are_described_as_they_are_filled() {
        let (result, memory, chunk, header) = fill(Pixels::Bgrx, 64);
        result.unwrap();
        assert_eq!((chunk.offset, chunk.size, chunk.stride), (0, 32, 16));
        assert_eq!(memory[..32], [255; 32]);
        assert_eq!(memory[32..], [7; 32]);
        assert_eq!(header.seq, 5);
        assert!(header.pts > 0);

        let (result, memory, chunk, _) = fill(Pixels::Yuy2, 16);
        result.unwrap();
        assert_eq!((chunk.size, chunk.stride), (16, 8));
        assert_eq!(memory[..16], [235, 128].repeat(8));
        assert_eq!(memory[16..], [7; 48]);
    }

    #[test]
    fn buffers_that_are_too_small_are_not_touched() {
        let (result, memory, ..) = fill(Pixels::Bgrx, 31);
        assert!(result.is_err());
        assert_eq!(memory, [7; 64]);
    }
}
