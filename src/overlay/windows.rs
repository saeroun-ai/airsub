//! Windows: a layered window updated with `UpdateLayeredWindow`, which sets its place, size and per-pixel alpha at once.

use std::ffi::c_void;

use anyhow::{Context, Result, bail, ensure};
use tiny_skia::Pixmap;
use windows::Win32::Foundation::{COLORREF, HWND, POINT, SIZE};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush,
    HBITMAP, HDC, HGDIOBJ, SelectObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GWL_STYLE, HWND_TOPMOST, SW_HIDE, SW_SHOWNOACTIVATE, SWP_FRAMECHANGED,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos, ShowWindow, ULW_ALPHA,
    UpdateLayeredWindow, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
    WS_POPUP,
};
#[cfg(target_pointer_width = "64")]
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowLongPtrW as get_window_long, SetWindowLongPtrW as set_window_long,
};
#[cfg(target_pointer_width = "32")]
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowLongW as get_window_long, SetWindowLongW as set_window_long,
};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::monitor::MonitorHandle;
use winit::platform::windows::WindowAttributesExtWindows;
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::Window;

use super::{Controller, Monitor, OverlayWindow, winit_loop};
use crate::config::OverlayConfig;
use crate::position::Position;
use crate::render::copy_bgra;

pub fn run(config: &OverlayConfig, controller: Controller) -> Result<()> {
    let event_loop = EventLoop::new().context("cannot start the window event loop")?;
    winit_loop::run(event_loop, controller, |event_loop| {
        LayeredWindow::new(event_loop, config.clone())
    })
}

struct LayeredWindow {
    config: OverlayConfig,
    /// Owns the window. None of its methods that change the style may be called: winit would drop ours.
    window: Window,
    hwnd: HWND,
    monitor: Option<MonitorHandle>,
    canvas: Option<Canvas>,
    visible: bool,
}

impl LayeredWindow {
    fn new(event_loop: &ActiveEventLoop, config: OverlayConfig) -> Result<Self> {
        let attributes = Window::default_attributes()
            .with_title("airsub")
            .with_visible(false)
            .with_active(false)
            .with_decorations(false)
            .with_undecorated_shadow(false)
            .with_resizable(false)
            .with_skip_taskbar(true)
            .with_drag_and_drop(false);
        let window = event_loop.create_window(attributes)?;
        let RawWindowHandle::Win32(handle) = window.window_handle()?.as_raw() else {
            bail!("winit did not create a Win32 window");
        };
        let hwnd = HWND(handle.hwnd.get() as *mut c_void);
        // Not clickable, never activated, and not in the taskbar or in Alt+Tab. SetWindowPos adds WS_EX_TOPMOST.
        let ex_style = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
        // SAFETY: the window exists and belongs to this thread.
        unsafe {
            set_window_long(hwnd, GWL_STYLE, WS_POPUP.0 as _);
            set_window_long(hwnd, GWL_EXSTYLE, ex_style.0 as _);
            ensure!(
                get_window_long(hwnd, GWL_EXSTYLE) as u32 & ex_style.0 == ex_style.0,
                "Windows refused the overlay window style"
            );
            SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            )?;
        }
        Ok(Self {
            config,
            window,
            hwnd,
            monitor: None,
            canvas: None,
            visible: false,
        })
    }
}

impl OverlayWindow for LayeredWindow {
    fn monitor(&mut self) -> Option<Monitor> {
        self.monitor = winit_loop::find_monitor(&self.window, &self.config.monitor);
        let monitor = self.monitor.as_ref()?;
        let size = monitor.size();
        Some(Monitor {
            width: size.width,
            height: size.height,
            scale: monitor.scale_factor() as f32,
        })
    }

    fn present(&mut self, image: &Pixmap, position: Position, opacity: f32) -> Result<()> {
        let Some(monitor) = &self.monitor else {
            return Ok(());
        };
        let size = (image.width() as i32, image.height() as i32);
        if self.canvas.as_ref().is_none_or(|c| c.size != size) {
            self.canvas = None; // frees the old one first
            self.canvas = Some(Canvas::new(size)?);
        }
        let Some(canvas) = &mut self.canvas else {
            return Ok(());
        };
        copy_bgra(image, opacity, canvas.pixels());

        let (left, top) = position.origin(
            monitor.size().into(),
            (image.width(), image.height()),
            monitor.scale_factor() as f32,
        );
        let place = POINT {
            x: monitor.position().x + left as i32,
            y: monitor.position().y + top as i32,
        };
        let extent = SIZE {
            cx: size.0,
            cy: size.1,
        };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        // SAFETY: the window and the canvas exist, and the pointers are to locals that outlive the calls.
        unsafe {
            UpdateLayeredWindow(
                self.hwnd,
                None,
                Some(&place),
                Some(&extent),
                Some(canvas.dc),
                Some(&POINT { x: 0, y: 0 }),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
            .context("cannot update the overlay window")?;
            if !self.visible {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE); // returns whether it was visible before
                self.visible = true;
            }
            // Other topmost windows may have come up since. Failing here only means staying below them.
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
        Ok(())
    }

    fn hide(&mut self) -> Result<()> {
        // SAFETY: the window exists and belongs to this thread.
        let _ = unsafe { ShowWindow(self.hwnd, SW_HIDE) };
        self.visible = false;
        self.canvas = None;
        Ok(())
    }
}

/// A bitmap in memory, top row first, selected into a device context.
struct Canvas {
    size: (i32, i32),
    dc: HDC,
    bitmap: HBITMAP,
    replaced: HGDIOBJ,
    bits: *mut u8,
}

impl Canvas {
    fn new(size: (i32, i32)) -> Result<Self> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size.0,
                biHeight: -size.1, // top row first
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: `info` and `bits` outlive the calls, and what they create is released on every way out.
        unsafe {
            let dc = CreateCompatibleDC(None);
            ensure!(!dc.is_invalid(), "cannot create a device context");
            let mut bits: *mut c_void = std::ptr::null_mut();
            let bitmap = match CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)
            {
                Ok(bitmap) => bitmap,
                Err(e) => {
                    let _ = DeleteDC(dc);
                    return Err(e).context("cannot create a bitmap for the overlay");
                }
            };
            let replaced = SelectObject(dc, bitmap.into());
            Ok(Self {
                size,
                dc,
                bitmap,
                replaced,
                bits: bits.cast(),
            })
        }
    }

    fn pixels(&mut self) -> &mut [u8] {
        let len = self.size.0 as usize * self.size.1 as usize * 4;
        // SAFETY: a successful CreateDIBSection returned this many bytes, which live as long as the bitmap. GDI is done
        // with them after GdiFlush.
        unsafe {
            let _ = GdiFlush();
            std::slice::from_raw_parts_mut(self.bits, len)
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: created in `new` and not released since.
        unsafe {
            SelectObject(self.dc, self.replaced);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}
