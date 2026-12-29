//! Pixels: from what cameras send to BGRX, to the wanted size, and to what other programs want.

use anyhow::{Context, Result, ensure};
use zune_jpeg::JpegDecoder;
use zune_jpeg::zune_core::bytestream::ZCursor;
use zune_jpeg::zune_core::colorspace::ColorSpace;
use zune_jpeg::zune_core::options::DecoderOptions;

use super::v4l2::{self, PixFormat};

/// Fixed point with 16 bits after the point: how to get from YCbCr to RGB.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Matrix {
    black: i32,
    y: i32,
    red_v: i32,
    green_u: i32,
    green_v: i32,
    blue_u: i32,
}

impl Matrix {
    fn new(is_709: bool, is_full: bool) -> Self {
        let (kr, kb) = if is_709 {
            (0.2126, 0.0722)
        } else {
            (0.299, 0.114)
        };
        let kg = 1.0 - kr - kb;
        let (y, c) = if is_full {
            (1.0, 1.0)
        } else {
            (255.0 / 219.0, 255.0 / 224.0)
        };
        let fixed = |v: f64| (v * 65536.0).round() as i32;
        Self {
            black: if is_full { 0 } else { 16 },
            y: fixed(y),
            red_v: fixed(2.0 * (1.0 - kr) * c),
            green_u: fixed(-2.0 * (1.0 - kb) * kb / kg * c),
            green_v: fixed(-2.0 * (1.0 - kr) * kr / kg * c),
            blue_u: fixed(2.0 * (1.0 - kb) * c),
        }
    }

    /// What the color costs once for all pixels that share it: blue, green, red.
    #[inline(always)]
    fn color(&self, u: u8, v: u8) -> [i32; 3] {
        let (u, v) = (i32::from(u) - 128, i32::from(v) - 128);
        [
            self.blue_u * u + 32768,
            self.green_u * u + self.green_v * v + 32768,
            self.red_v * v + 32768,
        ]
    }

    #[inline(always)]
    fn pixel(&self, y: u8, [b, g, r]: [i32; 3]) -> [u8; 4] {
        let y = (i32::from(y) - self.black) * self.y;
        let byte = |v: i32| (v >> 16).clamp(0, 255) as u8;
        [byte(y + b), byte(y + g), byte(y + r), 255]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Layout {
    Yuyv,
    /// Brightness, then U and V alternating at half the size.
    Nv12,
    /// Brightness, then U, then V, both at half the size.
    I420,
    Jpeg,
}

/// Whether [`Converter`] can read the format. In order of preference if everything else is the same.
pub fn preference(pixelformat: u32) -> Option<u32> {
    [v4l2::YUYV, v4l2::NV12, v4l2::YU12, v4l2::MJPG, v4l2::JPEG]
        .iter()
        .position(|&f| f == pixelformat)
        .map(|i| i as u32)
}

/// Reads the pictures of one camera.
#[derive(Debug)]
pub struct Converter {
    layout: Layout,
    matrix: Matrix,
    pub width: usize,
    pub height: usize,
    stride: usize,
}

impl Converter {
    pub fn new(pix: &PixFormat) -> Result<Self> {
        let layout = match pix.pixelformat {
            v4l2::YUYV => Layout::Yuyv,
            v4l2::NV12 => Layout::Nv12,
            v4l2::YU12 => Layout::I420,
            v4l2::MJPG | v4l2::JPEG => Layout::Jpeg,
            other => anyhow::bail!("cannot read the format {}", v4l2::fourcc_name(other)),
        };
        let (width, height) = (pix.width as usize, pix.height as usize);
        // Also keeps the sizes computed from them far from overflowing.
        ensure!(
            (2..=16384).contains(&width) && (2..=16384).contains(&height),
            "the camera offers a picture of {width}x{height}"
        );
        ensure!(
            layout == Layout::Jpeg
                || (width % 2 == 0 && (layout == Layout::Yuyv || height % 2 == 0)),
            "the camera offers an odd picture size, {width}x{height}"
        );
        let shortest = if layout == Layout::Yuyv {
            width * 2
        } else {
            width
        };
        let is_709 = pix.encoding == v4l2::ENCODING_709
            || (pix.encoding == 0 && pix.colorspace == v4l2::COLORSPACE_REC709);
        let stride = (pix.bytesperline as usize).max(shortest);
        ensure!(
            stride <= 1 << 20 && (layout != Layout::I420 || stride % 2 == 0),
            "the camera reports {stride} bytes for a line"
        );
        Ok(Self {
            layout,
            matrix: Matrix::new(is_709, pix.quantization == v4l2::RANGE_FULL),
            width,
            height,
            stride,
        })
    }

    /// Fills `out` with `width * height` opaque BGRX pixels. After an error, its content is unspecified.
    pub fn read(&self, picture: &[u8], out: &mut [u8]) -> Result<()> {
        let (width, height, stride) = (self.width, self.height, self.stride);
        assert_eq!(out.len(), width * height * 4);
        let expected = match self.layout {
            Layout::Jpeg => return self.read_jpeg(picture, out),
            Layout::Yuyv => stride * (height - 1) + width * 2,
            Layout::Nv12 => stride * height + stride * (height / 2 - 1) + width,
            Layout::I420 => stride * height + stride / 2 * (height - 1) + width / 2,
        };
        ensure!(
            picture.len() >= expected,
            "the picture has {} bytes instead of {expected}",
            picture.len()
        );
        let rows = out.chunks_exact_mut(width * 4).enumerate();
        match self.layout {
            Layout::Jpeg => unreachable!("returned above"),
            Layout::Yuyv => {
                for (y, out) in rows {
                    self.yuyv_row(&picture[y * stride..][..width * 2], out);
                }
            }
            Layout::Nv12 => {
                let (luma, chroma) = picture.split_at(stride * height);
                for (y, out) in rows {
                    let colors = chroma[y / 2 * stride..][..width].chunks_exact(2);
                    let colors = colors.map(|c| (c[0], c[1]));
                    self.planar_row(&luma[y * stride..][..width], colors, out);
                }
            }
            Layout::I420 => {
                let (luma, chroma) = picture.split_at(stride * height);
                let (u, v) = chroma.split_at(stride / 2 * (height / 2));
                for (y, out) in rows {
                    let start = y / 2 * (stride / 2);
                    let u = &u[start..][..width / 2];
                    let v = &v[start..][..width / 2];
                    let colors = u.iter().copied().zip(v.iter().copied());
                    self.planar_row(&luma[y * stride..][..width], colors, out);
                }
            }
        }
        Ok(())
    }

    fn yuyv_row(&self, row: &[u8], out: &mut [u8]) {
        for (pair, out) in row.chunks_exact(4).zip(out.chunks_exact_mut(8)) {
            let color = self.matrix.color(pair[1], pair[3]);
            out[..4].copy_from_slice(&self.matrix.pixel(pair[0], color));
            out[4..].copy_from_slice(&self.matrix.pixel(pair[2], color));
        }
    }

    fn planar_row(&self, luma: &[u8], colors: impl Iterator<Item = (u8, u8)>, out: &mut [u8]) {
        let pixels = luma.chunks_exact(2).zip(out.chunks_exact_mut(8));
        for ((y, out), (u, v)) in pixels.zip(colors) {
            let color = self.matrix.color(u, v);
            out[..4].copy_from_slice(&self.matrix.pixel(y[0], color));
            out[4..].copy_from_slice(&self.matrix.pixel(y[1], color));
        }
    }

    fn read_jpeg(&self, picture: &[u8], out: &mut [u8]) -> Result<()> {
        let options = DecoderOptions::default()
            .jpeg_set_out_colorspace(ColorSpace::BGRA)
            .set_max_width(self.width)
            .set_max_height(self.height);
        let mut decoder = JpegDecoder::new_with_options(ZCursor::new(picture), options);
        decoder.decode_headers().context("not a JPEG picture")?;
        let size = decoder.dimensions();
        ensure!(
            size == Some((self.width, self.height)),
            "the JPEG picture has another size than announced: {size:?}"
        );
        decoder.decode_into(out).context("broken JPEG picture")
    }
}

/// Resizes pictures without distorting them, with black bars where the shapes differ.
pub struct Scaler {
    from: (usize, usize),
    to: (usize, usize),
    /// For every column and row of the image inside the bars.
    columns: Vec<Sample>,
    rows: Vec<Sample>,
    left: usize,
    top: usize,
}

/// Between pixel `at` and the following one, `weight` 256ths from the first.
#[derive(Clone, Copy)]
struct Sample {
    at: usize,
    weight: u32,
}

impl Scaler {
    pub fn new(from: (usize, usize), to: (usize, usize)) -> Self {
        // The larger one that fits. At least a pixel, for absurd shapes.
        let size = if from.0 * to.1 > to.0 * from.1 {
            (to.0, (to.0 * from.1 / from.0).max(1))
        } else {
            ((to.1 * from.0 / from.1).max(1), to.1)
        };
        Self {
            from,
            to,
            columns: Self::samples(from.0, size.0),
            rows: Self::samples(from.1, size.1),
            left: (to.0 - size.0) / 2,
            top: (to.1 - size.1) / 2,
        }
    }

    fn samples(from: usize, to: usize) -> Vec<Sample> {
        let last = from - 1;
        let sample = |i: usize| {
            // The middle of the target pixel, in 256ths of a source pixel.
            let middle = ((2 * i + 1) * from * 128 / to).saturating_sub(128);
            let at = middle / 256;
            if at >= last {
                // Ends exactly at the last one, so that there is always a following one.
                Sample {
                    at: last.saturating_sub(1),
                    weight: if last == 0 { 0 } else { 256 },
                }
            } else {
                Sample {
                    at,
                    weight: (middle % 256) as u32,
                }
            }
        };
        (0..to).map(sample).collect()
    }

    /// Both are BGRX without gaps between the rows.
    pub fn scale(&self, picture: &[u8], out: &mut [u8]) {
        let (from_stride, stride) = (self.from.0 * 4, self.to.0 * 4);
        assert_eq!(picture.len(), from_stride * self.from.1);
        assert_eq!(out.len(), stride * self.to.1);
        let is_inside = |y: usize| y.checked_sub(self.top).and_then(|y| self.rows.get(y));
        for (y, out) in out.chunks_exact_mut(stride).enumerate() {
            let Some(row) = is_inside(y) else {
                fill_black(out);
                continue;
            };
            let upper = &picture[row.at * from_stride..][..from_stride];
            let below = (row.at + 1).min(self.from.1 - 1);
            let lower = &picture[below * from_stride..][..from_stride];
            let (left, rest) = out.split_at_mut(self.left * 4);
            let (middle, right) = rest.split_at_mut(self.columns.len() * 4);
            fill_black(left);
            fill_black(right);
            for (column, out) in self.columns.iter().zip(middle.chunks_exact_mut(4)) {
                let next = (column.at + 1).min(self.from.0 - 1);
                let pixel = |row: &[u8], x: usize| {
                    u32::from_le_bytes([row[x * 4], row[x * 4 + 1], row[x * 4 + 2], 255])
                };
                let above = mix(pixel(upper, column.at), pixel(upper, next), column.weight);
                let under = mix(pixel(lower, column.at), pixel(lower, next), column.weight);
                out.copy_from_slice(&mix(above, under, row.weight).to_le_bytes());
            }
        }
    }
}

/// `weight` 256ths of the way from `a` to `b`, for all four bytes at once.
#[inline(always)]
fn mix(a: u32, b: u32, weight: u32) -> u32 {
    const EVEN: u32 = 0x00ff_00ff;
    let rest = 256 - weight;
    let even = (a & EVEN) * rest + (b & EVEN) * weight;
    let odd = (a >> 8 & EVEN) * rest + (b >> 8 & EVEN) * weight;
    (even >> 8 & EVEN) | (odd & !EVEN)
}

pub fn fill_black(pixels: &mut [u8]) {
    for pixel in pixels.chunks_exact_mut(4) {
        pixel.copy_from_slice(&[0, 0, 0, 255]);
    }
}

/// Copies a picture without gaps between the rows to one with rows of `stride` bytes.
pub fn copy_rows(picture: &[u8], out: &mut [u8], stride: usize, row: usize) {
    if stride == row {
        out[..picture.len()].copy_from_slice(picture);
        return;
    }
    for (from, to) in picture.chunks_exact(row).zip(out.chunks_mut(stride)) {
        to[..row].copy_from_slice(from);
    }
}

/// From BGRX to YUY2, also known as YUYV: BT.601 with values from 16 to 235, like webcams. No gaps between the rows of
/// `picture`, whose width is even.
pub fn write_yuy2(picture: &[u8], width: usize, out: &mut [u8], stride: usize) {
    let rows = picture.chunks_exact(width * 4).zip(out.chunks_mut(stride));
    for (row, out) in rows {
        for (pair, out) in row.chunks_exact(8).zip(out.chunks_exact_mut(4)) {
            let bgr = |i: usize| i32::from(pair[i]);
            let y = |i: usize| ((25 * bgr(i) + 129 * bgr(i + 1) + 66 * bgr(i + 2) + 128) >> 8) + 16;
            let (b, g, r) = (bgr(0) + bgr(4), bgr(1) + bgr(5), bgr(2) + bgr(6));
            let u = ((112 * b - 74 * g - 38 * r + 256) >> 9) + 128;
            let v = ((-18 * b - 94 * g + 112 * r + 256) >> 9) + 128;
            out.copy_from_slice(&[y(0) as u8, u as u8, y(4) as u8, v as u8]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pix(pixelformat: u32, width: u32, height: u32, bytesperline: u32) -> PixFormat {
        PixFormat {
            width,
            height,
            pixelformat,
            field: v4l2::FIELD_NONE,
            bytesperline,
            sizeimage: 0,
            colorspace: 0,
            private: v4l2::PRIVATE_MAGIC,
            flags: 0,
            encoding: 0,
            quantization: 0,
            transfer: 0,
        }
    }

    fn read(pix: &PixFormat, picture: &[u8]) -> Result<Vec<u8>> {
        let mut out = vec![9; (pix.width * pix.height * 4) as usize];
        Converter::new(pix)?.read(picture, &mut out)?;
        Ok(out)
    }

    #[track_caller]
    fn assert_near(actual: &[u8], expected: [u8; 4]) {
        for pixel in actual.chunks_exact(4) {
            let is_near = pixel.iter().zip(expected).all(|(&a, b)| a.abs_diff(b) <= 2);
            assert!(is_near, "{pixel:?} instead of {expected:?}");
        }
    }

    /// Y, U, V in BT.601 with values from 16 to 235, and the color in BGRX.
    const COLORS: [([u8; 3], [u8; 4]); 5] = [
        ([16, 128, 128], [0, 0, 0, 255]),
        ([235, 128, 128], [255, 255, 255, 255]),
        ([81, 90, 240], [0, 0, 255, 255]),
        ([145, 54, 34], [0, 255, 0, 255]),
        ([41, 240, 110], [255, 0, 0, 255]),
    ];

    #[test]
    fn known_colors_in_every_layout() {
        for ([y, u, v], expected) in COLORS {
            // Rows are longer than the picture, and the rest must not show up.
            let yuyv = [y, u, y, v, y, u, y, v, 99, 99].repeat(4);
            assert_near(&read(&pix(v4l2::YUYV, 4, 4, 10), &yuyv).unwrap(), expected);

            let luma = [y, y, y, y, 99, 99].repeat(4);
            let nv12 = [luma.clone(), [u, v, u, v, 99, 99].repeat(2)].concat();
            assert_near(&read(&pix(v4l2::NV12, 4, 4, 6), &nv12).unwrap(), expected);

            let planes = [luma, [u, u, 99].repeat(2), [v, v, 99].repeat(2)].concat();
            assert_near(&read(&pix(v4l2::YU12, 4, 4, 6), &planes).unwrap(), expected);
        }
    }

    #[test]
    fn full_range_and_bt709_are_respected() {
        let full = PixFormat {
            quantization: v4l2::RANGE_FULL,
            ..pix(v4l2::YUYV, 2, 2, 4)
        };
        let gray = |y| [y, 128, y, 128].repeat(2);
        assert_near(&read(&full, &gray(16)).unwrap(), [16, 16, 16, 255]);
        assert_near(&read(&full, &gray(255)).unwrap(), [255; 4]);
        let hd = PixFormat {
            encoding: v4l2::ENCODING_709,
            ..pix(v4l2::YUYV, 2, 2, 4)
        };
        let red = [63, 102, 63, 240].repeat(2);
        assert_near(&read(&hd, &red).unwrap(), [0, 0, 255, 255]);
    }

    #[test]
    fn pictures_that_are_too_short_are_errors() {
        for (format, bytes) in [(v4l2::YUYV, 32), (v4l2::NV12, 24), (v4l2::YU12, 24)] {
            let pix = pix(format, 4, 4, 0);
            assert!(read(&pix, &vec![0; bytes]).is_ok());
            assert!(read(&pix, &vec![0; bytes - 1]).is_err());
            assert!(read(&pix, &[]).is_err());
        }
    }

    #[test]
    fn impossible_formats_are_errors() {
        let grey = u32::from_le_bytes(*b"GREY");
        for pix in [
            pix(grey, 4, 4, 0),
            pix(v4l2::YUYV, 0, 0, 0),
            pix(v4l2::YUYV, 3, 4, 0),
            pix(v4l2::NV12, 4, 3, 0),
            pix(v4l2::YUYV, u32::MAX, 4, 0),
            pix(v4l2::YUYV, 4, 4, u32::MAX),
        ] {
            assert!(Converter::new(&pix).is_err());
        }
    }

    /// Red, 16x16, from libjpeg: up to the end of the quantization tables.
    const JPEG_START: &str = "ffd8ffe000104a46494600010100000100010000\
        ffdb0043000302020302020303030304030304050805050404050a070706080c0a0c0c0b0a0b0b0d0e12100d\
        0e110e0b0b1016101113141515150c0f171816141812141514\
        ffdb00430103040405040509050509140d0b0d1414141414141414141414141414141414141414141414141414\
        141414141414141414141414141414141414141414141414\
        ffc00011080010001003012200021101031101";
    /// With Huffman tables made for this picture.
    const JPEG_OWN_TABLES: &str = "ffc4001500010100000000000000000000000000000008\
        ffc40014100100000000000000000000000000000000\
        ffc4001501010100000000000000000000000000000709\
        ffc40014110100000000000000000000000000000000\
        ffda000c03010002110311003f009d00062a9bffd9";
    /// With the standard tables, which many webcams leave out.
    const JPEG_NO_TABLES: &str = "ffda000c03010002110311003f00f9d28a28afc30ff54cffd9";

    fn jpeg(end: &str) -> Vec<u8> {
        let hex = [JPEG_START, end].concat();
        let byte = |i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap();
        (0..hex.len()).step_by(2).map(byte).collect()
    }

    #[test]
    fn jpeg_with_and_without_huffman_tables() {
        for end in [JPEG_OWN_TABLES, JPEG_NO_TABLES] {
            let mut picture = jpeg(end);
            let format = pix(v4l2::MJPG, 16, 16, 0);
            assert_near(&read(&format, &picture).unwrap(), [0, 0, 254, 255]);
            // Drivers may pad.
            picture.resize(picture.len() + 100, 0);
            assert_near(&read(&format, &picture).unwrap(), [0, 0, 254, 255]);
        }
    }

    #[test]
    fn broken_jpeg_is_an_error_and_not_a_panic() {
        let format = pix(v4l2::MJPG, 16, 16, 0);
        let picture = jpeg(JPEG_NO_TABLES);
        assert!(read(&format, b"").is_err());
        assert!(read(&format, &[0; 100]).is_err());
        assert!(read(&format, &picture[..picture.len() / 2]).is_err());
        assert!(read(&pix(v4l2::MJPG, 32, 16, 0), &picture).is_err());
        for i in 0..picture.len() {
            let mut damaged = picture.clone();
            damaged[i] ^= 0x55;
            let _ = read(&format, &damaged);
        }
    }

    #[test]
    fn scaling_keeps_the_shape() {
        // 4:3 in 16:9: bars left and right.
        let white = [255; 4].repeat(8 * 6);
        let mut out = vec![9; 32 * 18 * 4];
        Scaler::new((8, 6), (32, 18)).scale(&white, &mut out);
        for row in out.chunks_exact(32 * 4) {
            assert_near(&row[..4 * 4], [0, 0, 0, 255]);
            assert_near(&row[4 * 4..28 * 4], [255; 4]);
            assert_near(&row[28 * 4..], [0, 0, 0, 255]);
        }
        // And the other way around.
        let white = [255; 4].repeat(16 * 9);
        let mut out = vec![9; 8 * 6 * 4];
        Scaler::new((16, 9), (8, 6)).scale(&white, &mut out);
        let is_white: Vec<bool> = out.chunks_exact(8 * 4).map(|r| r[0] == 255).collect();
        assert_eq!(is_white, [false, true, true, true, true, false]);
    }

    #[test]
    fn scaling_interpolates_and_keeps_same_sizes_as_they_are() {
        let picture: Vec<u8> = (0..4 * 4)
            .flat_map(|i| [i * 10, 255 - i * 10, i, 255])
            .collect();
        let mut same = vec![0; picture.len()];
        Scaler::new((4, 4), (4, 4)).scale(&picture, &mut same);
        assert_eq!(same, picture);

        let picture = [[0, 0, 0, 255], [200, 100, 50, 255]].concat().repeat(2);
        let mut out = vec![0; 8 * 8 * 4];
        Scaler::new((2, 2), (8, 8)).scale(&picture, &mut out);
        let blue: Vec<u8> = out[..32].chunks_exact(4).map(|p| p[0]).collect();
        assert!(
            blue.is_sorted() && blue[0] == 0 && blue[7] == 200,
            "{blue:?}"
        );
        assert!(blue[3] > 50 && blue[4] < 150, "{blue:?}");

        // Sizes at the edge of what is possible.
        for (from, to) in [((1, 1), (6, 4)), ((2, 2), (1, 1)), ((300, 2), (4, 4))] {
            let picture = [7, 7, 7, 255].repeat(from.0 * from.1);
            let mut out = vec![0; to.0 * to.1 * 4];
            Scaler::new(from, to).scale(&picture, &mut out);
            assert!(out.chunks_exact(4).all(|p| p[3] == 255));
        }
    }

    #[test]
    fn yuy2_has_the_colors_and_leaves_the_end_of_rows_alone() {
        for ([y, u, v], color) in COLORS {
            let mut out = vec![99; 10 * 2];
            write_yuy2(&color.repeat(4 * 2), 4, &mut out, 10);
            for row in out.chunks_exact(10) {
                for (actual, expected) in row.iter().zip([y, u, y, v, y, u, y, v]) {
                    assert!(actual.abs_diff(expected) <= 1, "{row:?}");
                }
                assert_eq!(row[8..], [99, 99]);
            }
        }
    }

    #[test]
    fn rows_are_copied_to_any_stride() {
        let picture: Vec<u8> = (0..16).collect();
        let mut out = vec![99; 12 + 8];
        copy_rows(&picture, &mut out, 12, 8);
        assert_eq!(out[..8], picture[..8]);
        assert_eq!(out[8..12], [99; 4]);
        assert_eq!(out[12..], picture[8..]);
        let mut same = vec![0; 16];
        copy_rows(&picture, &mut same, 8, 8);
        assert_eq!(same, picture);
    }
}
