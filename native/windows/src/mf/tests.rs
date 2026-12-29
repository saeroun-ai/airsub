//! The source as the Camera Frame Server uses it, within one process. Needs Windows with Media Foundation, but no camera, no
//! registration, no administrator and no airsub: the pictures come from a made-up one.

use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    E_FAIL, E_INVALIDARG, ERROR_SET_NOT_FOUND, HANDLE, S_FALSE, S_OK,
};
use windows::Win32::Media::KernelStreaming::{IKsControl, KSIDENTIFIER, PINNAME_VIDEO_CAPTURE};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{
    COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize, IClassFactory,
};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::{CreateEventW, ResetEvent, SetEvent};
use windows::core::{GUID, HRESULT, HSTRING, IUnknown, Interface, PWSTR, Ref, Result, implement};

use super::activate::Factory;
use super::api::Api;
use super::frame::Painter;
use super::sample::write;
use super::worker::{Feed, Open};
use crate::bridge::{ENDPOINT_KEY, Endpoint, MF_CLASS_ID};
use crate::format::{Format, Pixels, SECOND};
use crate::protocol::{Picture, Reader, Shape, Status, Writer};
use crate::server::Server;
use crate::{DllCanUnloadNow, DllGetClassObject, TURN};

const SHAPE: Shape = Shape {
    width: 320,
    height: 180,
    fps: 30,
};
const GREEN: [u8; 4] = [0, 255, 0, 255];
const RED: [u8; 4] = [0, 0, 255, 255];
/// The same colors as Y, U and V.
const GREEN_YUV: [u8; 3] = [144, 54, 34];
const RED_YUV: [u8; 3] = [82, 90, 240];
const BLACK_YUV: [u8; 3] = [16, 128, 128];
const SECONDS: Duration = Duration::from_secs(10);

struct Platform(#[allow(dead_code)] MutexGuard<'static, ()>);

impl Platform {
    fn new() -> Self {
        let turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).unwrap();
            // The Frame Server did this before it loads the source.
            MFStartup(MF_VERSION, MFSTARTUP_LITE).unwrap();
        }
        Self(turn)
    }
}

impl Drop for Platform {
    fn drop(&mut self) {
        unsafe {
            let _ = MFShutdown();
            CoUninitialize();
        }
    }
}

/// Where the source finds the pictures. Never freed, so that nothing here can be freed too early.
#[derive(Clone, Copy)]
struct Link {
    memory: usize,
    events: [usize; 2],
}

/// A made-up airsub, with the real layout of the shared memory.
struct Airsub {
    writer: Writer,
    link: Link,
    place: Place,
}

/// The [`Link`] of the airsub that is running, if any.
type Place = Arc<Mutex<Option<Link>>>;

impl Airsub {
    fn new(place: &Place) -> Self {
        let memory = vec![0u64; SHAPE.memory_len().div_ceil(8)].leak();
        let memory = memory.as_mut_ptr().cast::<u8>();
        let event = || unsafe { CreateEventW(None, true, false, None).unwrap().0 as usize };
        let link = Link {
            memory: memory as usize,
            events: [event(), event()],
        };
        let writer = unsafe { Writer::new(memory, SHAPE, GetTickCount64()) };
        *place.lock().unwrap() = Some(link);
        Self {
            writer,
            link,
            place: place.clone(),
        }
    }

    fn show(&mut self, color: [u8; 4]) {
        let number = self
            .writer
            .draw(|pixels| pixels.as_chunks_mut().0.fill(color));
        let own = (number % 2) as usize;
        unsafe {
            ResetEvent(handle(self.link.events[1 - own])).unwrap();
            self.writer.publish(number, GetTickCount64());
            SetEvent(handle(self.link.events[own])).unwrap();
        }
    }
}

impl Drop for Airsub {
    fn drop(&mut self) {
        *self.place.lock().unwrap() = None;
        self.writer.end();
        for event in self.link.events {
            unsafe { SetEvent(handle(event)).unwrap() };
        }
    }
}

fn handle(event: usize) -> HANDLE {
    HANDLE(event as *mut c_void)
}

struct TestFeed {
    reader: Reader,
    link: Link,
}

impl Feed for TestFeed {
    fn read(&mut self, into: &mut Picture) -> Status {
        self.reader.read(unsafe { GetTickCount64() }, into)
    }

    fn event(&self, i: usize) -> HANDLE {
        handle(self.link.events[i])
    }
}

fn opener(place: &Place) -> Open {
    let place = place.clone();
    Arc::new(move |endpoint| {
        assert_eq!(endpoint, &self::endpoint());
        let link = (*place.lock().unwrap())?;
        let reader = unsafe { Reader::new(link.memory as *const u8, SHAPE.memory_len())? };
        Some(Box::new(TestFeed { reader, link }) as Box<dyn Feed>)
    })
}

fn endpoint() -> Endpoint {
    Endpoint {
        token: 0xab,
        session: 1,
        sid: "S-1-5-21-1-2-3-1001".into(),
        shape: SHAPE,
    }
}

const KEY: GUID = GUID::from_u128(ENDPOINT_KEY);

fn activate(open: Open) -> IMFActivate {
    let factory: IClassFactory = Factory::new(open).into();
    unsafe { factory.CreateInstance(None).unwrap() }
}

/// The way COM does it, with the real connection to airsub.
fn real_activate() -> IMFActivate {
    let mut factory: *mut c_void = std::ptr::null_mut();
    let class = GUID::from_u128(MF_CLASS_ID);
    unsafe {
        DllGetClassObject(&class, &IClassFactory::IID, &mut factory).unwrap();
        let factory = IClassFactory::from_raw(factory);
        factory.CreateInstance(None).unwrap()
    }
}

/// With the attribute that airsub sets on `IMFVirtualCamera`.
fn ready(activate: &IMFActivate) -> IMFMediaSourceEx {
    let text = HSTRING::from(endpoint().to_string());
    unsafe {
        activate.SetString(&KEY, &text).unwrap();
        activate.ActivateObject().unwrap()
    }
}

/// A source with a made-up airsub that can come and go.
fn camera() -> (IMFMediaSourceEx, Place) {
    let place = Place::default();
    (ready(&activate(opener(&place))), place)
}

fn next(events: &IMFMediaEventGenerator, patience: Duration) -> Option<IMFMediaEvent> {
    let started = Instant::now();
    loop {
        match unsafe { events.GetEvent(MF_EVENT_FLAG_NO_WAIT) } {
            Ok(event) => return Some(event),
            Err(e) => assert_eq!(e.code(), MF_E_NO_EVENTS_AVAILABLE),
        }
        if started.elapsed() > patience {
            return None;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// The next event must be this one.
fn expect(events: &IMFMediaEventGenerator, what: MF_EVENT_TYPE) -> IMFMediaEvent {
    let event = next(events, SECONDS).expect("no event");
    unsafe {
        assert_eq!(event.GetType().unwrap(), what.0 as u32);
        assert_eq!(event.GetStatus().unwrap(), S_OK);
    }
    event
}

fn expect_silence(events: &IMFMediaEventGenerator) {
    let event = next(events, Duration::from_millis(250));
    assert!(event.is_none(), "{:?}", unsafe { event.unwrap().GetType() });
}

fn object<T: Interface>(event: &IMFMediaEvent) -> T {
    unsafe {
        let value = event.GetValue().unwrap();
        let object = (*value.Anonymous.Anonymous).Anonymous.punkVal.clone();
        std::mem::ManuallyDrop::into_inner(object)
            .unwrap()
            .cast()
            .unwrap()
    }
}

fn descriptor(presentation: &IMFPresentationDescriptor) -> IMFStreamDescriptor {
    let (mut is_selected, mut stream) = (Default::default(), None);
    unsafe {
        presentation
            .GetStreamDescriptorByIndex(0, &mut is_selected, &mut stream)
            .unwrap();
    }
    assert!(is_selected.as_bool());
    stream.unwrap()
}

/// Chooses another format than the first one, as programs do.
fn choose(stream: &IMFStreamDescriptor, subtype: GUID, width: u64, height: u64) {
    unsafe {
        let handler = stream.GetMediaTypeHandler().unwrap();
        for i in 0..handler.GetMediaTypeCount().unwrap() {
            let media_type = handler.GetMediaTypeByIndex(i).unwrap();
            if media_type.GetGUID(&MF_MT_SUBTYPE).unwrap() == subtype
                && media_type.GetUINT64(&MF_MT_FRAME_SIZE).unwrap() == width << 32 | height
            {
                handler.SetCurrentMediaType(&media_type).unwrap();
                return;
            }
        }
    }
    panic!("{width}x{height} is not offered");
}

/// Starts a source that did not run before, and checks that everything is announced in the right order.
fn started(source: &IMFMediaSourceEx) -> IMFMediaStream2 {
    unsafe {
        let presentation = source.CreatePresentationDescriptor().unwrap();
        source
            .Start(&presentation, std::ptr::null(), &PROPVARIANT::default())
            .unwrap();
    }
    let stream: IMFMediaStream2 = object(&expect(source, MENewStream));
    expect(source, MESourceStarted);
    expect(&stream, MEStreamStarted);
    stream
}

fn request(stream: &IMFMediaStream2) -> IMFSample {
    unsafe { stream.RequestSample(None).unwrap() };
    object(&expect(stream, MEMediaSample))
}

fn bytes(sample: &IMFSample) -> Vec<u8> {
    unsafe {
        let buffer = sample.ConvertToContiguousBuffer().unwrap();
        let (mut start, mut len) = (std::ptr::null_mut(), 0);
        buffer.Lock(&mut start, None, Some(&mut len)).unwrap();
        let bytes = std::slice::from_raw_parts(start, len as usize).to_vec();
        buffer.Unlock().unwrap();
        bytes
    }
}

fn is_nv12(bytes: &[u8], [y, u, v]: [u8; 3]) -> bool {
    let (lumas, chromas) = bytes.split_at(bytes.len() / 3 * 2);
    lumas.iter().all(|&b| b == y) && chromas.as_chunks().0.iter().all(|p| *p == [u, v])
}

/// Requests pictures until one has this color everywhere.
fn wait_for(stream: &IMFMediaStream2, color: [u8; 3], mut meanwhile: impl FnMut()) {
    let started = Instant::now();
    while started.elapsed() < SECONDS {
        meanwhile();
        let bytes = bytes(&request(stream));
        assert_eq!(bytes.len(), 320 * 180 * 3 / 2);
        if is_nv12(&bytes, color) {
            return;
        }
    }
    panic!("no picture with {color:?}");
}

fn code<T>(result: Result<T>) -> HRESULT {
    result.err().map_or(S_OK, |e| e.code())
}

#[test]
fn windows_can_hand_over_the_endpoint() {
    let _platform = Platform::new();
    let activate = activate(opener(&Place::default()));
    let try_it = || code(unsafe { activate.ActivateObject::<IMFMediaSource>() });
    unsafe {
        assert_eq!(try_it(), MF_E_ATTRIBUTENOTFOUND);
        let old = endpoint().to_string().replace("mf-1", "mf-0");
        activate.SetString(&KEY, &HSTRING::from(old)).unwrap();
        assert_eq!(try_it(), E_INVALIDARG);

        // Any other attribute works as well, whatever it is asked with.
        let other = GUID::from_u128(7);
        activate.SetUINT32(&other, 5).unwrap();
        assert_eq!(activate.GetUINT32(&other), Ok(5));
        assert_eq!(activate.GetCount(), Ok(2));
        let copy = Api::get().unwrap().attributes().unwrap();
        activate.CopyAllItems(&copy).unwrap();
        let is_same = activate.Compare(&copy, MF_ATTRIBUTES_MATCH_ALL_ITEMS);
        assert!(is_same.unwrap().as_bool());

        let source = ready(&activate);
        let text = HSTRING::from(endpoint().to_string());
        assert_eq!(activate.GetStringLength(&KEY), Ok(text.len() as u32));
        let mut buffer = [0; 200];
        activate.GetString(&KEY, &mut buffer, None).unwrap();
        assert_eq!(buffer[..text.len()], *text);
        let (mut allocated, mut len) = (PWSTR::null(), 0);
        activate
            .GetAllocatedString(&KEY, &mut allocated, &mut len)
            .unwrap();
        assert_eq!((allocated.as_wide(), len as usize), (&*text, text.len()));
        CoTaskMemFree(Some(allocated.0.cast()));

        // The source has them as well, and is the same one every time.
        let attributes = source.GetSourceAttributes().unwrap();
        assert_eq!(attributes.GetUINT32(&other), Ok(5));
        assert_eq!(activate.ActivateObject::<IMFMediaSourceEx>(), Ok(source));
        activate.DeleteItem(&other).unwrap();
        assert_eq!(code(activate.GetUINT32(&other)), MF_E_ATTRIBUTENOTFOUND);
        activate.ShutdownObject().unwrap();
    }
}

#[test]
fn describes_itself() {
    let _platform = Platform::new();
    unsafe {
        let source = ready(&real_activate());

        let characteristics = source.GetCharacteristics().unwrap();
        assert_eq!(characteristics, MFMEDIASOURCE_IS_LIVE.0 as u32);
        let presentation = source.CreatePresentationDescriptor().unwrap();
        assert_eq!(presentation.GetStreamDescriptorCount(), Ok(1));
        let descriptor = descriptor(&presentation);
        let attributes = source.GetStreamAttributes(0).unwrap();
        for attributes in [&attributes, &*descriptor] {
            let category = attributes.GetGUID(&MF_DEVICESTREAM_STREAM_CATEGORY);
            assert_eq!(category, Ok(PINNAME_VIDEO_CAPTURE));
            assert_eq!(attributes.GetUINT32(&MF_DEVICESTREAM_STREAM_ID), Ok(0));
            let is_shared = attributes.GetUINT32(&MF_DEVICESTREAM_FRAMESERVER_SHARED);
            assert_eq!(is_shared, Ok(1));
            let types = attributes.GetUINT32(&MF_DEVICESTREAM_ATTRIBUTE_FRAMESOURCE_TYPES);
            assert_eq!(types, Ok(MFFrameSourceTypes_Color.0 as u32));
        }

        // airsub's own size and four usual ones, each in two formats.
        let handler = descriptor.GetMediaTypeHandler().unwrap();
        assert_eq!(handler.GetMediaTypeCount(), Ok(10));
        assert_eq!(handler.GetMajorType(), Ok(MFMediaType_Video));
        for i in 0..10 {
            let media_type = handler.GetMediaTypeByIndex(i).unwrap();
            let number = |key| media_type.GetUINT32(key).unwrap();
            let size = media_type.GetUINT64(&MF_MT_FRAME_SIZE).unwrap();
            let (width, height) = ((size >> 32) as u32, size as u32);
            let (subtype, stride, len) = if i % 2 == 0 {
                (MFVideoFormat_NV12, width, width * height * 3 / 2)
            } else {
                (MFVideoFormat_YUY2, width * 2, width * height * 2)
            };
            assert_eq!(media_type.GetGUID(&MF_MT_SUBTYPE), Ok(subtype));
            assert_eq!(number(&MF_MT_DEFAULT_STRIDE), stride);
            assert_eq!(number(&MF_MT_SAMPLE_SIZE), len);
            assert_eq!(number(&MF_MT_AVG_BITRATE), len * 8 * 30);
            assert_eq!(number(&MF_MT_YUV_MATRIX), 2);
            let rate = media_type.GetUINT64(&MF_MT_FRAME_RATE);
            assert_eq!(rate, Ok(30 << 32 | 1));
            if i == 0 {
                assert_eq!((width, height), (320, 180));
                let current = handler.GetCurrentMediaType().unwrap();
                assert_eq!(current.GetUINT64(&MF_MT_FRAME_SIZE), Ok(size));
            }
        }

        let wrong_stream = code(source.GetStreamAttributes(1));
        assert_eq!(wrong_stream, MF_E_INVALIDSTREAMNUMBER);
        let service: IMFGetService = source.cast().unwrap();
        let result = service.GetService::<IUnknown>(&GUID::zeroed());
        assert_eq!(code(result), MF_E_UNSUPPORTED_SERVICE);
        let controls: IKsControl = source.cast().unwrap();
        let property = KSIDENTIFIER::default();
        let (size, mut len) = (size_of_val(&property) as u32, 1);
        let result = controls.KsProperty(&property, size, std::ptr::null_mut(), 0, &mut len);
        assert_eq!(code(result), ERROR_SET_NOT_FOUND.to_hresult());
        let allocation: IMFSampleAllocatorControl = source.cast().unwrap();
        let (mut input, mut usage) = (9, MFSampleAllocatorUsage_DoesNotAllocate);
        allocation
            .GetAllocatorUsage(0, &mut input, &mut usage)
            .unwrap();
        assert_eq!(
            (input, usage),
            (0, MFSampleAllocatorUsage_UsesProvidedAllocator)
        );
        let result = allocation.GetAllocatorUsage(1, &mut input, &mut usage);
        assert_eq!(code(result), MF_E_INVALIDSTREAMNUMBER);

        // Without airsub, the real connection has only dark pictures.
        let stream = started(&source);
        assert!(is_nv12(&bytes(&request(&stream)), BLACK_YUV));
        source.Shutdown().unwrap();
    }
}

#[test]
fn every_request_is_answered_once_and_in_order() {
    let _platform = Platform::new();
    let (source, _place) = camera();
    let stream = started(&source);
    unsafe {
        assert_eq!(stream.GetMediaSource().unwrap(), source.cast().unwrap());
        assert_eq!(stream.GetStreamState(), Ok(MF_STREAM_STATE_RUNNING));
        expect_silence(&stream);
        let tokens: Vec<IUnknown> = (0..3)
            .map(|_| Api::get().unwrap().attributes().unwrap().cast().unwrap())
            .collect();
        for token in tokens.iter().map(Some).chain([None]) {
            stream.RequestSample(token).unwrap();
        }
        let mut last = 0;
        for token in tokens.into_iter().map(Some).chain([None]) {
            let sample: IMFSample = object(&expect(&stream, MEMediaSample));
            assert_eq!(sample.GetUnknown(&MFSampleExtension_Token).ok(), token);
            assert_eq!(sample.GetUINT32(&MFSampleExtension_CleanPoint), Ok(1));
            assert_eq!(sample.GetSampleDuration(), Ok(SECOND / 30));
            let time = sample.GetSampleTime().unwrap();
            assert!(time > last && (MFGetSystemTime() - time).abs() < SECOND);
            last = time;
            assert!(is_nv12(&bytes(&sample), BLACK_YUV));
        }
        expect_silence(&stream);

        for _ in 0..32 {
            stream.RequestSample(None).unwrap();
        }
        // It may have taken one or two of them already.
        let refused = (0..8).find_map(|_| stream.RequestSample(None).err());
        assert_eq!(refused.unwrap().code(), MF_E_NOTACCEPTING);
        source.Stop().unwrap();
        source.Shutdown().unwrap();
    }
}

#[test]
fn pictures_get_through_and_disappear_with_airsub() {
    let _platform = Platform::new();
    let (source, place) = camera();
    let stream = started(&source);
    wait_for(&stream, BLACK_YUV, || {});
    let mut airsub = Airsub::new(&place);
    wait_for(&stream, GREEN_YUV, || airsub.show(GREEN));
    wait_for(&stream, RED_YUV, || airsub.show(RED));

    // Nobody asked for the green one, and the red one after it is the latest.
    airsub.show(GREEN);
    airsub.show(RED);
    assert!(is_nv12(&bytes(&request(&stream)), RED_YUV));
    // Nothing new: the last one again, but not at once.
    let repeated = Instant::now();
    assert!(is_nv12(&bytes(&request(&stream)), RED_YUV));
    assert!(repeated.elapsed() > Duration::from_millis(250));

    drop(airsub);
    assert!(is_nv12(&bytes(&request(&stream)), BLACK_YUV));
    let mut airsub = Airsub::new(&place);
    wait_for(&stream, GREEN_YUV, || airsub.show(GREEN));
    // As after a crash: no end, but nothing new either.
    let hangs = Instant::now();
    wait_for(&stream, BLACK_YUV, || {});
    assert!(hangs.elapsed() < Duration::from_secs(3));

    let stopping = Instant::now();
    unsafe {
        stream.RequestSample(None).unwrap();
        source.Stop().unwrap();
        assert!(stopping.elapsed() < Duration::from_secs(1));
        while let Some(event) = next(&stream, Duration::ZERO) {
            if event.GetType() == Ok(MEStreamStopped.0 as u32) {
                break;
            }
        }
        airsub.show(RED);
        expect_silence(&stream);
        expect(&source, MESourceStopped);
        source.Shutdown().unwrap();
    }
}

/// All of the way but Windows' own part: airsub's end of the pipe, the endpoint, the pipe and the source.
#[test]
fn pictures_of_the_real_airsub_get_through() {
    let _platform = Platform::new();
    let mut server = Server::new(SHAPE).unwrap();
    let activate = real_activate();
    let text = HSTRING::from(server.endpoint().to_string());
    let source: IMFMediaSourceEx = unsafe {
        activate.SetString(&KEY, &text).unwrap();
        activate.ActivateObject().unwrap()
    };
    let stream = started(&source);
    for (color, expected) in [(GREEN, GREEN_YUV), (RED, RED_YUV)] {
        wait_for(&stream, expected, || {
            let draw = |pixels: &mut [u8], _| {
                pixels.as_chunks_mut().0.fill(color);
                Ok(())
            };
            server.publish(draw).unwrap();
        });
    }
    drop(server);
    wait_for(&stream, BLACK_YUV, || {});
    unsafe { source.Shutdown().unwrap() };
}

#[test]
fn a_start_with_airsub_does_not_begin_in_the_dark() {
    let _platform = Platform::new();
    let (source, place) = camera();
    let mut airsub = Airsub::new(&place);
    let stream = started(&source);
    unsafe { stream.RequestSample(None).unwrap() };
    // Connected, but airsub has not drawn anything since.
    std::thread::sleep(Duration::from_millis(30));
    airsub.show(GREEN);
    let sample: IMFSample = object(&expect(&stream, MEMediaSample));
    assert!(is_nv12(&bytes(&sample), GREEN_YUV));
    unsafe { source.Shutdown().unwrap() };
}

#[test]
fn an_airsub_that_takes_long_to_draw_is_found_again() {
    let _platform = Platform::new();
    let (source, place) = camera();
    let mut airsub = Airsub::new(&place);
    let stream = started(&source);
    // Longer than airsub may be silent, so the connection is given up in between.
    let waiting = Instant::now();
    while waiting.elapsed() < Duration::from_millis(1500) {
        assert!(is_nv12(&bytes(&request(&stream)), BLACK_YUV));
    }
    wait_for(&stream, GREEN_YUV, || airsub.show(GREEN));
    unsafe { source.Shutdown().unwrap() };
}

#[test]
fn the_format_can_change_between_starts() {
    let _platform = Platform::new();
    let (source, place) = camera();
    let mut airsub = Airsub::new(&place);
    airsub.show(GREEN);
    let stream = started(&source);
    unsafe {
        request(&stream);
        source.Stop().unwrap();
        expect(&stream, MEStreamStopped);
        expect(&source, MESourceStopped);
        let result = stream.RequestSample(None);
        assert_eq!(code(result), MF_E_MEDIA_SOURCE_WRONGSTATE);

        let mut airsub = move || airsub.show(GREEN);
        // The second time without a stop in between.
        for (subtype, width, height, len) in [
            (MFVideoFormat_YUY2, 640, 360, 640 * 360 * 2),
            (MFVideoFormat_NV12, 1920, 1080, 1920 * 1080 * 3 / 2),
        ] {
            let presentation = source.CreatePresentationDescriptor().unwrap();
            choose(&descriptor(&presentation), subtype, width, height);
            let position = PROPVARIANT::default();
            source
                .Start(&presentation, std::ptr::null(), &position)
                .unwrap();
            assert_eq!(
                object::<IMFMediaStream2>(&expect(&source, MEUpdatedStream)),
                stream
            );
            expect(&source, MESourceStarted);
            expect(&stream, MEStreamStarted);
            airsub();
            let bytes = bytes(&request(&stream));
            assert_eq!(bytes.len(), len);
            if subtype == MFVideoFormat_YUY2 {
                let [y, u, v] = GREEN_YUV;
                assert!(bytes.as_chunks().0.iter().all(|p| *p == [y, u, y, v]));
            } else {
                assert!(is_nv12(&bytes, GREEN_YUV));
            }
        }

        // Neither a format of its own invention nor another way to count time.
        let presentation = source.CreatePresentationDescriptor().unwrap();
        let handler = descriptor(&presentation).GetMediaTypeHandler().unwrap();
        let strange = Api::get().unwrap().media_type().unwrap();
        let current = handler.GetCurrentMediaType().unwrap();
        current.CopyAllItems(&strange).unwrap();
        strange
            .SetUINT64(&MF_MT_FRAME_SIZE, 642 << 32 | 480)
            .unwrap();
        let position = PROPVARIANT::default();
        if handler.SetCurrentMediaType(&strange).is_ok() {
            let result = source.Start(&presentation, std::ptr::null(), &position);
            assert_eq!(code(result), MF_E_INVALIDMEDIATYPE);
            handler.SetCurrentMediaType(&current).unwrap();
        }
        let result = source.Start(&presentation, &KEY, &position);
        assert_eq!(code(result), MF_E_UNSUPPORTED_TIME_FORMAT);
        assert_eq!(code(source.Pause()), MF_E_INVALID_STATE_TRANSITION);

        // A start without the stream ends it.
        presentation.DeselectStream(0).unwrap();
        source
            .Start(&presentation, std::ptr::null(), &position)
            .unwrap();
        expect(&stream, MEStreamStopped);
        expect(&source, MESourceStarted);
        source.Shutdown().unwrap();
    }
}

#[test]
fn the_stream_can_be_paused_and_stopped_by_itself() {
    let _platform = Platform::new();
    let (source, _place) = camera();
    let stream = started(&source);
    unsafe {
        stream.SetStreamState(MF_STREAM_STATE_PAUSED).unwrap();
        expect(&stream, MEStreamPaused);
        assert_eq!(stream.GetStreamState(), Ok(MF_STREAM_STATE_PAUSED));
        stream.RequestSample(None).unwrap();
        expect_silence(&stream);
        stream.SetStreamState(MF_STREAM_STATE_RUNNING).unwrap();
        expect(&stream, MEStreamStarted);
        expect(&stream, MEMediaSample);

        stream.SetStreamState(MF_STREAM_STATE_STOPPED).unwrap();
        expect(&stream, MEStreamStopped);
        assert_eq!(stream.GetStreamState(), Ok(MF_STREAM_STATE_STOPPED));
        let result = stream.SetStreamState(MF_STREAM_STATE_PAUSED);
        assert_eq!(code(result), MF_E_INVALID_STATE_TRANSITION);
        let descriptor = stream.GetStreamDescriptor().unwrap();
        choose(&descriptor, MFVideoFormat_YUY2, 640, 480);
        stream.SetStreamState(MF_STREAM_STATE_RUNNING).unwrap();
        expect(&stream, MEStreamStarted);
        assert_eq!(bytes(&request(&stream)).len(), 640 * 480 * 2);
        source.Shutdown().unwrap();
    }
}

/// Windows' own, with a counter and faults.
#[implement(IMFVideoSampleAllocator)]
struct Allocator {
    real: IMFVideoSampleAllocator,
    allocated: Arc<AtomicUsize>,
    is_broken: bool,
}

impl IMFVideoSampleAllocator_Impl for Allocator_Impl {
    fn SetDirectXManager(&self, manager: Ref<IUnknown>) -> Result<()> {
        // Like a graphics card that cannot do the format.
        if manager.is_null() {
            Ok(())
        } else {
            Err(E_FAIL.into())
        }
    }
    fn UninitializeSampleAllocator(&self) -> Result<()> {
        unsafe { self.real.UninitializeSampleAllocator() }
    }
    fn InitializeSampleAllocator(&self, count: u32, kind: Ref<IMFMediaType>) -> Result<()> {
        unsafe { self.real.InitializeSampleAllocator(count, kind.as_ref()) }
    }
    fn AllocateSample(&self) -> Result<IMFSample> {
        if self.is_broken {
            return Err(E_FAIL.into());
        }
        let sample = unsafe { self.real.AllocateSample()? };
        self.allocated.fetch_add(1, Ordering::Relaxed);
        Ok(sample)
    }
}

/// A source that was given an allocator before the start, and how many samples came from it.
fn camera_with_allocator(is_broken: bool) -> (IMFMediaSourceEx, Arc<AtomicUsize>) {
    let (source, _) = camera();
    let count = Arc::new(AtomicUsize::new(0));
    let api = Api::get().unwrap();
    let allocator: IMFVideoSampleAllocator = Allocator {
        real: api.allocator().unwrap(),
        allocated: count.clone(),
        is_broken,
    }
    .into();
    unsafe {
        let control: IMFSampleAllocatorControl = source.cast().unwrap();
        control.SetDefaultAllocator(0, &allocator).unwrap();
        source.SetD3DManager(&api.attributes().unwrap()).unwrap();
        let result = control.SetDefaultAllocator(1, &allocator);
        assert_eq!(code(result), MF_E_INVALIDSTREAMNUMBER);
    }
    (source, count)
}

#[test]
fn waits_while_the_program_keeps_all_samples_of_the_provided_allocator() {
    let _platform = Platform::new();
    let (source, count) = camera_with_allocator(false);
    let stream = started(&source);
    let mut kept: Vec<_> = (0..10).map(|_| request(&stream)).collect();
    assert_eq!(count.load(Ordering::Relaxed), 10);
    unsafe { stream.RequestSample(None).unwrap() };
    expect_silence(&stream);
    kept.pop();
    let sample = object::<IMFSample>(&expect(&stream, MEMediaSample));
    assert!(is_nv12(&bytes(&sample), BLACK_YUV));
    unsafe { source.Shutdown().unwrap() };
}

#[test]
fn does_without_a_provided_allocator_that_fails() {
    let _platform = Platform::new();
    let (source, count) = camera_with_allocator(true);
    let stream = started(&source);
    assert!(is_nv12(&bytes(&request(&stream)), BLACK_YUV));
    assert_eq!(count.load(Ordering::Relaxed), 0);
    unsafe { source.Shutdown().unwrap() };
}

#[test]
fn every_kind_of_buffer_can_be_filled() {
    let _platform = Platform::new();
    for (pixels, subtype) in [
        (Pixels::Nv12, MFVideoFormat_NV12),
        (Pixels::Yuy2, MFVideoFormat_YUY2),
    ] {
        // Neither is a multiple of what rows are usually aligned to.
        let format = Format::new(pixels, 340, 182, 0).unwrap();
        let len = format.len() as u32;
        unsafe {
            let plane = MFCreate2DMediaBuffer(340, 182, subtype.data1, false).unwrap();
            let plain = MFCreateMemoryBuffer(len).unwrap();
            let too_small = MFCreateMemoryBuffer(len - 1).unwrap();
            let mut painter = Painter::default();
            for buffer in [plane, plain] {
                write(&buffer, &mut painter, format, None).unwrap();
                buffer.SetCurrentLength(len).unwrap();
                let sample = MFCreateSample().unwrap();
                sample.AddBuffer(&buffer).unwrap();
                let bytes = bytes(&sample);
                assert_eq!(bytes.len(), len as usize);
                let [y, u, v] = BLACK_YUV;
                match pixels {
                    Pixels::Nv12 => assert!(is_nv12(&bytes, BLACK_YUV)),
                    _ => assert!(bytes.as_chunks().0.iter().all(|p| *p == [y, u, y, v])),
                }
            }
            let result = write(&too_small, &mut painter, format, None);
            assert_eq!(code(result), MF_E_BUFFERTOOSMALL);
        }
    }
}

#[test]
fn nothing_works_after_the_shutdown() {
    let _platform = Platform::new();
    let activate = activate(opener(&Place::default()));
    let source = ready(&activate);
    let stream = started(&source);
    unsafe {
        let presentation = source.CreatePresentationDescriptor().unwrap();
        stream.RequestSample(None).unwrap();
        source.Shutdown().unwrap();
        source.Shutdown().unwrap();
        activate.ShutdownObject().unwrap();
        let position = PROPVARIANT::default();
        let allocation: IMFSampleAllocatorControl = source.cast().unwrap();
        for result in [
            source.GetCharacteristics().map(drop),
            source.CreatePresentationDescriptor().map(drop),
            source.GetSourceAttributes().map(drop),
            source.GetStreamAttributes(0).map(drop),
            source.Start(&presentation, std::ptr::null(), &position),
            source.Stop(),
            source.Pause(),
            source.SetD3DManager(None),
            source.GetEvent(MF_EVENT_FLAG_NO_WAIT).map(drop),
            allocation.SetDefaultAllocator(0, None),
            stream.GetEvent(MF_EVENT_FLAG_NO_WAIT).map(drop),
            stream.GetMediaSource().map(drop),
            stream.GetStreamDescriptor().map(drop),
            stream.RequestSample(None),
            stream.GetStreamState().map(drop),
            stream.SetStreamState(MF_STREAM_STATE_RUNNING),
        ] {
            assert_eq!(code(result), MF_E_SHUTDOWN);
        }

        // The next one is new, also if the program shut the last one down itself.
        let second: IMFMediaSourceEx = activate.ActivateObject().unwrap();
        assert_ne!(second, source);
        second.Shutdown().unwrap();
        let third: IMFMediaSourceEx = activate.ActivateObject().unwrap();
        assert_ne!(third, second);
        // A detached one goes on.
        activate.DetachObject().unwrap();
        activate.ShutdownObject().unwrap();
        started(&third);
        third.Shutdown().unwrap();
    }
}

#[test]
fn nothing_is_left_behind() {
    let _platform = Platform::new();
    let (source, _place) = camera();
    let stream = started(&source);
    request(&stream);
    assert_eq!(DllCanUnloadNow(), S_FALSE);
    // Without a shutdown: the source ends its thread itself, and the stream alone is harmless.
    drop(source);
    assert_eq!(code(unsafe { stream.GetMediaSource() }), MF_E_SHUTDOWN);
    assert_eq!(DllCanUnloadNow(), S_FALSE);
    drop(stream);
    // Media Foundation may let go of the last event a moment later.
    let started = Instant::now();
    while DllCanUnloadNow() != S_OK {
        assert!(started.elapsed() < SECONDS);
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn unknown_interfaces_are_refused() {
    let _platform = Platform::new();
    let mut to = std::ptr::dangling_mut();
    let class = GUID::from_u128(MF_CLASS_ID);
    let result = unsafe { DllGetClassObject(&class, &IMFSample::IID, &mut to) };
    assert_eq!(result, windows::Win32::Foundation::E_NOINTERFACE);
    assert!(to.is_null());
    let (source, _place) = camera();
    assert!(source.cast::<IMFMediaSource>().is_ok());
    assert!(source.cast::<IMFMediaEventGenerator>().is_ok());
    assert!(source.cast::<IMFSample>().is_err());
}
