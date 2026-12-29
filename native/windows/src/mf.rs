//! The Media Foundation source that the Windows Camera Frame Server loads on Windows 11.
//!
//! airsub calls `MFCreateVirtualCamera` with [`crate::bridge::MF_CLASS_ID`]. The Frame Server, a service, then creates an
//! [`activate`] object from this library, hands it the attributes that airsub set, one of which says where the pictures are,
//! and has it make the [`source`]. While its only [`stream`] runs, a [`worker`] thread answers each request for a picture with
//! the latest one, or a dark one without airsub.

#[cfg(windows)]
mod activate;
#[cfg(windows)]
mod api;
mod frame;
mod queue;
#[cfg(windows)]
mod sample;
#[cfg(windows)]
mod source;
#[cfg(windows)]
mod stream;
#[cfg(all(test, windows))]
mod tests;
#[cfg(windows)]
mod types;
#[cfg(windows)]
mod worker;

/// For `DllGetClassObject`.
///
/// # Safety
/// `id` can be read and `to` written to.
#[cfg(windows)]
pub unsafe fn class_object(
    id: *const windows::core::GUID,
    to: *mut *mut std::ffi::c_void,
) -> windows::core::HRESULT {
    use windows::Win32::System::Com::IClassFactory;
    use windows::core::Interface;

    let factory: IClassFactory = activate::Factory::new(worker::airsub()).into();
    // SAFETY: promised by the caller.
    unsafe { factory.query(id, to) }
}
