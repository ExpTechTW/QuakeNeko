//! Made-up simulations on the real coast, and what every page must keep.
//!
//! The water is not solved here: arrivals come from the shortest way at the
//! long-wave speed over a made-up depth, heights from a falling-off with
//! distance. That is enough to look at the picture; it says nothing about waves.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::path::PathBuf;

use tiny_skia::Pixmap;

use super::canvas::{Placed, inside};
use super::view::{View, fault_corners, near};
use super::*;
use crate::basemap::Basemap;
use crate::render::rects_overlap;

pub(super) fn fonts() -> Fonts {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts");
    let read =
        |name: &str| std::fs::read(dir.join(name)).unwrap_or_else(|e| panic!("read {name}: {e}"));
    Fonts::with_weights(
        vec![read("NotoSansCJKtc-Regular-subset.otf")],
        vec![
            read("mplus-2p-bold.ttf"),
            read("NotoSansTC-Black-subset.ttf"),
        ],
    )
    .expect("parse the fonts")
}

// =============================================================================
// A made-up sea
// =============================================================================

struct Sea {
    area: Bounds,
    per_degree: u32,
    parent: Option<usize>,
    nx: usize,
    ny: usize,
    depth: Vec<f32>,
    uplift: Vec<f32>,
    initial: Vec<f32>,
    max_eta: Vec<f32>,
    arrival: Vec<f32>,
    speed: Vec<f32>,
}

impl Sea {
    /// Land from the basemap; the sea falls off to 5 km within some 250 km of the
    /// coast.
    fn new(area: Bounds, per_degree: u32, parent: Option<usize>) -> Self {
        let n = f64::from(per_degree);
        let nx = ((area.east - area.west) * n).round() as usize;
        let ny = ((area.north - area.south) * n).round() as usize;
        let mut sea = Self {
            area,
            per_degree,
            parent,
            nx,
            ny,
            depth: vec![0.0; nx * ny],
            uplift: vec![0.0; nx * ny],
            initial: vec![0.0; nx * ny],
            max_eta: vec![f32::NEG_INFINITY; nx * ny],
            arrival: vec![f32::NAN; nx * ny],
            speed: vec![f32::NAN; nx * ny],
        };
        let size = 1600.0;
        let view = View::fit(&area, size, (size / area.aspect() as f32).ceil(), 0.0);
        let pal = Palette::new(Theme::Dark);
        let fonts = fonts();
        let look = Look {
            pal: &pal,
            fonts: &fonts,
            theme: Theme::Dark,
        };
        let mut c = Canvas::new(look, view.w, view.h);
        view::draw_land(&mut c, Basemap::embedded().expect("the basemap"), &view);
        let mask = c.raster(tiny_skia::Color::BLACK).expect("a mask");
        let land: Vec<bool> = (0..nx * ny)
            .map(|k| {
                let (lon, lat) = sea.place(k);
                let (x, y) = view.px(lon, lat);
                mask.pixel(x as u32, y as u32).is_some_and(|p| p.red() > 20)
            })
            .collect();
        let far = sea.spread(&land, |_| 1.0, |_| true);
        for k in 0..nx * ny {
            let (lon, lat) = sea.place(k);
            sea.depth[k] = if land[k] {
                -200.0
            } else {
                let km = far[k];
                let rough = 1.0
                    + 0.18 * (lon * 1.9).sin() * (lat * 2.3).cos()
                    + 0.10 * (lon * 5.3 + lat * 3.1).sin();
                ((5000.0 * (1.0 - (-km / 160.0).exp()) + 8.0) * rough) as f32
            };
        }
        sea
    }

    fn place(&self, k: usize) -> (f64, f64) {
        let n = f64::from(self.per_degree);
        (
            self.area.west + ((k % self.nx) as f64 + 0.5) / n,
            self.area.south + ((k / self.nx) as f64 + 0.5) / n,
        )
    }

    /// Least cost of a way from `from` to every cell: kilometres times
    /// `cost(cell)`, over the cells that are `open`.
    fn spread(
        &self,
        from: &[bool],
        cost: impl Fn(usize) -> f64,
        open: impl Fn(usize) -> bool,
    ) -> Vec<f64> {
        let mut best = vec![f64::INFINITY; from.len()];
        let mut queue = BinaryHeap::new();
        let key = |v: f64| (v * 1e6) as u64;
        for (k, _) in from.iter().enumerate().filter(|(_, f)| **f) {
            best[k] = 0.0;
            queue.push(Reverse((0u64, k)));
        }
        let cell = 111.195 / f64::from(self.per_degree);
        while let Some(Reverse((v, k))) = queue.pop() {
            if v > key(best[k]) {
                continue;
            }
            let (i, j) = ((k % self.nx) as i64, (k / self.nx) as i64);
            let wide = cell * self.place(k).1.to_radians().cos();
            // Eight neighbours and the knight's moves: rounder fronts.
            for (di, dj) in [
                (1i64, 0i64),
                (-1, 0),
                (0, 1),
                (0, -1),
                (1, 1),
                (1, -1),
                (-1, 1),
                (-1, -1),
                (2, 1),
                (1, 2),
                (-2, 1),
                (-1, 2),
                (2, -1),
                (1, -2),
                (-2, -1),
                (-1, -2),
            ] {
                let (ii, jj) = (i + di, j + dj);
                if ii < 0 || jj < 0 || ii >= self.nx as i64 || jj >= self.ny as i64 {
                    continue;
                }
                let n = jj as usize * self.nx + ii as usize;
                if !open(n) {
                    continue;
                }
                let d = (di as f64 * wide).hypot(dj as f64 * cell);
                let to = best[k] + d * 0.5 * (cost(k) + cost(n));
                if to < best[n] {
                    best[n] = to;
                    queue.push(Reverse((key(to), n)));
                }
            }
        }
        best
    }

    /// The sea floor of the faults, the first wave and its height. `height` is
    /// that of the crest above the source.
    fn shake(&mut self, faults: &[TsunamiFaultInput], height: f64, duration_s: f64) {
        for f in faults {
            let c = fault_corners(f);
            let (sin, cos) = f.strike.to_radians().sin_cos();
            let across = f.width_km * f.dip.to_radians().cos();
            for k in 0..self.depth.len() {
                let (lon, lat) = self.place(k);
                let east = (near(lon, c[0].0) - c[0].0) * 111.195 * lat.to_radians().cos();
                let north = (lat - c[0].1) * 111.195;
                let along = east * sin + north * cos;
                let deep = east * cos - north * sin;
                let ends = |v: f64| 0.5 * (1.0 + (v / (f.width_km * 0.2)).tanh());
                let taper = ends(along) * ends(f.length_km - along);
                let bump = |at: f64, size: f64| (-((deep - at) / size).powi(2)).exp();
                let up = bump(across * 0.35, across * 0.45) * 0.52
                    - bump(across * 1.25, across * 0.5) * 0.2;
                self.uplift[k] += (f.slip_m * f.rake.to_radians().sin() * up * taper) as f32;
            }
        }
        for k in 0..self.depth.len() {
            if self.depth[k] > 0.0 {
                self.initial[k] = self.uplift[k] * 0.93;
            }
        }
        let most = self.initial.iter().fold(0.0f32, |a, v| a.max(v.abs()));
        let from: Vec<bool> = self.initial.iter().map(|v| v.abs() > most * 0.3).collect();
        let speed = |k: usize| (9.81 * f64::from(self.depth[k]).max(10.0)).sqrt() / 1000.0;
        let time = self.spread(&from, |k| 1.0 / speed(k), |k| self.depth[k] > 0.0);
        let strike = faults.first().map_or(0.0, |f| f.strike);
        let middle = faults
            .first()
            .map(fault_corners)
            .map(|c| ((c[0].0 + c[2].0) * 0.5, (c[0].1 + c[2].1) * 0.5));
        for k in 0..self.depth.len() {
            if self.depth[k] <= 0.0 || time[k] > duration_s {
                continue;
            }
            self.arrival[k] = time[k] as f32;
            let (lon, lat) = self.place(k);
            let (lon0, lat0) = middle.unwrap_or((lon, lat));
            let azimuth = qn_core::geo::azimuth_deg(lat0, near(lon0, 0.0), lat, near(lon, 0.0));
            let km = qn_core::geo::distance_km(lat0, near(lon0, 0.0), lat, near(lon, 0.0));
            // The beams go off at right angles to the strike.
            let beam = (azimuth - strike).to_radians().sin().powi(2);
            let rays = 1.0
                + 0.35 * (azimuth.to_radians() * 13.0).sin()
                + 0.2 * (azimuth.to_radians() * 29.0 + km * 0.004).sin();
            let spread = (120.0 / (km + 120.0)).powf(0.62);
            let shoal = (4000.0 / f64::from(self.depth[k]).max(20.0)).powf(0.25);
            let h = height * (0.22 + 0.78 * beam) * rays * spread * shoal;
            self.max_eta[k] = h.max(f64::from(self.initial[k])) as f32;
            self.speed[k] =
                (h * (9.81 / f64::from(self.depth[k]).max(10.0)).sqrt()).min(15.0) as f32;
        }
    }

    fn at(&self, lon: f64, lat: f64) -> Option<usize> {
        let n = f64::from(self.per_degree);
        let i = ((near(lon, self.area.middle()) - self.area.west) * n).floor();
        let j = ((lat - self.area.south) * n).floor();
        (i >= 0.0 && j >= 0.0 && i < self.nx as f64 && j < self.ny as f64)
            .then_some(j as usize * self.nx + i as usize)
    }

    fn input(&self) -> TsunamiGridInput<'_> {
        TsunamiGridInput {
            west: self.area.west,
            east: self.area.east,
            south: self.area.south,
            north: self.area.north,
            nx: self.nx,
            ny: self.ny,
            cells_per_degree: self.per_degree,
            parent: self.parent,
            depth_source: "GEBCO 2026",
            depth_source_per_degree: 240,
            depth_wanted_per_degree: 240,
            depth_problem: "",
            depth: &self.depth,
            uplift: &self.uplift,
            initial: &self.initial,
            max_eta: &self.max_eta,
            arrival_s: &self.arrival,
            max_speed: &self.speed,
        }
    }
}

struct Record {
    name: String,
    id: String,
    lon: f64,
    lat: f64,
    eta: Vec<f32>,
    arrival_s: Option<f64>,
    peak: (f64, f64),
    low: f64,
    depth: f64,
    cell_km: f64,
}

struct Scenario {
    name: Option<&'static str>,
    event: (f64, f64, Option<f64>, f64),
    time: Option<f64>,
    faults: Vec<TsunamiFaultInput>,
    seas: Vec<Sea>,
    records: Vec<Record>,
    zones: Vec<(String, &'static str, f64, f64)>,
    duration_s: f64,
    given: bool,
    linear: bool,
    cautions: Vec<(&'static str, Vec<f64>)>,
}

/// Every parameter `qn-tsunami` lists, with a value where one is needed.
fn parameters(given: bool, linear: bool, grids: usize) -> Vec<TsunamiParameterInput<'static>> {
    use TsunamiGiver::*;
    use TsunamiGroup as G;
    use TsunamiProvenance as P;
    use TsunamiValue::*;
    let mut out = Vec::new();
    let mut add = |group, key, value, unit, decimals, from: (P, &'static str)| {
        out.push(TsunamiParameterInput {
            group,
            key,
            value,
            unit,
            decimals,
            provenance: from.0,
            method: from.1,
        });
    };
    let g = |a: (P, &'static str), b: (P, &'static str)| if given { a } else { b };
    let event = |v: TsunamiValue<'static>| if given { v } else { None };
    let e = (P::Entered, "");
    let blank = (P::Missing, "not_given");
    add(
        G::Event,
        "name",
        event(Text("2011-03-11 東北地方太平洋近海地震")),
        "",
        0,
        g(e, blank),
    );
    add(
        G::Event,
        "time",
        event(Time(1_299_822_383.0)),
        "",
        0,
        g((P::Event(Hypocentre), ""), blank),
    );
    add(
        G::Event,
        "lat",
        Number(38.103),
        "°",
        3,
        g((P::Event(Hypocentre), ""), e),
    );
    add(
        G::Event,
        "lon",
        Number(142.861),
        "°",
        3,
        g((P::Event(Hypocentre), ""), e),
    );
    add(
        G::Event,
        "depth_km",
        Number(if given { 24.0 } else { 20.0 }),
        "km",
        1,
        g((P::Event(HeldDepth), ""), (P::Assumed, "shallow")),
    );
    add(
        G::Event,
        "mw",
        Number(9.0),
        "",
        2,
        g((P::Event(WPhase), ""), e),
    );
    add(
        G::Event,
        "mag_type",
        event(Text("Mww")),
        "",
        0,
        g((P::Event(Magnitude), ""), blank),
    );
    add(
        G::Event,
        "m0",
        Number(3.981e22),
        "N·m",
        2,
        (P::Derived, "mw_to_m0"),
    );
    let slab = (P::Derived, "slab");
    add(G::Fault, "slab", Text("kur"), "", 0, slab);
    add(G::Fault, "slab_depth_km", Number(18.4), "km", 1, slab);
    add(G::Fault, "slab_strike", Number(198.0), "°", 0, slab);
    add(G::Fault, "slab_dip", Number(11.0), "°", 0, slab);
    add(
        G::Fault,
        "setting",
        Word("interface"),
        "",
        0,
        (P::Derived, "slab_compare"),
    );
    add(
        G::Fault,
        "plane",
        Word(if given { "given" } else { "assumed" }),
        "",
        0,
        g(
            (P::Derived, "plane_near_slab"),
            (P::Assumed, "plane_assumed"),
        ),
    );
    let mechanism = |m: &'static str| g((P::Event(WPhase), ""), (P::Assumed, m));
    add(
        G::Fault,
        "strike",
        Number(203.0),
        "°",
        0,
        mechanism("no_hint"),
    );
    add(
        G::Fault,
        "dip",
        Number(12.0),
        "°",
        0,
        mechanism("jma_database"),
    );
    add(
        G::Fault,
        "rake",
        Number(88.0),
        "°",
        0,
        mechanism("jma_database"),
    );
    for (key, v) in [
        ("other_strike", 25.0),
        ("other_dip", 78.0),
        ("other_rake", 90.0),
    ] {
        add(
            G::Fault,
            key,
            Number(v),
            "°",
            0,
            (P::Derived, "auxiliary_plane"),
        );
    }
    add(
        G::Fault,
        "reference",
        Word("centre"),
        "",
        0,
        (P::Assumed, "hypocentre_centre"),
    );
    add(
        G::Fault,
        "depth_datum",
        Word("sea_floor"),
        "",
        0,
        (P::Default, "sea_floor_datum"),
    );
    add(
        G::Fault,
        "scaling",
        Word("strasser_interface"),
        "",
        0,
        (P::Default, "scaling_interface"),
    );
    add(
        G::Fault,
        "rigidity_gpa",
        Number(40.0),
        "GPa",
        0,
        (P::Default, "rigidity_interface"),
    );
    add(
        G::Fault,
        "length_km",
        Number(450.0),
        "km",
        1,
        g(e, (P::Derived, "relation")),
    );
    add(
        G::Fault,
        "width_km",
        Number(200.0),
        "km",
        1,
        (P::Derived, "relation"),
    );
    add(
        G::Fault,
        "area_km2",
        Number(90_000.0),
        "km²",
        0,
        (P::Derived, "product"),
    );
    add(
        G::Fault,
        "slip_m",
        Number(11.06),
        "m",
        2,
        (P::Derived, "moment_closure"),
    );
    add(
        G::Fault,
        "fault_mw",
        Number(9.0),
        "",
        2,
        (P::Derived, "fault_sum"),
    );
    add(
        G::Fault,
        "stress_drop_mpa",
        Number(3.12),
        "MPa",
        2,
        (P::Derived, "circular_crack"),
    );
    add(
        G::Fault,
        "centre_lat",
        Number(38.103),
        "°",
        3,
        (P::Derived, "fault_geometry"),
    );
    add(
        G::Fault,
        "centre_lon",
        Number(142.861),
        "°",
        3,
        (P::Derived, "fault_geometry"),
    );
    add(
        G::Fault,
        "centre_depth_km",
        Number(24.0),
        "km",
        1,
        (P::Derived, "fault_geometry"),
    );
    add(
        G::Fault,
        "top_depth_km",
        Number(3.2),
        "km",
        1,
        (P::Derived, "fault_geometry"),
    );
    add(
        G::Fault,
        "bottom_depth_km",
        Number(44.8),
        "km",
        1,
        (P::Derived, "fault_geometry"),
    );
    add(
        G::Fault,
        "fault_count",
        Number(1.0),
        "",
        0,
        (P::Default, "uniform"),
    );
    add(
        G::Fault,
        "slip_distribution",
        Word("uniform"),
        "",
        0,
        (P::Assumed, "uniform"),
    );
    add(
        G::Fault,
        "start_s",
        Number(0.0),
        "s",
        0,
        (P::Default, "at_once"),
    );
    add(
        G::Fault,
        "rise_s",
        Number(0.0),
        "s",
        0,
        (P::Default, "at_once"),
    );
    add(
        G::Fault,
        "rupture_velocity",
        None,
        "km/s",
        1,
        (P::Missing, "not_modelled"),
    );
    add(
        G::SeaFloor,
        "elastic_model",
        Word("okada"),
        "",
        0,
        (P::Default, "usual"),
    );
    add(
        G::SeaFloor,
        "horizontal",
        Flag(true),
        "",
        0,
        (P::Default, "usual"),
    );
    add(
        G::SeaFloor,
        "kajiura",
        Flag(true),
        "",
        0,
        (P::Default, "usual"),
    );
    add(
        G::SeaFloor,
        "bathymetry",
        None,
        "",
        0,
        (P::Missing, "after_start"),
    );
    add(
        G::SeaFloor,
        "sea_level_m",
        Number(0.0),
        "m",
        2,
        (P::Default, "mean_sea_level"),
    );
    let model = if linear { "tunami_f1" } else { "tunami_n2" };
    add(
        G::Model,
        "model",
        Word(model),
        "",
        0,
        g(e, (P::Default, "japan_tunami")),
    );
    add(
        G::Model,
        "recommended_model",
        Word("tunami_n2"),
        "",
        0,
        (P::Derived, "japan_tunami"),
    );
    add(
        G::Model,
        "equations",
        Word(if linear {
            "linear_shallow_water"
        } else {
            "nonlinear_shallow_water"
        }),
        "",
        0,
        (P::Derived, "of_model"),
    );
    add(
        G::Model,
        "inundation",
        Flag(!linear),
        "",
        0,
        (P::Derived, "of_model"),
    );
    add(
        G::Model,
        "coriolis",
        Flag(true),
        "",
        0,
        (P::Default, "of_model"),
    );
    let friction = if linear {
        (P::Unused, "not_in_model")
    } else {
        (P::Default, "usual")
    };
    add(G::Model, "manning", Number(0.025), "s/m^⅓", 3, friction);
    let least = if linear {
        (P::Default, "scheme")
    } else {
        (P::Unused, "not_in_model")
    };
    add(G::Model, "min_depth_m", Number(10.0), "m", 0, least);
    add(
        G::Model,
        "edge",
        Word("radiation"),
        "",
        0,
        (P::Default, "scheme"),
    );
    add(
        G::Grid,
        "detail",
        Word("standard"),
        "",
        0,
        (P::Default, "usual"),
    );
    let area = Area {
        west: 130.0,
        east: 160.0,
        south: 25.0,
        north: 47.0,
    };
    add(G::Grid, "area", area, "", 0, (P::Derived, "reach"));
    let coast = Area {
        west: 139.5,
        east: 143.0,
        south: 35.0,
        north: 41.0,
    };
    if grids > 1 {
        add(
            G::Grid,
            "coast",
            coast,
            "",
            0,
            (P::Derived, "nearest_coast"),
        );
    } else {
        add(G::Grid, "coast", None, "", 0, (P::Missing, "no_coast"));
    }
    for k in 0..grids {
        let (a, cell, cells) = if k == 0 {
            (area, 120.0, "900 × 660")
        } else {
            (coast, 30.0, "420 × 720")
        };
        add(G::Grid, "grid_area", a, "", 0, (P::Derived, "reach"));
        add(
            G::Grid,
            "grid_cell",
            Number(cell),
            "″",
            0,
            (P::Derived, "cell_budget"),
        );
        add(
            G::Grid,
            "grid_cells",
            Text(cells),
            "",
            0,
            (P::Derived, "total"),
        );
    }
    add(
        G::Grid,
        "cells",
        Number(896_400.0),
        "",
        0,
        (P::Derived, "total"),
    );
    add(
        G::Grid,
        "hours",
        Number(6.0),
        "h",
        1,
        g(e, (P::Derived, "crossing_time")),
    );
    add(
        G::Grid,
        "courant",
        Number(0.7),
        "",
        2,
        (P::Default, "scheme"),
    );
    add(
        G::Grid,
        "step_s",
        Number(5.0),
        "s",
        2,
        (P::Derived, "step_from_depth"),
    );
    add(
        G::Output,
        "arrival_m",
        Number(0.01),
        "m",
        2,
        (P::Default, "usual"),
    );
    add(
        G::Output,
        "gauges",
        Number(0.0),
        "",
        0,
        (P::Missing, "not_given"),
    );
    out
}

impl Scenario {
    fn solve(mut self, height: f64) -> Self {
        for sea in &mut self.seas {
            sea.shake(&self.faults, height, self.duration_s);
        }
        // Nested grids start from the arrivals of the outer one.
        for k in 1..self.seas.len() {
            let (outer, inner) = self.seas.split_at_mut(k);
            for n in 0..inner[0].depth.len() {
                let (lon, lat) = inner[0].place(n);
                let t = outer[0]
                    .at(lon, lat)
                    .map_or(f32::NAN, |o| outer[0].arrival[o]);
                if inner[0].depth[n] > 0.0 && t.is_finite() {
                    inner[0].arrival[n] = t;
                }
            }
        }
        self
    }

    /// A record at each place, moved to the nearest water.
    fn record(mut self, places: &[(&str, &str, f64, f64)]) -> Self {
        for &(name, id, lon, lat) in places {
            let Some((sea, k)) = self.seas.iter().rev().find_map(|s| {
                let (lon0, lat0) = (lon, lat);
                let mut best: Option<(f64, usize)> = None;
                for dj in -9i32..=9 {
                    for di in -9i32..=9 {
                        let step = 1.0 / f64::from(s.per_degree);
                        let (x, y) = (lon0 + f64::from(di) * step, lat0 + f64::from(dj) * step);
                        let Some(k) = s.at(x, y).filter(|&k| s.depth[k] > 0.0) else {
                            continue;
                        };
                        let d = f64::from(di * di + dj * dj);
                        if best.is_none_or(|b| d < b.0) {
                            best = Some((d, k));
                        }
                    }
                }
                best.map(|(_, k)| (s, k))
            }) else {
                continue;
            };
            let arrival = f64::from(sea.arrival[k]);
            let top = f64::from(sea.max_eta[k].max(0.0));
            let step = 15.0;
            let n = (self.duration_s / step) as usize + 1;
            let mut eta: Vec<f32> = (0..n)
                .map(|i| {
                    let t = i as f64 * step - arrival;
                    if t.is_nan() || t <= 0.0 {
                        return 0.0;
                    }
                    let period = 1500.0 + 300.0 * (lon * 3.0).sin();
                    let shape = (t / period * std::f64::consts::TAU).sin()
                        * (1.0 - (-t / 500.0).exp())
                        * (-t / 7000.0).exp()
                        + 0.25 * (t / 430.0 + lat).sin() * (-(t - 5000.0).powi(2) / 2e7).exp();
                    (top * shape) as f32
                })
                .collect();
            let most = eta.iter().fold(0.0f32, |a, v| a.max(*v));
            if most > 0.0 {
                eta.iter_mut().for_each(|v| *v *= (top as f32) / most);
            }
            let peak = eta
                .iter()
                .enumerate()
                .max_by(|a, b| a.1.total_cmp(b.1))
                .map_or(0, |p| p.0);
            self.records.push(Record {
                name: name.into(),
                id: id.into(),
                lon,
                lat,
                arrival_s: arrival.is_finite().then_some(arrival),
                peak: (f64::from(eta[peak]), peak as f64 * step),
                low: f64::from(eta.iter().fold(0.0f32, |a, v| a.min(*v))),
                eta,
                depth: f64::from(sea.depth[k]),
                cell_km: 111.2 / f64::from(sea.per_degree),
            });
        }
        self
    }

    fn coast(&self) -> Vec<TsunamiCoastInput> {
        let mut out = Vec::new();
        for (n, s) in self.seas.iter().enumerate() {
            for j in 1..s.ny - 1 {
                for i in 1..s.nx - 1 {
                    let k = j * s.nx + i;
                    let beside = [k - 1, k + 1, k - s.nx, k + s.nx];
                    if s.depth[k] <= 0.0
                        || !s.max_eta[k].is_finite()
                        || !beside.iter().any(|&b| s.depth[b] <= 0.0)
                    {
                        continue;
                    }
                    let (lon, lat) = s.place(k);
                    if self.seas[n + 1..].iter().any(|f| f.area.holds(lon, lat)) {
                        continue;
                    }
                    out.push(TsunamiCoastInput {
                        lat,
                        lon: near(lon, 0.0),
                        height_m: s.max_eta[k] * 1.6,
                        arrival_s: Some(s.arrival[k]),
                    });
                }
            }
        }
        out
    }

    fn draw(&self, theme: Theme, fonts: &Fonts) -> Vec<u8> {
        self.with(|input| render_tsunami_report(input, theme, fonts).expect("a picture"))
    }

    fn texts(&self, fonts: &Fonts) -> (Vec<Placed>, f32, f32) {
        self.with(|input| placed(input, fonts))
    }

    fn with<R>(&self, f: impl FnOnce(&TsunamiReportInput<'_>) -> R) -> R {
        let coast = self.coast();
        let zones: Vec<TsunamiZoneInput<'_>> = self
            .zones
            .iter()
            .filter_map(|(name, country, lon, lat)| {
                let near_by: Vec<&TsunamiCoastInput> = coast
                    .iter()
                    .filter(|p| (near(p.lon, *lon) - lon).hypot(p.lat - lat) < 0.9)
                    .collect();
                let top = near_by
                    .iter()
                    .max_by(|a, b| a.height_m.total_cmp(&b.height_m))?;
                let mean = |of: &dyn Fn(f64) -> f64| {
                    let all = near_by.iter().map(|p| of(f64::from(p.height_m)));
                    all.sum::<f64>() / near_by.len() as f64
                };
                let mean_m = mean(&|h| h);
                let max_m = f64::from(top.height_m);
                let spread = mean(&|h| (h - mean_m).powi(2)).sqrt();
                let height_m = (mean_m + 2.0 * spread).min(max_m);
                Some(TsunamiZoneInput {
                    name,
                    country,
                    height_m,
                    class: class(country, height_m),
                    mean_m,
                    max_m,
                    max_lat: top.lat,
                    max_lon: top.lon,
                    arrival_s: near_by
                        .iter()
                        .filter_map(|p| p.arrival_s.map(f64::from))
                        .min_by(f64::total_cmp),
                    points: near_by.len(),
                })
            })
            .collect();
        let mut grids: Vec<TsunamiGridInput<'_>> = self.seas.iter().map(Sea::input).collect();
        if !self.given {
            grids[0].depth_source_per_degree = 60;
            grids[0].depth_problem = "tile 60/184_72: connection timed out";
        }
        let cells = grids.iter().map(|g| (g.nx * g.ny) as u64).sum();
        let (lat, lon, depth_km, mw) = self.event;
        let input = TsunamiReportInput {
            event: TsunamiEventInput {
                name: self.name,
                time: self.time,
                lat,
                lon,
                depth_km,
                mw,
            },
            model: TsunamiModelInput {
                name: if self.linear {
                    "TUNAMI-F1"
                } else {
                    "TUNAMI-N2"
                },
                institute: "Tohoku University",
                countries: &["JP"],
                equations: if self.linear {
                    TsunamiEquations::LinearShallowWater
                } else {
                    TsunamiEquations::NonlinearShallowWater
                },
                inundation: !self.linear,
                friction: !self.linear,
                coriolis: true,
                reference: "Goto, Ogawa, Shuto & Imamura (1997), IOC Manuals and Guides 35; Imamura, Yalciner & Ozyurt (2006), TUNAMI manual v3.1",
                url: "https://www.tsunami.irides.tohoku.ac.jp/media/files/_u/project/manual-ver-3_1.pdf",
            },
            faults: self.faults.clone(),
            zones,
            gauges: self
                .records
                .iter()
                .map(|r| TsunamiGaugeInput {
                    id: &r.id,
                    name: &r.name,
                    lat: r.lat,
                    lon: r.lon,
                    distance_km: 1.4,
                    depth_m: r.depth,
                    cell_km: r.cell_km,
                    step_s: 15.0,
                    eta: &r.eta,
                    arrival_s: r.arrival_s,
                    max_m: r.peak.0,
                    max_time_s: r.peak.1,
                    min_m: r.low,
                })
                .collect(),
            parameters: parameters(self.given, self.linear, grids.len()),
            cautions: self
                .cautions
                .iter()
                .map(|(key, values)| TsunamiCautionInput { key, values })
                .collect(),
            diagnostics: TsunamiDiagnosticsInput {
                steps: 4_320,
                step_s: 5.0,
                courant: 0.684,
                displaced_m3: 1.23e11,
                energy_j: 3.1e15,
                cells,
                elapsed_s: 38.4,
            },
            duration_s: self.duration_s,
            arrival_m: 0.01,
            credits: words::CREDITS.to_vec(),
            utc_offset_s: 8 * 3600,
            created: 1_798_531_200.0,
            app_version: "26.1.0-26w53a",
            grids,
            coast,
        };
        f(&input)
    }
}

fn thrust(lat: f64, lon: f64, depth_km: f64, plane: [f64; 3], size: [f64; 3]) -> TsunamiFaultInput {
    TsunamiFaultInput {
        lat,
        lon,
        depth_km,
        reference: TsunamiFaultReference::Centre,
        strike: plane[0],
        dip: plane[1],
        rake: plane[2],
        length_km: size[0],
        width_km: size[1],
        slip_m: size[2],
        start_s: 0.0,
        rise_s: 0.0,
    }
}

fn area(west: f64, east: f64, south: f64, north: f64) -> Bounds {
    Bounds {
        west,
        east,
        south,
        north,
    }
}

const JAPAN: [(&str, f64, f64); 24] = [
    ("北海道太平洋沿岸東部", 145.0, 43.1),
    ("北海道太平洋沿岸中部", 143.2, 42.2),
    ("北海道太平洋沿岸西部", 141.0, 42.4),
    ("青森県太平洋沿岸", 141.5, 40.9),
    ("岩手県", 141.9, 39.6),
    ("宮城県", 141.3, 38.3),
    ("福島県", 141.0, 37.4),
    ("茨城県", 140.6, 36.4),
    ("千葉県九十九里・外房", 140.5, 35.4),
    ("千葉県內房", 139.8, 35.1),
    ("東京灣內灣", 139.8, 35.6),
    ("伊豆諸島", 139.4, 34.1),
    ("相模灣・三浦半島", 139.4, 35.2),
    ("静岡県", 138.3, 34.7),
    ("愛知県外海", 137.2, 34.6),
    ("三重県南部", 136.3, 34.1),
    ("和歌山県", 135.6, 33.6),
    ("徳島県", 134.6, 33.8),
    ("高知県", 133.5, 33.3),
    ("宮崎県", 131.5, 32.0),
    ("鹿児島県東部", 131.0, 31.2),
    ("小笠原諸島", 142.2, 27.1),
    ("青森県日本海沿岸", 140.0, 40.7),
    ("新潟県上中下越", 138.8, 37.8),
];

/// M 9.0 off Tohoku with a nested grid; most values come from the event.
fn tohoku(per_degree: u32) -> Scenario {
    let f = thrust(
        38.1,
        142.86,
        24.0,
        [203.0, 12.0, 88.0],
        [450.0, 200.0, 11.06],
    );
    let gauges: Vec<(String, String, f64, f64)> = [
        ("釧路", "kush", 144.4, 42.98),
        ("花咲", "hana", 145.57, 43.28),
        ("浦河", "urak", 142.77, 42.17),
        ("函館", "hako", 140.72, 41.78),
        ("八戶", "hach", 141.53, 40.53),
        ("宮古", "miya", 141.98, 39.64),
        ("大船渡", "ofun", 141.75, 39.02),
        ("鮎川", "ayuk", 141.5, 38.3),
        ("仙台新港", "send", 141.02, 38.27),
        ("小名濱", "onah", 140.9, 36.93),
        ("大洗", "oara", 140.57, 36.3),
        ("銚子漁港", "chos", 140.86, 35.74),
        ("勝浦", "katu", 140.3, 35.13),
        ("布良", "mera", 139.83, 34.92),
        ("東京", "toky", 139.77, 35.65),
        ("八丈島神湊", "hatj", 139.8, 33.13),
        ("三宅島坪田", "miyk", 139.55, 34.05),
        ("御前崎", "omae", 138.22, 34.6),
        ("尾鷲", "owas", 136.2, 34.07),
        ("串本", "kush2", 135.77, 33.47),
        ("室戶岬", "muro", 134.16, 33.26),
        ("土佐清水", "tosa", 132.97, 32.77),
        ("油津", "abur", 131.41, 31.58),
        ("父島二見", "chic", 142.2, 27.09),
        ("DART 21413", "21413", 152.12, 30.55),
        ("DART 21418", "21418", 148.7, 38.72),
        ("深浦", "fuka", 139.93, 40.65),
        ("粟島", "awas", 139.25, 38.47),
    ]
    .iter()
    .map(|g| (g.0.into(), g.1.into(), g.2, g.3))
    .collect();
    let places: Vec<(&str, &str, f64, f64)> = gauges
        .iter()
        .map(|g| (g.0.as_str(), g.1.as_str(), g.2, g.3))
        .collect();
    Scenario {
        name: Some("2011-03-11 東北地方太平洋近海地震"),
        event: (38.103, 142.861, Some(24.0), 9.0),
        time: Some(1_299_822_383.0),
        faults: vec![f],
        seas: vec![
            Sea::new(area(130.0, 160.0, 25.0, 47.0), per_degree, None),
            Sea::new(area(139.5, 143.0, 35.0, 41.0), per_degree * 4, Some(0)),
        ],
        records: Vec::new(),
        zones: JAPAN
            .iter()
            .map(|z| (z.0.to_string(), "JP", z.1, z.2))
            .collect(),
        duration_s: 6.0 * 3600.0,
        given: true,
        linear: false,
        cautions: vec![
            ("uniform_slip", vec![9.0]),
            ("depth_held", vec![24.0]),
            ("dispersion", vec![90.0, 4200.0]),
        ],
    }
    .solve(4.4)
    .record(&places)
}

/// M 7.8 on the Ryukyu trench off Hualien with a grid along Taiwan's east coast.
fn taiwan(per_degree: u32) -> Scenario {
    Scenario {
        name: Some("花蓮外海隱沒帶假想地震 M7.8"),
        event: (23.75, 122.85, Some(20.0), 7.8),
        time: Some(1_798_531_200.0 - 5400.0),
        faults: vec![thrust(
            23.75,
            122.85,
            20.0,
            [265.0, 18.0, 92.0],
            [115.0, 62.0, 3.1],
        )],
        seas: vec![
            Sea::new(area(116.0, 131.0, 17.0, 30.5), per_degree, None),
            Sea::new(area(120.6, 122.4, 21.8, 25.4), per_degree * 4, Some(0)),
        ],
        records: Vec::new(),
        zones: [
            ("北部沿海地區", "TW", 121.4, 25.2),
            ("東北沿海地區", "TW", 121.9, 24.8),
            ("東部沿海地區", "TW", 121.6, 23.8),
            ("東南沿海地區", "TW", 120.9, 22.4),
            ("西南沿海地區", "TW", 120.3, 22.6),
            ("海峽沿海地區", "TW", 120.2, 23.9),
            ("沖繩本島地方", "JP", 127.9, 26.4),
            ("宮古島・八重山地方", "JP", 124.2, 24.5),
            ("大東島地方", "JP", 131.2, 25.8),
        ]
        .iter()
        .map(|z| (z.0.to_string(), z.1, z.2, z.3))
        .collect(),
        duration_s: 3.0 * 3600.0,
        given: true,
        linear: true,
        cautions: vec![
            ("no_inundation", vec![]),
            ("magnitude_type", vec![7.8]),
            ("depth_assumed", vec![20.0]),
        ],
    }
    .solve(1.3)
    .record(&[
        ("花蓮", "hual", 121.62, 23.98),
        ("成功", "chen", 121.38, 23.1),
        ("蘇澳", "suao", 121.87, 24.59),
        ("石梯", "shit", 121.51, 23.49),
        ("富岡", "fuga", 121.19, 22.79),
        ("蘭嶼", "lany", 121.5, 22.06),
        ("綠島", "ludao", 121.47, 22.66),
        ("後壁湖", "houb", 120.75, 21.95),
        ("基隆", "keel", 121.74, 25.13),
        ("龍洞", "long", 121.92, 25.1),
        ("淡水", "tams", 121.42, 25.18),
        ("高雄", "kaoh", 120.28, 22.61),
        ("與那國", "yona", 123.0, 24.45),
        ("石垣", "ishi", 124.16, 24.33),
        ("那霸", "naha", 127.67, 26.21),
    ])
}

/// Nothing filled in but the place and the size, across the date line, one coarse
/// grid, 60 zones with long names, no gauge, waves of about a centimetre.
fn tonga(per_degree: u32) -> Scenario {
    let coast = [
        (178.0, -18.0),
        (-175.0, -21.0),
        (175.0, -38.0),
        (178.3, -38.2),
        (167.0, -22.0),
        (168.0, -17.0),
        (160.0, -9.0),
        (-171.0, -14.0),
        (150.0, -10.0),
        (153.0, -28.0),
        (172.0, -43.0),
        (-157.8, 21.4),
    ];
    Scenario {
        name: None,
        event: (-18.7, -173.2, None, 6.4),
        time: None,
        faults: vec![thrust(
            -18.7,
            -173.2,
            20.0,
            [195.0, 45.0, 90.0],
            [70.0, 32.0, 0.05],
        )],
        seas: vec![Sea::new(area(145.0, 215.0, -48.0, 26.0), per_degree, None)],
        records: Vec::new(),
        zones: (0..60)
            .map(|k| {
                let (lon, lat) = coast[k % coast.len()];
                let name = format!(
                    "第 {} 沿海預報區（名稱很長的西南太平洋群島與其外海島嶼北側）",
                    k + 1
                );
                (
                    name,
                    ["FJ", "TO", "NZ"][k % 3],
                    lon + (k / 12) as f64 * 0.4,
                    lat,
                )
            })
            .collect(),
        duration_s: 12.0 * 3600.0,
        given: false,
        linear: true,
        cautions: vec![
            ("mechanism_assumed", vec![45.0, 90.0]),
            ("strike_assumed", vec![195.0]),
            ("depth_assumed", vec![10.0]),
            ("plane_ambiguous", vec![]),
            ("magnitude_small", vec![6.4]),
            ("coarse_source", vec![2.0]),
            ("no_inundation", vec![]),
            ("coast_missing", vec![]),
            ("depth_coarser", vec![15.0, 60.0]),
        ],
    }
    .solve(0.012)
}

/// The whole Pacific, many fault pieces, waves of 40 m.
fn pacific(per_degree: u32) -> Scenario {
    let faults = (0..12)
        .map(|k| {
            let (row, column) = (k / 6, k % 6);
            let lat = -45.6 + column as f64 * 1.45;
            let lon = -75.2 + column as f64 * 0.12 + row as f64 * 1.0;
            let mut f = thrust(
                lat,
                lon,
                12.0 + 16.0 * row as f64,
                [8.0, 17.0, 105.0],
                [160.0, 90.0, 8.0 + 24.0 * ((k * 7 % 5) as f64) / 4.0],
            );
            f.start_s = column as f64 * 55.0;
            f
        })
        .collect();
    Scenario {
        name: Some(
            "1960-05-22 智利瓦爾迪維亞地震（多斷層片，破裂由北向南傳播，滑移量與破裂時間取自試算）",
        ),
        event: (-38.2, -73.6, Some(33.0), 9.5),
        time: Some(-303_306_686.0),
        faults,
        seas: vec![Sea::new(area(120.0, 295.0, -52.0, 46.0), per_degree, None)],
        records: Vec::new(),
        zones: JAPAN
            .iter()
            .map(|z| (z.0.to_string(), "JP", z.1, z.2))
            .chain([
                ("東部沿海地區".to_string(), "TW", 121.6, 23.8),
                ("夏威夷".to_string(), "US", -155.5, 19.6),
            ])
            .collect(),
        duration_s: 30.0 * 3600.0,
        given: true,
        linear: true,
        cautions: vec![
            ("grid_coarsened", vec![900.0]),
            ("dispersion", vec![90.0, 4200.0]),
        ],
    }
    .solve(9.0)
    .record(&[
        ("瓦爾帕萊索 Valparaíso", "valp", -71.63, -33.03),
        ("希洛 Hilo", "hilo", -155.06, 19.73),
        ("宮古", "miya", 141.98, 39.64),
        ("花蓮", "hual", 121.62, 23.98),
        ("雪梨 Fort Denison", "sydn", 151.23, -33.86),
        (
            "使用者自訂的測點，名稱非常非常長而且沒有測站代碼，用來檢查標題會不會換行",
            "",
            -109.45,
            -27.15,
        ),
    ])
}

// =============================================================================
// What every page keeps
// =============================================================================

/// The key `qn-tsunami` gives a height.
fn class(country: &str, height_m: f64) -> &'static str {
    let classes: &[(f64, &str)] = if country == "TW" {
        &[
            (3.0, "tw_over_3"),
            (1.0, "tw_1_to_3"),
            (0.3, "tw_0_3_to_1"),
            (0.0, "tw_under_0_3"),
        ]
    } else {
        &[
            (10.0, "jp_over_10"),
            (5.0, "jp_5_to_10"),
            (3.0, "jp_3_to_5"),
            (1.0, "jp_1_to_3"),
            (0.2, "jp_0_2_to_1"),
            (0.0, "jp_under_0_2"),
        ]
    };
    let reached = classes.iter().find(|c| height_m >= c.0);
    reached.map_or("", |c| c.1)
}

/// The texts of a page, its width and its height.
fn placed(input: &TsunamiReportInput<'_>, fonts: &Fonts) -> (Vec<Placed>, f32, f32) {
    let pal = Palette::new(Theme::Light);
    let look = Look {
        pal: &pal,
        fonts,
        theme: Theme::Light,
    };
    let c = page(input, look).expect("a page");
    (c.texts, c.w, c.h)
}

fn all() -> Vec<(&'static str, Scenario)> {
    vec![
        ("tohoku", tohoku(6)),
        ("taiwan", taiwan(10)),
        ("tonga", tonga(3)),
        ("pacific", pacific(2)),
    ]
}

/// No text leaves the page and no two texts lie on each other.
#[test]
fn texts_stay_on_the_page_and_apart() {
    let fonts = fonts();
    for (name, scenario) in all() {
        let (texts, w, h) = scenario.texts(&fonts);
        assert!(texts.len() > 300, "{name}");
        // The halves of a line box above and below the letters may touch.
        let ink = |b: [f32; 4]| {
            let size = b[3] - b[1];
            [
                b[0] + 0.5,
                b[1] + size * 0.16,
                b[2] - 0.5,
                b[3] - size * 0.16,
            ]
        };
        for (k, a) in texts.iter().enumerate() {
            assert!(
                inside(a.area, [LEFT - 1.0, 0.0, RIGHT + 1.0, h]) && w == PAGE_W,
                "{name}: {a:?} leaves the page of {w} × {h}"
            );
            assert!(!a.text.contains('…'), "{name}: {a:?} is cut");
            for b in &texts[k + 1..] {
                assert!(
                    !rects_overlap(ink(a.area), ink(b.area)),
                    "{name}: {a:?} lies on {b:?}"
                );
            }
        }
    }
}

/// Every parameter is in the table with its value, its provenance and its
/// reason, and the title counts what was not filled in.
#[test]
fn the_table_lists_every_parameter() {
    let fonts = fonts();
    for (_, scenario) in all() {
        let (texts, ..) = scenario.texts(&fonts);
        let whole: String = texts.iter().map(|t| t.text.as_str()).collect();
        let whole: String = whole.chars().filter(|c| !c.is_whitespace()).collect();
        let has = |s: &str| {
            let s: String = s.chars().filter(|c| !c.is_whitespace()).collect();
            // A cell may break over lines; its lines follow each other.
            whole.contains(&s)
        };
        scenario.with(|input| {
            assert!(input.parameters.len() > 50);
            for (p, name) in input
                .parameters
                .iter()
                .zip(sections::names(&input.parameters))
            {
                assert!(words::parameter(p.key).is_some(), "{}", p.key);
                assert!(has(&name), "{name}");
                assert!(has(&sections::value_text(input, p)), "{}", p.key);
                if !p.method.is_empty() {
                    assert!(
                        has(words::method(p.method).expect("a method")),
                        "{}",
                        p.method
                    );
                }
            }
            let open = |p: &&TsunamiParameterInput<'_>| sections::not_filled(p.provenance);
            let n = input.parameters.iter().filter(open).count();
            let assumed = input
                .parameters
                .iter()
                .filter(|p| p.provenance == TsunamiProvenance::Assumed)
                .count();
            // Once in the header, once in the table.
            let title = format!("未填寫 {n} 項，其中假設 {assumed} 項");
            assert_eq!(texts.iter().filter(|t| t.text.contains(&title)).count(), 2);
            // And one tag in every such row, five in the line above the table.
            let tags = texts.iter().filter(|t| t.text == words::NOT_FILLED).count();
            assert!(tags >= n + 4, "{tags} tags for {n}");
            for c in &input.cautions {
                if let Some(text) = words::caution(c.key, c.values) {
                    assert!(has(&text), "{text}");
                }
            }
            for z in &input.zones {
                assert!(has(z.name), "{}", z.name);
                assert!(has(words::zone_class(z.class).expect("a class")));
            }
            for line in &input.credits {
                assert!(has(line), "{line}");
            }
            // Coarser depths than a grid needs are named with the reason.
            for g in &input.grids {
                assert!(g.depth_problem.is_empty() || has(g.depth_problem));
            }
        });
    }
}

/// A key that the picture has no words for is drawn as it is, so that the list
/// stays complete when `qn-tsunami` learns a new one.
#[test]
fn an_unknown_key_is_drawn_as_it_is() {
    let mut scenario = taiwan(4);
    scenario.cautions = vec![("new_caution", vec![12.5, 3.0])];
    let texts = scenario.with(|input| {
        let mut input = input.clone();
        input.zones[0].class = "new_class";
        input.parameters.push(TsunamiParameterInput {
            group: TsunamiGroup::Output,
            key: "new_key",
            value: TsunamiValue::Word("new_word"),
            unit: "",
            decimals: 0,
            provenance: TsunamiProvenance::Derived,
            method: "new_method",
        });
        placed(&input, &fonts()).0
    });
    // A long word may break over lines.
    let whole: String = texts.iter().map(|t| t.text.as_str()).collect();
    for word in ["new_key", "new_word", "new_method", "new_class"] {
        assert!(whole.contains(word), "{word}");
    }
    assert!(texts.iter().any(|t| t.text == "new_caution 12.5、3.0"));
}

/// How many gauges are left out is said.
#[test]
fn gauges_left_out_are_counted() {
    let scenario = tohoku(4);
    let left = scenario.records.len() - GAUGES;
    assert!(left > 0);
    let (texts, ..) = scenario.texts(&fonts());
    let note = format!("另有 {left} 站未繪");
    assert!(texts.iter().any(|t| t.text.contains(&note)));
    // The numbers on the map are those of the records.
    for n in 1..=GAUGES {
        assert!(
            texts.iter().filter(|t| t.text == n.to_string()).count() >= 2,
            "{n}"
        );
    }
}

/// The highest point of the coast may be in no zone; the header names a zone only
/// when it holds that point.
#[test]
fn the_header_names_no_zone_for_a_coast_without_one() {
    let mut scenario = taiwan(4);
    let peak = |s: &Scenario| {
        s.with(|input| {
            let k = Facts::of(input).highest_coast.expect("a coast");
            let p = input.coast[k];
            let holds = |z: &&TsunamiZoneInput<'_>| (z.max_lat, z.max_lon) == (p.lat, p.lon);
            (
                words::place(p.lat, p.lon, 2),
                input.zones.iter().find(holds).map(|z| z.name.to_string()),
            )
        })
    };
    let (place, zone) = peak(&scenario);
    let named = format!("{}{}{place}", zone.expect("a zone"), words::SEP);
    let says = |s: &Scenario, t: &str| s.texts(&fonts()).0.iter().any(|p| p.text == t);
    assert!(says(&scenario, &named), "{named}");
    scenario.zones.retain(|z| z.3 < 23.0);
    let (place, zone) = peak(&scenario);
    assert_eq!(zone, None);
    assert!(says(&scenario, &place), "{place}");
}

/// The badge is on every page, twice.
#[test]
fn the_page_says_that_it_is_no_warning() {
    let (texts, ..) = tonga(2).texts(&fonts());
    let n = texts
        .iter()
        .filter(|t| t.text.contains(words::NOT_OFFICIAL))
        .count();
    assert_eq!(n, 2);
}

/// The same input gives the same pixels, however the threads run, and the PNG
/// holds them.
#[test]
fn a_picture_is_the_same_every_time() {
    let fonts = fonts();
    let scenario = taiwan(5);
    let pal = Palette::new(Theme::Dark);
    let look = Look {
        pal: &pal,
        fonts: &fonts,
        theme: Theme::Dark,
    };
    let pixels = || {
        scenario.with(|input| {
            let c = page(input, look).expect("a page");
            c.raster(pal.panel).expect("a picture")
        })
    };
    let first = pixels();
    assert_eq!(first.width(), 2560);
    assert!(first.height() > 2000);
    assert!(first.data() == pixels().data());
    let png = scenario.draw(Theme::Dark, &fonts);
    let image = Pixmap::decode_png(&png).expect("a PNG");
    assert!(image.data() == first.data());
}

/// Input that cannot be drawn is an error with a sentence, not a panic.
#[test]
fn a_broken_result_is_refused() {
    let fonts = fonts();
    let scenario = taiwan(4);
    scenario.with(|input| {
        let draw = |i: &TsunamiReportInput<'_>| render_tsunami_report(i, Theme::Dark, &fonts);
        let mut none = input.clone();
        none.grids.clear();
        assert_eq!(draw(&none), Err(words::NO_GRIDS.to_string()));
        let mut short = input.clone();
        short.grids[0].max_eta = &input.grids[0].max_eta[1..];
        assert_eq!(draw(&short), Err(words::BAD_GRID.to_string()));
        let mut lost = input.clone();
        lost.event.lat = f64::NAN;
        assert_eq!(draw(&lost), Err(words::NO_PLACE.to_string()));
        // Without faults, coast, zones, gauges, parameters or values there is
        // still a page.
        let nothing = vec![f32::NAN; input.grids[0].max_eta.len()];
        let mut bare = input.clone();
        bare.grids.truncate(1);
        bare.grids[0] = TsunamiGridInput {
            uplift: &nothing,
            initial: &nothing,
            max_eta: &nothing,
            arrival_s: &nothing,
            max_speed: &nothing,
            ..bare.grids[0]
        };
        bare.faults.clear();
        bare.coast.clear();
        bare.zones.clear();
        bare.gauges.clear();
        bare.parameters.clear();
        bare.cautions.clear();
        assert!(draw(&bare).is_ok());
    });
}

/// Pictures to look at, written to `QN_REPORT_DUMP_DIR` when it is set.
#[test]
fn writes_pictures_to_look_at() {
    let Some(dir) = std::env::var_os("QN_REPORT_DUMP_DIR").map(PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).expect("create the folder");
    let fonts = fonts();
    let all = [
        ("tohoku", tohoku(30)),
        ("taiwan", taiwan(30)),
        ("tonga", tonga(8)),
        ("pacific", pacific(6)),
    ];
    for (name, scenario) in all {
        for theme in [Theme::Dark, Theme::Light] {
            let start = std::time::Instant::now();
            let png = scenario.draw(theme, &fonts);
            println!(
                "{name} {theme:?}: {:?}, {} kB",
                start.elapsed(),
                png.len() / 1000
            );
            let file = format!("tsunami_{name}_{theme:?}.png").to_lowercase();
            std::fs::write(dir.join(file), png).expect("write the PNG");
        }
    }
}
