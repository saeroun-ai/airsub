//! Offers pictures to the Media Foundation sources of the Camera Frame Server, by way of the [`super::bridge`]. Also
//! compiled into the tests of the source.
//!
//! A thread of its own deals with the pipe, so that nobody who connects can hold up the camera.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use windows::Win32::Foundation::{HANDLE, WAIT_FAILED, WAIT_OBJECT_0};
use windows::Win32::Storage::FileSystem::{
    FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX,
};
use windows::Win32::System::Memory::{FILE_MAP_READ, FILE_MAP_WRITE, OpenFileMappingW};
use windows::Win32::System::Pipes::{
    CreateNamedPipeW, PIPE_READMODE_MESSAGE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_MESSAGE,
    PIPE_WAIT,
};
use windows::Win32::System::Threading::{
    CreateEventW, EVENT_MODIFY_STATE, INFINITE, OpenEventW, SetEvent, WaitForMultipleObjects,
};
use windows::core::{Error, HSTRING, Owned, PCWSTR};

use super::bridge::system::{Pipe, Security, View, random, session, user};
use super::bridge::{Endpoint, MESSAGE_LEN, Offer};
use super::protocol::Shape;
use super::publisher::Outlet;

/// Usually there is one, which the Camera Frame Server shares between programs.
const VIEWERS: usize = 8;
/// Whoever connects has this long to say what for.
const PATIENCE: Duration = Duration::from_millis(500);

/// Sources get its pictures until it is dropped.
pub struct Server {
    endpoint: Endpoint,
    /// The latest picture, for all viewers.
    picture: Vec<u8>,
    viewers: Arc<Viewers>,
    stop: Owned<HANDLE>,
    thread: Option<JoinHandle<()>>,
}

impl Server {
    pub fn new(shape: Shape) -> Result<Self> {
        Self::create(shape).context("cannot offer pictures to the Windows Camera Frame Server")
    }

    fn create(shape: Shape) -> Result<Self> {
        let endpoint = Endpoint {
            token: random()?,
            session: session()?,
            sid: user()?,
            shape,
        };
        let security = Security::new(&endpoint.pipe_rules())?;
        let connections = (0..VIEWERS)
            .map(|i| Connection::new(&endpoint, &security, i == 0))
            .collect::<windows::core::Result<Vec<_>>>()?;
        // SAFETY: a plain call, and the result is an event of our own.
        let stop = unsafe { Owned::new(CreateEventW(None, true, false, PCWSTR::null())?) };
        let viewers = Arc::new(Viewers::default());
        let listener = Listener {
            stop: *stop,
            connections,
            viewers: viewers.clone(),
            shape,
        };
        let thread = std::thread::Builder::new()
            .name("airsub-camera-out".into())
            .spawn(move || listener.run())?;
        Ok(Self {
            endpoint,
            picture: vec![0; shape.stride() * shape.height as usize],
            viewers,
            stop,
            thread: Some(thread),
        })
    }

    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    /// Whether somebody has not got any picture yet.
    pub fn is_awaited(&self) -> bool {
        let viewers = self.viewers.lock();
        viewers.iter().flatten().any(|viewer| !viewer.has_picture)
    }

    /// Has `draw` fill a picture, given with the length of its rows in bytes, and shows it to all viewers if that succeeds.
    /// Without a viewer, nothing is drawn.
    pub fn publish(&mut self, draw: impl FnOnce(&mut [u8], usize) -> Result<()>) -> Result<()> {
        if self.viewers.lock().iter().all(Option::is_none) {
            return Ok(());
        }
        draw(&mut self.picture, self.endpoint.shape.stride())?;
        for viewer in self.viewers.lock().iter_mut().flatten() {
            viewer.outlet.publish(|pixels| {
                pixels.copy_from_slice(&self.picture);
                Ok(())
            })?;
            viewer.has_picture = true;
        }
        Ok(())
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        // SAFETY: the event is open.
        let _ = unsafe { SetEvent(*self.stop) };
        if let Some(thread) = self.thread.take() {
            let _ = thread.join(); // It never waits for anybody but us.
        }
        // Wakes up those who wait for the next picture.
        for viewer in self.viewers.lock().iter_mut() {
            *viewer = None;
        }
    }
}

#[derive(Default)]
struct Viewers(Mutex<[Option<Viewer>; VIEWERS]>);

impl Viewers {
    fn lock(&self) -> MutexGuard<'_, [Option<Viewer>; VIEWERS]> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn set(&self, i: usize, viewer: Option<Viewer>) {
        let old = std::mem::replace(&mut self.lock()[i], viewer);
        drop(old); // without the lock
    }
}

struct Viewer {
    outlet: Outlet,
    has_picture: bool,
}

impl Viewer {
    /// The size is that of our own pictures. If the memory has less, this fails.
    fn new(offer: &Offer, shape: Shape) -> windows::core::Result<Self> {
        let access = FILE_MAP_READ | FILE_MAP_WRITE;
        // SAFETY: the handles are ours. The source only reads what it offers; if it did write, it would spoil nothing but
        // its own picture, because nothing is read back from there.
        unsafe {
            let name = HSTRING::from(offer.memory_name());
            let memory = Owned::new(OpenFileMappingW(access.0, false, &name)?);
            let view = View::new(*memory, access, shape.memory_len())?;
            let open = |name: &String| {
                let event = OpenEventW(EVENT_MODIFY_STATE, false, &HSTRING::from(name))?;
                Ok::<_, Error>(Owned::new(event))
            };
            let [even, odd] = &offer.event_names();
            Ok(Self {
                outlet: Outlet::new(view, [open(even)?, open(odd)?], shape),
                has_picture: false,
            })
        }
    }
}

#[derive(Clone, Copy)]
enum State {
    /// Nobody is there.
    Listening,
    /// Somebody has until then to make an offer.
    Asking(Instant),
    /// The offer was accepted, and is on its way back.
    Answering(Instant),
    /// Whatever happens in the pipe now is the end.
    Watching,
}

/// One of the instances of the pipe.
struct Connection {
    pipe: Pipe,
    state: State,
}

impl Connection {
    fn new(
        endpoint: &Endpoint,
        security: &Security,
        is_first: bool,
    ) -> windows::core::Result<Self> {
        let mut flags = PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED;
        if is_first {
            // Fails if somebody else already has a pipe of this name.
            flags |= FILE_FLAG_FIRST_PIPE_INSTANCE;
        }
        // SAFETY: the pointers are to locals that outlive the call, and the handle is ours.
        let handle = unsafe {
            let handle = CreateNamedPipeW(
                &HSTRING::from(endpoint.pipe_name()),
                flags,
                PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                VIEWERS as u32,
                MESSAGE_LEN as u32,
                MESSAGE_LEN as u32,
                0,
                Some(&security.attributes()),
            );
            if handle.is_invalid() {
                return Err(Error::from_thread());
            }
            Owned::new(handle)
        };
        Ok(Self {
            pipe: Pipe::new(handle)?,
            state: State::Listening,
        })
    }

    fn end(&self) -> Option<Instant> {
        match self.state {
            State::Asking(end) | State::Answering(end) => Some(end),
            State::Listening | State::Watching => None,
        }
    }

    /// Waits for somebody else.
    fn restart(&mut self) {
        self.state = State::Listening;
        self.pipe.disconnect();
        self.pipe.listen();
    }
}

/// What the thread does.
struct Listener {
    /// Open until the thread has ended.
    stop: HANDLE,
    connections: Vec<Connection>,
    /// The one with the same index as the connection.
    viewers: Arc<Viewers>,
    shape: Shape,
}

// SAFETY: handles belong to the process.
unsafe impl Send for Listener {}

impl Listener {
    fn run(mut self) {
        for connection in &mut self.connections {
            // Without throwing anybody out: the first one may have connected before this thread began.
            connection.pipe.listen();
        }
        let events = self.connections.iter().map(|c| c.pipe.event());
        let handles: Vec<_> = std::iter::once(self.stop).chain(events).collect();
        loop {
            let ends = self.connections.iter().filter_map(Connection::end);
            let timeout = ends.min().map_or(INFINITE, |end| {
                let left = end.saturating_duration_since(Instant::now());
                left.as_millis() as u32 + 1
            });
            // SAFETY: all handles are open.
            let woken_by = unsafe { WaitForMultipleObjects(&handles, false, timeout) };
            if woken_by == WAIT_OBJECT_0 || woken_by == WAIT_FAILED {
                return;
            }
            for i in 0..self.connections.len() {
                self.advance(i);
            }
        }
    }

    /// Goes on with a connection as far as that is possible without waiting.
    fn advance(&mut self, i: usize) {
        let connection = &mut self.connections[i];
        let Some(result) = connection.pipe.result() else {
            if connection.end().is_some_and(|end| Instant::now() >= end) {
                self.close(i);
            }
            return;
        };
        match (connection.state, result) {
            (State::Listening, Ok(_)) => {
                connection.state = State::Asking(Instant::now() + PATIENCE);
                connection.pipe.read();
            }
            (State::Listening, Err(_)) => {
                // Somebody left again at once. Not a reason to keep a processor busy.
                std::thread::sleep(Duration::from_millis(5));
                connection.restart();
            }
            (State::Asking(end), Ok(len)) => {
                let offer = Offer::parse(connection.pipe.message(len));
                match offer.and_then(|offer| Viewer::new(&offer, self.shape).ok()) {
                    Some(viewer) => {
                        self.viewers.set(i, Some(viewer));
                        connection.state = State::Answering(end);
                        let answer = connection.pipe.message(len).to_vec();
                        connection.pipe.write(&answer);
                    }
                    None => self.close(i),
                }
            }
            (State::Answering(_), Ok(_)) => {
                connection.state = State::Watching;
                connection.pipe.read();
            }
            (State::Asking(_) | State::Answering(_), Err(_)) | (State::Watching, _) => {
                self.close(i);
            }
        }
    }

    fn close(&mut self, i: usize) {
        self.viewers.set(i, None);
        self.connections[i].restart();
    }
}
