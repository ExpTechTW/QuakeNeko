//! How much a following `WaveStack` repaints when nothing changes.
//!
//! ```text
//! cargo run -p qn-waveview --example idle --release -- [--seconds 5] [--channels 12]
//! ```
//!
//! Simulates an event loop that redraws as soon as egui asks (capped at 60 Hz, like
//! vsync) and sleeps otherwise, for a stack in follow mode:
//!
//! - **static**: no new data and no wall clock (`FrameInput::now` = `None`): nothing to
//!   scroll, so an idle widget should not ask for frames at all;
//! - **clock**: no new data, but the right edge follows the wall clock (`now` advances,
//!   as in an app showing live data): the smooth scroll needs frames, at the widget's
//!   `follow_repaint_hz`.
//!
//! Prints frames drawn and the CPU time spent in them (busy ms per second ≈ CPU %).

use egui::{Pos2, RawInput, Rect, vec2};
use qn_core::{Nslc, Trace, TraceBuffer};
use qn_waveview::time_axis::TimeView;
use qn_waveview::wavestack::{ChannelKey, FrameInput, WaveChannel, WaveStack};
use std::time::{Duration, Instant};

fn arg(name: &str, default: f64) -> f64 {
    let a: Vec<String> = std::env::args().collect();
    a.iter()
        .position(|x| x == name)
        .and_then(|i| a.get(i + 1))
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

fn main() {
    let seconds = arg("--seconds", 5.0).max(0.5);
    let n_ch = arg("--channels", 12.0).max(1.0) as usize;
    let t0 = 1_700_000_000.0;
    let bufs: Vec<TraceBuffer> = (0..n_ch)
        .map(|c| {
            let mut b = TraceBuffer::new(None);
            let data = (0..60_000)
                .map(|i| ((i as f32) * 0.05 + c as f32).sin() * 100.0)
                .collect();
            b.insert(Trace::new(
                Nslc::new("XX", &format!("S{c:02}"), "", "HHZ"),
                t0,
                100.0,
                data,
            ));
            b
        })
        .collect();
    let labels: Vec<String> = (0..n_ch).map(|c| format!("XX.S{c:02}..HHZ")).collect();
    let end = t0 + 600.0;
    for scenario in ["static", "clock"] {
        let ctx = egui::Context::default();
        let mut stack = WaveStack::new("idle");
        stack.backend = qn_waveview::RenderBackend::Cpu;
        stack.follow = true;
        stack.view = TimeView::ending_at(end, 120.0);
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 900.0));
        let start = Instant::now();
        let mut frames = 0u32;
        let mut busy = Duration::ZERO;
        let mut next = Some(start);
        while start.elapsed().as_secs_f64() < seconds {
            let Some(at) = next else {
                // Nothing requested: an event loop would sleep until input arrives.
                std::thread::sleep(Duration::from_millis(5));
                continue;
            };
            if Instant::now() < at {
                std::thread::sleep(at - Instant::now());
            }
            let channels: Vec<WaveChannel<'_>> = bufs
                .iter()
                .zip(&labels)
                .enumerate()
                .map(|(i, (b, l))| WaveChannel::new(ChannelKey(i as u64), l, b))
                .collect();
            let elapsed = start.elapsed().as_secs_f64();
            let now = (scenario == "clock").then_some(end + elapsed);
            let input = RawInput {
                screen_rect: Some(screen),
                time: Some(elapsed),
                ..Default::default()
            };
            let t = Instant::now();
            let mut out = ctx.run_ui(input, |ui| {
                stack.show(
                    ui,
                    &channels,
                    FrameInput {
                        now,
                        linked_cursor: None,
                    },
                );
            });
            let _ = ctx.tessellate(out.shapes.clone(), out.pixels_per_point);
            busy += t.elapsed();
            frames += 1;
            let delay = out
                .viewport_output
                .get(&egui::ViewportId::ROOT)
                .map(|v| v.repaint_delay)
                .unwrap_or(Duration::MAX);
            out.textures_delta.clear();
            next = (delay != Duration::MAX)
                .then(|| Instant::now() + delay.max(Duration::from_secs_f64(1.0 / 60.0)));
        }
        let secs = start.elapsed().as_secs_f64();
        println!(
            "{scenario:>6}: {frames:4} frames in {secs:.1} s ({:.1} fps), busy {:.1} ms/s (≈ {:.1} % of a core)",
            frames as f64 / secs,
            busy.as_secs_f64() * 1e3 / secs,
            busy.as_secs_f64() * 100.0 / secs
        );
    }
}
