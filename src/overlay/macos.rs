//! macOS: a non-activating `NSPanel` whose layer shows the image. winit only runs the event loop; its own windows are not
//! panels and would take part in activation.

use anyhow::{Context, Result};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSBackingStoreType, NSColor, NSPanel, NSScreen, NSStatusWindowLevel, NSView,
    NSWindowAnimationBehavior, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_core_foundation::{CFData, CFRetained};
use objc2_core_graphics::{
    CGBitmapInfo, CGColorRenderingIntent, CGColorSpace, CGDataProvider, CGImage, CGImageAlphaInfo,
    kCGColorSpaceSRGB,
};
use objc2_foundation::{NSPoint, NSRect, NSSize};
use objc2_quartz_core::{CALayer, CATransaction};
use tiny_skia::Pixmap;
use winit::event_loop::EventLoop;
use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};

use super::{Controller, Monitor, OverlayWindow, winit_loop};
use crate::config::{OverlayConfig, match_monitor};
use crate::position::{Position, Vertical};

pub fn run(config: &OverlayConfig, controller: Controller) -> Result<()> {
    winit_loop::run(event_loop()?, controller, |_| Panel::new(config.clone()))
}

pub fn run_headless(controller: Controller) -> Result<()> {
    winit_loop::run(event_loop()?, controller, |_| Ok(NoWindow))
}

/// For the camera alone. Without a monitor, nothing is drawn for it.
struct NoWindow;

impl OverlayWindow for NoWindow {
    fn monitor(&mut self) -> Option<Monitor> {
        None
    }

    fn present(&mut self, _: &Pixmap, _: Position, _: f32) -> Result<()> {
        Ok(())
    }

    fn hide(&mut self) -> Result<()> {
        Ok(())
    }
}

fn event_loop() -> Result<EventLoop<()>> {
    // An accessory has no Dock icon and no menu bar, and starting it leaves the active application active.
    EventLoop::builder()
        .with_activation_policy(ActivationPolicy::Accessory)
        .with_activate_ignoring_other_apps(false)
        .with_default_menu(false)
        .build()
        .context("cannot start the window event loop")
}

struct Panel {
    config: OverlayConfig,
    main_thread: MainThreadMarker,
    panel: Retained<NSPanel>,
    layer: Retained<CALayer>,
    screen: Option<Retained<NSScreen>>,
    visible: bool,
}

impl Panel {
    fn new(config: OverlayConfig) -> Result<Self> {
        let main_thread =
            MainThreadMarker::new().context("the overlay must run on the main thread")?;
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1.0, 1.0));
        let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
            NSPanel::alloc(main_thread),
            frame,
            NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
            NSBackingStoreType::Buffered,
            false,
        );
        // SAFETY: `panel` keeps the window alive, so closing must not release it a second time.
        unsafe { panel.setReleasedWhenClosed(false) };
        panel.setIgnoresMouseEvents(true);
        panel.setFloatingPanel(true);
        panel.setBecomesKeyOnlyIfNeeded(true);
        // A panel hides when its application is not active, which is always the case here.
        panel.setHidesOnDeactivate(false);
        panel.setCanHide(false);
        // Above the menu bar's level; setFloatingPanel sets a lower one, so this has to come after it.
        panel.setLevel(NSStatusWindowLevel + 1);
        panel.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenAuxiliary
                | NSWindowCollectionBehavior::Stationary
                | NSWindowCollectionBehavior::IgnoresCycle,
        );
        panel.setAnimationBehavior(NSWindowAnimationBehavior::None);
        panel.setOpaque(false);
        panel.setBackgroundColor(Some(&NSColor::clearColor()));
        panel.setHasShadow(false);

        let view = NSView::initWithFrame(NSView::alloc(main_thread), frame);
        let layer = CALayer::new();
        view.setLayer(Some(&layer)); // before setWantsLayer: the view hosts our layer instead of making its own
        view.setWantsLayer(true);
        panel.setContentView(Some(&view));
        Ok(Self {
            config,
            main_thread,
            panel,
            layer,
            screen: None,
            visible: false,
        })
    }
}

fn find_screen(
    config: &OverlayConfig,
    main_thread: MainThreadMarker,
) -> Option<Retained<NSScreen>> {
    let screens = NSScreen::screens(main_thread).to_vec(); // the first one has the menu bar
    let names: Vec<_> = screens
        .iter()
        .map(|s| s.localizedName().to_string())
        .collect();
    let wanted = &config.monitor;
    let i = match_monitor(&names, wanted).or_else(|| {
        log::warn!("no monitor matches overlay.monitor = {wanted:?}; there are: {names:?}");
        (!names.is_empty()).then_some(0)
    })?;
    screens.into_iter().nth(i)
}

fn measure(screen: &NSScreen) -> Monitor {
    let (size, scale) = (screen.frame().size, screen.backingScaleFactor());
    Monitor {
        width: (size.width * scale) as u32,
        height: (size.height * scale) as u32,
        scale: scale as f32,
    }
}

/// winit names monitors differently, so the position editor asks here.
pub fn preview_monitor(config: &OverlayConfig) -> Option<Monitor> {
    let screen = find_screen(config, MainThreadMarker::new()?)?;
    Some(measure(&screen))
}

impl OverlayWindow for Panel {
    fn monitor(&mut self) -> Option<Monitor> {
        self.screen = find_screen(&self.config, self.main_thread);
        self.screen.as_deref().map(measure)
    }

    fn present(&mut self, image: &Pixmap, position: Position, opacity: f32) -> Result<()> {
        let Some(screen) = &self.screen else {
            return Ok(());
        };
        let scale = screen.backingScaleFactor();
        let size = NSSize::new(
            f64::from(image.width()) / scale,
            f64::from(image.height()) / scale,
        );
        // Coordinates point up. The margin starts below the menu bar and the camera housing, where the visible frame
        // does. A position that somebody chose is one on the whole screen.
        let (whole, usable) = (screen.frame(), screen.visibleFrame());
        let room = (whole.size.height - size.height).max(0.0);
        let above = match position.y {
            Vertical::At(y) => (room * f64::from(y)).round(),
            Vertical::Margin(margin) => {
                let bar = whole.origin.y + whole.size.height - usable.origin.y - usable.size.height;
                (bar + f64::from(margin)).min(room)
            }
        };
        let left = (whole.size.width - size.width).max(0.0) * f64::from(position.x);
        let origin = NSPoint::new(whole.origin.x + left.round(), whole.origin.y + room - above);

        let picture = cg_image(image).context("cannot create an image for the overlay")?;
        // One transaction, without the animations that layers have by default.
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        self.panel
            .setFrame_display(NSRect::new(origin, size), false);
        self.layer
            .setFrame(NSRect::new(NSPoint::new(0.0, 0.0), size));
        self.layer.setContentsScale(scale);
        self.layer.setOpacity(opacity);
        let contents: &AnyObject = (*picture).as_ref();
        // SAFETY: a CGImage is one of the types that `contents` accepts.
        unsafe { self.layer.setContents(Some(contents)) };
        CATransaction::commit();
        if !self.visible {
            self.panel.orderFrontRegardless(); // shows it without activating the application
            self.visible = true;
        }
        Ok(())
    }

    fn hide(&mut self) -> Result<()> {
        self.panel.orderOut(None);
        // SAFETY: no contents is always valid.
        unsafe { self.layer.setContents(None) };
        self.visible = false;
        Ok(())
    }
}

fn cg_image(image: &Pixmap) -> Option<CFRetained<CGImage>> {
    let (width, height) = (image.width() as usize, image.height() as usize);
    let data = CFData::from_bytes(image.data());
    let provider = CGDataProvider::with_cf_data(Some(&data))?;
    // SAFETY: a constant of the system's framework.
    let color_space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))?;
    // SAFETY: a null `decode` means the default, and the data has `height` rows of `width * 4` bytes.
    unsafe {
        CGImage::new(
            width,
            height,
            8,
            32,
            width * 4,
            Some(&color_space),
            CGBitmapInfo(CGImageAlphaInfo::PremultipliedLast.0),
            Some(&provider),
            std::ptr::null(),
            false,
            CGColorRenderingIntent::RenderingIntentDefault,
        )
    }
}
