//! The virtual camera: takes pictures from a real one, draws the subtitles into them and offers the result to other
//! programs as a camera of its own.
//!
//! Each platform module has the same two functions:
//!
//! - `list() -> Result<Vec<String>>`: the physical cameras, one per line for people, each starting with what
//!   `camera.device` accepts.
//! - `run(config, stop, compose) -> Result<()>`: opens the devices and blocks, on the camera thread, until `stop` is true.
//!   It calls `compose` once for every picture, right before handing it on, with the pixels as rows of blue, green, red
//!   and alpha from the top, and the length of a row in bytes. If it falls behind, it drops pictures: only the latest one
//!   counts. The device `test` means pictures from [`test_frame`], and an explicitly named device is never replaced by
//!   another one.

mod compositor;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;
mod worker;

#[cfg(target_os = "linux")]
use linux as platform;
#[cfg(target_os = "macos")]
use macos as platform;
#[cfg(target_os = "windows")]
use windows as platform;

use std::sync::Arc;

use anyhow::Result;

use crate::config::CameraConfig;

pub use compositor::{Caption, Captions};
pub use worker::Worker;

/// What other programs call the virtual camera.
pub const NAME: &str = "AirSub Camera";

/// The physical cameras, one per line.
pub fn list() -> Result<Vec<String>> {
    platform::list()
}

/// Starts the virtual camera on a thread of its own, which draws whatever is in `captions` at the time of each picture.
/// `failed` hears of the reason if it ends by itself.
pub fn spawn(
    config: &CameraConfig,
    captions: Arc<Captions>,
    failed: impl FnOnce(String) + Send + 'static,
) -> Result<Worker> {
    log::info!("starting the virtual camera: choose \"{NAME}\" in OBS or your video meeting");
    worker::spawn(config, captions, platform::run, failed)
}

/// Draws picture number `frame_index` of the test pattern: color bars, a moving line and a gray ramp, all opaque.
/// `stride` is the length of a row in bytes, at least `width * 4`.
pub(super) fn test_frame(
    pixels: &mut [u8],
    stride: usize,
    width: u32,
    height: u32,
    frame_index: u64,
) {
    /// Blue, green, red: 75 % bars.
    const BARS: [[u8; 3]; 7] = [
        [191, 191, 191],
        [0, 191, 191],
        [191, 191, 0],
        [0, 191, 0],
        [191, 0, 191],
        [0, 0, 191],
        [191, 0, 0],
    ];
    let (width, height) = (width as usize, height as usize);
    if width == 0 || height == 0 || stride < width * 4 {
        return;
    }
    let line = (frame_index % width as u64) as usize;
    let thickness = (width / 160).max(1);
    let bars_end = height * 3 / 4;
    // Two different rows, and copies of them.
    for (from, to) in [(0, bars_end), (bars_end, height)] {
        let is_bars = from < bars_end;
        let Some(row) = pixels.get_mut(from * stride..from * stride + width * 4) else {
            return;
        };
        for (x, pixel) in row.chunks_exact_mut(4).enumerate() {
            let color = if (x + width - line) % width < thickness {
                [255; 3]
            } else if is_bars {
                BARS[x * BARS.len() / width]
            } else {
                [(x * 255 / width) as u8; 3]
            };
            pixel[..3].copy_from_slice(&color);
            pixel[3] = 255;
        }
        for y in from + 1..to {
            let start = y * stride;
            if start + width * 4 > pixels.len() {
                return;
            }
            pixels.copy_within(from * stride..from * stride + width * 4, start);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pictures_are_opaque_move_and_stay_inside_their_rows() {
        let (width, height, stride) = (320, 180, 320 * 4 + 12);
        let mut first = vec![7; stride * height as usize];
        test_frame(&mut first, stride, width, height, 0);
        for row in first.chunks_exact(stride) {
            let (picture, padding) = row.split_at(width as usize * 4);
            assert!(picture.chunks_exact(4).all(|p| p[3] == 255));
            assert!(padding.iter().all(|&b| b == 7));
        }
        let mut next = first.clone();
        test_frame(&mut next, stride, width, height, 1);
        assert_ne!(first, next);
        // Any frame number and too little room are fine.
        test_frame(&mut next, stride, width, height, u64::MAX);
        test_frame(&mut next[..stride + 10], stride, width, height, 3);
        test_frame(&mut [], stride, 0, 0, 3);
    }
}
