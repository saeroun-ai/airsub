//! Puts pictures into buffers whose rows may be further apart than they are long. Does not depend on Windows.

use crate::fit::{Fitter, Source, blacken};
use crate::format::{Format, Pixels, SECOND};
use crate::protocol::Picture;

/// Whole pictures per second. The interval of a format is rounded, this is not.
pub fn rate(format: Format) -> u32 {
    ((SECOND + format.interval / 2) / format.interval) as u32
}

/// Bytes per row, the same in both planes of NV12.
pub fn row_len(format: Format) -> usize {
    let width = format.width as usize;
    match format.pixels {
        Pixels::Nv12 => width,
        Pixels::Yuy2 => width * 2,
        Pixels::Rgb32 => width * 4,
    }
}

/// Bytes from the first to the last one of a picture in a buffer. None if the rows would overlap.
pub fn len_with_pitch(format: Format, pitch: usize) -> Option<usize> {
    let row = row_len(format);
    if pitch < row {
        return None;
    }
    // The second plane of NV12 follows the first one, with half as many rows.
    let rows = format.len() / row;
    pitch.checked_mul(rows - 1)?.checked_add(row)
}

/// Keeps its buffers for the next picture.
#[derive(Default)]
pub struct Painter {
    fitter: Fitter,
    /// In the size of the format, if airsub's picture has another one.
    scaled: Vec<u8>,
    /// Without gaps, if the buffer has some.
    packed: Vec<u8>,
}

impl Painter {
    /// Fills a buffer with the picture, or a dark one. False if the buffer is too small, which then stays as it is.
    pub fn paint(
        &mut self,
        format: Format,
        picture: Option<&Picture>,
        to: &mut [u8],
        pitch: usize,
    ) -> bool {
        let Some(to) = len_with_pitch(format, pitch).and_then(|len| to.get_mut(..len)) else {
            return false;
        };
        let (width, height) = (format.width as usize, format.height as usize);
        let from = match picture {
            Some(picture) if (picture.width, picture.height) == (width, height) => picture.bytes(),
            _ => {
                self.scale(picture, width, height);
                &self.scaled
            }
        };
        let row = row_len(format);
        if pitch == row {
            format.convert(from, to);
            return true;
        }
        self.packed.resize(format.len(), 0);
        format.convert(from, &mut self.packed);
        for (from, to) in self.packed.chunks_exact(row).zip(to.chunks_mut(pitch)) {
            to[..row].copy_from_slice(from);
        }
        true
    }

    fn scale(&mut self, picture: Option<&Picture>, width: usize, height: usize) {
        let stride = width * 4;
        self.scaled.resize(stride * height, 0);
        let source = picture.and_then(|p| {
            let pitch = p.width as isize * 4;
            Source::new(p.bytes(), 0, pitch, p.width, p.height)
        });
        match source {
            Some(source) => {
                self.fitter
                    .fit(&source, &mut self.scaled, stride, width, height);
            }
            None => blacken(&mut self.scaled),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{Reader, Shape, Status, Writer};

    /// Each row in another shade of gray.
    fn picture(shape: Shape) -> Picture {
        let mut memory = vec![0u64; shape.memory_len().div_ceil(8)];
        let at = memory.as_mut_ptr().cast::<u8>();
        let mut picture = Picture::default();
        // SAFETY: aligned, large enough, and used by one after the other.
        unsafe {
            let mut writer = Writer::new(at, shape, 0);
            let number = writer.draw(|pixels| {
                for (y, row) in pixels.chunks_exact_mut(shape.stride()).enumerate() {
                    row.fill(y as u8 * 16);
                }
            });
            writer.publish(number, 0);
            let mut reader = Reader::new(at, memory.len() * 8).unwrap();
            assert_eq!(reader.read(0, &mut picture), Status::New);
        }
        picture
    }

    fn format(pixels: Pixels, width: u32, height: u32) -> Format {
        Format::new(pixels, width, height, 0).unwrap()
    }

    #[test]
    fn gaps_between_rows_change_nothing_else() {
        let picture = picture(Shape::new(32, 16, 30).unwrap());
        for pixels in [Pixels::Nv12, Pixels::Yuy2] {
            // Also with a picture that has to be scaled.
            for (width, height) in [(32, 16), (64, 48)] {
                let format = format(pixels, width, height);
                let row = row_len(format);
                let mut painter = Painter::default();
                let mut packed = vec![0; format.len()];
                assert!(painter.paint(format, Some(&picture), &mut packed, row));
                assert!(packed.iter().any(|&b| b > 128));

                let pitch = row + 20;
                let mut padded = vec![77; len_with_pitch(format, pitch).unwrap() + 9];
                assert!(painter.paint(format, Some(&picture), &mut padded, pitch));
                let mut count = 0;
                for (to, from) in padded.chunks(pitch).zip(packed.chunks(row)) {
                    assert_eq!(to[..row], *from);
                    assert!(to[row..].iter().all(|&b| b == 77));
                    count += 1;
                }
                assert_eq!(count, format.len() / row);
            }
        }
    }

    /// The luma of each row. Fails if a row has several, or anything has a color.
    fn shades(pixels: Pixels, bytes: &[u8], row: usize, pitch: usize, height: usize) -> Vec<u8> {
        let mut shades = Vec::new();
        for (y, bytes) in bytes.chunks(pitch).enumerate() {
            let bytes = &bytes[..row];
            if pixels == Pixels::Nv12 && y >= height {
                assert!(bytes.iter().all(|&b| b == 128), "colors in row {y}");
                continue;
            }
            let shade = bytes[0];
            for (x, &b) in bytes.iter().enumerate() {
                let color = pixels == Pixels::Yuy2 && x % 2 == 1;
                assert_eq!(b, if color { 128 } else { shade }, "byte {x} of row {y}");
            }
            shades.push(shade);
        }
        shades
    }

    #[test]
    fn every_row_gets_its_own_shade() {
        let picture = picture(Shape::new(32, 16, 30).unwrap());
        for pixels in [Pixels::Nv12, Pixels::Yuy2] {
            for gap in [0, 20] {
                let paint = |width: usize, height: usize| {
                    let (row, rows) = match pixels {
                        Pixels::Nv12 => (width, height * 3 / 2),
                        _ => (width * 2, height),
                    };
                    let pitch = row + gap;
                    let mut to = vec![77; pitch * rows];
                    let format = format(pixels, width as u32, height as u32);
                    assert!(Painter::default().paint(format, Some(&picture), &mut to, pitch));
                    let shades = shades(pixels, &to, row, pitch, height);
                    assert_eq!(shades.len(), height);
                    shades
                };

                let same = paint(32, 16);
                let expected: Vec<u8> = (0..16u32)
                    .map(|y| (((220 * (y * 16) + 128) >> 8) + 16) as u8)
                    .collect();
                assert_eq!(same, expected);
                assert_eq!((same[0], same[15]), (16, 222));

                // Twice as large, between two black bars.
                let scaled = paint(64, 48);
                assert_eq!(scaled[..8], [16; 8]);
                assert_eq!(scaled[40..], [16; 8]);
                let shown = &scaled[8..40];
                assert!(shown.is_sorted(), "{shown:?}");
                assert_eq!((shown[0], shown[31]), (16, 222));
            }
        }
    }

    #[test]
    fn colors_of_nv12_start_below_the_padded_rows() {
        let format = format(Pixels::Nv12, 16, 16);
        let mut to = vec![0; 24 * 24];
        assert!(Painter::default().paint(format, None, &mut to, 24));
        assert_eq!(
            (to[24 * 15], to[24 * 15 + 15], to[24 * 15 + 16]),
            (16, 16, 0)
        );
        assert_eq!((to[24 * 16], to[24 * 23 + 15]), (128, 128));
    }

    #[test]
    fn small_buffers_are_refused_and_left_alone() {
        for pixels in [Pixels::Nv12, Pixels::Yuy2] {
            let format = format(pixels, 16, 16);
            let row = row_len(format);
            for (missing, pitch) in [(1, row), (1, row + 8), (0, row - 1), (0, usize::MAX)] {
                let len = len_with_pitch(format, pitch).unwrap_or(4096).min(4096);
                let mut to = vec![77; len - missing];
                assert!(!Painter::default().paint(format, None, &mut to, pitch));
                assert!(to.iter().all(|&b| b == 77));
            }
        }
    }

    #[test]
    fn rates_are_exact() {
        for fps in 1..=60 {
            let shape = Shape::new(640, 480, fps);
            assert!(Format::offered(shape).iter().all(|f| rate(*f) == fps));
        }
        assert_eq!(rate(Format::offered(Shape::new(640, 480, 240))[0]), 60);
    }
}
