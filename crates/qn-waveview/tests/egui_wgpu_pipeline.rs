//! End-to-end: the widgets rendered through the real `egui_wgpu::Renderer`
//! (paint callbacks included) into an offscreen texture at 2× pixels per
//! point, then read back. Skips (with a note) when no GPU adapter exists.

use egui::{Color32, Pos2, RawInput, Rect, vec2};
use qn_core::{Nslc, Phase, Pick, PickSource, Polarity, Trace, TraceBuffer};
use qn_waveview::colormap::ColorMap;
use qn_waveview::gpu;
use qn_waveview::helicorder::Helicorder;
use qn_waveview::overlay::TheoreticalArrival;
use qn_waveview::spectrogram::{SpectrogramGrid, SpectrogramView};
use qn_waveview::style::WaveStyle;
use qn_waveview::time_axis::TimeView;
use qn_waveview::wavestack::ChannelBadges;
use qn_waveview::wavestack::{ChannelKey, FrameInput, WaveChannel, WaveStack};
use std::sync::Arc;

const W: u32 = 1200;
const H: u32 = 900;
const PPP: f32 = 2.0;

fn readback(device: &wgpu::Device, queue: &wgpu::Queue, tex: &wgpu::Texture) -> Vec<u8> {
    let bpr = (W * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: (bpr * H) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    enc.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &buf,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bpr),
                rows_per_image: Some(H),
            },
        },
        wgpu::Extent3d {
            width: W,
            height: H,
            depth_or_array_layers: 1,
        },
    );
    queue.submit([enc.finish()]);
    buf.map_async(wgpu::MapMode::Read, .., |_| {});
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("poll");
    let view = buf.get_mapped_range(..).expect("mapped");
    let mut out = Vec::with_capacity((W * H * 4) as usize);
    for row in 0..H as usize {
        out.extend_from_slice(&view[row * bpr as usize..row * bpr as usize + W as usize * 4]);
    }
    out
}

/// Pixels (physical) within `r` (points) matching `pred`.
fn count(img: &[u8], r: Rect, pred: impl Fn([u8; 4]) -> bool) -> usize {
    let (x0, x1) = ((r.left() * PPP) as u32, ((r.right() * PPP) as u32).min(W));
    let (y0, y1) = ((r.top() * PPP) as u32, ((r.bottom() * PPP) as u32).min(H));
    let mut n = 0;
    for y in y0..y1 {
        for x in x0..x1 {
            let i = ((y * W + x) * 4) as usize;
            if pred([img[i], img[i + 1], img[i + 2], img[i + 3]]) {
                n += 1;
            }
        }
    }
    n
}

fn magenta(p: [u8; 4]) -> bool {
    p[0] > 200 && p[1] < 80 && p[2] > 200
}

#[test]
fn widgets_render_through_egui_wgpu() {
    let Some((device, queue)) = gpu::headless_device() else {
        eprintln!("note: no wgpu adapter available; skipping end-to-end rendering test");
        return;
    };
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut renderer =
        egui_wgpu::Renderer::new(&device, format, egui_wgpu::RendererOptions::default());
    gpu::install_into(&device, &mut renderer, format, 1);

    // One hour of a 0.2 Hz sine at 100 Hz.
    let mut buf = TraceBuffer::new(None);
    let t0 = 1_700_000_000.0;
    let data: Vec<f32> = (0..360_000)
        .map(|i| (i as f32 * 0.0125).sin() * 1000.0)
        .collect();
    buf.insert(Trace::new(Nslc::new("XX", "A", "", "HHZ"), t0, 100.0, data));
    // A second channel with a gap and a burst, plus picks and arrivals.
    let mut buf2 = TraceBuffer::new(None);
    let burst = |i: usize| {
        ((i as f32 * 0.9).sin() * 40.0)
            + if (3000..4500).contains(&i) {
                ((i as f32) * 0.31).sin() * 900.0 * (-((i - 3000) as f32) / 400.0).exp()
            } else {
                0.0
            }
    };
    buf2.insert(Trace::new(
        Nslc::new("XX", "B", "", "HHZ"),
        t0,
        100.0,
        (0..6000).map(burst).collect(),
    ));
    buf2.insert(Trace::new(
        Nslc::new("XX", "B", "", "HHZ"),
        t0 + 75.0,
        100.0,
        (0..4500).map(burst).collect(),
    ));
    let mut p = Pick::manual(Nslc::new("XX", "B", "", "HHZ"), Phase::P, t0 + 30.0);
    p.polarity = Polarity::Up;
    p.uncertainty = 0.6;
    let mut s_pick = Pick::manual(Nslc::new("XX", "B", "", "HHZ"), Phase::S, t0 + 44.0);
    s_pick.source = PickSource::Ml("PhaseNet".into());
    s_pick.probability = Some(0.91);
    s_pick.weight = 2;
    let picks = vec![p, s_pick];
    let arrivals = vec![
        TheoreticalArrival::new("P", t0 + 29.0),
        TheoreticalArrival::new("S", t0 + 45.5),
    ];
    let spec_data = vec![-60.0f32; 120 * 64];
    let grid = SpectrogramGrid {
        t0,
        dt: 1.0,
        f0: 0.0,
        df: 0.5,
        n_time: 120,
        n_freq: 64,
        data: &spec_data,
        version: 1,
    };

    let mut style = WaveStyle::dark();
    style.heli_trace_colors = vec![Color32::from_rgb(255, 0, 255)];
    let style = Arc::new(style);
    let mut stack = WaveStack::new("e2e-stack");
    stack.style = style.clone();
    stack.view = TimeView::new(t0, t0 + 120.0);
    let mut heli = Helicorder::new("e2e-heli");
    heli.style = style.clone();
    heli.row_span = 600.0;
    heli.total_span = 3600.0;
    let mut spec = SpectrogramView::new("e2e-spec");
    spec.style = style.clone();
    spec.show_controls = false;
    spec.colormap = ColorMap::Viridis;
    spec.db_range = (-160.0, -60.0);

    let ctx = egui::Context::default();
    ctx.set_pixels_per_point(PPP);
    let screen = Rect::from_min_size(Pos2::ZERO, vec2(W as f32 / PPP, H as f32 / PPP));
    let mut rects = (Rect::NOTHING, Rect::NOTHING, Rect::NOTHING);
    let mut full = None;
    for frame in 0..3 {
        let input = RawInput {
            screen_rect: Some(screen),
            time: Some(frame as f64 / 60.0),
            ..Default::default()
        };
        let out = ctx.run_ui(input, |ui| {
            let ch = [
                WaveChannel::new(ChannelKey(1), "XX.A..HHZ", &buf)
                    .color(Color32::from_rgb(255, 0, 255)),
                WaveChannel::new(ChannelKey(2), "XX.B..HHZ", &buf2)
                    .picks(&picks)
                    .arrivals(&arrivals)
                    .badges(ChannelBadges {
                        rate: Some(100.0),
                        latency: Some(2.4),
                        filter: Some("BP 1-10"),
                        units: Some("counts"),
                    }),
            ];
            ui.allocate_ui(vec2(screen.width(), 200.0), |ui| {
                rects.0 = stack.show(ui, &ch, FrameInput::default()).response.rect;
            });
            ui.allocate_ui(vec2(screen.width(), 140.0), |ui| {
                rects.1 = heli.show(ui, &buf, t0 + 3599.0, &[]).response.rect;
            });
            let view = TimeView::new(t0, t0 + 120.0);
            rects.2 = spec.show(ui, &grid, &view, None).response.rect;
        });
        if let Some(mut old) = full.replace(out) {
            for (id, deltas) in &old.textures_delta.set {
                for d in deltas {
                    renderer.update_texture(&device, &queue, *id, d);
                }
            }
            old.textures_delta.clear();
        }
    }
    let mut out: egui::FullOutput = full.expect("frame");
    for (id, deltas) in &out.textures_delta.set {
        for d in deltas {
            renderer.update_texture(&device, &queue, *id, d);
        }
    }
    out.textures_delta.clear();
    let jobs = ctx.tessellate(std::mem::take(&mut out.shapes), out.pixels_per_point);
    assert_eq!(out.pixels_per_point, PPP);
    let sd = egui_wgpu::ScreenDescriptor {
        size_in_pixels: [W, H],
        pixels_per_point: PPP,
    };
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: W,
            height: H,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    let cmds = renderer.update_buffers(&device, &queue, &mut enc, &jobs, &sd);
    {
        let mut pass = enc
            .begin_render_pass(&wgpu::RenderPassDescriptor {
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
            })
            .forget_lifetime();
        renderer.render(&mut pass, &jobs, &sd);
    }
    queue.submit(cmds.into_iter().chain([enc.finish()]));
    let img = readback(&device, &queue, &target);
    // Set QN_WAVE_SNAPSHOT=/path/file.ppm to look at the frame.
    if let Ok(path) = std::env::var("QN_WAVE_SNAPSHOT") {
        let mut ppm = format!("P6 {W} {H} 255\n").into_bytes();
        ppm.extend(img.chunks(4).flat_map(|p| [p[0], p[1], p[2]]));
        std::fs::write(&path, ppm).expect("write snapshot");
    }

    let (stack_r, heli_r, spec_r) = rects;
    assert!(
        stack_r.height() > 100.0 && heli_r.height() > 100.0 && spec_r.height() > 50.0,
        "{rects:?}"
    );
    // Traces drawn by the GPU segment pipeline (magenta) in the stack and helicorder.
    let in_stack = count(&img, stack_r, magenta);
    let in_heli = count(&img, heli_r, magenta);
    assert!(in_stack > 2000, "stack trace pixels: {in_stack}");
    assert!(in_heli > 2000, "helicorder trace pixels: {in_heli}");
    // Pick markers (P red) are drawn over the traces.
    let red = count(&img, stack_r, |p| {
        p[0] > 230 && p[1] < 110 && p[1] > 70 && p[2] < 110
    });
    assert!(red > 100, "pick pixels: {red}");
    // The spectrogram (all cells at the top of the dB range) is viridis yellow.
    let yellow = count(&img, spec_r, |p| p[0] > 240 && p[1] > 215 && p[2] < 60);
    assert!(yellow > 20_000, "spectrogram pixels: {yellow}");
    // Nothing magenta leaks outside the widgets' rects.
    let outside = count(
        &img,
        Rect::from_min_size(Pos2::ZERO, screen.size()),
        magenta,
    ) - in_stack
        - in_heli;
    assert_eq!(outside, 0);
}
