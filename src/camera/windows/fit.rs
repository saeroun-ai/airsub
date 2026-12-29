//! Fits a picture into another size: as large as possible, all of it visible, with black bars if the proportions differ.
//! Also compiled into the filter (`native/windows`).

/// Rows of blue, green, red and anything, somewhere in `bytes`.
pub struct Source<'a> {
    bytes: &'a [u8],
    /// Where the top row starts.
    top: usize,
    /// From one row to the next one below. Negative if the bottom row comes first.
    pitch: isize,
    width: usize,
    height: usize,
}

impl<'a> Source<'a> {
    /// None if a row would be outside `bytes`.
    pub fn new(
        bytes: &'a [u8],
        top: usize,
        pitch: isize,
        width: usize,
        height: usize,
    ) -> Option<Self> {
        let row = width.checked_mul(4)?;
        if width == 0 || height == 0 || pitch.unsigned_abs() < row {
            return None;
        }
        let bottom = top.checked_add_signed(pitch.checked_mul(height as isize - 1)?)?;
        (top.max(bottom).checked_add(row)? <= bytes.len()).then_some(Self {
            bytes,
            top,
            pitch,
            width,
            height,
        })
    }

    fn row(&self, y: usize) -> &'a [u8] {
        let start = self.top.wrapping_add_signed(self.pitch * y as isize);
        &self.bytes[start..start + self.width * 4]
    }
}

/// Keeps its tables and buffers for the next picture of the same size.
#[derive(Default)]
pub struct Fitter {
    /// Widths of the source and of the visible part of the target that `columns` is for.
    widths: (usize, usize),
    /// For each target column: the source column, and how much of the one to its right, out of 256.
    columns: Vec<(u32, u16)>,
    /// Two source rows, already in the width of the target, and which ones.
    rows: [Vec<u8>; 2],
}

impl Fitter {
    /// Fills all of `target`, a picture of `width` pixels per row and `stride` bytes per row, with opaque pixels.
    pub fn fit(
        &mut self,
        source: &Source,
        target: &mut [u8],
        stride: usize,
        width: usize,
        height: usize,
    ) {
        let (inner_width, inner_height) = inner(source.width, source.height, width, height);
        let left = (width - inner_width) / 2;
        let top = (height - inner_height) / 2;
        if (source.width, inner_width) != self.widths {
            self.widths = (source.width, inner_width);
            self.columns = (0..inner_width)
                .map(|x| {
                    let (column, fraction) = position(x, inner_width, source.width);
                    (column as u32, fraction)
                })
                .collect();
        }
        let is_same_size = (inner_width, inner_height) == (source.width, source.height);
        let mut loaded = [usize::MAX; 2];
        for (y, row) in target.chunks_mut(stride).take(height).enumerate() {
            let row = &mut row[..width * 4];
            if y < top || y >= top + inner_height {
                blacken(row);
                continue;
            }
            let (before, rest) = row.split_at_mut(left * 4);
            let (row, after) = rest.split_at_mut(inner_width * 4);
            blacken(before);
            blacken(after);
            if is_same_size {
                copy(source.row(y - top), row);
                continue;
            }
            let (upper, fraction) = position(y - top, inner_height, source.height);
            let lower = (upper + 1).min(source.height - 1);
            if loaded[1] == upper {
                self.rows.swap(0, 1);
                loaded.swap(0, 1);
            }
            for (i, wanted) in [upper, lower].into_iter().enumerate() {
                if loaded[i] != wanted {
                    stretch(source.row(wanted), &self.columns, &mut self.rows[i]);
                    loaded[i] = wanted;
                }
            }
            let [upper, lower] = &self.rows;
            for ((to, &a), &b) in row.iter_mut().zip(upper).zip(lower) {
                *to = mix(a, b, fraction);
            }
        }
    }
}

/// The largest size with the proportions of the source that fits, with bars of the same width on both sides.
fn inner(source_width: usize, source_height: usize, width: usize, height: usize) -> (usize, usize) {
    let scaled = |a: usize, b: usize, c: usize, max: usize| {
        let exact = (a * b + c / 2) / c;
        // Tiny differences in the proportions, such as those of 848x480, are not worth a bar.
        if exact + max / 100 + 2 >= max {
            max
        } else {
            (max - (max - exact).next_multiple_of(2)).max(2)
        }
    };
    if source_width * height >= source_height * width {
        let inner = scaled(source_height, width, source_width, height);
        (width, inner)
    } else {
        let inner = scaled(source_width, height, source_height, width);
        (inner, height)
    }
}

/// The source pixel for the middle of target pixel `i`, and how much of the following one, out of 256.
fn position(i: usize, target: usize, source: usize) -> (usize, u16) {
    let scaled = ((2 * i + 1) * source * 128 / target).saturating_sub(128);
    if scaled / 256 >= source - 1 {
        (source - 1, 0)
    } else {
        (scaled / 256, (scaled % 256) as u16)
    }
}

fn mix(a: u8, b: u8, fraction: u16) -> u8 {
    ((u16::from(a) * (256 - fraction) + u16::from(b) * fraction) >> 8) as u8
}

fn stretch(from: &[u8], columns: &[(u32, u16)], to: &mut Vec<u8>) {
    to.resize(columns.len() * 4, 0);
    let last = from.len() / 4 - 1;
    for (pixel, &(column, fraction)) in to.chunks_exact_mut(4).zip(columns) {
        let left = column as usize;
        let right = (left + 1).min(last);
        let a = &from[left * 4..left * 4 + 4];
        let b = &from[right * 4..right * 4 + 4];
        for i in 0..3 {
            pixel[i] = mix(a[i], b[i], fraction);
        }
        pixel[3] = 255;
    }
}

fn copy(from: &[u8], to: &mut [u8]) {
    for (to, from) in to.chunks_exact_mut(4).zip(from.chunks_exact(4)) {
        to.copy_from_slice(&[from[0], from[1], from[2], 255]);
    }
}

pub fn blacken(row: &mut [u8]) {
    for pixel in row.chunks_exact_mut(4) {
        pixel.copy_from_slice(&[0, 0, 0, 255]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each pixel: column, row, 9, 0.
    fn picture(width: usize, height: usize) -> Vec<u8> {
        (0..width * height)
            .flat_map(|i| [(i % width) as u8, (i / width) as u8, 9, 0])
            .collect()
    }

    fn fit(source: &Source, width: usize, height: usize, padding: usize) -> Vec<[u8; 4]> {
        let stride = width * 4 + padding;
        let mut target = vec![77; stride * height];
        Fitter::default().fit(source, &mut target, stride, width, height);
        let mut pixels = Vec::new();
        for row in target.chunks(stride) {
            pixels.extend(row[..width * 4].as_chunks::<4>().0);
            assert!(row[width * 4..].iter().all(|&b| b == 77));
        }
        pixels
    }

    #[test]
    fn same_size_is_a_copy_in_either_row_order() {
        let bytes = picture(8, 6);
        let source = Source::new(&bytes, 0, 32, 8, 6).unwrap();
        let copied = fit(&source, 8, 6, 12);
        assert_eq!(copied[0], [0, 0, 9, 255]);
        assert_eq!(copied[8 * 5 + 3], [3, 5, 9, 255]);
        let source = Source::new(&bytes, 32 * 5, -32, 8, 6).unwrap();
        let flipped = fit(&source, 8, 6, 0);
        assert_eq!(flipped[0], [0, 5, 9, 255]);
        assert_eq!(flipped[8 * 5 + 3], [3, 0, 9, 255]);
    }

    #[test]
    fn rows_outside_the_memory_are_refused() {
        let bytes = [0; 8 * 4 * 6];
        assert!(Source::new(&bytes, 0, 32, 8, 6).is_some());
        for (top, pitch, width, height) in [
            (4, 32, 8, 6),
            (0, 32, 8, 7),
            (0, 36, 8, 6),
            (0, 28, 8, 6),
            (0, -32, 8, 6),
            (32 * 4, -32, 8, 6),
            (0, 32, 0, 6),
            (0, 32, 8, 0),
            (0, isize::MAX, 8, 6),
            (usize::MAX, 32, 8, 1),
            (0, 32, usize::MAX, 1),
        ] {
            let source = Source::new(&bytes, top, pitch, width, height);
            assert!(source.is_none(), "{top} {pitch} {width} {height}");
        }
    }

    #[test]
    fn other_proportions_get_centered_bars() {
        const BLACK: [u8; 4] = [0, 0, 0, 255];
        let bytes = [200; 40 * 30 * 4];
        let source = Source::new(&bytes, 0, 160, 40, 30).unwrap();
        let wide = fit(&source, 160, 90, 0);
        for row in wide.chunks(160) {
            assert!(row[..20].iter().chain(&row[140..]).all(|p| *p == BLACK));
            assert!(row[20..140].iter().all(|p| *p == [200, 200, 200, 255]));
        }
        let tall = fit(&source, 80, 100, 0);
        for (y, row) in tall.chunks(80).enumerate() {
            let expected = if (20..80).contains(&y) {
                [200, 200, 200, 255]
            } else {
                BLACK
            };
            assert!(row.iter().all(|p| *p == expected), "{y}");
        }
    }

    #[test]
    fn nearly_equal_proportions_get_no_bars() {
        assert_eq!(inner(1920, 1088, 1280, 720), (1280, 720));
        assert_eq!(inner(848, 480, 1280, 720), (1280, 720));
        assert_eq!(inner(1366, 768, 1280, 720), (1280, 720));
        assert_eq!(inner(4096, 16, 16, 16), (16, 2));
    }

    #[test]
    fn scaling_is_smooth_and_keeps_the_ends() {
        let bytes = picture(100, 50);
        let source = Source::new(&bytes, 0, 400, 100, 50).unwrap();
        for (width, height) in [(200, 100), (60, 30), (300, 150), (100, 50)] {
            let scaled = fit(&source, width, height, 4);
            assert!(scaled[0][0] <= 1 && scaled[0][1] <= 1);
            let last = scaled[width * height - 1];
            assert!(last[0] >= 98 && last[1] >= 48, "{last:?}");
            for row in scaled.chunks(width) {
                assert!(row.windows(2).all(|p| p[0][0] <= p[1][0]));
                assert!(row.iter().all(|p| p[2..] == [9, 255]));
            }
            let mut column = scaled.iter().step_by(width);
            assert!(column.by_ref().is_sorted_by_key(|p| p[1]));
        }
    }

    #[test]
    fn a_fitter_can_change_sizes() {
        let mut fitter = Fitter::default();
        for (width, height) in [(4, 2), (64, 36), (2, 64), (16, 16)] {
            let bytes = vec![50; width * height * 4];
            let source = Source::new(&bytes, 0, width as isize * 4, width, height).unwrap();
            let mut target = vec![0; 32 * 18 * 4];
            fitter.fit(&source, &mut target, 32 * 4, 32, 18);
            assert_eq!(target[(9 * 32 + 16) * 4..][..4], [50, 50, 50, 255]);
        }
    }
}
