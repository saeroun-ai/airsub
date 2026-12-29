//! Pictures from a real camera, through AVFoundation.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail, ensure};
use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, ProtocolObject};
use objc2::{AllocAnyThread, DefinedClass, define_class, msg_send};
use objc2_av_foundation::{
    AVAuthorizationStatus, AVCaptureConnection, AVCaptureDevice, AVCaptureDeviceInput,
    AVCaptureOutput, AVCaptureSession, AVCaptureVideoDataOutput,
    AVCaptureVideoDataOutputSampleBufferDelegate, AVFrameRateRange, AVMediaType, AVMediaTypeVideo,
};
use objc2_core_foundation::CFRetained;
use objc2_core_media::{CMSampleBuffer, CMTime, CMVideoFormatDescriptionGetDimensions};
use objc2_core_video::{
    CVPixelBuffer, kCVPixelBufferPixelFormatTypeKey, kCVPixelFormatType_32BGRA,
};
use objc2_foundation::{NSDictionary, NSNumber, NSObject, NSObjectProtocol, NSString};

use super::select::{Device, Mode, best_mode, choose};
use super::shared::{CAMERA_NAME, DEVICE_ID};

/// `kIOAudioDeviceTransportTypeVirtual`
const VIRTUAL: i32 = i32::from_be_bytes(*b"virt");

fn video() -> Result<&'static AVMediaType> {
    // SAFETY: a constant of the system.
    unsafe { AVMediaTypeVideo }.context("this version of macOS has no video capture")
}

/// All cameras, also the ones of other programs and our own.
fn devices() -> Result<Vec<(Device, Retained<AVCaptureDevice>)>> {
    // The newer AVCaptureDeviceDiscoverySession needs a list of the kinds of cameras, whose names depend on the version
    // of macOS.
    // SAFETY: the media type is one of the two that are allowed.
    #[allow(deprecated)]
    let devices = unsafe { AVCaptureDevice::devicesWithMediaType(video()?) };
    let describe = |device: Retained<AVCaptureDevice>| {
        // SAFETY: no requirements.
        let (id, name, transport) = unsafe {
            (
                device.uniqueID().to_string(),
                device.localizedName().to_string(),
                device.transportType(),
            )
        };
        let info = Device {
            is_ours: id.eq_ignore_ascii_case(DEVICE_ID) || name == CAMERA_NAME,
            is_virtual: transport == VIRTUAL,
            id,
            name,
        };
        (info, device)
    };
    Ok(devices.iter().map(describe).collect())
}

pub fn list() -> Result<Vec<String>> {
    Ok(devices()?
        .into_iter()
        .filter(|(device, _)| !device.is_ours)
        .map(|(device, _)| format!("{}  {}", device.id, device.name))
        .collect())
}

/// Asks the user for the permission to use cameras, if nobody has yet. False if `stop` became true in the meantime.
pub fn authorize(stop: &AtomicBool) -> Result<bool> {
    const DENIED: &str = "no permission to use the camera: allow it for the program that starts airsub (such as \
                          Terminal) in System Settings > Privacy & Security > Camera, then start airsub again";
    let video = video()?;
    // SAFETY: the media type is one of the two that are allowed.
    match unsafe { AVCaptureDevice::authorizationStatusForMediaType(video) } {
        AVAuthorizationStatus::Authorized => return Ok(true),
        AVAuthorizationStatus::NotDetermined => {}
        AVAuthorizationStatus::Restricted => {
            bail!("this Mac is managed and does not allow the use of cameras")
        }
        _ => bail!(DENIED),
    }
    log::info!("waiting for the permission to use the camera: see the question on the screen");
    let (sender, answer) = channel();
    let handler = RcBlock::new(move |is_granted: Bool| {
        let _ = sender.send(is_granted.as_bool());
    });
    // SAFETY: as above. The system copies the block.
    unsafe { AVCaptureDevice::requestAccessForMediaType_completionHandler(video, &handler) };
    drop(handler);
    while !stop.load(Ordering::Relaxed) {
        match answer.recv_timeout(Duration::from_millis(100)) {
            Ok(true) => return Ok(true),
            Ok(false) | Err(RecvTimeoutError::Disconnected) => bail!(DENIED),
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
    Ok(false)
}

/// The latest picture, until someone takes it.
#[derive(Default)]
struct Slot {
    picture: Mutex<Option<Received>>,
    arrived: Condvar,
}

struct Received(CFRetained<CVPixelBuffer>);

// SAFETY: pixel buffers may be used and released on any thread. This one is only read.
unsafe impl Send for Received {}

define_class!(
    // SAFETY: NSObject has no requirements for subclasses, and Receiver does not implement Drop.
    #[unsafe(super(NSObject))]
    #[name = "AirsubCameraReceiver"]
    #[ivars = Arc<Slot>]
    struct Receiver;

    unsafe impl NSObjectProtocol for Receiver {}

    unsafe impl AVCaptureVideoDataOutputSampleBufferDelegate for Receiver {
        #[unsafe(method(captureOutput:didOutputSampleBuffer:fromConnection:))]
        fn received(&self, _: &AVCaptureOutput, sample: &CMSampleBuffer, _: &AVCaptureConnection) {
            // SAFETY: no requirements.
            let Some(picture) = (unsafe { sample.image_buffer() }) else {
                return;
            };
            let slot = self.ivars();
            let older = slot
                .picture
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .replace(Received(picture));
            slot.arrived.notify_one();
            drop(older);
        }
    }
);

impl Receiver {
    fn new(slot: Arc<Slot>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(slot);
        // SAFETY: the initializer of NSObject.
        unsafe { msg_send![super(this), init] }
    }
}

/// Stops the camera when dropped.
pub struct Capture {
    session: Retained<AVCaptureSession>,
    output: Retained<AVCaptureVideoDataOutput>,
    device: Retained<AVCaptureDevice>,
    slot: Arc<Slot>,
    /// The output refers to it, but does not keep it.
    _receiver: Retained<Receiver>,
    _queue: DispatchRetained<DispatchQueue>,
    pub name: String,
}

/// A camera that is found, but not on yet.
pub struct Found {
    device: Retained<AVCaptureDevice>,
    name: String,
}

pub fn find(wanted: &str) -> Result<Found> {
    // SAFETY: the media type is one of the two that are allowed.
    let default = unsafe { AVCaptureDevice::defaultDeviceWithMediaType(video()?) };
    // SAFETY: no requirements.
    let default = default.map(|device| unsafe { device.uniqueID() }.to_string());
    let (infos, mut devices): (Vec<_>, Vec<_>) = devices()?.into_iter().unzip();
    let i = choose(&infos, default.as_deref(), wanted).map_err(anyhow::Error::msg)?;
    Ok(Found {
        device: devices.swap_remove(i),
        name: infos[i].name.clone(),
    })
}

impl Found {
    pub fn start(self, width: u32, height: u32, fps: u32) -> Result<Capture> {
        let Self { device, name } = self;
        // SAFETY: the calls below are in the order that AVFoundation documents, and what it would throw exceptions for is
        // checked before.
        unsafe {
            let input = AVCaptureDeviceInput::deviceInputWithDevice_error(&device)
                .map_err(|e| anyhow!("cannot open the camera \"{name}\": {e}"))?;
            let session = AVCaptureSession::new();
            let output = AVCaptureVideoDataOutput::new();
            let slot = Arc::new(Slot::default());
            let receiver = Receiver::new(slot.clone());
            let queue = DispatchQueue::new("airsub.camera.capture", None);

            session.beginConfiguration();
            let is_possible = session.canAddInput(&input) && session.canAddOutput(&output);
            if is_possible {
                session.addInput(&input);
                session.addOutput(&output);
                output.setVideoSettings(Some(&bgra()));
                output.setAlwaysDiscardsLateVideoFrames(true);
                output.setSampleBufferDelegate_queue(
                    Some(ProtocolObject::from_ref(&*receiver)),
                    Some(&queue),
                );
            }
            // Without a mode of its own choice, the camera still works, in the one that the system picks. The session
            // replaces the mode when it starts, unless the lock is held.
            let is_locked = is_possible && device.lockForConfiguration().is_ok();
            if is_locked {
                set_mode(&device, width, height, fps);
            }
            session.commitConfiguration();
            let capture = Capture {
                session,
                output,
                device,
                slot,
                _receiver: receiver,
                _queue: queue,
                name,
            };
            if is_possible {
                capture.session.startRunning();
            }
            if is_locked {
                capture.device.unlockForConfiguration();
            }
            ensure!(
                is_possible && capture.session.isRunning(),
                "the camera \"{}\" does not start: is it in use by another program?",
                capture.name
            );
            Ok(capture)
        }
    }
}

fn bgra() -> Retained<NSDictionary<NSString, AnyObject>> {
    // SAFETY: a constant of the system.
    let key: &NSString = unsafe { kCVPixelBufferPixelFormatTypeKey }.as_ref();
    let format = NSNumber::new_u32(kCVPixelFormatType_32BGRA);
    let format: &AnyObject = &format;
    NSDictionary::from_slices(&[key], &[format])
}

/// # Safety
///
/// The device must be locked for configuration.
unsafe fn set_mode(device: &AVCaptureDevice, width: u32, height: u32, fps: u32) {
    let fps = f64::from(fps.max(1));
    // SAFETY: up to the caller. The format and the durations are ones that the device offers.
    unsafe {
        let formats = device.formats();
        let modes: Vec<_> = formats
            .iter()
            .map(|format| {
                let size = CMVideoFormatDescriptionGetDimensions(&format.formatDescription());
                let ranges = format.videoSupportedFrameRateRanges();
                Mode {
                    width: size.width.max(0) as usize,
                    height: size.height.max(0) as usize,
                    max_fps: ranges.iter().map(|r| r.maxFrameRate()).fold(0.0, f64::max),
                }
            })
            .collect();
        let Some(i) = best_mode(&modes, width as usize, height as usize, fps) else {
            return;
        };
        let format = formats.objectAtIndex(i);
        let ranges = format.videoSupportedFrameRateRanges();
        let distance = |r: &AVFrameRateRange| {
            (r.minFrameRate() - fps)
                .max(fps - r.maxFrameRate())
                .max(0.0)
        };
        let range = ranges
            .iter()
            .min_by(|a, b| distance(a).total_cmp(&distance(b)));
        device.setActiveFormat(&format);
        if let Some(range) = range {
            // Anything outside of the range throws an exception, even 30 if the camera says 30.00003.
            let duration = if fps >= range.maxFrameRate() {
                range.minFrameDuration()
            } else if fps <= range.minFrameRate() {
                range.maxFrameDuration()
            } else {
                CMTime::new(1_000, (fps * 1_000.0) as i32)
            };
            device.setActiveVideoMinFrameDuration(duration);
            device.setActiveVideoMaxFrameDuration(duration);
        }
        log::debug!("camera mode: {:?}", modes[i]);
    }
}

impl Capture {
    /// The latest picture that nobody has taken yet; `None` if none comes in this time.
    pub fn next(&self, timeout: Duration) -> Option<CFRetained<CVPixelBuffer>> {
        let picture = self
            .slot
            .picture
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let (mut picture, _) = self
            .slot
            .arrived
            .wait_timeout_while(picture, timeout, |p| p.is_none())
            .unwrap_or_else(PoisonError::into_inner);
        picture.take().map(|p| p.0)
    }

    /// False if it was unplugged or failed.
    pub fn is_alive(&self) -> bool {
        // SAFETY: no requirements.
        unsafe { self.device.isConnected() && self.session.isRunning() }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        // SAFETY: no requirements.
        unsafe {
            self.output.setSampleBufferDelegate_queue(None, None);
            self.session.stopRunning();
        }
    }
}
