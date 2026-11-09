//! wgpu setup for the main window: instance, high-performance adapter, device, surface
//! configuration (vsync), optional MSAA, and the egui-wgpu renderer with qn-waveview's
//! GPU waveform renderer and qn-map's map renderer installed into its callback resources.

use std::sync::Arc;

use anyhow::{Context, anyhow};
use winit::window::Window;

/// What happened when a frame was drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameOutcome {
    /// Presented.
    Presented,
    /// Nothing drawn (occluded, timeout, zero size); try again later.
    Skipped,
    /// The surface was reconfigured or recreated; redraw soon.
    Recovered,
}

/// The GPU state of one window.
pub struct Gpu {
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    /// The device (shared with paint callbacks).
    pub device: wgpu::Device,
    /// The queue.
    pub queue: wgpu::Queue,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    /// egui's renderer (its `callback_resources` hold custom GPU widgets' state).
    pub renderer: egui_wgpu::Renderer,
    msaa_samples: u32,
    msaa_view: Option<wgpu::TextureView>,
    window: Arc<Window>,
}

impl Gpu {
    /// Creates the instance (with the event loop's display handle), surface, adapter
    /// (preferring a high-performance GPU), device and renderer.
    pub fn new(
        display: Box<dyn wgpu::wgt::WgpuHasDisplayHandle>,
        window: Arc<Window>,
        vsync: bool,
        msaa: u32,
    ) -> anyhow::Result<Self> {
        let instance = wgpu::Instance::new(
            wgpu::InstanceDescriptor::new_with_display_handle_from_env(display),
        );
        let surface = instance
            .create_surface(window.clone())
            .context("creating the window surface")?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
            apply_limit_buckets: false,
        }))
        .context("no compatible GPU adapter")?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("quakeneko"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits()),
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
            memory_hints: wgpu::MemoryHints::Performance,
            trace: wgpu::Trace::Off,
        }))
        .context("creating the GPU device")?;
        device.on_uncaptured_error(Arc::new(|e| log::error!("wgpu: {e}")));

        let caps = surface.get_capabilities(&adapter);
        let format =
            egui_wgpu::preferred_framebuffer_format(&caps.formats).map_err(|e| anyhow!("{e}"))?;
        let size = window.inner_size();
        let mut config = surface
            .get_default_config(&adapter, size.width.max(1), size.height.max(1))
            .ok_or_else(|| anyhow!("the surface is not supported by the adapter"))?;
        config.format = format;
        config.view_formats = vec![format];
        config.present_mode = present_mode(&caps.present_modes, vsync);
        config.desired_maximum_frame_latency = 2;
        surface.configure(&device, &config);

        let msaa_samples = if msaa >= 4
            && adapter
                .get_texture_format_features(format)
                .flags
                .sample_count_supported(4)
        {
            4
        } else {
            1
        };
        let mut renderer = egui_wgpu::Renderer::new(
            &device,
            format,
            egui_wgpu::RendererOptions {
                msaa_samples,
                ..Default::default()
            },
        );
        // The waveform widgets draw through paint callbacks into the same pass, so they
        // must use the same target format and sample count as egui's renderer.
        qn_waveview::gpu::install_into(&device, &mut renderer, format, msaa_samples);
        qn_map::gpu::install_into(&device, &mut renderer, format, msaa_samples);
        let mut gpu = Self {
            instance,
            adapter,
            device,
            queue,
            surface,
            config,
            renderer,
            msaa_samples,
            msaa_view: None,
            window,
        };
        gpu.rebuild_msaa();
        Ok(gpu)
    }

    /// `name (backend, device type)` of the adapter.
    pub fn adapter_summary(&self) -> String {
        let i = self.adapter.get_info();
        format!("{} ({:?}, {:?})", i.name, i.backend, i.device_type)
    }

    /// Maximum texture side (for egui's font atlas).
    pub fn max_texture_side(&self) -> usize {
        self.device.limits().max_texture_dimension_2d as usize
    }

    /// The surface's colour format.
    pub fn format(&self) -> wgpu::TextureFormat {
        self.config.format
    }

    /// Reconfigures for a new physical size (ignores zero sizes, e.g. when minimised).
    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        let max = self.device.limits().max_texture_dimension_2d;
        self.config.width = width.min(max);
        self.config.height = height.min(max);
        self.surface.configure(&self.device, &self.config);
        self.rebuild_msaa();
    }

    /// Turns vsync on or off.
    pub fn set_vsync(&mut self, vsync: bool) {
        let caps = self.surface.get_capabilities(&self.adapter);
        let mode = present_mode(&caps.present_modes, vsync);
        if mode != self.config.present_mode {
            self.config.present_mode = mode;
            self.surface.configure(&self.device, &self.config);
        }
    }

    fn rebuild_msaa(&mut self) {
        self.msaa_view = (self.msaa_samples > 1).then(|| {
            self.device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some("quakeneko-msaa"),
                    size: wgpu::Extent3d {
                        width: self.config.width,
                        height: self.config.height,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: self.msaa_samples,
                    dimension: wgpu::TextureDimension::D2,
                    format: self.config.format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                    view_formats: &[],
                })
                .create_view(&wgpu::TextureViewDescriptor::default())
        });
    }

    fn recreate_surface(&mut self) -> anyhow::Result<()> {
        self.surface = self
            .instance
            .create_surface(self.window.clone())
            .context("recreating the surface")?;
        self.surface.configure(&self.device, &self.config);
        Ok(())
    }

    /// Uploads textures, tessellated shapes, and draws one frame.
    pub fn render(
        &mut self,
        primitives: &[egui::ClippedPrimitive],
        textures_delta: &egui::TexturesDelta,
        pixels_per_point: f32,
        clear: egui::Rgba,
    ) -> anyhow::Result<FrameOutcome> {
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(f) => f,
            wgpu::CurrentSurfaceTexture::Suboptimal(f) => {
                // Draw this one, reconfigure for the next.
                let outcome = self.draw(f, primitives, textures_delta, pixels_per_point, clear);
                self.surface.configure(&self.device, &self.config);
                return outcome.map(|_| FrameOutcome::Recovered);
            }
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                self.apply_textures_only(textures_delta);
                return Ok(FrameOutcome::Skipped);
            }
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Validation => {
                self.apply_textures_only(textures_delta);
                self.surface.configure(&self.device, &self.config);
                return Ok(FrameOutcome::Recovered);
            }
            wgpu::CurrentSurfaceTexture::Lost => {
                self.apply_textures_only(textures_delta);
                self.recreate_surface()?;
                return Ok(FrameOutcome::Recovered);
            }
        };
        self.draw(frame, primitives, textures_delta, pixels_per_point, clear)
    }

    /// Keeps egui's texture state consistent when a frame is skipped.
    fn apply_textures_only(&mut self, textures_delta: &egui::TexturesDelta) {
        self.upload_textures(textures_delta);
        for id in &textures_delta.free {
            self.renderer.free_texture(id);
        }
    }

    fn upload_textures(&mut self, textures_delta: &egui::TexturesDelta) {
        for (id, deltas) in &textures_delta.set {
            for delta in deltas {
                self.renderer
                    .update_texture(&self.device, &self.queue, *id, delta);
            }
        }
    }

    fn draw(
        &mut self,
        frame: wgpu::SurfaceTexture,
        primitives: &[egui::ClippedPrimitive],
        textures_delta: &egui::TexturesDelta,
        pixels_per_point: f32,
        clear: egui::Rgba,
    ) -> anyhow::Result<FrameOutcome> {
        self.upload_textures(textures_delta);
        let screen = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [self.config.width, self.config.height],
            pixels_per_point,
        };
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("quakeneko-frame"),
            });
        let mut user_cmds = self.renderer.update_buffers(
            &self.device,
            &self.queue,
            &mut encoder,
            primitives,
            &screen,
        );
        let target = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        {
            let (view, resolve_target) = match &self.msaa_view {
                Some(msaa) => (msaa, Some(&target)),
                None => (&target, None),
            };
            let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("egui"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    resolve_target,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: clear.r() as f64,
                            g: clear.g() as f64,
                            b: clear.b() as f64,
                            a: clear.a() as f64,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            self.renderer
                .render(&mut pass.forget_lifetime(), primitives, &screen);
        }
        user_cmds.push(encoder.finish());
        self.queue.submit(user_cmds);
        self.window.pre_present_notify();
        self.queue.present(frame);
        for id in &textures_delta.free {
            self.renderer.free_texture(id);
        }
        Ok(FrameOutcome::Presented)
    }
}

/// Fifo when vsync is wanted (always supported); otherwise the best non-blocking mode.
fn present_mode(available: &[wgpu::PresentMode], vsync: bool) -> wgpu::PresentMode {
    if vsync {
        return wgpu::PresentMode::AutoVsync;
    }
    [wgpu::PresentMode::Mailbox, wgpu::PresentMode::Immediate]
        .into_iter()
        .find(|m| available.contains(m))
        .unwrap_or(wgpu::PresentMode::AutoNoVsync)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn present_modes() {
        use wgpu::PresentMode::*;
        assert_eq!(present_mode(&[Fifo], true), AutoVsync);
        assert_eq!(present_mode(&[Fifo, Mailbox], false), Mailbox);
        assert_eq!(present_mode(&[Fifo, Immediate], false), Immediate);
        assert_eq!(present_mode(&[Fifo], false), AutoNoVsync);
    }
}
