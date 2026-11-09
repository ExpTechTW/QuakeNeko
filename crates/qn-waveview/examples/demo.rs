//! Interactive demo of the qn-waveview widgets with synthetic real-time data.
//!
//! ```text
//! cargo run -p qn-waveview --example demo --release -- [--stations N] [--hours H]
//! ```
//!
//! A minimal winit 0.30 + wgpu + egui-winit + egui-wgpu runner. Synthetic
//! three-component stations stream 100 Hz data in 1 s packets (like
//! SeedLink); every 90 s a synthetic earthquake produces P and S arrivals with
//! automatic STA/LTA-style picks and dashed theoretical arrivals. Hover a
//! trace and press P / S to pick; drag markers, Alt-drag for uncertainty,
//! U/D/N polarity, 0–4 weight, Delete to remove. F toggles follow mode.

use egui_wgpu::ScreenDescriptor;
use qn_core::{Epoch, Nslc, Phase, Pick, PickSource, Trace, TraceBuffer};
use qn_waveview::colormap::ColorMap;
use qn_waveview::gpu::{self, RenderBackend};
use qn_waveview::helicorder::{HeliEvent, HeliMark, Helicorder};
use qn_waveview::overlay::TheoreticalArrival;
use qn_waveview::picking::PickAction;
use qn_waveview::scale::AmplitudeScale;
use qn_waveview::spectrogram::{SpectrogramGrid, SpectrogramView};
use qn_waveview::style::WaveStyle;
use qn_waveview::time_axis::{DisplayTz, TimeView};
use qn_waveview::wavestack::{
    ChannelBadges, ChannelKey, FrameInput, WaveChannel, WaveEvent, WaveStack,
};
use std::sync::Arc;
use std::time::Instant;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::window::{Window, WindowId};

const RATE: f64 = 100.0;

// ---------------------------------------------------------------------------
// Synthetic data
// ---------------------------------------------------------------------------

struct Rng(u64);

impl Rng {
    fn next_f32(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 24) as f32 - 0.5
    }
}

#[derive(Clone, Copy)]
struct Quake {
    origin: Epoch,
    x: f64,
    y: f64,
    mag: f64,
}

struct Station {
    x: f64,
    y: f64,
    rng: Rng,
    phase: f64,
}

/// Seconds between synthetic events.
const QUAKE_EVERY: f64 = 90.0;

fn quake_at(k: i64) -> Quake {
    let mut r = Rng(0x9e37_79b9_7f4a_7c15 ^ (k as u64).wrapping_mul(0x2545_f491_4f6c_dd1d));
    r.next_f32();
    Quake {
        origin: k as f64 * QUAKE_EVERY + 20.0,
        x: r.next_f32() as f64 * 120.0,
        y: r.next_f32() as f64 * 120.0,
        mag: 2.5 + (r.next_f32() as f64 + 0.5) * 2.5,
    }
}

fn travel(st: &Station, q: &Quake) -> (f64, f64) {
    let d = ((st.x - q.x).powi(2) + (st.y - q.y).powi(2) + 100.0).sqrt();
    (d / 6.0, d / 3.5)
}

/// One sample of component `c` (0 = Z, 1 = N, 2 = E) at time `t`.
fn sample(st: &mut Station, c: usize, t: f64) -> f32 {
    let micro = (std::f64::consts::TAU * 0.17 * t + st.phase + c as f64).sin() * 40.0;
    let mut v = micro + st.rng.next_f32() as f64 * 30.0;
    let k = (t / QUAKE_EVERY).floor() as i64;
    for kk in [k - 1, k] {
        let q = quake_at(kk);
        let (tp, ts) = travel(st, &q);
        let amp = 10f64.powf(q.mag) * 0.05;
        let dp = t - (q.origin + tp);
        if dp > 0.0 && dp < 60.0 {
            let w = if c == 0 { 1.0 } else { 0.35 };
            v += w * amp * 0.3 * (dp * 8.0 * std::f64::consts::TAU).sin() * (-dp / 2.5).exp();
        }
        let ds = t - (q.origin + ts);
        if ds > 0.0 && ds < 80.0 {
            let w = if c == 0 { 0.4 } else { 1.0 };
            v += w * amp * (ds * 3.0 * std::f64::consts::TAU + c as f64).sin() * (-ds / 6.0).exp();
        }
    }
    v as f32
}

struct Stream {
    /// Station index and component (0 = Z, 1 = N, 2 = E).
    st: usize,
    comp: usize,
    key: ChannelKey,
    label: String,
    nslc: Nslc,
    buffer: TraceBuffer,
    picks: Vec<Pick>,
    arrivals: Vec<TheoreticalArrival>,
}

struct Synth {
    stations: Vec<Station>,
    streams: Vec<Stream>,
    /// Data generated up to here.
    t_gen: Epoch,
    /// Last quake given auto picks.
    picked_quakes: i64,
}

impl Synth {
    fn new(n_stations: usize, now: Epoch, hours: f64) -> Self {
        let mut stations = Vec::new();
        let mut streams = Vec::new();
        let mut rng = Rng(12345);
        for s in 0..n_stations {
            stations.push(Station {
                x: rng.next_f32() as f64 * 200.0,
                y: rng.next_f32() as f64 * 200.0,
                rng: Rng(1000 + s as u64),
                phase: s as f64 * 0.7,
            });
            for (comp, c) in ["HHZ", "HHN", "HHE"].into_iter().enumerate() {
                let nslc = Nslc::new("QN", &format!("S{s:02}"), "", c);
                let label = format!("QN.S{s:02}..{c}");
                streams.push(Stream {
                    st: s,
                    comp,
                    key: ChannelKey::of(&nslc),
                    label,
                    nslc,
                    buffer: TraceBuffer::new(Some(hours * 3600.0)),
                    picks: Vec::new(),
                    arrivals: Vec::new(),
                });
            }
        }
        let start = (now - hours * 3600.0).floor();
        let mut s = Self {
            stations,
            streams,
            t_gen: start,
            picked_quakes: ((start / QUAKE_EVERY).floor() as i64),
        };
        // Prefill history in big chunks.
        let t_end = now.floor();
        while s.t_gen < t_end {
            let n = ((t_end - s.t_gen) * RATE).min(3600.0 * RATE) as usize;
            s.packet(n);
        }
        s
    }

    fn packet(&mut self, n: usize) {
        let t0 = self.t_gen;
        for stream in self.streams.iter_mut() {
            let st = &mut self.stations[stream.st];
            let c = stream.comp;
            let data: Vec<f32> = (0..n)
                .map(|k| sample(st, c, t0 + k as f64 / RATE))
                .collect();
            stream
                .buffer
                .insert(Trace::new(stream.nslc.clone(), t0, RATE, data));
        }
        self.t_gen = t0 + n as f64 / RATE;
        self.auto_pick();
    }

    /// Adds automatic picks and theoretical arrivals for quakes whose S has arrived.
    fn auto_pick(&mut self) {
        loop {
            let q = quake_at(self.picked_quakes + 1);
            if q.origin + 60.0 > self.t_gen {
                break;
            }
            self.picked_quakes += 1;
            for stream in self.streams.iter_mut() {
                let st = &self.stations[stream.st];
                let i = stream.st * 3 + stream.comp;
                let (tp, ts) = travel(st, &q);
                stream.arrivals.retain(|a| a.time > q.origin - 600.0);
                stream
                    .arrivals
                    .push(TheoreticalArrival::new("P", q.origin + tp));
                stream
                    .arrivals
                    .push(TheoreticalArrival::new("S", q.origin + ts));
                stream.picks.retain(|p| p.time > q.origin - 3600.0);
                let (phase, t) = if stream.comp == 0 {
                    (Phase::P, q.origin + tp + 0.05)
                } else {
                    (Phase::S, q.origin + ts + 0.1)
                };
                let mut p = Pick::manual(stream.nslc.clone(), phase, t);
                p.source = if i % 2 == 0 {
                    PickSource::StaLta
                } else {
                    PickSource::Ml("PhaseNet ETHZ".into())
                };
                p.probability = Some(0.87);
                p.uncertainty = 0.08;
                p.weight = 1;
                stream.picks.push(p);
            }
        }
    }

    fn stream_to(&mut self, now: Epoch) {
        while self.t_gen + 1.0 <= now {
            self.packet(RATE as usize);
        }
    }
}

// ---------------------------------------------------------------------------
// Spectrogram (tiny FFT so the example has no extra dependencies)
// ---------------------------------------------------------------------------

fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let ang = -std::f32::consts::TAU / len as f32;
        for start in (0..n).step_by(len) {
            for k in 0..len / 2 {
                let (s, c) = (ang * k as f32).sin_cos();
                let (a, b) = (start + k, start + k + len / 2);
                let (tr, ti) = (re[b] * c - im[b] * s, re[b] * s + im[b] * c);
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
            }
        }
        len <<= 1;
    }
}

const NFFT: usize = 256;
const HOP: f64 = 0.5;

struct Spec {
    t0: Epoch,
    rows: usize,
    data: Vec<f32>,
    version: u64,
}

impl Spec {
    fn update(&mut self, buf: &TraceBuffer) {
        let n_freq = NFFT / 2;
        let Some(end) = buf.end() else { return };
        let mut changed = false;
        loop {
            let t = self.t0 + self.rows as f64 * HOP;
            if t + NFFT as f64 / RATE > end {
                break;
            }
            let mut re = vec![0.0f32; NFFT];
            let mut im = vec![0.0f32; NFFT];
            if let Some(tr) = buf.contiguous(t, t + (NFFT - 1) as f64 / RATE) {
                let mean = tr.mean() as f32;
                for (k, v) in tr.data.iter().take(NFFT).enumerate() {
                    let w = 0.5 - 0.5 * (std::f32::consts::TAU * k as f32 / NFFT as f32).cos();
                    re[k] = if v.is_finite() { (v - mean) * w } else { 0.0 };
                }
            }
            fft(&mut re, &mut im);
            for b in 0..n_freq {
                let p = re[b] * re[b] + im[b] * im[b];
                self.data.push(10.0 * (p.max(1e-12)).log10());
            }
            self.rows += 1;
            changed = true;
        }
        if changed {
            self.version += 1;
        }
    }
}

// ---------------------------------------------------------------------------
// The demo UI
// ---------------------------------------------------------------------------

struct Demo {
    synth: Synth,
    stack: WaveStack,
    heli: Helicorder,
    spec_view: SpectrogramView,
    spec: Spec,
    cursor: Option<Epoch>,
    dark: bool,
    frame_ms: f32,
    last: Instant,
    clock0: (Instant, Epoch),
}

impl Demo {
    fn new(stations: usize, hours: f64) -> Self {
        let now = qn_core::time::now();
        let t = Instant::now();
        let synth = Synth::new(stations, now, hours);
        println!(
            "prefilled {} channels × {:.1} h in {:.2?}",
            synth.streams.len(),
            hours,
            t.elapsed()
        );
        let mut stack = WaveStack::new("demo-stack");
        stack.view = TimeView::ending_at(now, 120.0);
        stack.follow = true;
        stack.axis.tz = DisplayTz::fixed(8 * 3600);
        let mut heli = Helicorder::new("demo-heli");
        heli.tz = DisplayTz::fixed(8 * 3600);
        heli.total_span = hours.min(24.0) * 3600.0;
        heli.row_span = if hours > 6.0 { 1800.0 } else { 600.0 };
        let mut spec_view = SpectrogramView::new("demo-spec");
        spec_view.db_range = (20.0, 120.0);
        spec_view.colormap = ColorMap::Magma;
        spec_view.axis.tz = DisplayTz::fixed(8 * 3600);
        let spec = Spec {
            t0: (now - 600.0).floor(),
            rows: 0,
            data: Vec::new(),
            version: 0,
        };
        Self {
            synth,
            stack,
            heli,
            spec_view,
            spec,
            cursor: None,
            dark: true,
            frame_ms: 0.0,
            last: Instant::now(),
            clock0: (Instant::now(), now),
        }
    }

    fn now(&self) -> Epoch {
        self.clock0.1 + self.clock0.0.elapsed().as_secs_f64()
    }

    fn set_style(&mut self, style: WaveStyle) {
        let s = Arc::new(style);
        self.stack.style = s.clone();
        self.heli.style = s.clone();
        self.spec_view.style = s;
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        let dt = self.last.elapsed().as_secs_f32() * 1000.0;
        self.last = Instant::now();
        self.frame_ms = self.frame_ms * 0.95 + dt * 0.05;
        let now = self.now();
        let linked = self.cursor;
        let mut cursor = None;
        self.synth.stream_to(now);
        self.spec.update(&self.synth.streams[0].buffer);

        egui::Panel::top("demo-top").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.heading("QuakeNeko waveview");
                ui.separator();
                if ui.selectable_label(self.stack.follow, "● follow").clicked() {
                    self.stack.follow = !self.stack.follow;
                }
                egui::ComboBox::from_id_salt("scale")
                    .selected_text(format!("{:?}", self.stack.scale))
                    .show_ui(ui, |ui| {
                        for s in [
                            AmplitudeScale::AutoView,
                            AmplitudeScale::AutoAll,
                            AmplitudeScale::Normalized,
                            AmplitudeScale::Fixed { half_range: 2000.0 },
                        ] {
                            ui.selectable_value(&mut self.stack.scale, s, format!("{s:?}"));
                        }
                    });
                ui.checkbox(&mut self.stack.demean, "demean");
                ui.add(
                    egui::Slider::new(&mut self.stack.gain, 0.05..=50.0)
                        .logarithmic(true)
                        .text("gain"),
                );
                if ui
                    .selectable_label(self.dark, if self.dark { "dark" } else { "light" })
                    .clicked()
                {
                    self.dark = !self.dark;
                    self.set_style(if self.dark {
                        WaveStyle::dark()
                    } else {
                        WaveStyle::light()
                    });
                }
                let gpu_on = self.stack.backend == RenderBackend::Gpu;
                if ui
                    .selectable_label(gpu_on, if gpu_on { "GPU" } else { "CPU" })
                    .clicked()
                {
                    let b = if gpu_on {
                        RenderBackend::Cpu
                    } else {
                        RenderBackend::Gpu
                    };
                    self.stack.backend = b;
                    self.heli.backend = b;
                    self.spec_view.backend = b;
                }
                ui.separator();
                let mem = (self.stack.memory_bytes() + self.heli.memory_bytes()) as f64 / 1e6;
                ui.monospace(format!(
                    "{:5.2} ms/frame · pyramids {mem:.1} MB",
                    self.frame_ms
                ));
            });
        });

        egui::Panel::left("demo-heli")
            .default_size(ui.available_width() * 0.36)
            .show(ui, |ui| {
                ui.label(format!("Helicorder — {}", self.synth.streams[0].label));
                self.heli.linked_cursor = linked;
                let s0 = &self.synth.streams[0];
                let marks: Vec<HeliMark> = s0
                    .picks
                    .iter()
                    .map(|p| HeliMark::pick(p, &self.heli.style))
                    .collect();
                let r = self.heli.show(ui, &s0.buffer, now, &marks);
                for e in r.events {
                    if let HeliEvent::TimeClicked { time, .. } = e {
                        self.stack.follow = false;
                        self.stack.view = TimeView::new(time - 30.0, time + 90.0);
                    }
                }
                cursor = cursor.or(r.cursor_time);
            });

        egui::CentralPanel::default().show(ui, |ui| {
            let h = ui.available_height();
            ui.allocate_ui(egui::vec2(ui.available_width(), h * 0.68), |ui| {
                let channels: Vec<WaveChannel<'_>> = self
                    .synth
                    .streams
                    .iter()
                    .map(|s| {
                        let latency = s.buffer.end().map(|e| now - e);
                        WaveChannel::new(s.key, &s.label, &s.buffer)
                            .picks(&s.picks)
                            .arrivals(&s.arrivals)
                            .badges(ChannelBadges {
                                rate: s.buffer.rate(),
                                latency,
                                filter: None,
                                units: Some("counts"),
                            })
                    })
                    .collect();
                let r = self.stack.show(
                    ui,
                    &channels,
                    FrameInput {
                        now: Some(now),
                        linked_cursor: linked,
                    },
                );
                cursor = cursor.or(r.cursor_time);
                let events = r.events;
                drop(channels);
                self.apply(events);
            });
            ui.add_space(4.0);
            let grid = SpectrogramGrid {
                t0: self.spec.t0,
                dt: HOP,
                f0: 0.0,
                df: RATE / NFFT as f64,
                n_time: self.spec.rows,
                n_freq: NFFT / 2,
                data: &self.spec.data,
                version: self.spec.version,
            };
            let view = self.stack.view;
            let r = self.spec_view.show(ui, &grid, &view, linked);
            cursor = cursor.or(r.cursor_time);
        });
        self.cursor = cursor;
        ui.ctx().request_repaint();
    }

    fn apply(&mut self, events: Vec<WaveEvent>) {
        for e in events {
            match e {
                WaveEvent::Pick { action, .. } => self.apply_pick(action),
                WaveEvent::Reorder { from, to } => {
                    let s = self.synth.streams.remove(from);
                    self.synth
                        .streams
                        .insert(to.min(self.synth.streams.len()), s);
                }
                WaveEvent::ChannelActivated { index, .. } => {
                    println!("activated {}", self.synth.streams[index].label)
                }
                _ => {}
            }
        }
    }

    fn apply_pick(&mut self, action: PickAction) {
        let streams = &mut self.synth.streams;
        match action {
            PickAction::Place {
                channel,
                phase,
                time,
            } => {
                let nslc = streams[channel].nslc.clone();
                streams[channel].picks.push(Pick::manual(nslc, phase, time));
            }
            PickAction::Move { target, time } => {
                streams[target.channel].picks[target.index].time = time
            }
            PickAction::SetUncertainty {
                target,
                uncertainty,
            } => {
                let p = &mut streams[target.channel].picks[target.index];
                p.uncertainty = uncertainty;
                p.set_weight_from_uncertainty(&qn_core::pick::DEFAULT_WEIGHT_BOUNDS);
            }
            PickAction::SetPolarity { target, polarity } => {
                streams[target.channel].picks[target.index].polarity = polarity
            }
            PickAction::SetWeight { target, weight } => {
                streams[target.channel].picks[target.index].weight = weight
            }
            PickAction::Delete { target } => {
                streams[target.channel].picks.remove(target.index);
            }
            PickAction::Select(_) => {}
        }
    }
}

// ---------------------------------------------------------------------------
// winit + wgpu + egui runner
// ---------------------------------------------------------------------------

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
}

impl App {
    fn init(&mut self, event_loop: &ActiveEventLoop) -> Result<Gfx, String> {
        let attrs = Window::default_attributes()
            .with_title("QuakeNeko — qn-waveview demo")
            .with_inner_size(LogicalSize::new(1600.0, 980.0));
        let window = Arc::new(event_loop.create_window(attrs).map_err(|e| e.to_string())?);
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let surface = instance
            .create_surface(window.clone())
            .map_err(|e| e.to_string())?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            ..Default::default()
        }))
        .map_err(|e| e.to_string())?;
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
                .map_err(|e| e.to_string())?;
        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| !f.is_srgb())
            .unwrap_or(caps.formats[0]);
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
        gpu::install_into(&device, &mut renderer, format, 1);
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
            let bg = self.demo.stack.style.background.to_normalized_gamma_f32();
            let mut pass = enc
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("egui"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color {
                                r: bg[0] as f64,
                                g: bg[1] as f64,
                                b: bg[2] as f64,
                                a: 1.0,
                            }),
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
        g.window.request_redraw();
    }
}

impl ApplicationHandler for App {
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

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let Some(g) = self.gfx.as_mut() else { return };
        let _ = g.state.on_window_event(&g.window, &event);
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                g.config.width = size.width.max(1);
                g.config.height = size.height.max(1);
                g.surface.configure(&g.device, &g.config);
                g.window.request_redraw();
            }
            WindowEvent::RedrawRequested => self.redraw(),
            _ => {}
        }
    }
}

fn arg(name: &str, default: f64) -> f64 {
    let args: Vec<String> = std::env::args().collect();
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

fn main() {
    let stations = arg("--stations", 8.0).clamp(1.0, 64.0) as usize;
    let hours = arg("--hours", 2.0).clamp(0.1, 48.0);
    let event_loop = match EventLoop::new() {
        Ok(l) => l,
        Err(e) => {
            eprintln!("cannot create event loop: {e}");
            return;
        }
    };
    let mut app = App {
        gfx: None,
        demo: Demo::new(stations, hours),
        ctx: egui::Context::default(),
    };
    if let Err(e) = event_loop.run_app(&mut app) {
        eprintln!("event loop error: {e}");
    }
}
