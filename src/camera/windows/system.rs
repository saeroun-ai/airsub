//! What both ends of the bridge need from Windows: pipes that nobody has to wait for, permissions and identities.

use std::cell::UnsafeCell;
use std::time::Instant;

use windows::Win32::Foundation::{
    E_INVALIDARG, ERROR_IO_INCOMPLETE, ERROR_IO_PENDING, ERROR_PIPE_CONNECTED, HANDLE, HLOCAL,
    LocalFree,
};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo,
    SDDL_REVISION_1, SE_KERNEL_OBJECT,
};
use windows::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};
use windows::Win32::Security::{
    GetTokenInformation, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
    SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows::Win32::Storage::FileSystem::{ReadFile, WriteFile};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Memory::{
    FILE_MAP, MEM_COMMIT, MEMORY_BASIC_INFORMATION, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile,
    UnmapViewOfFile, VirtualQuery,
};
use windows::Win32::System::Pipes::{ConnectNamedPipe, DisconnectNamedPipe, PeekNamedPipe};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, GetCurrentProcessId, OpenProcessToken, ResetEvent, SetEvent,
    WaitForSingleObject,
};
use windows::core::{Error, HSTRING, Owned, PCWSTR, PWSTR, Result};

use super::MESSAGE_LEN;

/// One end of a named pipe, with at most one operation at a time. Starting the next one cancels the one before.
pub struct Pipe {
    handle: Owned<HANDLE>,
    /// Set when the operation is over.
    event: Owned<HANDLE>,
    /// Windows writes here during an operation, so it stays in its place.
    shared: Box<UnsafeCell<Shared>>,
    /// Of an operation that was over at once, which Windows does not note in `shared`.
    early: Option<Result<usize>>,
    is_started: bool,
}

struct Shared {
    overlapped: OVERLAPPED,
    message: [u8; MESSAGE_LEN],
}

// SAFETY: handles belong to the process, and only the owner of the pipe looks into `shared`.
unsafe impl Send for Pipe {}

impl Pipe {
    /// `handle` was opened for overlapped operations.
    pub fn new(handle: Owned<HANDLE>) -> Result<Self> {
        // SAFETY: a plain call, and the result is an event of our own.
        let event = unsafe { Owned::new(CreateEventW(None, true, false, PCWSTR::null())?) };
        Ok(Self {
            handle,
            event,
            shared: Box::new(UnsafeCell::new(Shared {
                overlapped: OVERLAPPED::default(),
                message: [0; MESSAGE_LEN],
            })),
            early: None,
            is_started: false,
        })
    }

    pub fn handle(&self) -> HANDLE {
        *self.handle
    }

    pub fn event(&self) -> HANDLE {
        *self.event
    }

    /// For airsub's end: throws out whoever is connected.
    pub fn disconnect(&mut self) {
        self.cancel();
        // SAFETY: the handle is open. Fails if nobody was connected.
        let _ = unsafe { DisconnectNamedPipe(*self.handle) };
    }

    /// For airsub's end: over as soon as somebody is connected, which can be the case already.
    pub fn listen(&mut self) {
        self.start(|pipe, shared| unsafe {
            ConnectNamedPipe(pipe, Some(&raw mut (*shared).overlapped))
        });
    }

    pub fn read(&mut self) {
        self.start(|pipe, shared| unsafe {
            let message = &mut (*shared).message;
            ReadFile(
                pipe,
                Some(message),
                None,
                Some(&raw mut (*shared).overlapped),
            )
        });
    }

    /// At most [`MESSAGE_LEN`] bytes.
    pub fn write(&mut self, bytes: &[u8]) {
        self.start(|pipe, shared| unsafe {
            let Some(message) = (*shared).message.get_mut(..bytes.len()) else {
                return Err(E_INVALIDARG.into());
            };
            message.copy_from_slice(bytes);
            WriteFile(
                pipe,
                Some(message),
                None,
                Some(&raw mut (*shared).overlapped),
            )
        });
    }

    fn start(&mut self, begin: impl FnOnce(HANDLE, *mut Shared) -> Result<()>) {
        self.cancel();
        let shared = self.shared.get();
        // SAFETY: no operation uses `shared` now, and it lives until the new one is over: see `cancel` and `drop`.
        let result = unsafe {
            let _ = ResetEvent(*self.event);
            (*shared).overlapped = OVERLAPPED {
                hEvent: *self.event,
                ..Default::default()
            };
            begin(*self.handle, shared)
        };
        let is = |e: &Error, code: windows::Win32::Foundation::WIN32_ERROR| {
            e.code() == code.to_hresult()
        };
        self.is_started = true;
        self.early = match result {
            Ok(()) => None,
            Err(e) if is(&e, ERROR_IO_PENDING) => None,
            Err(e) if is(&e, ERROR_PIPE_CONNECTED) => Some(Ok(0)),
            Err(e) => Some(Err(e)),
        };
        if self.early.is_some() {
            // SAFETY: the event is open.
            let _ = unsafe { SetEvent(*self.event) };
        }
    }

    /// None while the operation is in progress, else the number of bytes. Does not wait.
    pub fn result(&self) -> Option<Result<usize>> {
        if self.early.is_some() {
            return self.early.clone();
        }
        let mut len = 0;
        // SAFETY: the handle is open, and the pointers are to memory that outlives the call.
        let result = unsafe {
            let overlapped = &raw const (*self.shared.get()).overlapped;
            GetOverlappedResult(*self.handle, overlapped, &mut len, false)
        };
        match result {
            Err(e) if e.code() == ERROR_IO_INCOMPLETE.to_hresult() => None,
            result => Some(result.map(|()| len as usize)),
        }
    }

    /// The number of bytes, or None if the operation fails or is not over by then.
    pub fn result_until(&self, end: Instant) -> Option<usize> {
        let left = end.saturating_duration_since(Instant::now());
        // SAFETY: the event is open.
        unsafe { WaitForSingleObject(*self.event, left.as_millis() as u32) };
        self.result()?.ok()
    }

    /// What [`Self::read`] got, once it is over.
    pub fn message(&self, len: usize) -> &[u8] {
        // SAFETY: Windows no longer writes there.
        let message = unsafe { &(*self.shared.get()).message };
        message.get(..len).unwrap_or_default()
    }

    /// Whether the other end is still there and has said nothing that was not read.
    pub fn is_quiet(&self) -> bool {
        let mut len = 0;
        // SAFETY: the pointer is to a local. Never waits.
        let result = unsafe { PeekNamedPipe(*self.handle, None, 0, None, Some(&mut len), None) };
        result.is_ok() && len == 0
    }

    fn cancel(&mut self) {
        if std::mem::take(&mut self.is_started) && self.result().is_none() {
            let mut len = 0;
            // SAFETY: as in `result`. After a cancellation, waiting takes no time worth mentioning.
            unsafe {
                let overlapped = &raw const (*self.shared.get()).overlapped;
                let _ = CancelIoEx(*self.handle, Some(overlapped));
                let _ = GetOverlappedResult(*self.handle, overlapped, &mut len, true);
            }
        }
    }
}

impl Drop for Pipe {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// Shared memory in the address space of this process.
pub struct View(MEMORY_MAPPED_VIEW_ADDRESS);

// SAFETY: it is just memory.
unsafe impl Send for View {}

impl View {
    /// Maps `len` bytes, or fails if there are not that many.
    pub fn new(memory: HANDLE, access: FILE_MAP, len: usize) -> Result<Self> {
        // SAFETY: the pointers are to locals.
        unsafe {
            let view = MapViewOfFile(memory, access, 0, 0, len);
            if view.Value.is_null() {
                return Err(Error::from_thread());
            }
            let view = Self(view);
            let mut info = MEMORY_BASIC_INFORMATION::default();
            let size = size_of_val(&info);
            // Memory can also be reserved only, and crash whoever touches it.
            let is_usable = VirtualQuery(Some(view.0.Value), &mut info, size) == size
                && info.State == MEM_COMMIT
                && info.RegionSize >= len;
            is_usable.then_some(view).ok_or(E_INVALIDARG.into())
        }
    }

    pub fn as_ptr(&self) -> *mut u8 {
        self.0.Value.cast()
    }
}

impl Drop for View {
    fn drop(&mut self) {
        // SAFETY: mapped in `new` and not unmapped since.
        let _ = unsafe { UnmapViewOfFile(self.0) };
    }
}

/// Who may do what with something that has a name.
pub struct Security(PSECURITY_DESCRIPTOR);

impl Security {
    /// `rules` in the security descriptor definition language.
    pub fn new(rules: &str) -> Result<Self> {
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: the pointer is to a local.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                &HSTRING::from(rules),
                SDDL_REVISION_1,
                &mut descriptor,
                None,
            )?;
        }
        Ok(Self(descriptor))
    }

    /// Valid for as long as `self`.
    pub fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0.0,
            bInheritHandle: false.into(),
        }
    }
}

impl Drop for Security {
    fn drop(&mut self) {
        // SAFETY: allocated by Windows for the caller to free.
        let _ = unsafe { LocalFree(Some(HLOCAL(self.0.0))) };
    }
}

/// The user who runs this process, such as `S-1-5-21-1-2-3-1001`.
pub fn user() -> Result<String> {
    // SAFETY: the buffer is aligned and as large as Windows is told.
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)?;
        let token = Owned::new(token);
        let mut buffer = [0u64; 32]; // a SID has at most 68 bytes
        let mut len = 0;
        GetTokenInformation(
            *token,
            TokenUser,
            Some(buffer.as_mut_ptr().cast()),
            size_of_val(&buffer) as u32,
            &mut len,
        )?;
        if (len as usize) < size_of::<TOKEN_USER>() {
            return Err(E_INVALIDARG.into());
        }
        sid_text((*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid)
    }
}

/// The Windows session of this process.
pub fn session() -> Result<u32> {
    let mut session = 0;
    // SAFETY: the pointer is to a local.
    unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session)? };
    Ok(session)
}

/// Whose pipe it is, which only an administrator could fake.
pub fn owner(pipe: HANDLE) -> Result<String> {
    let mut sid = PSID::default();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: the pointers are to locals, and `sid` points into the descriptor, which is freed after its last use.
    unsafe {
        GetSecurityInfo(
            pipe,
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            Some(&mut sid),
            None,
            None,
            None,
            Some(&mut descriptor),
        )
        .ok()?;
        let _descriptor = Security(descriptor);
        sid_text(sid)
    }
}

/// # Safety
/// `sid` is null or points to a SID.
unsafe fn sid_text(sid: PSID) -> Result<String> {
    // SAFETY: promised by the caller. Windows allocates the text for the caller to free.
    unsafe {
        let mut text = PWSTR::null();
        ConvertSidToStringSidW(sid, &mut text)?;
        let copy = String::from_utf16_lossy(text.as_wide());
        let _ = LocalFree(Some(HLOCAL(text.0.cast())));
        Ok(copy)
    }
}

/// Cannot be guessed.
pub fn random() -> Result<u128> {
    let mut bytes = [0; 16];
    // SAFETY: a plain call.
    unsafe { BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG).ok()? };
    Ok(u128::from_le_bytes(bytes))
}
