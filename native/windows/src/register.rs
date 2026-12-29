//! What `regsvr32` calls, as an administrator, for all users of the computer: the class that the Camera Frame Server of
//! Windows 11 loads while airsub shows its camera, or the DirectShow filter with its entry in the list of cameras.
//!
//! A 32-bit build ends up in the part of the registry for 32-bit programs by itself.

use windows::Win32::Foundation::{E_INVALIDARG, ERROR_FILE_NOT_FOUND};
use windows::Win32::Media::DirectShow::{
    IFilterMapper2, MERIT_DO_NOT_USE, REGFILTER2, REGFILTER2_0, REGFILTER2_0_0, REGFILTERPINS,
    REGPINTYPES,
};
use windows::Win32::Media::MediaFoundation::{
    CLSID_FilterMapper2, CLSID_VideoInputDeviceCategory, MEDIATYPE_Video,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoUninitialize,
};
use windows::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleFileNameW,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey,
    RegCreateKeyExW, RegDeleteTreeW, RegSetValueExW,
};
use windows::core::{Error, GUID, HSTRING, PCWSTR, PWSTR, Result, w};

use crate::bridge::MF_CLASS_ID;
use crate::filter::{name, pin_name};
use crate::format::Pixels;
use crate::media::subtype;
use crate::own_module;
use crate::protocol::{CLASS_ID, NAME};

const FILTER: GUID = GUID::from_u128(CLASS_ID);
const SOURCE: GUID = GUID::from_u128(MF_CLASS_ID);

/// Which of the two cameras in this library.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    MediaFoundation,
    DirectShow,
}

impl Part {
    /// From `regsvr32 /i:`.
    pub fn parse(name: &str) -> Result<Self> {
        match name.trim() {
            "mf" => Ok(Self::MediaFoundation),
            "directshow" => Ok(Self::DirectShow),
            _ => Err(E_INVALIDARG.into()),
        }
    }

    pub fn register(self) -> Result<()> {
        let result = match self {
            Self::MediaFoundation => register_class(SOURCE),
            Self::DirectShow => register_class(FILTER).and_then(|()| register_camera()),
        };
        if result.is_err() {
            // Nothing half-finished. There may be nothing to remove.
            let _ = self.unregister();
        }
        result
    }

    pub fn unregister(self) -> Result<()> {
        match self {
            Self::MediaFoundation => unregister_class(SOURCE).map(|_| ()),
            Self::DirectShow => unregister_filter(),
        }
    }
}

/// Both parts, even if one of them fails.
pub fn unregister() -> Result<()> {
    let source = Part::MediaFoundation.unregister();
    Part::DirectShow.unregister().and(source)
}

fn unregister_filter() -> Result<()> {
    let camera = with_mapper(|mapper| {
        // SAFETY: the pointers are to constants.
        unsafe { mapper.UnregisterFilter(&CLSID_VideoInputDeviceCategory, PCWSTR::null(), &FILTER) }
    });
    if !unregister_class(FILTER)? {
        return Ok(()); // It was not registered, so the other entry was not there either.
    }
    let is_missing = |e: &Error| e.code() == ERROR_FILE_NOT_FOUND.to_hresult();
    camera.or_else(|e| if is_missing(&e) { Ok(()) } else { Err(e) })
}

fn class_key(class: GUID) -> String {
    // Not HKEY_CLASSES_ROOT, which can lead to the entries of one user.
    format!(r"SOFTWARE\Classes\CLSID\{{{class:?}}}")
}

fn register_class(class: GUID) -> Result<()> {
    let key = class_key(class);
    set(&key, PCWSTR::null(), &HSTRING::from(NAME))?;
    let server = format!(r"{key}\InprocServer32");
    set(&server, PCWSTR::null(), &own_path()?)?;
    set(&server, w!("ThreadingModel"), &HSTRING::from("Both"))
}

/// False if it was not registered.
fn unregister_class(class: GUID) -> Result<bool> {
    // SAFETY: a plain call.
    let result = unsafe { RegDeleteTreeW(HKEY_LOCAL_MACHINE, &HSTRING::from(class_key(class))) };
    if result == ERROR_FILE_NOT_FOUND {
        return Ok(false);
    }
    result.ok().map(|()| true)
}

fn register_camera() -> Result<()> {
    let types = Pixels::ALL.map(subtype);
    let types = types.each_ref().map(|subtype| REGPINTYPES {
        clsMajorType: &MEDIATYPE_Video,
        clsMinorType: subtype,
    });
    let mut pin_name = pin_name();
    let pins = REGFILTERPINS {
        strName: PWSTR(pin_name.as_mut_ptr()),
        bRendered: false.into(),
        bOutput: true.into(),
        bZero: false.into(),
        bMany: false.into(),
        clsConnectsToFilter: std::ptr::null(),
        strConnectsToPin: PCWSTR::null(),
        nMediaTypes: types.len() as u32,
        lpMediaType: types.as_ptr(),
    };
    let filter = REGFILTER2 {
        dwVersion: 1,
        // Never used unless somebody chooses it.
        dwMerit: MERIT_DO_NOT_USE.0 as u32,
        Anonymous: REGFILTER2_0 {
            Anonymous1: REGFILTER2_0_0 {
                cPins: 1,
                rgPins: &pins,
            },
        },
    };
    with_mapper(|mapper| {
        // SAFETY: everything that is pointed to outlives the calls.
        unsafe {
            // An older entry would stay as it is.
            let category = &CLSID_VideoInputDeviceCategory;
            let _ = mapper.UnregisterFilter(category, PCWSTR::null(), &FILTER);
            mapper.RegisterFilter(
                &FILTER,
                PCWSTR(name().as_ptr()),
                None,
                category,
                PCWSTR::null(),
                &filter,
            )
        }
    })
}

fn with_mapper(action: impl FnOnce(&IFilterMapper2) -> Result<()>) -> Result<()> {
    // SAFETY: balanced below, after the mapper is released.
    unsafe {
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let result = CoCreateInstance(&CLSID_FilterMapper2, None, CLSCTX_INPROC_SERVER)
            .and_then(|mapper: IFilterMapper2| action(&mapper));
        if com.is_ok() {
            CoUninitialize();
        }
        result
    }
}

fn set(key: &str, name: PCWSTR, value: &HSTRING) -> Result<()> {
    let bytes: Vec<u8> = value
        .iter()
        .chain(&[0])
        .flat_map(|unit| unit.to_le_bytes())
        .collect();
    // SAFETY: the key is closed on every way out.
    unsafe {
        let mut handle = HKEY::default();
        RegCreateKeyExW(
            HKEY_LOCAL_MACHINE,
            &HSTRING::from(key),
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut handle,
            None,
        )
        .ok()?;
        let result = RegSetValueExW(handle, name, None, REG_SZ, Some(&bytes)).ok();
        let _ = RegCloseKey(handle);
        result
    }
}

/// Where this library is.
fn own_path() -> Result<HSTRING> {
    let mut path = vec![0; 32768];
    let module = own_module(GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT)?;
    // SAFETY: the library is loaded, or this would not run.
    let len = unsafe { GetModuleFileNameW(Some(module), &mut path) } as usize;
    if len == 0 || len >= path.len() {
        return Err(Error::from_thread());
    }
    Ok(HSTRING::from_wide(&path[..len]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regsvr32_names_the_parts() {
        assert_eq!(Part::parse("mf").unwrap(), Part::MediaFoundation);
        assert_eq!(Part::parse("directshow").unwrap(), Part::DirectShow);
        for other in ["", "MF ds", "all", "mf directshow"] {
            assert_eq!(Part::parse(other).unwrap_err().code(), E_INVALIDARG);
        }
        assert_ne!(class_key(SOURCE), class_key(FILTER));
        assert!(class_key(SOURCE).ends_with(r"\{EF0EBBDD-1F8C-45FF-AC84-5F1F2A4164E5}"));
    }
}
