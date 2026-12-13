//! Off-screen rendering of egui frames (with the map's paint callbacks) into a
//! texture read back as RGBA: the render tests' and screenshots' harness. No
//! window, no surface, no desktop capture.

use std::path::Path;

/// The format off-screen frames use: non-sRGB, so blending happens in gamma
/// space as on the app's preferred surface format.
pub const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// Requests a headless device, or `None` when no adapter is available.
pub fn headless_device() -> Option<(wgpu::Device, wgpu::Queue)> {
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::LowPower,
        ..Default::default()
    }))
    .ok()?;
    block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).ok()
}

/// Minimal `block_on` (wgpu's native futures resolve without a reactor).
fn block_on<F: std::future::Future>(fut: F) -> F::Output {
    use std::task::{Context, Poll, Waker};
    let mut cx = Context::from_waker(Waker::noop());
    let mut fut = std::pin::pin!(fut);
    loop {
        if let Poll::Ready(v) = fut.as_mut().poll(&mut cx) {
            return v;
        }
        std::thread::yield_now();
    }
}

/// A headless device with an egui-wgpu renderer (map renderer installed) and a
/// render target of a fixed size.
pub struct Offscreen {
    /// The device.
    pub device: wgpu::Device,
    /// Its queue.
    pub queue: wgpu::Queue,
    /// The egui renderer (holds the map renderer in its callback resources).
    pub renderer: egui_wgpu::Renderer,
    target: wgpu::Texture,
    size: [u32; 2],
}

impl Offscreen {
    /// A `width`×`height` px target; `None` without a GPU adapter.
    pub fn new(width: u32, height: u32) -> Option<Self> {
        let (device, queue) = headless_device()?;
        let mut renderer =
            egui_wgpu::Renderer::new(&device, FORMAT, egui_wgpu::RendererOptions::default());
        crate::gpu::install_into(&device, &mut renderer, FORMAT, 1);
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("qn_map_offscreen"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        Some(Self {
            device,
            queue,
            renderer,
            target,
            size: [width, height],
        })
    }

    /// The target size in physical pixels.
    pub fn size(&self) -> [u32; 2] {
        self.size
    }

    /// Runs one egui frame at `ppp` points per pixel and time `time` (seconds),
    /// renders it, and returns the pixels (tightly packed RGBA rows).
    pub fn frame(
        &mut self,
        ctx: &egui::Context,
        ppp: f32,
        time: f64,
        ui: impl FnMut(&mut egui::Ui),
    ) -> Vec<u8> {
        self.draw(ctx, ppp, time, ui);
        self.readback()
    }

    /// Runs and renders one egui frame without reading it back; returns once the
    /// GPU has finished it (for timing).
    pub fn draw(
        &mut self,
        ctx: &egui::Context,
        ppp: f32,
        time: f64,
        mut ui: impl FnMut(&mut egui::Ui),
    ) {
        let [w, h] = self.size;
        ctx.set_pixels_per_point(ppp);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(w as f32 / ppp, h as f32 / ppp),
            )),
            time: Some(time),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |root| ui(root));
        for (id, deltas) in &out.textures_delta.set {
            for delta in deltas {
                self.renderer
                    .update_texture(&self.device, &self.queue, *id, delta);
            }
        }
        let jobs = ctx.tessellate(std::mem::take(&mut out.shapes), out.pixels_per_point);
        let screen = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [w, h],
            pixels_per_point: out.pixels_per_point,
        };
        let view = self
            .target
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        let cmds =
            self.renderer
                .update_buffers(&self.device, &self.queue, &mut enc, &jobs, &screen);
        {
            let mut pass = enc
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("qn_map_offscreen"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                })
                .forget_lifetime();
            self.renderer.render(&mut pass, &jobs, &screen);
        }
        self.queue.submit(cmds.into_iter().chain([enc.finish()]));
        for id in &out.textures_delta.free {
            self.renderer.free_texture(id);
        }
        out.textures_delta.clear();
        if let Err(e) = self.device.poll(wgpu::PollType::wait_indefinitely()) {
            log::warn!("qn-map: waiting for the GPU failed: {e}");
        }
    }

    fn readback(&self) -> Vec<u8> {
        let [w, h] = self.size;
        let bpr = (w * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("qn_map_readback"),
            size: u64::from(bpr * h),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        enc.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &self.target,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buf,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(bpr),
                    rows_per_image: Some(h),
                },
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit([enc.finish()]);
        buf.map_async(wgpu::MapMode::Read, .., |_| {});
        if let Err(e) = self.device.poll(wgpu::PollType::wait_indefinitely()) {
            log::warn!("qn-map: waiting for the GPU failed: {e}");
        }
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        match buf.get_mapped_range(..) {
            Ok(view) => {
                for row in 0..h as usize {
                    let at = row * bpr as usize;
                    out.extend_from_slice(&view[at..at + w as usize * 4]);
                }
            }
            Err(e) => {
                log::warn!("qn-map: reading the frame back failed: {e}");
                out.resize((w * h * 4) as usize, 0);
            }
        }
        out
    }
}

/// Writes RGBA pixels as a PNG.
pub fn save_png(path: &Path, width: u32, height: u32, rgba: &[u8]) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    image::save_buffer(path, rgba, width, height, image::ExtendedColorType::Rgba8)
        .map_err(|e| e.to_string())
}

/// Reads a PNG as RGBA pixels and its size.
pub fn load_png(path: &Path) -> Result<(Vec<u8>, u32, u32), String> {
    let img = image::open(path).map_err(|e| e.to_string())?.into_rgba8();
    let (w, h) = img.dimensions();
    Ok((img.into_raw(), w, h))
}

/// The share of pixels whose channels differ by more than `tolerance`.
pub fn differing_share(a: &[u8], b: &[u8], tolerance: u8) -> f64 {
    if a.len() != b.len() || a.is_empty() {
        return 1.0;
    }
    let differ = a
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.as_chunks::<4>().0.iter())
        .filter(|(p, q)| {
            p.iter()
                .zip(q.iter())
                .any(|(x, y)| x.abs_diff(*y) > tolerance)
        })
        .count();
    differ as f64 / (a.len() / 4) as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_difference_counts_pixels_past_the_tolerance() {
        let a = vec![10u8, 10, 10, 255, 0, 0, 0, 255];
        let mut b = a.clone();
        assert_eq!(differing_share(&a, &b, 0), 0.0);
        b[0] = 30;
        assert_eq!(differing_share(&a, &b, 16), 0.5);
        assert_eq!(differing_share(&a, &b, 20), 0.0);
        assert_eq!(differing_share(&a, &b[..4], 0), 1.0);
    }
}
