//! wgpu renderer behind the widgets, integrated through egui-wgpu paint
//! callbacks.
//!
//! * **Segments** — one instanced pipeline draws every trace (column bars,
//!   polylines, clip marks) as anti-aliased capsules: 32 bytes per segment,
//!   one draw call per widget. Coordinates are absolute physical pixels, so
//!   strokes stay 1-pixel crisp on HiDPI screens.
//! * **Spectrogram** — dB grids uploaded once as `R32Float` tiles (≤ 2048 rows
//!   each, appended rows uploaded incrementally) and coloured through a
//!   256-entry LUT in the fragment shader, so dB range and colour map changes
//!   are free.
//!
//! GPU buffers are kept per widget id and grow geometrically (never shrink);
//! entries unused for 600 frames are dropped.
//!
//! Call [`install`] (or [`install_into`]) once after creating the egui-wgpu
//! renderer, with the same target format and MSAA sample count it uses.
//! Widgets with [`RenderBackend::Cpu`] draw through egui meshes instead.

use crate::colormap::ColorMap;
use crate::geometry::{SegmentInstance, instances_to_mesh};
use bytemuck::{Pod, Zeroable};
use egui_wgpu::{CallbackResources, CallbackTrait, ScreenDescriptor};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// The segment shader source.
pub const WAVE_SHADER: &str = include_str!("shaders/wave.wgsl");
/// The spectrogram shader source.
pub const SPECTRO_SHADER: &str = include_str!("shaders/spectro.wgsl");

/// Rows per spectrogram texture tile.
pub const TILE_ROWS: usize = 2048;
/// Value stored for missing spectrogram cells.
const NO_DATA: f32 = -3.0e38;
/// Frames after which an unused per-widget GPU entry is dropped.
const EVICT_AFTER_FRAMES: u64 = 600;

/// Whether widgets draw through the wgpu renderer or plain egui meshes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RenderBackend {
    /// wgpu paint callbacks (requires [`install`]).
    #[default]
    Gpu,
    /// egui meshes / textures (works with any egui backend; less crisp).
    Cpu,
}

/// Installs the renderer into an egui-wgpu [`egui_wgpu::RenderState`].
/// `msaa_samples` must match the renderer's `RendererOptions::msaa_samples`.
pub fn install(render_state: &egui_wgpu::RenderState, msaa_samples: u32) {
    let mut r = render_state.renderer.write();
    install_into(
        &render_state.device,
        &mut r,
        render_state.target_format,
        msaa_samples,
    );
}

/// Installs the renderer into an egui-wgpu [`egui_wgpu::Renderer`] you created yourself.
pub fn install_into(
    device: &wgpu::Device,
    renderer: &mut egui_wgpu::Renderer,
    target_format: wgpu::TextureFormat,
    msaa_samples: u32,
) {
    renderer
        .callback_resources
        .insert(WaveRenderer::new(device, target_format, msaa_samples));
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct Globals {
    screen_px: [f32; 2],
    srgb_target: u32,
    _pad: u32,
}

/// Per-tile spectrogram uniform (layout mirrors `spectro.wgsl`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
struct SpectroUniform {
    rect: [f32; 4],
    screen_px: [f32; 2],
    row_at_x0: f32,
    rows_per_px: f32,
    fmin: f32,
    fmax: f32,
    f0: f32,
    df: f32,
    db_min: f32,
    db_max: f32,
    row0: f32,
    rows: f32,
    n_freq: f32,
    log_freq: u32,
    smooth: u32,
    srgb_target: u32,
    corner_px: f32,
    _pad: [f32; 3],
}

struct SegTarget {
    buffer: wgpu::Buffer,
    capacity: usize,
    count: u32,
    globals: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    last_frame: u64,
}

struct Tile {
    tex: wgpu::Texture,
    row0: usize,
    uniform: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    rows: usize,
}

struct SpectroTarget {
    key: u64,
    version: u64,
    n_freq: usize,
    rows_uploaded: usize,
    tiles: Vec<Tile>,
    lut: wgpu::Texture,
    lut_view: wgpu::TextureView,
    lut_map: Option<ColorMap>,
    last_frame: u64,
    drawable: bool,
}

/// A spectrogram grid shared with the GPU (cheap to clone).
#[derive(Clone, Debug)]
pub struct SpectroData {
    /// Layout identity: a change forces a full re-upload.
    pub key: u64,
    /// Content version: a change uploads rows from the previous end onwards.
    pub version: u64,
    pub n_time: usize,
    pub n_freq: usize,
    /// Row-major `[time][freq]` dB values; non-finite = no data.
    pub data: Arc<Vec<f32>>,
}

/// How a spectrogram is mapped onto the screen for one frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpectroDraw {
    /// Plot rectangle `[x0, y0, x1, y1]`, absolute physical px.
    pub rect_px: [f32; 4],
    /// Row index (fractional) at `x0`.
    pub row_at_x0: f64,
    /// Rows per physical pixel.
    pub rows_per_px: f64,
    /// Displayed frequency range (bottom, top).
    pub fmin: f64,
    pub fmax: f64,
    /// Centre frequency of bin 0 and bin spacing.
    pub f0: f64,
    pub df: f64,
    pub db_min: f32,
    pub db_max: f32,
    pub log_freq: bool,
    pub smooth: bool,
    pub colormap: ColorMap,
    /// Corner radius of the plot rectangle, physical px (0 = square).
    pub corner_px: f32,
}

/// GPU state shared by all widgets: pipelines plus per-widget buffers.
pub struct WaveRenderer {
    target_format: wgpu::TextureFormat,
    msaa_samples: u32,
    seg_pipeline: wgpu::RenderPipeline,
    seg_bgl: wgpu::BindGroupLayout,
    spec_pipeline: wgpu::RenderPipeline,
    spec_bgl: wgpu::BindGroupLayout,
    segs: HashMap<u64, SegTarget>,
    specs: HashMap<u64, SpectroTarget>,
    frame: u64,
    max_tex: usize,
}

fn blend() -> wgpu::BlendState {
    // Premultiplied alpha, identical to egui-wgpu.
    wgpu::BlendState {
        color: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
            operation: wgpu::BlendOperation::Add,
        },
        alpha: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::OneMinusDstAlpha,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        },
    }
}

fn uniform_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn texture_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: false },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn pipeline(
    device: &wgpu::Device,
    label: &str,
    source: &str,
    bgl: &wgpu::BindGroupLayout,
    buffers: &[Option<wgpu::VertexBufferLayout<'_>>],
    format: wgpu::TextureFormat,
    msaa: u32,
) -> wgpu::RenderPipeline {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: &[Some(bgl)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers,
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull_mode: None,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState {
            count: msaa.max(1),
            mask: !0,
            alpha_to_coverage_enabled: false,
        },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(blend()),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

impl WaveRenderer {
    /// Creates the pipelines for `target_format` with `msaa_samples` (0/1 = off).
    pub fn new(
        device: &wgpu::Device,
        target_format: wgpu::TextureFormat,
        msaa_samples: u32,
    ) -> Self {
        let seg_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("qn_wave_segments"),
            entries: &[uniform_entry(0)],
        });
        let attrs = wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Float32x2, 3 => Float32, 4 => Uint32];
        let seg_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<SegmentInstance>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &attrs,
        };
        let seg_pipeline = pipeline(
            device,
            "qn_wave_segments",
            WAVE_SHADER,
            &seg_bgl,
            &[Some(seg_layout)],
            target_format,
            msaa_samples,
        );
        let spec_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("qn_wave_spectrogram"),
            entries: &[uniform_entry(0), texture_entry(1), texture_entry(2)],
        });
        let spec_pipeline = pipeline(
            device,
            "qn_wave_spectrogram",
            SPECTRO_SHADER,
            &spec_bgl,
            &[],
            target_format,
            msaa_samples,
        );
        let max_tex = device.limits().max_texture_dimension_2d as usize;
        Self {
            target_format,
            msaa_samples: msaa_samples.max(1),
            seg_pipeline,
            seg_bgl,
            spec_pipeline,
            spec_bgl,
            segs: HashMap::new(),
            specs: HashMap::new(),
            frame: 0,
            max_tex,
        }
    }

    /// The colour target format the pipelines were built for.
    pub fn target_format(&self) -> wgpu::TextureFormat {
        self.target_format
    }

    /// The MSAA sample count the pipelines were built for (≥ 1).
    pub fn msaa_samples(&self) -> u32 {
        self.msaa_samples
    }

    /// Number of per-widget segment buffers alive.
    pub fn segment_targets(&self) -> usize {
        self.segs.len()
    }

    /// Capacity (instances) of the segment buffer for `id`.
    pub fn segment_capacity(&self, id: u64) -> Option<usize> {
        self.segs.get(&id).map(|t| t.capacity)
    }

    fn tick(&mut self, frame: u64) {
        if frame > self.frame {
            self.frame = frame;
            self.segs
                .retain(|_, t| t.last_frame + EVICT_AFTER_FRAMES >= frame);
            self.specs
                .retain(|_, t| t.last_frame + EVICT_AFTER_FRAMES >= frame);
        }
    }

    fn srgb(&self) -> u32 {
        u32::from(self.target_format.is_srgb())
    }

    /// Uploads `instances` for widget `id` (grow-only buffer).
    pub fn prepare_segments(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        id: u64,
        instances: &[SegmentInstance],
        screen_px: [u32; 2],
        frame: u64,
    ) {
        self.tick(frame);
        let srgb = self.srgb();
        let bgl = &self.seg_bgl;
        let t = self.segs.entry(id).or_insert_with(|| {
            let globals = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("qn_wave_globals"),
                size: std::mem::size_of::<Globals>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("qn_wave_globals"),
                layout: bgl,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: globals.as_entire_binding(),
                }],
            });
            SegTarget {
                buffer: segment_buffer(device, 1024),
                capacity: 1024,
                count: 0,
                globals,
                bind_group,
                last_frame: frame,
            }
        });
        if instances.len() > t.capacity {
            let cap = instances.len().next_power_of_two();
            t.buffer = segment_buffer(device, cap);
            t.capacity = cap;
        }
        // One snapshot per frame: the whole slice is written before `count` changes,
        // and paint reads that count. A later frame replaces the prefix it draws.
        if !instances.is_empty() {
            queue.write_buffer(&t.buffer, 0, bytemuck::cast_slice(instances));
        }
        t.count = instances.len() as u32;
        let g = Globals {
            screen_px: [screen_px[0].max(1) as f32, screen_px[1].max(1) as f32],
            srgb_target: srgb,
            _pad: 0,
        };
        queue.write_buffer(&t.globals, 0, bytemuck::bytes_of(&g));
        t.last_frame = frame;
    }

    /// Draws the segments prepared for `id` (the viewport must cover the
    /// whole target, as [`SegmentsCallback`] arranges).
    pub fn paint_segments(&self, pass: &mut wgpu::RenderPass<'_>, id: u64) {
        let Some(t) = self.segs.get(&id) else { return };
        if t.count == 0 {
            return;
        }
        let bytes = t.count as u64 * std::mem::size_of::<SegmentInstance>() as u64;
        pass.set_pipeline(&self.seg_pipeline);
        pass.set_bind_group(0, &t.bind_group, &[]);
        pass.set_vertex_buffer(0, t.buffer.slice(..bytes));
        pass.draw(0..6, 0..t.count);
    }

    /// Uploads (incrementally) and parameterises the spectrogram of widget `id`.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_spectrogram(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        id: u64,
        data: &SpectroData,
        draw: &SpectroDraw,
        screen_px: [u32; 2],
        frame: u64,
    ) {
        self.tick(frame);
        let srgb = self.srgb();
        let max_tex = self.max_tex;
        let t = self.specs.entry(id).or_insert_with(|| {
            let lut = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("qn_spectro_lut"),
                size: wgpu::Extent3d {
                    width: 256,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            let lut_view = lut.create_view(&wgpu::TextureViewDescriptor::default());
            SpectroTarget {
                key: u64::MAX,
                version: u64::MAX,
                n_freq: 0,
                rows_uploaded: 0,
                tiles: Vec::new(),
                lut,
                lut_view,
                lut_map: None,
                last_frame: frame,
                drawable: false,
            }
        });
        t.last_frame = frame;
        if t.lut_map != Some(draw.colormap) {
            let lut = draw.colormap.lut_rgba8();
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &t.lut,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                bytemuck::cast_slice(&lut),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(256 * 4),
                    rows_per_image: Some(1),
                },
                wgpu::Extent3d {
                    width: 256,
                    height: 1,
                    depth_or_array_layers: 1,
                },
            );
            t.lut_map = Some(draw.colormap);
        }
        let n_time = data.n_time.min(data.data.len() / data.n_freq.max(1));
        let n_freq = data.n_freq;
        t.drawable = n_freq > 0 && n_freq <= max_tex && n_time > 0;
        if !t.drawable {
            if n_freq > max_tex {
                log::warn!("spectrogram has {n_freq} bins; this GPU allows at most {max_tex}");
            }
            return;
        }
        let tile_rows = TILE_ROWS.min(max_tex);
        let full = t.key != data.key || t.n_freq != n_freq || n_time < t.rows_uploaded;
        if full {
            t.tiles.clear();
            t.rows_uploaded = 0;
            t.key = data.key;
            t.n_freq = n_freq;
        }
        let needed_tiles = n_time.div_ceil(tile_rows);
        while t.tiles.len() < needed_tiles {
            let row0 = t.tiles.len() * tile_rows;
            let tex = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("qn_spectro_tile"),
                size: wgpu::Extent3d {
                    width: n_freq as u32,
                    height: tile_rows as u32,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::R32Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
            let uniform = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("qn_spectro_uniform"),
                size: std::mem::size_of::<SpectroUniform>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("qn_spectro_tile"),
                layout: &self.spec_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: uniform.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(&t.lut_view),
                    },
                ],
            });
            t.tiles.push(Tile {
                tex,
                row0,
                uniform,
                bind_group,
                rows: 0,
            });
        }
        if full || t.version != data.version {
            let from = t.rows_uploaded.saturating_sub(1);
            upload_rows(
                queue,
                &mut t.tiles,
                &data.data,
                n_freq,
                tile_rows,
                from,
                n_time,
            );
            t.rows_uploaded = n_time;
            t.version = data.version;
        }
        for tile in &t.tiles {
            let u = SpectroUniform {
                rect: draw.rect_px,
                screen_px: [screen_px[0].max(1) as f32, screen_px[1].max(1) as f32],
                row_at_x0: draw.row_at_x0 as f32,
                rows_per_px: draw.rows_per_px as f32,
                fmin: draw.fmin as f32,
                fmax: draw.fmax as f32,
                f0: draw.f0 as f32,
                df: draw.df as f32,
                db_min: draw.db_min,
                db_max: draw.db_max,
                row0: tile.row0 as f32,
                rows: tile.rows as f32,
                n_freq: n_freq as f32,
                log_freq: u32::from(draw.log_freq),
                smooth: u32::from(draw.smooth),
                srgb_target: srgb,
                corner_px: draw.corner_px.max(0.0),
                _pad: [0.0; 3],
            };
            queue.write_buffer(&tile.uniform, 0, bytemuck::bytes_of(&u));
        }
    }

    /// Draws the spectrogram prepared for `id`.
    pub fn paint_spectrogram(&self, pass: &mut wgpu::RenderPass<'_>, id: u64) {
        let Some(t) = self.specs.get(&id) else { return };
        if !t.drawable {
            return;
        }
        pass.set_pipeline(&self.spec_pipeline);
        for tile in t.tiles.iter().filter(|tile| tile.rows > 0) {
            pass.set_bind_group(0, &tile.bind_group, &[]);
            pass.draw(0..6, 0..1);
        }
    }
}

fn segment_buffer(device: &wgpu::Device, capacity: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("qn_wave_segments"),
        size: (capacity.max(1) * std::mem::size_of::<SegmentInstance>()) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn upload_rows(
    queue: &wgpu::Queue,
    tiles: &mut [Tile],
    data: &[f32],
    n_freq: usize,
    tile_rows: usize,
    from: usize,
    to: usize,
) {
    let mut r = from;
    while r < to {
        let ti = r / tile_rows;
        let Some(tile) = tiles.get_mut(ti) else { break };
        let local = r - tile.row0;
        let end = to.min(tile.row0 + tile_rows);
        let rows = end - r;
        let src = &data[r * n_freq..end * n_freq];
        let clean: Vec<f32> = src
            .iter()
            .map(|&v| if v.is_finite() { v } else { NO_DATA })
            .collect();
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &tile.tex,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: 0,
                    y: local as u32,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(&clean),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(n_freq as u32 * 4),
                rows_per_image: Some(rows as u32),
            },
            wgpu::Extent3d {
                width: n_freq as u32,
                height: rows as u32,
                depth_or_array_layers: 1,
            },
        );
        tile.rows = tile.rows.max(end - tile.row0);
        r = end;
    }
}

static WARNED_MISSING: AtomicBool = AtomicBool::new(false);

fn warn_missing() {
    if !WARNED_MISSING.swap(true, Ordering::Relaxed) {
        log::warn!(
            "qn-waveview: WaveRenderer not installed; call qn_waveview::gpu::install() after creating the egui-wgpu renderer"
        );
    }
}

/// egui-wgpu paint callback drawing one widget's segments.
pub struct SegmentsCallback {
    /// Unique per widget and frame.
    pub id: u64,
    /// `Context::cumulative_frame_nr`, used for buffer eviction.
    pub frame: u64,
    pub instances: Arc<Vec<SegmentInstance>>,
}

impl CallbackTrait for SegmentsCallback {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        screen: &ScreenDescriptor,
        _encoder: &mut wgpu::CommandEncoder,
        resources: &mut CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        match resources.get_mut::<WaveRenderer>() {
            Some(r) => r.prepare_segments(
                device,
                queue,
                self.id,
                &self.instances,
                screen.size_in_pixels,
                self.frame,
            ),
            None => warn_missing(),
        }
        Vec::new()
    }

    fn paint(
        &self,
        info: egui::PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        resources: &CallbackResources,
    ) {
        if let Some(r) = resources.get::<WaveRenderer>() {
            let [w, h] = info.screen_size_px;
            pass.set_viewport(0.0, 0.0, w as f32, h as f32, 0.0, 1.0);
            r.paint_segments(pass, self.id);
        }
    }
}

/// egui-wgpu paint callback drawing one spectrogram.
pub struct SpectroCallback {
    pub id: u64,
    pub frame: u64,
    pub data: SpectroData,
    pub draw: SpectroDraw,
}

impl CallbackTrait for SpectroCallback {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        screen: &ScreenDescriptor,
        _encoder: &mut wgpu::CommandEncoder,
        resources: &mut CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        match resources.get_mut::<WaveRenderer>() {
            Some(r) => r.prepare_spectrogram(
                device,
                queue,
                self.id,
                &self.data,
                &self.draw,
                screen.size_in_pixels,
                self.frame,
            ),
            None => warn_missing(),
        }
        Vec::new()
    }

    fn paint(
        &self,
        info: egui::PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        resources: &CallbackResources,
    ) {
        if let Some(r) = resources.get::<WaveRenderer>() {
            let [w, h] = info.screen_size_px;
            pass.set_viewport(0.0, 0.0, w as f32, h as f32, 0.0, 1.0);
            r.paint_spectrogram(pass, self.id);
        }
    }
}

/// Paints `instances` (absolute physical px) clipped to `rect` (points) with
/// the chosen backend.
pub fn paint_segments(
    painter: &egui::Painter,
    rect: egui::Rect,
    id: u64,
    instances: Vec<SegmentInstance>,
    backend: RenderBackend,
) {
    if instances.is_empty() {
        return;
    }
    match backend {
        RenderBackend::Gpu => {
            let frame = painter.ctx().cumulative_frame_nr();
            painter.add(egui_wgpu::Callback::new_paint_callback(
                rect,
                SegmentsCallback {
                    id,
                    frame,
                    instances: Arc::new(instances),
                },
            ));
        }
        RenderBackend::Cpu => {
            painter.add(egui::Shape::mesh(instances_to_mesh(
                &instances,
                painter.pixels_per_point(),
            )));
        }
    }
}

// ---------------------------------------------------------------------------
// Offscreen rendering (tests, image export)
// ---------------------------------------------------------------------------

/// Requests a headless device, or `None` when no adapter is available.
pub fn headless_device() -> Option<(wgpu::Device, wgpu::Queue)> {
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let adapter = pollster_block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::LowPower,
        ..Default::default()
    }))
    .ok()?;
    pollster_block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).ok()
}

/// Minimal `block_on` (wgpu's native futures resolve without a reactor).
fn pollster_block_on<F: std::future::Future>(fut: F) -> F::Output {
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

/// Renders into an offscreen `Rgba8Unorm`/`Rgba8UnormSrgb` texture of
/// `size` px cleared to `clear`, letting `paint` record draws, and returns
/// the pixels as tightly packed RGBA rows. MSAA is resolved when the
/// renderer was built with more than one sample.
pub fn render_offscreen(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    renderer: &WaveRenderer,
    size: [u32; 2],
    clear: egui::Color32,
    paint: impl FnOnce(&WaveRenderer, &mut wgpu::RenderPass<'_>),
) -> Vec<u8> {
    let [w, h] = [size[0].max(1), size[1].max(1)];
    let format = renderer.target_format();
    let extent = wgpu::Extent3d {
        width: w,
        height: h,
        depth_or_array_layers: 1,
    };
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("qn_offscreen"),
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let msaa = renderer.msaa_samples();
    let ms_view = (msaa > 1).then(|| {
        device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("qn_offscreen_msaa"),
                size: extent,
                mip_level_count: 1,
                sample_count: msaa,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            })
            .create_view(&wgpu::TextureViewDescriptor::default())
    });
    let [r, g, b, a] = clear.to_normalized_gamma_f32();
    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("qn_offscreen"),
    });
    {
        let (attach, resolve) = match &ms_view {
            Some(ms) => (ms, Some(&view)),
            None => (&view, None),
        };
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("qn_offscreen"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: attach,
                depth_slice: None,
                resolve_target: resolve,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: r as f64,
                        g: g as f64,
                        b: b as f64,
                        a: a as f64,
                    }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        paint(renderer, &mut pass);
    }
    let bpr = (w * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("qn_offscreen_readback"),
        size: (bpr * h) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    enc.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: &target,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bpr),
                rows_per_image: Some(h),
            },
        },
        extent,
    );
    queue.submit([enc.finish()]);
    readback.map_async(wgpu::MapMode::Read, .., |_| {});
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    if let Ok(mapped) = readback.get_mapped_range(..) {
        for row in 0..h as usize {
            let s = row * bpr as usize;
            out.extend_from_slice(&mapped[s..s + w as usize * 4]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Color32;

    fn device() -> Option<(wgpu::Device, wgpu::Queue)> {
        let d = headless_device();
        if d.is_none() {
            eprintln!("note: no wgpu adapter available; skipping GPU rendering test");
        }
        d
    }

    fn px(img: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * w + x) * 4) as usize;
        [img[i], img[i + 1], img[i + 2], img[i + 3]]
    }

    #[test]
    fn uniform_layouts_match_wgsl() {
        assert_eq!(std::mem::size_of::<Globals>(), 16);
        assert_eq!(std::mem::size_of::<SpectroUniform>(), 96);
        assert_eq!(RenderBackend::default(), RenderBackend::Gpu);
    }

    #[test]
    fn shaders_parse() {
        // Validated by naga through wgpu at pipeline creation in the GPU
        // tests; here make sure the sources are embedded and have entry points.
        for s in [WAVE_SHADER, SPECTRO_SHADER] {
            assert!(s.contains("fn vs_main") && s.contains("fn fs_main"));
        }
    }

    fn render_segments(
        msaa: u32,
        format: wgpu::TextureFormat,
        instances: &[SegmentInstance],
    ) -> Option<Vec<u8>> {
        let (device, queue) = device()?;
        let mut r = WaveRenderer::new(&device, format, msaa);
        r.prepare_segments(&device, &queue, 7, instances, [64, 32], 1);
        Some(render_offscreen(
            &device,
            &queue,
            &r,
            [64, 32],
            Color32::BLACK,
            |r, pass| r.paint_segments(pass, 7),
        ))
    }

    #[test]
    fn gpu_draws_crisp_horizontal_and_vertical_lines() {
        let red = Color32::from_rgb(255, 0, 0);
        let green = Color32::from_rgb(0, 255, 0);
        let inst = [
            // Horizontal 1-px line through pixel row 10 (centre y = 10.5).
            SegmentInstance::new([4.0, 10.5], [60.0, 10.5], 0.5, red, [0.0, 32.0]),
            // Vertical 1-px bar in column 40 from y 15 to 25, clipped at y 20.
            SegmentInstance::new([40.5, 15.0], [40.5, 25.0], 0.5, green, [0.0, 20.0]),
        ];
        let Some(img) = render_segments(1, wgpu::TextureFormat::Rgba8Unorm, &inst) else {
            return;
        };
        assert_eq!(img.len(), 64 * 32 * 4);
        assert_eq!(
            px(&img, 64, 30, 10),
            [255, 0, 0, 255],
            "line centre fully covered"
        );
        assert_eq!(px(&img, 64, 30, 9)[0], 0, "row above untouched");
        assert_eq!(px(&img, 64, 30, 11)[0], 0, "row below untouched");
        assert_eq!(px(&img, 64, 1, 10)[0], 0, "before the start cap");
        assert_eq!(px(&img, 64, 40, 17), [0, 255, 0, 255]);
        assert_eq!(px(&img, 64, 39, 17)[1], 0);
        assert_eq!(px(&img, 64, 40, 22)[1], 0, "clipped below y = 20");
        assert_eq!(px(&img, 64, 10, 28), [0, 0, 0, 255], "background");
    }

    #[test]
    fn gpu_antialiases_diagonals_and_handles_msaa_and_srgb() {
        let white = Color32::WHITE;
        let inst = [SegmentInstance::new(
            [2.0, 2.0],
            [30.0, 30.0],
            1.0,
            white,
            [0.0, 32.0],
        )];
        let Some(img) = render_segments(1, wgpu::TextureFormat::Rgba8Unorm, &inst) else {
            return;
        };
        // On the diagonal: bright; next to it: partially covered (anti-aliased).
        assert!(px(&img, 64, 15, 15)[0] > 200);
        let edge = px(&img, 64, 16, 14)[0];
        assert!(edge > 0 && edge < 255, "edge coverage {edge}");
        assert_eq!(px(&img, 64, 25, 5)[0], 0);
        // MSAA 4 resolves to the same picture.
        let Some(ms) = render_segments(4, wgpu::TextureFormat::Rgba8Unorm, &inst) else {
            return;
        };
        assert!(px(&ms, 64, 15, 15)[0] > 200);
        assert_eq!(px(&ms, 64, 25, 5)[0], 0);
        // An sRGB target linearises the colour (white stays white, black stays black).
        let Some(s) = render_segments(1, wgpu::TextureFormat::Rgba8UnormSrgb, &inst) else {
            return;
        };
        assert!(px(&s, 64, 15, 15)[0] > 200);
        assert_eq!(px(&s, 64, 25, 5)[0], 0);
    }

    #[test]
    fn segment_buffers_grow_and_evict() {
        let Some((device, queue)) = device() else {
            return;
        };
        let mut r = WaveRenderer::new(&device, wgpu::TextureFormat::Rgba8Unorm, 1);
        let one = SegmentInstance::new([0.0, 0.0], [1.0, 1.0], 0.5, Color32::RED, [0.0, 1.0]);
        r.prepare_segments(&device, &queue, 1, &[one], [10, 10], 1);
        assert_eq!(r.segment_capacity(1), Some(1024));
        r.prepare_segments(&device, &queue, 1, &vec![one; 5000], [10, 10], 2);
        assert_eq!(r.segment_capacity(1), Some(8192));
        r.prepare_segments(&device, &queue, 1, &[one], [10, 10], 3);
        assert_eq!(r.segment_capacity(1), Some(8192), "never shrinks");
        r.prepare_segments(&device, &queue, 2, &[], [10, 10], 4);
        assert_eq!(r.segment_targets(), 2);
        r.prepare_segments(&device, &queue, 2, &[], [10, 10], 4 + EVICT_AFTER_FRAMES);
        assert_eq!(r.segment_targets(), 1, "id 1 evicted");
        // Painting unknown or empty ids is a no-op.
        let img = render_offscreen(&device, &queue, &r, [8, 8], Color32::BLACK, |r, pass| {
            r.paint_segments(pass, 99);
            r.paint_segments(pass, 2);
        });
        assert!(img.chunks(4).all(|p| p == [0, 0, 0, 255]));
    }

    #[test]
    fn gpu_spectrogram_maps_cells_through_lut() {
        let Some((device, queue)) = device() else {
            return;
        };
        let mut r = WaveRenderer::new(&device, wgpu::TextureFormat::Rgba8Unorm, 1);
        // 4 time rows × 2 bins: dB 0 everywhere except row 2 bin 1 = 100, row 3 missing.
        let mut d = vec![0.0f32; 8];
        d[2 * 2 + 1] = 100.0;
        d[6] = f32::NAN;
        d[7] = f32::NAN;
        let data = SpectroData {
            key: 1,
            version: 1,
            n_time: 4,
            n_freq: 2,
            data: Arc::new(d),
        };
        let draw = SpectroDraw {
            rect_px: [0.0, 0.0, 40.0, 20.0],
            row_at_x0: 0.0,
            rows_per_px: 0.1, // 10 px per row
            fmin: -0.5,
            fmax: 1.5,
            f0: 0.0,
            df: 1.0,
            db_min: 0.0,
            db_max: 100.0,
            log_freq: false,
            smooth: false,
            colormap: ColorMap::Grayscale,
            corner_px: 0.0,
        };
        r.prepare_spectrogram(&device, &queue, 3, &data, &draw, [40, 20], 1);
        let img = render_offscreen(
            &device,
            &queue,
            &r,
            [40, 20],
            Color32::from_rgb(9, 9, 9),
            |r, pass| r.paint_spectrogram(pass, 3),
        );
        // Bin 1 is the top half (y < 10); row 2 spans x 20..30.
        assert_eq!(px(&img, 40, 25, 5), [255, 255, 255, 255]);
        assert_eq!(px(&img, 40, 25, 15), [0, 0, 0, 255]);
        assert_eq!(px(&img, 40, 5, 5), [0, 0, 0, 255]);
        assert_eq!(px(&img, 40, 35, 5), [9, 9, 9, 255], "missing row not drawn");
        // Appending a row uploads incrementally and changes the picture.
        let mut d2 = (*data.data).clone();
        d2[6] = 100.0;
        d2[7] = 100.0;
        let data2 = SpectroData {
            version: 2,
            data: Arc::new(d2),
            ..data.clone()
        };
        r.prepare_spectrogram(&device, &queue, 3, &data2, &draw, [40, 20], 2);
        let img = render_offscreen(
            &device,
            &queue,
            &r,
            [40, 20],
            Color32::from_rgb(9, 9, 9),
            |r, pass| r.paint_spectrogram(pass, 3),
        );
        assert_eq!(px(&img, 40, 35, 5), [255, 255, 255, 255]);
        // Changing the colour map recolours without re-upload.
        let draw2 = SpectroDraw {
            colormap: ColorMap::Viridis,
            ..draw
        };
        r.prepare_spectrogram(&device, &queue, 3, &data2, &draw2, [40, 20], 3);
        let img = render_offscreen(&device, &queue, &r, [40, 20], Color32::BLACK, |r, pass| {
            r.paint_spectrogram(pass, 3)
        });
        assert_eq!(px(&img, 40, 5, 5), [68, 1, 84, 255]);
        // Log axis with a too-wide grid is refused gracefully.
        let wide = SpectroData {
            key: 2,
            version: 1,
            n_time: 1,
            n_freq: 1 << 20,
            data: Arc::new(vec![0.0; 1 << 20]),
        };
        r.prepare_spectrogram(
            &device,
            &queue,
            4,
            &wide,
            &SpectroDraw {
                log_freq: true,
                fmin: 1.0,
                ..draw
            },
            [40, 20],
            4,
        );
        let img = render_offscreen(&device, &queue, &r, [4, 4], Color32::BLACK, |r, pass| {
            r.paint_spectrogram(pass, 4)
        });
        assert!(img.chunks(4).all(|p| p == [0, 0, 0, 255]));
    }

    #[test]
    fn spectrogram_edges_share_the_time_axis_and_joins_have_no_line() {
        let Some((device, queue)) = device() else {
            return;
        };
        let mut r = WaveRenderer::new(&device, wgpu::TextureFormat::Rgba8Unorm, 1);
        let clear = Color32::from_rgb(9, 9, 9);
        let white = [255, 255, 255, 255];
        let bg = [9, 9, 9, 255];

        // Two adjacent columns fill the view. Every pixel is data: no seam.
        let data = SpectroData {
            key: 7,
            version: 1,
            n_time: 2,
            n_freq: 1,
            data: Arc::new(vec![100.0, 100.0]),
        };
        let width = 40.0_f64;
        let view = crate::time_axis::TimeView::new(0.0, 2.0);
        let (row_at_x0, rows_per_px) = crate::spectrogram::spectro_mapping(&view, 0.0, 1.0, width);
        let draw = SpectroDraw {
            rect_px: [0.0, 0.0, width as f32, 8.0],
            row_at_x0,
            rows_per_px,
            fmin: 0.0,
            fmax: 1.0,
            f0: 0.0,
            df: 1.0,
            db_min: 0.0,
            db_max: 100.0,
            log_freq: false,
            smooth: false,
            colormap: ColorMap::Grayscale,
            corner_px: 0.0,
        };
        r.prepare_spectrogram(&device, &queue, 7, &data, &draw, [40, 8], 1);
        let img = render_offscreen(&device, &queue, &r, [40, 8], clear, |r, pass| {
            r.paint_spectrogram(pass, 7)
        });
        assert!(
            (0..40).all(|x| px(&img, 40, x, 4) == white),
            "a full-coverage grid is coloured at both edges and has no join line"
        );

        // A grid that starts at t = 1: pixels whose centre is before that stay clear,
        // and the pixel at time_to_x(1) is the first coloured one.
        let (row_at_x0, rows_per_px) = crate::spectrogram::spectro_mapping(&view, 1.0, 1.0, width);
        let shifted = SpectroDraw {
            row_at_x0,
            rows_per_px,
            ..draw
        };
        r.prepare_spectrogram(&device, &queue, 8, &data, &shifted, [40, 8], 2);
        let img = render_offscreen(&device, &queue, &r, [40, 8], clear, |r, pass| {
            r.paint_spectrogram(pass, 8)
        });
        let x_edge = crate::time_axis::TimeTransform::new(view, 0.0, 40.0).time_to_x(1.0);
        assert!((x_edge - 20.0).abs() < 1e-3);
        assert_eq!(px(&img, 40, 0, 4), bg, "left of the grid is the background");
        let first = (0..40).find(|x| px(&img, 40, *x, 4) == white).unwrap();
        let centre = first as f32 + 0.5;
        assert!(
            centre >= x_edge - 0.01 && (centre - x_edge) < 1.0,
            "first coloured pixel {first} sits on the grid edge {x_edge}"
        );
        assert!(
            (0..first).all(|x| px(&img, 40, x, 4) == bg),
            "nothing is drawn before the grid"
        );

        // A missing column is the background, and the join on either side has no extra pixel.
        let gappy = SpectroData {
            key: 9,
            version: 1,
            n_time: 3,
            n_freq: 1,
            data: Arc::new(vec![100.0, f32::NAN, 100.0]),
        };
        let (row_at_x0, rows_per_px) = crate::spectrogram::spectro_mapping(
            &crate::time_axis::TimeView::new(0.0, 3.0),
            0.0,
            1.0,
            30.0,
        );
        let gap_draw = SpectroDraw {
            rect_px: [0.0, 0.0, 30.0, 8.0],
            row_at_x0,
            rows_per_px,
            ..draw
        };
        r.prepare_spectrogram(&device, &queue, 9, &gappy, &gap_draw, [30, 8], 3);
        let img = render_offscreen(&device, &queue, &r, [30, 8], clear, |r, pass| {
            r.paint_spectrogram(pass, 9)
        });
        for x in 0..30 {
            let p = px(&img, 30, x, 4);
            assert!(
                p == white || p == bg,
                "pixel {x} is {p:?}, not data or the row background"
            );
        }
        assert_eq!(px(&img, 30, 5, 4), white);
        assert_eq!(px(&img, 30, 15, 4), bg, "NaN column is the background");
        assert_eq!(px(&img, 30, 25, 4), white);
        let gap: Vec<u32> = (0..30).filter(|x| px(&img, 30, *x, 4) == bg).collect();
        assert!(
            gap.len() > 2 && gap.windows(2).all(|w| w[1] == w[0] + 1),
            "the gap is one run of background pixels, not a 1 px line: {gap:?}"
        );
    }
}
