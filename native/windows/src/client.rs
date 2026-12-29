//! Finds the pictures of a running airsub. Has no permission to write there.

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Memory::{
    FILE_MAP_READ, MEMORY_BASIC_INFORMATION, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile,
    OpenFileMappingW, UnmapViewOfFile, VirtualQuery,
};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::{OpenEventW, SYNCHRONIZATION_SYNCHRONIZE};
use windows::core::{HSTRING, Owned};

use crate::protocol::{EVENT_NAMES, MEMORY_NAME, Picture, Reader, Shape, Status};

pub struct Client {
    reader: Reader,
    events: [Owned<HANDLE>; 2],
    /// What `reader` points to.
    _view: View,
}

struct View(MEMORY_MAPPED_VIEW_ADDRESS);

impl Drop for View {
    fn drop(&mut self) {
        // SAFETY: mapped in `open` and not unmapped since.
        let _ = unsafe { UnmapViewOfFile(self.0) };
    }
}

impl Client {
    /// None without a running airsub.
    pub fn open() -> Option<Self> {
        // SAFETY: plain calls. The view stays mapped for as long as the reader exists, and Windows knows how long it is.
        unsafe {
            let memory =
                OpenFileMappingW(FILE_MAP_READ.0, false, &HSTRING::from(MEMORY_NAME)).ok()?;
            let view = MapViewOfFile(memory, FILE_MAP_READ, 0, 0, 0);
            // Right away: the name must be free again when airsub ends.
            let _ = CloseHandle(memory);
            if view.Value.is_null() {
                return None;
            }
            let view = View(view);
            let mut info = MEMORY_BASIC_INFORMATION::default();
            let size = size_of_val(&info);
            if VirtualQuery(Some(view.0.Value), &mut info, size) != size {
                return None;
            }
            let reader = Reader::new(view.0.Value.cast(), info.RegionSize)?;
            let open = |i: usize| {
                let name = HSTRING::from(EVENT_NAMES[i]);
                OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, false, &name)
                    .ok()
                    .map(|handle| Owned::new(handle))
            };
            Some(Self {
                reader,
                events: [open(0)?, open(1)?],
                _view: view,
            })
        }
    }

    pub fn shape(&self) -> Shape {
        self.reader.shape()
    }

    pub fn read(&mut self, into: &mut Picture) -> Status {
        // SAFETY: always succeeds.
        self.reader.read(unsafe { GetTickCount64() }, into)
    }

    /// For the number in [`Status::Waiting`].
    pub fn event(&self, i: usize) -> HANDLE {
        *self.events[i]
    }
}
