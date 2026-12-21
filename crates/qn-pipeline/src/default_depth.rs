//! Default focal depths from past seismicity: the depth to hold an event at
//! when its stations cannot resolve the depth, by where it is, in place of
//! one conventional depth for the whole Earth.
//!
//! The method is the International Seismological Centre's default-depth
//! grid (Bondár & Storchak 2011, *Improved location procedures at the
//! International Seismological Centre*, GJI 186, 1220–1244,
//! doi:10.1111/j.1365-246X.2011.05107.x): on a 0.5° × 0.5° grid, the median
//! of all depths in a cell, provided the cell holds at least five events
//! and the 75–25 % quartile range is under 100 km. The bundled grid,
//! `assets/depth/default_depth_0p5.csv.gz`, is built from the USGS ComCat
//! catalogue (public domain) by `tool/data/default_depth/build.py`:
//! earthquakes of M ≥ 4.0 from 1973 to 2025 whose depth does not look fixed
//! (`assets/depth/README.md`).
//!
//! The file is text, gzip-compressed (read through [`qn_velocity::gz`], so a
//! plain copy loads too): `#` comment lines, the header
//! [`HEADER`], then one row per kept cell, its centre in degrees, the median
//! depth in km, the event count and the interquartile range in km. Cell
//! `(i, j)` covers latitudes `[−90 + 0.5 i, −90 + 0.5 (i + 1))` and
//! longitudes `[−180 + 0.5 j, −180 + 0.5 (j + 1))`; the row at 90° N falls in
//! the last row of cells and 180° E is 180° W.
//!
//! [`DefaultDepthGrid::load_default`] gives the bundled grid, compiled into
//! the binary like the travel-time catalogue's manifest
//! ([`qn_velocity::catalog::BUNDLED_CATALOG`]) and parsed once, on first use;
//! [`DefaultDepthGrid::load`] reads another file. [`DefaultDepthGrid::lookup`]
//! answers from the point's own cell, or, when that cell is not in the grid,
//! from its eight neighbours ([`CellSource::Neighbours`]).

use std::collections::HashMap;
use std::path::Path;
use std::sync::OnceLock;

/// The grid's cell size, degrees of latitude and of longitude.
pub const CELL_DEG: f64 = 0.5;

/// Rows of cells, south to north (180° / [`CELL_DEG`]).
pub const N_LAT: usize = 360;

/// Columns of cells, west to east from 180° W (360° / [`CELL_DEG`]).
pub const N_LON: usize = 720;

/// The fewest events a cell — or, for the fallback, a cell's neighbours
/// together — must hold to give a default depth (ISC: five).
pub const MIN_EVENTS: u32 = 5;

/// The interquartile range a default depth must stay under, km (ISC:
/// 100 km). The builder drops wider cells; [`DefaultDepthGrid::lookup`]
/// drops a neighbourhood whose combined spread reaches it.
pub const MAX_IQR_KM: f64 = 100.0;

/// The header line of a grid file, after its `#` comments.
pub const HEADER: &str = "lat_center,lon_center,depth_km,n,iqr_km";

/// The bundled grid's path in the repository, as errors name it.
pub const BUNDLED_PATH: &str = "assets/depth/default_depth_0p5.csv.gz";

/// The bundled grid file (gzip), compiled in.
const BUNDLED_GZ: &[u8] = include_bytes!("../../../assets/depth/default_depth_0p5.csv.gz");

/// The shallowest and deepest depths a grid file may give, km: a little
/// above sea level (foci under high ground) to below the deepest
/// earthquakes.
const DEPTH_RANGE_KM: (f64, f64) = (-10.0, 800.0);

/// How far a cell centre may sit off the grid's centres, cells.
const CENTRE_TOL: f64 = 1e-6;

/// What went wrong reading a default-depth grid.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum DefaultDepthError {
    /// The file could not be read, decompressed or decoded as UTF-8.
    #[error("{origin}: {msg}")]
    Read {
        /// The file.
        origin: String,
        /// What went wrong.
        msg: String,
    },
    /// A line or row does not parse or holds an impossible value.
    #[error("{origin}:{line}: {msg}")]
    Parse {
        /// The file, or `rows` for [`DefaultDepthGrid::from_rows`].
        origin: String,
        /// 1-based line (or row) number; 0 when the whole file is at fault.
        line: usize,
        /// What is wrong.
        msg: String,
    },
}

/// Where a [`DefaultDepth`] came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CellSource {
    /// The point's own cell.
    Cell,
    /// The point's cell is not in the grid: the event-count-weighted median
    /// of the cells around it (the 3 × 3 neighbourhood).
    Neighbours,
}

/// The default depth at a point ([`DefaultDepthGrid::lookup`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DefaultDepth {
    /// Depth, km below sea level.
    pub depth_km: f64,
    /// Events behind it: the cell's, or the neighbours' together.
    pub n: u32,
    /// Interquartile range of those events' depths, km (for
    /// [`CellSource::Neighbours`], see [`DefaultDepthGrid::lookup`]).
    pub iqr_km: f64,
    /// The cell itself, or its neighbours.
    pub source: CellSource,
}

/// One cell of a grid file, as written: its centre and what the events in
/// it give ([`DefaultDepthGrid::from_rows`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GridRow {
    /// Latitude of the cell centre, degrees (−89.75, −89.25, …, 89.75).
    pub lat_center: f64,
    /// Longitude of the cell centre, degrees (−179.75, …, 179.75).
    pub lon_center: f64,
    /// Median depth of the cell's events, km.
    pub depth_km: f64,
    /// Events in the cell.
    pub n: u32,
    /// Interquartile range (Q75 − Q25) of their depths, km.
    pub iqr_km: f64,
}

/// One kept cell, by its index in [`DefaultDepthGrid`].
#[derive(Clone, Copy, Debug, PartialEq)]
struct Cell {
    depth_km: f64,
    n: u32,
    iqr_km: f64,
}

/// A default-depth grid: the cells that have one (see the module docs).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DefaultDepthGrid {
    /// Kept cells by `i * N_LON + j`.
    cells: HashMap<usize, Cell>,
}

/// The cell `(i, j)` holding the point, `i` counted from the south pole and
/// `j` east from 180° W; `None` for a non-finite point or a latitude beyond
/// ±90°. Longitudes outside ±180° wrap; 90° N is in the last row and 180° E
/// is 180° W.
pub fn cell_of(lat: f64, lon: f64) -> Option<(usize, usize)> {
    if !lat.is_finite() || !lon.is_finite() || lat.abs() > 90.0 {
        return None;
    }
    // In range: floor of 0..=360 and of 0..360 (wrapped).
    let i = (((lat + 90.0) / CELL_DEG).floor() as usize).min(N_LAT - 1);
    let wrapped = (lon + 180.0).rem_euclid(360.0);
    let j = ((wrapped / CELL_DEG).floor() as usize).min(N_LON - 1);
    Some((i, j))
}

/// The neighbour of cell `(i, j)` at `(i + di, j + dj)`: the longitude
/// wraps, and across a pole the neighbour is in the same row on the other
/// side of the pole (180° of longitude away).
fn neighbour(i: usize, j: usize, di: isize, dj: isize) -> (usize, usize) {
    let mut ii = i as isize + di;
    let mut jj = j as isize + dj;
    if ii < 0 || ii >= N_LAT as isize {
        ii = ii.clamp(0, N_LAT as isize - 1);
        jj += N_LON as isize / 2;
    }
    (ii as usize, jj.rem_euclid(N_LON as isize) as usize)
}

/// The value at quantile `q` of `sorted` (value, weight) pairs, sorted by
/// value, each value counted `weight` times: the first value whose
/// cumulative weight passes `q` of the total, or the mean of it and the next
/// when it reaches that exactly (so equal weights give the usual median).
fn weighted_quantile(sorted: &[(f64, u32)], q: f64) -> f64 {
    let total: f64 = sorted.iter().map(|&(_, w)| f64::from(w)).sum();
    let target = q * total;
    let mut cum = 0.0;
    for (k, &(v, w)) in sorted.iter().enumerate() {
        cum += f64::from(w);
        if cum > target {
            return v;
        }
        if cum == target {
            return sorted.get(k + 1).map_or(v, |&(next, _)| 0.5 * (v + next));
        }
    }
    sorted.last().map_or(f64::NAN, |&(v, _)| v)
}

impl DefaultDepthGrid {
    /// The bundled grid ([`BUNDLED_PATH`]), decompressed and parsed on the
    /// first call; every call returns the same grid (or the same error).
    pub fn load_default() -> Result<&'static DefaultDepthGrid, DefaultDepthError> {
        static BUNDLED: OnceLock<Result<DefaultDepthGrid, DefaultDepthError>> = OnceLock::new();
        BUNDLED
            .get_or_init(|| Self::from_bytes(BUNDLED_GZ, BUNDLED_PATH))
            .as_ref()
            .map_err(Clone::clone)
    }

    /// The grid file at `path`, gzip or plain text.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, DefaultDepthError> {
        let path = path.as_ref();
        let origin = path.display().to_string();
        let text = qn_velocity::gz::read_to_string(path).map_err(|e| DefaultDepthError::Read {
            origin: origin.clone(),
            msg: e.to_string(),
        })?;
        Self::from_text(&text, &origin)
    }

    /// The grid file `bytes`, gzip or plain text; `origin` names it in errors.
    pub fn from_bytes(bytes: &[u8], origin: &str) -> Result<Self, DefaultDepthError> {
        let read_err = |msg: String| DefaultDepthError::Read {
            origin: origin.to_owned(),
            msg,
        };
        let raw = qn_velocity::gz::decode(Path::new(origin), bytes.to_vec())
            .map_err(|e| read_err(e.to_string()))?;
        let text = String::from_utf8(raw).map_err(|e| read_err(e.to_string()))?;
        Self::from_text(&text, origin)
    }

    /// The grid in `text`, a grid file's contents (see the module docs);
    /// `origin` names it in errors. Every row is checked: five fields, the
    /// centre on the grid, a depth between −10 and 800 km, at least one
    /// event, a non-negative range, each cell once.
    pub fn from_text(text: &str, origin: &str) -> Result<Self, DefaultDepthError> {
        let err = |line: usize, msg: String| DefaultDepthError::Parse {
            origin: origin.to_owned(),
            line,
            msg,
        };
        let mut grid = Self::default();
        let mut header = false;
        for (k, raw) in text.lines().enumerate() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if !header {
                if line != HEADER {
                    return Err(err(k + 1, format!("expected the header `{HEADER}`")));
                }
                header = true;
                continue;
            }
            let fields: Vec<&str> = line.split(',').map(str::trim).collect();
            let [lat, lon, depth, n, iqr] = fields[..] else {
                return Err(err(k + 1, format!("{} fields, expected 5", fields.len())));
            };
            let num = |name: &str, s: &str| {
                s.parse::<f64>()
                    .map_err(|_| err(k + 1, format!("{name} `{s}` is not a number")))
            };
            let row = GridRow {
                lat_center: num("lat_center", lat)?,
                lon_center: num("lon_center", lon)?,
                depth_km: num("depth_km", depth)?,
                n: n.parse::<u32>()
                    .map_err(|_| err(k + 1, format!("n `{n}` is not a count")))?,
                iqr_km: num("iqr_km", iqr)?,
            };
            grid.insert(row).map_err(|msg| err(k + 1, msg))?;
        }
        if !header {
            return Err(err(0, format!("no header `{HEADER}`")));
        }
        Ok(grid)
    }

    /// A grid of `rows`, checked as [`from_text`](Self::from_text) checks a
    /// file's (errors name the origin `rows` and the 1-based row number).
    pub fn from_rows(rows: impl IntoIterator<Item = GridRow>) -> Result<Self, DefaultDepthError> {
        let mut grid = Self::default();
        for (k, row) in rows.into_iter().enumerate() {
            grid.insert(row).map_err(|msg| DefaultDepthError::Parse {
                origin: "rows".to_owned(),
                line: k + 1,
                msg,
            })?;
        }
        Ok(grid)
    }

    /// Adds `row`, or says what is wrong with it.
    fn insert(&mut self, row: GridRow) -> Result<(), String> {
        let GridRow {
            lat_center,
            lon_center,
            depth_km,
            n,
            iqr_km,
        } = row;
        let index = |centre: f64, origin: f64, count: usize, name: &str| {
            let x = (centre - origin) / CELL_DEG - 0.5;
            let i = x.round();
            if !x.is_finite() || (x - i).abs() > CENTRE_TOL || i < 0.0 || i >= count as f64 {
                return Err(format!("{name} {centre} is not a cell centre"));
            }
            Ok(i as usize)
        };
        let i = index(lat_center, -90.0, N_LAT, "lat_center")?;
        let j = index(lon_center, -180.0, N_LON, "lon_center")?;
        let (shallowest, deepest) = DEPTH_RANGE_KM;
        if !(shallowest..=deepest).contains(&depth_km) {
            return Err(format!(
                "depth_km {depth_km} is outside {shallowest}..{deepest}"
            ));
        }
        if n == 0 {
            return Err("n is 0".to_owned());
        }
        if !(iqr_km.is_finite() && iqr_km >= 0.0) {
            return Err(format!("iqr_km {iqr_km} is not a range"));
        }
        let cell = Cell {
            depth_km,
            n,
            iqr_km,
        };
        if self.cells.insert(i * N_LON + j, cell).is_some() {
            return Err(format!("cell {lat_center}, {lon_center} appears twice"));
        }
        Ok(())
    }

    /// Cells in the grid.
    pub fn len(&self) -> usize {
        self.cells.len()
    }

    /// Whether the grid has no cells.
    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }

    /// The default depth at latitude `lat`, longitude `lon` (degrees).
    ///
    /// From the point's cell ([`cell_of`]) when the grid has it. Otherwise
    /// from the grid's cells among its eight neighbours (wrapping in
    /// longitude, and across a pole to the far side of it) when they hold
    /// [`MIN_EVENTS`] events together: the depth is the median of their
    /// depths, each weighted by its event count; `n` is their total; and
    /// `iqr_km` is the larger of their count-weighted mean range and the
    /// count-weighted interquartile range of their depths (how far apart
    /// the cells are), and must stay under [`MAX_IQR_KM`] — neighbours that
    /// disagree, such as a slab's deep cells beside shallow crust, give no
    /// default.
    ///
    /// `None` for a point off the Earth ([`cell_of`]) or with nothing
    /// usable around it.
    pub fn lookup(&self, lat: f64, lon: f64) -> Option<DefaultDepth> {
        let (i, j) = cell_of(lat, lon)?;
        if let Some(c) = self.cells.get(&(i * N_LON + j)) {
            return Some(DefaultDepth {
                depth_km: c.depth_km,
                n: c.n,
                iqr_km: c.iqr_km,
                source: CellSource::Cell,
            });
        }
        let mut around: Vec<Cell> = Vec::with_capacity(8);
        for di in -1..=1 {
            for dj in -1..=1 {
                if (di, dj) == (0, 0) {
                    continue;
                }
                let (ii, jj) = neighbour(i, j, di, dj);
                if let Some(&c) = self.cells.get(&(ii * N_LON + jj)) {
                    around.push(c);
                }
            }
        }
        let n: u32 = around.iter().map(|c| c.n).sum();
        if around.is_empty() || n < MIN_EVENTS {
            return None;
        }
        let mut depths: Vec<(f64, u32)> = around.iter().map(|c| (c.depth_km, c.n)).collect();
        depths.sort_by(|a, b| a.0.total_cmp(&b.0));
        let within = around
            .iter()
            .map(|c| c.iqr_km * f64::from(c.n))
            .sum::<f64>()
            / f64::from(n);
        let between = weighted_quantile(&depths, 0.75) - weighted_quantile(&depths, 0.25);
        let iqr_km = within.max(between);
        if iqr_km >= MAX_IQR_KM {
            return None;
        }
        Some(DefaultDepth {
            depth_km: weighted_quantile(&depths, 0.5),
            n,
            iqr_km,
            source: CellSource::Neighbours,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(lat_center: f64, lon_center: f64, depth_km: f64, n: u32, iqr_km: f64) -> GridRow {
        GridRow {
            lat_center,
            lon_center,
            depth_km,
            n,
            iqr_km,
        }
    }

    fn bundled() -> &'static DefaultDepthGrid {
        DefaultDepthGrid::load_default().expect("the bundled grid parses")
    }

    /// A scratch file under the temporary directory, removed on drop.
    struct TempFile(std::path::PathBuf);

    impl TempFile {
        fn new(name: &str, bytes: &[u8]) -> Self {
            let path = std::env::temp_dir()
                .join(format!("qn-default-depth-{}-{name}", std::process::id()));
            std::fs::write(&path, bytes).unwrap();
            Self(path)
        }
    }

    impl Drop for TempFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    #[test]
    fn the_bundled_grid_loads_once() {
        let grid = bundled();
        assert!(grid.len() > 1000, "{} cells", grid.len());
        assert!(!grid.is_empty());
        assert!(std::ptr::eq(grid, bundled()));
    }

    #[test]
    fn the_hindu_kush_nest_is_intermediate_depth() {
        let d = bundled().lookup(36.5, 70.8).expect("Hindu Kush");
        assert!((180.0..=230.0).contains(&d.depth_km), "{d:?}");
        assert!(d.n >= MIN_EVENTS && d.iqr_km < MAX_IQR_KM, "{d:?}");
    }

    #[test]
    fn the_tonga_slab_is_deep() {
        let d = bundled().lookup(-21.0, -178.0).expect("Tonga");
        assert!(d.depth_km > 300.0, "{d:?}");
    }

    #[test]
    fn east_of_hualien_is_shallow() {
        let d = bundled().lookup(24.0, 121.7).expect("Hualien");
        assert!(d.depth_km < 40.0, "{d:?}");
        assert_eq!(d.source, CellSource::Cell);
    }

    #[test]
    fn the_open_central_pacific_has_none() {
        assert_eq!(bundled().lookup(10.0, -150.0), None);
    }

    #[test]
    fn subduction_zones_off_hokkaido_and_the_philippines_are_crustal_to_upper_slab() {
        for (lat, lon) in [(42.9, 146.5), (13.0, 125.0)] {
            let d = bundled().lookup(lat, lon).expect("seismic region");
            assert!((10.0..=120.0).contains(&d.depth_km), "{lat} {lon}: {d:?}");
        }
    }

    #[test]
    fn every_bundled_cell_meets_the_isc_rule() {
        for c in bundled().cells.values() {
            assert!(c.n >= MIN_EVENTS && c.iqr_km < MAX_IQR_KM, "{c:?}");
            assert!((-10.0..=750.0).contains(&c.depth_km), "{c:?}");
        }
    }

    #[test]
    fn cells_are_half_degree_boxes_with_wrap_and_poles() {
        assert_eq!(cell_of(-90.0, -180.0), Some((0, 0)));
        assert_eq!(cell_of(-89.51, -179.51), Some((0, 0)));
        assert_eq!(cell_of(-89.5, -179.5), Some((1, 1)));
        assert_eq!(cell_of(90.0, 179.99), Some((N_LAT - 1, N_LON - 1)));
        assert_eq!(cell_of(0.0, 180.0), cell_of(0.0, -180.0));
        assert_eq!(cell_of(0.0, 0.0), Some((180, 360)));
        assert_eq!(cell_of(24.0, 121.7), Some((228, 603)));
        assert_eq!(cell_of(10.0, 190.25), cell_of(10.0, -169.75));
        // Just west of 180° W wraps to the last column, also when the
        // wrapped longitude rounds up to 360°.
        assert_eq!(cell_of(10.0, -180.0 - 1e-13), Some((200, N_LON - 1)));
        let next_west = f64::from_bits((-180.0f64).to_bits() + 1);
        assert_eq!(cell_of(10.0, next_west), Some((200, N_LON - 1)));
        assert_eq!(cell_of(90.01, 0.0), None);
        assert_eq!(cell_of(f64::NAN, 0.0), None);
        assert_eq!(cell_of(0.0, f64::INFINITY), None);
    }

    #[test]
    fn a_cell_answers_for_itself() {
        let g = DefaultDepthGrid::from_rows([row(24.25, 121.75, 18.4, 37, 12.5)]).unwrap();
        let d = g.lookup(24.0, 121.5).unwrap();
        assert_eq!(
            d,
            DefaultDepth {
                depth_km: 18.4,
                n: 37,
                iqr_km: 12.5,
                source: CellSource::Cell
            }
        );
        assert_eq!(g.lookup(24.0, 121.6), g.lookup(24.49, 121.99));
        assert_eq!(
            g.lookup(24.5, 121.7).unwrap().source,
            CellSource::Neighbours
        );
        assert_eq!(g.lookup(25.0, 121.7), None);
    }

    #[test]
    fn a_missing_cell_takes_the_weighted_median_of_its_neighbours() {
        // Around the empty cell centred on 10.25, 20.25.
        let g = DefaultDepthGrid::from_rows([
            row(9.75, 19.75, 100.0, 1, 4.0),
            row(10.25, 19.75, 10.0, 2, 2.0),
            row(10.75, 20.75, 20.0, 2, 6.0),
            row(11.25, 20.25, 500.0, 50, 1.0), // two rows up: not a neighbour
        ])
        .unwrap();
        let d = g.lookup(10.3, 20.3).unwrap();
        assert_eq!(d.source, CellSource::Neighbours);
        assert_eq!(d.n, 5);
        // Sorted 10 (2), 20 (2), 100 (1): half of 5 is passed at 20.
        assert_eq!(d.depth_km, 20.0);
        // Between: Q25 = 10, Q75 = 20 (cumulative 4 > 3.75) → 10; within:
        // (4 + 4 + 12) / 5 = 4.
        assert_eq!(d.iqr_km, 10.0);
        // Equal weights split evenly: the mean of the middle two.
        let g = DefaultDepthGrid::from_rows([
            row(9.75, 20.25, 30.0, 5, 0.0),
            row(10.75, 20.25, 40.0, 5, 0.0),
        ])
        .unwrap();
        assert_eq!(g.lookup(10.3, 20.3).unwrap().depth_km, 35.0);
    }

    #[test]
    fn too_few_or_disagreeing_neighbours_give_none() {
        let few = DefaultDepthGrid::from_rows([
            row(9.75, 19.75, 30.0, 2, 1.0),
            row(10.75, 20.75, 32.0, 2, 1.0),
        ])
        .unwrap();
        assert_eq!(few.lookup(10.3, 20.3), None);
        let split = DefaultDepthGrid::from_rows([
            row(9.75, 20.25, 15.0, 20, 5.0),
            row(10.75, 20.25, 210.0, 20, 5.0),
        ])
        .unwrap();
        assert_eq!(split.lookup(10.3, 20.3), None);
        let wide = DefaultDepthGrid::from_rows([row(9.75, 20.25, 60.0, 9, 100.0)]).unwrap();
        assert_eq!(wide.lookup(10.3, 20.3), None);
        assert_eq!(DefaultDepthGrid::default().lookup(10.3, 20.3), None);
    }

    #[test]
    fn neighbours_wrap_at_the_date_line() {
        let g = DefaultDepthGrid::from_rows([row(-20.75, 179.75, 550.0, 12, 30.0)]).unwrap();
        for lon in [-179.9, 180.1, -180.0, 180.0, 179.4] {
            let d = g.lookup(-20.6, lon).unwrap_or_else(|| panic!("{lon}"));
            assert_eq!((d.depth_km, d.n), (550.0, 12), "{lon}");
        }
        assert_eq!(
            g.lookup(-20.6, -179.9).unwrap().source,
            CellSource::Neighbours
        );
        assert_eq!(g.lookup(-20.6, 179.9).unwrap().source, CellSource::Cell);
        assert_eq!(g.lookup(-20.6, -179.4), None);
        assert_eq!(g.lookup(-20.6, 178.9), None);
    }

    #[test]
    fn neighbours_cross_the_poles() {
        // Across the north pole from the cell at 89.75 N, 179.75 W lie the
        // cells around 0.25 E.
        let g = DefaultDepthGrid::from_rows([
            row(89.75, 0.25, 12.0, 6, 3.0),
            row(-89.75, -179.75, 8.0, 6, 3.0),
        ])
        .unwrap();
        let d = g.lookup(90.0, -179.9).unwrap();
        assert_eq!((d.depth_km, d.source), (12.0, CellSource::Neighbours));
        assert_eq!(g.lookup(89.9, 179.9).unwrap().depth_km, 12.0);
        assert_eq!(g.lookup(89.9, -178.9), None);
        let d = g.lookup(-89.9, 0.1).unwrap();
        assert_eq!((d.depth_km, d.source), (8.0, CellSource::Neighbours));
        assert_eq!(g.lookup(-89.9, 1.1), None);
    }

    #[test]
    fn a_file_round_trips_gzip_or_plain() {
        let text = format!(
            "# a comment\n\n{HEADER}\n-20.75,179.75,550.0,12,30.0\n24.25,121.75,18.4,37,12.5\n"
        );
        let gz = TempFile::new("grid.csv.gz", &qn_velocity::gz::compress(text.as_bytes()));
        let plain = TempFile::new("grid.csv", text.as_bytes());
        let expected = DefaultDepthGrid::from_rows([
            row(-20.75, 179.75, 550.0, 12, 30.0),
            row(24.25, 121.75, 18.4, 37, 12.5),
        ])
        .unwrap();
        assert_eq!(DefaultDepthGrid::load(&gz.0).unwrap(), expected);
        assert_eq!(DefaultDepthGrid::load(&plain.0).unwrap(), expected);
        assert_eq!(
            DefaultDepthGrid::from_bytes(text.as_bytes(), "t").unwrap(),
            expected
        );
        let g = DefaultDepthGrid::load(&gz.0).unwrap();
        assert_eq!(g.lookup(-20.6, -179.9).unwrap().depth_km, 550.0);
        assert_eq!(
            DefaultDepthGrid::from_text(&format!("{HEADER}\n"), "t").unwrap(),
            DefaultDepthGrid::default()
        );
    }

    #[test]
    fn unreadable_files_are_read_errors() {
        let missing = std::env::temp_dir().join("qn-default-depth-missing.csv.gz");
        assert!(matches!(
            DefaultDepthGrid::load(&missing),
            Err(DefaultDepthError::Read { .. })
        ));
        assert!(matches!(
            DefaultDepthGrid::from_bytes(&[0x1f, 0x8b, 0, 1, 2], "bad.gz"),
            Err(DefaultDepthError::Read { .. })
        ));
        assert!(matches!(
            DefaultDepthGrid::from_bytes(&[b'#', 0xff, 0xfe], "bad.csv"),
            Err(DefaultDepthError::Read { .. })
        ));
    }

    #[test]
    fn malformed_rows_are_errors_with_their_line() {
        let cases = [
            ("24.25,121.75,18.4,37", "4 fields"),
            ("24.25,121.75,18.4,37,12.5,1", "6 fields"),
            ("24.25,121.75,deep,37,12.5", "depth_km `deep`"),
            ("24.25,121.75,18.4,-3,12.5", "n `-3`"),
            ("24.25,121.75,18.4,3.5,12.5", "n `3.5`"),
            ("24.25,121.75,18.4,0,12.5", "n is 0"),
            ("24.3,121.75,18.4,37,12.5", "lat_center 24.3"),
            ("24.25,121.5,18.4,37,12.5", "lon_center 121.5"),
            ("90.25,121.75,18.4,37,12.5", "lat_center 90.25"),
            ("24.25,180.25,18.4,37,12.5", "lon_center 180.25"),
            ("24.25,121.75,NaN,37,12.5", "depth_km NaN"),
            ("24.25,121.75,900,37,12.5", "depth_km 900"),
            ("24.25,121.75,18.4,37,-1", "iqr_km -1"),
            ("24.25,121.75,18.4,37,inf", "iqr_km inf"),
            ("-20.75,179.75,1,5,1", "appears twice"),
        ];
        for (bad, want) in cases {
            let text = format!("# c\n{HEADER}\n-20.75,179.75,550.0,12,30.0\n{bad}\n");
            match DefaultDepthGrid::from_text(&text, "f.csv") {
                Err(DefaultDepthError::Parse { origin, line, msg }) => {
                    assert_eq!((origin.as_str(), line), ("f.csv", 4), "{bad}");
                    assert!(msg.contains(want), "{bad}: {msg}");
                }
                other => panic!("{bad}: {other:?}"),
            }
        }
        let no_header = DefaultDepthGrid::from_text("# only comments\n", "f.csv").unwrap_err();
        assert!(matches!(
            no_header,
            DefaultDepthError::Parse { line: 0, .. }
        ));
        let wrong_header =
            DefaultDepthGrid::from_text("lat,lon,depth\n1,2,3\n", "f.csv").unwrap_err();
        assert!(matches!(
            wrong_header,
            DefaultDepthError::Parse { line: 1, .. }
        ));
        let err = DefaultDepthGrid::from_rows([
            row(24.25, 121.75, 18.4, 37, 12.5),
            row(24.25, 121.75, 18.4, 0, 12.5),
        ])
        .unwrap_err();
        assert_eq!(
            err,
            DefaultDepthError::Parse {
                origin: "rows".into(),
                line: 2,
                msg: "n is 0".into()
            }
        );
        assert_eq!(err.to_string(), "rows:2: n is 0");
    }
}
