//! The native runtime: a winit 0.30 event loop driving egui (egui-winit) and wgpu
//! (egui-wgpu) for the main window.
//!
//! Repaints happen on input, on backend wake-ups (a user event sent by the backend's
//! waker) and when egui asks for one; frames are capped at `max_fps`. While data is
//! streaming the app asks for continuous repaints, otherwise the loop sleeps.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Context as _;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition};
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::window::{Icon, Window, WindowId};

use crate::app::{App, AppOptions};
use crate::backend::Backend;
use crate::backend::real::{RealBackend, RealConfig};
use crate::config::Config;
use crate::gpu::{FrameOutcome, Gpu};

/// Events sent into the loop from other threads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UserEvent {
    /// The backend queued messages.
    Wake,
}

/// How to run.
#[derive(Clone, Debug, Default)]
pub struct RunOptions {
    /// Config file (`None` = the platform default; it is created on exit).
    pub config_path: Option<PathBuf>,
    /// Render this many frames without connecting, then exit (CI check of the GPU path).
    /// Auto-connect is forced off so the check does not need the network: the window shows
    /// the default Taiwan source before it connects.
    pub smoke_test: Option<u32>,
}

/// An RGBA window icon: a rounded orange square with a white seismogram.
pub fn icon_rgba(size: u32) -> Vec<u8> {
    let s = size as f32;
    let r = s * 0.22;
    let mut px = vec![0u8; (size * size * 4) as usize];
    for y in 0..size {
        for x in 0..size {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            // Rounded-rectangle coverage.
            let dx = (r - fx).max(fx - (s - r)).max(0.0);
            let dy = (r - fy).max(fy - (s - r)).max(0.0);
            let inside = (dx * dx + dy * dy).sqrt() <= r;
            if !inside {
                continue;
            }
            let i = ((y * size + x) * 4) as usize;
            let mut c = [0xFF, 0x8A, 0x3D, 0xFF];
            // Seismogram: a decaying burst around the middle.
            let t = fx / s;
            let env = (-((t - 0.45) * 7.0).powi(2)).exp();
            let trace = 0.5 + 0.32 * env * (t * 60.0).sin();
            if (fy / s - trace).abs() < 0.045 {
                c = [0xFF, 0xFF, 0xFF, 0xFF];
            }
            px[i..i + 4].copy_from_slice(&c);
        }
    }
    px
}

struct Runtime {
    app: App,
    ctx: egui::Context,
    window: Option<Arc<Window>>,
    gpu: Option<Gpu>,
    egui_state: Option<egui_winit::State>,
    next_repaint: Option<Instant>,
    last_frame: Instant,
    frames: u32,
    smoke: Option<u32>,
    started: Instant,
    error: Option<anyhow::Error>,
    vsync: bool,
    exiting: bool,
}

impl Runtime {
    fn create_window(&mut self, event_loop: &ActiveEventLoop) -> anyhow::Result<()> {
        let wc = &self.app.core.config.window;
        let mut attrs = Window::default_attributes()
            .with_title("QuakeNeko")
            .with_inner_size(LogicalSize::new(wc.width as f64, wc.height as f64))
            .with_min_inner_size(LogicalSize::new(640.0, 400.0))
            .with_maximized(wc.maximized);
        if let (Some(x), Some(y)) = (wc.x, wc.y) {
            attrs = attrs.with_position(PhysicalPosition::new(x, y));
        }
        if let Ok(icon) = Icon::from_rgba(icon_rgba(64), 64, 64) {
            attrs = attrs.with_window_icon(Some(icon));
        }
        let window = Arc::new(
            event_loop
                .create_window(attrs)
                .context("creating the window")?,
        );
        let perf = &self.app.core.config.performance;
        let gpu = Gpu::new(
            Box::new(event_loop.owned_display_handle()),
            window.clone(),
            perf.vsync,
            perf.msaa,
        )?;
        log::info!("GPU: {}", gpu.adapter_summary());
        let state = egui_winit::State::new(
            self.ctx.clone(),
            egui::ViewportId::ROOT,
            &window,
            Some(window.scale_factor() as f32),
            window.theme(),
            Some(gpu.max_texture_side()),
        );
        self.vsync = perf.vsync;
        self.window = Some(window.clone());
        self.gpu = Some(gpu);
        self.egui_state = Some(state);
        window.request_redraw();
        Ok(())
    }

    fn remember_geometry(&mut self) {
        let Some(w) = &self.window else { return };
        let sf = w.scale_factor();
        let size = w.inner_size().to_logical::<f64>(sf);
        let wc = &mut self.app.core.config.window;
        wc.maximized = w.is_maximized();
        if !wc.maximized {
            wc.width = size.width as f32;
            wc.height = size.height as f32;
            if let Ok(p) = w.outer_position() {
                wc.x = Some(p.x);
                wc.y = Some(p.y);
            }
        }
    }

    fn redraw(&mut self, event_loop: &ActiveEventLoop) {
        if self.exiting {
            return;
        }
        let (Some(window), Some(gpu), Some(state)) = (
            self.window.clone(),
            self.gpu.as_mut(),
            self.egui_state.as_mut(),
        ) else {
            return;
        };
        let perf = self.app.core.config.performance.clone();
        if perf.vsync != self.vsync {
            gpu.set_vsync(perf.vsync);
            self.vsync = perf.vsync;
        }
        let input = state.take_egui_input(&window);
        let app = &mut self.app;
        let mut output = self.ctx.run_ui(input, |ui| app.ui(ui));
        state.handle_platform_output(&window, std::mem::take(&mut output.platform_output));
        let ppp = output.pixels_per_point;
        let primitives = self.ctx.tessellate(std::mem::take(&mut output.shapes), ppp);
        let clear: egui::Rgba = self.ctx.global_style().visuals.extreme_bg_color.into();
        let result = gpu.render(&primitives, &output.textures_delta, ppp, clear);
        // Every path of `Gpu::render` uploads/frees the deltas; mark them handled.
        output.textures_delta.clear();
        match result {
            Ok(FrameOutcome::Presented | FrameOutcome::Skipped) => {}
            Ok(FrameOutcome::Recovered) => window.request_redraw(),
            Err(e) => {
                self.error = Some(e);
                event_loop.exit();
                return;
            }
        }
        self.frames += 1;
        self.last_frame = Instant::now();
        let viewport = output.viewport_output.get(&egui::ViewportId::ROOT);
        let close = viewport.is_some_and(|v| {
            v.commands
                .iter()
                .any(|c| matches!(c, egui::ViewportCommand::Close))
        });
        if close {
            self.shutdown(event_loop);
            return;
        }
        if let Some(n) = self.smoke {
            if self.frames >= n {
                self.exiting = true;
                println!(
                    "smoke-test ok: {} frames, adapter={}",
                    self.frames,
                    gpu_summary(&self.gpu)
                );
                event_loop.exit();
            } else if self.started.elapsed() > Duration::from_secs(30) {
                self.error = Some(anyhow::anyhow!(
                    "smoke test rendered only {} frames in 30 s",
                    self.frames
                ));
                event_loop.exit();
            }
            return;
        }
        let min_interval = Duration::from_secs_f64(1.0 / perf.max_fps.max(1) as f64);
        let delay = viewport.map(|v| v.repaint_delay).unwrap_or(Duration::MAX);
        self.next_repaint = if delay == Duration::MAX {
            None
        } else {
            Some(self.last_frame + delay.max(min_interval))
        };
    }

    fn shutdown(&mut self, event_loop: &ActiveEventLoop) {
        if self.exiting {
            return;
        }
        self.exiting = true;
        if self.smoke.is_none() {
            self.remember_geometry();
            self.app.save();
        }
        event_loop.exit();
    }
}

fn gpu_summary(gpu: &Option<Gpu>) -> String {
    gpu.as_ref().map(Gpu::adapter_summary).unwrap_or_default()
}

impl ApplicationHandler<UserEvent> for Runtime {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_none()
            && let Err(e) = self.create_window(event_loop)
        {
            self.error = Some(e);
            event_loop.exit();
        }
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::Wake => {
                if let Some(w) = &self.window {
                    // Respect the frame cap: draw now or at the next allowed time.
                    let min = Duration::from_secs_f64(
                        1.0 / self.app.core.config.performance.max_fps.max(1) as f64,
                    );
                    let due = self.last_frame + min;
                    if Instant::now() >= due {
                        w.request_redraw();
                    } else {
                        self.next_repaint = Some(self.next_repaint.map_or(due, |t| t.min(due)));
                    }
                }
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let Some(window) = self.window.clone() else {
            return;
        };
        if let Some(state) = self.egui_state.as_mut() {
            let r = state.on_window_event(&window, &event);
            if r.repaint {
                window.request_redraw();
            }
        }
        match event {
            WindowEvent::CloseRequested => {
                if self.smoke.is_some() || self.app.on_close_requested() {
                    self.shutdown(event_loop);
                } else {
                    window.request_redraw(); // show the confirmation dialog
                }
            }
            WindowEvent::Resized(size) => {
                if let Some(g) = self.gpu.as_mut() {
                    g.resize(size.width, size.height);
                }
                window.request_redraw();
            }
            WindowEvent::ScaleFactorChanged { .. } | WindowEvent::ThemeChanged(_) => {
                window.request_redraw()
            }
            WindowEvent::RedrawRequested => self.redraw(event_loop),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.smoke.is_some() {
            if let Some(w) = &self.window {
                w.request_redraw();
            }
            event_loop.set_control_flow(ControlFlow::Poll);
            return;
        }
        match self.next_repaint {
            Some(t) if t <= Instant::now() => {
                self.next_repaint = None;
                if let Some(w) = &self.window {
                    w.request_redraw();
                }
                event_loop.set_control_flow(ControlFlow::Wait);
            }
            Some(t) => event_loop.set_control_flow(ControlFlow::WaitUntil(t)),
            None => event_loop.set_control_flow(ControlFlow::Wait),
        }
    }
}

/// Builds the real SeedLink/FDSN/pipeline backend.
fn make_backend(config: &Config, proxy: EventLoopProxy<UserEvent>) -> Box<dyn Backend> {
    let backend = RealBackend::spawn(RealConfig {
        settings: config.backend_settings(),
        ..RealConfig::default()
    });
    backend.set_waker(Arc::new(move || {
        let _ = proxy.send_event(UserEvent::Wake);
    }));
    Box::new(backend)
}

/// Runs the application until the window closes.
pub fn run(opts: RunOptions) -> anyhow::Result<()> {
    let config_path = opts.config_path.clone().or_else(Config::default_path);
    // The smoke test goes through exactly the same start-up path as a normal launch
    // (config, layout, fonts, theme, backend, auto-connect); it only never saves.
    let (mut config, warning) = match &config_path {
        Some(p) => Config::load_or_default(p),
        None => (Config::default(), None),
    };
    config.migrate();
    if let Some(w) = &warning {
        log::warn!("config: {w}");
    }
    if opts.smoke_test.is_some() {
        // Same window and GPU path as a normal launch, but do not open a socket.
        config.general.auto_connect = false;
    }
    let event_loop = EventLoop::<UserEvent>::with_user_event()
        .build()
        .context("creating the event loop")?;
    let backend = make_backend(&config, event_loop.create_proxy());
    let smoke = opts.smoke_test.is_some();
    let options = AppOptions {
        config_path,
        system_fonts: true,
        map_tiles: true,
        dialogs: !smoke,
        gpu: true,
        sync_clock: !smoke,
    };
    let mut app = App::new(config, backend, options);
    if let Some(w) = warning {
        let now = app.core.now();
        app.core
            .state
            .notify
            .toast(crate::backend::LogLevel::Warn, w, now);
    }
    let ctx = egui::Context::default();
    let mut rt = Runtime {
        app,
        ctx,
        window: None,
        gpu: None,
        egui_state: None,
        next_repaint: None,
        last_frame: Instant::now(),
        frames: 0,
        smoke: opts.smoke_test,
        started: Instant::now(),
        error: None,
        vsync: true,
        exiting: false,
    };
    event_loop.run_app(&mut rt).context("event loop")?;
    match rt.error {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_is_rounded_and_opaque_inside() {
        let px = icon_rgba(64);
        assert_eq!(px.len(), 64 * 64 * 4);
        assert_eq!(px[3], 0, "corner is transparent");
        let centre = ((32 * 64 + 5) * 4) as usize;
        assert_eq!(px[centre + 3], 255);
        assert!(
            px.chunks(4).any(|c| c == [255, 255, 255, 255]),
            "has a white trace"
        );
    }
}
