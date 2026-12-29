//! The thread that hands pictures to the program that uses the camera.

use std::os::windows::io::AsRawHandle;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HANDLE, S_OK, WAIT_OBJECT_0};
use windows::Win32::Media::DirectShow::{IMemAllocator, IMemInputPin};
use windows::Win32::Media::IReferenceClock;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::LibraryLoader::GET_MODULE_HANDLE_EX_FLAG_PIN;
use windows::Win32::System::Threading::{
    CreateEventW, SetEvent, WaitForMultipleObjects, WaitForSingleObject,
};
use windows::core::{Error, Interface, Owned, PCWSTR, Result};

use crate::client::Client;
use crate::fit::{Fitter, Source, blacken};
use crate::format::Format;
use crate::pacer::Pacer;
use crate::protocol::{Picture, Status};
use crate::{Alive, own_module};

/// How often to look for an airsub that was started later.
const RETRY: Duration = Duration::from_millis(250);
/// Time between dark pictures. Programs give up on cameras that send nothing.
const DARK_INTERVAL: Duration = Duration::from_millis(100);
/// A picture is repeated after this long.
const REPEAT: Duration = Duration::from_millis(500);
const PATIENCE_MS: u32 = 2000;

/// [`Sink::start`] of a graph that is paused: there is no stream time.
pub const PAUSED: i64 = i64::MIN;

pub struct Sink {
    pub input: IMemInputPin,
    pub allocator: IMemAllocator,
    pub clock: Option<IReferenceClock>,
    pub format: Format,
    /// The time on `clock` at which the stream began, or [`PAUSED`].
    pub start: Arc<AtomicI64>,
}

// SAFETY: DirectShow requires that all of these can be used from any thread, without marshaling.
unsafe impl Send for Sink {}

struct StopEvent(Owned<HANDLE>);
// SAFETY: events are made for this.
unsafe impl Send for StopEvent {}
unsafe impl Sync for StopEvent {}

pub struct Stream {
    stop: Arc<StopEvent>,
    allocator: IMemAllocator,
    thread: JoinHandle<()>,
}

impl Stream {
    pub fn start(sink: Sink) -> Result<Self> {
        // SAFETY: a plain call, and the result is an event of our own.
        let stop = unsafe { Owned::new(CreateEventW(None, true, false, PCWSTR::null())?) };
        let stop = Arc::new(StopEvent(stop));
        let allocator = sink.allocator.clone();
        // SAFETY: a plain call.
        unsafe { allocator.Commit()? };
        let thread = std::thread::Builder::new()
            .name("AirSub Camera".into())
            .spawn({
                let (stop, alive) = (stop.clone(), Alive::new());
                move || {
                    let _alive = alive;
                    sink.run(&stop);
                }
            });
        match thread {
            Ok(thread) => Ok(Self {
                stop,
                allocator,
                thread,
            }),
            Err(e) => {
                // SAFETY: a plain call.
                let _ = unsafe { allocator.Decommit() };
                Err(Error::from(e))
            }
        }
    }

    /// Returns when no more pictures follow. The filter's lock must not be held.
    pub fn stop(self) {
        // SAFETY: the handles are open. Without this library, the thread would have no code to run, so it stays loaded in the
        // unlikely case that another filter keeps the thread from ending.
        unsafe {
            let _ = SetEvent(*self.stop.0);
            // Wakes the thread up if it waits for a free buffer.
            let _ = self.allocator.Decommit();
            let handle = HANDLE(self.thread.as_raw_handle());
            if WaitForSingleObject(handle, PATIENCE_MS) == WAIT_OBJECT_0 {
                let _ = self.thread.join();
            } else {
                let _ = own_module(GET_MODULE_HANDLE_EX_FLAG_PIN);
            }
        }
    }
}

impl Sink {
    fn run(self, stop: &StopEvent) {
        // SAFETY: balanced below.
        let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        self.deliver(stop);
        drop(self);
        if com.is_ok() {
            // SAFETY: see above.
            unsafe { CoUninitialize() };
        }
    }

    /// Until `stop`, or until the program does not want any more.
    fn deliver(&self, stop: &StopEvent) {
        // No `IPin::NewSegment`: it would only repeat the defaults, and not every program's input can take the call.
        let mut painter = Painter::default();
        let mut pacer = Pacer::new(Duration::from_nanos(self.format.interval as u64 * 100));
        let mut client: Option<Client> = None;
        let mut next_try = Instant::now();
        let mut picture = Picture::default();
        let mut is_live = false;
        let mut sent: Option<Instant> = None;
        loop {
            let now = Instant::now();
            if client.is_none() && now >= next_try {
                client = Client::open();
                next_try = now + RETRY;
            }
            let status = match &mut client {
                Some(client) => client.read(&mut picture),
                None => Status::Gone,
            };
            let mut timeout = DARK_INTERVAL;
            let mut event = None;
            let is_due = match status {
                Status::New => {
                    is_live = true;
                    timeout = Duration::ZERO;
                    pacer.is_due(now)
                }
                Status::Waiting(i) => {
                    event = client.as_ref().map(|c| c.event(i));
                    let interval = if is_live { REPEAT } else { DARK_INTERVAL };
                    sent.is_none_or(|sent| now - sent >= interval)
                }
                Status::Gone => {
                    client = None;
                    is_live = false;
                    sent.is_none_or(|sent| now - sent >= DARK_INTERVAL)
                }
            };
            if is_due {
                let is_first = sent.is_none();
                if !self.send(&mut painter, is_live.then_some(&picture), is_first) {
                    return;
                }
                sent = Some(now);
            }
            let handles = [*stop.0, event.unwrap_or_default()];
            let handles = &handles[..1 + usize::from(event.is_some())];
            // SAFETY: both handles are open.
            let woken_by =
                unsafe { WaitForMultipleObjects(handles, false, timeout.as_millis() as u32) };
            if woken_by == WAIT_OBJECT_0 {
                return;
            }
        }
    }

    /// Hands on a picture, or a dark one. False if the program does not want any more.
    fn send(&self, painter: &mut Painter, picture: Option<&Picture>, is_first: bool) -> bool {
        // SAFETY: the buffer belongs to this thread until it is passed on, and has as many bytes as it says.
        unsafe {
            let mut sample = None;
            let result = self.allocator.GetBuffer(&mut sample, None, None, 0);
            let (Ok(()), Some(sample)) = (result, sample) else {
                return false;
            };
            let len = self.format.len();
            let Ok(memory) = sample.GetPointer() else {
                return false;
            };
            if memory.is_null() || (sample.GetSize().max(0) as usize) < len {
                return false;
            }
            painter.paint(
                self.format,
                picture,
                std::slice::from_raw_parts_mut(memory, len),
            );
            let _ = sample.SetActualDataLength(len as i32);
            let _ = sample.SetSyncPoint(true);
            let _ = sample.SetPreroll(false);
            let _ = sample.SetDiscontinuity(is_first);
            let _ = sample.SetMediaTime(None, None);
            let time = self
                .time()
                .map(|t| (t, t.saturating_add(self.format.interval)));
            let _ = match &time {
                Some((start, end)) => sample.SetTime(Some(start), Some(end)),
                None => sample.SetTime(None, None),
            };
            // `IMemInputPin::Receive` of the bindings hides S_FALSE, which means: no more.
            let receive = self.input.vtable().Receive;
            receive(self.input.as_raw(), sample.as_raw()) == S_OK
        }
    }

    /// Stream time, while the graph is running.
    fn time(&self) -> Option<i64> {
        let start = self.start.load(Ordering::Acquire);
        if start == PAUSED {
            return None;
        }
        // SAFETY: a plain call.
        let now = unsafe { self.clock.as_ref()?.GetTime().ok()? };
        Some(now.saturating_sub(start).max(0))
    }
}

#[derive(Default)]
struct Painter {
    fitter: Fitter,
    /// In the size of the format, if airsub's picture has another one.
    scaled: Vec<u8>,
}

impl Painter {
    fn paint(&mut self, format: Format, picture: Option<&Picture>, to: &mut [u8]) {
        let (width, height) = (format.width as usize, format.height as usize);
        if let Some(picture) = picture
            && (picture.width, picture.height) == (width, height)
        {
            format.convert(picture.bytes(), to);
            return;
        }
        self.scaled.resize(width * height * 4, 0);
        let source = picture.and_then(|p| {
            let pitch = p.width as isize * 4;
            Source::new(p.bytes(), 0, pitch, p.width, p.height)
        });
        match source {
            Some(source) => {
                let stride = width * 4;
                self.fitter
                    .fit(&source, &mut self.scaled, stride, width, height);
            }
            None => blacken(&mut self.scaled),
        }
        format.convert(&self.scaled, to);
    }
}
