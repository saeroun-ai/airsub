//! "AirSub Camera", as two COM classes: a DirectShow source filter, which programs that use cameras load into themselves,
//! and a Media Foundation source, which the Camera Frame Server of Windows 11 loads for all programs. Both do as little as
//! possible: they copy the pictures that airsub puts into shared memory, and show a dark one without airsub.

// Elsewhere, only the tests of the parts that do not depend on Windows are built.
#![cfg_attr(not(windows), allow(dead_code))]

#[path = "../../../src/camera/windows/bridge.rs"]
mod bridge;
#[cfg(windows)]
mod bridge_client;
#[cfg(windows)]
mod client;
#[cfg(windows)]
mod filter;
#[path = "../../../src/camera/windows/fit.rs"]
mod fit;
mod format;
#[cfg(windows)]
mod media;
mod mf;
#[path = "../../../src/camera/windows/pacer.rs"]
mod pacer;
#[path = "../../../src/camera/windows/protocol.rs"]
mod protocol;
#[cfg(windows)]
mod register;
#[cfg(windows)]
mod stream;

// Not used here, but tested here: airsub's own tests of it only run on Windows.
#[cfg(test)]
#[path = "../../../src/camera/windows/select.rs"]
mod select;
// Likewise, to send pictures to the filter.
#[cfg(all(test, windows))]
#[path = "../../../src/camera/windows/publisher.rs"]
mod publisher;
#[cfg(all(test, windows))]
#[path = "../../../src/camera/windows/server.rs"]
mod server;
#[cfg(all(test, windows))]
mod tests;

#[cfg(windows)]
pub use exports::*;
#[cfg(windows)]
use windows::Win32::{Foundation::HMODULE, System::LibraryLoader};

/// What keeps this library loaded: objects that others hold, and running threads.
#[cfg(windows)]
static ALIVE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// For tests that look at [`ALIVE`], or that need names of which there is only one: one at a time.
#[cfg(all(test, windows))]
static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(windows)]
struct Alive;

#[cfg(windows)]
impl Alive {
    fn new() -> Self {
        Self::lock(true);
        Self
    }

    fn lock(is_locked: bool) {
        use std::sync::atomic::Ordering;
        if is_locked {
            ALIVE.fetch_add(1, Ordering::AcqRel);
        } else {
            ALIVE.fetch_sub(1, Ordering::AcqRel);
        }
    }
}

#[cfg(windows)]
impl Drop for Alive {
    fn drop(&mut self) {
        Self::lock(false);
    }
}

/// This library, with more of `GetModuleHandleExW`'s flags.
#[cfg(windows)]
fn own_module(flags: u32) -> windows::core::Result<HMODULE> {
    /// Something with an address inside.
    static ANCHOR: u8 = 0;
    let mut module = HMODULE::default();
    // SAFETY: with this flag, the name is just an address.
    unsafe {
        LibraryLoader::GetModuleHandleExW(
            LibraryLoader::GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | flags,
            windows::core::PCWSTR(&raw const ANCHOR as *const u16),
            &mut module,
        )?;
    }
    Ok(module)
}

/// The functions that every COM library has.
#[cfg(windows)]
mod exports {
    use std::ffi::c_void;
    use std::sync::atomic::Ordering;

    use windows::Win32::Foundation::{CLASS_E_CLASSNOTAVAILABLE, E_POINTER, S_FALSE, S_OK};
    use windows::Win32::System::Com::IClassFactory;
    use windows::core::{BOOL, GUID, HRESULT, Interface, PCWSTR};

    use crate::bridge::MF_CLASS_ID;
    use crate::filter::Factory;
    use crate::protocol::CLASS_ID;
    use crate::register::{self, Part};
    use crate::{ALIVE, Alive, mf};

    /// # Safety
    /// Called by COM: the pointers are null or valid.
    #[unsafe(no_mangle)]
    pub unsafe extern "system" fn DllGetClassObject(
        class: *const GUID,
        id: *const GUID,
        to: *mut *mut c_void,
    ) -> HRESULT {
        if class.is_null() || id.is_null() || to.is_null() {
            return E_POINTER;
        }
        // SAFETY: not null.
        unsafe {
            to.write(std::ptr::null_mut());
            if *class == GUID::from_u128(MF_CLASS_ID) {
                return mf::class_object(id, to);
            }
            if *class != GUID::from_u128(CLASS_ID) {
                return CLASS_E_CLASSNOTAVAILABLE;
            }
            let factory: IClassFactory = Factory {
                _alive: Alive::new(),
            }
            .into();
            factory.query(id, to)
        }
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn DllCanUnloadNow() -> HRESULT {
        if ALIVE.load(Ordering::Acquire) == 0 {
            S_OK
        } else {
            S_FALSE
        }
    }

    /// `regsvr32 <library>`: the DirectShow filter, as before there was anything else.
    #[unsafe(no_mangle)]
    pub extern "system" fn DllRegisterServer() -> HRESULT {
        Part::DirectShow.register().into()
    }

    /// `regsvr32 /u <library>`: everything.
    #[unsafe(no_mangle)]
    pub extern "system" fn DllUnregisterServer() -> HRESULT {
        register::unregister().into()
    }

    /// `regsvr32 [/u] /n /i:mf <library>` or `/i:directshow`: only this one.
    ///
    /// # Safety
    /// `part` is null or a string.
    #[unsafe(no_mangle)]
    pub unsafe extern "system" fn DllInstall(is_install: BOOL, part: PCWSTR) -> HRESULT {
        if part.is_null() {
            return E_POINTER;
        }
        // SAFETY: not null.
        let name = String::from_utf16_lossy(unsafe { part.as_wide() });
        Part::parse(&name)
            .and_then(|part| {
                if is_install.as_bool() {
                    part.register()
                } else {
                    part.unregister()
                }
            })
            .into()
    }
}
