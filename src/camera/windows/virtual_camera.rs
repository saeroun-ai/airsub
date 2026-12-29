//! "AirSub Camera" in the list of cameras of Windows 11, for as long as airsub runs. Windows loads the pictures' source,
//! which is in `native/windows`, into its Camera Frame Server, and tells it where to find this airsub.

use std::mem::transmute;

use anyhow::{Context, Result, anyhow, ensure};
use windows::Win32::Foundation::{
    CLASS_E_CLASSNOTAVAILABLE, CO_E_DLLNOTFOUND, CO_E_ERRORINDLL, E_ACCESSDENIED,
    ERROR_BAD_EXE_FORMAT, ERROR_FILE_NOT_FOUND, ERROR_MOD_NOT_FOUND, ERROR_PATH_NOT_FOUND,
    ERROR_PROC_NOT_FOUND, REGDB_E_CLASSNOTREG,
};
use windows::Win32::Media::MediaFoundation::{
    IMFVirtualCamera, MFVirtualCameraAccess, MFVirtualCameraAccess_CurrentUser,
    MFVirtualCameraLifetime, MFVirtualCameraLifetime_Session, MFVirtualCameraType,
    MFVirtualCameraType_SoftwareCameraSource,
};
use windows::core::{BOOL, Error, GUID, HRESULT, HSTRING, PCWSTR, s, w};

use super::bridge::{ENDPOINT_KEY, Endpoint, MF_CLASS_ID};
use super::capture::{Function, Session, function};
use super::protocol::NAME;

type IsSupported = unsafe extern "system" fn(MFVirtualCameraType, *mut BOOL) -> HRESULT;
type Create = unsafe extern "system" fn(
    MFVirtualCameraType,
    MFVirtualCameraLifetime,
    MFVirtualCameraAccess,
    PCWSTR,
    PCWSTR,
    *const GUID,
    u32,
    *mut Option<IMFVirtualCamera>,
) -> HRESULT;

/// Disappears when dropped, also if it could not be started.
pub struct VirtualCamera<'a> {
    camera: IMFVirtualCamera,
    _session: &'a Session,
}

impl<'a> VirtualCamera<'a> {
    /// `endpoint` is ready for the source, which Windows may load during this.
    pub fn start(session: &'a Session, endpoint: &Endpoint) -> Result<Self> {
        let library = w!("mfsensorgroup.dll");
        let missing = "this Windows has no virtual cameras; use camera.output \"directshow\"";
        let is_supported = function(library, s!("MFIsVirtualCameraTypeSupported"));
        let create = function(library, s!("MFCreateVirtualCamera"));
        // SAFETY: the signatures are those in mfvirtualcamera.h.
        let (is_supported, create) = unsafe {
            (
                transmute::<Function, IsSupported>(is_supported.context(missing)?),
                transmute::<Function, Create>(create.context(missing)?),
            )
        };
        let kind = MFVirtualCameraType_SoftwareCameraSource;
        let mut is_there = BOOL(0);
        // SAFETY: the pointer is to a local.
        let result = unsafe { is_supported(kind, &mut is_there) };
        ensure!(result.is_ok() && is_there.as_bool(), missing);

        let class = format!("{{{:?}}}", GUID::from_u128(MF_CLASS_ID));
        let mut camera = None;
        // SAFETY: the pointers are to locals that outlive the call. Without categories, it is an ordinary camera.
        let result = unsafe {
            create(
                kind,
                MFVirtualCameraLifetime_Session,
                MFVirtualCameraAccess_CurrentUser,
                PCWSTR(HSTRING::from(NAME).as_ptr()),
                PCWSTR(HSTRING::from(class).as_ptr()),
                std::ptr::null(),
                0,
                &mut camera,
            )
        };
        let camera = result
            .ok()
            .and_then(|()| camera.ok_or_else(Error::empty))
            .map_err(explain)?;
        let started = Self {
            camera,
            _session: session,
        };
        let endpoint = HSTRING::from(endpoint.to_string());
        // SAFETY: the pointers are to locals and constants. Without a callback, `Start` returns when it is done.
        unsafe {
            started
                .camera
                .SetString(&GUID::from_u128(ENDPOINT_KEY), &endpoint)
                .and_then(|()| started.camera.Start(None))
                .map_err(explain)?;
        }
        Ok(started)
    }
}

impl Drop for VirtualCamera<'_> {
    fn drop(&mut self) {
        // SAFETY: plain calls, in the order that Windows wants. Each may fail if the camera did not get that far.
        let results = unsafe {
            [
                ("stop", self.camera.Stop()),
                ("remove", self.camera.Remove()),
                ("shut down", self.camera.Shutdown()),
            ]
        };
        for (what, result) in results {
            if let Err(e) = result {
                log::debug!("cannot {what} the virtual camera: {e}");
            }
        }
    }
}

fn explain(e: Error) -> anyhow::Error {
    let code = e.code();
    let is_not_loaded = [
        REGDB_E_CLASSNOTREG,
        CLASS_E_CLASSNOTAVAILABLE,
        CO_E_DLLNOTFOUND,
        CO_E_ERRORINDLL,
    ]
    .contains(&code)
        || [
            ERROR_FILE_NOT_FOUND,
            ERROR_PATH_NOT_FOUND,
            ERROR_MOD_NOT_FOUND,
            ERROR_PROC_NOT_FOUND,
            ERROR_BAD_EXE_FORMAT,
        ]
        .iter()
        .any(|e| e.to_hresult() == code);
    let reason = if code == E_ACCESSDENIED {
        format!(
            "Windows does not let airsub provide \"{NAME}\": \
             allow cameras for desktop apps in Settings > Privacy & security > Camera"
        )
    } else if is_not_loaded {
        format!(
            "Windows cannot load \"{NAME}\": run install.ps1 again as an administrator, see docs/camera-windows.md"
        )
    } else {
        format!("Windows cannot start the virtual camera \"{NAME}\"")
    };
    anyhow!(e).context(reason)
}

#[cfg(test)]
mod tests {
    use windows::Win32::Foundation::E_FAIL;

    use super::*;

    #[test]
    fn likely_problems_come_with_a_remedy() {
        for (code, expected) in [
            (E_ACCESSDENIED, "Privacy & security"),
            (REGDB_E_CLASSNOTREG, "install.ps1 again"),
            (ERROR_MOD_NOT_FOUND.to_hresult(), "install.ps1 again"),
            (E_FAIL, "cannot start"),
        ] {
            let text = explain(code.into()).to_string();
            assert!(text.contains(expected), "{text}");
        }
    }
}
