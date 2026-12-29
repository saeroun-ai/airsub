//! Blends the subtitles into camera pictures. The subtitles are drawn when their text changes; here, a finished image is
//! only laid over the part of each picture that it covers.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use tiny_skia::Pixmap;

use crate::position::Position;
use crate::render::{copy_bgra, crop};

/// A finished image of the subtitles, its place in the picture, and when it goes away.
pub struct Caption {
    /// Rows of premultiplied blue, green, red and alpha.
    pixels: Vec<u8>,
    width: usize,
    left: usize,
    top: usize,
    fade_at: Instant,
    fade: Duration,
}

impl Caption {
    /// `image` may have empty sides. None: it is empty altogether. It fades out from `fade_at` on, whether or not anybody
    /// says so again.
    pub fn new(
        image: &Pixmap,
        position: Position,
        frame: (u32, u32),
        scale: f32,
        fade_at: Instant,
        fade: Duration,
    ) -> Option<Self> {
        let image = crop(image)?;
        let size = (image.width(), image.height());
        let (left, top) = position.origin(frame, size, scale);
        let mut pixels = vec![0; image.data().len()];
        copy_bgra(&image, 1.0, &mut pixels);
        Some(Self {
            pixels,
            width: size.0 as usize,
            left: left as usize,
            top: top as usize,
            fade_at,
            fade,
        })
    }

    /// 0 to 255.
    fn opacity(&self, now: Instant) -> u32 {
        let faded = now.saturating_duration_since(self.fade_at);
        if now < self.fade_at {
            255
        } else if faded >= self.fade {
            0
        } else {
            255 - (faded.as_secs_f32() / self.fade.as_secs_f32() * 255.0) as u32
        }
    }

    /// `stride` is the length of a row in bytes, and only the first `width` pixels of it are the picture's. Its alpha
    /// stays as it is.
    fn draw(&self, picture: &mut [u8], stride: usize, width: usize, now: Instant) {
        let opacity = self.opacity(now);
        let columns = self.width.min(width.saturating_sub(self.left));
        if opacity == 0 || columns == 0 || stride < width * 4 {
            return;
        }
        let rows = picture.chunks_mut(stride).skip(self.top);
        for (under, over) in rows.zip(self.pixels.chunks_exact(self.width * 4)) {
            let Some(under) = under.get_mut(self.left * 4..(self.left + columns) * 4) else {
                return; // the last row is incomplete
            };
            for (under, over) in under.chunks_exact_mut(4).zip(over.chunks_exact(4)) {
                match over[3] {
                    0 => {}
                    255 if opacity == 255 => under[..3].copy_from_slice(&over[..3]),
                    alpha => {
                        let rest = 255 - share(alpha, opacity);
                        for (under, over) in under[..3].iter_mut().zip(over) {
                            *under = (share(*over, opacity) + share(*under, rest)) as u8;
                        }
                    }
                }
            }
        }
    }
}

/// `value` times `of` 255ths, rounded.
fn share(value: u8, of: u32) -> u32 {
    (u32::from(value) * of + 127) / 255
}

/// The current subtitles, from the thread that draws them to the camera's. Holds one image: the latest.
#[derive(Default)]
pub struct Captions(Mutex<Option<Arc<Caption>>>);

impl Captions {
    /// None: no subtitles.
    pub fn set(&self, caption: Option<Caption>) {
        let caption = caption.map(Arc::new);
        let old = std::mem::replace(&mut *self.lock(), caption);
        drop(old); // after the lock: freeing a large image takes a moment
    }

    /// Draws them into a picture that is `width` pixels wide.
    pub fn draw(&self, picture: &mut [u8], stride: usize, width: usize, now: Instant) {
        let caption = self.lock().clone();
        if let Some(caption) = caption {
            caption.draw(picture, stride, width, now);
        }
    }

    fn lock(&self) -> MutexGuard<'_, Option<Arc<Caption>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::position::Vertical;
    use tiny_skia::PremultipliedColorU8;

    const FADE: Duration = Duration::from_millis(100);

    /// Three pixels in a row, with an empty one on either side: opaque, half transparent red, and empty.
    fn image() -> Pixmap {
        let mut image = Pixmap::new(5, 1).unwrap();
        let color = |r, g, b, a| PremultipliedColorU8::from_rgba(r, g, b, a).unwrap();
        image.pixels_mut()[1] = color(10, 20, 30, 255);
        image.pixels_mut()[2] = color(128, 0, 0, 128);
        image
    }

    fn at(x: f32, y: f32) -> Position {
        Position {
            x,
            y: Vertical::At(y),
        }
    }

    fn caption(position: Position, frame: (u32, u32), fade_at: Instant) -> Caption {
        Caption::new(&image(), position, frame, 1.0, fade_at, FADE).unwrap()
    }

    #[test]
    fn blends_only_its_own_pixels_and_keeps_alpha_and_padding() {
        let now = Instant::now();
        // Four by two pixels, with four bytes behind each row. The last row has none, as in some buffers.
        let (stride, width) = (20, 4);
        let mut picture = vec![100; stride + width * 4];
        let before = picture.clone();
        caption(at(1.0, 1.0), (4, 2), now + FADE).draw(&mut picture, stride, width, now);
        // Without the empty sides, the image is two pixels wide, at the right end of the second row.
        let (untouched, drawn) = picture.split_at(stride + 2 * 4);
        assert_eq!(untouched, &before[..stride + 2 * 4]);
        assert_eq!(drawn, [30, 20, 10, 100, 50, 50, 178, 100]);
    }

    #[test]
    fn fades_out_by_itself() {
        let start = Instant::now();
        let captions = Captions::default();
        captions.set(Some(caption(at(0.0, 0.0), (2, 1), start)));
        let draw = |at| {
            let mut picture = [100; 8];
            captions.draw(&mut picture, 8, 2, at);
            picture
        };
        assert_eq!(draw(start)[..4], [30, 20, 10, 100]);
        let half = draw(start + FADE / 2);
        assert!((60..70).contains(&half[0]), "{half:?}");
        assert_eq!(draw(start + FADE), [100; 8]);
        assert_eq!(draw(start + FADE * 1000), [100; 8]);
        captions.set(Some(caption(at(0.0, 0.0), (2, 1), start + FADE)));
        assert_ne!(draw(start), [100; 8]);
        captions.set(None);
        assert_eq!(draw(start), [100; 8]);
    }

    #[test]
    fn no_fade_time_is_not_a_division_by_zero() {
        let now = Instant::now();
        let caption =
            Caption::new(&image(), at(0.0, 0.0), (9, 9), 1.0, now, Duration::ZERO).unwrap();
        assert_eq!(caption.opacity(now), 0);
        assert_eq!(caption.opacity(now - FADE), 255);
    }

    #[test]
    fn pictures_smaller_than_expected_are_clipped() {
        let now = Instant::now();
        let caption = caption(at(1.0, 1.0), (100, 100), now + FADE);
        for (width, height) in [(0, 0), (1, 1), (99, 100), (100, 99), (100, 100)] {
            let mut picture = vec![0; width * height * 4];
            caption.draw(&mut picture, (width * 4).max(1), width, now);
            let drawn = picture.iter().any(|&b| b > 0);
            assert_eq!(drawn, height == 100, "{width}x{height}");
        }
    }

    #[test]
    fn an_empty_image_is_no_caption() {
        let now = Instant::now();
        let empty = Pixmap::new(4, 4).unwrap();
        assert!(Caption::new(&empty, at(0.5, 0.5), (9, 9), 1.0, now, FADE).is_none());
    }
}
