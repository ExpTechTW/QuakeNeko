//! The computation: area, time and grids.

use super::source::Source;
use super::{List, Settled, check, settled, unused, within};
use crate::bathymetry::Bathymetry;
use crate::grid::{EARTH_RADIUS_M, Grid};
use crate::model::{self, ModelId};
use crate::setup::{Area, Detail, GridPlan, Group, Provenance, RunRequest, Setup, Value};
use crate::{Error, run};

const GRID: Group = Group::Grid;

/// How far a long wave goes in an hour over 4000 m of water, km.
const KM_PER_HOUR: f64 = 713.0;
/// The same over a whole ocean with its shelves, for the time to cross an area.
const SLOW_KM_PER_HOUR: f64 = 600.0;
/// Depth of the open sea for the estimate of the dispersion, km.
const SEA_KM: f64 = 4.0;
/// Deepest water of the outer grid when the depths are not known yet, m.
const DEEPEST_M: f64 = 9000.0;
/// Largest ratio between the cells of a grid and those of the grid around it.
const RATIO: u32 = 5;
/// Cells of a grid between its edge and a grid in it, so that the open edge does
/// not disturb the inner one. Rounding to whole cells takes one of them.
const MARGIN: f64 = 7.0;
/// Degrees that a derived area keeps around a coast that was asked for: twice
/// [`MARGIN`] in the widest cells.
const ROOM: f64 = 3.0;
/// How far a coast may be from the source to get finer grids, km.
const COAST_KM: f64 = 1000.0;

/// Cells per degree that a level of detail may use, the finest first, and the
/// most cells that each is used for. All of them divide the cells of the finest
/// grid.
struct Choice {
    outer: &'static [(u32, f64)],
    /// Cells per degree the level of detail stands for.
    nominal: u32,
    /// The grid at the coast and its most cells.
    coast: Option<(u32, f64)>,
}

fn choice(detail: Detail) -> Choice {
    match detail {
        Detail::Fast => Choice {
            outer: &[
                (60, 1e6),
                (30, 1e6),
                (20, 1e6),
                (15, 1e6),
                (12, 1e6),
                (10, 1e6),
                (6, 1e6),
                (4, f64::INFINITY),
            ],
            nominal: 15,
            coast: None,
        },
        Detail::Standard => Choice {
            outer: &[
                (60, 1.5e6),
                (30, 5e6),
                (20, 5e6),
                (15, 5e6),
                (12, 5e6),
                (10, 5e6),
                (6, f64::INFINITY),
            ],
            nominal: 30,
            coast: Some((120, 4e6)),
        },
        Detail::Fine => Choice {
            outer: &[
                (120, 4e6),
                (60, 2e7),
                (30, 2e7),
                (20, 2e7),
                (15, 2e7),
                (12, 2e7),
                (10, f64::INFINITY),
            ],
            nominal: 60,
            coast: Some((240, 8e6)),
        },
    }
}

/// Coasts near the sources of tsunamis, as west, east, south, north. The nearest
/// one gets the finer grids when the user names none.
const COASTS: [[f64; 4]; 62] = [
    // Taiwan; Yaeyama and Miyako; Okinawa and Amami.
    [119.2, 122.3, 21.6, 25.6],
    [122.7, 125.6, 23.9, 25.1],
    [126.5, 130.1, 25.9, 28.7],
    // Kyushu; Shikoku and Kii; Tokai to Boso; Fukushima to Sanriku.
    [129.4, 132.2, 30.9, 33.9],
    [132.2, 136.4, 32.6, 34.7],
    [136.4, 141.1, 33.9, 36.0],
    [140.3, 142.4, 36.0, 41.7],
    // Hokkaido's Pacific side; the Sea of Japan side of Hokkaido, of Tohoku with
    // Niigata, of Noto to Wakasa, and of San'in.
    [140.8, 145.9, 41.6, 43.6],
    [139.2, 142.2, 41.2, 45.6],
    [138.0, 140.4, 36.9, 41.2],
    [135.2, 138.1, 35.4, 37.7],
    [130.6, 135.2, 34.2, 35.8],
    // Korea's east coast; the southern Kurils; Kamchatka.
    [128.3, 130.0, 35.0, 38.8],
    [145.2, 150.6, 43.3, 46.4],
    [155.8, 163.0, 50.2, 56.3],
    // Fujian and Guangdong; Hainan and Vietnam.
    [113.5, 120.4, 21.8, 26.5],
    [107.0, 111.3, 11.5, 20.3],
    // Luzon west and east; Samar to Mindanao; Panay to Sulu.
    [119.5, 121.1, 13.5, 18.8],
    [121.0, 124.5, 13.0, 18.8],
    [124.2, 126.8, 5.3, 13.0],
    [121.0, 124.0, 6.0, 12.0],
    // Aceh; west Sumatra; south Java; Bali to Sumba; Flores; Sulawesi; Moluccas;
    // Papua.
    [94.8, 98.4, 1.5, 6.1],
    [97.0, 102.6, -4.5, 1.5],
    [104.8, 114.6, -8.9, -6.6],
    [114.4, 120.5, -10.4, -8.0],
    [119.7, 125.2, -10.6, -7.9],
    [118.6, 121.2, -4.0, 1.5],
    [124.0, 129.0, -4.0, 2.6],
    [130.5, 142.5, -4.0, 0.0],
    // New Guinea to New Ireland; Solomon Islands; Vanuatu; New Caledonia; Fiji;
    // Tonga; Samoa.
    [142.5, 153.3, -6.8, -2.4],
    [154.5, 162.5, -11.0, -6.4],
    [166.3, 170.4, -20.5, -13.0],
    [163.8, 168.2, -22.8, -19.8],
    [177.0, 180.3, -19.3, -16.0],
    [184.2, 186.4, -21.6, -18.4],
    [187.0, 190.7, -14.6, -13.2],
    // New Zealand: north-east, Cook Strait to Canterbury, south-west.
    [173.8, 178.8, -39.8, -34.3],
    [171.8, 177.2, -44.3, -39.8],
    [166.2, 171.0, -47.4, -43.4],
    // Hawaii; Aleutians west and east; Kodiak to Prince William Sound; British
    // Columbia; Washington to Cape Mendocino; California.
    [199.6, 205.4, 18.7, 22.4],
    [181.0, 190.0, 51.3, 53.2],
    [190.0, 201.0, 52.6, 56.0],
    [205.0, 216.0, 56.3, 61.0],
    [226.0, 236.8, 48.3, 54.6],
    [234.9, 237.3, 40.2, 48.5],
    [235.5, 243.0, 32.5, 40.2],
    // Jalisco to Tehuantepec; Guatemala to Nicaragua; Costa Rica and Panama;
    // Ecuador and Colombia; Peru; northern, central and southern Chile.
    [254.0, 266.2, 14.8, 20.8],
    [266.2, 274.2, 10.9, 14.9],
    [273.9, 282.6, 7.0, 11.0],
    [278.8, 283.0, -3.5, 4.5],
    [278.5, 288.8, -18.4, -3.5],
    [288.6, 290.1, -27.0, -18.3],
    [287.6, 289.8, -34.5, -27.0],
    [285.3, 288.1, -44.0, -34.5],
    // Hispaniola and Puerto Rico; Lesser Antilles; Jamaica and southern Cuba.
    [286.8, 295.5, 17.5, 20.1],
    [297.0, 301.0, 12.0, 18.6],
    [281.2, 286.0, 17.6, 20.8],
    // Portugal with Cadiz and Morocco; Algeria; Sicily and Calabria; Greece with
    // Crete and western Turkey.
    [350.0, 354.6, 33.2, 39.6],
    [359.0, 368.5, 35.6, 38.0],
    [372.2, 377.4, 36.5, 39.2],
    [380.5, 390.6, 34.7, 40.0],
    // Makran.
    [57.0, 67.0, 22.4, 25.6],
];

pub(super) struct Plan {
    pub grids: Vec<GridPlan>,
    pub hours: f64,
    pub courant: f64,
}

pub(super) fn settle(
    request: &RunRequest,
    source: &Source,
    model: ModelId,
    list: &mut List,
) -> Result<Plan, Error> {
    if let Some(hours) = request.hours {
        if hours.value <= 0.0 {
            return Err(Error::Input("hours", "it has to be more than 0".into()));
        }
        within("hours", hours.value, 0.0, 48.0)?;
    }
    check("step_s", request.step_s, 1e-3, 600.0)?;
    check("courant", request.courant, 0.01, model::MOST_COURANT)?;
    let detail = settled(request.detail, || {
        (Detail::Standard, Provenance::Default, "usual")
    });
    list.word(
        GRID,
        "detail",
        &detail.value,
        detail.provenance,
        detail.method,
    );
    let choice = choice(detail.value);

    let asked = |key, given: Option<Area>| given.map(|a| tidy(key, a, source)).transpose();
    let given_area = asked("area", request.area.map(|a| a.value))?;
    let given_coast =
        asked("coast", request.coast.map(|a| a.value))?.filter(|_| choice.coast.is_some());

    // Time and area follow from each other when one is missing.
    let far = |a: &Area| {
        let corners = [
            (a.west, a.south),
            (a.west, a.north),
            (a.east, a.south),
            (a.east, a.north),
        ];
        corners
            .iter()
            .map(|&(lon, lat)| distance(source, lat, lon))
            .fold(0.0, f64::max)
    };
    let hours = settled(request.hours, || {
        let crossing = given_area.or(given_coast).map(|a| {
            // The next half hour.
            ((far(&a) / SLOW_KM_PER_HOUR + 1.0) * 2.0).ceil() / 2.0
        });
        match crossing {
            Some(h) if given_area.is_some() || h > usual_hours(source.mw) => {
                (h.min(48.0), Provenance::Derived, "crossing_time")
            }
            _ => (usual_hours(source.mw), Provenance::Derived, "of_magnitude"),
        }
    });
    let area = match (request.area, given_area) {
        (Some(entry), Some(area)) => Settled::given(entry).with(area),
        _ => {
            let mut area = around(
                source,
                reach_km(source.mw, hours.value) + source.extent_km / 2.0,
            );
            if let Some(c) = given_coast {
                area = Area {
                    west: area.west.min(c.west - ROOM),
                    east: area.east.max(c.east + ROOM),
                    south: area.south.min(c.south - ROOM).max(-85.0),
                    north: area.north.max(c.north + ROOM).min(85.0),
                };
                if area.east - area.west > 360.0 {
                    area.east = area.west + 360.0;
                }
            }
            Settled::derived(area, "reach")
        }
    };

    let cells =
        |a: &Area, n: u32| (a.east - a.west) * (a.north - a.south) * f64::from(n) * f64::from(n);
    let (outer, _) = choice
        .outer
        .iter()
        .find(|(n, most)| cells(&area.value, *n) <= *most)
        .expect("the last choice has no limit");
    let mut grids = vec![grid(area.value, *outer, None)?];
    let whole = grids[0].area;
    let coast = match (choice.coast, given_coast) {
        (None, _) => None,
        (Some(finest), Some(coast)) => Some((coast, finest)),
        (Some(finest), None) => nearest_coast(source, &whole).map(|c| (c, finest)),
    };
    let nested = match coast {
        Some((coast, finest)) => nest(&mut grids, coast, finest, cells)?,
        None => None,
    };
    if let Some(asked) = given_coast {
        if inside(asked, &whole, 0.0).is_none() {
            return Err(Error::Input("coast", "it is outside of the area".into()));
        }
        // One cell of the outer grid is rounding.
        let cell = 1.0 / f64::from(*outer);
        let cut = nested.is_none_or(|c| {
            c.west > asked.west + cell
                || c.east < asked.east - cell
                || c.south > asked.south + cell
                || c.north < asked.north - cell
        });
        if cut {
            list.caution("coast_cut", &[]);
        }
    }
    // West of 180° W the same place has a name in the usual range.
    let turn = if grids[0].area.west < -180.0 {
        360.0
    } else {
        0.0
    };
    for g in &mut grids {
        g.area.west += turn;
        g.area.east += turn;
    }

    list.area(GRID, "area", area.with(grids[0].area));
    match nested {
        Some(c) => {
            let c = Area {
                west: c.west + turn,
                east: c.east + turn,
                ..c
            };
            let coast = settled(request.coast, || (c, Provenance::Derived, "nearest_coast"));
            list.area(GRID, "coast", coast.with(c));
        }
        None => {
            let provenance = unused(request.coast.is_some());
            list.none(GRID, "coast", provenance, "no_coast");
        }
    }
    for g in &grids {
        list.area(GRID, "grid_area", Settled::derived(g.area, "cell_budget"));
        let seconds = 3600.0 / f64::from(g.cells_per_degree);
        list.derived(GRID, "grid_cell", "″", 0, seconds, "cell_budget");
        list.put(
            GRID,
            "grid_cells",
            Value::Text(format!("{} × {}", g.nx, g.ny)),
            ("", 0),
            Provenance::Derived,
            "cell_budget",
        );
    }
    let all: usize = grids.iter().map(|g| g.nx * g.ny).sum();
    list.derived(GRID, "cells", "", 0, all as f64, "total");
    list.number(GRID, "hours", "h", 1, hours);
    let courant = settled(request.courant, || {
        (model::courant(model), Provenance::Default, "scheme")
    });
    if request.step_s.is_some() {
        let provenance = unused(request.courant.is_some());
        list.none(GRID, "courant", provenance, "step_given");
    } else {
        list.number(GRID, "courant", "", 2, courant);
    }
    match request.step_s {
        Some(step) => list.number(GRID, "step_s", "s", 2, Settled::given(step)),
        None => list.put(
            GRID,
            "step_s",
            Value::None,
            ("s", 2),
            Provenance::Derived,
            "step_from_depth",
        ),
    }

    warn(&grids, &choice, source, model, hours.value, list);
    Ok(Plan {
        grids,
        hours: hours.value,
        courant: courant.value,
    })
}

fn warn(
    grids: &[GridPlan],
    choice: &Choice,
    source: &Source,
    model: ModelId,
    hours: f64,
    list: &mut List,
) {
    let km = |n: u32| EARTH_RADIUS_M / 1000.0 * (1.0 / f64::from(n)).to_radians();
    // Dispersion counts where 6 h² R / λ³ passes 0.1 (Glimsdal et al., 2013).
    let from_km = 0.1 * source.wave_km.powi(3) / (6.0 * SEA_KM * SEA_KM);
    let a = grids[0].area;
    let span = distance(source, source.centre.0, a.west)
        .max(distance(source, source.centre.0, a.east))
        .max((a.north - a.south) / 2.0 * qn_core::geo::KM_PER_DEG)
        .min(hours * KM_PER_HOUR);
    // The linear scheme of COMCOT on its outer grid has the dispersion of the sea.
    let disperses = model == ModelId::Jagurs || (model == ModelId::Comcot && grids.len() > 1);
    if !disperses && from_km < span {
        list.caution("dispersion", &[source.wave_km, from_km]);
    }
    let across = source.wave_km / km(grids[0].cells_per_degree);
    if across < 10.0 {
        list.caution("coarse_source", &[across]);
    }
    if grids[0].cells_per_degree < choice.nominal {
        let seconds = 3600.0 / f64::from(grids[0].cells_per_degree);
        list.caution("grid_coarsened", &[seconds]);
    }
    if grids.len() > 1 {
        let finest = grids.iter().map(|g| g.cells_per_degree).max().unwrap_or(1);
        list.caution("coast_resolution", &[1000.0 * km(finest)]);
    } else {
        list.caution("coast_missing", &[]);
    }
}

fn distance(source: &Source, lat: f64, lon: f64) -> f64 {
    qn_core::geo::distance_km(source.centre.0, source.centre.1, lat, lon)
}

/// Hours after which a tsunami of this size has done its harm near the source.
/// Coasts far away need an area or a coast that names them.
fn usual_hours(mw: f64) -> f64 {
    match mw {
        m if m < 7.5 => 3.0,
        m if m < 8.0 => 4.0,
        m if m < 8.5 => 6.0,
        m if m < 9.0 => 9.0,
        _ => 12.0,
    }
}

/// Radius of the area, km. The highest waves come late, from the shelves around
/// the source, so the wave front may leave the area: the radius is a third of its
/// way. In a short simulation it is the whole way.
fn reach_km(mw: f64, hours: f64) -> f64 {
    let third = |hours: f64| KM_PER_HOUR * hours / 3.0;
    third(usual_hours(mw))
        .max(third(hours))
        .min(KM_PER_HOUR * hours)
}

/// The box around all places within `radius_km`, in whole degrees.
fn around(source: &Source, radius_km: f64) -> Area {
    let (lat, lon) = source.centre;
    let radius = (radius_km / qn_core::geo::KM_PER_DEG).min(180.0);
    // Near the poles the cells of a grid of degrees get too narrow.
    let highest = 75f64.max(lat.abs() + 2.0).min(85.0);
    let ratio = radius.to_radians().sin() / lat.to_radians().cos();
    let half = if radius >= 90.0 || ratio >= 1.0 {
        180.0
    } else {
        ratio.asin().to_degrees()
    };
    let west = (lon - half).floor();
    Area {
        west,
        east: (lon + half).ceil().min(west + 360.0),
        south: (lat - radius).floor().max(-highest),
        north: (lat + radius).ceil().min(highest),
    }
}

/// Checks a box from the user and names its longitudes as the source does.
fn tidy(key: &'static str, mut a: Area, source: &Source) -> Result<Area, Error> {
    within(key, a.south, -85.0, 85.0)?;
    within(key, a.north, -85.0, 85.0)?;
    within(key, a.west, -360.0, 540.0)?;
    within(key, a.east, -360.0, 540.0)?;
    // 170 to −170 is the box across the date line.
    if a.east <= a.west {
        a.east += 360.0;
    }
    if a.south >= a.north || a.east <= a.west || a.east - a.west > 360.0 {
        return Err(Error::Input(
            key,
            format!("{}..{} E, {}..{} N", a.west, a.east, a.south, a.north),
        ));
    }
    let turns = ((source.centre.1 - (a.west + a.east) / 2.0) / 360.0).round();
    a.west += 360.0 * turns;
    a.east += 360.0 * turns;
    let (lat, lon) = source.centre;
    let holds = (a.west..=a.east).contains(&lon) && (a.south..=a.north).contains(&lat);
    if key == "area" && !holds {
        return Err(Error::Input(key, "the earthquake is outside of it".into()));
    }
    Ok(a)
}

/// A grid of whole cells that covers `area`; its edges are also edges of cells of
/// `parent`.
fn grid(area: Area, per_degree: u32, parent: Option<(usize, u32)>) -> Result<GridPlan, Error> {
    let n = f64::from(parent.map_or(per_degree, |p| p.1));
    let down = |v: f64| (v * n + 1e-6).floor() / n;
    let up = |v: f64| (v * n - 1e-6).ceil() / n;
    let area = Area {
        west: down(area.west),
        east: up(area.east),
        south: down(area.south),
        north: up(area.north),
    };
    let mut plan = GridPlan {
        area,
        cells_per_degree: per_degree,
        nx: 0,
        ny: 0,
        parent: parent.map(|p| p.0),
    };
    let made: Grid = run::plan_grid(&plan)?;
    (plan.nx, plan.ny) = (made.nx, made.ny);
    Ok(plan)
}

/// `a` without what is nearer to the edge of `around` than `margin` degrees.
fn inside(a: Area, around: &Area, margin: f64) -> Option<Area> {
    let c = Area {
        west: a.west.max(around.west + margin),
        east: a.east.min(around.east - margin),
        south: a.south.max(around.south + margin),
        north: a.north.min(around.north - margin),
    };
    (c.west < c.east && c.south < c.north).then_some(c)
}

/// Adds the grid of the coast, and one or more between it and the outer grid when
/// the cells would shrink by more than [`RATIO`] at once. Returns the area of the
/// finest one.
fn nest(
    grids: &mut Vec<GridPlan>,
    coast: Area,
    (finest, most): (u32, f64),
    cells: impl Fn(&Area, u32) -> f64,
) -> Result<Option<Area>, Error> {
    let outer = grids[0].cells_per_degree;
    let margin = |n: u32| MARGIN / f64::from(n);
    // Room for the grids between on the way in.
    let Some(coast) = inside(coast, &grids[0].area, 2.0 * margin(outer)) else {
        return Ok(None);
    };
    // The finest cells that stay within the limit and divide those outside.
    let Some(finest) = [1, 2, 4]
        .into_iter()
        .map(|k| finest / k)
        .find(|&n| n % outer == 0 && n > outer && cells(&coast, n) <= most)
    else {
        return Ok(None);
    };
    let mut chain = vec![finest];
    while chain[0] / outer > RATIO {
        let next = chain[0];
        let between = (2..=RATIO)
            .rev()
            .map(|k| next / k)
            .find(|n| next % n == 0 && n % outer == 0 && *n > outer);
        match between {
            Some(n) => chain.insert(0, n),
            None => break,
        }
    }
    let last = chain.len() - 1;
    for (k, &n) in chain.iter().enumerate() {
        let parent = grids.len() - 1;
        let around = grids[parent].clone();
        // The grids between are wider by a quarter for each step out.
        let steps = (last - k) as f64;
        let wider = |size: f64| (0.25 * size).max(0.5) * steps;
        let (dx, dy) = (
            wider(coast.east - coast.west),
            wider(coast.north - coast.south),
        );
        let area = Area {
            west: coast.west - dx,
            east: coast.east + dx,
            south: coast.south - dy,
            north: coast.north + dy,
        };
        let Some(area) = inside(area, &around.area, margin(around.cells_per_degree)) else {
            return Ok(None);
        };
        grids.push(grid(area, n, Some((parent, around.cells_per_degree)))?);
    }
    Ok(grids.last().map(|g| g.area))
}

/// The coast of the list that is nearest to the middle of the faults.
fn nearest_coast(source: &Source, area: &Area) -> Option<Area> {
    let (lat, lon) = source.centre;
    COASTS
        .iter()
        .map(|&[west, east, south, north]| {
            let turn = 360.0 * ((lon - (west + east) / 2.0) / 360.0).round();
            let a = Area {
                west: west + turn,
                east: east + turn,
                south,
                north,
            };
            let near = distance(source, lat.clamp(south, north), lon.clamp(a.west, a.east));
            (near, a)
        })
        .filter(|(near, a)| *near <= COAST_KM && inside(*a, area, 0.0).is_some())
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, a)| a)
}

/// About how many steps of the outer grid `setup` will need, before its depths are
/// known: from the deepest water at each latitude in the depths of the whole Earth,
/// or without them from [`DEEPEST_M`] in the narrowest row of cells. A solver may
/// take up to 1.43 times as many when that saves steps on a finer grid, so this is
/// for an estimate of the cost, not for a progress bar.
pub fn estimate_steps(setup: &Setup, depths: Option<&Bathymetry>) -> usize {
    let step_s = setup.step_s.unwrap_or_else(|| {
        let outer = &setup.grids[0];
        let dy = EARTH_RADIUS_M * (1.0 / f64::from(outer.cells_per_degree)).to_radians();
        let rate = |lat: f64, depth_m: f64| {
            model::courant_rate(setup.model, dy * lat.to_radians().cos(), dy, depth_m)
        };
        let rate = match depths.and_then(|d| d.deepest(&outer.area)) {
            Some(rows) => rows
                .iter()
                .map(|&(lat, m)| rate(lat, m))
                .fold(0.0, f64::max),
            None => rate(
                outer.area.south.abs().max(outer.area.north.abs()),
                DEEPEST_M,
            ),
        };
        setup.courant / rate.max(1e-9)
    });
    (setup.duration_s / step_s).ceil().max(1.0) as usize
}
