//! One simulation from its [`Setup`] to its [`Outcome`].

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rayon::prelude::*;

use crate::bathymetry::DepthSource;
use crate::coast::{self, CoastInput, GaugeCell};
use crate::grid::{EARTH_RADIUS_M, Field, GRAVITY, Grid};
use crate::outcome::{Diagnostics, Frame, Gauge, GridOutcome, Outcome, Progress, Stage};
use crate::setup::{Caution, GridPlan, Setup};
use crate::solver::{self, Level, Options};
use crate::travel_time::{self, Sea};
use crate::{Error, World, model, surface};

/// Seconds between two values of a time series.
const GAUGE_STEP_S: f64 = 15.0;
/// Frames that are kept for the animation.
const FRAMES: usize = 180;
/// Longest side of a frame, cells.
const FRAME_CELLS: usize = 720;
/// Time between two looks at `cancel`, as long as a step is shorter.
const LOOK: Duration = Duration::from_millis(100);

/// What a run tells its caller while it goes.
pub trait Watch {
    fn progress(&mut self, progress: Progress);
    /// A new moment of the wave field is ready.
    fn frame(&mut self, frame: &Frame);
}

/// Runs `setup`. `cancel` is looked at about every tenth of a second, and never
/// within a step of the outer grid.
pub fn run(
    setup: &Setup,
    world: &World,
    watch: &mut dyn Watch,
    cancel: &AtomicBool,
) -> Result<Outcome, Error> {
    let started = Instant::now();
    let grids = setup
        .grids
        .iter()
        .map(plan_grid)
        .collect::<Result<Vec<_>, _>>()?;

    let mut depths = Vec::with_capacity(grids.len());
    for grid in &grids {
        let (mut depth, source) = world.bathymetry.depth(
            grid,
            &mut |done, total| {
                watch.progress(Progress {
                    stage: Stage::Bathymetry,
                    done,
                    total,
                    simulated_s: 0.0,
                    active: 1.0,
                });
            },
            cancel,
        )?;
        stop(cancel)?;
        for d in &mut depth.data {
            *d += setup.sea_level_m as f32;
        }
        depths.push((depth, source));
    }

    let cells: u64 = grids.iter().map(|g| g.len() as u64).sum();
    let nested: Vec<_> = depths
        .iter()
        .zip(&setup.grids)
        .map(|((depth, _), plan)| (depth, plan.parent))
        .collect();
    let source = surface::source(
        &nested,
        &setup.faults,
        setup.horizontal,
        setup.kajiura,
        &mut |done, total| {
            watch.progress(Progress {
                stage: Stage::Source,
                done,
                total,
                simulated_s: 0.0,
                active: 1.0,
            });
            stop(cancel)
        },
    )?;
    let seas: Vec<_> = nested
        .iter()
        .zip(&source.grids)
        .map(|(&(depth, parent), deformation)| Sea {
            depth,
            surface: &deformation.surface,
            parent,
        })
        .collect();
    let levels = nested
        .iter()
        .zip(source.initial)
        .zip(&source.grids)
        .zip(travel_time::earliest(&seas))
        .map(|(((&(depth, parent), initial), deformation), earliest_s)| {
            let mut after = depth.clone();
            for (d, up) in after.data.iter_mut().zip(&deformation.uplift.data) {
                *d -= up;
            }
            Level {
                depth: after,
                initial,
                parent,
                earliest_s,
            }
        })
        .collect::<Vec<_>>();
    let mut diagnostics = Diagnostics {
        cells,
        ..Diagnostics::default()
    };
    (diagnostics.displaced_m3, diagnostics.energy_j) = displaced(&source.grids[0].surface);
    let prepared: Vec<_> = depths
        .into_iter()
        .zip(source.grids)
        .map(|((depth, from), deformation)| (depth, from, deformation))
        .collect();
    let options = options(setup);
    // Gauges and coasts belong to the water that the model moves.
    let water: Vec<Field> = levels
        .iter()
        .map(|level| solver::sea(setup.model, &level.depth, &options))
        .collect();
    let gauges = places(setup, world, &water);
    let peak = prepared
        .iter()
        .flat_map(|(_, _, moved)| &moved.surface.data)
        .fold(0.0f32, |m, v| m.max(v.abs()));
    let mut solver = solver::start(setup.model, levels, source.motions, &options)?;

    let step_s = solver.step_s();
    let steps = (setup.duration_s / step_s).ceil().max(1.0) as usize;
    let gauge_steps = ((GAUGE_STEP_S / step_s).round() as usize).max(1);
    let frame_steps = steps.div_ceil(FRAMES).max(1);
    let mut series = vec![Vec::with_capacity(steps / gauge_steps + 2); gauges.len()];
    let mut frames = Vec::with_capacity(FRAMES + 1);
    let mut done = 0;
    // Steps between two looks at `cancel`: as many as fit into the time.
    let mut few = 1;
    loop {
        if done % gauge_steps == 0 {
            let slipped = slipped(setup, solver.time_s()) as f32;
            for (values, (_, cell)) in series.iter_mut().zip(&gauges) {
                let ground = slipped * prepared[cell.level].2.uplift.at(cell.i, cell.j);
                values.push(solver.eta(cell.level, cell.i, cell.j) - ground);
            }
        }
        if done % frame_steps == 0 || done == steps {
            let surface = solver.surface(0);
            if !plausible(&surface, &prepared[0].0, peak) {
                return Err(Error::Unstable {
                    time_s: solver.time_s(),
                });
            }
            let frame = thin(&surface, solver.time_s());
            watch.frame(&frame);
            frames.push(frame);
        }
        watch.progress(Progress {
            stage: Stage::Solve,
            done: done as u64,
            total: steps as u64,
            simulated_s: solver.time_s(),
            active: solver.active(),
        });
        if done == steps {
            break;
        }
        stop(cancel)?;
        let to = |every: usize| every - done % every;
        let go = to(gauge_steps)
            .min(to(frame_steps))
            .min(steps - done)
            .min(few);
        let began = Instant::now();
        solver.advance(go);
        done += go;
        let took = began.elapsed();
        if took > LOOK {
            few = (few / 2).max(1);
        } else if go == few && took < LOOK / 3 {
            few *= 2;
        }
    }

    watch.progress(Progress {
        stage: Stage::Results,
        done: 0,
        total: 1,
        simulated_s: solver.time_s(),
        active: 1.0,
    });
    let gauges: Vec<Gauge> = gauges
        .into_iter()
        .zip(series)
        .map(|((place, cell), eta)| {
            let nx = solver.grid(cell.level).nx;
            let arrival = solver.extremes(cell.level).arrival_s[cell.j * nx + cell.i];
            gauge(
                place,
                cell,
                eta,
                gauge_steps as f64 * step_s,
                arrival,
                &water,
            )
        })
        .collect();
    let grids: Vec<GridOutcome> = prepared
        .into_iter()
        .enumerate()
        .map(|(k, (depth, source, deformation))| {
            let e = solver.extremes(k);
            let field = |data: &[f32]| Field {
                grid: depth.grid.clone(),
                data: data.to_vec(),
            };
            GridOutcome {
                source,
                max_eta: field(&e.max_eta),
                min_eta: field(&e.min_eta),
                arrival_s: field(&e.arrival_s),
                max_speed: shared_speed(&field(&e.max_speed)),
                uplift: deformation.uplift,
                initial: deformation.surface,
                depth,
            }
        })
        .collect();
    let inundation = model::model(setup.model).inundation;
    let inputs: Vec<CoastInput<'_>> = grids
        .iter()
        .zip(&water)
        .map(|(g, depth)| CoastInput {
            depth,
            uplift: &g.uplift,
            max_eta: &g.max_eta,
            arrival_s: &g.arrival_s,
            inundation,
        })
        .collect();
    let coast = coast::coast_points(&inputs);
    let zones = coast::coast_zones(&world.zones, &coast);
    diagnostics.steps = steps as u64;
    diagnostics.step_s = step_s;
    diagnostics.courant = solver.courant();
    diagnostics.elapsed_s = started.elapsed().as_secs_f64();
    let sources: Vec<&DepthSource> = grids.iter().map(|g| &g.source).collect();
    let mut setup = setup.clone().started(step_s, &sources);
    if peak < 0.01 {
        setup.cautions.push(Caution {
            key: "hardly_any_water",
            values: Vec::new(),
        });
    }
    let rising = still_rising(&gauges);
    if rising > 0 {
        setup.cautions.push(Caution {
            key: "still_rising",
            values: vec![rising as f64],
        });
    }
    Ok(Outcome {
        setup,
        grids,
        frames,
        gauges,
        zones,
        coast,
        diagnostics,
    })
}

fn stop(cancel: &AtomicBool) -> Result<(), Error> {
    if cancel.load(Ordering::Relaxed) {
        Err(Error::Cancelled)
    } else {
        Ok(())
    }
}

/// The grid of a plan.
pub fn plan_grid(plan: &GridPlan) -> Result<Grid, Error> {
    let a = plan.area;
    Grid::spherical(a.west, a.east, a.south, a.north, plan.cells_per_degree)
}

fn options(setup: &Setup) -> Options {
    Options {
        step_s: setup.step_s,
        courant: setup.courant,
        manning: setup.manning,
        coriolis: setup.coriolis,
        min_depth_m: setup.min_depth_m,
        edge: setup.edge.into(),
        arrival_m: setup.arrival_m,
    }
}

/// The highest speeds without those of one cell alone: a cell has at most the highest
/// speed of the eight around it. In a bay of one cell the leap-frog models can find
/// 15 m/s under a wave of 0.3 m; a grid does not resolve a current so narrow.
fn shared_speed(speed: &Field) -> Field {
    let (nx, ny) = (speed.grid.nx, speed.grid.ny);
    let mut out = speed.clone();
    out.data.par_iter_mut().enumerate().for_each(|(at, own)| {
        let (i, j) = (at % nx, at / nx);
        if *own > 0.0 {
            let around = (j.saturating_sub(1)..(j + 2).min(ny))
                .flat_map(|q| (i.saturating_sub(1)..(i + 2).min(nx)).map(move |p| (p, q)))
                .filter(|&cell| cell != (i, j));
            *own = own.min(around.fold(0.0f32, |most, (p, q)| most.max(speed.at(p, q))));
        }
    });
    out
}

/// Volume above the still water level, m³, and potential energy, J.
fn displaced(surface: &Field) -> (f64, f64) {
    const SEA_WATER_KG_M3: f64 = 1025.0;
    let (mut volume, mut square) = (0.0, 0.0);
    for j in 0..surface.grid.ny {
        let area = surface.grid.cell_area_m2(j);
        for &eta in surface.row(j) {
            let eta = f64::from(eta);
            volume += area * eta.max(0.0);
            square += area * eta * eta;
        }
    }
    (volume, 0.5 * SEA_WATER_KG_M3 * GRAVITY * square)
}

/// Share of the moment that has been released at `time_s`.
fn slipped(setup: &Setup, time_s: f64) -> f64 {
    let (mut done, mut all) = (0.0, 0.0);
    for f in &setup.faults {
        let moment = f.length_km * f.width_km * f.slip_m.abs();
        let since = time_s - f.start_s;
        let share = if f.rise_s > 0.0 {
            (since / f.rise_s).clamp(0.0, 1.0)
        } else {
            f64::from(u8::from(since >= 0.0))
        };
        done += share * moment;
        all += moment;
    }
    if all > 0.0 { done / all } else { 1.0 }
}

/// Whether the water can stand like this after an earthquake that moved it by `peak`:
/// no wave grows twenty times on its way, and the deep sea never falls dry.
fn plausible(surface: &Field, depth: &Field, peak: f32) -> bool {
    const DEEP_M: f32 = 500.0;
    let highest = (20.0 * peak).max(50.0);
    let cells = surface.data.iter().zip(&depth.data);
    cells
        .into_iter()
        .all(|(eta, depth)| eta.abs() <= highest || (eta.is_nan() && *depth < DEEP_M))
}

/// Gauges with a real wave whose highest water is that of the last moments.
fn still_rising(gauges: &[Gauge]) -> usize {
    const WAVE_M: f64 = 0.05;
    let last = |g: &Gauge| (g.eta.len() as f64 - 1.5) * g.step_s;
    let rising = |g: &&Gauge| g.max_m >= WAVE_M && g.max_time_s > last(g);
    gauges.iter().filter(rising).count()
}

/// A place whose time series is kept.
struct Place {
    id: String,
    name: String,
    name_en: String,
    lat: f64,
    lon: f64,
}

/// The user's points, then the stations inside the grids.
fn places(setup: &Setup, world: &World, water: &[Field]) -> Vec<(Place, GaugeCell)> {
    let depth: Vec<&Field> = water.iter().collect();
    let own = setup.gauges.iter().map(|g| Place {
        id: String::new(),
        name: g.name.clone(),
        name_en: String::new(),
        lat: g.lat,
        lon: g.lon,
    });
    let stations = world.stations.iter().map(|s| Place {
        id: s.id.clone(),
        name: s.name.clone(),
        name_en: s.name_en.clone(),
        lat: s.lat,
        lon: s.lon,
    });
    own.chain(stations)
        .filter_map(|p| coast::gauge_cell(&depth, p.lat, p.lon).map(|cell| (p, cell)))
        .collect()
}

fn gauge(
    place: Place,
    cell: GaugeCell,
    eta: Vec<f32>,
    step_s: f64,
    arrival_s: f32,
    water: &[Field],
) -> Gauge {
    let depth = &water[cell.level];
    // The cell may fall dry: `min` and `max` pass over its `NAN`.
    let (mut max, mut min) = ((f32::NEG_INFINITY, 0), f32::INFINITY);
    for (k, &v) in eta.iter().enumerate() {
        if v > max.0 {
            max = (v, k);
        }
        min = min.min(v);
    }
    Gauge {
        id: place.id,
        name: place.name,
        name_en: place.name_en,
        lat: place.lat,
        lon: place.lon,
        cell_lat: depth.grid.y(cell.j),
        cell_lon: depth.grid.x(cell.i),
        distance_km: cell.distance_km,
        depth_m: f64::from(depth.at(cell.i, cell.j)),
        cell_km: EARTH_RADIUS_M * depth.grid.step.to_radians() / 1000.0,
        step_s,
        arrival_s: arrival_s.is_finite().then(|| f64::from(arrival_s)),
        max_m: f64::from(max.0),
        max_time_s: max.1 as f64 * step_s,
        min_m: f64::from(min),
        eta,
    }
}

/// `surface` with one value for each square of cells: the one that is farthest
/// from still water.
fn thin(surface: &Field, time_s: f64) -> Frame {
    let g = &surface.grid;
    let k = g.nx.max(g.ny).div_ceil(FRAME_CELLS).max(1);
    if k == 1 {
        return Frame {
            time_s,
            eta: surface.clone(),
        };
    }
    let (nx, ny) = (g.nx.div_ceil(k), g.ny.div_ceil(k));
    let shift = (k - 1) as f64 / 2.0 * g.step;
    let grid = Grid {
        x0: g.x0 + shift,
        y0: g.y0 + shift,
        step: g.step * k as f64,
        nx,
        ny,
        geometry: g.geometry,
    };
    let mut eta = Field::new(grid, f32::NAN);
    for j in 0..g.ny {
        let out = &mut eta.data[j / k * nx..][..nx];
        for (i, &v) in surface.row(j).iter().enumerate() {
            let o = &mut out[i / k];
            if o.is_nan() || v.abs() > o.abs() {
                *o = v;
            }
        }
    }
    Frame { time_s, eta }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ModelId;
    use crate::setup::GaugePoint;

    struct Log(Vec<Progress>, usize);
    impl Watch for Log {
        fn progress(&mut self, progress: Progress) {
            self.0.push(progress);
        }
        fn frame(&mut self, _: &Frame) {
            self.1 += 1;
        }
    }

    fn world() -> World {
        World::formula(|_, _| 4000.0)
    }

    fn setup() -> Setup {
        let request: crate::Request = serde_json::from_str(
            r#"{"source":{"lat":{"value":38.0},"lon":{"value":143.0},"mw":{"value":8.0}},
                "run":{"hours":{"value":0.5}}}"#,
        )
        .unwrap();
        crate::resolve(&request, Some(&world())).unwrap()
    }

    #[test]
    fn a_speed_of_one_cell_alone_is_cut_to_that_beside_it() {
        let grid = Grid::spherical(140.0, 141.0, 38.0, 39.0, 10).unwrap();
        let mut speed = Field::from_fn(grid, |_, _| 1.0);
        *speed.at_mut(4, 4) = 15.0;
        *speed.at_mut(0, 9) = 4.0;
        *speed.at_mut(1, 8) = 3.0;
        *speed.at_mut(7, 7) = 0.0;
        let out = shared_speed(&speed);
        assert_eq!(out.at(4, 4), 1.0);
        assert_eq!((out.at(0, 9), out.at(1, 8)), (3.0, 3.0));
        assert_eq!((out.at(7, 7), out.at(6, 7)), (0.0, 1.0));
        // A bay of one cell between land has no current that means something.
        let grid = Grid::spherical(140.0, 141.0, 38.0, 39.0, 10).unwrap();
        let mut bay = Field::from_fn(grid, |_, _| 0.0);
        *bay.at_mut(9, 0) = 15.0;
        assert!(shared_speed(&bay).data.iter().all(|v| *v == 0.0));
    }

    #[test]
    fn progress_goes_up_to_the_end_of_every_stage() {
        let mut log = Log(Vec::new(), 0);
        let outcome = run(&setup(), &world(), &mut log, &AtomicBool::new(false)).unwrap();
        let solve: Vec<_> = log.0.iter().filter(|p| p.stage == Stage::Solve).collect();
        assert!(
            solve
                .windows(2)
                .all(|w| w[0].done < w[1].done && w[0].total == w[1].total)
        );
        assert_eq!(solve.last().unwrap().done, solve[0].total);
        assert_eq!(log.1, outcome.frames.len());
        assert!(
            (outcome.frames.last().unwrap().time_s - 1800.0).abs() < outcome.diagnostics.step_s
        );
    }

    /// A great earthquake sinks the sea floor by more than the threshold far outside
    /// its fault, and the water there moves at once: that is no arrival.
    #[test]
    fn a_change_before_a_wave_can_be_there_is_no_arrival() {
        let request: crate::Request = serde_json::from_str(
            r#"{"source":{"lat":{"value":38.0},"lon":{"value":143.0},"mw":{"value":9.0}},
                "run":{"hours":{"value":1.0},"detail":{"value":"fast"}}}"#,
        )
        .unwrap();
        let setup = crate::resolve(&request, Some(&world())).unwrap();
        let mut log = Log(Vec::new(), 0);
        let outcome = run(&setup, &world(), &mut log, &AtomicBool::new(false)).unwrap();
        let g = &outcome.grids[0];
        let grid = &g.depth.grid;
        let most = g.initial.data.iter().fold(0.0f32, |m, v| m.max(v.abs()));
        let place = |n: usize| (grid.y(n / grid.nx), grid.x(n % grid.nx));
        let source: Vec<_> = (0..grid.len())
            .filter(|&n| g.initial.data[n].abs() >= 0.05 * most)
            .map(place)
            .collect();
        let speed = (GRAVITY * 4000.0f64).sqrt();
        let (mut told, mut moved) = (0, 0);
        for n in (0..grid.len()).step_by(97) {
            let (lat, lon) = place(n);
            let km = source
                .iter()
                .map(|s| qn_core::geo::distance_km(s.0, s.1, lat, lon))
                .fold(f64::INFINITY, f64::min);
            let arrival = f64::from(g.arrival_s.data[n]);
            if arrival.is_finite() && km > 100.0 {
                told += 1;
                assert!(
                    arrival >= 0.85 * km * 1000.0 / speed,
                    "{lat} {lon}: {arrival}"
                );
                moved += usize::from(g.initial.data[n].abs() > setup.arrival_m as f32);
            }
        }
        assert!(told > 100 && moved > 5, "{told} {moved}");
    }

    /// The gauges stand on the ground: water that rose or sank with them is no wave.
    #[test]
    fn a_gauge_begins_at_nothing_and_says_when_the_end_came_too_early() {
        let mut setup = setup();
        setup.gauges = vec![
            // Above the fault, and 200 km off.
            GaugePoint {
                name: "near".into(),
                lat: 38.0,
                lon: 143.2,
            },
            GaugePoint {
                name: "far".into(),
                lat: 38.0,
                lon: 145.5,
            },
        ];
        setup.duration_s = 1200.0;
        let quiet = AtomicBool::new(false);
        let mut log = Log(Vec::new(), 0);
        let world = world();
        let outcome = run(&setup, &world, &mut log, &quiet).unwrap();
        let lifted = |g: &Gauge| {
            let field = &outcome.grids[0].uplift;
            let (i, j) = field.grid.cell(g.cell_lon, g.cell_lat).unwrap();
            field.at(i, j)
        };
        let [near, far] = &outcome.gauges[..] else {
            panic!()
        };
        assert!(lifted(near).abs() > 0.2, "{}", lifted(near));
        assert!(
            near.eta[0].abs() < 0.25 * lifted(near).abs(),
            "{}",
            near.eta[0]
        );
        assert!(far.max_m > 0.05);
        let rising = |o: &Outcome| o.setup.cautions.iter().any(|c| c.key == "still_rising");
        assert!(!rising(&outcome));
        // The wave is on its way to the far one when this run ends.
        setup.duration_s = far.max_time_s - 120.0;
        let short = run(&setup, &world, &mut log, &quiet).unwrap();
        assert!(
            rising(&short),
            "{} {}",
            short.gauges[1].max_m,
            short.gauges[1].max_time_s
        );
    }

    /// easyWave takes water of less than 10 m for land and has no heights there: its
    /// coast is the edge of the deeper water, and gauges stand in that.
    #[test]
    fn the_coast_is_where_the_water_of_the_model_ends() {
        let world = World::formula(|lon, _| match lon {
            ..142.0 => -30.0,
            ..142.1 => 6.0,
            _ => 3000.0,
        });
        for (model, shore) in [(ModelId::EasyWave, 142.1), (ModelId::TunamiF1, 142.0)] {
            let mut setup = setup();
            setup.model = model;
            setup.gauges = vec![GaugePoint {
                name: "shelf".into(),
                lat: 38.0,
                lon: 142.08,
            }];
            let mut log = Log(Vec::new(), 0);
            let outcome = run(&setup, &world, &mut log, &AtomicBool::new(false)).unwrap();
            let near: Vec<_> = outcome
                .coast
                .iter()
                .filter(|p| (p.lat - 38.0).abs() < 0.3)
                .collect();
            assert!(near.len() > 5, "{model:?}: {}", near.len());
            for p in near {
                assert!((p.lon - shore).abs() < 0.05, "{model:?}: {p:?}");
                assert!(p.height_m > 0.1, "{model:?}: {p:?}");
            }
            let gauge = &outcome.gauges[0];
            assert!(gauge.max_m.is_finite() && gauge.eta.iter().all(|v| v.is_finite()));
            assert_eq!(gauge.depth_m > 10.0, model == ModelId::EasyWave);
        }
    }

    #[test]
    fn faults_that_slip_later_move_the_ground_later() {
        let mut setup = setup();
        assert_eq!(slipped(&setup, 0.0), 1.0);
        let mut late = setup.faults[0].clone();
        (late.start_s, late.rise_s) = (100.0, 50.0);
        late.slip_m *= -3.0;
        setup.faults.push(late);
        for (time_s, share) in [(0.0, 0.25), (100.0, 0.25), (125.0, 0.625), (150.0, 1.0)] {
            assert!((slipped(&setup, time_s) - share).abs() < 1e-9);
        }
    }

    #[test]
    fn a_sea_that_cannot_be_is_refused() {
        let grid = Grid::spherical(140.0, 142.0, 30.0, 32.0, 15).unwrap();
        let depth = Field::from_fn(grid.clone(), |x, _| if x < 140.5 { -5.0 } else { 3000.0 });
        let with = |at: usize, eta: f32| {
            let mut surface = Field::new(grid.clone(), 0.1);
            *surface.at_mut(at, 7) = eta;
            plausible(&surface, &depth, 1.75)
        };
        // Column 2 is land, column 20 the deep sea.
        assert!(with(2, f32::NAN) && with(20, 30.0) && with(2, 40.0));
        for bad in [f32::NAN, f32::INFINITY, 539.0, -539.0] {
            assert!(!with(20, bad), "{bad}");
        }
    }

    #[test]
    fn a_cancelled_run_stops() {
        let mut log = Log(Vec::new(), 0);
        let result = run(&setup(), &world(), &mut log, &AtomicBool::new(true));
        assert!(matches!(result, Err(Error::Cancelled)));
    }

    /// With such steps there are 20 000 to the next frame or gauge value, seconds of work.
    /// Counted in steps, because a busy machine makes every time longer.
    #[test]
    fn a_cancel_is_heard_between_two_gauge_values() {
        struct Looks<'a> {
            began: Option<Instant>,
            done: u64,
            most: u64,
            cancel: &'a AtomicBool,
        }
        impl Watch for Looks<'_> {
            fn progress(&mut self, p: Progress) {
                if p.stage != Stage::Solve {
                    return;
                }
                self.most = self.most.max(p.done - self.done);
                self.done = p.done;
                let began = self.began.get_or_insert_with(Instant::now);
                if began.elapsed() > Duration::from_millis(500) {
                    self.cancel.store(true, Ordering::Relaxed);
                }
            }
            fn frame(&mut self, _: &Frame) {}
        }
        let mut setup = setup();
        setup.step_s = Some(0.0005);
        let cancel = AtomicBool::new(false);
        let mut looks = Looks {
            began: None,
            done: 0,
            most: 0,
            cancel: &cancel,
        };
        let result = run(&setup, &world(), &mut looks, &cancel);
        assert!(matches!(result, Err(Error::Cancelled)));
        let gauge_steps = (GAUGE_STEP_S / 0.0005) as u64;
        assert!(
            looks.done > 0 && looks.most < gauge_steps / 4,
            "{}",
            looks.most
        );
    }

    #[test]
    fn a_thinned_field_keeps_the_extremes_and_its_place() {
        let grid = Grid::spherical(120.0, 150.0, 10.0, 40.0, 60).unwrap();
        let mut f = Field::new(grid.clone(), 0.0);
        *f.at_mut(100, 200) = -2.0;
        *f.at_mut(101, 200) = 1.0;
        let t = thin(&f, 0.0);
        assert_eq!((t.eta.grid.nx, t.eta.grid.ny), (600, 600));
        let (i, j) = t.eta.grid.cell(grid.x(100), grid.y(200)).unwrap();
        assert_eq!(t.eta.at(i, j), -2.0);
        assert!((t.eta.grid.edges().0 - 120.0).abs() < 1e-9);
    }
}
