//! Frame-time benchmark of the qn-map widget, off-screen on the committed
//! fixtures (no network, no window).
//!
//! ```text
//! cargo run -p qn-map --example map_bench --release
//! ```
//!
//! Prints per-tile decode times, then for each scene the average time of a
//! frame while panning (egui + the map's `show`, egui-wgpu `prepare`, and the
//! GPU finishing the frame), and the GPU memory the tiles take.

use std::sync::Arc;
use std::time::Instant;

use qn_map::offscreen::Offscreen;
use qn_map::store::TileData;
use qn_map::{DirLoader, MapConfig, MapOverlays, MapState, MapTheme, MapView, Source, TileId};

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");

fn decode_times() {
    let tiles = [
        (Source::Basemap, TileId::new(7, 106, 55)),
        (Source::Basemap, TileId::new(9, 428, 219)),
        (Source::Terrain, TileId::new(7, 107, 55)),
        (Source::Streets, TileId::new(13, 6861, 3507)),
        (Source::Streets, TileId::new(13, 6863, 3533)),
    ];
    for (source, id) in tiles {
        let path = qn_map::fetch::tile_path(std::path::Path::new(FIXTURES), source, id);
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let runs = 5;
        let t = Instant::now();
        let mut gpu = 0;
        for _ in 0..runs {
            if let Some(d) = TileData::decode(source, id, &bytes) {
                gpu = d.gpu_bytes;
            }
        }
        println!(
            "decode {source:?} {}/{}/{}: {:.1} ms ({} KB in, {:.2} MB on the GPU)",
            id.z,
            id.x,
            id.y,
            t.elapsed().as_secs_f64() * 1000.0 / f64::from(runs),
            bytes.len() / 1024,
            gpu as f64 / 1e6
        );
    }
}

fn scene(name: &str, size: [u32; 2], mut state: MapState, overlays: MapOverlays) {
    let Some(mut off) = Offscreen::new(size[0], size[1]) else {
        println!("no GPU adapter");
        return;
    };
    let ctx = egui::Context::default();
    let mut view = MapView::new(
        name,
        MapConfig {
            loader: Some(Arc::new(DirLoader::new(FIXTURES))),
            ..MapConfig::default()
        },
    );
    let frame = |off: &mut Offscreen, view: &mut MapView, state: &mut MapState, t: f64| {
        off.draw(&ctx, 2.0, t, |ui| {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ui, |ui| {
                    view.show(ui, state, &overlays);
                });
        });
    };
    let mut t = 0.0;
    for _ in 0..500 {
        t += 1.0 / 60.0;
        frame(&mut off, &mut view, &mut state, t);
        if !view.is_loading() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    frame(&mut off, &mut view, &mut state, t);
    // Pan a few pixels a frame, as a drag does, within the loaded tiles.
    let n = 120;
    let start = Instant::now();
    for i in 0..n {
        t += 1.0 / 60.0;
        let dz = if i % 2 == 0 { 1e-4 } else { -1e-4 };
        state.center[1] += dz;
        frame(&mut off, &mut view, &mut state, t);
    }
    let ms = start.elapsed().as_secs_f64() * 1000.0 / f64::from(n);
    let r = view.render_stats();
    println!(
        "{name} {}x{} @2x: {ms:.2} ms/frame; {} draws; GPU {} vector tiles {:.1} MB, {} DEM {:.1} MB",
        size[0],
        size[1],
        r.draws,
        r.vector_tiles,
        r.vector_bytes as f64 / 1e6,
        r.dem_tiles,
        r.dem_bytes as f64 / 1e6
    );
}

fn main() {
    decode_times();
    let taiwan = MapState {
        center: [23.7, 121.0],
        zoom: 7.0,
        theme: MapTheme::Dark,
        ..MapState::default()
    };
    scene(
        "taiwan-z7",
        [640, 800],
        taiwan.clone(),
        MapOverlays::default(),
    );
    scene(
        "taiwan-z7-terrain",
        [640, 800],
        MapState {
            terrain: true,
            ..taiwan
        },
        MapOverlays::default(),
    );
    let n = 8192.0;
    let lon = 6861.5 / n * 360.0 - 180.0;
    let lat = (std::f64::consts::PI * (1.0 - 2.0 * 3507.5 / n))
        .sinh()
        .atan()
        .to_degrees();
    scene(
        "streets-taipei-z13",
        [512, 512],
        MapState {
            center: [lat, lon],
            zoom: 13.0,
            streets: true,
            theme: MapTheme::Dark,
            ..MapState::default()
        },
        MapOverlays::default(),
    );
}
