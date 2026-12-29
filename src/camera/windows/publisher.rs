//! Offers pictures to the "AirSub Camera" filter in other programs. Also compiled into the tests of the filter.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_SUCCESS, GetLastError, HANDLE,
    INVALID_HANDLE_VALUE, SetLastError,
};
use windows::Win32::System::Memory::{CreateFileMappingW, FILE_MAP_ALL_ACCESS, PAGE_READWRITE};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::{CreateEventW, CreateMutexW, ResetEvent, SetEvent};
use windows::core::{Error, HSTRING, Owned};

use super::bridge::system::{Security, View, user};
use super::protocol::{EVENT_NAMES, MEMORY_NAME, NAME, Shape, Writer};

/// A filter may hold on to the names of an airsub that just ended, but only for a moment.
const PATIENCE: Duration = Duration::from_secs(2);
/// Whatever the way to other programs, there is one airsub with a camera per Windows session.
const TURN_NAME: &str = if cfg!(test) {
    r"Local\AirSubCamera.test.turn"
} else {
    r"Local\AirSubCamera.v1.turn"
};

/// The right to be the only airsub with a camera in this Windows session.
pub struct Turn(#[allow(dead_code)] Owned<HANDLE>);

#[allow(dead_code)]
impl Turn {
    /// Fails if another airsub has it. Gives up early when `stop` becomes true.
    pub fn take(stop: &AtomicBool) -> Result<Self> {
        let security = security()?;
        retry(stop, || Self::create(&security))
    }

    /// The name is taken for as long as the handle is open; nobody waits for the mutex itself.
    fn create(security: &Security) -> windows::core::Result<Self> {
        // SAFETY: the pointers are to locals that outlive the calls.
        unsafe {
            SetLastError(ERROR_SUCCESS);
            let name = HSTRING::from(TURN_NAME);
            match CreateMutexW(Some(&security.attributes()), false, &name) {
                Ok(mutex) => {
                    let mutex = Owned::new(mutex);
                    if GetLastError() == ERROR_ALREADY_EXISTS {
                        return Err(ERROR_ALREADY_EXISTS.into());
                    }
                    Ok(Self(mutex))
                }
                // It belongs to an airsub of an administrator or of another user in this session.
                Err(e) if e.code() == ERROR_ACCESS_DENIED.to_hresult() => {
                    Err(ERROR_ALREADY_EXISTS.into())
                }
                Err(e) => Err(e),
            }
        }
    }
}

/// Shared memory that this process writes to, and the events that tell its readers.
pub struct Outlet {
    writer: Writer,
    events: [Owned<HANDLE>; 2],
    /// What `writer` points to.
    _view: View,
}

// SAFETY: memory and events belong to the process, not to a thread.
unsafe impl Send for Outlet {}

impl Outlet {
    /// # Safety
    /// `view` is writable, has `shape.memory_len()` bytes, and nobody else writes there.
    pub unsafe fn new(view: View, events: [Owned<HANDLE>; 2], shape: Shape) -> Self {
        Self {
            // SAFETY: promised by the caller, and the writer does not outlive the view.
            writer: unsafe { Writer::new(view.as_ptr(), shape, GetTickCount64()) },
            events,
            _view: view,
        }
    }

    /// Has `draw` fill a picture, and shows it to the readers if that succeeds.
    pub fn publish(&mut self, draw: impl FnOnce(&mut [u8]) -> Result<()>) -> Result<()> {
        let mut result = Ok(());
        let number = self.writer.draw(|pixels| result = draw(pixels));
        result?;
        let own = (number % 2) as usize;
        // SAFETY: the events are open. Those who wait for the following picture must not be woken up by an older one.
        unsafe {
            let _ = ResetEvent(*self.events[1 - own]);
            self.writer.publish(number, GetTickCount64());
            let _ = SetEvent(*self.events[own]);
        }
        Ok(())
    }
}

impl Drop for Outlet {
    fn drop(&mut self) {
        self.writer.end();
        for event in &self.events {
            // SAFETY: the event is open.
            let _ = unsafe { SetEvent(**event) };
        }
    }
}

/// Other programs see its pictures until it is dropped.
pub struct Publisher {
    outlet: Outlet,
    stride: usize,
    /// Keeps the name taken.
    _memory: Owned<HANDLE>,
}

impl Publisher {
    /// Fails if another airsub is already doing this. Gives up early when `stop` becomes true.
    pub fn new(shape: Shape, stop: &AtomicBool) -> Result<Self> {
        let security = security()?;
        retry(stop, || Self::create(shape, &security))
    }

    fn create(shape: Shape, security: &Security) -> windows::core::Result<Self> {
        let attributes = security.attributes();
        let len = shape.memory_len();
        let name = HSTRING::from(MEMORY_NAME);
        // SAFETY: the pointers are to locals that outlive the calls. Nobody else had the new memory before, only this user's
        // programs can open it, and the filter asks for reading only.
        unsafe {
            SetLastError(ERROR_SUCCESS);
            let memory = Owned::new(CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                Some(&attributes),
                PAGE_READWRITE,
                0,
                len as u32, // at most 4096 x 4096 x 4 x 3 bytes and a header
                &name,
            )?);
            if GetLastError() == ERROR_ALREADY_EXISTS {
                return Err(Error::from(ERROR_ALREADY_EXISTS));
            }
            let view = View::new(*memory, FILE_MAP_ALL_ACCESS, len)?;
            let event = |i: usize| {
                let name = HSTRING::from(EVENT_NAMES[i]);
                let handle = CreateEventW(Some(&attributes), true, false, &name)?;
                Ok::<_, Error>(Owned::new(handle))
            };
            let events = [event(0)?, event(1)?];
            Ok(Self {
                // Last, because this is what the filter looks for.
                outlet: Outlet::new(view, events, shape),
                stride: shape.stride(),
                _memory: memory,
            })
        }
    }

    /// Has `draw` fill a picture, given with the length of its rows in bytes, and shows it to everybody if that succeeds.
    pub fn publish(&mut self, draw: impl FnOnce(&mut [u8], usize) -> Result<()>) -> Result<()> {
        let stride = self.stride;
        self.outlet.publish(|pixels| draw(pixels, stride))
    }
}

/// Lets only programs of the same user in, also if airsub runs as an administrator and they do not.
fn security() -> Result<Security> {
    let user = user().context("cannot find out who runs airsub")?;
    // All rights for Windows itself and this user, none for anybody else.
    Security::new(&format!("D:P(A;;GA;;;SY)(A;;GA;;;{user})"))
        .context("cannot protect the shared pictures")
}

fn retry<T>(stop: &AtomicBool, create: impl Fn() -> windows::core::Result<T>) -> Result<T> {
    let started = Instant::now();
    loop {
        match create() {
            Ok(created) => return Ok(created),
            Err(e) if started.elapsed() > PATIENCE => return Err(explain(e)),
            Err(e) if stop.load(Ordering::Relaxed) => return Err(e.into()),
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

fn explain(e: Error) -> anyhow::Error {
    if e.code() == ERROR_ALREADY_EXISTS.to_hresult() {
        anyhow!("another airsub already provides \"{NAME}\"; stop that one first")
    } else {
        anyhow!(e).context(format!("cannot share pictures with \"{NAME}\""))
    }
}
