//! Interactive demo of the qn-map widget.
//!
//! ```text
//! cargo run -p qn-map --example map_demo --release -- [--fixtures] [--cache DIR]
//! ```
//!
//! A minimal winit 0.30 + wgpu + egui-winit + egui-wgpu runner that only draws
//! when egui asks for it (`ControlFlow::WaitUntil` plus a repaint callback the
//! tile workers wake), so an idle map uses no CPU. Tiles come from the ExpTech
//! servers (cached under `--cache`, default the temp dir), or with `--fixtures`
//! from the test fixtures, offline.
//!
//! Drag to pan, wheel or pinch to zoom, double-click to zoom in. The side panel
//! toggles the theme, terrain, streets (and their groups), township names and
//! a demo earthquake with stations, paths and wavefronts.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::Color32;
use egui_wgpu::ScreenDescriptor;
use qn_map::{
    Bounds, CatalogEvent, DirLoader, Epicenter, ErrorEllipse, GreatCircle, MapConfig, MapEvent,
    MapOverlays, MapState, MapTheme, MapView, StationMarker, StreetGroup, StreetSection, Wavefront,
};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::window::{Window, WindowId};

/// A repaint asked for by egui (possibly from a tile worker).
#[derive(Debug, Clone, Copy)]
struct Wake(Instant);

struct Demo {
    view: MapView,
    state: MapState,
    overlays: MapOverlays,
    quake: bool,
    quake_origin: f64,
    clock: Instant,
    selected: Option<String>,
    last_event: String,
    frame_ms: f64,
}

impl Demo {
    fn new(config: MapConfig) -> Self {
        Self {
            view: MapView::new("demo", config),
            state: MapState::default(),
            overlays: MapOverlays::default(),
            quake: true,
            quake_origin: 0.0,
            clock: Instant::now(),
            selected: None,
            last_event: String::new(),
            frame_ms: 0.0,
        }
    }

    fn now(&self) -> f64 {
        1_700_000_000.0 + self.clock.elapsed().as_secs_f64()
    }

    fn build_overlays(&mut self) {
        let mut o = MapOverlays::default();
        if self.quake {
            let epi = (23.85, 121.55);
            let stations = [
                ("TW.HWA", 23.975, 121.614, 0.4),
                ("TW.NACB", 24.173, 121.595, -0.2),
                ("TW.TWKB", 22.818, 120.284, 1.1),
                ("TW.ENT", 22.733, 120.900, -0.9),
                ("TW.TPUB", 23.300, 120.630, 0.0),
                ("TW.YULB", 23.392, 121.298, 0.2),
                ("TW.NNSB", 24.427, 121.373, -0.5),
                ("TW.TATO", 24.975, 121.497, 0.7),
            ];
            for (id, lat, lon, r) in stations {
                let t = (r as f32).clamp(-1.0, 1.0);
                let mid = Color32::from_rgb(0xD8, 0xD8, 0xD8);
                let fill = if t < 0.0 {
                    mid.lerp_to_gamma(Color32::from_rgb(0x3B, 0x7D, 0xDD), -t)
                } else {
                    mid.lerp_to_gamma(Color32::from_rgb(0xE0, 0x3C, 0x31), t)
                };
                let mut s = StationMarker::new(id, lat, lon, fill);
                s.selected = self.selected.as_deref() == Some(id);
                s.tooltip = Some(format!("{id}\nresidual {r:+.2} s"));
                o.stations.push(s);
                o.paths.push(GreatCircle {
                    from: epi,
                    to: (lat, lon),
                    color: Color32::from_rgba_unmultiplied(0xE0, 0x3C, 0x31, 190),
                    width: 1.5,
                });
            }
            let mut e = Epicenter::new(epi.0, epi.1);
            e.error = Some(ErrorEllipse {
                semi_major_km: 18.0,
                semi_minor_km: 9.0,
                azimuth_deg: 30.0,
            });
            e.label = Some("ML 5.6".into());
            o.epicenter = Some(e);
            o.wavefront = Some(Wavefront::new(epi.0, epi.1, 15.0, self.quake_origin));
            for (lat, lon, m) in [(24.6, 122.3, 4.8), (22.4, 121.4, 3.1), (25.3, 122.6, 5.9)] {
                o.catalog.push(CatalogEvent {
                    lat,
                    lon,
                    magnitude: Some(m),
                    stroke: Color32::from_rgb(0x8a, 0xb4, 0xf8),
                    fill: Color32::from_rgba_unmultiplied(0x8a, 0xb4, 0xf8, 40),
                });
            }
        }
        o.now = Some(self.now());
        self.overlays = o;
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        let started = Instant::now();
        self.build_overlays();
        egui::Panel::left("controls")
            .resizable(false)
            .show(ui, |ui| {
                ui.heading("qn-map");
                ui.horizontal(|ui| {
                    ui.label("Theme");
                    for (t, name) in [
                        (MapTheme::Auto, "Auto"),
                        (MapTheme::Dark, "Dark"),
                        (MapTheme::Light, "Light"),
                    ] {
                        if ui.selectable_label(self.state.theme == t, name).clicked() {
                            self.state.theme = t;
                        }
                    }
                });
                ui.checkbox(&mut self.state.terrain, "Terrain (hillshade)");
                ui.checkbox(&mut self.state.streets, "Streets (OSM, Taiwan)");
                ui.checkbox(
                    &mut self.state.terrain_with_streets,
                    "Keep relief under streets",
                );
                ui.checkbox(&mut self.state.town_labels, "Township names");
                if self.state.streets {
                    for section in StreetSection::ALL {
                        ui.separator();
                        ui.label(format!("{section:?}"));
                        for &g in section.groups() {
                            let mut on = self.state.street_groups.contains(g);
                            if ui.checkbox(&mut on, group_name(g)).changed() {
                                self.state.street_groups.set(g, on);
                            }
                        }
                    }
                }
                ui.separator();
                if ui.checkbox(&mut self.quake, "Demo earthquake").changed()
                    || ui.button("Restart wavefronts").clicked()
                {
                    self.quake_origin = self.now();
                }
                ui.horizontal(|ui| {
                    if ui.button("Taiwan").clicked() {
                        self.state.fit_bounds(Bounds::TAIWAN, 24.0, 12.0, 0.8);
                    }
                    if ui.button("Taipei").clicked() {
                        self.state.fly_to(25.04, 121.52, 13.5, 1.5);
                    }
                    if ui.button("Hualien").clicked() {
                        self.state.fly_to(23.99, 121.61, 13.0, 1.5);
                    }
                });
                ui.separator();
                let r = self.view.render_stats();
                let s = self.view.store_stats();
                ui.label(format!(
                    "zoom {:.2}  centre {:.3}, {:.3}",
                    self.state.zoom, self.state.center[0], self.state.center[1]
                ));
                ui.label(format!(
                    "GPU: {} vector ({:.1} MB), {} DEM ({:.1} MB)",
                    r.vector_tiles,
                    r.vector_bytes as f64 / 1e6,
                    r.dem_tiles,
                    r.dem_bytes as f64 / 1e6
                ));
                ui.label(format!(
                    "draws {}  uploads {}  loading {}  failed {}  queued {}",
                    r.draws, r.uploads, s.loading, s.failed, s.queued
                ));
                ui.label(format!("ui+map CPU {:.2} ms", self.frame_ms));
                ui.label(&self.last_event);
            });
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                let out = self.view.show(ui, &mut self.state, &self.overlays);
                for e in out.events {
                    match e {
                        MapEvent::StationClicked { id, .. } => {
                            self.last_event = format!("clicked {id}");
                            self.selected = Some(id);
                        }
                        MapEvent::MapClicked { lat, lon } => {
                            self.last_event = format!("map {lat:.4}, {lon:.4}");
                            self.selected = None;
                        }
                        MapEvent::StationHovered { .. } | MapEvent::ViewChanged { .. } => {}
                    }
                }
            });
        self.frame_ms = started.elapsed().as_secs_f64() * 1000.0;
    }
}

fn group_name(g: StreetGroup) -> &'static str {
    match g {
        StreetGroup::Surface => "Surface",
        StreetGroup::Parks => "Parks",
        StreetGroup::LandUse => "Land use",
        StreetGroup::AirportAreas => "Airport areas",
        StreetGroup::Water => "Water",
        StreetGroup::Rivers => "Rivers",
        StreetGroup::Boundaries => "Boundaries",
        StreetGroup::Buildings => "Buildings",
        StreetGroup::Roads => "Roads",
        StreetGroup::RoadNames => "Road names",
        StreetGroup::WaterNames => "Water names",
        StreetGroup::Peaks => "Peaks",
        StreetGroup::AirportNames => "Airport names",
        StreetGroup::PlaceNames => "Place names",
        StreetGroup::Poi => "Points of interest",
        StreetGroup::HouseNumbers => "House numbers",
    }
}

/// egui's fonts plus a CJK system font, for the Chinese names.
fn fonts() -> egui::FontDefinitions {
    let mut defs = egui::FontDefinitions::default();
    let mut db = fontdb::Database::new();
    db.load_system_fonts();
    for family in [
        "PingFang TC",
        ".PingFang UI TC",
        ".PingFang TC",
        "Heiti TC",
        "Microsoft JhengHei",
        "Noto Sans CJK TC",
        "Noto Sans TC",
        "Source Han Sans TC",
    ] {
        let query = fontdb::Query {
            families: &[fontdb::Family::Name(family)],
            ..Default::default()
        };
        let Some(id) = db.query(&query) else {
            continue;
        };
        if let Some((data, index)) = db.with_face_data(id, |d, i| (d.to_vec(), i)) {
            let mut fd = egui::FontData::from_owned(data);
            fd.index = index;
            defs.font_data.insert("cjk".into(), Arc::new(fd));
            for fam in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                defs.families.entry(fam).or_default().push("cjk".into());
            }
            break;
        }
    }
    defs
}

struct Gfx {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    renderer: egui_wgpu::Renderer,
    state: egui_winit::State,
}

struct App {
    gfx: Option<Gfx>,
    demo: Demo,
    ctx: egui::Context,
    proxy: EventLoopProxy<Wake>,
    next_repaint: Option<Instant>,
}

impl App {
    fn init(&mut self, event_loop: &ActiveEventLoop) -> Result<Gfx, String> {
        let attrs = Window::default_attributes()
            .with_title("QuakeNeko — qn-map demo")
            .with_inner_size(LogicalSize::new(1400.0, 900.0));
        let window = Arc::new(event_loop.create_window(attrs).map_err(|e| e.to_string())?);
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let surface = instance
            .create_surface(window.clone())
            .map_err(|e| e.to_string())?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: Some(&surface),
            ..Default::default()
        }))
        .map_err(|e| e.to_string())?;
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
                .map_err(|e| e.to_string())?;
        let caps = surface.get_capabilities(&adapter);
        let format =
            egui_wgpu::preferred_framebuffer_format(&caps.formats).map_err(|e| e.to_string())?;
        let size = window.inner_size();
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::AutoVsync,
            desired_maximum_frame_latency: 2,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
            color_space: wgpu::SurfaceColorSpace::default(),
        };
        surface.configure(&device, &config);
        let mut renderer =
            egui_wgpu::Renderer::new(&device, format, egui_wgpu::RendererOptions::default());
        qn_map::install_into(&device, &mut renderer, format, 1);
        let state = egui_winit::State::new(
            self.ctx.clone(),
            egui::ViewportId::ROOT,
            event_loop,
            Some(window.scale_factor() as f32),
            None,
            Some(device.limits().max_texture_dimension_2d as usize),
        );
        println!(
            "adapter: {:?}, surface format {format:?}",
            adapter.get_info().name
        );
        Ok(Gfx {
            window,
            surface,
            device,
            queue,
            config,
            renderer,
            state,
        })
    }

    fn redraw(&mut self) {
        let Some(g) = self.gfx.as_mut() else { return };
        let raw = g.state.take_egui_input(&g.window);
        let demo = &mut self.demo;
        let full = self.ctx.run_ui(raw, |ui| demo.ui(ui));
        g.state
            .handle_platform_output(&g.window, full.platform_output);
        self.next_repaint = full
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .and_then(|v| Instant::now().checked_add(v.repaint_delay));
        let jobs = self.ctx.tessellate(full.shapes, full.pixels_per_point);
        let mut textures = full.textures_delta;
        for (id, deltas) in &textures.set {
            for delta in deltas {
                g.renderer.update_texture(&g.device, &g.queue, *id, delta);
            }
        }
        let screen = ScreenDescriptor {
            size_in_pixels: [g.config.width, g.config.height],
            pixels_per_point: full.pixels_per_point,
        };
        let frame = match g.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(f)
            | wgpu::CurrentSurfaceTexture::Suboptimal(f) => f,
            other => {
                if matches!(
                    other,
                    wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost
                ) {
                    g.surface.configure(&g.device, &g.config);
                }
                for id in &textures.free {
                    g.renderer.free_texture(id);
                }
                textures.clear();
                g.window.request_redraw();
                return;
            }
        };
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut enc = g
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("demo"),
            });
        let cmds = g
            .renderer
            .update_buffers(&g.device, &g.queue, &mut enc, &jobs, &screen);
        {
            let mut pass = enc
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("egui"),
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
            g.renderer.render(&mut pass, &jobs, &screen);
        }
        g.queue.submit(cmds.into_iter().chain([enc.finish()]));
        g.window.pre_present_notify();
        g.queue.present(frame);
        for id in &textures.free {
            g.renderer.free_texture(id);
        }
        textures.clear();
    }
}

impl ApplicationHandler<Wake> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gfx.is_some() {
            return;
        }
        match self.init(event_loop) {
            Ok(g) => {
                g.window.request_redraw();
                self.gfx = Some(g);
            }
            Err(e) => {
                eprintln!("failed to initialise graphics: {e}");
                event_loop.exit();
            }
        }
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, wake: Wake) {
        // Keep the earliest wake-up asked for.
        if self.next_repaint.is_none_or(|t| wake.0 < t) {
            self.next_repaint = Some(wake.0);
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let Some(g) = self.gfx.as_mut() else { return };
        let response = g.state.on_window_event(&g.window, &event);
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                g.config.width = size.width.max(1);
                g.config.height = size.height.max(1);
                g.surface.configure(&g.device, &g.config);
                g.window.request_redraw();
            }
            WindowEvent::RedrawRequested => self.redraw(),
            _ => {
                if response.repaint {
                    g.window.request_redraw();
                }
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        match self.next_repaint {
            Some(at) if at <= Instant::now() => {
                self.next_repaint = None;
                if let Some(g) = &self.gfx {
                    g.window.request_redraw();
                }
                event_loop.set_control_flow(ControlFlow::Wait);
            }
            Some(at) => event_loop.set_control_flow(ControlFlow::WaitUntil(at)),
            None => event_loop.set_control_flow(ControlFlow::Wait),
        }
    }
}

fn arg_value(name: &str) -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

fn main() {
    let fixtures = std::env::args().any(|a| a == "--fixtures");
    let config = if fixtures {
        MapConfig {
            loader: Some(Arc::new(DirLoader::new(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures"
            )))),
            ..MapConfig::default()
        }
    } else {
        let cache = arg_value("--cache")
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("qn-map-demo-tiles"));
        println!("tile cache: {}", cache.display());
        MapConfig {
            cache_dir: Some(cache),
            ..MapConfig::default()
        }
    };
    let event_loop = match EventLoop::<Wake>::with_user_event().build() {
        Ok(l) => l,
        Err(e) => {
            eprintln!("cannot create event loop: {e}");
            return;
        }
    };
    let proxy = event_loop.create_proxy();
    let ctx = egui::Context::default();
    ctx.set_fonts(fonts());
    {
        let proxy = proxy.clone();
        ctx.set_request_repaint_callback(move |info| {
            let at = Instant::now() + info.delay.min(Duration::from_secs(3600));
            let _ = proxy.send_event(Wake(at));
        });
    }
    let mut demo = Demo::new(config);
    demo.quake_origin = demo.now();
    let mut app = App {
        gfx: None,
        demo,
        ctx,
        proxy,
        next_repaint: None,
    };
    if let Err(e) = event_loop.run_app(&mut app) {
        eprintln!("event loop error: {e}");
    }
    let _ = &app.proxy;
}
