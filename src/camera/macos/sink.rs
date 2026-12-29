//! Sends pictures to the camera extension, through the CoreMediaIO queue of its sink stream.

use std::ffi::c_void;
use std::mem::size_of;
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Result, bail, ensure};
use objc2_core_foundation::{CFArray, CFRetained, CFString};
use objc2_core_media::{
    CMFormatDescription, CMSampleBuffer, CMSimpleQueue, CMVideoFormatDescriptionGetDimensions,
};
use objc2_core_media_io::{
    CMIODeviceStartStream, CMIODeviceStopStream, CMIOObjectGetPropertyData,
    CMIOObjectGetPropertyDataSize, CMIOObjectID, CMIOObjectPropertyAddress,
    CMIOObjectSetPropertyData, CMIOStreamCopyBufferQueue, kCMIODevicePropertyDeviceUID,
    kCMIODevicePropertyStreams, kCMIOHardwarePropertyDevices, kCMIOObjectPropertyElementMain,
    kCMIOObjectPropertyName, kCMIOObjectPropertyScopeGlobal, kCMIOObjectSystemObject,
    kCMIOStreamPropertyDirection, kCMIOStreamPropertyFormatDescription,
    kCMIOStreamPropertyFormatDescriptions,
};

use super::shared::{DEVICE_ID, SINK_NAME};

/// The system lists the devices of extensions only a moment after a program first asks.
const PATIENCE: Duration = Duration::from_secs(3);

pub struct Sink {
    device: CMIOObjectID,
    stream: CMIOObjectID,
    queue: CFRetained<CMSimpleQueue>,
}

impl Sink {
    /// `None` if `stop` became true.
    pub fn open(width: u32, height: u32, stop: &AtomicBool) -> Result<Option<Self>> {
        let start = Instant::now();
        let (device, stream) = loop {
            if stop.load(Ordering::Relaxed) {
                return Ok(None);
            }
            if let Some(found) = find() {
                break found;
            }
            ensure!(
                start.elapsed() < PATIENCE,
                "\"{}\" is not installed or not enabled: open \"AirSub Camera.app\" in /Applications and choose \
                 Activate, then allow it in System Settings (see docs/camera-macos.md)",
                super::shared::CAMERA_NAME
            );
            std::thread::sleep(Duration::from_millis(100));
        };
        set_format(stream, width, height);

        let mut queue = ptr::null_mut();
        // SAFETY: the callback uses none of its arguments, and `queue` is a valid place for the result.
        let status = unsafe {
            CMIOStreamCopyBufferQueue(stream, Some(altered), ptr::null_mut(), &mut queue)
        };
        let Some(queue) = NonNull::new(queue).filter(|_| status == 0) else {
            bail!("cannot send pictures to the virtual camera (CoreMediaIO error {status})");
        };
        // SAFETY: "Copy" gives us the ownership.
        let queue = unsafe { CFRetained::from_raw(queue) };
        // SAFETY: no requirements.
        let status = unsafe { CMIODeviceStartStream(device, stream) };
        ensure!(
            status == 0,
            "the virtual camera does not take pictures (CoreMediaIO error {status}): is another airsub using it, or is \
             the camera permission missing in System Settings > Privacy & Security > Camera?"
        );
        Ok(Some(Self {
            device,
            stream,
            queue,
        }))
    }

    /// Whether the extension has taken the last picture. It does so slowly while no program shows the camera.
    pub fn has_room(&self) -> bool {
        // SAFETY: no requirements.
        let (count, capacity) = unsafe { (self.queue.count(), self.queue.capacity()) };
        // One waiting picture at most, however long the queue is: more would only add delay.
        capacity > 0 && count == 0
    }

    pub fn send(&self, sample: CFRetained<CMSampleBuffer>) -> Result<()> {
        // The queue does not retain what is in it: whoever takes it out releases it.
        let sample = CFRetained::into_raw(sample);
        // SAFETY: this is the only thread that puts anything in.
        let status = unsafe { self.queue.enqueue(sample.cast::<c_void>()) };
        if status != 0 {
            // SAFETY: the ownership did not move.
            drop(unsafe { CFRetained::from_raw(sample) });
            bail!("cannot send a picture to the virtual camera (CoreMedia error {status})");
        }
        Ok(())
    }

    pub fn is_connected(&self) -> bool {
        find() == Some((self.device, self.stream))
    }
}

impl Drop for Sink {
    fn drop(&mut self) {
        // A picture that is still in the queue belongs to the system then.
        // SAFETY: no requirements. A null callback removes the one from `open`.
        unsafe {
            CMIODeviceStopStream(self.device, self.stream);
            let mut queue = ptr::null_mut();
            CMIOStreamCopyBufferQueue(self.stream, None, ptr::null_mut(), &mut queue);
            if let Some(queue) = NonNull::new(queue) {
                drop(CFRetained::from_raw(queue));
            }
        }
    }
}

/// CoreMediaIO needs to have something to call. `has_room` is enough here.
unsafe extern "C-unwind" fn altered(_: CMIOObjectID, _: *mut c_void, _: *mut c_void) {}

/// The device and the sink stream of the extension.
fn find() -> Option<(CMIOObjectID, CMIOObjectID)> {
    let devices = ids(kCMIOObjectSystemObject, kCMIOHardwarePropertyDevices);
    let device = devices.into_iter().find(|&device| {
        text(device, kCMIODevicePropertyDeviceUID)
            .is_some_and(|uid| uid.eq_ignore_ascii_case(DEVICE_ID))
    })?;
    let streams = ids(device, kCMIODevicePropertyStreams);
    // The name is certain. The direction is 0 for streams that take pictures.
    let named = streams
        .iter()
        .find(|&&s| text(s, kCMIOObjectPropertyName).is_some_and(|name| name == SINK_NAME));
    let directed = || {
        streams
            .iter()
            .find(|&&s| value(s, kCMIOStreamPropertyDirection, 1u32) == Some(0))
    };
    named.or_else(directed).map(|&stream| (device, stream))
}

/// Announces the size of the pictures. The extension scales what does not fit, so other sizes are fine too.
fn set_format(stream: CMIOObjectID, width: u32, height: u32) {
    let formats = value(
        stream,
        kCMIOStreamPropertyFormatDescriptions,
        ptr::null_mut::<CFArray<CMFormatDescription>>(),
    );
    let Some(formats) = formats.and_then(NonNull::new) else {
        return;
    };
    // SAFETY: the caller of the property gets the ownership of an array of video formats.
    let formats = unsafe { CFRetained::from_raw(formats) };
    let format = formats.iter().find(|format| {
        // SAFETY: as above.
        let size = unsafe { CMVideoFormatDescriptionGetDimensions(format) };
        (i64::from(size.width), i64::from(size.height)) == (width.into(), height.into())
    });
    let Some(format) = format else {
        log::debug!("the virtual camera has no size {width}x{height} of its own and will scale");
        return;
    };
    let data: *const CMFormatDescription = &*format;
    // SAFETY: the data is one reference to a format, as the property needs.
    let status = unsafe {
        CMIOObjectSetPropertyData(
            stream,
            &address(kCMIOStreamPropertyFormatDescription),
            0,
            ptr::null(),
            size_of::<*const CMFormatDescription>() as u32,
            (&raw const data).cast(),
        )
    };
    if status != 0 {
        log::debug!("cannot set the picture size of the virtual camera ({status})");
    }
}

fn address(selector: u32) -> CMIOObjectPropertyAddress {
    CMIOObjectPropertyAddress {
        mSelector: selector,
        mScope: kCMIOObjectPropertyScopeGlobal,
        mElement: kCMIOObjectPropertyElementMain,
    }
}

fn ids(object: CMIOObjectID, selector: u32) -> Vec<CMIOObjectID> {
    let address = address(selector);
    let mut size = 0;
    // SAFETY: the pointers are valid, and there is no qualifier.
    let status =
        unsafe { CMIOObjectGetPropertyDataSize(object, &address, 0, ptr::null(), &mut size) };
    if status != 0 {
        return Vec::new();
    }
    let mut ids: Vec<CMIOObjectID> = vec![0; size as usize / size_of::<CMIOObjectID>()];
    let size = (ids.len() * size_of::<CMIOObjectID>()) as u32;
    let mut used = 0;
    // SAFETY: `ids` has room for `size` bytes, and any bytes are valid ids.
    let status = unsafe {
        CMIOObjectGetPropertyData(
            object,
            &address,
            0,
            ptr::null(),
            size,
            &mut used,
            ids.as_mut_ptr().cast(),
        )
    };
    // Devices can come and go between the calls.
    ids.truncate(if status == 0 {
        used as usize / size_of::<CMIOObjectID>()
    } else {
        0
    });
    ids
}

/// `T` is the C type of the property; `initial` is only overwritten.
fn value<T: Copy>(object: CMIOObjectID, selector: u32, initial: T) -> Option<T> {
    let mut value = initial;
    let mut used = 0;
    // SAFETY: `value` has room for as many bytes as the call is told. The callers pass the documented types.
    let status = unsafe {
        CMIOObjectGetPropertyData(
            object,
            &address(selector),
            0,
            ptr::null(),
            size_of::<T>() as u32,
            &mut used,
            (&raw mut value).cast(),
        )
    };
    (status == 0 && used as usize == size_of::<T>()).then_some(value)
}

fn text(object: CMIOObjectID, selector: u32) -> Option<String> {
    let text = value(object, selector, ptr::null_mut::<CFString>())?;
    // SAFETY: the caller of the property gets the ownership of the string.
    let text = unsafe { CFRetained::from_raw(NonNull::new(text)?) };
    Some(text.to_string())
}
