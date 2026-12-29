//! What Windows creates first: a set of attributes, to which it adds those of airsub's `IMFVirtualCamera`, and which then makes
//! the source.

use std::ffi::c_void;
use std::sync::{Mutex, MutexGuard, PoisonError};

use windows::Win32::Foundation::{CLASS_E_NOAGGREGATION, E_INVALIDARG, E_POINTER};
use windows::Win32::Media::MediaFoundation::{
    IMFActivate, IMFActivate_Impl, IMFAttributes, IMFAttributes_Impl, IMFMediaSourceEx,
    MF_ATTRIBUTE_TYPE, MF_ATTRIBUTES_MATCH_TYPE,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{CoTaskMemFree, IClassFactory, IClassFactory_Impl};
use windows::core::{
    BOOL, ComObject, GUID, IUnknown, Interface, PCWSTR, PWSTR, Ref, Result, implement,
};

use super::api::Api;
use super::source::Source;
use super::worker::Open;
use crate::Alive;
use crate::bridge::{ENDPOINT_KEY, Endpoint};

#[implement(IClassFactory)]
pub struct Factory {
    open: Open,
    _alive: Alive,
}

impl Factory {
    pub fn new(open: Open) -> Self {
        Self {
            open,
            _alive: Alive::new(),
        }
    }
}

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(
        &self,
        outer: Ref<IUnknown>,
        id: *const GUID,
        to: *mut *mut c_void,
    ) -> Result<()> {
        if id.is_null() || to.is_null() {
            return Err(E_POINTER.into());
        }
        // SAFETY: not null.
        unsafe {
            to.write(std::ptr::null_mut());
            if !outer.is_null() {
                return Err(CLASS_E_NOAGGREGATION.into());
            }
            let activate: IMFActivate = Activate {
                store: Api::get()?.attributes()?,
                open: self.open.clone(),
                active: Mutex::new(None),
                _alive: Alive::new(),
            }
            .into();
            activate.query(id, to).ok()
        }
    }

    fn LockServer(&self, is_locked: BOOL) -> Result<()> {
        Alive::lock(is_locked.as_bool());
        Ok(())
    }
}

#[implement(IMFActivate)]
struct Activate {
    store: IMFAttributes,
    open: Open,
    /// The source, until it is shut down or detached.
    active: Mutex<Option<ComObject<Source>>>,
    _alive: Alive,
}

impl Activate {
    fn lock(&self) -> MutexGuard<'_, Option<ComObject<Source>>> {
        self.active.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn endpoint(&self) -> Result<Endpoint> {
        let mut text = PWSTR::null();
        let mut len = 0;
        // SAFETY: the pointers are to locals. The string is ours to free, and not null after success.
        let text = unsafe {
            // Fails with MF_E_ATTRIBUTENOTFOUND if something other than airsub made this camera.
            self.store
                .GetAllocatedString(&GUID::from_u128(ENDPOINT_KEY), &mut text, &mut len)?;
            let copy = String::from_utf16_lossy(text.as_wide());
            CoTaskMemFree(Some(text.0.cast()));
            copy
        };
        // From an airsub of another version.
        Endpoint::parse(&text).ok_or_else(|| E_INVALIDARG.into())
    }

    /// The same one every time, as long as it works.
    fn source(&self) -> Result<ComObject<Source>> {
        let working = |source: &ComObject<Source>| !source.is_shut_down();
        if let Some(source) = self.lock().clone().filter(working) {
            return Ok(source);
        }
        let new = Source::create(self.endpoint()?, &self.store, self.open.clone())?;
        let mut active = self.lock();
        if let Some(source) = active.clone().filter(working) {
            // Another thread was faster.
            drop(active);
            return Ok(source);
        }
        let old = active.replace(new.clone());
        drop(active);
        drop(old); // without the lock
        Ok(new)
    }
}

impl IMFActivate_Impl for Activate_Impl {
    fn ActivateObject(&self, id: *const GUID, to: *mut *mut c_void) -> Result<()> {
        if id.is_null() || to.is_null() {
            return Err(E_POINTER.into());
        }
        // SAFETY: not null.
        unsafe {
            to.write(std::ptr::null_mut());
            let source: IMFMediaSourceEx = self.source()?.into_interface();
            source.query(id, to).ok()
        }
    }

    fn ShutdownObject(&self) -> Result<()> {
        let source = self.lock().take();
        if let Some(source) = source {
            source.shut_down();
        }
        Ok(())
    }

    /// Whoever has the source is responsible for it from now on.
    fn DetachObject(&self) -> Result<()> {
        let source = self.lock().take();
        drop(source);
        Ok(())
    }
}

/// Functions whose arguments are passed on as they are.
macro_rules! forward {
    ($($name:ident($($argument:ident: $type:ty),*);)*) => {$(
        fn $name(&self, $($argument: $type),*) -> Result<()> {
            // SAFETY: the caller's arguments, for the same function of another object.
            unsafe { (self.store.vtable().$name)(self.store.as_raw(), $($argument),*).ok() }
        }
    )*};
}

/// The same for those that return a value.
macro_rules! forward_result {
    ($($name:ident($($argument:ident: $type:ty),*) -> $result:ty;)*) => {$(
        fn $name(&self, $($argument: $type),*) -> Result<$result> {
            // SAFETY: the caller's arguments, for the same function of another object.
            unsafe { self.store.$name($($argument),*) }
        }
    )*};
}

impl IMFAttributes_Impl for Activate_Impl {
    forward! {
        GetItem(key: *const GUID, value: *mut PROPVARIANT);
        GetString(key: *const GUID, value: PWSTR, size: u32, len: *mut u32);
        GetAllocatedString(key: *const GUID, value: *mut PWSTR, len: *mut u32);
        GetBlob(key: *const GUID, value: *mut u8, size: u32, len: *mut u32);
        GetAllocatedBlob(key: *const GUID, value: *mut *mut u8, len: *mut u32);
        GetUnknown(key: *const GUID, id: *const GUID, value: *mut *mut c_void);
        SetItem(key: *const GUID, value: *const PROPVARIANT);
        DeleteItem(key: *const GUID);
        DeleteAllItems();
        SetUINT32(key: *const GUID, value: u32);
        SetUINT64(key: *const GUID, value: u64);
        SetDouble(key: *const GUID, value: f64);
        SetGUID(key: *const GUID, value: *const GUID);
        SetBlob(key: *const GUID, value: *const u8, size: u32);
        LockStore();
        UnlockStore();
        GetItemByIndex(index: u32, key: *mut GUID, value: *mut PROPVARIANT);
    }

    forward_result! {
        GetItemType(key: *const GUID) -> MF_ATTRIBUTE_TYPE;
        CompareItem(key: *const GUID, value: *const PROPVARIANT) -> BOOL;
        GetUINT32(key: *const GUID) -> u32;
        GetUINT64(key: *const GUID) -> u64;
        GetDouble(key: *const GUID) -> f64;
        GetGUID(key: *const GUID) -> GUID;
        GetStringLength(key: *const GUID) -> u32;
        GetBlobSize(key: *const GUID) -> u32;
        GetCount() -> u32;
    }

    fn Compare(&self, other: Ref<IMFAttributes>, how: MF_ATTRIBUTES_MATCH_TYPE) -> Result<BOOL> {
        // SAFETY: a plain call.
        unsafe { self.store.Compare(other.as_ref(), how) }
    }

    fn SetString(&self, key: *const GUID, value: &PCWSTR) -> Result<()> {
        // SAFETY: the caller's arguments, for the same function of another object.
        unsafe { self.store.SetString(key, *value) }
    }

    fn SetUnknown(&self, key: *const GUID, value: Ref<IUnknown>) -> Result<()> {
        // SAFETY: the caller's arguments, for the same function of another object.
        unsafe { self.store.SetUnknown(key, value.as_ref()) }
    }

    fn CopyAllItems(&self, to: Ref<IMFAttributes>) -> Result<()> {
        // SAFETY: a plain call.
        unsafe { self.store.CopyAllItems(to.as_ref()) }
    }
}
