//! The thread that answers requests for pictures while the stream is running.

use std::os::windows::io::AsRawHandle;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HANDLE, S_OK, WAIT_FAILED, WAIT_OBJECT_0};
use windows::Win32::Media::MediaFoundation::{
    IMFMediaEventQueue, IMFSample, MEError, MEMediaSample, MF_E_NOTACCEPTING,
    MFSampleExtension_CleanPoint, MFSampleExtension_Token,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::LibraryLoader::GET_MODULE_HANDLE_EX_FLAG_PIN;
use windows::Win32::System::Threading::{
    CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects, WaitForSingleObject,
};
use windows::core::{GUID, IUnknown, Owned, PCWSTR, Result};

use super::api::{Api, Shared};
use super::frame::Painter;
use super::queue::Queue;
use super::sample::{Provided, Samples, fill};
use super::types::Kind;
use crate::bridge::Endpoint;
use crate::bridge_client::BridgeClient;
use crate::format::Format;
use crate::pacer::Pacer;
use crate::protocol::{Picture, Status};
use crate::{Alive, own_module};

/// How often to look for an airsub that does not answer. Each time takes a moment, so less often than the DirectShow filter.
const RETRY: Duration = Duration::from_millis(500);
/// Time between dark pictures.
const DARK_INTERVAL: Duration = Duration::from_millis(100);
/// A picture is repeated after this long.
const REPEAT: Duration = Duration::from_millis(500);
/// How often to check on an airsub that sends nothing. A crash does not set any event.
const LOOK: Duration = Duration::from_millis(250);
const PATIENCE_MS: u32 = 2000;

/// Where pictures come from: airsub, or a test. Only used by the thread that opened it.
pub trait Feed {
    fn read(&mut self, into: &mut Picture) -> Status;
    /// For the number in [`Status::Waiting`].
    fn event(&self, i: usize) -> HANDLE;
}

impl Feed for BridgeClient {
    fn read(&mut self, into: &mut Picture) -> Status {
        self.read(into)
    }

    fn event(&self, i: usize) -> HANDLE {
        self.event(i)
    }
}

/// None if there is no airsub at the moment.
pub type Open = Arc<dyn Fn(&Endpoint) -> Option<Box<dyn Feed>> + Send + Sync>;

struct Event(Owned<HANDLE>);
// SAFETY: events are made for this.
unsafe impl Send for Event {}
unsafe impl Sync for Event {}

impl Event {
    fn new(is_manual: bool) -> Result<Self> {
        // SAFETY: a plain call, and the result is an event of our own.
        unsafe { CreateEventW(None, is_manual, false, PCWSTR::null()).map(|e| Self(Owned::new(e))) }
    }

    fn set(&self) {
        // SAFETY: the event is open.
        let _ = unsafe { SetEvent(*self.0) };
    }
}

type Token = Option<Shared<IUnknown>>;

/// What the program asks of the thread. Each request is a token, or nothing.
pub struct Requests {
    stop: Event,
    /// Set after every change of `queue`.
    changed: Event,
    queue: Mutex<Queue<Token>>,
}

#[derive(PartialEq, Eq)]
enum Woken {
    ToStop,
    ToLook,
    /// One of the handles is no good.
    ByMistake,
}

impl Requests {
    /// Held, so that nothing is delivered before the program knows that the stream started.
    fn new() -> Result<Self> {
        Ok(Self {
            stop: Event::new(true)?,
            changed: Event::new(false)?,
            queue: Mutex::new(Queue::held()),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Queue<Token>> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn push(&self, token: Token) -> Result<()> {
        let refused = self.lock().push(token);
        self.changed.set();
        refused.map_err(|_| MF_E_NOTACCEPTING.into())
    }

    pub fn hold(&self, is_held: bool) {
        self.lock().is_held = is_held;
        self.changed.set();
    }

    pub fn is_held(&self) -> bool {
        self.lock().is_held
    }

    fn wait(&self, event: Option<HANDLE>, timeout: Option<Duration>) -> Woken {
        // Rounded up: otherwise it would not wait at all during the last millisecond.
        let timeout = timeout.map_or(INFINITE, |t| {
            t.as_micros().div_ceil(1000).min(u128::from(INFINITE - 1)) as u32
        });
        let handles = [*self.stop.0, *self.changed.0, event.unwrap_or_default()];
        let handles = &handles[..2 + usize::from(event.is_some())];
        // SAFETY: plain call. Windows checks the handles.
        match unsafe { WaitForMultipleObjects(handles, false, timeout) } {
            WAIT_OBJECT_0 => Woken::ToStop,
            WAIT_FAILED => Woken::ByMistake,
            _ => Woken::ToLook,
        }
    }
}

/// Everything the thread needs. Neither the source nor the stream, so that it does not keep them alive.
pub struct Job {
    pub api: &'static Api,
    pub kind: Kind,
    pub provided: Provided,
    /// Of the stream.
    pub events: Shared<IMFMediaEventQueue>,
    pub endpoint: Endpoint,
    pub open: Open,
}

pub struct Worker {
    pub format: Format,
    pub requests: Arc<Requests>,
    thread: JoinHandle<()>,
}

impl Worker {
    pub fn start(job: Job) -> Result<Self> {
        let requests = Arc::new(Requests::new()?);
        let format = job.kind.format;
        let thread = std::thread::Builder::new()
            .name("AirSub Camera".into())
            .spawn({
                let (requests, alive) = (requests.clone(), Alive::new());
                move || {
                    let _alive = alive;
                    job.run(&requests);
                }
            })?;
        Ok(Self {
            format,
            requests,
            thread,
        })
    }

    /// False after an error that the program was told about.
    pub fn is_running(&self) -> bool {
        !self.thread.is_finished()
    }

    /// Returns when no more pictures follow. No lock must be held.
    pub fn stop(self) {
        self.requests.stop.set();
        // SAFETY: the handle is open. Without this library, the thread would have no code to run, so it stays loaded in the
        // unlikely case that something foreign keeps the thread from ending.
        unsafe {
            let handle = HANDLE(self.thread.as_raw_handle());
            if WaitForSingleObject(handle, PATIENCE_MS) == WAIT_OBJECT_0 {
                let _ = self.thread.join();
            } else {
                let _ = own_module(GET_MODULE_HANDLE_EX_FLAG_PIN);
            }
        }
    }
}

impl Job {
    fn run(self, requests: &Requests) {
        // SAFETY: balanced below.
        let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if let Err(e) = self.deliver(requests) {
            // SAFETY: the pointers are to a constant and null, which is allowed.
            let _ = unsafe {
                self.events.QueueEventParamVar(
                    MEError.0 as u32,
                    &GUID::zeroed(),
                    e.code(),
                    std::ptr::null(),
                )
            };
        }
        drop(self);
        if com.is_ok() {
            // SAFETY: see above.
            unsafe { CoUninitialize() };
        }
    }

    /// Until the end of the stream. Fails if there is no way to get any buffers.
    fn deliver(&self, requests: &Requests) -> Result<()> {
        let mut samples = Samples::new(self.api, &self.kind, &self.provided)?;
        let interval = Duration::from_nanos(self.kind.format.interval as u64 * 100);
        let mut pacer = Pacer::new(interval);
        let mut painter = Painter::default();
        let mut feed: Option<Box<dyn Feed>> = None;
        let mut next_try = Instant::now();
        let mut picture = Picture::default();
        let mut is_live = false;
        let mut sent: Option<Instant> = None;
        let mut connected: Option<Instant> = None;
        let mut last_time = i64::MIN;
        // Taken before the picture is read, so that the picture is still the latest one when there is a buffer for it.
        let mut sample: Option<IMFSample> = None;

        let mut event = None;
        let mut timeout = Some(Duration::ZERO);
        loop {
            match requests.wait(event.take(), timeout) {
                Woken::ToStop => return Ok(()),
                Woken::ToLook => {}
                Woken::ByMistake => {
                    feed = None;
                    next_try = Instant::now() + RETRY;
                }
            }
            if !requests.lock().is_ready() {
                timeout = None;
                continue;
            }
            if sample.is_none() {
                sample = samples.next()?;
            }
            let Some(empty) = &sample else {
                timeout = Some(interval / 2);
                continue;
            };

            if feed.is_none() && Instant::now() >= next_try {
                feed = (self.open)(&self.endpoint);
                next_try = Instant::now() + RETRY;
                connected = feed.is_some().then(Instant::now);
            }
            let status = match &mut feed {
                Some(feed) => feed.read(&mut picture),
                None => Status::Gone,
            };
            let now = Instant::now();
            // Time until a picture is due even if there is no new one. A new connection has none before airsub draws the next
            // one, which is worth a moment: otherwise, every start would begin with a dark one.
            let left = |every: Duration| {
                let every = every.max(interval);
                sent.max(connected).map_or(Duration::ZERO, |since| {
                    every.saturating_sub(now.saturating_duration_since(since))
                })
            };
            let is_due;
            match status {
                Status::New => {
                    is_live = true;
                    is_due = pacer.is_due(now);
                    timeout = Some(Duration::ZERO);
                }
                Status::Waiting(i) => {
                    event = feed.as_ref().map(|feed| feed.event(i));
                    let left = left(if is_live { REPEAT } else { DARK_INTERVAL });
                    is_due = left.is_zero();
                    timeout = Some(left.min(LOOK));
                }
                Status::Gone => {
                    feed = None;
                    is_live = false;
                    let left = left(DARK_INTERVAL);
                    is_due = left.is_zero();
                    timeout = Some(left.min(next_try.saturating_duration_since(now)));
                }
            }
            if !is_due {
                continue;
            }

            event = None;
            timeout = Some(Duration::ZERO);
            let shown = is_live.then_some(&picture);
            if let Err(e) = fill(empty, &mut painter, self.kind.format, shown) {
                sample = None;
                sent = None;
                samples.replace(e)?;
                continue;
            }
            // None if the stream was paused just now.
            let Some(token) = requests.lock().pop() else {
                sent = None;
                continue;
            };
            let time = self.api.now().max(last_time.saturating_add(1));
            // Also fails if the program shut the source down just now, but then nobody hears of it.
            self.send(empty, token, time)?;
            last_time = time;
            sent = Some(now);
            sample = None;
        }
    }

    fn send(&self, sample: &IMFSample, token: Token, time: i64) -> Result<()> {
        // SAFETY: the pointers are to constants.
        unsafe {
            sample.SetSampleTime(time)?;
            sample.SetSampleDuration(self.kind.format.interval)?;
            sample.SetUINT32(&MFSampleExtension_CleanPoint, 1)?;
            match &token {
                Some(token) => sample.SetUnknown(&MFSampleExtension_Token, &**token)?,
                // The sample may have had one the last time.
                None => {
                    let _ = sample.DeleteItem(&MFSampleExtension_Token);
                }
            }
            self.events
                .QueueEventParamUnk(MEMediaSample.0 as u32, &GUID::zeroed(), S_OK, sample)
        }
    }
}

/// The real one.
pub fn airsub() -> Open {
    Arc::new(|endpoint| {
        let client = BridgeClient::open(endpoint)?;
        Some(Box::new(client) as Box<dyn Feed>)
    })
}
