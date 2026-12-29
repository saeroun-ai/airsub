//! The icon of the editor's window. The overlay has none: it is in no taskbar and not in the Dock. All pictures are part of
//! the program, so it can be moved anywhere.

use winit::event_loop::ActiveEventLoop;
use winit::window::WindowAttributes;

/// X11 gets the picture. Wayland has no way to send one: the compositor looks for a desktop entry with the name of the
/// window, which is assets/airsub.desktop.
#[cfg(target_os = "linux")]
pub fn add(attributes: WindowAttributes, _: &ActiveEventLoop) -> WindowAttributes {
    use winit::platform::x11::WindowAttributesExtX11;
    use winit::window::Icon;

    let icon = Icon::from_rgba(picture::RGBA.to_vec(), picture::SIZE, picture::SIZE);
    attributes
        .with_name("airsub", "airsub") // Wayland uses it too
        .with_window_icon(icon.ok())
}

/// From the resource that build.rs puts into airsub.exe. A debug build may lack it.
#[cfg(target_os = "windows")]
pub fn add(attributes: WindowAttributes, event_loop: &ActiveEventLoop) -> WindowAttributes {
    use winit::dpi::LogicalSize;
    use winit::platform::windows::{IconExtWindows, WindowAttributesExtWindows};
    use winit::window::Icon;

    let scale = event_loop
        .primary_monitor()
        .map_or(1.0, |monitor| monitor.scale_factor());
    let icon = |size: u32| {
        let size = LogicalSize::new(size, size).to_physical(scale);
        Icon::from_resource(1, Some(size)).ok()
    };
    attributes
        .with_window_icon(icon(16))
        .with_taskbar_icon(icon(32))
}

/// Windows have no icon on macOS, but airsub is in the Dock while the editor is open.
#[cfg(target_os = "macos")]
pub fn add(attributes: WindowAttributes, _: &ActiveEventLoop) -> WindowAttributes {
    use objc2::{AllocAnyThread, MainThreadMarker};
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::NSData;

    let data = NSData::with_bytes(include_bytes!("../../assets/airsub.png"));
    if let Some(main_thread) = MainThreadMarker::new()
        && let Some(image) = NSImage::initWithData(NSImage::alloc(), &data)
    {
        // SAFETY: there is an image.
        unsafe {
            NSApplication::sharedApplication(main_thread).setApplicationIconImage(Some(&image))
        };
    }
    attributes
}

#[cfg(target_os = "linux")]
mod picture {
    pub const SIZE: u32 = 64;
    const BYTES: usize = (SIZE * SIZE * 4) as usize;

    pub static RGBA: [u8; BYTES] = from_ico(include_bytes!("../../assets/airsub.ico"));

    /// Runs while airsub is compiled, so neither the other sizes nor a decoder become part of the program.
    const fn from_ico(ico: &[u8]) -> [u8; BYTES] {
        let count = ico[4] as usize; // more than 255 pictures would be odd
        let mut entry = 0;
        while entry < count && ico[6 + entry * 16] as u32 != SIZE {
            entry += 1;
        }
        assert!(entry < count, "airsub.ico has no picture of this size");
        let at = 6 + entry * 16 + 12;
        let start = u32::from_le_bytes([ico[at], ico[at + 1], ico[at + 2], ico[at + 3]]) as usize;
        // BITMAPINFOHEADER: its size, biBitCount and biCompression.
        assert!(
            ico[start] == 40 && ico[start + 14] == 32 && ico[start + 16] == 0,
            "the picture of this size in airsub.ico is not an uncompressed 32-bit bitmap"
        );

        let stride = SIZE as usize * 4;
        let mut rgba = [0; BYTES];
        let mut to = 0;
        while to < BYTES {
            // BGRA, and the bottom row comes first.
            let from = start + 40 + (SIZE as usize - 1 - to / stride) * stride + to % stride;
            rgba[to] = ico[from + 2];
            rgba[to + 1] = ico[from + 1];
            rgba[to + 2] = ico[from];
            rgba[to + 3] = ico[from + 3];
            to += 4;
        }
        rgba
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// Swapped colors, a flipped picture or a wrong offset would all show here.
        #[test]
        fn the_window_icon_looks_like_the_png() {
            let png = include_bytes!("../../assets/airsub.png");
            let png = tiny_skia::Pixmap::decode_png(png).unwrap();
            assert_eq!(png.width(), png.height());
            let step = png.width() / SIZE;
            let mut difference = 0;
            for (i, icon) in RGBA.chunks_exact(4).enumerate() {
                let (left, top) = (i as u32 % SIZE * step, i as u32 / SIZE * step);
                let mut sum = [0; 4];
                for (x, y) in (0..step * step).map(|n| (left + n % step, top + n / step)) {
                    let pixel = png.pixel(x, y).unwrap();
                    let channels = [pixel.red(), pixel.green(), pixel.blue(), pixel.alpha()];
                    for (sum, channel) in sum.iter_mut().zip(channels) {
                        *sum += u32::from(channel);
                    }
                }
                let alpha = u32::from(icon[3]);
                for (channel, sum) in sum.into_iter().enumerate() {
                    let value = u32::from(icon[channel]);
                    let value = if channel == 3 {
                        alpha
                    } else {
                        value * alpha / 255
                    };
                    difference += value.abs_diff(sum / (step * step));
                }
            }
            let average = f64::from(difference) / BYTES as f64;
            assert!(average < 4.0, "differs by {average} on average");
        }
    }
}
