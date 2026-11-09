//! The wgpu renderer behind [`crate::MapView`], integrated through egui-wgpu
//! paint callbacks (as `qn-waveview` is).
//!
//! * Tiles are uploaded once, when they first appear in a frame, and then live
//!   on the GPU in an LRU within a byte budget (vector and DEM separately, as
//!   TREM-Lite native). A frame only writes one small uniform per draw.
//! * Street styling comes from a 64-row uniform table: a theme switch rewrites
//!   2 KB, never a tile.
//! * Overlays are uploaded when they change; markers are instanced SDFs.
//! * No MSAA is needed (lines and markers antialias themselves), but the
//!   pipelines follow the renderer's sample count.
//!
//! Call [`install`] (or [`install_into`]) once after creating the egui-wgpu
//! renderer.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use bytemuck::{Pod, Zeroable};
use egui_wgpu::{CallbackResources, CallbackTrait, ScreenDescriptor};
use parking_lot::Mutex;
use wgpu::util::DeviceExt;

use crate::camera::{Camera, world_size};
use crate::overlay::{MarkerInstance, OverlayFillVertex, OverlayLineVertex, OverlayMesh, Range};
use crate::palette::{self, MapPalette, premul};
use crate::store::{Feedback, FrameTiles, Payload, TileData};
use crate::streets::{Band, DrawLayer, FILL_LAYERS, LINE_LAYERS, STYLES, StreetGroups};
use crate::tessellate::{FillVertex, LineVertex, Span, StyledLineVertex};

/// The map shader source.
pub const MAP_SHADER: &str = include_str!("shaders/map.wgsl");
/// Draw uniforms per callback per frame.
const MAX_DRAWS: usize = 1024;
/// Rows of the street style table (the shader's array size).
const STYLE_ROWS: usize = 64;
/// Default GPU budget for vector tiles (basemap + streets).
pub const VECTOR_BUDGET: u64 = 96 * 1024 * 1024;
/// Default GPU budget for hillshade textures.
pub const DEM_BUDGET: u64 = 48 * 1024 * 1024;
/// Frames after which an unused view's buffers are dropped.
const VIEW_EVICT_FRAMES: u64 = 600;

/// Installs the renderer into an egui-wgpu [`egui_wgpu::RenderState`].
/// `msaa_samples` must match the renderer's sample count.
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
    renderer.callback_resources.insert(MapRenderer::new(
        device,
        target_format,
        msaa_samples,
        VECTOR_BUDGET,
        DEM_BUDGET,
    ));
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct Globals {
    viewport: [f32; 2],
    dpr: f32,
    zoom: f32,
    srgb: u32,
    _pad: [u32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
struct StyleGpu {
    color: [f32; 4],
    width: [f32; 2],
    dash: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
struct Draw {
    origin: [f32; 2],
    scale: f32,
    extent: f32,
    color: [f32; 4],
    width: f32,
    opacity: f32,
    use_style: f32,
    _pad: f32,
}

/// Renderer counters, for status lines and the performance report.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RenderStats {
    /// Vector tiles on the GPU.
    pub vector_tiles: usize,
    /// Hillshade tiles on the GPU.
    pub dem_tiles: usize,
    /// Bytes of vector geometry on the GPU.
    pub vector_bytes: u64,
    /// Bytes of hillshade textures on the GPU.
    pub dem_bytes: u64,
    /// Tiles uploaded in the last frame.
    pub uploads: usize,
    /// Draw calls in the last frame (base + overlays).
    pub draws: usize,
}

/// What a frame hands the renderer (shared by the widget and its callbacks).
pub(crate) struct FrameShared {
    pub frame: u64,
    pub camera: Camera,
    pub dpr: f32,
    pub dark: bool,
    pub palette: MapPalette,
    pub terrain: bool,
    pub streets: bool,
    pub groups: StreetGroups,
    pub tiles: FrameTiles,
    pub feedback: Arc<Feedback>,
    pub overlay: Arc<OverlayMesh>,
    pub overlay_version: u64,
    pub stats: RenderStats,
}

impl FrameShared {
    pub(crate) fn new(feedback: Arc<Feedback>) -> Self {
        Self {
            frame: 0,
            camera: Camera::new(121.0, 23.7, 7.0, 1.0, 1.0),
            dpr: 1.0,
            dark: true,
            palette: MapPalette::DARK,
            terrain: false,
            streets: false,
            groups: StreetGroups::default(),
            tiles: FrameTiles::default(),
            feedback,
            overlay: Arc::new(OverlayMesh::default()),
            overlay_version: 0,
            stats: RenderStats::default(),
        }
    }
}

enum GpuTile {
    Base {
        fill_vb: Option<wgpu::Buffer>,
        fill_ib: Option<wgpu::Buffer>,
        line_vb: Option<wgpu::Buffer>,
        line_ib: Option<wgpu::Buffer>,
        spans: [Span; 5],
    },
    Streets {
        fill_vb: Option<wgpu::Buffer>,
        fill_ib: Option<wgpu::Buffer>,
        line_vb: Option<wgpu::Buffer>,
        line_ib: Option<wgpu::Buffer>,
        fills: [Span; FILL_LAYERS],
        lines: [Span; LINE_LAYERS],
    },
    Dem {
        bind: wgpu::BindGroup,
    },
}

struct GpuEntry {
    tile: GpuTile,
    bytes: u64,
    used: u64,
    vector: bool,
}

#[derive(Clone, Copy, Debug)]
enum Cmd {
    Background { slot: u32 },
    BaseFill { serial: u64, span: Span, slot: u32 },
    BaseLine { serial: u64, span: Span, slot: u32 },
    StreetFill { serial: u64, span: Span, slot: u32 },
    StreetLine { serial: u64, span: Span, slot: u32 },
    Shade { serial: u64, slot: u32 },
    OverFill { range: Range, slot: u32 },
    OverLine { range: Range, slot: u32 },
    Markers { range: Range, slot: u32 },
}

struct DrawSlots {
    buffer: wgpu::Buffer,
    group: wgpu::BindGroup,
    data: Vec<u8>,
    count: usize,
    stride: u64,
}

impl DrawSlots {
    fn new(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        stride: u64,
        label: &str,
    ) -> Self {
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: stride * MAX_DRAWS as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &buffer,
                    offset: 0,
                    size: wgpu::BufferSize::new(std::mem::size_of::<Draw>() as u64),
                }),
            }],
        });
        Self {
            buffer,
            group,
            data: vec![0; (stride * MAX_DRAWS as u64) as usize],
            count: 0,
            stride,
        }
    }

    fn push(&mut self, draw: Draw) -> Option<u32> {
        if self.count >= MAX_DRAWS {
            log::warn!("qn-map: more than {MAX_DRAWS} draws in a frame; the rest are skipped");
            return None;
        }
        let offset = self.count as u64 * self.stride;
        let at = offset as usize;
        let bytes = bytemuck::bytes_of(&draw);
        self.data[at..at + bytes.len()].copy_from_slice(bytes);
        self.count += 1;
        Some(offset as u32)
    }

    fn upload(&self, queue: &wgpu::Queue) {
        let used = self.count * self.stride as usize;
        if used > 0 {
            queue.write_buffer(&self.buffer, 0, &self.data[..used]);
        }
    }
}

/// A vertex/index buffer that only grows.
struct DynBuffer {
    buffer: Option<wgpu::Buffer>,
    capacity: u64,
    usage: wgpu::BufferUsages,
    label: &'static str,
}

impl DynBuffer {
    fn new(label: &'static str, usage: wgpu::BufferUsages) -> Self {
        Self {
            buffer: None,
            capacity: 0,
            usage,
            label,
        }
    }

    fn write(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        let needed = (bytes.len() as u64).next_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT);
        if needed > self.capacity || self.buffer.is_none() {
            let capacity = (needed * 3 / 2)
                .max(4096)
                .next_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT);
            self.buffer = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(self.label),
                size: capacity,
                usage: self.usage | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
            self.capacity = capacity;
        }
        if let Some(buffer) = &self.buffer {
            if (bytes.len() as u64).is_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT) {
                queue.write_buffer(buffer, 0, bytes);
            } else {
                let mut padded = bytes.to_vec();
                padded.resize(needed as usize, 0);
                queue.write_buffer(buffer, 0, &padded);
            }
        }
    }
}

struct OverlayGpu {
    version: u64,
    mesh: Arc<OverlayMesh>,
    markers: DynBuffer,
    lines_v: DynBuffer,
    lines_i: DynBuffer,
    fills_v: DynBuffer,
    fills_i: DynBuffer,
}

struct ViewGpu {
    globals: wgpu::Buffer,
    styles: wgpu::Buffer,
    group0: wgpu::BindGroup,
    style_dark: Option<bool>,
    base: DrawSlots,
    over: DrawSlots,
    base_cmds: Vec<Cmd>,
    over_cmds: Vec<Cmd>,
    overlay: OverlayGpu,
    last_frame: u64,
    /// The map rect in physical px `[x, y, w, h]`; geometry is offset by its corner.
    rect_px: [f32; 4],
    /// The whole target in physical px: the viewport.
    screen_px: [f32; 2],
}

/// GPU state shared by every map view: pipelines, the tile caches, per-view buffers.
pub struct MapRenderer {
    format: wgpu::TextureFormat,
    msaa: u32,
    layout0: wgpu::BindGroupLayout,
    layout1: wgpu::BindGroupLayout,
    shade_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    background: wgpu::RenderPipeline,
    fill_tile: wgpu::RenderPipeline,
    line_tile: wgpu::RenderPipeline,
    line_styled: wgpu::RenderPipeline,
    shade: wgpu::RenderPipeline,
    overlay_fill: wgpu::RenderPipeline,
    overlay_line: wgpu::RenderPipeline,
    marker: wgpu::RenderPipeline,
    tiles: HashMap<u64, GpuEntry>,
    vector_bytes: u64,
    dem_bytes: u64,
    vector_budget: u64,
    dem_budget: u64,
    views: HashMap<u64, ViewGpu>,
    stride: u64,
    frame: u64,
    uploads: usize,
    stats: RenderStats,
}

fn blend() -> wgpu::BlendState {
    // Premultiplied alpha, as egui-wgpu blends.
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

struct PipelineSpec<'a> {
    label: &'static str,
    vs: &'static str,
    fs: &'static str,
    layout: &'a wgpu::PipelineLayout,
    buffers: &'a [Option<wgpu::VertexBufferLayout<'a>>],
}

impl MapRenderer {
    /// Creates the pipelines for `format` with `msaa` samples (0/1 = off) and the
    /// GPU budgets (bytes) for vector tiles and hillshade.
    pub fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        msaa: u32,
        vector_budget: u64,
        dem_budget: u64,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("qn_map"),
            source: wgpu::ShaderSource::Wgsl(MAP_SHADER.into()),
        });
        let uniform = |binding, visibility, dynamic: bool, size: u64| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: dynamic,
                min_binding_size: wgpu::BufferSize::new(size),
            },
            count: None,
        };
        let vf = wgpu::ShaderStages::VERTEX_FRAGMENT;
        let layout0 = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("qn_map_globals"),
            entries: &[
                uniform(0, vf, false, std::mem::size_of::<Globals>() as u64),
                uniform(
                    1,
                    vf,
                    false,
                    (std::mem::size_of::<StyleGpu>() * STYLE_ROWS) as u64,
                ),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let layout1 = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("qn_map_draw"),
            entries: &[uniform(0, vf, true, std::mem::size_of::<Draw>() as u64)],
        });
        let shade_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("qn_map_shade"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let base_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("qn_map"),
            bind_group_layouts: &[Some(&layout0), Some(&layout1)],
            immediate_size: 0,
        });
        let shade_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("qn_map_shade"),
                bind_group_layouts: &[Some(&layout0), Some(&layout1), Some(&shade_layout)],
                immediate_size: 0,
            });

        let fill_vb = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<FillVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![0 => Sint16x2, 1 => Uint16x2],
        };
        let line_vb = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<LineVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![0 => Sint16x2, 1 => Sint8x4],
        };
        let styled_vb = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<StyledLineVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![0 => Sint16x2, 1 => Sint8x4, 2 => Uint16x2, 3 => Float32],
        };
        let ofill_vb = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<OverlayFillVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Unorm8x4],
        };
        let oline_vb = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<OverlayLineVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Sint8x4, 2 => Unorm8x4, 3 => Float32],
        };
        let marker_vb = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<MarkerInstance>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &wgpu::vertex_attr_array![
                0 => Float32x2, 1 => Float32, 2 => Uint32, 3 => Unorm8x4, 4 => Unorm8x4, 5 => Float32
            ],
        };

        let pipeline = |spec: PipelineSpec<'_>| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(spec.label),
                layout: Some(spec.layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(spec.vs),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: spec.buffers,
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(spec.fs),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(blend()),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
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
                multiview_mask: None,
                cache: None,
            })
        };
        let make = |label, vs, fs, buffers: &[Option<wgpu::VertexBufferLayout<'_>>]| {
            pipeline(PipelineSpec {
                label,
                vs,
                fs,
                layout: &base_layout,
                buffers,
            })
        };
        let background = make("qn_map_background", "vs_background", "fs_background", &[]);
        let fill_tile = make(
            "qn_map_fill",
            "vs_fill_tile",
            "fs_fill_tile",
            &[Some(fill_vb)],
        );
        let line_tile = make("qn_map_line", "vs_line_tile", "fs_line", &[Some(line_vb)]);
        let line_styled = make(
            "qn_map_line_styled",
            "vs_line_styled",
            "fs_line",
            &[Some(styled_vb)],
        );
        let overlay_fill = make(
            "qn_map_overlay_fill",
            "vs_overlay_fill",
            "fs_overlay_fill",
            &[Some(ofill_vb)],
        );
        let overlay_line = make(
            "qn_map_overlay_line",
            "vs_overlay_line",
            "fs_line",
            &[Some(oline_vb)],
        );
        let marker = make(
            "qn_map_marker",
            "vs_marker",
            "fs_marker",
            &[Some(marker_vb)],
        );
        let shade = pipeline(PipelineSpec {
            label: "qn_map_shade",
            vs: "vs_shade",
            fs: "fs_shade",
            layout: &shade_pipeline_layout,
            buffers: &[],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("qn_map"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            ..Default::default()
        });
        let align = u64::from(device.limits().min_uniform_buffer_offset_alignment).max(1);
        let stride = (std::mem::size_of::<Draw>() as u64).div_ceil(align) * align;
        Self {
            format,
            msaa: msaa.max(1),
            layout0,
            layout1,
            shade_layout,
            sampler,
            background,
            fill_tile,
            line_tile,
            line_styled,
            shade,
            overlay_fill,
            overlay_line,
            marker,
            tiles: HashMap::new(),
            vector_bytes: 0,
            dem_bytes: 0,
            vector_budget,
            dem_budget,
            views: HashMap::new(),
            stride,
            frame: 0,
            uploads: 0,
            stats: RenderStats::default(),
        }
    }

    /// The colour target format the pipelines were built for.
    pub fn target_format(&self) -> wgpu::TextureFormat {
        self.format
    }

    /// The MSAA sample count the pipelines were built for (≥ 1).
    pub fn msaa_samples(&self) -> u32 {
        self.msaa
    }

    /// Counters as of the last prepared frame.
    pub fn stats(&self) -> RenderStats {
        self.stats
    }

    fn begin_frame(&mut self, frame: u64) {
        if frame != self.frame {
            self.frame = frame;
            self.uploads = 0;
            self.views
                .retain(|_, v| v.last_frame + VIEW_EVICT_FRAMES >= frame);
        }
    }

    fn view(&mut self, device: &wgpu::Device, id: u64) -> &mut ViewGpu {
        let (layout0, layout1, sampler, stride) =
            (&self.layout0, &self.layout1, &self.sampler, self.stride);
        self.views.entry(id).or_insert_with(|| {
            let globals = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("qn_map_globals"),
                size: std::mem::size_of::<Globals>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let styles = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("qn_map_styles"),
                size: (std::mem::size_of::<StyleGpu>() * STYLE_ROWS) as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let group0 = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("qn_map_globals"),
                layout: layout0,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: globals.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: styles.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(sampler),
                    },
                ],
            });
            ViewGpu {
                globals,
                styles,
                group0,
                style_dark: None,
                base: DrawSlots::new(device, layout1, stride, "qn_map_base_draws"),
                over: DrawSlots::new(device, layout1, stride, "qn_map_overlay_draws"),
                base_cmds: Vec::new(),
                over_cmds: Vec::new(),
                overlay: OverlayGpu {
                    version: u64::MAX,
                    mesh: Arc::new(OverlayMesh::default()),
                    markers: DynBuffer::new("qn_map_markers", wgpu::BufferUsages::VERTEX),
                    lines_v: DynBuffer::new("qn_map_overlay_lines_v", wgpu::BufferUsages::VERTEX),
                    lines_i: DynBuffer::new("qn_map_overlay_lines_i", wgpu::BufferUsages::INDEX),
                    fills_v: DynBuffer::new("qn_map_overlay_fills_v", wgpu::BufferUsages::VERTEX),
                    fills_i: DynBuffer::new("qn_map_overlay_fills_i", wgpu::BufferUsages::INDEX),
                },
                last_frame: 0,
                rect_px: [0.0; 4],
                screen_px: [1.0; 2],
            }
        })
    }

    fn upload(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, data: &TileData) -> bool {
        let Some(payload) = data.take_payload() else {
            return false;
        };
        let buffer = |label: &str, bytes: &[u8], usage: wgpu::BufferUsages| {
            (!bytes.is_empty()).then(|| {
                device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some(label),
                    contents: bytes,
                    usage,
                })
            })
        };
        let (v, i) = (wgpu::BufferUsages::VERTEX, wgpu::BufferUsages::INDEX);
        let (tile, vector) = match payload {
            Payload::Base(m) => (
                GpuTile::Base {
                    fill_vb: buffer(
                        "qn_map_base_fill_v",
                        bytemuck::cast_slice(&m.fill_vertices),
                        v,
                    ),
                    fill_ib: buffer(
                        "qn_map_base_fill_i",
                        bytemuck::cast_slice(&m.fill_indices),
                        i,
                    ),
                    line_vb: buffer(
                        "qn_map_base_line_v",
                        bytemuck::cast_slice(&m.line_vertices),
                        v,
                    ),
                    line_ib: buffer(
                        "qn_map_base_line_i",
                        bytemuck::cast_slice(&m.line_indices),
                        i,
                    ),
                    spans: [m.global, m.city, m.town, m.town_line, m.city_line],
                },
                true,
            ),
            Payload::Streets(m) => (
                GpuTile::Streets {
                    fill_vb: buffer(
                        "qn_map_street_fill_v",
                        bytemuck::cast_slice(&m.fill_vertices),
                        v,
                    ),
                    fill_ib: buffer(
                        "qn_map_street_fill_i",
                        bytemuck::cast_slice(&m.fill_indices),
                        i,
                    ),
                    line_vb: buffer(
                        "qn_map_street_line_v",
                        bytemuck::cast_slice(&m.line_vertices),
                        v,
                    ),
                    line_ib: buffer(
                        "qn_map_street_line_i",
                        bytemuck::cast_slice(&m.line_indices),
                        i,
                    ),
                    fills: m.fills,
                    lines: m.lines,
                },
                true,
            ),
            Payload::Dem(b) => {
                let texture = device.create_texture_with_data(
                    queue,
                    &wgpu::TextureDescriptor {
                        label: Some("qn_map_hillshade"),
                        size: wgpu::Extent3d {
                            width: b.size,
                            height: b.size,
                            depth_or_array_layers: 1,
                        },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: wgpu::TextureFormat::Rg8Unorm,
                        usage: wgpu::TextureUsages::TEXTURE_BINDING,
                        view_formats: &[],
                    },
                    wgpu::util::TextureDataOrder::LayerMajor,
                    &b.pixels,
                );
                let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
                let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("qn_map_hillshade"),
                    layout: &self.shade_layout,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&view),
                    }],
                });
                (GpuTile::Dem { bind }, false)
            }
        };
        let bytes = data.gpu_bytes;
        if vector {
            self.vector_bytes += bytes;
        } else {
            self.dem_bytes += bytes;
        }
        self.tiles.insert(
            data.serial,
            GpuEntry {
                tile,
                bytes,
                used: self.frame,
                vector,
            },
        );
        self.uploads += 1;
        true
    }

    /// Makes sure every tile of the frame is on the GPU; reports tiles that cannot be.
    fn ensure(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        tiles: &FrameTiles,
        feedback: &Feedback,
    ) {
        let frame = self.frame;
        for data in tiles.base.iter().chain(&tiles.streets).chain(&tiles.dem) {
            if let Some(e) = self.tiles.get_mut(&data.serial) {
                e.used = frame;
                continue;
            }
            if !self.upload(device, queue, data) {
                // Taken earlier and given back since: the store must load it again.
                feedback.lost.lock().push(data.serial);
            }
        }
    }

    fn evict(&mut self, feedback: &Feedback) {
        for vector in [true, false] {
            let (bytes, budget) = if vector {
                (self.vector_bytes, self.vector_budget)
            } else {
                (self.dem_bytes, self.dem_budget)
            };
            let victims = crate::tiles::evict_lru(
                self.tiles
                    .iter()
                    .filter(|(_, e)| e.vector == vector)
                    .map(|(s, e)| (*s, e.used, e.bytes)),
                bytes,
                budget,
                self.frame,
            );
            if victims.is_empty() {
                continue;
            }
            let mut lost = feedback.lost.lock();
            for serial in victims {
                if let Some(e) = self.tiles.remove(&serial) {
                    if vector {
                        self.vector_bytes -= e.bytes;
                    } else {
                        self.dem_bytes -= e.bytes;
                    }
                    lost.push(serial);
                }
            }
        }
    }

    fn update_stats(&mut self) {
        let (mut v, mut d) = (0, 0);
        for e in self.tiles.values() {
            if e.vector {
                v += 1;
            } else {
                d += 1;
            }
        }
        let draws = self
            .views
            .values()
            .filter(|w| w.last_frame == self.frame)
            .map(|w| w.base_cmds.len() + w.over_cmds.len())
            .sum();
        self.stats = RenderStats {
            vector_tiles: v,
            dem_tiles: d,
            vector_bytes: self.vector_bytes,
            dem_bytes: self.dem_bytes,
            uploads: self.uploads,
            draws,
        };
    }

    fn prepare_base(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        id: u64,
        rect_px: [f32; 4],
        screen_px: [f32; 2],
        f: &mut FrameShared,
    ) {
        self.begin_frame(f.frame);
        self.ensure(device, queue, &f.tiles, &f.feedback);
        self.evict(&f.feedback);
        let srgb = self.format.is_srgb();
        let tiles = &self.tiles;
        let frame = self.frame;
        // Disjoint field borrows: the view `&mut`, the tile map `&`.
        let Some(view) = self.views.get_mut(&id) else {
            return;
        };
        view.last_frame = frame;
        view.rect_px = rect_px;
        view.screen_px = screen_px;
        let cam = &f.camera;
        let dpr = f64::from(f.dpr);
        let offset = (f64::from(rect_px[0]), f64::from(rect_px[1]));
        queue.write_buffer(
            &view.globals,
            0,
            bytemuck::bytes_of(&Globals {
                viewport: [screen_px[0].max(1.0), screen_px[1].max(1.0)],
                dpr: f.dpr,
                zoom: cam.zoom as f32,
                srgb: u32::from(srgb),
                _pad: [0; 3],
            }),
        );
        if view.style_dark != Some(f.dark) {
            let mut table = [StyleGpu::default(); STYLE_ROWS];
            for (row, s) in table.iter_mut().zip(STYLES.iter()) {
                let c = if f.dark { s.dark } else { s.light };
                *row = StyleGpu {
                    color: premul(palette::hex(c), s.opacity),
                    width: [s.width.0, s.width.1],
                    dash: [s.dash.0, s.dash.1],
                };
            }
            queue.write_buffer(&view.styles, 0, bytemuck::cast_slice(&table));
            view.style_dark = Some(f.dark);
        }

        let world_px = world_size(cam.zoom) * dpr;
        let place = |data: &TileData, extent: f64| -> ([f32; 2], f32) {
            let (mx, my, size) = data.id.merc_rect();
            let (sx, sy) = cam.to_screen(mx, my);
            (
                [(sx * dpr + offset.0) as f32, (sy * dpr + offset.1) as f32],
                (world_px * size / extent) as f32,
            )
        };
        let pal = &f.palette;
        let base_draw = |origin, scale, extent: u32| Draw {
            origin,
            scale,
            extent: extent as f32,
            color: premul(pal.fill, 1.0),
            width: 0.0,
            opacity: 1.0,
            use_style: 0.0,
            _pad: 0.0,
        };
        let slots = &mut view.base;
        slots.count = 0;
        let cmds = &mut view.base_cmds;
        cmds.clear();
        if let Some(slot) = slots.push(Draw {
            color: premul(pal.background, 1.0),
            ..Draw::default()
        }) {
            cmds.push(Cmd::Background { slot });
        }

        // Basemap: fills (global, city, town over every tile in turn), lines later.
        struct BaseSlots {
            serial: u64,
            spans: [Span; 5],
            fill: Option<u32>,
            town: Option<u32>,
            city: Option<u32>,
        }
        let mut base: Vec<BaseSlots> = Vec::with_capacity(f.tiles.base.len());
        for data in &f.tiles.base {
            let Some(GpuEntry {
                tile: GpuTile::Base { spans, .. },
                ..
            }) = tiles.get(&data.serial)
            else {
                continue;
            };
            let (origin, scale) = place(data, f64::from(data.extent));
            let b = base_draw(origin, scale, data.extent);
            base.push(BaseSlots {
                serial: data.serial,
                spans: *spans,
                fill: slots.push(b),
                town: slots.push(Draw {
                    color: premul(pal.town_outline, 1.0),
                    width: palette::TOWN_OUTLINE.0,
                    opacity: palette::TOWN_OUTLINE.1,
                    ..b
                }),
                city: slots.push(Draw {
                    color: premul(pal.outline, 1.0),
                    width: palette::COUNTY_OUTLINE_WIDTH,
                    ..b
                }),
            });
        }
        // The overlay mesh is uploaded here so the S-wave disc can sit under the land.
        let o = &mut view.overlay;
        if o.version != f.overlay_version {
            let m = &f.overlay;
            o.markers
                .write(device, queue, bytemuck::cast_slice(&m.markers));
            o.lines_v
                .write(device, queue, bytemuck::cast_slice(&m.line_vertices));
            o.lines_i
                .write(device, queue, bytemuck::cast_slice(&m.line_indices));
            o.fills_v
                .write(device, queue, bytemuck::cast_slice(&m.fill_vertices));
            o.fills_i
                .write(device, queue, bytemuck::cast_slice(&m.fill_indices));
            o.mesh = Arc::clone(m);
            o.version = f.overlay_version;
        }
        let wave_fill = o.mesh.wave_fill;
        let wave_slot = (wave_fill.count > 0)
            .then(|| slots.push(overlay_draw(cam, dpr, o.mesh.origin, offset)))
            .flatten();
        for layer in 0..3 {
            if layer == 1
                && let Some(slot) = wave_slot
            {
                cmds.push(Cmd::OverFill {
                    range: wave_fill,
                    slot,
                });
            }
            for b in &base {
                if let (Some(slot), false) = (b.fill, b.spans[layer].is_empty()) {
                    cmds.push(Cmd::BaseFill {
                        serial: b.serial,
                        span: b.spans[layer],
                        slot,
                    });
                }
            }
        }

        // Streets, one slot per tile (colours come from the style table).
        let street_slots: Vec<(u64, Option<u32>)> = if f.streets {
            f.tiles
                .streets
                .iter()
                .filter(|d| tiles.contains_key(&d.serial))
                .map(|d| {
                    let (origin, scale) = place(d, f64::from(d.extent));
                    let slot = slots.push(Draw {
                        use_style: 1.0,
                        ..base_draw(origin, scale, d.extent)
                    });
                    (d.serial, slot)
                })
                .collect()
        } else {
            Vec::new()
        };
        let street_band = |band: Band, cmds: &mut Vec<Cmd>| {
            for layer in DrawLayer::ALL {
                if layer.band() != band
                    || !f.groups.contains(layer.group())
                    || cam.zoom < layer.min_zoom()
                {
                    continue;
                }
                for &(serial, slot) in &street_slots {
                    let (
                        Some(slot),
                        Some(GpuEntry {
                            tile: GpuTile::Streets { fills, lines, .. },
                            ..
                        }),
                    ) = (slot, tiles.get(&serial))
                    else {
                        continue;
                    };
                    let kind_index = layer.slot();
                    match layer.kind() {
                        crate::streets::LayerKind::Fill => {
                            let span = fills[kind_index];
                            if !span.is_empty() {
                                cmds.push(Cmd::StreetFill { serial, span, slot });
                            }
                        }
                        crate::streets::LayerKind::Line => {
                            let span = lines[kind_index];
                            if !span.is_empty() {
                                cmds.push(Cmd::StreetLine { serial, span, slot });
                            }
                        }
                    }
                }
            }
        };
        street_band(Band::Ground, cmds);

        if f.terrain {
            for data in &f.tiles.dem {
                if !tiles.contains_key(&data.serial) {
                    continue;
                }
                let (origin, scale) = place(data, 1.0);
                if let Some(slot) = slots.push(Draw {
                    opacity: 1.0,
                    ..base_draw(origin, scale, 0)
                }) {
                    cmds.push(Cmd::Shade {
                        serial: data.serial,
                        slot,
                    });
                }
            }
        }

        street_band(Band::Upper, cmds);

        for (layer, pick) in [(3usize, 0usize), (4, 1)] {
            for b in &base {
                let slot = if pick == 0 { b.town } else { b.city };
                if let (Some(slot), false) = (slot, b.spans[layer].is_empty()) {
                    cmds.push(Cmd::BaseLine {
                        serial: b.serial,
                        span: b.spans[layer],
                        slot,
                    });
                }
            }
        }
        slots.upload(queue);
        self.update_stats();
        f.stats = self.stats;
    }

    fn prepare_overlay(&mut self, queue: &wgpu::Queue, id: u64, f: &FrameShared) {
        let Some(view) = self.views.get_mut(&id) else {
            return;
        };
        let slots = &mut view.over;
        slots.count = 0;
        view.over_cmds.clear();
        let m = &view.overlay.mesh;
        let offset = (f64::from(view.rect_px[0]), f64::from(view.rect_px[1]));
        let Some(slot) = slots.push(overlay_draw(&f.camera, f64::from(f.dpr), m.origin, offset))
        else {
            return;
        };
        let cmds = &mut view.over_cmds;
        if m.fills.count > 0 {
            cmds.push(Cmd::OverFill {
                range: m.fills,
                slot,
            });
        }
        if m.catalog.count > 0 {
            cmds.push(Cmd::Markers {
                range: m.catalog,
                slot,
            });
        }
        if m.lines.count > 0 {
            cmds.push(Cmd::OverLine {
                range: m.lines,
                slot,
            });
        }
        if m.stations.count > 0 {
            cmds.push(Cmd::Markers {
                range: m.stations,
                slot,
            });
        }
        if m.star.count > 0 {
            cmds.push(Cmd::Markers {
                range: m.star,
                slot,
            });
        }
        slots.upload(queue);
    }

    fn paint(&self, pass: &mut wgpu::RenderPass<'static>, id: u64, overlay: bool) {
        let Some(view) = self.views.get(&id) else {
            return;
        };
        if view.last_frame != self.frame {
            return;
        }
        let [_, _, w, h] = view.rect_px;
        if w < 1.0 || h < 1.0 || !w.is_finite() || !h.is_finite() {
            return;
        }
        // The whole target; egui's scissor keeps the map inside its clip rect.
        pass.set_viewport(0.0, 0.0, view.screen_px[0], view.screen_px[1], 0.0, 1.0);
        pass.set_bind_group(0, &view.group0, &[]);
        let (cmds, slots) = if overlay {
            (&view.over_cmds, &view.over)
        } else {
            (&view.base_cmds, &view.base)
        };
        let o = &view.overlay;
        for cmd in cmds {
            match *cmd {
                Cmd::Background { slot } => {
                    pass.set_pipeline(&self.background);
                    pass.set_bind_group(1, &slots.group, &[slot]);
                    pass.draw(0..6, 0..1);
                }
                Cmd::BaseFill { serial, span, slot } => {
                    if let Some(GpuEntry {
                        tile:
                            GpuTile::Base {
                                fill_vb: Some(vb),
                                fill_ib: Some(ib),
                                ..
                            },
                        ..
                    }) = self.tiles.get(&serial)
                    {
                        pass.set_pipeline(&self.fill_tile);
                        pass.set_bind_group(1, &slots.group, &[slot]);
                        pass.set_vertex_buffer(0, vb.slice(..));
                        pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                        pass.draw_indexed(span.start..span.start + span.count, 0, 0..1);
                    }
                }
                Cmd::BaseLine { serial, span, slot } => {
                    if let Some(GpuEntry {
                        tile:
                            GpuTile::Base {
                                line_vb: Some(vb),
                                line_ib: Some(ib),
                                ..
                            },
                        ..
                    }) = self.tiles.get(&serial)
                    {
                        pass.set_pipeline(&self.line_tile);
                        pass.set_bind_group(1, &slots.group, &[slot]);
                        pass.set_vertex_buffer(0, vb.slice(..));
                        pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                        pass.draw_indexed(span.start..span.start + span.count, 0, 0..1);
                    }
                }
                Cmd::StreetFill { serial, span, slot } => {
                    if let Some(GpuEntry {
                        tile:
                            GpuTile::Streets {
                                fill_vb: Some(vb),
                                fill_ib: Some(ib),
                                ..
                            },
                        ..
                    }) = self.tiles.get(&serial)
                    {
                        pass.set_pipeline(&self.fill_tile);
                        pass.set_bind_group(1, &slots.group, &[slot]);
                        pass.set_vertex_buffer(0, vb.slice(..));
                        pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                        pass.draw_indexed(span.start..span.start + span.count, 0, 0..1);
                    }
                }
                Cmd::StreetLine { serial, span, slot } => {
                    if let Some(GpuEntry {
                        tile:
                            GpuTile::Streets {
                                line_vb: Some(vb),
                                line_ib: Some(ib),
                                ..
                            },
                        ..
                    }) = self.tiles.get(&serial)
                    {
                        pass.set_pipeline(&self.line_styled);
                        pass.set_bind_group(1, &slots.group, &[slot]);
                        pass.set_vertex_buffer(0, vb.slice(..));
                        pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                        pass.draw_indexed(span.start..span.start + span.count, 0, 0..1);
                    }
                }
                Cmd::Shade { serial, slot } => {
                    if let Some(GpuEntry {
                        tile: GpuTile::Dem { bind },
                        ..
                    }) = self.tiles.get(&serial)
                    {
                        pass.set_pipeline(&self.shade);
                        pass.set_bind_group(1, &slots.group, &[slot]);
                        pass.set_bind_group(2, bind, &[]);
                        pass.draw(0..6, 0..1);
                    }
                }
                Cmd::OverFill { range, slot } => {
                    if let (Some(vb), Some(ib)) = (&o.fills_v.buffer, &o.fills_i.buffer) {
                        pass.set_pipeline(&self.overlay_fill);
                        pass.set_bind_group(1, &slots.group, &[slot]);
                        pass.set_vertex_buffer(0, vb.slice(..));
                        pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                        pass.draw_indexed(range.start..range.start + range.count, 0, 0..1);
                    }
                }
                Cmd::OverLine { range, slot } => {
                    if let (Some(vb), Some(ib)) = (&o.lines_v.buffer, &o.lines_i.buffer) {
                        pass.set_pipeline(&self.overlay_line);
                        pass.set_bind_group(1, &slots.group, &[slot]);
                        pass.set_vertex_buffer(0, vb.slice(..));
                        pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                        pass.draw_indexed(range.start..range.start + range.count, 0, 0..1);
                    }
                }
                Cmd::Markers { range, slot } => {
                    if let Some(buf) = &o.markers.buffer {
                        pass.set_pipeline(&self.marker);
                        pass.set_bind_group(1, &slots.group, &[slot]);
                        pass.set_vertex_buffer(0, buf.slice(..));
                        pass.draw(0..6, range.start..range.start + range.count);
                    }
                }
            }
        }
    }
}

static WARNED_MISSING: AtomicBool = AtomicBool::new(false);

fn warn_missing() {
    if !WARNED_MISSING.swap(true, Ordering::Relaxed) {
        log::warn!(
            "qn-map: MapRenderer not installed; call qn_map::gpu::install() after creating the egui-wgpu renderer"
        );
    }
}

/// The draw uniform placing overlay geometry built around the Mercator `origin`,
/// in a map rect whose corner is at `offset` physical px.
fn overlay_draw(cam: &Camera, dpr: f64, origin: (f64, f64), offset: (f64, f64)) -> Draw {
    let (sx, sy) = cam.to_screen(origin.0, origin.1);
    Draw {
        origin: [(sx * dpr + offset.0) as f32, (sy * dpr + offset.1) as f32],
        scale: (world_size(cam.zoom) * dpr) as f32,
        opacity: 1.0,
        ..Draw::default()
    }
}

/// Physical-pixel rectangle `[x, y, w, h]` of a callback's rect.
fn rect_px(rect: egui::Rect, ppp: f32) -> [f32; 4] {
    [
        rect.min.x * ppp,
        rect.min.y * ppp,
        rect.width() * ppp,
        rect.height() * ppp,
    ]
}

/// Paint callback: the basemap, terrain and streets of one view.
pub(crate) struct BaseCallback {
    pub view: u64,
    pub rect: egui::Rect,
    pub shared: Arc<Mutex<FrameShared>>,
}

impl CallbackTrait for BaseCallback {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        screen: &ScreenDescriptor,
        _encoder: &mut wgpu::CommandEncoder,
        resources: &mut CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        match resources.get_mut::<MapRenderer>() {
            Some(r) => {
                let mut f = self.shared.lock();
                r.begin_frame(f.frame);
                r.view(device, self.view);
                let px = rect_px(self.rect, screen.pixels_per_point);
                let [sw, sh] = screen.size_in_pixels;
                r.prepare_base(device, queue, self.view, px, [sw as f32, sh as f32], &mut f);
            }
            None => warn_missing(),
        }
        Vec::new()
    }

    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        resources: &CallbackResources,
    ) {
        if let Some(r) = resources.get::<MapRenderer>() {
            r.paint(pass, self.view, false);
        }
    }
}

/// Paint callback: the seismic overlays of one view (after the labels).
pub(crate) struct OverlayCallback {
    pub view: u64,
    pub shared: Arc<Mutex<FrameShared>>,
}

impl CallbackTrait for OverlayCallback {
    fn prepare(
        &self,
        _device: &wgpu::Device,
        queue: &wgpu::Queue,
        _screen: &ScreenDescriptor,
        _encoder: &mut wgpu::CommandEncoder,
        resources: &mut CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        if let Some(r) = resources.get_mut::<MapRenderer>() {
            let f = self.shared.lock();
            r.prepare_overlay(queue, self.view, &f);
        }
        Vec::new()
    }

    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        resources: &CallbackResources,
    ) {
        if let Some(r) = resources.get::<MapRenderer>() {
            r.paint(pass, self.view, true);
        }
    }
}
