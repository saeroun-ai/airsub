//! Pictures from a V4L2 camera, directly from the driver's memory.

use std::cmp::Ordering;
use std::io;
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, ensure};

use super::Size;
use super::convert::{Converter, preference};
use super::v4l2::{self, Device, Mapping, PixFormat, Rates, Sizes, fourcc_name};

/// One that is read, one that the camera writes to, and two for when this thread is late.
const BUFFERS: u32 = 4;

/// Below this many pictures per second, movements look choppy. Then a smaller picture is better.
const SMOOTH: f64 = 24.0;

/// One way to run the camera.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Mode {
    pixelformat: u32,
    width: u32,
    height: u32,
    /// `None`: the driver does not say.
    fps: Option<f64>,
}

impl Mode {
    /// How far it is from what is wanted, the most important aspect first.
    fn distance(&self, wanted: Size) -> impl PartialOrd + use<> {
        let target = f64::from(wanted.fps);
        // 29.97 is as good as 30.
        let is_enough = |fps: f64| fps >= target * 0.95;
        let rate = match self.fps {
            Some(fps) if is_enough(fps) => fps - target,
            Some(fps) => 1000.0 + target - fps,
            None => 0.0,
        };
        let is_slow = self.fps.is_some_and(|f| !is_enough(f) && f < SMOOTH);
        let is_small = self.width < wanted.width || self.height < wanted.height;
        let shape = |w: u32, h: u32| f64::from(w) / f64::from(h.max(1));
        let ratio = shape(self.width, self.height) / shape(wanted.width, wanted.height);
        let area = |w: u32, h: u32| f64::from(w) * f64::from(h);
        let excess = area(self.width, self.height) - area(wanted.width, wanted.height);
        (
            is_slow,
            is_small,
            !(0.98..1.02).contains(&ratio),
            excess.abs(),
            rate,
            preference(self.pixelformat),
        )
    }
}

/// The size in the range that is closest to the wanted one.
fn closest([min, max, step]: [u32; 3], wanted: u32) -> u32 {
    let max = max.max(min);
    let steps = (wanted.clamp(min, max) - min) / step.max(1);
    min + steps * step.max(1)
}

/// All modes that may be the best one, the best one first.
fn modes(device: &Device, wanted: Size) -> Vec<Mode> {
    let mut modes = Vec::new();
    let formats = device.formats().into_iter();
    for pixelformat in formats.filter(|&f| preference(f).is_some()) {
        let sizes = device.sizes(pixelformat);
        let mut sizes: Vec<_> = sizes
            .into_iter()
            .map(|size| match size {
                Sizes::One(w, h) => (w, h),
                Sizes::Range([a, b, c, d, e, f]) => (
                    closest([a, b, c], wanted.width),
                    closest([d, e, f], wanted.height),
                ),
            })
            .collect();
        if sizes.is_empty() {
            // The driver does not say. It will correct this if necessary.
            sizes.push((wanted.width, wanted.height));
        }
        for (width, height) in sizes {
            let mode = |fps| Mode {
                pixelformat,
                width,
                height,
                fps,
            };
            let rates = device.rates(pixelformat, width, height);
            if rates.is_empty() {
                modes.push(mode(None));
            }
            modes.extend(rates.into_iter().map(|rate| {
                mode(Some(match rate {
                    Rates::One(fps) => fps,
                    Rates::Range(min, max) => {
                        f64::from(wanted.fps).clamp(min.min(max), max.max(min))
                    }
                }))
            }));
        }
    }
    sort(&mut modes, wanted);
    modes
}

fn sort(modes: &mut [Mode], wanted: Size) {
    modes.sort_by(|a, b| {
        let order = a.distance(wanted).partial_cmp(&b.distance(wanted));
        order.unwrap_or(Ordering::Equal)
    });
}

/// A camera that is running. Turned off when dropped.
pub struct Capture {
    // Before the device: unmapped first.
    buffers: Vec<Mapping>,
    device: Device,
    pub converter: Converter,
    /// What the driver promises, or else what was asked for.
    pub fps: f64,
    /// The latest picture, which the driver does not have: buffer and length.
    latest: Option<(u32, usize)>,
}

impl Capture {
    /// `forbidden` is the device that the result goes to.
    pub fn open(node: &Path, wanted: Size, forbidden: Option<u64>) -> Result<Self> {
        let device = Device::open(node).map_err(explain)?;
        ensure!(
            Some(device.number) != forbidden,
            "camera.device and camera.output are the same device"
        );
        ensure!(device.capability.is_capture(), "it is not a camera");
        let modes = modes(&device, wanted);
        let best = *modes
            .first()
            .context("it sends no pictures in a format that airsub can read")?;
        let error = match Self::start(device, best, wanted) {
            Ok(capture) => return Ok(capture),
            Err(e) => e,
        };
        // Uncompressed pictures of several cameras may be too much for one USB port.
        let is_full = |e: &io::Error| e.raw_os_error() == Some(libc::ENOSPC);
        let compressed = [v4l2::MJPG, v4l2::JPEG];
        let other = modes.iter().find(|m| compressed.contains(&m.pixelformat));
        match other {
            Some(&other)
                if error.downcast_ref().is_some_and(is_full)
                    && !compressed.contains(&best.pixelformat) =>
            {
                log::debug!("USB is too slow for uncompressed pictures; trying compressed ones");
                Self::start(Device::open(node).map_err(explain)?, other, wanted)
            }
            _ => Err(error),
        }
    }

    fn start(device: Device, mode: Mode, wanted: Size) -> Result<Self> {
        let pix = PixFormat {
            width: mode.width,
            height: mode.height,
            pixelformat: mode.pixelformat,
            field: v4l2::FIELD_NONE,
            bytesperline: 0,
            sizeimage: 0,
            colorspace: 0,
            private: v4l2::PRIVATE_MAGIC,
            flags: 0,
            encoding: 0,
            quantization: 0,
            transfer: 0,
        };
        let pix = device.set_format(v4l2::CAPTURE, pix).map_err(explain)?;
        let converter = Converter::new(&pix)?;
        let fps = mode.fps.unwrap_or(wanted.fps.into());
        // Not all drivers can change it, and then they say so here.
        let fps = match device.set_rate(v4l2::CAPTURE, fps) {
            Ok(actual) => actual.unwrap_or(fps),
            Err(e) => {
                log::debug!("cannot set the camera's rate: {e}");
                fps
            }
        };
        let count = device.request_buffers(BUFFERS).map_err(explain)?;
        ensure!(count >= 2, "the driver has too little memory");
        let buffers = (0..count).map(|i| device.map_buffer(i));
        let buffers = buffers.collect::<io::Result<_>>().map_err(explain)?;
        for index in 0..count {
            device.queue(index).map_err(explain)?;
        }
        device.start().map_err(explain)?;
        log::info!(
            "camera: {} ({}), {}x{} {}, {fps:.0} pictures per second",
            device.capability.name(),
            device.capability.driver(),
            pix.width,
            pix.height,
            fourcc_name(pix.pixelformat),
        );
        Ok(Self {
            buffers,
            device,
            converter,
            fps,
            latest: None,
        })
    }

    /// Waits until there is a new picture, for at most `timeout`. Older ones that were not used are gone then.
    pub fn wait(&mut self, timeout: Duration) -> io::Result<bool> {
        if !self.device.wait(timeout)? {
            return Ok(false);
        }
        let mut is_new = false;
        for _ in 0..self.buffers.len() {
            let Some(filled) = self.device.dequeue()? else {
                break;
            };
            if filled.is_broken || filled.bytes == 0 {
                self.device.queue(filled.index)?;
                continue;
            }
            self.release()?;
            self.latest = Some((filled.index, filled.bytes));
            is_new = true;
        }
        Ok(is_new)
    }

    pub fn has_new(&self) -> bool {
        self.latest.is_some()
    }

    /// Converts the latest picture and gives its memory back to the camera. `None`: there is no new one.
    pub fn read(&mut self, out: &mut [u8]) -> io::Result<Option<Result<()>>> {
        let Some((index, length)) = self.latest else {
            return Ok(None);
        };
        let Some(buffer) = self.buffers.get(index as usize) else {
            return Err(io::Error::other("the driver returned an unknown buffer"));
        };
        // SAFETY: the buffer was dequeued, and is only queued again below.
        let bytes = unsafe { buffer.bytes() };
        let result = self.converter.read(&bytes[..length.min(bytes.len())], out);
        self.release()?;
        Ok(Some(result))
    }

    fn release(&mut self) -> io::Result<()> {
        match self.latest.take() {
            Some((index, _)) => self.device.queue(index),
            None => Ok(()),
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        // Fails if the camera was unplugged, which is fine.
        let _ = self.device.stop();
    }
}

/// Keeps the `io::Error` at the root, for [`Capture::open`].
fn explain(error: io::Error) -> anyhow::Error {
    let hint = match error.raw_os_error() {
        Some(libc::EBUSY) => "another program is using the camera",
        Some(libc::EACCES) => "no permission to use the camera",
        Some(libc::ENOSPC) => "the USB port is too slow for this camera next to the other devices",
        Some(libc::ENODEV | libc::ENXIO | libc::ENOENT) => "the camera is gone",
        _ => "the camera's driver reported an error",
    };
    anyhow::Error::new(error).context(hint)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(format: u32, width: u32, height: u32, fps: f64) -> Mode {
        Mode {
            pixelformat: format,
            width,
            height,
            fps: Some(fps),
        }
    }

    #[track_caller]
    fn assert_best(wanted: (u32, u32, u32), modes: &[Mode], expected: usize) {
        let (width, height, fps) = wanted;
        let mut sorted = modes.to_vec();
        sorted.reverse();
        sort(&mut sorted, Size { width, height, fps });
        assert_eq!(sorted[0], modes[expected]);
    }

    #[test]
    fn a_typical_webcam() {
        // Uncompressed pictures only fit through USB 2 if they are small or few.
        let modes = [
            mode(v4l2::YUYV, 640, 480, 30.0),
            mode(v4l2::YUYV, 1280, 720, 10.0),
            mode(v4l2::YUYV, 1920, 1080, 5.0),
            mode(v4l2::MJPG, 640, 480, 30.0),
            mode(v4l2::MJPG, 1280, 720, 30.0),
            mode(v4l2::MJPG, 1280, 720, 60.0),
            mode(v4l2::MJPG, 1920, 1080, 30.0),
        ];
        assert_best((640, 480, 30), &modes, 0);
        assert_best((1280, 720, 10), &modes, 1);
        assert_best((1280, 720, 30), &modes, 4);
        assert_best((1280, 720, 60), &modes, 5);
        // Sharp at 30 is better than blurred at 60.
        assert_best((1920, 1080, 60), &modes, 6);
        // Nothing is large enough.
        assert_best((3840, 2160, 30), &modes, 6);
    }

    #[test]
    fn details_of_the_choice() {
        let ntsc = [
            mode(v4l2::YUYV, 1280, 720, 29.97),
            mode(v4l2::MJPG, 1280, 720, 60.0),
        ];
        assert_best((1280, 720, 30), &ntsc, 0);
        // The same shape is better than black bars, and a slightly larger picture than a much larger one.
        let shapes = [
            mode(v4l2::YUYV, 1280, 960, 30.0),
            mode(v4l2::YUYV, 1920, 1080, 30.0),
            mode(v4l2::YUYV, 3840, 2160, 30.0),
        ];
        assert_best((1280, 720, 30), &shapes, 1);
        // Same mode twice: the format that costs less.
        let formats = [
            mode(v4l2::MJPG, 1280, 720, 30.0),
            mode(v4l2::YUYV, 1280, 720, 30.0),
        ];
        assert_best((1280, 720, 30), &formats, 1);
    }

    #[test]
    fn sizes_in_ranges() {
        assert_eq!(closest([16, 4096, 2], 1280), 1280);
        assert_eq!(closest([16, 4096, 16], 1080), 1072);
        assert_eq!(closest([640, 1280, 8], 1920), 1280);
        assert_eq!(closest([640, 1280, 8], 320), 640);
        // Drivers that report nonsense.
        assert_eq!(closest([640, 0, 0], 1280), 640);
    }

    #[test]
    fn errors_keep_their_cause() {
        let error = explain(io::Error::from_raw_os_error(libc::ENOSPC));
        let cause: &io::Error = error.downcast_ref().unwrap();
        assert_eq!(cause.raw_os_error(), Some(libc::ENOSPC));
    }
}
