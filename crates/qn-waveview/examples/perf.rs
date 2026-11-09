//! Headless performance check for the 30 channels × 24 h × 100 Hz target.
//!
//! ```text
//! cargo run -p qn-waveview --example perf --release -- [--channels 30] [--hours 24]
//! ```
//!
//! Measures pyramid build and incremental append, envelope queries, the
//! per-frame CPU cost of `WaveStack::show` (decimation + geometry + overlay)
//! while streaming, and GPU draw time for the resulting segment instances.

use egui::{Pos2, RawInput, Rect, vec2};
use qn_core::{Nslc, Trace, TraceBuffer};
use qn_waveview::gpu::{self, WaveRenderer};
use qn_waveview::pyramid::{Column, ColumnGrid, EnvelopeCache, MinMaxPyramid};
use qn_waveview::time_axis::TimeView;
use qn_waveview::wavestack::{ChannelKey, FrameInput, WaveChannel, WaveStack};
use std::time::Instant;

const RATE: f64 = 100.0;

fn arg(name: &str, default: f64) -> f64 {
    let a: Vec<String> = std::env::args().collect();
    a.iter()
        .position(|x| x == name)
        .and_then(|i| a.get(i + 1))
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

fn synth(c: usize, t0: f64, n: usize) -> Vec<f32> {
    let mut s = 0x1234_5678_u64 + c as u64;
    (0..n)
        .map(|i| {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            let t = t0 + i as f64 / RATE;
            ((t * 1.3 + c as f64).sin() * 300.0) as f32
                + ((s >> 40) as f32 / 16_777_216.0 - 0.5) * 80.0
        })
        .collect()
}

fn ms(d: std::time::Duration) -> f64 {
    d.as_secs_f64() * 1e3
}

fn main() {
    let n_ch = arg("--channels", 30.0).max(1.0) as usize;
    let hours = arg("--hours", 24.0).max(0.01);
    let n = (hours * 3600.0 * RATE) as usize;
    let t0 = 1_700_000_000.0;
    println!(
        "{n_ch} channels × {hours} h × {RATE} Hz = {:.1} M samples each",
        n as f64 / 1e6
    );

    let t = Instant::now();
    let mut bufs: Vec<TraceBuffer> = (0..n_ch)
        .map(|c| {
            let mut b = TraceBuffer::new(None);
            b.insert(Trace::new(
                Nslc::new("XX", &format!("S{c:02}"), "", "HHZ"),
                t0,
                RATE,
                synth(c, t0, n),
            ));
            b
        })
        .collect();
    println!("generate data                  {:9.1} ms", ms(t.elapsed()));

    // Pyramid build.
    let t = Instant::now();
    let mut pyr = MinMaxPyramid::build(&bufs[0]);
    let build = t.elapsed();
    println!(
        "pyramid build (1 ch)           {:9.1} ms   ({:.1} MB, {} levels)",
        ms(build),
        pyr.memory_bytes() as f64 / 1e6,
        pyr.depth()
    );

    // Envelope queries over the whole day and a 10-minute window.
    let cols = 3840usize; // 1920 pt at 2× HiDPI
    for (name, span) in [("24 h", hours * 3600.0), ("10 min", 600.0), ("30 s", 30.0)] {
        let end = t0 + hours * 3600.0;
        let view = TimeView::new(end - span, end);
        let dt = span / cols as f64;
        let mut out = vec![Column::EMPTY; cols];
        let v = pyr.view(&bufs[0]).expect("in sync");
        let reps = 50;
        let t = Instant::now();
        for _ in 0..reps {
            v.columns(ColumnGrid::new(dt), (view.t0 / dt).floor() as i64, &mut out);
        }
        println!(
            "envelope {cols} cols, {name:>6}      {:9.3} ms / query",
            ms(t.elapsed()) / reps as f64
        );
    }

    // Streaming: 1 s packets appended to channel 0, incremental sync + cached envelope.
    let mut cache = EnvelopeCache::new();
    let span = 600.0;
    let dt = span / cols as f64;
    let grid = ColumnGrid::new(dt);
    let mut end = t0 + hours * 3600.0;
    {
        let v = pyr.view(&bufs[0]).expect("in sync");
        let k1 = grid.column_of(end) + 1;
        cache.columns(&v, grid, k1 - cols as i64, k1);
    }
    let (mut t_ins, mut t_sync, mut t_env, mut computed) = (0.0, 0.0, 0.0, 0usize);
    let packets = 200;
    for _ in 0..packets {
        let data = synth(0, end, RATE as usize);
        let t = Instant::now();
        bufs[0].insert(Trace::new(
            Nslc::new("XX", "S00", "", "HHZ"),
            end,
            RATE,
            data,
        ));
        t_ins += ms(t.elapsed());
        end += 1.0;
        let t = Instant::now();
        pyr.sync(&bufs[0]);
        t_sync += ms(t.elapsed());
        let t = Instant::now();
        let v = pyr.view(&bufs[0]).expect("in sync");
        let k1 = grid.column_of(end) + 1;
        cache.columns(&v, grid, k1 - cols as i64, k1);
        computed += cache.last_computed();
        t_env += ms(t.elapsed());
    }
    println!(
        "append 1 s packet: insert {:.3} ms, pyramid sync {:.4} ms, cached envelope {:.4} ms ({} cols recomputed)",
        t_ins / packets as f64,
        t_sync / packets as f64,
        t_env / packets as f64,
        computed / packets
    );

    // Full widget frames (CPU side) while streaming all channels.
    let ctx = egui::Context::default();
    ctx.set_pixels_per_point(2.0);
    let mut stack = WaveStack::new("perf");
    stack.follow = true;
    stack.picking = true;
    let labels: Vec<String> = (0..n_ch).map(|c| format!("XX.S{c:02}..HHZ")).collect();
    let screen = Rect::from_min_size(Pos2::ZERO, vec2(1920.0, 1100.0));
    for (name, span) in [
        ("10 min", 600.0),
        ("24 h", hours * 3600.0 - 60.0),
        ("zooming", hours * 3600.0 - 60.0),
    ] {
        let zooming = name == "zooming";
        stack.follow = !zooming;
        stack.view = TimeView::ending_at(end, span);
        let mut times = Vec::new();
        let mut instances = 0usize;
        for f in 0..120 {
            // Stream: every 60 frames (1 s at 60 fps) each channel gets a packet.
            if f % 60 == 0 {
                for (c, b) in bufs.iter_mut().enumerate() {
                    let start = b.end().unwrap_or(end);
                    b.insert(Trace::new(
                        Nslc::new("XX", &format!("S{c:02}"), "", "HHZ"),
                        start,
                        RATE,
                        synth(c, start, RATE as usize),
                    ));
                }
                end += 1.0;
            }
            if zooming {
                // Every frame a new zoom level: all columns of all channels are recomputed.
                let c = stack.view.center();
                stack.view =
                    TimeView::new(c - stack.view.span() * 0.485, c + stack.view.span() * 0.485);
            }
            let channels: Vec<WaveChannel<'_>> = bufs
                .iter()
                .zip(&labels)
                .enumerate()
                .map(|(i, (b, l))| WaveChannel::new(ChannelKey(i as u64), l, b))
                .collect();
            let input = RawInput {
                screen_rect: Some(screen),
                time: Some(f as f64 / 60.0),
                ..Default::default()
            };
            let t = Instant::now();
            let out = ctx.run_ui(input, |ui| {
                stack.show(
                    ui,
                    &channels,
                    FrameInput {
                        now: Some(end),
                        linked_cursor: None,
                    },
                );
            });
            let shapes = out.shapes.len();
            let _ = ctx.tessellate(out.shapes, 2.0);
            times.push(ms(t.elapsed()));
            instances = instances.max(shapes);
            let mut td = out.textures_delta;
            td.clear();
        }
        if std::env::var("QN_PERF_SERIES").is_ok() {
            println!(
                "{:?}",
                times
                    .iter()
                    .map(|t| (t * 10.0).round() / 10.0)
                    .collect::<Vec<_>>()
            );
        }
        times.sort_by(f64::total_cmp);
        let warm = &times[10..];
        println!(
            "WaveStack frame ({n_ch} ch, {name:>6}): median {:.2} ms, p95 {:.2} ms (CPU: sync + decimate + geometry + egui)",
            warm[warm.len() / 2],
            warm[warm.len() * 95 / 100]
        );
    }
    println!(
        "pyramid memory, all channels   {:9.1} MB",
        stack.memory_bytes() as f64 / 1e6
    );

    // GPU draw of the segment instances for one full frame.
    let Some((device, queue)) = gpu::headless_device() else {
        println!("no GPU adapter: skipping GPU timing");
        return;
    };
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut r = WaveRenderer::new(&device, format, 1);
    let layout = qn_waveview::wavestack::StackLayout::new(
        Rect::from_min_size(Pos2::ZERO, vec2(1920.0, 1100.0)),
        150.0,
        26.0,
        n_ch,
        2.0,
    );
    let mut inst = Vec::new();
    for (i, band) in layout.bands.iter().enumerate() {
        let y = band.center().y * 2.0;
        for k in 0..cols {
            let x = 300.0 + k as f32 + 0.5;
            let a = ((k as f32 * 0.05 + i as f32).sin() * 0.4) * band.height();
            inst.push(qn_waveview::geometry::SegmentInstance::new(
                [x, y - a.abs() - 1.0],
                [x, y + a.abs() + 1.0],
                0.625,
                egui::Color32::LIGHT_BLUE,
                [band.top() * 2.0, band.bottom() * 2.0],
            ));
        }
    }
    let size = [3840u32, 2200];
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: size[0],
            height: size[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let frame = |r: &mut WaveRenderer, f: u64| {
        r.prepare_segments(&device, &queue, 1, &inst, size, f);
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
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
            });
            r.paint_segments(&mut pass, 1);
        }
        queue.submit([enc.finish()]);
    };
    frame(&mut r, 1);
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
    let reps = 60;
    let t = Instant::now();
    for f in 0..reps {
        frame(&mut r, 2 + f);
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
    }
    println!(
        "GPU: {} segments ({:.1} MB) at {}×{}: {:.2} ms / frame (upload + draw, waited)",
        inst.len(),
        (inst.len() * std::mem::size_of::<qn_waveview::geometry::SegmentInstance>()) as f64 / 1e6,
        size[0],
        size[1],
        ms(t.elapsed()) / reps as f64
    );
}
