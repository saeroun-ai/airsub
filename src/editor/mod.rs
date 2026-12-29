//! `airsub position`: a window with a small picture of the screen or the camera in which the subtitle can be dragged to its
//! place. Unlike the overlay, it is an ordinary window. The settings file changes only when the user saves.

mod icon;
mod view;

use std::num::NonZeroU32;
use std::path::Path;
use std::rc::Rc;

use anyhow::{Context as _, Result, anyhow};
use softbuffer::{Context, SoftBufferError, Surface};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, KeyEvent, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key as WinitKey, ModifiersState, NamedKey};
use winit::window::{CursorIcon, Window, WindowId};

use crate::config::Config;
use crate::overlay::{self, Monitor};
use crate::position::{self, Position, Target};
use crate::render::{Renderer, copy_argb};
use view::{Action, Hover, Key, View};

/// For the preview when the system does not say what the monitor is like.
const UNKNOWN: Monitor = Monitor {
    width: 1920,
    height: 1080,
    scale: 1.0,
};

/// Runs the editor on the calling thread, which must be the main one. `path` is the file that `config` came from. Returns
/// the new position if it was saved.
pub fn run(target: Target, config: &Config, path: &Path) -> Result<Option<Position>> {
    let renderer = Renderer::new(config.style.clone(), config.font_locale())?;
    let event_loop = EventLoop::new()
        .context("cannot open the position editor: it needs a desktop session. Without one, set position_x and position_y in the settings file")?;
    event_loop.set_control_flow(ControlFlow::Wait);
    let mut editor = Editor {
        target,
        config,
        path,
        renderer: Some(renderer),
        open: None,
        modifiers: ModifiersState::empty(),
        result: Ok(None),
    };
    event_loop
        .run_app(&mut editor)
        .context("the position editor failed")?;
    editor.result
}

struct Editor<'a> {
    target: Target,
    config: &'a Config,
    path: &'a Path,
    /// Until the window is open.
    renderer: Option<Renderer>,
    open: Option<Open>,
    modifiers: ModifiersState,
    result: Result<Option<Position>>,
}

struct Open {
    view: View,
    surface: Surface<Rc<Window>, Rc<Window>>,
    window: Rc<Window>,
}

/// softbuffer's errors cannot be sent between threads, which anyhow asks for.
fn drawing_failed(e: SoftBufferError) -> anyhow::Error {
    anyhow!("cannot draw the position editor: {e}")
}

/// What the preview stands for.
fn frame(target: Target, config: &Config, window: &Window) -> Monitor {
    if target == Target::Camera {
        return Monitor {
            width: config.camera.width,
            height: config.camera.height,
            scale: config.camera.scale(),
        };
    }
    let monitor = overlay::preview_monitor(&config.overlay).or_else(|| {
        let monitor = overlay::find_monitor(window, &config.overlay.monitor)?;
        let size = monitor.size();
        Some(Monitor {
            width: size.width,
            height: size.height,
            scale: monitor.scale_factor() as f32,
        })
    });
    monitor
        .filter(|m| m.width > 0 && m.height > 0)
        .unwrap_or(UNKNOWN)
}

impl Open {
    fn new(
        event_loop: &ActiveEventLoop,
        target: Target,
        config: &Config,
        renderer: Renderer,
    ) -> Result<Self> {
        let attributes = Window::default_attributes()
            .with_title("airsub: subtitle position")
            .with_inner_size(LogicalSize::new(960.0, 700.0))
            .with_min_inner_size(LogicalSize::new(480.0, 360.0));
        let attributes = icon::add(attributes, event_loop);
        let window = Rc::new(event_loop.create_window(attributes)?);
        let context = Context::new(window.clone()).map_err(drawing_failed)?;
        let surface = Surface::new(&context, window.clone()).map_err(drawing_failed)?;
        let view = View::new(target, config, frame(target, config, &window), renderer);
        window.request_redraw();
        Ok(Self {
            view,
            surface,
            window,
        })
    }

    fn draw(&mut self) -> Result<()> {
        let size = self.window.inner_size();
        let scale = self.window.scale_factor() as f32;
        self.view.resize(size.width, size.height, scale);
        let size = NonZeroU32::new(size.width).zip(NonZeroU32::new(size.height));
        let Some(((width, height), image)) = size.zip(self.view.draw()) else {
            return Ok(()); // minimized
        };
        self.surface.resize(width, height).map_err(drawing_failed)?;
        let mut buffer = self.surface.buffer_mut().map_err(drawing_failed)?;
        copy_argb(&image, 1.0, &mut buffer);
        for pixel in buffer.iter_mut() {
            *pixel &= 0xFF_FF_FF; // softbuffer reserves the rest
        }
        self.window.pre_present_notify();
        buffer.present().map_err(drawing_failed)
    }

    fn update_cursor(&self) {
        let icon = match self.view.hover() {
            Hover::Subtitle if self.view.is_dragging() => CursorIcon::Grabbing,
            Hover::Subtitle => CursorIcon::Grab,
            Hover::Button => CursorIcon::Pointer,
            Hover::Nothing => CursorIcon::Default,
        };
        self.window.set_cursor(icon);
    }
}

/// Repeated ones only move the subtitle: one press must not save what the next one did not mean.
fn key(event: &KeyEvent, modifiers: ModifiersState) -> Option<Key> {
    let has_command = modifiers.control_key() || modifiers.super_key();
    let key = match event.logical_key.as_ref() {
        WinitKey::Named(NamedKey::ArrowLeft) => return Some(Key::Left),
        WinitKey::Named(NamedKey::ArrowRight) => return Some(Key::Right),
        WinitKey::Named(NamedKey::ArrowUp) => return Some(Key::Up),
        WinitKey::Named(NamedKey::ArrowDown) => return Some(Key::Down),
        WinitKey::Named(NamedKey::Enter) => Key::Save,
        WinitKey::Named(NamedKey::Escape) => Key::Cancel,
        WinitKey::Character("s" | "S") if has_command => Key::Save,
        WinitKey::Character(_) if has_command || modifiers.alt_key() => return None,
        WinitKey::Character("r" | "R") => Key::Reset,
        WinitKey::Character("c" | "C") => Key::Center,
        WinitKey::Character("t" | "T") => Key::Sample,
        _ => return None,
    };
    (!event.repeat).then_some(key)
}

/// What becomes of the window.
#[derive(Debug, PartialEq)]
enum Outcome {
    Stay,
    Redraw,
    /// With the position if it was saved.
    Close(Option<Position>),
}

/// The only place that writes to the settings file.
fn carry_out(action: Action, view: &mut View, target: Target, path: &Path) -> Outcome {
    match action {
        Action::Nothing => Outcome::Stay,
        Action::Redraw => Outcome::Redraw,
        Action::Cancel => Outcome::Close(None),
        Action::Save => {
            let position = view.position();
            match position::save(path, target, position) {
                Ok(()) => Outcome::Close(Some(position)),
                // Stays open, so that the position is not lost.
                Err(e) => {
                    log::error!("{e:#}");
                    view.set_problem(format!("Not saved: {e:#}"));
                    Outcome::Redraw
                }
            }
        }
    }
}

impl ApplicationHandler for Editor<'_> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let Some(renderer) = self.renderer.take() else {
            return;
        };
        match Open::new(event_loop, self.target, self.config, renderer) {
            Ok(open) => self.open = Some(open),
            Err(e) => {
                self.result = Err(e.context("cannot open the position editor"));
                event_loop.exit();
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(open) = &mut self.open else {
            return;
        };
        let view = &mut open.view;
        let action = match event {
            WindowEvent::RedrawRequested => {
                if let Err(e) = open.draw() {
                    self.result = Err(e);
                    event_loop.exit();
                }
                return;
            }
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => Action::Redraw,
            WindowEvent::CloseRequested => Action::Cancel,
            WindowEvent::ModifiersChanged(modifiers) => {
                self.modifiers = modifiers.state();
                view.set_shift(self.modifiers.shift_key());
                Action::Nothing
            }
            WindowEvent::Focused(false) => view.let_go(),
            WindowEvent::CursorMoved { position, .. } => {
                view.pointer_moved(position.x as f32, position.y as f32)
            }
            WindowEvent::CursorLeft { .. } => view.pointer_left(),
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => match state {
                ElementState::Pressed => view.pointer_pressed(),
                ElementState::Released => view.pointer_released(),
            },
            // Synthetic ones are keys that were down before the window had the focus, such as the Enter that started it.
            WindowEvent::KeyboardInput {
                event,
                is_synthetic: false,
                ..
            } if event.state == ElementState::Pressed => {
                key(&event, self.modifiers).map_or(Action::Nothing, |key| view.key(key))
            }
            _ => return,
        };
        let outcome = carry_out(action, view, self.target, self.path);
        open.update_cursor();
        match outcome {
            Outcome::Stay => {}
            Outcome::Redraw => open.window.request_redraw(),
            Outcome::Close(saved) => {
                self.result = Ok(saved);
                event_loop.exit();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::position::Vertical;
    use std::fs;

    const SETTINGS: &str = "\
# mine
[overlay]
max_lines = 3 # three
position_x = 0.25 # left

[camera]
position_y = 0.75
";

    /// An editor of a settings file with the subtitle moved to the lower right corner.
    fn moved(target: Target, path: &Path) -> View {
        let config = Config::parse(&fs::read_to_string(path).unwrap()).unwrap();
        let renderer = Renderer::new(config.style.clone(), "ko").unwrap();
        let mut view = View::new(target, &config, UNKNOWN, renderer);
        view.resize(960, 700, 1.0);
        view.set_shift(true);
        for _ in 0..200 {
            view.key(Key::Right);
            view.key(Key::Down);
        }
        view
    }

    #[test]
    fn only_saving_writes_and_only_the_position() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("my.toml");
        fs::write(&path, SETTINGS).unwrap();
        for target in [Target::Screen, Target::Camera] {
            let mut view = moved(target, &path);
            for (key, outcome) in [
                (Key::Sample, Outcome::Redraw),
                (Key::Cancel, Outcome::Close(None)),
            ] {
                let action = view.key(key);
                assert_eq!(carry_out(action, &mut view, target, &path), outcome);
                assert_eq!(fs::read_to_string(&path).unwrap(), SETTINGS);
            }
        }

        let corner = Position {
            x: 1.0,
            y: Vertical::At(1.0),
        };
        let mut view = moved(Target::Screen, &path);
        let action = view.key(Key::Save);
        let outcome = carry_out(action, &mut view, Target::Screen, &path);
        assert_eq!(outcome, Outcome::Close(Some(corner)));
        let expected = SETTINGS.replace(
            "position_x = 0.25 # left\n",
            "position_x = 1.0 # left\nposition_y = 1.0\n",
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), expected);
    }

    #[test]
    fn a_failed_save_keeps_the_window_and_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("my.toml");
        fs::write(&path, SETTINGS).unwrap();
        let mut view = moved(Target::Camera, &path);
        // Somebody else is in the middle of an edit.
        fs::write(&path, "[camera").unwrap();
        let action = view.key(Key::Save);
        let outcome = carry_out(action, &mut view, Target::Camera, &path);
        assert_eq!(outcome, Outcome::Redraw);
        assert!(view.is_changed());
        assert_eq!(fs::read_to_string(&path).unwrap(), "[camera");
    }
}
