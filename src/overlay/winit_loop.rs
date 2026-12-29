//! The winit event loop that the Windows, macOS and X11 backends share. It sleeps until there is mail or a deadline.

use std::time::Instant;

use anyhow::{Context, Result};
use winit::application::ApplicationHandler;
use winit::event::{StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::WindowId;

use super::{Controller, Next, OverlayWindow};

struct App<W, F> {
    controller: Controller,
    create: F,
    window: Option<W>,
    result: Result<()>,
}

/// Runs until the controller is done. `create` makes the window once the loop is running.
pub fn run<W: OverlayWindow>(
    event_loop: EventLoop<()>,
    controller: Controller,
    create: impl FnMut(&ActiveEventLoop) -> Result<W>,
) -> Result<()> {
    let proxy = event_loop.create_proxy();
    controller.mailbox().set_waker(move || {
        let _ = proxy.send_event(()); // Err: the loop has ended
    });
    let mut app = App {
        controller,
        create,
        window: None,
        result: Ok(()),
    };
    event_loop
        .run_app(&mut app)
        .context("the window event loop failed")?;
    app.result
}

impl<W: OverlayWindow, F> App<W, F> {
    fn with_window(
        &mut self,
        event_loop: &ActiveEventLoop,
        action: impl FnOnce(&mut Controller, &mut W) -> Result<Next>,
    ) {
        let Some(window) = &mut self.window else {
            return;
        };
        match action(&mut self.controller, window) {
            Ok(Next::Wait(until)) => {
                event_loop.set_control_flow(until.map_or(ControlFlow::Wait, ControlFlow::WaitUntil))
            }
            Ok(Next::Exit) => event_loop.exit(),
            Err(e) => {
                self.result = Err(e);
                event_loop.exit();
            }
        }
    }

    fn step(&mut self, event_loop: &ActiveEventLoop) {
        self.with_window(event_loop, |c, w| c.step(w, Instant::now()));
    }
}

impl<W, F> ApplicationHandler<()> for App<W, F>
where
    W: OverlayWindow,
    F: FnMut(&ActiveEventLoop) -> Result<W>,
{
    fn new_events(&mut self, event_loop: &ActiveEventLoop, cause: StartCause) {
        if matches!(cause, StartCause::ResumeTimeReached { .. }) {
            self.step(event_loop);
        }
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_none() {
            match (self.create)(event_loop) {
                Ok(window) => self.window = Some(window),
                Err(e) => {
                    self.result = Err(e.context("cannot create the overlay window"));
                    event_loop.exit();
                    return;
                }
            }
        }
        self.step(event_loop); // what came in before the loop could be woken
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, (): ()) {
        self.step(event_loop);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::RedrawRequested => self.with_window(event_loop, |c, w| {
                c.repaint(w)?;
                c.step(w, Instant::now())
            }),
            WindowEvent::ScaleFactorChanged { .. } => self.with_window(event_loop, |c, w| {
                c.monitor_changed();
                c.step(w, Instant::now())
            }),
            // There is no button to close it with, so this is the system asking.
            WindowEvent::CloseRequested => event_loop.exit(),
            _ => {}
        }
    }
}

/// The configured one of winit's monitors.
pub fn find_monitor(
    window: &winit::window::Window,
    wanted: &str,
) -> Option<winit::monitor::MonitorHandle> {
    let mut monitors: Vec<_> = window.available_monitors().collect();
    let primary = window.primary_monitor();
    let names: Vec<_> = monitors
        .iter()
        .map(|m| m.name().unwrap_or_default())
        .collect();
    if wanted.trim().is_empty()
        && let Some(primary) = primary
    {
        return Some(primary);
    }
    let i = crate::config::match_monitor(&names, wanted).or_else(|| {
        log::warn!("no monitor matches overlay.monitor = {wanted:?}; there are: {names:?}");
        (!monitors.is_empty()).then_some(0)
    })?;
    Some(monitors.swap_remove(i))
}
