//! Windows: Media Foundation reads the physical camera, and shared memory takes the pictures to "AirSub Camera", which
//! users install separately: a Media Foundation source for the virtual cameras of Windows 11, or a DirectShow filter. See
//! `native/windows` and `docs/camera-windows.md`.

mod bridge;
mod capture;
mod fit;
mod pacer;
mod protocol;
mod publisher;
mod select;
mod server;
mod virtual_camera;

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CLASSES_ROOT, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY,
    REG_SAM_FLAGS, RRF_RT_REG_SZ, RegCloseKey, RegGetValueW, RegOpenKeyExW,
};
use windows::core::{GUID, HSTRING, w};

use super::test_frame;
use crate::config::CameraConfig;
use bridge::MF_CLASS_ID;
use capture::{Capture, Session};
use fit::Fitter;
use pacer::Pacer;
use protocol::{CLASS_ID, Shape};
use publisher::{Publisher, Turn};
use select::{Output, System};
use server::Server;
use virtual_camera::VirtualCamera;

/// Cameras take their time to start, but not longer than this.
const START_LIMIT: Duration = Duration::from_secs(15);
/// A camera that was running and sends nothing for this long is broken.
const GAP_LIMIT: Duration = Duration::from_secs(5);
/// How often to look at `stop`.
const TICK: Duration = Duration::from_millis(50);

pub(super) fn list() -> Result<Vec<String>> {
    Ok(select::lines(&Session::new()?.devices()?))
}

/// Where the pictures go.
trait Sink {
    /// Has `draw` fill a picture, given with the length of its rows in bytes, and shows it if that succeeds.
    fn publish(&mut self, draw: &mut dyn FnMut(&mut [u8], usize) -> Result<()>) -> Result<()>;

    /// Whether somebody waits for a first picture, so that the next one should not take long.
    fn is_awaited(&self) -> bool;
}

impl Sink for Publisher {
    fn publish(&mut self, draw: &mut dyn FnMut(&mut [u8], usize) -> Result<()>) -> Result<()> {
        self.publish(draw)
    }

    /// Unknown: the filter does not make itself known.
    fn is_awaited(&self) -> bool {
        false
    }
}

impl Sink for Server {
    fn publish(&mut self, draw: &mut dyn FnMut(&mut [u8], usize) -> Result<()>) -> Result<()> {
        self.publish(draw)
    }

    fn is_awaited(&self) -> bool {
        self.is_awaited()
    }
}

/// Everything that can go wrong with airsub's own camera does so before the physical one is touched.
pub(super) fn run(
    config: &CameraConfig,
    stop: &AtomicBool,
    compose: &mut dyn FnMut(&mut [u8], usize),
) -> Result<()> {
    let (output, warning) = select::output(&config.output, system())?;
    let shape = Shape::new(config.width, config.height, config.fps)
        .context("camera.width, camera.height or camera.fps is out of range")?;
    if let Some(warning) = warning {
        log::warn!("{warning}");
    }
    let _turn = Turn::take(stop)?;
    match output {
        Output::DirectShow => {
            let mut publisher = Publisher::new(shape, stop)?;
            stream(config, shape, stop, &mut publisher, compose)
        }
        Output::MediaFoundation => {
            // Dropped in the opposite order. The pipe is first, because Windows may load the source at once.
            let session = Session::new()?;
            let mut server = Server::new(shape)?;
            let _camera = VirtualCamera::start(&session, server.endpoint())?;
            stream(config, shape, stop, &mut server, compose)
        }
    }
}

fn stream(
    config: &CameraConfig,
    shape: Shape,
    stop: &AtomicBool,
    sink: &mut dyn Sink,
    compose: &mut dyn FnMut(&mut [u8], usize),
) -> Result<()> {
    let interval = Duration::from_secs(1) / shape.fps;
    if config.device.trim() == CameraConfig::TEST_DEVICE {
        run_test(shape, interval, stop, sink, compose)
    } else {
        run_camera(&config.device, shape, interval, stop, sink, compose)
    }
}

fn run_test(
    shape: Shape,
    interval: Duration,
    stop: &AtomicBool,
    sink: &mut dyn Sink,
    compose: &mut dyn FnMut(&mut [u8], usize),
) -> Result<()> {
    let mut next = Instant::now();
    for i in 0.. {
        loop {
            if stop.load(Ordering::Relaxed) {
                return Ok(());
            }
            let left = next.saturating_duration_since(Instant::now());
            if left.is_zero() || sink.is_awaited() {
                break;
            }
            std::thread::sleep(left.min(TICK));
        }
        sink.publish(&mut |pixels, stride| {
            test_frame(pixels, stride, shape.width, shape.height, i);
            compose(pixels, stride);
            Ok(())
        })?;
        // After a pause, for example because the computer slept, it does not catch up.
        next = (next + interval).max(Instant::now());
    }
    Ok(())
}

fn run_camera(
    device: &str,
    shape: Shape,
    interval: Duration,
    stop: &AtomicBool,
    sink: &mut dyn Sink,
    compose: &mut dyn FnMut(&mut [u8], usize),
) -> Result<()> {
    // Declared first and thus closed last: `picture` belongs to Media Foundation.
    let _session = Session::new()?;
    let capture = Capture::start(device, shape)?;
    // The subtitles move on even if the camera is slow, as many are in the dark.
    let repeat = (interval * 2).max(Duration::from_millis(100));
    let mut pacer = Pacer::new(interval);
    let mut fitter = Fitter::default();
    let mut picture = None;
    let mut arrived = Instant::now();
    let mut published = arrived;
    while !stop.load(Ordering::Relaxed) {
        let next = capture.next(TICK)?;
        let now = Instant::now();
        if next.is_some() {
            picture = next;
            arrived = now;
            if !pacer.is_due(now) && !sink.is_awaited() {
                continue;
            }
        } else {
            let limit = if picture.is_some() {
                GAP_LIMIT
            } else {
                START_LIMIT
            };
            if now - arrived > limit {
                bail!("the camera sends no pictures");
            }
            if now - published < repeat && !sink.is_awaited() {
                continue;
            }
        }
        let Some(picture) = &picture else {
            continue;
        };
        sink.publish(&mut |pixels, stride| {
            let (width, height) = (shape.width as usize, shape.height as usize);
            picture.read(|source| fitter.fit(source, pixels, stride, width, height))?;
            compose(pixels, stride);
            Ok(())
        })?;
        published = now;
    }
    Ok(())
}

fn system() -> System {
    let server = |class| format!(r"CLSID\{{{:?}}}\InprocServer32", GUID::from_u128(class));
    let filter = server(CLASS_ID);
    // The Camera Frame Server is a 64-bit program, and does not see what is registered for one user only.
    let source = format!(r"SOFTWARE\Classes\{}", server(MF_CLASS_ID));
    System {
        build: build().unwrap_or(0),
        has_source: has_key(HKEY_LOCAL_MACHINE, &source, KEY_WOW64_64KEY),
        // For 64-bit or for 32-bit programs.
        has_filter: has_key(HKEY_CLASSES_ROOT, &filter, KEY_WOW64_64KEY)
            || has_key(HKEY_CLASSES_ROOT, &filter, KEY_WOW64_32KEY),
    }
}

fn has_key(root: HKEY, key: &str, view: REG_SAM_FLAGS) -> bool {
    let mut handle = HKEY::default();
    // SAFETY: the pointers are to locals, and the key is closed.
    unsafe {
        let key = HSTRING::from(key);
        if RegOpenKeyExW(root, &key, None, KEY_READ | view, &mut handle) != ERROR_SUCCESS {
            return false;
        }
        let _ = RegCloseKey(handle);
        true
    }
}

/// Of Windows. The functions that are made for this tell programs without a manifest about an older one.
fn build() -> Option<u32> {
    let mut text = [0u16; 16];
    let mut len = size_of_val(&text) as u32;
    // SAFETY: the pointers are to locals, and the length is that of the buffer.
    unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion"),
            w!("CurrentBuildNumber"),
            RRF_RT_REG_SZ,
            None,
            Some(text.as_mut_ptr().cast()),
            Some(&mut len),
        )
        .ok()
        .ok()?;
    }
    let text = text.split(|&unit| unit == 0).next()?;
    String::from_utf16(text).ok()?.trim().parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::NAME;

    #[test]
    fn the_filter_has_the_name_that_airsub_announces() {
        assert_eq!(protocol::NAME, NAME);
    }

    #[test]
    fn other_outputs_are_refused_before_anything_is_opened() {
        for output in ["pipewire", "/dev/video0", "OBS Virtual Camera", ""] {
            let config = CameraConfig {
                device: CameraConfig::TEST_DEVICE.into(),
                output: output.into(),
                ..CameraConfig::default()
            };
            let stop = AtomicBool::new(true);
            let error = run(&config, &stop, &mut |_, _| panic!()).unwrap_err();
            assert!(error.to_string().contains("camera.output"), "{error}");
        }
    }

    #[test]
    fn windows_tells_its_build() {
        assert!(build().unwrap() >= 7600);
    }

    #[test]
    fn nothing_is_composed_for_nobody() {
        let shape = Shape::new(320, 180, 50).unwrap();
        let stop = AtomicBool::new(false);
        let mut server = Server::new(shape).unwrap();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(200));
                stop.store(true, Ordering::Relaxed);
            });
            let interval = Duration::from_millis(20);
            let mut compose = |_: &mut [u8], _: usize| panic!("nobody is there");
            run_test(shape, interval, &stop, &mut server, &mut compose).unwrap();
        });
    }

    /// Without the registration, which other programs need but the pictures do not.
    #[test]
    fn test_pictures_are_composed_at_the_wanted_rate_until_the_stop() {
        let shape = Shape::new(320, 180, 50).unwrap();
        let stop = AtomicBool::new(false);
        let mut publisher = Publisher::new(shape, &stop).unwrap();
        let interval = Duration::from_millis(20);
        let started = Instant::now();
        let mut count = 0;
        let mut compose = |pixels: &mut [u8], stride: usize| {
            assert_eq!((pixels.len(), stride), (320 * 180 * 4, 320 * 4));
            assert!(pixels.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
            count += 1;
            stop.store(count == 25, Ordering::Relaxed);
        };
        run_test(shape, interval, &stop, &mut publisher, &mut compose).unwrap();
        assert_eq!(count, 25);
        assert!(started.elapsed() >= interval * 24);
    }
}
