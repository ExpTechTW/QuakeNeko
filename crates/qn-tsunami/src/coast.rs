//! Coastal results: gauges, zones and the height at the shore.

use std::collections::HashMap;
use std::path::Path;

use serde::Serialize;

use crate::Error;
use crate::grid::Field;
use crate::outcome::{CoastPoint, CoastZone};
use crate::world::read_gzip;

/// A gauge reads a cell of water at most this far away, or two cells when those
/// are larger, km.
const GAUGE_REACH_KM: f64 = 5.0;
/// Water shallower than this may fall dry in the trough of a wave, m.
const GAUGE_DEPTH_M: f32 = 5.0;
/// Green's law is applied from no deeper than this, m. The slope that is left
/// out beyond it is steep and short beside a tsunami, which then does not grow
/// on it as the law says.
const GREEN_DEEPEST_M: f64 = 50.0;
/// Depth at which a model with run-up is read, m.
const READ_DEPTH_M: f64 = 10.0;
/// A cell belongs to a zone whose line is within this and one and a half cells, km.
const ZONE_REACH_KM: f64 = 1.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StationKind {
    Tide,
    /// Pressure gauge on the deep sea floor.
    Dart,
}

/// A place where the sea level is measured.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Station {
    /// `jma-`, `ioc-` or `dart-` and the code of the network.
    pub id: String,
    /// In the language of the country where the network gives it, else English.
    pub name: String,
    /// English name when `name` is not English; empty when it is not known.
    pub name_en: String,
    pub lat: f64,
    pub lon: f64,
    pub kind: StationKind,
    /// ISO 3166-1 alpha-2 code; empty at sea.
    pub country: String,
}

/// A stretch of coast that a warning centre names.
#[derive(Clone, Debug, PartialEq)]
pub struct Zone {
    /// `jma-` or `cwa-` and the code of the zone.
    pub id: String,
    /// In the language of the country.
    pub name: String,
    pub name_en: String,
    pub country: String,
    /// The coast as lines of (longitude, latitude).
    pub lines: Vec<Vec<(f32, f32)>>,
}

/// The lines of a gzip table without its comments, split into columns. `None`
/// when there is no such file.
fn read_table<T>(path: &Path, row: impl Fn(&[&str]) -> Option<T>) -> Result<Option<Vec<T>>, Error> {
    let bad = |what: &str| Error::Bathymetry(format!("{}: {what}", path.display()));
    let Some(bytes) = read_gzip(path)? else {
        return Ok(None);
    };
    let text = String::from_utf8(bytes).map_err(|_| bad("not a text"))?;
    text.lines()
        .filter(|line| !line.starts_with('#'))
        .map(|line| {
            let columns: Vec<&str> = line.split('\t').collect();
            row(&columns).ok_or_else(|| bad(line.get(..40).unwrap_or(line)))
        })
        .collect::<Result<_, _>>()
        .map(Some)
}

impl Station {
    /// Reads the table that `tool/data/tsunami/stations.py` writes.
    pub fn read(path: &Path) -> Result<Option<Vec<Self>>, Error> {
        read_table(path, |columns| {
            let &[id, kind, country, lat, lon, name, name_en] = columns else {
                return None;
            };
            Some(Self {
                id: id.into(),
                name: name.into(),
                name_en: name_en.into(),
                lat: lat.parse().ok()?,
                lon: lon.parse().ok()?,
                kind: match kind {
                    "tide" => StationKind::Tide,
                    "dart" => StationKind::Dart,
                    _ => return None,
                },
                country: country.into(),
            })
        })
    }
}

impl Zone {
    /// Reads the table that `tool/data/tsunami/zones.py` writes.
    pub fn read(path: &Path) -> Result<Option<Vec<Self>>, Error> {
        let line = |text: &str| {
            let (mut x, mut y) = (0, 0);
            let steps = text
                .split(' ')
                .map(|n| n.parse::<i32>().ok())
                .collect::<Option<Vec<_>>>()?;
            let points = steps.as_chunks::<2>().0.iter().map(|[dx, dy]| {
                x += dx;
                y += dy;
                (x as f32 / 1000.0, y as f32 / 1000.0)
            });
            Some(points.collect())
        };
        read_table(path, |columns| {
            let &[id, country, name, name_en, lines] = columns else {
                return None;
            };
            Some(Self {
                id: id.into(),
                name: name.into(),
                name_en: name_en.into(),
                country: country.into(),
                lines: lines.split(';').map(line).collect::<Option<_>>()?,
            })
        })
    }
}

/// The cell of water a gauge reads.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GaugeCell {
    pub level: usize,
    pub i: usize,
    pub j: usize,
    pub distance_km: f64,
}

/// The nearest cell of water of the finest grid that holds the place, at most
/// 5 km or two cells away. A cell shallower than 5 m, which may fall dry, counts as
/// one and a half cells farther. `None` when no grid has water within reach. A cell
/// under a finer grid does not count: that one has the water there, or knows that
/// it is land.
///
/// `depth` has the grids in the order of a run: a finer one after the one around it.
pub fn gauge_cell(depth: &[&Field], lat: f64, lon: f64) -> Option<GaugeCell> {
    depth.iter().enumerate().rev().find_map(|(level, d)| {
        let (i0, j0) = d.grid.cell(lon, lat)?;
        let high = d.grid.dy_m() / 1000.0;
        let wide = (d.grid.dx_m(j0) / 1000.0).max(1e-3);
        let reach = GAUGE_REACH_KM.max(2.0 * high);
        let around = |at: usize, r: f64, n: usize| {
            let r = r.ceil() as usize + 1;
            at.saturating_sub(r)..(at + r + 1).min(n)
        };
        let mut best: Option<(f64, GaugeCell)> = None;
        for j in around(j0, reach / high, d.grid.ny) {
            for i in around(i0, reach / wide, d.grid.nx) {
                let here = d.at(i, j);
                let (x, y) = (d.grid.x(i), d.grid.y(j));
                let under = |f: &&Field| f.grid.step < d.grid.step && f.grid.cell(x, y).is_some();
                if here <= 0.0 || depth[level + 1..].iter().any(under) {
                    continue;
                }
                let distance_km = qn_core::geo::distance_km(lat, lon, y, x);
                let shallow = f64::from(u8::from(here < GAUGE_DEPTH_M));
                let score = distance_km + shallow * 1.5 * high;
                if distance_km <= reach && best.is_none_or(|b| score < b.0) {
                    let cell = GaugeCell {
                        level,
                        i,
                        j,
                        distance_km,
                    };
                    best = Some((score, cell));
                }
            }
        }
        best.map(|b| b.1)
    })
}

/// What the coast needs of one grid.
#[derive(Clone, Copy)]
pub struct CoastInput<'a> {
    /// The sea after the earthquake as the model sees it ([`crate::solver::sea`]).
    pub depth: &'a Field,
    /// How far the earthquake moved the ground, m.
    pub uplift: &'a Field,
    pub max_eta: &'a Field,
    pub arrival_s: &'a Field,
    /// Whether the model floods land; if not, the height at the shore comes from
    /// Green's law.
    pub inundation: bool,
}

/// By how much the highest surface in a coastal cell is multiplied to give the
/// height at the shore.
///
/// - The coast is a wall: Green's law from the depth of the cell, at most 50 m, to
///   1 m, (h / 1 m)^¼. The database of the Japan Meteorological Agency takes the
///   heights of its offshore points to the shore by the same law.
/// - The model floods land: nothing in water of 10 m or less. For its next database
///   the agency plans to read such a model at 1 to 10 m of depth, without the law
///   (16th meeting on tsunami forecast techniques, 2019, document 1-3). A cell that
///   is deeper does not resolve the shore; Green's law takes it from its depth, at
///   most 50 m, to 10 m.
pub fn shore_factor(depth_m: f64, inundation: bool) -> f64 {
    let read = if inundation { READ_DEPTH_M } else { 1.0 };
    (depth_m.clamp(read, GREEN_DEEPEST_M) / read).powf(0.25)
}

/// The height at the shore for every coastal cell: water that has land at one of
/// its four sides, on the finest grid that covers the place. The shore moved with
/// the earthquake, and the height is the one above it: where the coast rose by a
/// metre, water that rose with it is no wave.
pub fn coast_points(grids: &[CoastInput<'_>]) -> Vec<CoastPoint> {
    let mut points = Vec::new();
    for (k, input) in grids.iter().enumerate() {
        let (grid, depth) = (&input.depth.grid, input.depth);
        let land = |i: usize, j: usize| depth.at(i, j) <= 0.0;
        for j in 0..grid.ny {
            for i in 0..grid.nx {
                let coastal = !land(i, j)
                    && ((i > 0 && land(i - 1, j))
                        || (i + 1 < grid.nx && land(i + 1, j))
                        || (j > 0 && land(i, j - 1))
                        || (j + 1 < grid.ny && land(i, j + 1)));
                let (lon, lat) = (grid.x(i), grid.y(j));
                let finer = |other: &CoastInput<'_>| {
                    let other = &other.depth.grid;
                    other.step < grid.step && other.cell(lon, lat).is_some()
                };
                if !coastal || grids.iter().skip(k + 1).any(finer) {
                    continue;
                }
                let factor = shore_factor(f64::from(depth.at(i, j)), input.inundation);
                let arrival = input.arrival_s.at(i, j);
                let above = f64::from(input.max_eta.at(i, j) - input.uplift.at(i, j));
                points.push(CoastPoint {
                    lat,
                    lon,
                    height_m: (above.max(0.0) * factor) as f32,
                    arrival_s: arrival.is_finite().then_some(arrival),
                    cell_km: (grid.dy_m() / 1000.0) as f32,
                });
            }
        }
    }
    points
}

/// A side of a line: its zone, and the longitude and latitude of both ends.
type Side = (usize, [f64; 4]);

/// Sides of the zone lines, sorted into squares of the map.
struct Sides {
    squares: HashMap<(i32, i32), Vec<Side>>,
}

impl Sides {
    const SQUARE_DEG: f64 = 0.25;

    fn new(zones: &[Zone]) -> Self {
        let mut squares: HashMap<_, Vec<_>> = HashMap::new();
        for (z, zone) in zones.iter().enumerate() {
            for side in zone.lines.iter().flat_map(|line| line.windows(2)) {
                let [a, b] = [side[0], side[1]].map(|p| (f64::from(p.0), f64::from(p.1)));
                for x in Self::squares(a.0.min(b.0), a.0.max(b.0)) {
                    for y in Self::squares(a.1.min(b.1), a.1.max(b.1)) {
                        let list = squares.entry((x, y)).or_default();
                        list.push((z, [a.0, a.1, b.0, b.1]));
                    }
                }
            }
        }
        Self { squares }
    }

    fn squares(low: f64, high: f64) -> std::ops::RangeInclusive<i32> {
        (low / Self::SQUARE_DEG).floor() as i32..=(high / Self::SQUARE_DEG).floor() as i32
    }

    /// The zone of the nearest line within `reach_km`.
    fn nearest(&self, lat: f64, lon: f64, reach_km: f64) -> Option<usize> {
        let lon = qn_core::geo::normalize_lon(lon);
        let km = qn_core::geo::EARTH_RADIUS_KM.to_radians();
        let (north, east) = (km, km * lat.to_radians().cos().max(0.01));
        let (dx, dy) = (reach_km / east, reach_km / north);
        let mut best = None;
        let mut least = reach_km;
        for x in Self::squares(lon - dx, lon + dx) {
            for y in Self::squares(lat - dy, lat + dy) {
                for (zone, [ax, ay, bx, by]) in self.squares.get(&(x, y)).into_iter().flatten() {
                    let (ax, ay) = ((ax - lon) * east, (ay - lat) * north);
                    let (sx, sy) = ((bx - lon) * east - ax, (by - lat) * north - ay);
                    let length = sx * sx + sy * sy;
                    let t = if length > 0.0 {
                        (-(ax * sx + ay * sy) / length).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let distance = (ax + t * sx).hypot(ay + t * sy);
                    if distance <= least {
                        least = distance;
                        best = Some(*zone);
                    }
                }
            }
        }
        best
    }
}

/// The height at the shore of every zone that has coastal cells in the grids. A
/// point belongs to the zone with the nearest line.
pub fn coast_zones(zones: &[Zone], points: &[CoastPoint]) -> Vec<CoastZone> {
    let sides = Sides::new(zones);
    let mut of_zone: Vec<Vec<&CoastPoint>> = vec![Vec::new(); zones.len()];
    for p in points {
        let reach = ZONE_REACH_KM + 1.5 * f64::from(p.cell_km);
        if let Some(zone) = sides.nearest(p.lat, p.lon, reach) {
            of_zone[zone].push(p);
        }
    }
    zones
        .iter()
        .zip(of_zone)
        .filter_map(|(zone, points)| {
            let highest = points
                .iter()
                .max_by(|a, b| a.height_m.total_cmp(&b.height_m))?;
            let heights: Vec<f64> = points.iter().map(|p| f64::from(p.height_m)).collect();
            let height_m = zone_height(&heights);
            Some(CoastZone {
                id: zone.id.clone(),
                name: zone.name.clone(),
                name_en: zone.name_en.clone(),
                country: zone.country.clone(),
                height_m,
                class: height_class(&zone.country, height_m).key,
                mean_m: mean_and_deviation(&heights).0,
                max_m: f64::from(highest.height_m),
                max_lat: highest.lat,
                max_lon: highest.lon,
                arrival_s: points
                    .iter()
                    .filter_map(|p| p.arrival_s)
                    .min_by(f32::total_cmp)
                    .map(f64::from),
                points: points.len(),
            })
        })
        .collect()
}

fn mean_and_deviation(values: &[f64]) -> (f64, f64) {
    let n = values.len().max(1) as f64;
    let mean = values.iter().sum::<f64>() / n;
    let square = values.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / n;
    (mean, square.sqrt())
}

/// One height for a whole zone: the mean and two standard deviations of the heights
/// at its coast, without those more than three standard deviations above the mean,
/// and never above the highest that is left. The Japan Meteorological Agency
/// takes the mean and two standard deviations without extreme values for distant
/// tsunamis; it does not say what it holds for extreme.
fn zone_height(heights: &[f64]) -> f64 {
    let (mean, deviation) = mean_and_deviation(heights);
    let usual: Vec<f64> = heights
        .iter()
        .copied()
        .filter(|h| *h <= mean + 3.0 * deviation)
        .collect();
    let (mean, deviation) = mean_and_deviation(&usual);
    let highest = usual.iter().copied().fold(0.0, f64::max);
    (mean + 2.0 * deviation).min(highest)
}

/// A class of heights at the shore. A class says how high the simulated water is; it
/// is not a warning.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct HeightClass {
    /// Stable name: the locales and the picture translate it.
    pub key: &'static str,
    /// Lowest height of the class, m.
    pub from_m: f64,
}

/// The limits of the Japan Meteorological Agency: advisory from 0.2 m, warning above
/// 1 m, major warning above 3 m, in steps of 3, 5 and 10 m.
pub const JAPAN_CLASSES: [HeightClass; 6] = [
    HeightClass {
        key: "jp_under_0_2",
        from_m: 0.0,
    },
    HeightClass {
        key: "jp_0_2_to_1",
        from_m: 0.2,
    },
    HeightClass {
        key: "jp_1_to_3",
        from_m: 1.0,
    },
    HeightClass {
        key: "jp_3_to_5",
        from_m: 3.0,
    },
    HeightClass {
        key: "jp_5_to_10",
        from_m: 5.0,
    },
    HeightClass {
        key: "jp_over_10",
        from_m: 10.0,
    },
];

/// The limits of Taiwan's Central Weather Administration.
pub const TAIWAN_CLASSES: [HeightClass; 4] = [
    HeightClass {
        key: "tw_under_0_3",
        from_m: 0.0,
    },
    HeightClass {
        key: "tw_0_3_to_1",
        from_m: 0.3,
    },
    HeightClass {
        key: "tw_1_to_3",
        from_m: 1.0,
    },
    HeightClass {
        key: "tw_over_3",
        from_m: 3.0,
    },
];

/// The class of a height at the shore on the scale of a country: Taiwan's for `TW`,
/// Japan's elsewhere. A limit belongs to the lower class in Japan ("up to 3 m") and
/// to the higher one in Taiwan ("3 m and more"), but for the advisory of 0.2 m.
pub fn height_class(country: &str, height_m: f64) -> HeightClass {
    let reached = |c: &&HeightClass| match country {
        "TW" => height_m >= c.from_m,
        _ => height_m > c.from_m || (c.from_m < 1.0 && height_m >= c.from_m),
    };
    let classes: &[HeightClass] = match country {
        "TW" => &TAIWAN_CLASSES,
        _ => &JAPAN_CLASSES,
    };
    *classes.iter().rev().find(reached).unwrap_or(&classes[0])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::Grid;

    fn folder() -> std::path::PathBuf {
        crate::pack::tests::folder()
    }

    /// Land west of 121°, water of `depth` east of it.
    fn shelf(per_degree: u32, depth: f64) -> Field {
        let grid = Grid::spherical(120.0, 122.0, 22.0, 24.0, per_degree).unwrap();
        Field::from_fn(grid, |x, _| if x < 121.0 { -20.0 } else { depth })
    }

    #[test]
    fn a_gauge_on_land_reads_the_nearest_water_within_reach() {
        let d = shelf(60, 30.0);
        let g = gauge_cell(&[&d], 23.0 + 0.5 / 60.0, 120.97).unwrap();
        assert!((d.grid.x(g.i) - (121.0 + 0.5 / 60.0)).abs() < 1e-9, "{g:?}");
        assert!((g.distance_km - 0.0383 * 111.195 * 23f64.to_radians().cos()).abs() < 0.01);
        assert!(gauge_cell(&[&d], 23.0, 120.9).is_none());
        // Two cells of 4′ are farther than 5 km.
        assert!(gauge_cell(&[&shelf(15, 30.0)], 23.0, 120.9).is_some());
        assert!(gauge_cell(&[&d], 30.0, 121.0).is_none());
    }

    #[test]
    fn a_gauge_avoids_water_that_falls_dry_and_takes_the_finest_grid() {
        let mut fine = shelf(240, 30.0);
        let row = fine.grid.cell(121.0, 23.0).unwrap().1;
        let first = fine.grid.cell(121.0 + 0.5 / 240.0, 23.0).unwrap().0;
        for j in row - 9..row + 9 {
            *fine.at_mut(first, j) = 2.0;
        }
        let coarse = shelf(15, 500.0);
        let g = gauge_cell(&[&coarse, &fine], 23.0, 120.999).unwrap();
        assert_eq!((g.level, g.i), (1, first + 1));
        // Without a deeper cell near by the shallow one has to do.
        let shallow = shelf(240, 2.0);
        assert_eq!(gauge_cell(&[&shallow], 23.0, 120.999).unwrap().i, first);
        // Where the fine grid has no water, the coarse one answers from beside it. The
        // cells under the fine grid hold no water of their own.
        let land = Field::from_fn(
            Grid::spherical(120.0, 121.25, 22.0, 24.0, 240).unwrap(),
            |_, _| -20.0,
        );
        let g = gauge_cell(&[&coarse, &land], 23.0, 121.24).unwrap();
        assert_eq!(g.level, 0);
        assert!(coarse.grid.x(g.i) > 121.25, "{g:?}");
        assert!(gauge_cell(&[&coarse, &land], 23.0, 120.999).is_none());
    }

    #[test]
    fn the_shore_is_higher_by_greens_law_up_to_its_limits() {
        assert_eq!(shore_factor(16.0, false), 2.0);
        assert_eq!(shore_factor(3000.0, false), shore_factor(50.0, false));
        assert_eq!(shore_factor(0.5, false), 1.0);
        assert_eq!(shore_factor(8.0, true), 1.0);
        assert!((shore_factor(20.0, true) - 2f64.powf(0.25)).abs() < 1e-12);
    }

    fn input<'a>([d, uplift, eta, arrival]: [&'a Field; 4]) -> CoastInput<'a> {
        CoastInput {
            depth: d,
            uplift,
            max_eta: eta,
            arrival_s: arrival,
            inundation: false,
        }
    }

    #[test]
    fn every_place_of_the_coast_is_taken_once_from_the_finest_grid() {
        let coarse = shelf(15, 16.0);
        let grid = Grid::spherical(120.8, 121.2, 22.8, 23.2, 60).unwrap();
        let fine = Field::from_fn(grid, |x, _| if x < 121.0 { -20.0 } else { 16.0 });
        let of = |f: &Field, v| Field::new(f.grid.clone(), v);
        let still = [of(&coarse, 0.0), of(&fine, 0.0)];
        let (eta, arrival) = (of(&coarse, 0.5), of(&coarse, f32::NAN));
        let (fine_eta, fine_arrival) = (of(&fine, 0.25), of(&fine, 600.0));
        let points = coast_points(&[
            input([&coarse, &still[0], &eta, &arrival]),
            input([&fine, &still[1], &fine_eta, &fine_arrival]),
        ]);
        let (a, b): (Vec<CoastPoint>, Vec<CoastPoint>) =
            points.iter().partition(|p| p.cell_km > 5.0);
        // 30 rows of 4′, 6 of them under the fine grid with its 24 rows.
        assert_eq!((a.len(), b.len()), (24, 24));
        assert!(a.iter().all(|p| p.height_m == 1.0 && p.arrival_s.is_none()));
        assert!(
            b.iter()
                .all(|p| p.height_m == 0.5 && p.arrival_s == Some(600.0))
        );
    }

    #[test]
    fn a_height_is_above_the_ground_that_the_earthquake_moved() {
        let depth = shelf(15, 16.0);
        let of = |v| Field::new(depth.grid.clone(), v);
        let (eta, arrival) = (of(1.3), of(f32::NAN));
        for (uplift, height) in [(0.0, 2.6), (1.2, 0.2), (2.0, 0.0), (-0.5, 3.6)] {
            let points = coast_points(&[input([&depth, &of(uplift), &eta, &arrival])]);
            assert!(!points.is_empty());
            assert!(points.iter().all(|p| (p.height_m - height).abs() < 1e-5));
        }
    }

    fn zone(id: &str, country: &str, lines: Vec<Vec<(f32, f32)>>) -> Zone {
        Zone {
            id: id.into(),
            name: id.into(),
            name_en: String::new(),
            country: country.into(),
            lines,
        }
    }

    fn point(lat: f64, lon: f64, height_m: f32) -> CoastPoint {
        CoastPoint {
            lat,
            lon,
            height_m,
            arrival_s: Some(1000.0 - height_m),
            cell_km: 0.5,
        }
    }

    #[test]
    fn a_point_belongs_to_the_nearest_zone_within_reach() {
        let zones = [
            zone("south", "TW", vec![vec![(121.0, 22.0), (121.0, 23.0)]]),
            zone("north", "TW", vec![vec![(121.0, 23.0), (121.0, 24.0)]]),
            zone("empty", "TW", vec![vec![(125.0, 23.0), (125.0, 24.0)]]),
        ];
        let points = [
            point(22.5, 121.01, 1.0),
            point(22.99, 121.01, 2.0),
            point(23.01, 121.01, 0.4),
            point(23.5, 121.03, 9.0), // 3 km off the coast
            point(23.5, 121.01 - 360.0, 0.2),
        ];
        let found = coast_zones(&zones, &points);
        assert_eq!(found.len(), 2);
        assert_eq!((found[0].points, found[1].points), (2, 2));
        assert_eq!((found[0].max_m, found[0].max_lat), (2.0, 22.99));
        assert_eq!(found[0].arrival_s, Some(998.0));
        assert_eq!(found[0].class, "tw_1_to_3");
        assert!((found[1].mean_m - 0.3).abs() < 1e-6);
    }

    #[test]
    fn one_extreme_place_does_not_make_the_height_of_a_zone() {
        // 0.8 and 1.2 m by turns: mean 1 m, deviation 0.2 m.
        let mut heights: Vec<f64> = (0..100).map(|k| 0.8 + 0.4 * f64::from(k % 2)).collect();
        assert!((zone_height(&heights) - 1.2).abs() < 1e-9);
        heights.push(15.0);
        assert!((zone_height(&heights) - 1.2).abs() < 1e-9);
        assert_eq!(zone_height(&[0.7]), 0.7);
        // An even spread from 0 to 1 m: 0.5 + 2/√12, held to the highest.
        let even: Vec<f64> = (0..=1000).map(|k| f64::from(k) / 1000.0).collect();
        assert_eq!(zone_height(&even), 1.0);
        let steep: Vec<f64> = (0..1000).map(|k| (f64::from(k) / 1000.0).powi(4)).collect();
        assert!((zone_height(&steep) - (0.2 + 2.0 * (1.0f64 / 9.0 - 0.04).sqrt())).abs() < 2e-3);
    }

    #[test]
    fn the_limits_of_the_classes_are_those_of_the_agencies() {
        let class = |country, h| height_class(country, h).key;
        assert_eq!(class("JP", 0.19), "jp_under_0_2");
        assert_eq!(class("JP", 0.2), "jp_0_2_to_1");
        assert_eq!(class("JP", 1.0), "jp_0_2_to_1");
        assert_eq!(class("JP", 3.0), "jp_1_to_3");
        assert_eq!(class("JP", 3.01), "jp_3_to_5");
        assert_eq!(class("JP", 12.0), "jp_over_10");
        assert_eq!(class("TW", 0.29), "tw_under_0_3");
        assert_eq!(class("TW", 1.0), "tw_1_to_3");
        assert_eq!(class("TW", 3.0), "tw_over_3");
        assert_eq!(class("", 0.0), "jp_under_0_2");
    }

    #[test]
    fn the_tables_hold_the_known_places() {
        let stations = Station::read(&folder().join("stations.tsv.gz"))
            .unwrap()
            .unwrap();
        let find = |id: &str| stations.iter().find(|s| s.id == id).unwrap();
        let hualien = find("ioc-thua");
        assert_eq!(
            (hualien.name.as_str(), hualien.name_en.as_str()),
            ("花蓮", "Hualien")
        );
        assert_eq!(hualien.country, "TW");
        assert_eq!(find("jma-OF").name, "大船渡");
        assert_eq!(find("dart-21413").kind, StationKind::Dart);
        let ids: std::collections::HashSet<_> = stations.iter().map(|s| &s.id).collect();
        assert_eq!(ids.len(), stations.len());
        assert!(
            stations
                .iter()
                .all(|s| s.lat.abs() <= 90.0 && s.lon.abs() <= 180.0)
        );

        let zones = Zone::read(&folder().join("zones.tsv.gz")).unwrap().unwrap();
        let sides = Sides::new(&zones);
        for (lat, lon, id) in [
            (23.98, 121.63, "cwa-east"),
            (24.60, 121.87, "cwa-northeast"),
            (25.15, 121.75, "cwa-north"),
            (22.75, 121.19, "cwa-southeast"),
            (22.61, 120.26, "cwa-southwest"),
            (24.29, 120.50, "cwa-strait"),
            (23.56, 119.56, "cwa-strait"),
            (39.02, 141.76, "jma-210"),
            (33.48, 135.76, "jma-530"),
            (26.21, 127.66, "jma-800"),
        ] {
            let zone = sides.nearest(lat, lon, 4.0).map(|z| zones[z].id.as_str());
            assert_eq!(zone, Some(id), "{lat} {lon}");
        }
    }

    /// The coast of the 4′ pack lies on the lines of the zones.
    #[test]
    fn every_zone_finds_coastal_cells_on_a_coarse_grid() {
        let world = crate::World::open(&folder(), Path::new("/nonexistent")).unwrap();
        let grid = Grid::spherical(118.0, 155.0, 20.0, 47.0, 60).unwrap();
        let stop = std::sync::atomic::AtomicBool::new(false);
        let (depth, _) = world
            .bathymetry
            .depth(&grid, &mut |_, _| {}, &stop)
            .unwrap();
        let eta = Field::new(grid.clone(), 1.0);
        let still = Field::new(grid.clone(), 0.0);
        let points = coast_points(&[input([&depth, &still, &eta, &eta])]);
        let found = coast_zones(&world.zones, &points);
        let missing: Vec<_> = world
            .zones
            .iter()
            .filter(|z| !found.iter().any(|f| f.id == z.id))
            .map(|z| &z.id)
            .collect();
        assert!(missing.is_empty(), "{missing:?}");
        // Taiwan's main island and the islands have some 1600 km of coast.
        let taiwan: usize = found
            .iter()
            .filter(|z| z.country == "TW")
            .map(|z| z.points)
            .sum();
        assert!((500..2500).contains(&taiwan), "{taiwan}");
    }
}
