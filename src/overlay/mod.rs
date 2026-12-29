//! The window over everything else. Each platform has a backend that keeps the alpha of each pixel. What to show, and when,
//! is decided once in [`Controller`], also for the camera, which has no window: see [`run_headless`].

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "linux")]
mod wayland;
#[cfg(target_os = "windows")]
mod windows;
mod winit_loop;
#[cfg(target_os = "linux")]
mod x11;

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
#[cfg(any(test, not(target_os = "macos")))]
use crossbeam_channel::bounded;
use tiny_skia::Pixmap;

use crate::camera::{Caption, Captions};
use crate::config::{Backend, CameraConfig, OverlayConfig};
use crate::events::{AppEvent, Mailbox};
use crate::position::{Position, Watch};
use crate::render::{Area, Look, Renderer};
use crate::subtitle::{SubtitleState, Visibility};

pub(crate) use winit_loop::find_monitor;

/// The monitor the overlay is on, in physical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Monitor {
    pub width: u32,
    pub height: u32,
    pub scale: f32,
}

/// A click-through window that never takes the focus.
pub trait OverlayWindow {
    /// Asked before every appearance, as monitors come and go. None: there is none right now.
    fn monitor(&mut self) -> Option<Monitor>;
    /// Shows exactly this image at this place of the monitor, transparent where the image is.
    fn present(&mut self, image: &Pixmap, position: Position, opacity: f32) -> Result<()>;
    /// Takes the window off the screen until the next image.
    fn hide(&mut self) -> Result<()>;
}

/// What the event loop does next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    /// Sleep until there is mail, or until this time.
    Wait(Option<Instant>),
    Exit,
}

/// The part of the camera's subtitles that is done here: drawing them when they change.
struct CameraOutput {
    captions: Arc<Captions>,
    frame: (u32, u32),
    area: Area,
    position: Position,
    look: Look,
    fade: Duration,
    is_showing: bool,
}

impl CameraOutput {
    fn show(&mut self, state: &SubtitleState, renderer: &mut Renderer) {
        let image = renderer.render(state.lines().iter(), self.area, self.look);
        let caption = image.zip(state.fade_at()).and_then(|(image, fade_at)| {
            let scale = self.area.scale;
            Caption::new(&image, self.position, self.frame, scale, fade_at, self.fade)
        });
        self.is_showing = caption.is_some();
        self.captions.set(caption);
    }

    fn hide(&mut self) {
        if std::mem::take(&mut self.is_showing) {
            self.captions.set(None);
        }
    }
}

/// Connects the mailbox, the subtitles, the renderer, a window and the camera. Works only when something happened.
pub struct Controller {
    mailbox: Arc<Mailbox>,
    state: SubtitleState,
    renderer: Renderer,
    max_width: f32,
    max_height: f32,
    position: Position,
    look: Look,
    camera: Option<CameraOutput>,
    /// Where new positions come from while the program runs.
    watch: Option<Watch>,
    exit_at: Option<Instant>,
    /// What is on the screen: the image and its opacity.
    shown: Option<(Pixmap, f32)>,
    area: Option<Area>,
    dirty: bool,
}

impl Controller {
    pub fn new(
        mailbox: Arc<Mailbox>,
        renderer: Renderer,
        config: &OverlayConfig,
        exit_at: Option<Instant>,
    ) -> Self {
        Self {
            mailbox,
            state: SubtitleState::new(config.max_lines, config.hold(), config.fade()),
            renderer,
            max_width: config.max_width,
            max_height: config.max_height,
            position: config.position(),
            look: Look {
                align: config.position_x,
                original: config.show_original,
                translation: config.show_translation,
            },
            camera: None,
            watch: None,
            exit_at,
            shown: None,
            area: None,
            dirty: false,
        }
    }

    /// Also draws the subtitles for the camera, in its own size and place, and leaves them in `captions`.
    pub fn with_camera(mut self, config: &CameraConfig, captions: Arc<Captions>) -> Self {
        let share = |of: u32, share: f32| (of as f32 * share) as u32;
        self.camera = Some(CameraOutput {
            captions,
            frame: (config.width, config.height),
            area: Area {
                width: share(config.width, config.max_width),
                max_height: share(config.height, config.max_height),
                scale: config.scale(),
            },
            position: config.position(),
            look: Look {
                original: config.show_original,
                translation: config.show_translation,
                ..Look::default()
            },
            fade: self.state.fade(),
            is_showing: false,
        });
        self
    }

    /// Uses new positions from the settings file as soon as there is new text.
    pub fn with_watch(mut self, watch: Watch) -> Self {
        self.watch = Some(watch);
        self
    }

    pub fn mailbox(&self) -> &Arc<Mailbox> {
        &self.mailbox
    }

    /// Reads the mail and brings the window and the camera's subtitles up to date. An error is a reason to end the
    /// application.
    pub fn step(&mut self, window: &mut dyn OverlayWindow, now: Instant) -> Result<Next> {
        let Some(visibility) = self.update(now)? else {
            return Ok(Next::Exit);
        };
        match visibility {
            Visibility::Hidden => self.hide(window)?,
            Visibility::Shown { opacity, .. } => self.show(window, opacity)?,
        }
        self.dirty = false;
        Ok(self.wait(visibility))
    }

    /// The same without a window.
    #[cfg(any(test, not(target_os = "macos")))]
    fn step_headless(&mut self, now: Instant) -> Result<Next> {
        let visibility = self.update(now)?;
        self.dirty = false;
        Ok(visibility.map_or(Next::Exit, |v| self.wait(v)))
    }

    fn wait(&self, visibility: Visibility) -> Next {
        let wake = match visibility {
            Visibility::Hidden => None,
            Visibility::Shown { next, .. } => Some(next),
        };
        Next::Wait(wake.into_iter().chain(self.exit_at).min())
    }

    /// Everything but the window. None: time to exit.
    fn update(&mut self, now: Instant) -> Result<Option<Visibility>> {
        let mut is_new = false;
        for event in self.mailbox.drain() {
            match event {
                AppEvent::Subtitle(event) => is_new |= self.state.apply(event, now),
                AppEvent::Fatal(message) => bail!(message),
                AppEvent::Quit => return Ok(None),
            }
        }
        self.dirty |= is_new;
        if self.exit_at.is_some_and(|at| at <= now) {
            return Ok(None);
        }
        let visibility = self.state.visibility(now);
        let is_shown = matches!(visibility, Visibility::Shown { .. });
        if is_new
            && is_shown
            && let Some(config) = self.watch.as_mut().and_then(Watch::changed)
        {
            self.position = config.overlay.position();
            self.look.align = config.overlay.position_x;
            if let Some(camera) = &mut self.camera {
                camera.position = config.camera.position();
            }
        }
        if let Some(camera) = &mut self.camera {
            if !is_shown {
                camera.hide();
            } else if is_new {
                camera.show(&self.state, &mut self.renderer);
            }
        }
        Ok(Some(visibility))
    }

    fn show(&mut self, window: &mut dyn OverlayWindow, opacity: f32) -> Result<()> {
        if self.dirty {
            if self.area.is_none() {
                self.area = window.monitor().map(|m| Area {
                    width: (m.width as f32 * self.max_width) as u32,
                    max_height: (m.height as f32 * self.max_height) as u32,
                    scale: m.scale,
                });
            }
            let image = self.area.and_then(|area| {
                self.renderer
                    .render(self.state.lines().iter(), area, self.look)
            });
            let Some(image) = image else {
                return self.hide(window);
            };
            window.present(&image, self.position, opacity)?;
            self.shown = Some((image, opacity));
        } else if let Some((image, shown_opacity)) = &mut self.shown
            && *shown_opacity != opacity
        {
            window.present(image, self.position, opacity)?;
            *shown_opacity = opacity;
        }
        Ok(())
    }

    fn hide(&mut self, window: &mut dyn OverlayWindow) -> Result<()> {
        self.area = None;
        if self.shown.take().is_some() {
            window.hide()?;
        }
        Ok(())
    }

    /// The window lost its content.
    pub fn repaint(&mut self, window: &mut dyn OverlayWindow) -> Result<()> {
        match &self.shown {
            Some((image, opacity)) => window.present(image, self.position, *opacity),
            None => Ok(()),
        }
    }

    /// The monitor changed: measure and draw again at the next step.
    pub fn monitor_changed(&mut self) {
        self.area = None;
        self.dirty = true;
    }

    /// The system closed the window. The next new text opens another one.
    pub fn window_lost(&mut self) {
        self.shown = None;
        self.area = None;
    }
}

/// Runs the overlay on the calling thread, which must be the main one, until the application ends.
pub fn run(backend: Backend, config: &OverlayConfig, controller: Controller) -> Result<()> {
    #[cfg(target_os = "windows")]
    if matches!(backend, Backend::Auto | Backend::Windows) {
        return windows::run(config, controller);
    }
    #[cfg(target_os = "macos")]
    if matches!(backend, Backend::Auto | Backend::Macos) {
        return macos::run(config, controller);
    }
    #[cfg(target_os = "linux")]
    match backend {
        Backend::Auto => return run_linux(config, controller),
        Backend::Wayland => return wayland::Session::connect(config)?.run(controller),
        Backend::X11 => return x11::run(config, controller),
        _ => {}
    }
    bail!("the overlay backend {backend:?} does not exist on this system; use \"auto\"")
}

/// Serves the camera alone, without a window, until the application ends. On the main thread.
pub fn run_headless(controller: Controller) -> Result<()> {
    // The system's camera functions report through the event loop of the main thread, so there has to be one.
    #[cfg(target_os = "macos")]
    return macos::run_headless(controller);
    #[cfg(not(target_os = "macos"))]
    wait_for_mail(controller)
}

/// Sleeps until there is something to do. Needs no desktop.
#[cfg(any(test, not(target_os = "macos")))]
fn wait_for_mail(mut controller: Controller) -> Result<()> {
    let (wake, woken) = bounded(1);
    controller.mailbox().set_waker(move || {
        let _ = wake.try_send(()); // Err: it is about to look anyway
    });
    loop {
        match controller.step_headless(Instant::now())? {
            Next::Exit => return Ok(()),
            Next::Wait(None) => {
                let _ = woken.recv();
            }
            Next::Wait(Some(at)) => {
                let _ = woken.recv_deadline(at);
            }
        }
    }
}

/// The monitor as the overlay would see it, for the position editor. None: winit's is the same.
pub(crate) fn preview_monitor(config: &OverlayConfig) -> Option<Monitor> {
    #[cfg(target_os = "macos")]
    return macos::preview_monitor(config);
    // With a fractional scale, this differs from what winit says.
    #[cfg(target_os = "linux")]
    return match config.backend {
        Backend::Auto | Backend::Wayland if on_wayland() => {
            wayland::Session::connect(config).ok()?.monitor()
        }
        _ => None,
    };
    #[cfg(target_os = "windows")]
    {
        let _ = config;
        None
    }
}

#[cfg(target_os = "linux")]
fn is_set(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|v| !v.is_empty())
}

#[cfg(target_os = "linux")]
fn on_wayland() -> bool {
    is_set("WAYLAND_DISPLAY") || is_set("WAYLAND_SOCKET")
}

/// Wayland's layer shell where the compositor has it, else X11, which also covers GNOME through XWayland.
#[cfg(target_os = "linux")]
fn run_linux(config: &OverlayConfig, controller: Controller) -> Result<()> {
    let has_x11 = is_set("DISPLAY");
    if on_wayland() {
        match wayland::Session::connect(config) {
            Ok(session) => return session.run(controller),
            Err(e) if has_x11 => log::info!("{e:#}; using X11 (XWayland) instead"),
            Err(e) => return Err(e.context("and there is no X11 display to fall back to")),
        }
    }
    if !has_x11 {
        bail!(
            "no display: neither WAYLAND_DISPLAY nor DISPLAY is set; run airsub in a desktop session"
        );
    }
    x11::run(config, controller)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::events::{SegmentKey, SubtitleEvent};

    #[derive(Default)]
    struct FakeWindow {
        unplugged: bool,
        log: Vec<String>,
        visible: bool,
        position: Option<Position>,
    }

    impl OverlayWindow for FakeWindow {
        fn monitor(&mut self) -> Option<Monitor> {
            self.log.push("monitor".into());
            (!self.unplugged).then_some(Monitor {
                width: 1000,
                height: 800,
                scale: 1.0,
            })
        }

        fn present(&mut self, image: &Pixmap, position: Position, opacity: f32) -> Result<()> {
            assert_eq!(image.width(), 800);
            self.visible = true;
            self.position = Some(position);
            self.log.push(format!("present {opacity:.1}"));
            Ok(())
        }

        fn hide(&mut self) -> Result<()> {
            self.visible = false;
            self.log.push("hide".into());
            Ok(())
        }
    }

    impl FakeWindow {
        fn log(&mut self) -> Vec<String> {
            std::mem::take(&mut self.log)
        }
    }

    fn controller(exit_after: Option<Duration>) -> (Controller, Instant) {
        let config = Config::parse("[overlay]\nhold_ms = 1000\nfade_ms = 100").unwrap();
        let now = Instant::now();
        let controller = Controller::new(
            Arc::default(),
            Renderer::new(config.style, "ko").unwrap(),
            &config.overlay,
            exit_after.map(|d| now + d),
        );
        (controller, now)
    }

    fn say(controller: &Controller, rev: u64, text: &str) {
        let event = SubtitleEvent::Source {
            key: SegmentKey { id: 0, rev },
            text: text.into(),
            is_final: false,
        };
        controller.mailbox().post(AppEvent::Subtitle(event));
    }

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn idle_does_nothing_and_sleeps_forever() {
        let (mut c, now) = controller(None);
        let mut w = FakeWindow::default();
        assert_eq!(c.step(&mut w, now).unwrap(), Next::Wait(None));
        assert!(w.log().is_empty());
    }

    #[test]
    fn draws_on_change_only_then_fades_and_hides() {
        let (mut c, now) = controller(None);
        let mut w = FakeWindow::default();
        say(&c, 1, "hello");
        let next = c.step(&mut w, now).unwrap();
        assert_eq!(next, Next::Wait(Some(now + 1000 * MS)));
        assert_eq!(w.log(), ["monitor", "present 1.0"]);
        // Woken for nothing, or for the same text.
        c.step(&mut w, now + 10 * MS).unwrap();
        say(&c, 2, "hello");
        c.step(&mut w, now + 20 * MS).unwrap();
        assert!(w.log().is_empty());
        c.step(&mut w, now + 1050 * MS).unwrap();
        assert_eq!(w.log(), ["present 0.7"]);
        let next = c.step(&mut w, now + 1100 * MS).unwrap();
        assert_eq!(next, Next::Wait(None));
        assert_eq!(w.log(), ["hide"]);
        assert!(!w.visible);
    }

    /// Wayland wakes the loop for every buffer it is done with, so drawing on each wake-up would never end.
    #[test]
    fn wakeups_between_the_steps_of_a_fade_draw_nothing() {
        let config = Config::parse("[overlay]\nhold_ms = 650\nfade_ms = 400").unwrap();
        let renderer = Renderer::new(config.style, "ko").unwrap();
        let mut c = Controller::new(Arc::default(), renderer, &config.overlay, None);
        let (mut w, now) = (FakeWindow::default(), Instant::now());
        say(&c, 1, "hello");
        let mut deadline = c.step(&mut w, now).unwrap();
        assert_eq!(w.log(), ["monitor", "present 1.0"]);
        let (mut presents, mut deadlines) = (0, vec![deadline]);
        for micros in (0..1050 * 1000).step_by(50) {
            let at = now + Duration::from_micros(micros);
            let next = c.step(&mut w, at).unwrap();
            let drawn = w.log().len();
            if drawn > 0 {
                assert_eq!((drawn, deadline), (1, Next::Wait(Some(at))));
                presents += 1;
            }
            if next != deadline {
                deadline = next;
                deadlines.push(next);
            }
        }
        // 400 ms in steps of 33 ms. The first one is still opaque.
        assert_eq!(presents, 12);
        assert_eq!(deadlines.len(), 1 + 13);
        assert_eq!(deadline, Next::Wait(Some(now + 1050 * MS)));
        assert_eq!(c.step(&mut w, now + 1050 * MS).unwrap(), Next::Wait(None));
        assert_eq!(w.log(), ["hide"]);
    }

    #[test]
    fn text_during_the_fade_brings_it_back() {
        let (mut c, now) = controller(None);
        let mut w = FakeWindow::default();
        say(&c, 1, "one");
        c.step(&mut w, now).unwrap();
        c.step(&mut w, now + 1050 * MS).unwrap();
        say(&c, 2, "one two");
        c.step(&mut w, now + 1060 * MS).unwrap();
        assert_eq!(
            w.log(),
            ["monitor", "present 1.0", "present 0.7", "present 1.0"]
        );
    }

    #[test]
    fn cleared_text_hides_at_once() {
        let (mut c, now) = controller(None);
        let mut w = FakeWindow::default();
        say(&c, 1, "um");
        c.step(&mut w, now).unwrap();
        say(&c, 2, "");
        assert_eq!(c.step(&mut w, now + MS).unwrap(), Next::Wait(None));
        assert!(!w.visible);
    }

    #[test]
    fn survives_missing_and_changing_monitors() {
        let (mut c, now) = controller(None);
        let mut w = FakeWindow {
            unplugged: true,
            ..FakeWindow::default()
        };
        say(&c, 1, "a");
        c.step(&mut w, now).unwrap();
        assert_eq!(w.log(), ["monitor"]);
        w.unplugged = false;
        say(&c, 2, "a b");
        c.step(&mut w, now).unwrap();
        c.monitor_changed();
        c.step(&mut w, now).unwrap();
        c.repaint(&mut w).unwrap();
        assert_eq!(
            w.log(),
            [
                "monitor",
                "present 1.0",
                "monitor",
                "present 1.0",
                "present 1.0"
            ]
        );
        c.window_lost();
        c.step(&mut w, now).unwrap();
        c.repaint(&mut w).unwrap();
        assert!(w.log().is_empty());
        say(&c, 3, "a b c");
        c.step(&mut w, now).unwrap();
        assert_eq!(w.log(), ["monitor", "present 1.0"]);
    }

    #[test]
    fn ends_on_request_on_time_and_on_failure() {
        let (mut c, now) = controller(Some(50 * MS));
        let mut w = FakeWindow::default();
        let next = c.step(&mut w, now).unwrap();
        assert_eq!(next, Next::Wait(Some(now + 50 * MS)));
        assert_eq!(c.step(&mut w, now + 50 * MS).unwrap(), Next::Exit);
        c.mailbox().post(AppEvent::Quit);
        assert_eq!(c.step(&mut w, now).unwrap(), Next::Exit);
        c.mailbox().post(AppEvent::Fatal("mic is gone".into()));
        let error = c.step(&mut w, now).unwrap_err();
        assert_eq!(error.to_string(), "mic is gone");
    }

    /// What the camera would show in a small gray picture.
    fn camera_picture(captions: &Captions, config: &CameraConfig, now: Instant) -> Vec<u8> {
        let stride = config.width as usize * 4;
        let mut picture = vec![90; stride * config.height as usize];
        captions.draw(&mut picture, stride, config.width as usize, now);
        picture
    }

    /// The first and last changed row.
    fn changed_rows(picture: &[u8], config: &CameraConfig) -> Option<(usize, usize)> {
        let rows = picture.chunks_exact(config.width as usize * 4);
        let changed: Vec<_> = rows
            .enumerate()
            .filter(|(_, row)| row.iter().any(|&b| b != 90))
            .map(|(y, _)| y)
            .collect();
        Some((*changed.first()?, *changed.last()?))
    }

    #[test]
    fn one_mail_reaches_the_window_and_the_camera() {
        let (c, now) = controller(None);
        let camera = Config::parse("[camera]\nwidth = 640\nheight = 360").unwrap();
        let camera = camera.camera;
        let captions = Arc::new(Captions::default());
        let mut c = c.with_camera(&camera, captions.clone());
        let mut w = FakeWindow::default();
        let rows = |at| changed_rows(&camera_picture(&captions, &camera, at), &camera);
        say(&c, 1, "hello");
        c.step(&mut w, now).unwrap();
        assert_eq!(w.log(), ["monitor", "present 1.0"]);
        let (top, bottom) = rows(now).unwrap();
        assert!(top > 180 && bottom < 359, "{top} {bottom}");
        // It fades out even while nobody steps, and is gone after the next one.
        assert!(rows(now + 1050 * MS).is_some());
        assert!(rows(now + 1100 * MS).is_none());
        c.step(&mut w, now + 1100 * MS).unwrap();
        assert!(rows(now).is_none());
        // The window's monitor does not matter to the camera.
        w.unplugged = true;
        say(&c, 2, "hello again");
        c.step(&mut w, now + 1200 * MS).unwrap();
        assert!(!w.visible && rows(now + 1200 * MS).is_some());
    }

    #[test]
    fn each_output_shows_its_own_languages() {
        let config = Config::parse(
            "[overlay]\nshow_translation = false\n[camera]\nshow_original = false\nwidth = 640\nheight = 360",
        )
        .unwrap();
        let captions = Arc::new(Captions::default());
        let renderer = Renderer::new(config.style, "ko").unwrap();
        let mut c = Controller::new(Arc::default(), renderer, &config.overlay, None)
            .with_camera(&config.camera, captions.clone());
        let (mut w, now) = (FakeWindow::default(), Instant::now());
        let has_caption = || {
            let picture = camera_picture(&captions, &config.camera, now);
            changed_rows(&picture, &config.camera).is_some()
        };
        say(&c, 1, "hello");
        c.step(&mut w, now).unwrap();
        assert!(w.visible && !has_caption());
        let event = SubtitleEvent::Translation {
            key: SegmentKey { id: 0, rev: 1 },
            text: "hola".into(),
        };
        c.mailbox().post(AppEvent::Subtitle(event));
        c.step(&mut w, now).unwrap();
        assert!(w.visible && has_caption());
    }

    #[test]
    fn saved_positions_move_running_subtitles() {
        use crate::position::{Target, Vertical, save};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "").unwrap();
        let camera = CameraConfig {
            width: 640,
            height: 360,
            ..CameraConfig::default()
        };
        let captions = Arc::new(Captions::default());
        let (c, now) = controller(None);
        let mut c = c
            .with_camera(&camera, captions.clone())
            .with_watch(Watch::new(path.clone()));
        let mut w = FakeWindow::default();
        say(&c, 1, "one");
        c.step(&mut w, now).unwrap();
        assert_eq!(w.position.unwrap().y, Vertical::Margin(24.0));

        let top_left = Position {
            x: 0.0,
            y: Vertical::At(0.0),
        };
        save(&path, Target::Camera, top_left).unwrap();
        save(&path, Target::Screen, top_left).unwrap();
        say(&c, 2, "one two");
        c.step(&mut w, now).unwrap();
        assert_eq!(w.position, Some(top_left));
        let picture = camera_picture(&captions, &camera, now);
        assert_eq!(changed_rows(&picture, &camera).unwrap().0, 0);
    }

    #[test]
    fn headless_runs_until_told_to_stop() {
        let (c, _) = controller(None);
        let mailbox = c.mailbox().clone();
        let captions = Arc::new(Captions::default());
        let camera = CameraConfig::default();
        let c = c.with_camera(&camera, captions.clone());
        let thread = std::thread::spawn(move || wait_for_mail(c));
        let event = SubtitleEvent::Source {
            key: SegmentKey { id: 0, rev: 1 },
            text: "hello".into(),
            is_final: true,
        };
        mailbox.post(AppEvent::Subtitle(event));
        let is_shown = || {
            let picture = camera_picture(&captions, &camera, Instant::now());
            changed_rows(&picture, &camera).is_some()
        };
        let started = Instant::now();
        while !is_shown() {
            assert!(started.elapsed() < Duration::from_secs(10));
            std::thread::sleep(5 * MS);
        }
        mailbox.post(AppEvent::Quit);
        thread.join().unwrap().unwrap();

        let (c, _) = controller(Some(50 * MS));
        wait_for_mail(c).unwrap();
        let (c, _) = controller(None);
        c.mailbox().post(AppEvent::Fatal("no camera".into()));
        assert_eq!(wait_for_mail(c).unwrap_err().to_string(), "no camera");
    }

    #[test]
    fn foreign_backend_is_an_error() {
        let foreign = if cfg!(windows) {
            Backend::X11
        } else {
            Backend::Windows
        };
        let (c, _) = controller(None);
        let error = run(foreign, &OverlayConfig::default(), c).unwrap_err();
        assert!(error.to_string().contains("does not exist on this system"));
    }
}
