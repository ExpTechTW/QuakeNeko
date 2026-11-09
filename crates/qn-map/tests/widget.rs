//! The widget's interaction, through egui's real input handling (no GPU needed:
//! paint callbacks are only recorded): drag pan, wheel and pinch zoom about the
//! cursor, double-click zoom, clicks and hovers on stations and on the map,
//! `fit_bounds` and `fly_to`.

use std::sync::Arc;

use egui::{
    Color32, Event, Modifiers, MouseWheelUnit, PointerButton, Pos2, RawInput, Rect, pos2, vec2,
};
use qn_map::camera::{Camera, merc_x, merc_y};
use qn_map::{
    Bounds, DirLoader, MapConfig, MapEvent, MapOverlays, MapState, MapView, StationMarker,
};

const W: f32 = 800.0;
const H: f32 = 600.0;

struct Harness {
    ctx: egui::Context,
    view: MapView,
    state: MapState,
    overlays: MapOverlays,
    time: f64,
}

impl Harness {
    fn new() -> Self {
        let fixtures = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");
        let mut state = MapState::default();
        state.jump_to(23.7, 121.0, 7.0);
        Self {
            ctx: egui::Context::default(),
            view: MapView::new(
                "test",
                MapConfig {
                    loader: Some(Arc::new(DirLoader::new(fixtures))),
                    ..MapConfig::default()
                },
            ),
            state,
            overlays: MapOverlays::default(),
            time: 0.0,
        }
    }

    /// One frame with `events`, advancing time by `dt` seconds.
    fn frame(&mut self, events: Vec<Event>, dt: f64) -> Vec<MapEvent> {
        self.time += dt;
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(W, H))),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let mut out = Vec::new();
        let (view, state, overlays) = (&mut self.view, &mut self.state, &self.overlays);
        let mut full = self.ctx.run_ui(input, |ui| {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ui, |ui| {
                    out = view.show(ui, state, overlays).events;
                });
        });
        full.textures_delta.clear();
        out
    }

    fn camera(&self) -> Camera {
        Camera::new(
            self.state.center[1],
            self.state.center[0],
            self.state.zoom,
            f64::from(W),
            f64::from(H),
        )
    }

    fn click(&mut self, p: Pos2) -> Vec<MapEvent> {
        self.frame(vec![Event::PointerMoved(p)], 0.016);
        self.frame(vec![press(p, true)], 0.016);
        self.frame(vec![press(p, false)], 0.016)
    }
}

fn press(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

#[test]
fn dragging_pans_the_map_under_the_pointer() {
    let mut h = Harness::new();
    h.frame(vec![], 0.016);
    let start = pos2(300.0, 300.0);
    let grabbed = h.camera().screen_to_lonlat(300.0, 300.0);
    h.frame(vec![Event::PointerMoved(start), press(start, true)], 0.016);
    let mut changed = false;
    for i in 1..=10 {
        let p = start + vec2(i as f32 * 10.0, i as f32 * 5.0);
        let ev = h.frame(vec![Event::PointerMoved(p)], 0.016);
        changed |= ev.iter().any(|e| matches!(e, MapEvent::ViewChanged { .. }));
    }
    let end = start + vec2(100.0, 50.0);
    h.frame(vec![press(end, false)], 0.016);
    assert!(changed, "a drag reports ViewChanged");
    // The point grabbed is now under the pointer (egui starts the drag after a few px).
    let (lon, lat) = h
        .camera()
        .screen_to_lonlat(f64::from(end.x), f64::from(end.y));
    assert!(
        (lon - grabbed.0).abs() < 0.05 && (lat - grabbed.1).abs() < 0.05,
        "{lon},{lat} vs {grabbed:?}"
    );
}

#[test]
fn the_wheel_zooms_about_the_cursor() {
    let mut h = Harness::new();
    h.frame(vec![], 0.016);
    let p = pos2(200.0, 150.0);
    let before = h.camera().screen_to_merc(200.0, 150.0);
    let z0 = h.state.zoom;
    let ev = h.frame(
        vec![
            Event::PointerMoved(p),
            Event::MouseWheel {
                unit: MouseWheelUnit::Line,
                delta: vec2(0.0, 3.0),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
                modifiers: Modifiers::NONE,
            },
        ],
        0.016,
    );
    assert!(h.state.zoom > z0, "wheel up zooms in");
    assert!(
        ev.iter()
            .any(|e| matches!(e, MapEvent::ViewChanged { zoom, .. } if *zoom > z0))
    );
    let after = h.camera().screen_to_merc(200.0, 150.0);
    assert!((before.0 - after.0).abs() < 1e-9 && (before.1 - after.1).abs() < 1e-9);
    // A pinch zooms out about the cursor too.
    let z1 = h.state.zoom;
    h.frame(vec![Event::PointerMoved(p), Event::Zoom(0.5)], 0.016);
    assert!(
        (h.state.zoom - (z1 - 1.0)).abs() < 1e-6,
        "{} vs {}",
        h.state.zoom,
        z1 - 1.0
    );
}

#[test]
fn a_click_on_the_map_reports_where() {
    let mut h = Harness::new();
    h.frame(vec![], 0.016);
    let p = pos2(500.0, 220.0);
    let (lon, lat) = h.camera().screen_to_lonlat(500.0, 220.0);
    let ev = h.click(p);
    let hit = ev.iter().find_map(|e| match e {
        MapEvent::MapClicked { lat, lon } => Some((*lat, *lon)),
        _ => None,
    });
    let (clat, clon) = hit.expect("MapClicked");
    assert!((clat - lat).abs() < 1e-9 && (clon - lon).abs() < 1e-9);
}

#[test]
fn stations_are_hovered_and_clicked() {
    let mut h = Harness::new();
    h.overlays.stations = vec![
        StationMarker::new("TW.A", 24.0, 121.5, Color32::RED),
        StationMarker::new("TW.B", 23.0, 120.5, Color32::GREEN),
    ];
    h.frame(vec![], 0.016);
    let cam = h.camera();
    let (x, y) = cam.lonlat_to_screen(120.5, 23.0);
    let p = pos2(x as f32 + 2.0, y as f32 + 1.0);
    let ev = h.frame(vec![Event::PointerMoved(p)], 0.016);
    assert!(ev.contains(&MapEvent::StationHovered {
        index: 1,
        id: "TW.B".into()
    }));
    let ev = h.click(p);
    assert!(ev.contains(&MapEvent::StationClicked {
        index: 1,
        id: "TW.B".into()
    }));
    assert!(!ev.iter().any(|e| matches!(e, MapEvent::MapClicked { .. })));
    // Away from both: no hover.
    let ev = h.frame(vec![Event::PointerMoved(pos2(5.0, 5.0))], 0.016);
    assert!(
        !ev.iter()
            .any(|e| matches!(e, MapEvent::StationHovered { .. }))
    );
}

#[test]
fn a_double_click_flies_one_zoom_in() {
    let mut h = Harness::new();
    h.frame(vec![], 0.016);
    let z0 = h.state.zoom;
    let p = pos2(400.0, 300.0);
    h.frame(vec![Event::PointerMoved(p)], 0.016);
    for _ in 0..2 {
        h.frame(vec![press(p, true)], 0.016);
        h.frame(vec![press(p, false)], 0.016);
    }
    assert!(h.state.is_animating(), "the zoom is animated");
    for _ in 0..40 {
        h.frame(vec![], 0.016);
    }
    assert!(!h.state.is_animating());
    assert!((h.state.zoom - (z0 + 1.0)).abs() < 1e-6, "{}", h.state.zoom);
}

#[test]
fn fit_bounds_and_fly_to_move_the_camera() {
    let mut h = Harness::new();
    h.frame(vec![], 0.016);
    h.state.fit_bounds(Bounds::TAIWAN, 20.0, 12.0, 0.0);
    h.frame(vec![], 0.016);
    let cam = h.camera();
    for (lon, lat) in [(118.15, 21.87), (122.05, 25.32)] {
        let (x, y) = cam.to_screen(merc_x(lon), merc_y(lat));
        assert!((19.0..=f64::from(W) - 19.0).contains(&x), "{x}");
        assert!((19.0..=f64::from(H) - 19.0).contains(&y), "{y}");
    }
    h.state.fly_to(25.04, 121.51, 12.0, 0.5);
    h.frame(vec![], 0.016);
    assert!(h.state.is_animating());
    for _ in 0..60 {
        h.frame(vec![], 0.016);
    }
    assert!((h.state.center[0] - 25.04).abs() < 1e-9 && (h.state.center[1] - 121.51).abs() < 1e-9);
    assert_eq!(h.state.zoom, 12.0);
}

#[test]
fn a_still_map_asks_for_no_frames() {
    let mut h = Harness::new();
    // Let the fixtures load, then nothing should keep the map repainting.
    for _ in 0..200 {
        h.frame(vec![], 0.016);
        if !h.view.is_loading() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(!h.view.is_loading());
    h.frame(vec![], 0.016);
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(W, H))),
        time: Some(h.time + 0.016),
        ..Default::default()
    };
    let (view, state, overlays) = (&mut h.view, &mut h.state, &h.overlays);
    let mut out = h.ctx.run_ui(input, |ui| {
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                view.show(ui, state, overlays);
            });
    });
    out.textures_delta.clear();
    let delay = out
        .viewport_output
        .get(&egui::ViewportId::ROOT)
        .map(|v| v.repaint_delay)
        .expect("root viewport");
    assert!(delay > std::time::Duration::from_secs(60), "{delay:?}");
}
