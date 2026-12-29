//! What airsub and its camera extension (native/macos) have to agree on, and the scaling that both need.
//! Uses only the standard library, so that it can be tested on any system.

/// What other programs call the camera. The same as `camera::NAME`.
pub const CAMERA_NAME: &str = "AirSub Camera";
/// The stream that airsub sends its pictures to. Only programs that look for it see it; it is not a camera.
pub const SINK_NAME: &str = "AirSub Camera Input";
/// The `uniqueID` of the camera in AVFoundation and its UID in CoreMediaIO. Programs remember their choice by it.
pub const DEVICE_ID: &str = "7B1F0E5C-3C0D-4B0E-9D52-6A1D2C8E4F10";

/// Rows of blue, green, red and alpha bytes from the top.
#[derive(Clone, Copy)]
pub struct Picture<'a> {
    pub pixels: &'a [u8],
    /// Length of a row in bytes, at least `width * 4`.
    pub stride: usize,
    pub width: usize,
    pub height: usize,
}

/// The largest place in the middle of `to` with the shape of `from`: x, y, width and height.
pub fn fit(from: (usize, usize), to: (usize, usize)) -> (usize, usize, usize, usize) {
    let ((fw, fh), (tw, th)) = (from, to);
    if fw == 0 || fh == 0 || tw == 0 || th == 0 {
        return (0, 0, 0, 0);
    }
    let rounded = |a: usize, b: usize, c: usize| ((a * b + c / 2) / c).max(1);
    let (w, h) = if fw * th >= tw * fh {
        (tw, rounded(fh, tw, fw).min(th))
    } else {
        (rounded(fw, th, fh).min(tw), th)
    };
    ((tw - w) / 2, (th - h) / 2, w, h)
}

/// Draws pictures into buffers of another size, whole and undistorted, with black bars where the shapes differ.
/// Keeps its tables between pictures, so that a stream of them allocates nothing.
#[derive(Default)]
pub struct Scaler {
    sizes: (usize, usize),
    /// For every pixel of a row: the left one of the two source pixels, and the weight of the right one of 256.
    columns: Vec<(usize, u16)>,
    /// Two source rows, already scaled in width.
    rows: [Vec<u8>; 2],
}

impl Scaler {
    /// `target` has `height` rows of `stride` bytes. Returns false, and changes nothing, if a buffer is too small.
    pub fn draw(
        &mut self,
        picture: Picture,
        target: &mut [u8],
        stride: usize,
        width: usize,
        height: usize,
    ) -> bool {
        let is_enough = |len: usize, stride: usize, width: usize, height: usize| {
            width > 0
                && height > 0
                && stride >= width * 4
                && len >= stride * (height - 1) + width * 4
        };
        let (from_width, from_height) = (picture.width, picture.height);
        if !is_enough(
            picture.pixels.len(),
            picture.stride,
            from_width,
            from_height,
        ) || !is_enough(target.len(), stride, width, height)
        {
            return false;
        }
        let source = |y: usize| &picture.pixels[y * picture.stride..][..from_width * 4];
        let (left, top, w, h) = fit((from_width, from_height), (width, height));
        for y in (0..top).chain(top + h..height) {
            blacken(&mut target[y * stride..][..width * 4]);
        }
        if (w, h) != (from_width, from_height) {
            self.prepare(from_width, w);
        }
        // Which source row is in each of `rows`.
        let mut held = [usize::MAX; 2];
        for y in 0..h {
            let row = &mut target[(top + y) * stride..][..width * 4];
            let (bar, row) = row.split_at_mut(left * 4);
            let (row, other_bar) = row.split_at_mut(w * 4);
            blacken(bar);
            blacken(other_bar);
            if (w, h) == (from_width, from_height) {
                row.copy_from_slice(source(y));
                continue;
            }
            let (upper, weight) = locate(y, h, from_height);
            let lower = (upper + 1).min(from_height - 1);
            for wanted in [upper, lower] {
                // Neighbors are in different slots, so neither replaces the other.
                if held[wanted % 2] != wanted {
                    stretch(source(wanted), &self.columns, &mut self.rows[wanted % 2]);
                    held[wanted % 2] = wanted;
                }
            }
            let (a, b) = (&self.rows[upper % 2], &self.rows[lower % 2]);
            for ((out, &a), &b) in row.iter_mut().zip(a).zip(b) {
                *out = mix(a, b, weight);
            }
        }
        true
    }

    fn prepare(&mut self, from: usize, to: usize) {
        if self.sizes != (from, to) {
            self.sizes = (from, to);
            self.columns = (0..to).map(|x| locate(x, to, from)).collect();
            self.rows = [vec![0; to * 4], vec![0; to * 4]];
        }
    }
}

/// Where the middle of pixel `i` of `to` is among `from` pixels.
fn locate(i: usize, to: usize, from: usize) -> (usize, u16) {
    let at = ((2 * i + 1) * from * 128 / to).saturating_sub(128);
    let first = at / 256;
    if first + 1 < from {
        (first, (at % 256) as u16)
    } else {
        (from - 1, 0)
    }
}

fn mix(a: u8, b: u8, weight: u16) -> u8 {
    ((u16::from(a) * (256 - weight) + u16::from(b) * weight) >> 8) as u8
}

fn stretch(source: &[u8], columns: &[(usize, u16)], out: &mut [u8]) {
    let last = source.len() / 4 - 1;
    for (pixel, &(x, weight)) in out.chunks_exact_mut(4).zip(columns) {
        let a = &source[x * 4..][..4];
        let b = &source[(x + 1).min(last) * 4..][..4];
        for i in 0..4 {
            pixel[i] = mix(a[i], b[i], weight);
        }
    }
}

fn blacken(pixels: &mut [u8]) {
    for pixel in pixels.chunks_exact_mut(4) {
        pixel.copy_from_slice(&[0, 0, 0, 255]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(width: usize, height: usize, stride: usize, color: [u8; 4]) -> Vec<u8> {
        let mut pixels = vec![9; stride * height];
        for row in pixels.chunks_exact_mut(stride) {
            for pixel in row[..width * 4].chunks_exact_mut(4) {
                pixel.copy_from_slice(&color);
            }
        }
        pixels
    }

    #[test]
    fn pictures_fit_in_the_middle() {
        assert_eq!(fit((1920, 1080), (1280, 720)), (0, 0, 1280, 720));
        assert_eq!(fit((640, 480), (1280, 720)), (160, 0, 960, 720));
        assert_eq!(fit((1080, 1920), (1280, 720)), (437, 0, 405, 720));
        assert_eq!(fit((1280, 720), (640, 480)), (0, 60, 640, 360));
        assert_eq!(fit((10_000, 1), (100, 100)), (0, 49, 100, 1));
        assert_eq!(fit((0, 5), (100, 100)), (0, 0, 0, 0));
    }

    #[test]
    fn the_same_size_is_an_exact_copy_without_the_padding() {
        let (width, height) = (5, 3);
        let from: Vec<u8> = (0..width * 4 * height).map(|i| i as u8).collect();
        let picture = Picture {
            pixels: &from,
            stride: width * 4,
            width,
            height,
        };
        let stride = width * 4 + 8;
        let mut to = vec![7; stride * height];
        assert!(Scaler::default().draw(picture, &mut to, stride, width, height));
        for (row, original) in to.chunks_exact(stride).zip(from.chunks_exact(width * 4)) {
            assert_eq!(&row[..width * 4], original);
            assert_eq!(&row[width * 4..], [7; 8]);
        }
    }

    #[test]
    fn other_sizes_keep_the_color_and_get_black_bars() {
        let color = [10, 200, 255, 255];
        let mut scaler = Scaler::default();
        // One scaler for changing sizes, like for a window that is resized.
        for (from, to) in [
            ((64, 48), (128, 72)),
            ((64, 48), (32, 18)),
            ((30, 60), (128, 72)),
            ((128, 72), (64, 48)),
            ((1, 1), (7, 5)),
        ] {
            let pixels = plain(from.0, from.1, from.0 * 4 + 12, color);
            let picture = Picture {
                pixels: &pixels,
                stride: from.0 * 4 + 12,
                width: from.0,
                height: from.1,
            };
            let stride = to.0 * 4 + 4;
            let mut target = vec![7; stride * to.1];
            assert!(scaler.draw(picture, &mut target, stride, to.0, to.1));
            let (left, top, w, h) = fit(from, to);
            for (y, row) in target.chunks_exact(stride).enumerate() {
                for (x, pixel) in row[..to.0 * 4].chunks_exact(4).enumerate() {
                    let is_inside = (left..left + w).contains(&x) && (top..top + h).contains(&y);
                    let expected = if is_inside { color } else { [0, 0, 0, 255] };
                    assert_eq!(pixel, expected, "{from:?} to {to:?} at {x}, {y}");
                }
                assert_eq!(&row[to.0 * 4..], [7; 4]);
            }
        }
    }

    #[test]
    fn scaling_is_smooth_and_upright() {
        // Gets brighter to the right in blue, and downwards in green.
        let (width, height) = (16, 16);
        let mut pixels = Vec::new();
        for y in 0..height {
            for x in 0..width {
                pixels.extend([(x * 16) as u8, (y * 16) as u8, 0, 255]);
            }
        }
        let picture = Picture {
            pixels: &pixels,
            stride: width * 4,
            width,
            height,
        };
        for size in [8, 24, 64, 100] {
            let mut target = vec![0; size * size * 4];
            assert!(Scaler::default().draw(picture, &mut target, size * 4, size, size));
            let at = |x: usize, y: usize| &target[(y * size + x) * 4..][..4];
            for i in 1..size {
                assert!(at(i, 3)[0] >= at(i - 1, 3)[0]);
                assert!(at(3, i)[1] >= at(3, i - 1)[1]);
                assert!(usize::from(at(i, 3)[0] - at(i - 1, 3)[0]) <= 16 * 16 / size + 1);
            }
            assert!(at(0, 0)[0] < 16 && at(size - 1, size - 1)[1] > 220);
        }
    }

    #[test]
    fn buffers_that_are_too_small_are_refused() {
        let pixels = [1; 4 * 4 * 4];
        let picture = Picture {
            pixels: &pixels,
            stride: 16,
            width: 4,
            height: 4,
        };
        let mut scaler = Scaler::default();
        let mut target = [7; 64];
        assert!(!scaler.draw(picture, &mut target, 16, 4, 5));
        assert!(!scaler.draw(picture, &mut target, 12, 4, 4));
        assert!(!scaler.draw(picture, &mut target, 16, 0, 0));
        let short = Picture {
            height: 5,
            ..picture
        };
        assert!(!scaler.draw(short, &mut target, 16, 4, 4));
        assert_eq!(target, [7; 64]);
        // The last row needs no padding.
        let tight = Picture {
            pixels: &pixels[..60],
            stride: 16,
            width: 3,
            height: 4,
        };
        assert!(scaler.draw(tight, &mut target, 16, 4, 4));
    }
}
