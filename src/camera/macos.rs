//! macOS: AVFoundation for the real camera, and a CoreMediaIO camera extension for the virtual one.
//!
//! The extension is a program of its own, in native/macos, that the system runs in a sandbox. It has two streams: other
//! programs see the camera's, and airsub puts its finished pictures into the other one, the sink. Nothing is copied on
//! the way: the pictures are IOSurfaces. See docs/camera-macos.md for how to install it.

mod buffers;
mod capture;
mod select;
mod shared;
mod sink;

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Error, Result, bail, ensure};
use objc2::rc::autoreleasepool;

use crate::config::CameraConfig;
use buffers::Pool;
use select::Pacer;
use shared::Scaler;
use sink::Sink;

const _: () = assert!(matches!(
    (super::NAME.as_bytes(), shared::CAMERA_NAME.as_bytes()),
    (b"AirSub Camera", b"AirSub Camera")
));

/// How soon `stop` is noticed.
const TICK: Duration = Duration::from_millis(50);
/// Some cameras need seconds for the first picture, such as an iPhone.
const PATIENCE: Duration = Duration::from_secs(15);

pub(super) fn list() -> Result<Vec<String>> {
    autoreleasepool(|_| capture::list())
}

pub(super) fn run(
    cfg: &CameraConfig,
    stop: &AtomicBool,
    compose: &mut dyn FnMut(&mut [u8], usize),
) -> Result<()> {
    ensure!(
        cfg.output == "auto",
        "camera.output = \"{}\" does not exist on macOS: use \"auto\"",
        cfg.output
    );
    let is_test = cfg.device == CameraConfig::TEST_DEVICE;
    // Wrong settings and a missing extension show up before the light of the camera goes on.
    let found = match is_test {
        true => None,
        false => Some(autoreleasepool(|_| capture::find(&cfg.device))?),
    };
    // Also without a real camera: macOS shows virtual ones only to programs that have the permission.
    if !autoreleasepool(|_| capture::authorize(stop))? {
        return Ok(());
    }
    let Some(sink) = autoreleasepool(|_| Sink::open(cfg.width, cfg.height, stop))? else {
        return Ok(());
    };
    let pool = Pool::new(cfg.width as usize, cfg.height as usize).map_err(Error::msg)?;
    let mut output = Output {
        sink,
        pool,
        compose,
        stuck_since: None,
    };
    match found {
        None => run_test(cfg, stop, &mut output),
        Some(found) => run_camera(found, cfg, stop, &mut output),
    }
}

struct Output<'a> {
    sink: Sink,
    pool: Pool,
    compose: &'a mut dyn FnMut(&mut [u8], usize),
    stuck_since: Option<Instant>,
}

impl Output<'_> {
    /// Whether a picture that is drawn now would be taken. If not, it is not worth drawing.
    fn is_ready(&mut self) -> Result<bool> {
        if self.sink.has_room() {
            self.stuck_since = None;
            return Ok(true);
        }
        let since = *self.stuck_since.get_or_insert_with(Instant::now);
        if since.elapsed() > Duration::from_secs(5) {
            ensure!(
                self.sink.is_connected(),
                "the virtual camera is gone: was it updated or deactivated?"
            );
            bail!("the virtual camera does not take pictures any more");
        }
        Ok(false)
    }

    /// `draw` fills the whole picture; the subtitles come on top.
    fn show(&mut self, draw: impl FnOnce(&mut [u8], usize) -> bool) -> Result<()> {
        let buffer = match self.pool.buffer() {
            Ok(buffer) => buffer,
            Err(e) => {
                // All of them are still in use by whoever shows the camera.
                log::debug!("skipped a picture: {e}");
                return Ok(());
            }
        };
        let compose = &mut *self.compose;
        // SAFETY: the buffer is fresh from the pool.
        let is_drawn = unsafe {
            buffers::write(&buffer, |pixels, stride| {
                let is_drawn = draw(pixels, stride);
                if is_drawn {
                    compose(pixels, stride);
                }
                is_drawn
            })
        };
        ensure!(
            is_drawn.map_err(Error::msg)?,
            "the camera sends broken pictures"
        );
        let sample = buffers::sample(&buffer, buffers::now()).map_err(Error::msg)?;
        self.sink.send(sample)
    }
}

fn run_test(cfg: &CameraConfig, stop: &AtomicBool, output: &mut Output) -> Result<()> {
    let period = Duration::from_secs(1) / cfg.fps.max(1);
    let start = Instant::now();
    let mut next = start;
    while !stop.load(Ordering::Relaxed) {
        let now = Instant::now();
        if now < next {
            std::thread::sleep((next - now).min(TICK));
            continue;
        }
        // The pattern moves with the time, also if pictures were left out.
        let index = (now - start).as_nanos() / period.as_nanos();
        next = (next + period).max(now);
        autoreleasepool(|_| {
            if output.is_ready()? {
                output.show(|pixels, stride| {
                    super::test_frame(pixels, stride, cfg.width, cfg.height, index as u64);
                    true
                })?;
            }
            anyhow::Ok(())
        })?;
    }
    Ok(())
}

fn run_camera(
    found: capture::Found,
    cfg: &CameraConfig,
    stop: &AtomicBool,
    output: &mut Output,
) -> Result<()> {
    let camera = autoreleasepool(|_| found.start(cfg.width, cfg.height, cfg.fps))?;
    log::info!("camera: {}", camera.name);
    let start = Instant::now();
    let mut last = None;
    let mut is_silent = false;
    let mut pacer = Pacer::new(cfg.fps);
    let mut scaler = Scaler::default();
    let (width, height) = output.pool.size();
    while !stop.load(Ordering::Relaxed) {
        autoreleasepool(|_| {
            let Some(picture) = camera.next(TICK) else {
                ensure!(
                    camera.is_alive(),
                    "the camera \"{}\" was unplugged or failed",
                    camera.name
                );
                if last.unwrap_or(start).elapsed() >= PATIENCE {
                    ensure!(
                        last.is_some(),
                        "the camera \"{}\" sends no pictures: is it in use by another program?",
                        camera.name
                    );
                    // It may go on, such as an iPhone after a call. Until then, the extension shows a plain picture.
                    if !std::mem::replace(&mut is_silent, true) {
                        log::warn!("the camera \"{}\" sends no pictures any more", camera.name);
                    }
                }
                return Ok(());
            };
            last = Some(Instant::now());
            is_silent = false;
            if !pacer.is_due(start.elapsed().as_secs_f64()) || !output.is_ready()? {
                return Ok(());
            }
            output.show(|pixels, stride| {
                let is_drawn = buffers::read(&picture, |picture| {
                    scaler.draw(picture, pixels, stride, width, height)
                });
                is_drawn.unwrap_or(false)
            })
        })?;
    }
    Ok(())
}
