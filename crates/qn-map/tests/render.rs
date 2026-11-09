//! Golden off-screen renders of the whole widget (GPU layer, labels, overlays)
//! through the real egui-wgpu renderer, on the committed fixture tiles:
//! Taiwan at z7 dark, light and with terrain; the street map at z13 over
//! Taipei and Hualien; seismic overlays.
//!
//! Each frame is written to `$QN_MAP_SHOTS` (or the target's temp dir) and
//! compared with `tests/fixtures/golden/render/<name>.png`: a pixel differs
//! past 24 in a channel, at most 0.5 % may. `UPDATE_GOLDEN=1` rewrites them.
//! The comparison runs on macOS only (fonts and GPU as the goldens were made),
//! and not at all with `QN_MAP_SKIP_GOLDEN` set or without a GPU adapter.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use egui::Color32;
use qn_map::offscreen::{self, Offscreen};
use qn_map::{
    CatalogEvent, DirLoader, Epicenter, ErrorEllipse, GreatCircle, MapConfig, MapOverlays,
    MapState, MapTheme, MapView, StationMarker, Wavefront,
};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn shots_dir() -> PathBuf {
    std::env::var_os("QN_MAP_SHOTS")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("qn-map-shots"))
}

/// egui's fonts plus a CJK system font, as the app installs them.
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

struct Scene {
    name: &'static str,
    size: [u32; 2],
    state: MapState,
    overlays: MapOverlays,
    dark_ui: bool,
}

/// Renders `scene` until its tiles settle; returns the pixels.
fn render(scene: &Scene) -> Option<Vec<u8>> {
    let mut off = Offscreen::new(scene.size[0], scene.size[1])?;
    let ctx = egui::Context::default();
    ctx.set_fonts(fonts());
    ctx.set_visuals(if scene.dark_ui {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    });
    let mut view = MapView::new(
        scene.name,
        MapConfig {
            loader: Some(Arc::new(DirLoader::new(fixtures()))),
            ..MapConfig::default()
        },
    );
    let mut state = scene.state.clone();
    let t0 = Instant::now();
    let mut settled_frames = 0;
    let mut frame = 0;
    loop {
        frame += 1;
        let rgba = off.frame(&ctx, 1.0, f64::from(frame) / 60.0, |ui| {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ui, |ui| {
                    view.show(ui, &mut state, &scene.overlays);
                });
        });
        if view.is_loading() {
            settled_frames = 0;
            assert!(
                t0.elapsed().as_secs() < 60,
                "{}: tiles never settled",
                scene.name
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
            continue;
        }
        settled_frames += 1;
        if settled_frames >= 2 {
            let stats = view.render_stats();
            eprintln!(
                "{}: {frame} frames, {} vector tiles ({:.1} MB), {} DEM ({:.1} MB), {} draws",
                scene.name,
                stats.vector_tiles,
                stats.vector_bytes as f64 / 1e6,
                stats.dem_tiles,
                stats.dem_bytes as f64 / 1e6,
                stats.draws
            );
            return Some(rgba);
        }
    }
}

fn check(scene: &Scene) {
    let Some(rgba) = render(scene) else {
        eprintln!("no GPU adapter: {} not rendered", scene.name);
        return;
    };
    let [w, h] = scene.size;
    let shot = shots_dir().join(format!("{}.png", scene.name));
    offscreen::save_png(&shot, w, h, &rgba).expect("write the shot");
    let golden = fixtures().join(format!("golden/render/{}.png", scene.name));
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        offscreen::save_png(&golden, w, h, &rgba).expect("write the golden");
        return;
    }
    if !cfg!(target_os = "macos") || std::env::var_os("QN_MAP_SKIP_GOLDEN").is_some() {
        return;
    }
    let (expected, ew, eh) = offscreen::load_png(&golden).unwrap_or_else(|e| {
        panic!(
            "no golden {} ({e}): run with UPDATE_GOLDEN=1",
            golden.display()
        )
    });
    assert_eq!((ew, eh), (w, h), "{}: size", scene.name);
    let share = offscreen::differing_share(&expected, &rgba, 24);
    assert!(
        share <= 0.005,
        "{}: {:.3}% of pixels differ from the golden; this frame is at {}",
        scene.name,
        share * 100.0,
        shot.display()
    );
}

fn taiwan(theme: MapTheme) -> MapState {
    MapState {
        center: [23.7, 121.0],
        zoom: 7.0,
        theme,
        ..MapState::default()
    }
}

/// The centre of tile 13/x/y, so a 512 px view covers exactly that tile.
fn tile_centre(x: u32, y: u32) -> [f64; 2] {
    let n = 8192.0;
    let lon = (f64::from(x) + 0.5) / n * 360.0 - 180.0;
    let lat = (std::f64::consts::PI * (1.0 - 2.0 * (f64::from(y) + 0.5) / n))
        .sinh()
        .atan()
        .to_degrees();
    [lat, lon]
}

#[test]
fn taiwan_z7_dark() {
    check(&Scene {
        name: "taiwan-z7-dark",
        size: [640, 800],
        state: taiwan(MapTheme::Dark),
        overlays: MapOverlays::default(),
        dark_ui: true,
    });
}

#[test]
fn taiwan_z7_light() {
    check(&Scene {
        name: "taiwan-z7-light",
        size: [640, 800],
        state: taiwan(MapTheme::Auto),
        overlays: MapOverlays::default(),
        dark_ui: false,
    });
}

#[test]
fn taiwan_z7_terrain() {
    check(&Scene {
        name: "taiwan-z7-terrain",
        size: [640, 800],
        state: MapState {
            terrain: true,
            ..taiwan(MapTheme::Dark)
        },
        overlays: MapOverlays::default(),
        dark_ui: true,
    });
}

#[test]
fn streets_taipei_z13() {
    check(&Scene {
        name: "streets-taipei-z13",
        size: [512, 512],
        state: MapState {
            center: tile_centre(6861, 3507),
            zoom: 13.0,
            streets: true,
            terrain: true,
            theme: MapTheme::Dark,
            ..MapState::default()
        },
        overlays: MapOverlays::default(),
        dark_ui: true,
    });
}

#[test]
fn streets_hualien_z13_light() {
    check(&Scene {
        name: "streets-hualien-z13-light",
        size: [512, 512],
        state: MapState {
            center: tile_centre(6863, 3533),
            zoom: 13.0,
            streets: true,
            theme: MapTheme::Light,
            ..MapState::default()
        },
        overlays: MapOverlays::default(),
        dark_ui: false,
    });
}

#[test]
fn towns_z10() {
    // Township names (zoom ≥ 8.5) over the overzoomed z9 basemap.
    check(&Scene {
        name: "towns-z10",
        size: [400, 400],
        state: MapState {
            center: [24.85, 121.30],
            zoom: 10.0,
            theme: MapTheme::Dark,
            ..MapState::default()
        },
        overlays: MapOverlays::default(),
        dark_ui: true,
    });
}

/// Stations, a located epicentre with its ERH, paths, wavefronts and a catalogue.
pub fn sample_overlays() -> MapOverlays {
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
    let residual = |r: f64| {
        let t = r.clamp(-1.0, 1.0) as f32;
        if t < 0.0 {
            Color32::from_rgb(0xD8, 0xD8, 0xD8)
                .lerp_to_gamma(Color32::from_rgb(0x3B, 0x7D, 0xDD), -t)
        } else {
            Color32::from_rgb(0xD8, 0xD8, 0xD8)
                .lerp_to_gamma(Color32::from_rgb(0xE0, 0x3C, 0x31), t)
        }
    };
    let mut o = MapOverlays::default();
    for (i, (id, lat, lon, r)) in stations.iter().enumerate() {
        let mut s = StationMarker::new(*id, *lat, *lon, residual(*r));
        s.selected = i == 1;
        s.tooltip = Some(format!("{id} {r:+.2} s"));
        o.stations.push(s);
        o.paths.push(GreatCircle {
            from: epi,
            to: (*lat, *lon),
            color: Color32::from_rgba_unmultiplied(0xE0, 0x3C, 0x31, 200),
            width: 1.5,
        });
    }
    o.stations.push(StationMarker::new(
        "TW.IDLE",
        22.6,
        121.0,
        Color32::from_gray(120),
    ));
    let mut e = Epicenter::new(epi.0, epi.1);
    e.error = Some(ErrorEllipse {
        semi_major_km: 18.0,
        semi_minor_km: 9.0,
        azimuth_deg: 30.0,
    });
    e.label = Some("ML 5.6".into());
    o.epicenter = Some(e);
    let origin = 1_700_000_000.0;
    o.wavefront = Some(Wavefront::new(epi.0, epi.1, 15.0, origin));
    o.now = Some(origin + 18.0);
    for (lat, lon, m) in [
        (24.6, 122.3, 4.8),
        (22.4, 121.4, 3.1),
        (23.2, 120.1, 2.0),
        (25.3, 122.6, 5.9),
    ] {
        o.catalog.push(CatalogEvent {
            lat,
            lon,
            magnitude: Some(m),
            stroke: Color32::from_rgb(0x8a, 0xb4, 0xf8),
            fill: Color32::from_rgba_unmultiplied(0x8a, 0xb4, 0xf8, 40),
        });
    }
    o
}

#[test]
fn overlays_z7() {
    check(&Scene {
        name: "overlays-z7",
        size: [640, 800],
        state: taiwan(MapTheme::Dark),
        overlays: sample_overlays(),
        dark_ui: true,
    });
}
