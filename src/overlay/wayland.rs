//! Wayland: a wlr-layer-shell surface on the overlay layer, with an empty input region and no keyboard, drawn into shared
//! memory. Wayland blends ARGB buffers by each pixel's alpha.

use std::time::Instant;

use anyhow::{Context, Result, anyhow};
use smithay_client_toolkit::compositor::{CompositorHandler, CompositorState, Region};
use smithay_client_toolkit::output::{OutputHandler, OutputInfo, OutputState};
use smithay_client_toolkit::reexports::calloop::EventLoop;
use smithay_client_toolkit::reexports::calloop::ping::make_ping;
use smithay_client_toolkit::reexports::calloop_wayland_source::WaylandSource;
use smithay_client_toolkit::reexports::client::globals::registry_queue_init;
use smithay_client_toolkit::reexports::client::protocol::wl_output::{Transform, WlOutput};
use smithay_client_toolkit::reexports::client::protocol::wl_shm::Format;
use smithay_client_toolkit::reexports::client::protocol::wl_surface::WlSurface;
use smithay_client_toolkit::reexports::client::{Connection, EventQueue, QueueHandle};
use smithay_client_toolkit::registry::{ProvidesRegistryState, RegistryState};
use smithay_client_toolkit::shell::WaylandSurface;
use smithay_client_toolkit::shell::wlr_layer::{
    Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
    LayerSurfaceConfigure,
};
use smithay_client_toolkit::shm::slot::SlotPool;
use smithay_client_toolkit::shm::{Shm, ShmHandler};
use smithay_client_toolkit::{delegate_dispatch2, delegate_registry, registry_handlers};
use tiny_skia::Pixmap;

use super::{Controller, Monitor, Next, OverlayWindow};
use crate::config::{OverlayConfig, match_monitor};
use crate::position::{Position, Vertical};
use crate::render::copy_bgra;

/// A connection to a compositor that has everything the overlay needs.
pub struct Session {
    connection: Connection,
    queue: EventQueue<State>,
    state: State,
}

struct State {
    registry: RegistryState,
    window: LayerWindow,
    /// What happened to the surface, for the controller.
    closed: bool,
    configured: bool,
    outputs_changed: bool,
}

struct LayerWindow {
    config: OverlayConfig,
    handle: QueueHandle<State>,
    compositor: CompositorState,
    layer_shell: LayerShell,
    shm: Shm,
    outputs: OutputState,
    /// With its scale and its size in logical pixels.
    output: Option<(WlOutput, i32, (u32, u32))>,
    surface: Option<Surface>,
}

struct Surface {
    layer: LayerSurface,
    output: WlOutput,
    pool: SlotPool,
    /// The compositor allowed drawing.
    configured: bool,
    /// In logical pixels.
    size: (u32, u32),
    place: Place,
}

/// What the compositor is told about where the surface goes. It counts from the edges of the output.
#[derive(Clone, Copy, PartialEq)]
struct Place {
    anchor: Anchor,
    /// Panels reserve room for themselves. -1: cover them, so that all of the output is there to choose from. 0: move out
    /// of their way.
    zone: i32,
    /// In logical pixels.
    top: i32,
    left: i32,
}

impl Place {
    /// `output` and `size` are in logical pixels.
    fn new(position: Position, output: (u32, u32), size: (u32, u32)) -> Self {
        let (left, top) = position.origin(output, size, 1.0);
        let is_centered = position.x == 0.5 && matches!(position.y, Vertical::Margin(_));
        Self {
            anchor: if is_centered {
                Anchor::TOP // the compositor centers it in the room that panels leave
            } else {
                Anchor::TOP | Anchor::LEFT
            },
            zone: match position.y {
                Vertical::At(_) => -1,
                Vertical::Margin(_) => 0,
            },
            top: top as i32,
            left: if is_centered { 0 } else { left as i32 },
        }
    }

    fn apply(self, layer: &LayerSurface) {
        layer.set_anchor(self.anchor);
        layer.set_exclusive_zone(self.zone);
        layer.set_margin(self.top, 0, 0, self.left);
    }
}

impl Session {
    /// Fails if there is no compositor, or one without the layer shell, such as GNOME's.
    pub fn connect(config: &OverlayConfig) -> Result<Self> {
        let connection = Connection::connect_to_env().context("cannot connect to Wayland")?;
        let (globals, mut queue) = registry_queue_init(&connection)?;
        let handle = queue.handle();
        let layer_shell = LayerShell::bind(&globals, &handle).map_err(|_| {
            anyhow!("this Wayland compositor has no layer shell (zwlr_layer_shell_v1)")
        })?;
        let mut state = State {
            registry: RegistryState::new(&globals),
            window: LayerWindow {
                config: config.clone(),
                compositor: CompositorState::bind(&globals, &handle)?,
                layer_shell,
                shm: Shm::bind(&globals, &handle)?,
                outputs: OutputState::new(&globals, &handle),
                output: None,
                surface: None,
                handle,
            },
            closed: false,
            configured: false,
            outputs_changed: false,
        };
        // The outputs introduce themselves.
        queue.roundtrip(&mut state)?;
        queue.roundtrip(&mut state)?;
        Ok(Self {
            connection,
            queue,
            state,
        })
    }

    pub fn monitor(&mut self) -> Option<Monitor> {
        self.state.window.monitor()
    }

    pub fn run(self, mut controller: Controller) -> Result<()> {
        let Self {
            connection,
            queue,
            mut state,
        } = self;
        let mut event_loop: EventLoop<State> = EventLoop::try_new()?;
        WaylandSource::new(connection, queue)
            .insert(event_loop.handle())
            .map_err(|e| anyhow!("cannot listen to Wayland: {e}"))?;
        let (ping, mail) = make_ping()?;
        event_loop
            .handle()
            .insert_source(mail, |(), (), _| {})
            .map_err(|e| anyhow!("cannot listen to the mailbox: {e}"))?;
        controller.mailbox().set_waker(move || ping.ping());
        loop {
            if std::mem::take(&mut state.closed) {
                state.window.surface = None;
                controller.window_lost();
            }
            if std::mem::take(&mut state.outputs_changed) && state.window.output_is_stale() {
                controller.monitor_changed();
            }
            if std::mem::take(&mut state.configured) {
                controller.repaint(&mut state.window)?;
            }
            let now = Instant::now();
            let timeout = match controller.step(&mut state.window, now)? {
                Next::Exit => return Ok(()),
                Next::Wait(until) => until.map(|at| at.saturating_duration_since(now)),
            };
            event_loop
                .dispatch(timeout, &mut state)
                .context("lost the connection to the Wayland compositor")?;
        }
    }
}

fn logical_size(info: &OutputInfo) -> Option<(i32, i32)> {
    info.logical_size.or_else(|| {
        let mode = info.modes.iter().find(|m| m.current)?;
        let (w, h) = mode.dimensions;
        let sideways = matches!(
            info.transform,
            Transform::_90 | Transform::_270 | Transform::Flipped90 | Transform::Flipped270
        );
        let (w, h) = if sideways { (h, w) } else { (w, h) };
        Some((w / info.scale_factor.max(1), h / info.scale_factor.max(1)))
    })
}

impl LayerWindow {
    fn find_output(&self) -> Option<(WlOutput, OutputInfo)> {
        let mut outputs: Vec<_> = self
            .outputs
            .outputs()
            .filter_map(|o| self.outputs.info(&o).map(|info| (o, info)))
            .filter(|(_, info)| logical_size(info).is_some_and(|(w, h)| w > 0 && h > 0))
            .collect();
        let names: Vec<_> = outputs
            .iter()
            .map(|(_, i)| format!("{} {} {}", i.name.as_deref().unwrap_or(""), i.make, i.model))
            .collect();
        let wanted = &self.config.monitor;
        let i = match_monitor(&names, wanted).or_else(|| {
            log::warn!("no monitor matches overlay.monitor = {wanted:?}; there are: {names:?}");
            (!names.is_empty()).then_some(0)
        })?;
        Some(outputs.swap_remove(i))
    }

    /// The overlay is visible, and its output is gone or has another size or scale.
    fn output_is_stale(&self) -> bool {
        let (Some(_), Some((output, scale, size))) = (&self.surface, &self.output) else {
            return false;
        };
        self.outputs.info(output).is_none_or(|info| {
            let now = logical_size(&info).map(|(w, h)| (w as u32, h as u32));
            info.scale_factor.max(1) != *scale || now != Some(*size)
        })
    }

    fn open(&self, output: &WlOutput, size: (u32, u32), place: Place) -> Result<Surface> {
        let surface = self.compositor.create_surface(&self.handle);
        // An empty input region: the pointer and touches go to what is below.
        let nothing = Region::new(&self.compositor)?;
        surface.set_input_region(Some(nothing.wl_region()));
        let layer = self.layer_shell.create_layer_surface(
            &self.handle,
            surface,
            Layer::Overlay,
            Some("airsub"),
            Some(output),
        );
        place.apply(&layer);
        layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        layer.set_size(size.0, size.1);
        layer.commit(); // without a buffer: asks for the first configure
        Ok(Surface {
            layer,
            output: output.clone(),
            pool: SlotPool::new(4096, &self.shm)?,
            configured: false,
            size,
            place,
        })
    }
}

impl OverlayWindow for LayerWindow {
    fn monitor(&mut self) -> Option<Monitor> {
        let Some((output, info)) = self.find_output() else {
            self.output = None;
            return None;
        };
        let scale = info.scale_factor.max(1);
        let (width, height) = logical_size(&info)?;
        self.output = Some((output, scale, (width as u32, height as u32)));
        Some(Monitor {
            width: (width * scale) as u32,
            height: (height * scale) as u32,
            scale: scale as f32,
        })
    }

    fn present(&mut self, image: &Pixmap, position: Position, opacity: f32) -> Result<()> {
        let Some((output, scale, output_size)) = self.output.clone() else {
            return Ok(());
        };
        let size = (image.width() / scale as u32, image.height() / scale as u32);
        let place = Place::new(position, output_size, size);
        if self.surface.as_ref().is_some_and(|s| s.output != output) {
            self.surface = None;
        }
        let surface = match &mut self.surface {
            Some(surface) => surface,
            // Drawn by `Controller::repaint` once it is configured.
            None => {
                self.surface = Some(self.open(&output, size, place)?);
                return Ok(());
            }
        };
        if surface.size != size {
            surface.layer.set_size(size.0, size.1);
            surface.size = size;
        }
        if surface.place != place {
            place.apply(&surface.layer);
            surface.place = place;
        }
        if !surface.configured {
            return Ok(());
        }
        let (width, height) = (image.width() as i32, image.height() as i32);
        let (buffer, pixels) =
            surface
                .pool
                .create_buffer(width, height, width * 4, Format::Argb8888)?;
        copy_bgra(image, opacity, pixels);
        let wl_surface = surface.layer.wl_surface();
        buffer.attach_to(wl_surface)?;
        wl_surface.set_buffer_scale(scale);
        wl_surface.damage_buffer(0, 0, width, height);
        surface.layer.commit();
        Ok(())
    }

    /// Destroys the surface and its memory, so that the compositor can use its fast paths for full-screen games again.
    fn hide(&mut self) -> Result<()> {
        self.surface = None;
        Ok(())
    }
}

impl LayerShellHandler for State {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, layer: &LayerSurface) {
        if let Some(surface) = &self.window.surface
            && surface.layer == *layer
        {
            self.closed = true;
        }
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        layer: &LayerSurface,
        _: LayerSurfaceConfigure,
        _: u32,
    ) {
        if let Some(surface) = &mut self.window.surface
            && surface.layer == *layer
            && !surface.configured
        {
            surface.configured = true;
            self.configured = true;
        }
    }
}

impl OutputHandler for State {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.window.outputs
    }

    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlOutput) {}

    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlOutput) {
        self.outputs_changed = true;
    }

    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlOutput) {
        self.outputs_changed = true;
    }
}

impl CompositorHandler for State {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlSurface,
        _: i32,
    ) {
    }

    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlSurface,
        _: Transform,
    ) {
    }

    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlSurface, _: u32) {}

    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlSurface,
        _: &WlOutput,
    ) {
    }

    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlSurface,
        _: &WlOutput,
    ) {
    }
}

impl ShmHandler for State {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.window.shm
    }
}

impl ProvidesRegistryState for State {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }

    registry_handlers![OutputState];
}

delegate_registry!(State);
delegate_dispatch2!(State);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_chosen_positions_ignore_panels() {
        let place = |x, y| Place::new(Position { x, y }, (1920, 1080), (1520, 80));
        let default = place(0.5, Vertical::Margin(24.0));
        assert!(default.anchor == Anchor::TOP);
        assert_eq!((default.zone, default.top, default.left), (0, 24, 0));
        let corner = place(1.0, Vertical::At(1.0));
        assert!(corner.anchor == Anchor::TOP | Anchor::LEFT);
        assert_eq!((corner.zone, corner.top, corner.left), (-1, 1000, 400));
        let middle = place(0.5, Vertical::At(0.5));
        assert_eq!((middle.zone, middle.top, middle.left), (-1, 500, 200));
    }
}
