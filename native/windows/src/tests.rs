//! The whole way of a picture, from airsub's end to a program that uses the camera, within one process. Needs Windows, but
//! no camera, no window, no registration and no administrator. Does not disturb a running airsub.

use std::ffi::c_void;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{E_FAIL, E_NOTIMPL, S_FALSE, S_OK};
use windows::Win32::Media::DirectShow::{
    ALLOCATOR_PROPERTIES, IAMStreamConfig, IBaseFilter, IEnumMediaTypes, IMediaSample,
    IMemAllocator, IMemInputPin, IMemInputPin_Impl, IPin, IPin_Impl, PIN_DIRECTION, PIN_INFO,
    PINDIR_INPUT, VFW_E_NOT_STOPPED, VIDEO_STREAM_CONFIG_CAPS,
};
use windows::Win32::Media::KernelStreaming::IKsPropertySet;
use windows::Win32::Media::MediaFoundation::{
    AM_MEDIA_TYPE, AMPROPSETID_Pin, PIN_CATEGORY_CAPTURE,
};
use windows::Win32::System::Com::{
    COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize, IClassFactory,
};
use windows::core::{
    BOOL, GUID, HRESULT, Interface, OutRef, PCWSTR, PWSTR, Ref, Result, implement,
};

use crate::format::{Format, Pixels};
use crate::media::{MediaType, parse};
use crate::protocol::{CLASS_ID, Shape};
use crate::publisher::Publisher;
use crate::{DllCanUnloadNow, DllGetClassObject, TURN};

const SHAPE: Shape = Shape {
    width: 320,
    height: 180,
    fps: 60,
};
const GREEN: [u8; 4] = [0, 255, 0, 255];
const RED: [u8; 4] = [0, 0, 255, 255];
const SECONDS: Duration = Duration::from_secs(10);
/// Takes the place of a picture if the camera calls `NewSegment`.
const NEW_SEGMENT: &[u8] = b"NewSegment";

struct Com(#[allow(dead_code)] MutexGuard<'static, ()>);

impl Com {
    fn new() -> Self {
        let turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).unwrap() };
        Self(turn)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

/// The input of a program that uses the camera.
#[implement(IPin, IMemInputPin)]
struct Input {
    samples: Mutex<Sender<Vec<u8>>>,
    accepted: Pixels,
}

impl IPin_Impl for Input_Impl {
    fn Connect(&self, _: Ref<IPin>, _: *const AM_MEDIA_TYPE) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn ReceiveConnection(&self, _: Ref<IPin>, wanted: *const AM_MEDIA_TYPE) -> Result<()> {
        match unsafe { parse(wanted) } {
            Some(format) if format.pixels == self.accepted => Ok(()),
            _ => Err(E_FAIL.into()),
        }
    }
    fn Disconnect(&self) -> Result<()> {
        Ok(())
    }
    fn ConnectedTo(&self) -> Result<IPin> {
        Err(E_NOTIMPL.into())
    }
    fn ConnectionMediaType(&self, _: *mut AM_MEDIA_TYPE) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn QueryPinInfo(&self, _: *mut PIN_INFO) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn QueryDirection(&self) -> Result<PIN_DIRECTION> {
        Ok(PINDIR_INPUT)
    }
    fn QueryId(&self) -> Result<PWSTR> {
        Err(E_NOTIMPL.into())
    }
    fn QueryAccept(&self, _: *const AM_MEDIA_TYPE) -> HRESULT {
        S_OK
    }
    fn EnumMediaTypes(&self) -> Result<IEnumMediaTypes> {
        Err(E_NOTIMPL.into())
    }
    fn QueryInternalConnections(&self, _: OutRef<IPin>, _: *mut u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn EndOfStream(&self) -> Result<()> {
        Ok(())
    }
    fn BeginFlush(&self) -> Result<()> {
        Ok(())
    }
    fn EndFlush(&self) -> Result<()> {
        Ok(())
    }
    fn NewSegment(&self, _: i64, _: i64, _: f64) -> Result<()> {
        let _ = self.samples.lock().unwrap().send(NEW_SEGMENT.to_vec());
        Err(E_NOTIMPL.into())
    }
}

impl IMemInputPin_Impl for Input_Impl {
    fn GetAllocator(&self) -> Result<IMemAllocator> {
        Err(E_NOTIMPL.into())
    }
    fn NotifyAllocator(&self, _: Ref<IMemAllocator>, _: BOOL) -> Result<()> {
        Ok(())
    }
    fn GetAllocatorRequirements(&self) -> Result<ALLOCATOR_PROPERTIES> {
        Err(E_NOTIMPL.into())
    }
    fn Receive(&self, sample: Ref<IMediaSample>) -> Result<()> {
        let sample = sample.ok()?;
        let bytes = unsafe {
            let len = sample.GetActualDataLength() as usize;
            std::slice::from_raw_parts(sample.GetPointer()?, len).to_vec()
        };
        let _ = self.samples.lock().unwrap().send(bytes);
        Ok(())
    }
    fn ReceiveMultiple(&self, _: *const Option<IMediaSample>, _: i32) -> Result<i32> {
        Err(E_NOTIMPL.into())
    }
    fn ReceiveCanBlock(&self) -> Result<()> {
        Err(S_FALSE.into())
    }
}

fn input(accepted: Pixels) -> (IPin, Receiver<Vec<u8>>) {
    let (sender, samples) = channel();
    let input = Input {
        samples: Mutex::new(sender),
        accepted,
    };
    (input.into(), samples)
}

/// Like `CoCreateInstance`, but without the registry.
fn camera() -> (IBaseFilter, IPin) {
    unsafe {
        let mut factory: *mut c_void = std::ptr::null_mut();
        let class = GUID::from_u128(CLASS_ID);
        DllGetClassObject(&class, &IClassFactory::IID, &mut factory).unwrap();
        let factory = IClassFactory::from_raw(factory);
        let filter: IBaseFilter = factory.CreateInstance(None).unwrap();
        let mut pins = [None];
        let list = filter.EnumPins().unwrap();
        list.Next(&mut pins, None).unwrap();
        (filter, pins[0].take().unwrap())
    }
}

fn publisher() -> Publisher {
    Publisher::new(SHAPE, &AtomicBool::new(false)).unwrap()
}

fn show(publisher: &mut Publisher, color: [u8; 4]) {
    let fill = |pixels: &mut [u8], stride: usize| {
        assert_eq!(stride, 320 * 4);
        pixels.as_chunks_mut().0.fill(color);
        Ok(())
    };
    publisher.publish(fill).unwrap();
}

/// Waits for a picture that is `pixel` everywhere.
fn wait_for(samples: &Receiver<Vec<u8>>, pixel: [u8; 4], mut meanwhile: impl FnMut()) {
    let started = Instant::now();
    while started.elapsed() < SECONDS {
        meanwhile();
        let sample = samples.recv_timeout(SECONDS).unwrap();
        if sample.as_chunks().0.iter().all(|p| *p == pixel) {
            return;
        }
    }
    panic!("no picture with {pixel:?}");
}

#[test]
fn pictures_get_through_and_disappear_with_airsub() {
    let _com = Com::new();
    let mut airsub = publisher();
    let (filter, pin) = camera();
    let (peer, samples) = input(Pixels::Rgb32);
    unsafe {
        pin.Connect(&peer, None).unwrap();
        filter.Run(0).unwrap();
        wait_for(&samples, GREEN, || show(&mut airsub, GREEN));
        wait_for(&samples, RED, || show(&mut airsub, RED));

        drop(airsub);
        wait_for(&samples, [0, 0, 0, 255], || {});
        // A new airsub does not have to wait for the program to let go of the old one.
        let mut airsub = publisher();
        wait_for(&samples, GREEN, || show(&mut airsub, GREEN));

        let stopping = Instant::now();
        filter.Stop().unwrap();
        assert!(stopping.elapsed() < Duration::from_secs(1));
        while samples.try_recv().is_ok() {}
        show(&mut airsub, RED);
        std::thread::sleep(Duration::from_millis(200));
        assert!(samples.try_recv().is_err(), "nothing after the stop");
        pin.Disconnect().unwrap();
    }
}

#[test]
fn several_programs_at_once_with_different_formats() {
    let _com = Com::new();
    let mut airsub = publisher();
    let cameras = [Pixels::Rgb32, Pixels::Yuy2].map(|pixels| {
        let (filter, pin) = camera();
        let (peer, samples) = input(pixels);
        unsafe {
            // Only one of them has the size of airsub's pictures. The proportions are the same, so there are no bars.
            if pixels == Pixels::Yuy2 {
                let format = Format::new(pixels, 640, 360, 0).unwrap();
                let config: IAMStreamConfig = pin.cast().unwrap();
                config
                    .SetFormat(MediaType::new(format).unwrap().as_ptr())
                    .unwrap();
            }
            pin.Connect(&peer, None).unwrap();
            filter.Run(0).unwrap();
        }
        (filter, pin, samples)
    });
    wait_for(&cameras[0].2, GREEN, || show(&mut airsub, GREEN));
    wait_for(&cameras[1].2, [144, 54, 144, 34], || {
        show(&mut airsub, GREEN);
    });
    for (filter, ..) in &cameras {
        unsafe { filter.Stop().unwrap() };
    }
}

#[test]
fn only_one_airsub_at_a_time() {
    let _com = Com::new();
    let first = publisher();
    let error = Publisher::new(SHAPE, &AtomicBool::new(false))
        .err()
        .unwrap();
    assert!(error.to_string().contains("another airsub"), "{error:#}");
    drop(first);
    publisher();
}

#[test]
fn works_without_airsub_and_describes_itself() {
    let _com = Com::new();
    let (filter, pin) = camera();
    unsafe {
        assert_eq!(filter.GetClassID().unwrap(), GUID::from_u128(CLASS_ID));
        let id = pin.QueryId().unwrap();
        assert_eq!(filter.FindPin(PCWSTR(id.0)).unwrap(), pin);
        CoTaskMemFree(Some(id.0.cast()));

        let mut info = PIN_INFO {
            pFilter: Default::default(),
            dir: PINDIR_INPUT,
            achName: [0; 128],
        };
        pin.QueryPinInfo(&mut info).unwrap();
        assert_eq!(
            std::mem::ManuallyDrop::take(&mut info.pFilter),
            Some(filter.clone())
        );

        let properties: IKsPropertySet = pin.cast().unwrap();
        let (mut category, mut len) = (GUID::zeroed(), 0);
        let to = (&raw mut category).cast();
        properties
            .Get(&AMPROPSETID_Pin, 0, std::ptr::null(), 0, to, 16, &mut len)
            .unwrap();
        assert_eq!((category, len), (PIN_CATEGORY_CAPTURE, 16));

        let config: IAMStreamConfig = pin.cast().unwrap();
        let (mut count, mut size) = (0, 0);
        config
            .GetNumberOfCapabilities(&mut count, &mut size)
            .unwrap();
        assert_eq!(size as usize, size_of::<VIDEO_STREAM_CONFIG_CAPS>());
        for i in 0..count {
            let mut caps = VIDEO_STREAM_CONFIG_CAPS::default();
            let mut media_type = std::ptr::null_mut();
            config
                .GetStreamCaps(i, &mut media_type, (&raw mut caps).cast())
                .unwrap();
            let format = parse(media_type).unwrap();
            assert_eq!(caps.MaxOutputSize.cx, format.width as i32);
            assert_eq!(pin.QueryAccept(media_type), S_OK);
            CoTaskMemFree(Some((*media_type).pbFormat.cast()));
            CoTaskMemFree(Some(media_type.cast()));
        }

        let (peer, samples) = input(Pixels::Nv12);
        pin.Connect(&peer, None).unwrap();
        filter.Pause().unwrap();
        let sample = samples.recv_timeout(SECONDS).unwrap();
        assert_eq!(sample.len(), 1280 * 720 * 3 / 2);
        assert_eq!((sample[0], sample[sample.len() - 1]), (16, 128));
        let other = Format::new(Pixels::Nv12, 640, 480, 0).unwrap();
        let other = MediaType::new(other).unwrap();
        assert_eq!(pin.QueryAccept(other.as_ptr()), S_FALSE);
        let error = config.SetFormat(other.as_ptr()).unwrap_err();
        assert_eq!(error.code(), VFW_E_NOT_STOPPED);
        assert_eq!(pin.Disconnect().unwrap_err().code(), VFW_E_NOT_STOPPED);
    }
}

/// Browsers bring an input of their own, which only knows the calls that a camera cannot do without.
#[test]
fn inputs_get_nothing_but_pictures() {
    let _com = Com::new();
    for pixels in Pixels::ALL {
        let (filter, pin) = camera();
        let (peer, samples) = input(pixels);
        let format = Format::new(pixels, 640, 480, 0).unwrap();
        unsafe {
            let config: IAMStreamConfig = pin.cast().unwrap();
            config
                .SetFormat(MediaType::new(format).unwrap().as_ptr())
                .unwrap();
            pin.Connect(&peer, None).unwrap();
            filter.Pause().unwrap();
            filter.Run(0).unwrap();
            for _ in 0..3 {
                let sample = samples.recv_timeout(SECONDS).unwrap();
                assert_ne!(sample, NEW_SEGMENT, "{pixels:?}");
                assert_eq!(sample.len(), format.len(), "{pixels:?}");
            }
            filter.Stop().unwrap();
            pin.Disconnect().unwrap();
        }
    }
}

#[test]
fn nothing_is_left_behind() {
    let _com = Com::new();
    let (filter, pin) = camera();
    let (peer, samples) = input(Pixels::Nv12);
    unsafe {
        pin.Connect(&peer, None).unwrap();
        filter.Run(0).unwrap();
        samples.recv_timeout(SECONDS).unwrap();
        assert_eq!(DllCanUnloadNow(), S_FALSE);
    }
    // Without Stop: the filter ends its thread itself, and the pin alone is harmless.
    drop(filter);
    assert_eq!(DllCanUnloadNow(), S_FALSE);
    drop(pin);
    assert_eq!(DllCanUnloadNow(), S_OK);
}
