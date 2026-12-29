//! X11: a window with a 32-bit visual, which a compositing manager blends by each pixel's alpha.
//!
//! It is override-redirect: the window manager does not manage it, so it is on all workspaces, never gets the focus and
//! is not in the taskbar. winit finds the visual and the monitors, runs the event loop, and is the only one to map and
//! unmap the window: it takes a window back off the screen that it did not map itself. Place, stacking and shape go
//! through a connection of our own. softbuffer draws through the same one, so an image never overtakes the size it is
//! made for.
//!
//! softbuffer's documentation reserves the top byte of a pixel and promises nothing about alpha. What this file relies on
//! is the X11 backend of exactly version 0.4.8: it accepts visuals of depth 32 and hands the 32 bits of each pixel to the
//! server as they are, as a ZPixmap of the window's depth, through shared memory or in the request. Hence the exact
//! version in Cargo.toml and the check for depth 32 below. Read `backends/x11.rs` again before changing either.

use std::num::NonZeroU32;
use std::ptr::NonNull;
use std::rc::Rc;

use anyhow::{Context, Result, anyhow, bail, ensure};
use softbuffer::{SoftBufferError, Surface};
use tiny_skia::Pixmap;
use winit::dpi::PhysicalSize;
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::monitor::MonitorHandle;
use winit::platform::x11::{EventLoopBuilderExtX11, WindowAttributesExtX11, WindowType};
use winit::raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, RawWindowHandle,
    XcbDisplayHandle,
};
use winit::window::Window;
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::shape::{ConnectionExt as _, SK, SO};
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ChangeWindowAttributesAux, ClipOrdering, ConfigureWindowAux,
    ConnectionExt as _, Gravity, PropMode, StackMode,
};
use x11rb::wrapper::ConnectionExt as _;
use x11rb::xcb_ffi::XCBConnection;

use super::{Controller, Monitor, OverlayWindow, winit_loop};
use crate::config::OverlayConfig;
use crate::position::Position;
use crate::render::copy_argb;

pub fn run(config: &OverlayConfig, controller: Controller) -> Result<()> {
    let event_loop = EventLoop::builder()
        .with_x11()
        .with_any_thread(cfg!(test))
        .build()
        .context("cannot connect to the X11 display; check DISPLAY")?;
    winit_loop::run(event_loop, controller, |event_loop| {
        X11Overlay::new(event_loop, config.clone())
    })
}

/// Our connection, in the form softbuffer wants. It keeps the connection open for as long as softbuffer uses it.
struct Display {
    connection: Rc<XCBConnection>,
    screen: i32,
}

impl HasDisplayHandle for Display {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        let connection = NonNull::new(self.connection.get_raw_xcb_connection());
        let handle = XcbDisplayHandle::new(connection, self.screen);
        // SAFETY: the connection is open for as long as `self` exists, which the handle borrows.
        Ok(unsafe { DisplayHandle::borrow_raw(handle.into()) })
    }
}

struct X11Overlay {
    config: OverlayConfig,
    /// Owns the X window.
    surface: Surface<Display, Window>,
    id: u32,
    connection: Rc<XCBConnection>,
    net_wm_state: Atom,
    net_wm_state_above: Atom,
    monitor: Option<MonitorHandle>,
    visible: bool,
}

impl X11Overlay {
    fn new(event_loop: &ActiveEventLoop, config: OverlayConfig) -> Result<Self> {
        let attributes = Window::default_attributes()
            .with_title("airsub")
            .with_name("airsub", "airsub")
            .with_inner_size(PhysicalSize::new(1, 1))
            .with_visible(false)
            .with_active(false)
            .with_decorations(false)
            .with_transparent(true)
            .with_override_redirect(true)
            .with_x11_window_type(vec![WindowType::Notification]);
        let window = event_loop.create_window(attributes)?;
        let id = match window.window_handle()?.as_raw() {
            RawWindowHandle::Xlib(h) => u32::try_from(h.window)?,
            RawWindowHandle::Xcb(h) => h.window.get(),
            _ => bail!("winit did not create an X11 window"),
        };

        let (connection, screen) = XCBConnection::connect(None)?;
        ensure!(
            connection.get_geometry(id)?.reply()?.depth == 32,
            "this X server has no 32-bit visual, so windows cannot be translucent"
        );
        let atom = |name: &str| -> Result<Atom> {
            Ok(connection
                .intern_atom(false, name.as_bytes())?
                .reply()?
                .atom)
        };
        let manager = atom(&format!("_NET_WM_CM_S{screen}"))?;
        if connection.get_selection_owner(manager)?.reply()?.owner == x11rb::NONE {
            log::warn!(
                "no compositing manager is running: the area around the subtitles will be black. Turn on compositing in \
                 the desktop settings, or run one such as picom"
            );
        }

        // No input region: clicks and drags reach what is below.
        connection.shape_query_version()?.reply().context(
            "the X server lacks the SHAPE extension, so the overlay cannot be click-through",
        )?;
        connection
            .shape_rectangles(SO::SET, SK::INPUT, ClipOrdering::UNSORTED, id, 0, 0, &[])?
            .check()?;
        // winit offers every window as a drop target.
        connection
            .delete_property(id, atom("XdndAware")?)?
            .check()?;
        // Transparent until there is an image. While it changes size, new parts are transparent and old ones stay.
        let attributes = ChangeWindowAttributesAux::new()
            .background_pixel(0)
            .bit_gravity(Gravity::NORTH);
        connection
            .change_window_attributes(id, &attributes)?
            .check()?;
        let net_wm_state = atom("_NET_WM_STATE")?;
        let net_wm_state_above = atom("_NET_WM_STATE_ABOVE")?;

        let connection = Rc::new(connection);
        let display = Display {
            connection: connection.clone(),
            screen: i32::try_from(screen)?,
        };
        // Refuses visuals whose colors are not where it puts them.
        let context = softbuffer::Context::new(display).map_err(drawing_failed)?;
        let surface = Surface::new(&context, window).map_err(drawing_failed)?;
        Ok(Self {
            config,
            surface,
            id,
            connection,
            net_wm_state,
            net_wm_state_above,
            monitor: None,
            visible: false,
        })
    }

    /// Waits until the server has done everything that winit asked for, over winit's connection.
    fn wait_for_winit(&self) {
        let _ = self.surface.window().inner_size(); // asks the server
    }

    /// Reports errors of requests that nobody waited for.
    fn check_errors(&self) -> Result<()> {
        while let Some(event) = self.connection.poll_for_event()? {
            if let Event::Error(e) = event {
                bail!("the X server refused a request: {e:?}");
            }
        }
        Ok(())
    }
}

/// softbuffer's errors cannot be sent between threads, which anyhow asks for.
fn drawing_failed(e: SoftBufferError) -> anyhow::Error {
    anyhow!("cannot draw on the X11 window: {e}")
}

impl OverlayWindow for X11Overlay {
    fn monitor(&mut self) -> Option<Monitor> {
        self.monitor = winit_loop::find_monitor(self.surface.window(), &self.config.monitor);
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
        let (width, height) = (image.width(), image.height());
        let (left, top) = position.origin(
            monitor.size().into(),
            (width, height),
            monitor.scale_factor() as f32,
        );
        let place = ConfigureWindowAux::new()
            .x(monitor.position().x + left as i32)
            .y(monitor.position().y + top as i32)
            .width(width)
            .height(height)
            .stack_mode(StackMode::ABOVE);

        if self.visible {
            self.connection.configure_window(self.id, &place)?;
        } else {
            // Written before each appearance, as window managers may remove it from windows that disappear. This one is
            // not managed, so there is nobody to ask for the state with a message; compositors and tools read it here.
            self.connection
                .change_property32(
                    PropMode::REPLACE,
                    self.id,
                    self.net_wm_state,
                    AtomEnum::ATOM,
                    &[self.net_wm_state_above],
                )?
                .check()?;
            // winit maps over another connection. Waiting on both sides keeps the order: place, map, image. A window
            // that is not mapped yet would lose the image.
            self.connection.configure_window(self.id, &place)?.check()?;
            self.surface.window().set_visible(true);
            self.visible = true;
            self.wait_for_winit();
        }

        let size = NonZeroU32::new(width).zip(NonZeroU32::new(height));
        let (width, height) = size.context("the image is empty")?;
        self.surface.resize(width, height).map_err(drawing_failed)?;
        let mut buffer = self.surface.buffer_mut().map_err(drawing_failed)?;
        // With alpha in the top byte: see the top of this file.
        copy_argb(image, opacity, &mut buffer);
        buffer.present().map_err(drawing_failed)?;
        self.connection.flush()?; // softbuffer does not
        self.check_errors()
    }

    fn hide(&mut self) -> Result<()> {
        self.surface.window().set_visible(false);
        self.visible = false;
        // The next appearance must not start before this is done.
        self.wait_for_winit();
        self.check_errors()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::events::{AppEvent, Mailbox, SegmentKey, SubtitleEvent};
    use crate::render::Renderer;
    use std::sync::Arc;
    use std::time::{Duration, Instant};
    use x11rb::protocol::xproto::{ImageFormat, MapState};
    use x11rb::rust_connection::RustConnection;

    fn find_window(c: &RustConnection, root: u32) -> Option<u32> {
        let windows = c.query_tree(root).unwrap().reply().unwrap().children;
        windows.into_iter().find(|&w| {
            let class = c.get_property(false, w, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 64);
            let class = class.unwrap().reply();
            class.is_ok_and(|p| p.value == b"airsub\0airsub\0")
        })
    }

    fn is_mapped(c: &RustConnection, window: u32) -> bool {
        let attributes = c.get_window_attributes(window).unwrap().reply().unwrap();
        assert!(attributes.override_redirect);
        attributes.map_state == MapState::VIEWABLE
    }

    fn check_shown(c: &RustConnection, window: u32) {
        assert!(is_mapped(c, window));
        let geometry = c.get_geometry(window).unwrap().reply().unwrap();
        assert_eq!(geometry.depth, 32);
        let input = c.shape_get_rectangles(window, SK::INPUT).unwrap();
        assert!(input.reply().unwrap().rectangles.is_empty());
        let atom = |name: &[u8]| c.intern_atom(false, name).unwrap().reply().unwrap().atom;
        let (state, above) = (atom(b"_NET_WM_STATE"), atom(b"_NET_WM_STATE_ABOVE"));
        let states = c.get_property(false, window, state, AtomEnum::ATOM, 0, 64);
        let states = states.unwrap().reply().unwrap();
        assert!(states.value32().unwrap().any(|a| a == above));

        let (width, height) = (geometry.width, geometry.height);
        let image = c.get_image(ImageFormat::Z_PIXMAP, window, 0, 0, width, height, !0);
        let image = image.unwrap().reply().unwrap().data;
        let alpha: Vec<u8> = image.chunks_exact(4).map(|p| p[3]).collect();
        assert_eq!(alpha[0], 0, "transparent beside the box");
        assert_eq!(geometry.y, 24, "the default margin");
        assert!(alpha.contains(&150), "the translucent box");
        assert!(alpha.contains(&255), "the letters");
    }

    /// Needs a little-endian X server that nobody is using: `xvfb-run -a cargo test x11_window -- --ignored`
    #[test]
    #[ignore = "opens a window on the X11 display"]
    fn x11_window_stays_mapped_until_it_fades_and_comes_back() {
        let config = Config::parse("[overlay]\nhold_ms = 1500\nfade_ms = 100").unwrap();
        let mailbox = Arc::new(Mailbox::default());
        let controller = Controller::new(
            mailbox.clone(),
            Renderer::new(config.style, "ko").unwrap(),
            &config.overlay,
            Some(Instant::now() + Duration::from_secs(15)), // in case the checks fail
        );
        let checks = std::thread::spawn(move || {
            let (c, screen) = x11rb::connect(None).unwrap();
            let root = c.setup().roots[screen].root;
            let started = Instant::now();
            let window = loop {
                if let Some(window) = find_window(&c, root) {
                    break window;
                }
                assert!(started.elapsed() < Duration::from_secs(5), "no window");
                std::thread::sleep(Duration::from_millis(20));
            };
            for id in 0..2 {
                assert!(!is_mapped(&c, window));
                mailbox.post(AppEvent::Subtitle(SubtitleEvent::Source {
                    key: SegmentKey { id, rev: id + 1 },
                    text: "Hello".into(),
                    is_final: true,
                }));
                // Long enough for winit to handle the events of mapping.
                std::thread::sleep(Duration::from_millis(1000));
                check_shown(&c, window);
                std::thread::sleep(Duration::from_millis(1200));
            }
            assert!(!is_mapped(&c, window));
            mailbox.post(AppEvent::Quit);
        });
        run(&config.overlay, controller).unwrap();
        checks.join().unwrap();
    }
}
