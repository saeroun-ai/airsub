//! Moves pictures from the sink to the source. Everything here runs on one serial queue.

use std::ptr::NonNull;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchRetained, DispatchTime};
use objc2::rc::Retained;
use objc2::runtime::Bool;
use objc2_core_foundation::CFRetained;
use objc2_core_media::{CMSampleBuffer, CMTime};
use objc2_core_media_io::{
    CMIOExtensionClient, CMIOExtensionScheduledOutput, CMIOExtensionStream,
    CMIOExtensionStreamDiscontinuityFlags,
};
use objc2_core_video::CVPixelBuffer;
use objc2_foundation::NSError;

use crate::buffers::{self, Pool};
use crate::log;
use crate::shared::Scaler;
use crate::timing::{PLACEHOLDER_PERIOD, STALE, poll_delay};

/// What programs can choose from. The first one is the default, and the same as airsub's.
pub const SIZES: [(usize, usize); 5] = [
    (1280, 720),
    (1920, 1080),
    (960, 540),
    (640, 480),
    (640, 360),
];

pub struct Camera {
    pub queue: DispatchRetained<DispatchQueue>,
    /// Index of [`SIZES`] that the watching program chose.
    pub size: AtomicUsize,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    source: Option<Retained<CMIOExtensionStream>>,
    sink: Option<Retained<CMIOExtensionStream>>,
    /// Programs that watch.
    watchers: usize,
    /// Whether the chain of `tick` calls is going on.
    is_ticking: bool,
    /// airsub.
    producer: Option<Retained<CMIOExtensionClient>>,
    /// Counts up whenever airsub comes or goes, so that late answers for an earlier one are ignored.
    session: u64,
    last_picture: Option<Instant>,
    pool: Option<Pool>,
    scaler: Scaler,
    placeholder: Option<CFRetained<CVPixelBuffer>>,
    /// One message for a problem, not one for each picture.
    has_complained: bool,
}

// SAFETY: the objects are thread-safe by themselves (CoreMediaIO calls into extensions from any queue, and reference
// counts are atomic), and the mutex protects everything else.
unsafe impl Send for State {}

struct Sample(CFRetained<CMSampleBuffer>);

// SAFETY: sample buffers may be used and released on any thread. This one is only read.
unsafe impl Send for Sample {}

impl Camera {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            queue: DispatchQueue::new("airsub.camera.extension", None),
            size: AtomicUsize::new(0),
            state: Mutex::default(),
        })
    }

    pub fn set_streams(
        &self,
        source: Retained<CMIOExtensionStream>,
        sink: Retained<CMIOExtensionStream>,
    ) {
        let mut state = self.lock();
        state.source = Some(source);
        state.sink = Some(sink);
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn after(self: &Arc<Self>, delay: Duration, work: impl FnOnce(&Arc<Self>) + Send + 'static) {
        let this = self.clone();
        let when = DispatchTime::try_from(delay).unwrap_or(DispatchTime::NOW);
        // Never fails: the time is valid.
        let _ = self.queue.after(when, move || work(&this));
    }

    // Watching

    pub fn watch(self: &Arc<Self>) {
        let mut state = self.lock();
        state.watchers += 1;
        if !std::mem::replace(&mut state.is_ticking, true) {
            drop(state);
            // Pictures of airsub, if it is on, come sooner than this.
            self.after(PLACEHOLDER_PERIOD * 2, Self::tick);
        }
    }

    pub fn unwatch(&self) {
        let mut state = self.lock();
        state.watchers = state.watchers.saturating_sub(1);
    }

    /// Fills in for airsub.
    fn tick(self: &Arc<Self>) {
        let mut state = self.lock();
        let state = &mut *state;
        let Some(source) = state.source.clone() else {
            return;
        };
        // SAFETY: no requirements.
        if unsafe { source.streamingClients() }.is_empty() {
            // Such as after a crash.
            state.watchers = 0;
        }
        if state.watchers == 0 {
            state.is_ticking = false;
            // Memory is only needed while someone watches.
            state.pool = None;
            state.placeholder = None;
            return;
        }
        if state.last_picture.is_none_or(|t| t.elapsed() >= STALE) {
            let result = state.placeholder(self.size()).and_then(|buffer| {
                let now = buffers::now();
                let sample = buffers::sample(&buffer, now)?;
                send(&source, &sample, nanoseconds(now));
                Ok(())
            });
            complain(
                &mut state.has_complained,
                "cannot show the plain picture",
                result,
            );
        }
        self.after(PLACEHOLDER_PERIOD, Self::tick);
    }

    fn size(&self) -> (usize, usize) {
        let index = self.size.load(Ordering::Relaxed);
        SIZES.get(index).copied().unwrap_or(SIZES[0])
    }

    // Sending

    /// One airsub at a time.
    pub fn accepts(&self, client: &CMIOExtensionClient) -> bool {
        let state = self.lock();
        let (Some(producer), Some(sink)) = (&state.producer, &state.sink) else {
            return true;
        };
        // SAFETY: no requirements.
        unsafe {
            let id = producer.clientID();
            // One that has crashed must not keep the next one out.
            let is_there = sink.streamingClients().iter().any(|c| c.clientID() == id);
            !is_there || client.clientID() == id
        }
    }

    pub fn connect(self: &Arc<Self>, client: Retained<CMIOExtensionClient>) {
        let session = {
            let mut state = self.lock();
            state.producer = Some(client);
            state.session += 1;
            state.session
        };
        self.after(Duration::ZERO, move |this| this.pull(session));
    }

    pub fn disconnect(&self) {
        let mut state = self.lock();
        state.producer = None;
        state.session += 1;
        // The last picture must not stand still in a meeting.
        state.last_picture = None;
    }

    /// Asks for the next picture.
    fn pull(self: &Arc<Self>, session: u64) {
        let (sink, client) = {
            let state = self.lock();
            match (&state.sink, &state.producer) {
                (Some(sink), Some(client)) if state.session == session => {
                    (sink.clone(), client.clone())
                }
                _ => return,
            }
        };
        let this = self.clone();
        let received = RcBlock::new(
            move |sample: *mut CMSampleBuffer,
                  number: u64,
                  _: CMIOExtensionStreamDiscontinuityFlags,
                  has_more: Bool,
                  _: *mut NSError| {
                // SAFETY: valid during the call, and retained for later.
                let sample = NonNull::new(sample).map(|s| Sample(unsafe { CFRetained::retain(s) }));
                let (this, more) = (this.clone(), has_more.as_bool());
                // Not right here: the system may call back at once, and again, and again.
                let queue = this.queue.clone();
                queue.exec_async(move || this.receive(session, sample, number, more));
            },
        );
        // SAFETY: the client is the one that the sink streams for, and the system copies the block.
        unsafe { sink.consumeSampleBufferFromClient_completionHandler(&client, &received) };
    }

    fn receive(self: &Arc<Self>, session: u64, sample: Option<Sample>, number: u64, more: bool) {
        let mut state = self.lock();
        if state.session != session {
            return;
        }
        let Some(Sample(sample)) = sample else {
            let since = state.last_picture.map_or(Duration::MAX, |t| t.elapsed());
            let delay = poll_delay(state.watchers > 0, since);
            drop(state);
            self.after(delay, move |this| this.pull(session));
            return;
        };
        let now = nanoseconds(buffers::now());
        // Only the latest one counts.
        if state.watchers > 0 && !more {
            let result = state.forward(&sample, self.size());
            if result.is_ok() {
                state.last_picture = Some(Instant::now());
            }
            complain(&mut state.has_complained, "skipped a picture", result);
        }
        let sink = state.sink.clone();
        let delay = match state.watchers {
            0 => poll_delay(false, Duration::ZERO),
            _ => Duration::ZERO,
        };
        drop(state);
        if let Some(sink) = sink {
            // SAFETY: no requirements.
            unsafe {
                let output = CMIOExtensionScheduledOutput::scheduledOutputWithSequenceNumber_hostTimeInNanoseconds(number, now);
                sink.notifyScheduledOutputChanged(&output);
            }
        }
        self.after(delay, move |this| this.pull(session));
    }
}

impl State {
    fn forward(&mut self, sample: &CMSampleBuffer, size: (usize, usize)) -> Result<(), String> {
        let Some(source) = &self.source else {
            return Ok(());
        };
        // SAFETY: no requirements.
        let (picture, time) = unsafe { (sample.image_buffer(), sample.presentation_time_stamp()) };
        let picture = picture.ok_or("it is empty")?;
        let its_size = buffers::size(&picture).ok_or("it is in an unknown format")?;
        if its_size == size {
            send(source, sample, nanoseconds(time));
            return Ok(());
        }
        let pool = pool(&mut self.pool, size)?;
        let buffer = pool.buffer()?;
        let scaler = &mut self.scaler;
        let is_drawn = buffers::read(&picture, |picture| {
            // SAFETY: the buffer is fresh from the pool.
            unsafe {
                buffers::write(&buffer, |pixels, stride| {
                    scaler.draw(picture, pixels, stride, size.0, size.1)
                })
            }
        })??;
        if !is_drawn {
            return Err("it is damaged".into());
        }
        let sample = buffers::sample(&buffer, time)?;
        send(source, &sample, nanoseconds(time));
        Ok(())
    }

    fn placeholder(&mut self, size: (usize, usize)) -> Result<CFRetained<CVPixelBuffer>, String> {
        if let Some(buffer) = &self.placeholder
            && buffers::size(buffer) == Some(size)
        {
            return Ok(buffer.clone());
        }
        let buffer = pool(&mut self.pool, size)?.buffer()?;
        // SAFETY: the buffer is fresh from the pool. From here on, it is only read.
        unsafe {
            buffers::write(&buffer, |pixels, _| {
                for pixel in pixels.chunks_exact_mut(4) {
                    pixel.copy_from_slice(&[36, 32, 32, 255]);
                }
            })
        }?;
        self.placeholder = Some(buffer.clone());
        Ok(buffer)
    }
}

fn pool(pool: &mut Option<Pool>, size: (usize, usize)) -> Result<&Pool, String> {
    let fitting = match pool.take().filter(|p| p.size() == size) {
        Some(pool) => pool,
        None => Pool::new(size.0, size.1)?,
    };
    Ok(pool.insert(fitting))
}

fn nanoseconds(time: CMTime) -> u64 {
    // SAFETY: no requirements.
    let seconds = unsafe { time.seconds() };
    (seconds * 1e9) as u64
}

fn complain(has_complained: &mut bool, what: &str, result: Result<(), String>) {
    let is_failure = result.is_err();
    if let Err(e) = result
        && !*has_complained
    {
        log::error(&format!("{what}: {e}"));
    }
    *has_complained = is_failure;
}

fn send(source: &CMIOExtensionStream, sample: &CMSampleBuffer, time: u64) {
    // SAFETY: called for the source stream only; the system throws for a sink.
    unsafe {
        source.sendSampleBuffer_discontinuity_hostTimeInNanoseconds(
            sample,
            CMIOExtensionStreamDiscontinuityFlags::None,
            time,
        );
    }
}
