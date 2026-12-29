//! The picture formats that the camera offers, and the conversion into them.

use crate::protocol::Shape;

/// In units of 100 ns, like all times in DirectShow.
pub const SECOND: i64 = 10_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pixels {
    Nv12,
    Yuy2,
    /// Blue, green, red and an unused byte, bottom row first.
    Rgb32,
}

impl Pixels {
    /// Programs that take the first one get what is cheapest to encode.
    pub const ALL: [Self; 3] = [Self::Nv12, Self::Yuy2, Self::Rgb32];

    pub fn bits(self) -> u16 {
        match self {
            Self::Nv12 => 12,
            Self::Yuy2 => 16,
            Self::Rgb32 => 32,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Format {
    pub pixels: Pixels,
    pub width: u32,
    pub height: u32,
    /// Time per picture.
    pub interval: i64,
}

impl Format {
    /// None for sizes that would need padding or are absurd.
    pub fn new(pixels: Pixels, width: u32, height: u32, interval: i64) -> Option<Self> {
        let is_valid = (16..=4096).contains(&width)
            && (16..=4096).contains(&height)
            && width.is_multiple_of(4)
            && height.is_multiple_of(2);
        // Programs that do not care about the rate leave it at 0.
        let interval = if interval <= 0 { SECOND / 30 } else { interval };
        is_valid.then_some(Self {
            pixels,
            width,
            height,
            interval: interval.clamp(SECOND / 60, SECOND),
        })
    }

    /// Bytes per picture.
    pub fn len(self) -> usize {
        self.width as usize * self.height as usize * usize::from(self.pixels.bits()) / 8
    }

    /// What the camera offers, the best first. `shape` is what airsub is sending at the moment.
    pub fn offered(shape: Option<Shape>) -> Vec<Self> {
        let interval = shape.map_or(0, |s| SECOND / i64::from(s.fps));
        let own = shape.map(|s| (s.width, s.height));
        let usual = [(1280, 720), (1920, 1080), (640, 480), (640, 360)];
        let mut formats = Vec::new();
        for (i, (width, height)) in own.into_iter().chain(usual).enumerate() {
            if i > 0 && Some((width, height)) == own {
                continue;
            }
            let new = |pixels| Self::new(pixels, width, height, interval);
            formats.extend(Pixels::ALL.into_iter().filter_map(new));
        }
        formats
    }

    /// `from`: blue, green, red, alpha from the top left, without gaps. Its size and that of `to` are those of the format;
    /// anything beyond the smaller one is left alone.
    pub fn convert(self, from: &[u8], to: &mut [u8]) {
        let width = self.width as usize;
        let (from, _) = from.as_chunks::<4>();
        let rows = from.chunks_exact(width);
        match self.pixels {
            Pixels::Rgb32 => {
                for (from, to) in rows.zip(to.chunks_exact_mut(width * 4).rev()) {
                    to.copy_from_slice(from.as_flattened());
                }
            }
            Pixels::Yuy2 => {
                for (from, to) in rows.zip(to.chunks_exact_mut(width * 2)) {
                    let pairs = from.as_chunks::<2>().0.iter();
                    for ([a, b], to) in pairs.zip(to.as_chunks_mut::<4>().0) {
                        let [u, v] = chroma(sum(a, b), 1);
                        *to = [luma(a), u, luma(b), v];
                    }
                }
            }
            Pixels::Nv12 => {
                let luma_len = width * self.height as usize;
                let Some((lumas, chromas)) = to.split_at_mut_checked(luma_len) else {
                    return;
                };
                for (from, to) in rows.clone().zip(lumas.chunks_exact_mut(width)) {
                    for (from, to) in from.iter().zip(to) {
                        *to = luma(from);
                    }
                }
                let pairs = from.chunks_exact(width * 2);
                for (from, to) in pairs.zip(chromas.chunks_exact_mut(width)) {
                    let (upper, lower) = from.split_at(width);
                    let upper = upper.as_chunks::<2>().0.iter();
                    let lower = lower.as_chunks::<2>().0;
                    for ((a, b), to) in upper.zip(lower).zip(to.as_chunks_mut::<2>().0) {
                        let (a, b) = (sum(&a[0], &a[1]), sum(&b[0], &b[1]));
                        *to = chroma([a[0] + b[0], a[1] + b[1], a[2] + b[2]], 2);
                    }
                }
            }
        }
    }
}

// BT.601 with the limited range: what programs assume of a DirectShow camera, and what the one of OBS sends as well.

fn luma(&[b, g, r, _]: &[u8; 4]) -> u8 {
    let (b, g, r) = (i32::from(b), i32::from(g), i32::from(r));
    (((66 * r + 129 * g + 25 * b + 128) >> 8) + 16) as u8
}

fn sum(a: &[u8; 4], b: &[u8; 4]) -> [i32; 3] {
    [0, 1, 2].map(|i| i32::from(a[i]) + i32::from(b[i]))
}

/// U and V of the sum of `1 << shift` pixels.
fn chroma([b, g, r]: [i32; 3], shift: i32) -> [u8; 2] {
    let half = 128 << shift;
    let u = ((112 * b - 74 * g - 38 * r + half) >> (8 + shift)) + 128;
    let v = ((112 * r - 94 * g - 18 * b + half) >> (8 + shift)) + 128;
    [u as u8, v as u8]
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHITE: [u8; 4] = [255, 255, 255, 255];
    const BLACK: [u8; 4] = [0, 0, 0, 255];
    const RED: [u8; 4] = [0, 0, 255, 255];

    fn format(pixels: Pixels) -> Format {
        Format::new(pixels, 16, 16, SECOND / 30).unwrap()
    }

    fn converted(pixels: Pixels, picture: &[[u8; 4]]) -> Vec<u8> {
        let format = format(pixels);
        let mut to = vec![99; format.len()];
        format.convert(picture.as_flattened(), &mut to);
        to
    }

    fn filled(color: [u8; 4]) -> Vec<[u8; 4]> {
        vec![color; 16 * 16]
    }

    #[test]
    fn known_colors() {
        for (color, [y, u, v]) in [
            (WHITE, [235, 128, 128]),
            (BLACK, [16, 128, 128]),
            (RED, [82, 90, 240]),
            ([255, 0, 0, 255], [41, 240, 110]),
            ([0, 255, 0, 255], [144, 54, 34]),
        ] {
            let nv12 = converted(Pixels::Nv12, &filled(color));
            assert_eq!(nv12.len(), 16 * 16 * 3 / 2);
            assert!(nv12[..256].iter().all(|&b| b == y), "{color:?}");
            assert!(nv12[256..].as_chunks().0.iter().all(|p| *p == [u, v]));
            let yuy2 = converted(Pixels::Yuy2, &filled(color));
            assert_eq!(yuy2.len(), 16 * 16 * 2);
            assert!(yuy2.as_chunks().0.iter().all(|p| *p == [y, u, y, v]));
        }
    }

    #[test]
    fn rows_are_where_programs_expect_them() {
        let mut picture = filled(BLACK);
        picture[..16].fill(WHITE); // the top row
        picture[16 * 15 + 15] = WHITE; // the bottom right corner
        let nv12 = converted(Pixels::Nv12, &picture);
        assert!(nv12[..16].iter().all(|&y| y == 235));
        assert_eq!((nv12[16], nv12[254], nv12[255]), (16, 16, 235));
        let yuy2 = converted(Pixels::Yuy2, &picture);
        assert_eq!((yuy2[0], yuy2[32], yuy2[510]), (235, 16, 235));
        let rgb = converted(Pixels::Rgb32, &picture);
        assert_eq!(rgb[..4], BLACK);
        assert_eq!(rgb[15 * 4..16 * 4], WHITE);
        assert!(rgb[15 * 16 * 4..].as_chunks().0.iter().all(|p| *p == WHITE));
    }

    #[test]
    fn neighbors_share_the_average_color() {
        let mut picture = filled(BLACK);
        picture[0] = RED;
        let yuy2 = converted(Pixels::Yuy2, &picture);
        assert_eq!(yuy2[..4], [82, 109, 16, 184]);
        let nv12 = converted(Pixels::Nv12, &picture);
        assert_eq!(nv12[256..260], [119, 156, 128, 128]);
    }

    #[test]
    fn short_buffers_do_not_panic() {
        for pixels in Pixels::ALL {
            let picture = filled(WHITE);
            let format = format(pixels);
            for len in [0, 10, 300] {
                format.convert(picture.as_flattened(), &mut vec![0; len]);
                format.convert(&picture.as_flattened()[..len], &mut vec![0; format.len()]);
            }
        }
    }

    #[test]
    fn offers_the_size_of_airsub_first_and_every_size_once() {
        let sizes = |shape| {
            let mut sizes: Vec<_> = Format::offered(shape)
                .iter()
                .map(|f| (f.width, f.height))
                .collect();
            assert_eq!(sizes.len() % 3, 0);
            sizes.dedup();
            sizes
        };
        assert_eq!(sizes(None)[0], (1280, 720));
        let full_hd = Shape::new(1920, 1080, 60);
        assert_eq!(sizes(full_hd)[..2], [(1920, 1080), (1280, 720)]);
        assert_eq!(sizes(full_hd).len(), 4);
        assert_eq!(Format::offered(full_hd)[0].interval, SECOND / 60);
        assert_eq!(sizes(Shape::new(800, 600, 30)).len(), 5);
        // Would need padding, so the filter scales it to one of the usual sizes.
        assert_eq!(sizes(Shape::new(854, 480, 30)), sizes(None));
    }

    #[test]
    fn rates_and_sizes_are_limited() {
        let interval = |i| Format::new(Pixels::Nv12, 640, 480, i).unwrap().interval;
        assert_eq!(interval(0), SECOND / 30);
        assert_eq!(interval(1), SECOND / 60);
        assert_eq!(interval(i64::MAX), SECOND);
        for (width, height) in [(0, 0), (642, 480), (640, 481), (8192, 480), (8, 8)] {
            assert_eq!(Format::new(Pixels::Nv12, width, height, 0), None);
        }
    }
}
