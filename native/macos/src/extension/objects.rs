//! The Objective-C objects that CoreMediaIO asks about the camera.

use std::ptr::{self, NonNull};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, PoisonError};

use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AllocAnyThread, DefinedClass, Message, define_class, msg_send};
use objc2_core_foundation::{CFDictionary, CFRetained};
use objc2_core_media::{
    CMFormatDescription, CMTime, CMVideoFormatDescription, CMVideoFormatDescriptionCreate,
};
use objc2_core_media_io::{
    CMIOExtensionClient, CMIOExtensionDevice, CMIOExtensionDeviceProperties,
    CMIOExtensionDeviceSource, CMIOExtensionProperty, CMIOExtensionPropertyDeviceModel,
    CMIOExtensionPropertyDeviceTransportType, CMIOExtensionPropertyProviderManufacturer,
    CMIOExtensionPropertyStreamActiveFormatIndex, CMIOExtensionPropertyStreamFrameDuration,
    CMIOExtensionPropertyStreamSinkBufferQueueSize,
    CMIOExtensionPropertyStreamSinkBuffersRequiredForStartup, CMIOExtensionProvider,
    CMIOExtensionProviderProperties, CMIOExtensionProviderSource, CMIOExtensionStream,
    CMIOExtensionStreamClockType, CMIOExtensionStreamDirection, CMIOExtensionStreamFormat,
    CMIOExtensionStreamProperties, CMIOExtensionStreamSource,
};
use objc2_core_video::kCVPixelFormatType_32BGRA;
use objc2_foundation::{
    NSArray, NSDictionary, NSError, NSNumber, NSPOSIXErrorDomain, NSSet, NSString, NSUUID,
};

use crate::camera::{Camera, SIZES};
use crate::shared::{CAMERA_NAME, DEVICE_ID, SINK_NAME};

const SOURCE_ID: &str = "0D6B4B52-4C4B-4E0B-8B7E-54B1C6A9E211";
const SINK_ID: &str = "C2F5D7A8-91E3-4F6A-A0C4-3E8D5B7F9022";
const MAKER: &str = "AirSub";
/// `kIOAudioDeviceTransportTypeVirtual`
const VIRTUAL: u32 = u32::from_be_bytes(*b"virt");
/// Slowest, fastest and default rate in pictures per second.
const RATES: (i32, i32, i32) = (15, 60, 30);

/// Owns everything: the system's objects refer to their sources, but do not keep them.
pub struct Service {
    provider: Retained<CMIOExtensionProvider>,
    _device: Retained<CMIOExtensionDevice>,
    _provider_source: Retained<ProviderSource>,
    _device_source: Retained<DeviceSource>,
    _streams: [Retained<StreamSource>; 2],
}

impl Service {
    pub fn new() -> Result<Self, String> {
        let camera = Camera::new();
        let provider_source = ProviderSource::new();
        let device_source = DeviceSource::new();
        // SAFETY: the sources stay in the result, which lives as long as the process. The queue is serial.
        unsafe {
            let provider = CMIOExtensionProvider::providerWithSource_clientQueue(
                ProtocolObject::from_ref(&*provider_source),
                Some(&camera.queue),
            );
            let device =
                CMIOExtensionDevice::deviceWithLocalizedName_deviceID_legacyDeviceID_source(
                    &NSString::from_str(CAMERA_NAME),
                    &*uuid(DEVICE_ID)?,
                    None,
                    ProtocolObject::from_ref(&*device_source),
                );
            let stream = |is_sink: bool| {
                let (name, id, direction) = match is_sink {
                    false => (CAMERA_NAME, SOURCE_ID, CMIOExtensionStreamDirection::Source),
                    true => (SINK_NAME, SINK_ID, CMIOExtensionStreamDirection::Sink),
                };
                let source = StreamSource::new(camera.clone(), is_sink)?;
                let stream = CMIOExtensionStream::streamWithLocalizedName_streamID_direction_clockType_source(
                    &NSString::from_str(name),
                    &*uuid(id)?,
                    direction,
                    CMIOExtensionStreamClockType::HostTime,
                    ProtocolObject::from_ref(&*source),
                );
                device
                    .addStream_error(&stream)
                    .map_err(|e| format!("cannot add the stream {name}: {e}"))?;
                Ok::<_, String>((source, stream))
            };
            let (source, source_stream) = stream(false)?;
            let (sink, sink_stream) = stream(true)?;
            camera.set_streams(source_stream, sink_stream);
            provider
                .addDevice_error(&device)
                .map_err(|e| format!("cannot add the camera: {e}"))?;
            Ok(Self {
                provider,
                _device: device,
                _provider_source: provider_source,
                _device_source: device_source,
                _streams: [source, sink],
            })
        }
    }

    pub fn provider(&self) -> &CMIOExtensionProvider {
        &self.provider
    }
}

fn uuid(text: &str) -> Result<Retained<NSUUID>, String> {
    NSUUID::initWithUUIDString(NSUUID::alloc(), &NSString::from_str(text))
        .ok_or_else(|| format!("{text} is not a UUID"))
}

/// Where Objective-C methods put their error, unless it is null.
type ErrorOut = *mut *mut NSError;

/// The result of a method, the way Objective-C wants it.
///
/// # Safety
///
/// `out` must be null or valid for writing.
unsafe fn report(result: Result<(), Retained<NSError>>, out: ErrorOut) -> bool {
    match result {
        Ok(()) => true,
        Err(error) => {
            if !out.is_null() {
                // SAFETY: up to the caller.
                unsafe { *out = Retained::autorelease_ptr(error) };
            }
            false
        }
    }
}

fn invalid() -> Retained<NSError> {
    const EINVAL: isize = 22;
    // SAFETY: a constant of the system.
    NSError::new(EINVAL, unsafe { NSPOSIXErrorDomain })
}

define_class!(
    // SAFETY: NSObject has no requirements for subclasses, and ProviderSource does not implement Drop.
    #[unsafe(super(NSObject))]
    #[name = "AirsubProviderSource"]
    struct ProviderSource;

    unsafe impl NSObjectProtocol for ProviderSource {}

    #[allow(non_snake_case)]
    unsafe impl CMIOExtensionProviderSource for ProviderSource {
        #[unsafe(method(connectClient:error:))]
        fn connectClient(&self, _: &CMIOExtensionClient, _: ErrorOut) -> bool {
            true
        }

        #[unsafe(method(disconnectClient:))]
        fn disconnectClient(&self, _: &CMIOExtensionClient) {}

        #[unsafe(method_id(availableProperties))]
        fn availableProperties(&self) -> Retained<NSSet<CMIOExtensionProperty>> {
            // SAFETY: a constant of the system.
            NSSet::from_slice(&[unsafe { CMIOExtensionPropertyProviderManufacturer }])
        }

        #[unsafe(method_id(providerPropertiesForProperties:error:))]
        fn providerProperties(
            &self,
            wanted: &NSSet<CMIOExtensionProperty>,
            _: ErrorOut,
        ) -> Retained<CMIOExtensionProviderProperties> {
            // SAFETY: the value has the documented type.
            unsafe {
                let properties = CMIOExtensionProviderProperties::new();
                if wanted.containsObject(CMIOExtensionPropertyProviderManufacturer) {
                    properties.setManufacturer(Some(&NSString::from_str(MAKER)));
                }
                properties
            }
        }

        #[unsafe(method(setProviderProperties:error:))]
        fn setProviderProperties(&self, _: &CMIOExtensionProviderProperties, _: ErrorOut) -> bool {
            // All of them are read-only.
            true
        }
    }
);

impl ProviderSource {
    fn new() -> Retained<Self> {
        let this = Self::alloc().set_ivars(());
        // SAFETY: the initializer of NSObject.
        unsafe { msg_send![super(this), init] }
    }
}

define_class!(
    // SAFETY: NSObject has no requirements for subclasses, and DeviceSource does not implement Drop.
    #[unsafe(super(NSObject))]
    #[name = "AirsubDeviceSource"]
    struct DeviceSource;

    unsafe impl NSObjectProtocol for DeviceSource {}

    #[allow(non_snake_case)]
    unsafe impl CMIOExtensionDeviceSource for DeviceSource {
        #[unsafe(method_id(availableProperties))]
        fn availableProperties(&self) -> Retained<NSSet<CMIOExtensionProperty>> {
            // SAFETY: constants of the system.
            NSSet::from_slice(&unsafe {
                [
                    CMIOExtensionPropertyDeviceTransportType,
                    CMIOExtensionPropertyDeviceModel,
                ]
            })
        }

        #[unsafe(method_id(devicePropertiesForProperties:error:))]
        fn deviceProperties(
            &self,
            wanted: &NSSet<CMIOExtensionProperty>,
            _: ErrorOut,
        ) -> Retained<CMIOExtensionDeviceProperties> {
            // SAFETY: the values have the documented types.
            unsafe {
                let properties = CMIOExtensionDeviceProperties::new();
                if wanted.containsObject(CMIOExtensionPropertyDeviceTransportType) {
                    properties.setTransportType(Some(&NSNumber::new_u32(VIRTUAL)));
                }
                if wanted.containsObject(CMIOExtensionPropertyDeviceModel) {
                    properties.setModel(Some(&NSString::from_str(CAMERA_NAME)));
                }
                properties
            }
        }

        #[unsafe(method(setDeviceProperties:error:))]
        fn setDeviceProperties(&self, _: &CMIOExtensionDeviceProperties, _: ErrorOut) -> bool {
            // All of them are read-only.
            true
        }
    }
);

impl DeviceSource {
    fn new() -> Retained<Self> {
        let this = Self::alloc().set_ivars(());
        // SAFETY: the initializer of NSObject.
        unsafe { msg_send![super(this), init] }
    }
}

struct Stream {
    camera: Arc<Camera>,
    is_sink: bool,
    formats: Retained<NSArray<CMIOExtensionStreamFormat>>,
    /// The sink's own choice; the one of the source is in [`Camera::size`].
    sink_size: Mutex<usize>,
    frame_duration: Mutex<CMTime>,
    /// The last program that asked to send.
    client: Mutex<Option<Retained<CMIOExtensionClient>>>,
}

define_class!(
    // SAFETY: NSObject has no requirements for subclasses, and StreamSource does not implement Drop.
    #[unsafe(super(NSObject))]
    #[name = "AirsubStreamSource"]
    #[ivars = Stream]
    struct StreamSource;

    unsafe impl NSObjectProtocol for StreamSource {}

    #[allow(non_snake_case)]
    unsafe impl CMIOExtensionStreamSource for StreamSource {
        #[unsafe(method_id(formats))]
        fn formats(&self) -> Retained<NSArray<CMIOExtensionStreamFormat>> {
            self.ivars().formats.clone()
        }

        #[unsafe(method_id(availableProperties))]
        fn availableProperties(&self) -> Retained<NSSet<CMIOExtensionProperty>> {
            // SAFETY: constants of the system.
            let all = unsafe {
                [
                    CMIOExtensionPropertyStreamActiveFormatIndex,
                    CMIOExtensionPropertyStreamFrameDuration,
                    CMIOExtensionPropertyStreamSinkBufferQueueSize,
                    CMIOExtensionPropertyStreamSinkBuffersRequiredForStartup,
                ]
            };
            let count = if self.ivars().is_sink { 4 } else { 2 };
            NSSet::from_slice(&all[..count])
        }

        #[unsafe(method_id(streamPropertiesForProperties:error:))]
        fn streamProperties(
            &self,
            wanted: &NSSet<CMIOExtensionProperty>,
            _: ErrorOut,
        ) -> Retained<CMIOExtensionStreamProperties> {
            // SAFETY: the values have the documented types.
            unsafe {
                let properties = CMIOExtensionStreamProperties::new();
                if wanted.containsObject(CMIOExtensionPropertyStreamActiveFormatIndex) {
                    let index = NSNumber::new_usize(self.size());
                    properties.setActiveFormatIndex(Some(&index));
                }
                if wanted.containsObject(CMIOExtensionPropertyStreamFrameDuration)
                    && let Some(duration) = lock(&self.ivars().frame_duration).as_dictionary(None)
                {
                    // The same type under two names.
                    let duration: *const CFDictionary = &*duration;
                    properties.setFrameDuration(Some(&*duration.cast::<NSDictionary>()));
                }
                // Pictures wait nowhere: the next one is better than one that is late.
                let one = NSNumber::new_i32(1);
                if wanted.containsObject(CMIOExtensionPropertyStreamSinkBufferQueueSize) {
                    properties.setSinkBufferQueueSize(Some(&one));
                }
                if wanted.containsObject(CMIOExtensionPropertyStreamSinkBuffersRequiredForStartup) {
                    properties.setSinkBuffersRequiredForStartup(Some(&one));
                }
                properties
            }
        }

        #[unsafe(method(setStreamProperties:error:))]
        fn setStreamProperties(
            &self,
            properties: &CMIOExtensionStreamProperties,
            error: ErrorOut,
        ) -> bool {
            // SAFETY: the pointer comes from the caller of the method.
            unsafe { report(self.set(properties), error) }
        }

        #[unsafe(method(authorizedToStartStreamForClient:))]
        fn authorizedToStartStream(&self, client: &CMIOExtensionClient) -> bool {
            self.admit(client)
        }

        #[unsafe(method(startStreamAndReturnError:))]
        fn startStream(&self, error: ErrorOut) -> bool {
            // SAFETY: the pointer comes from the caller of the method.
            unsafe { report(self.start(), error) }
        }

        #[unsafe(method(stopStreamAndReturnError:))]
        fn stopStream(&self, _: ErrorOut) -> bool {
            let ivars = self.ivars();
            match ivars.is_sink {
                false => ivars.camera.unwatch(),
                true => ivars.camera.disconnect(),
            }
            true
        }
    }
);

impl StreamSource {
    fn new(camera: Arc<Camera>, is_sink: bool) -> Result<Retained<Self>, String> {
        let formats: Vec<_> = SIZES.iter().map(|&s| format(s)).collect::<Result<_, _>>()?;
        let this = Self::alloc().set_ivars(Stream {
            camera,
            is_sink,
            formats: NSArray::from_retained_slice(&formats),
            sink_size: Mutex::new(0),
            frame_duration: Mutex::new(period(RATES.2)),
            client: Mutex::new(None),
        });
        // SAFETY: the initializer of NSObject.
        Ok(unsafe { msg_send![super(this), init] })
    }

    fn set(&self, properties: &CMIOExtensionStreamProperties) -> Result<(), Retained<NSError>> {
        // SAFETY: no requirements.
        let (index, duration) =
            unsafe { (properties.activeFormatIndex(), properties.frameDuration()) };
        if let Some(index) = index {
            let index = index.as_usize();
            if index >= SIZES.len() {
                return Err(invalid());
            }
            self.set_size(index);
        }
        if let Some(duration) = duration {
            let duration: *const NSDictionary = &*duration;
            // SAFETY: the same type under two names, and any dictionary is allowed: the result is invalid if it is not a
            // time.
            let (duration, seconds) = unsafe {
                let duration = CMTime::from_dictionary(Some(&*duration.cast::<CFDictionary>()));
                (duration, duration.seconds())
            };
            // NaN for an invalid time.
            if !(seconds > 0.0 && seconds <= 1.0) {
                return Err(invalid());
            }
            *lock(&self.ivars().frame_duration) = duration;
        }
        Ok(())
    }

    fn admit(&self, client: &CMIOExtensionClient) -> bool {
        let ivars = self.ivars();
        if ivars.is_sink {
            if !ivars.camera.accepts(client) {
                return false;
            }
            *lock(&ivars.client) = Some(client.retain());
        }
        true
    }

    fn start(&self) -> Result<(), Retained<NSError>> {
        let ivars = self.ivars();
        if !ivars.is_sink {
            ivars.camera.watch();
            return Ok(());
        }
        let client = lock(&ivars.client).take().ok_or_else(invalid)?;
        ivars.camera.connect(client);
        Ok(())
    }

    fn size(&self) -> usize {
        let ivars = self.ivars();
        match ivars.is_sink {
            false => ivars.camera.size.load(Ordering::Relaxed),
            true => *lock(&ivars.sink_size),
        }
    }

    fn set_size(&self, index: usize) {
        let ivars = self.ivars();
        match ivars.is_sink {
            false => ivars.camera.size.store(index, Ordering::Relaxed),
            true => *lock(&ivars.sink_size) = index,
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn period(rate: i32) -> CMTime {
    // SAFETY: no requirements.
    unsafe { CMTime::new(1, rate) }
}

fn format((width, height): (usize, usize)) -> Result<Retained<CMIOExtensionStreamFormat>, String> {
    let mut description: *const CMVideoFormatDescription = ptr::null();
    // SAFETY: `description` is a valid place for the result.
    let status = unsafe {
        CMVideoFormatDescriptionCreate(
            None,
            kCVPixelFormatType_32BGRA,
            width as i32,
            height as i32,
            None,
            NonNull::from(&mut description),
        )
    };
    let description = NonNull::new(description.cast_mut())
        .filter(|_| status == 0)
        .ok_or_else(|| format!("CMVideoFormatDescriptionCreate failed ({status})"))?;
    // SAFETY: "Create" gives us the ownership.
    let description: CFRetained<CMFormatDescription> = unsafe { CFRetained::from_raw(description) };
    // SAFETY: the longest duration comes first.
    Ok(unsafe {
        CMIOExtensionStreamFormat::streamFormatWithFormatDescription_maxFrameDuration_minFrameDuration_validFrameDurations(
            &description,
            period(RATES.0),
            period(RATES.1),
            None,
        )
    })
}
