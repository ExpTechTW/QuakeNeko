//! Depth of the sea on any grid, from packs on disk and from GEBCO's server.
//!
//! Three resolutions exist: 4′ for the whole Earth and 1′ for the western
//! Pacific in the packs, and 1′ or 15″ anywhere from the tiles that a
//! [`TileSource`] fetches. The coarsest one that is at least as fine as the
//! grid is taken. The packs hold means; the tiles of 1′ hold every fourth cell of
//! 15″.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use rayon::prelude::*;

use crate::Error;
use crate::grid::{Field, Geometry, Grid};
use crate::pack::Pack;
use crate::setup::Area;
use crate::world::{self, GLOBAL_DEPTH, WEST_PACIFIC_DEPTH};

/// Cells per degree of the resolutions, coarse to fine.
const RESOLUTIONS: [u32; 3] = [15, 60, 240];
/// Cells on a side of a fetched tile.
pub const TILE_CELLS: usize = 1200;
/// Water that nothing joins to the sea and that is smaller than this becomes
/// land, km².
pub(crate) const POND_KM2: f64 = 2000.0;
/// Water is at least this deep, m.
pub(crate) const SHALLOWEST_M: f32 = 1.0;

/// Where the depths of a run came from, for the report.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
pub struct DepthSource {
    /// Name of the data set, such as "GEBCO 2026".
    pub name: String,
    /// Cells per degree of the data the grid was made from.
    pub cells_per_degree: u32,
    /// Cells per degree that the grid needs. When this is more than
    /// `cells_per_degree`, coarser data had to do.
    pub wanted_cells_per_degree: u32,
    /// Why the finer data is not there.
    pub problem: Option<String>,
}

/// A square of [`TILE_CELLS`] × [`TILE_CELLS`] cells. Column 0 begins at
/// 180° W, row 0 at 90° S.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Tile {
    /// 60 or 240.
    pub cells_per_degree: u32,
    pub col: u32,
    pub row: u32,
}

/// Gets depths that the packs do not hold.
pub trait TileSource: Send + Sync {
    /// Elevations of every tile, m, up is positive, row by row from the
    /// south-west. What is fetched is kept in `cache`. `progress` gets bytes done
    /// and bytes in all: always the same bytes in all, which are done only when
    /// every tile is there. The bytes done go back when a tile begins again.
    fn tiles(
        &self,
        tiles: &[Tile],
        cache: &Path,
        progress: &mut dyn FnMut(u64, u64),
        cancel: &AtomicBool,
    ) -> Result<Vec<Vec<i16>>, String>;

    /// Whether `cache` has the tile, so that it need not be fetched.
    fn is_kept(&self, _tile: Tile, _cache: &Path) -> bool {
        false
    }
}

type Formula = Box<dyn Fn(f64, f64) -> f64 + Send + Sync>;

/// The depths this machine has or can get.
pub struct Bathymetry {
    /// Coarse to fine.
    packs: Vec<Pack>,
    cache: PathBuf,
    online: Option<Box<dyn TileSource>>,
    formula: Option<Formula>,
    /// The deepest water in every square degree, m, row by row from 180° W and
    /// 90° S; empty when it cannot be read.
    deepest: OnceLock<Vec<f32>>,
}

impl Bathymetry {
    /// `packs` holds the files that were downloaded once; `cache` keeps what is
    /// fetched for a run. A pack that is not there is left out, and one of the
    /// finer depths also when it is damaged.
    pub fn open(packs: &Path, cache: &Path) -> Result<Self, Error> {
        let global = Pack::open(&packs.join(GLOBAL_DEPTH.file))?;
        let finer = Pack::open(&packs.join(WEST_PACIFIC_DEPTH.file)).ok();
        Ok(Self {
            packs: global.into_iter().chain(finer.flatten()).collect(),
            cache: cache.to_path_buf(),
            online: None,
            formula: None,
            deepest: OnceLock::new(),
        })
    }

    /// Whether the depths of `pack` are there.
    pub(crate) fn has(&self, pack: world::Pack) -> bool {
        self.packs.iter().any(|p| p.is(pack.file))
    }

    /// A sea whose depth at (longitude, latitude) is a formula, for tests.
    pub fn formula(depth: impl Fn(f64, f64) -> f64 + Send + Sync + 'static) -> Self {
        Self {
            packs: Vec::new(),
            cache: PathBuf::new(),
            online: None,
            formula: Some(Box::new(depth)),
            deepest: OnceLock::new(),
        }
    }

    /// Also gets depths from `source`.
    pub fn online(mut self, source: impl TileSource + 'static) -> Self {
        self.online = Some(Box::new(source));
        self
    }

    /// Mean depth of every cell of `grid`, positive down. `progress` gets bytes
    /// done and bytes in all.
    ///
    /// A cell is sea when at least half of it is; its depth is then the mean of
    /// its sea alone, and the height of a cell of land the mean of its land. A
    /// grid finer than the data is interpolated. Closed water of less than
    /// 2000 km² becomes land 1 m high: no wave reaches it, but a gauge or the
    /// coast could be put there. Water is nowhere shallower than 1 m.
    ///
    /// When finer data is needed and cannot be read or fetched, the finest pack
    /// that covers the grid is used, and [`DepthSource`] says so.
    pub fn depth(
        &self,
        grid: &Grid,
        progress: &mut dyn FnMut(u64, u64),
        cancel: &AtomicBool,
    ) -> Result<(Field, DepthSource), Error> {
        if let Some(formula) = &self.formula {
            return Ok((
                Field::from_fn(grid.clone(), formula),
                DepthSource::default(),
            ));
        }
        if grid.geometry != Geometry::Spherical {
            return Err(Error::Input("grid", "not in degrees".into()));
        }
        let wanted = wanted(grid);
        let mut source = DepthSource {
            name: "GEBCO 2026".into(),
            cells_per_degree: wanted,
            wanted_cells_per_degree: wanted,
            problem: None,
        };
        let exact = self
            .exact(grid)
            .map(|pack| Mosaic::from_pack(pack, grid, progress));
        let mosaic = match exact {
            Some(Ok(mosaic)) => mosaic,
            // There is nothing coarser.
            Some(Err(e)) if wanted == RESOLUTIONS[0] => return Err(e),
            _ => match self.fetch(grid, wanted, progress, cancel) {
                Ok(mosaic) => mosaic,
                Err(_) if cancel.load(Ordering::Relaxed) => return Err(Error::Cancelled),
                Err(problem) => {
                    source.problem = Some(problem);
                    let coarser = self
                        .packs
                        .iter()
                        .rev()
                        .filter(|p| p.cells_per_degree < wanted && covers(p, grid));
                    let mut found = Err(Error::Coverage);
                    for pack in coarser {
                        source.cells_per_degree = pack.cells_per_degree;
                        found = Mosaic::from_pack(pack, grid, progress);
                        if found.is_ok() {
                            break;
                        }
                    }
                    found?
                }
            },
        };
        if cancel.load(Ordering::Relaxed) {
            return Err(Error::Cancelled);
        }
        let mut depth = mosaic.sample(grid);
        close_ponds(&mut depth);
        for d in &mut depth.data {
            if *d > 0.0 {
                *d = d.max(SHALLOWEST_M);
            }
        }
        Ok((depth, source))
    }

    /// The pack that has just what `grid` needs.
    fn exact(&self, grid: &Grid) -> Option<&Pack> {
        self.packs
            .iter()
            .find(|p| p.cells_per_degree == wanted(grid) && covers(p, grid))
    }

    /// The deepest water of `area` at each latitude, by whole degrees: the
    /// latitude of a band's side that is nearer to a pole, and the depth, m.
    /// `None` without the depths of the whole Earth.
    pub fn deepest(&self, area: &Area) -> Option<Vec<(f64, f64)>> {
        let cells = self
            .deepest
            .get_or_init(|| self.square_degrees().unwrap_or_default());
        if cells.is_empty() {
            return None;
        }
        let (west, east) = (area.west.floor() as i64, area.east.ceil() as i64);
        let (south, north) = (area.south.floor() as i64, area.north.ceil() as i64);
        let bands = (south.max(-90)..north.min(90)).map(|lat| {
            let row = &cells[(lat + 90) as usize * 360..][..360];
            let deepest = (west..east)
                .map(|lon| row[(lon + 180).rem_euclid(360) as usize])
                .fold(0.0, f32::max);
            let side = (lat as f64).abs().max((lat + 1) as f64);
            (
                side.min(area.south.abs().max(area.north.abs())),
                f64::from(deepest),
            )
        });
        Some(bands.collect())
    }

    fn square_degrees(&self) -> Option<Vec<f32>> {
        let pack = self.packs.iter().find(|p| p.is_global())?;
        let tiles = pack.all();
        let levels = pack.read(&tiles).ok()?;
        let per_degree = pack.cells_per_degree as usize;
        let mut cells = vec![0f32; 360 * 180];
        for (&(col, row), levels) in tiles.iter().zip(&levels) {
            for (n, &level) in levels.iter().enumerate() {
                let x = (col * pack.side + n % pack.side) / per_degree;
                let y = (row * pack.side + n / pack.side) / per_degree;
                // The last tiles may reach beyond the Earth.
                if x < 360 && y < 180 {
                    let cell = &mut cells[y * 360 + x];
                    *cell = cell.max(pack.depth(level));
                }
            }
        }
        Some(cells)
    }

    /// Depth of the sea at a place, m, from the depths of the whole Earth; 0 on
    /// land. `None` without them.
    pub fn water_m(&self, lat: f64, lon: f64) -> Option<f64> {
        if let Some(depth) = &self.formula {
            return Some(depth(lon, lat).max(0.0));
        }
        let pack = self.packs.iter().find(|p| p.is_global())?;
        let per_degree = f64::from(pack.cells_per_degree);
        let cell = |degrees: f64, cells: usize| ((degrees * per_degree) as usize).min(cells - 1);
        let x = cell(
            (lon + 180.0).rem_euclid(360.0),
            pack.cells_per_degree as usize * 360,
        );
        let y = cell(lat + 90.0, pack.cells_per_degree as usize * 180);
        let levels = pack.read(&[(x / pack.side, y / pack.side)]).ok()?;
        let level = levels[0][y % pack.side * pack.side + x % pack.side];
        Some(f64::from(pack.depth(level)).max(0.0))
    }

    /// The tiles that [`Self::depth`] will have to fetch for `grid`.
    pub fn missing_tiles(&self, grid: &Grid) -> Vec<Tile> {
        let Some(online) = &self.online else {
            return Vec::new();
        };
        let cells_per_degree = wanted(grid);
        if cells_per_degree == RESOLUTIONS[0] || self.exact(grid).is_some() {
            return Vec::new();
        }
        tiles(grid, cells_per_degree)
            .into_iter()
            .filter(|&tile| !online.is_kept(tile, &self.cache))
            .collect()
    }

    fn fetch(
        &self,
        grid: &Grid,
        cells_per_degree: u32,
        progress: &mut dyn FnMut(u64, u64),
        cancel: &AtomicBool,
    ) -> Result<Mosaic, String> {
        let online = self
            .online
            .as_ref()
            .filter(|_| cells_per_degree > RESOLUTIONS[0])
            .ok_or("no source of finer data")?;
        let tiles = tiles(grid, cells_per_degree);
        let data = online.tiles(&tiles, &self.cache, progress, cancel)?;
        if data.len() != tiles.len() || data.iter().any(|t| t.len() != TILE_CELLS * TILE_CELLS) {
            return Err("tiles of a wrong size".into());
        }
        Ok(Mosaic {
            cells_per_degree,
            side: TILE_CELLS as i64,
            first: (0, 0),
            tiles: tiles
                .iter()
                .map(|t| (i64::from(t.col), i64::from(t.row)))
                .zip(data)
                .collect(),
            depths: None,
        })
    }
}

/// Cells per degree of the data that `grid` needs.
fn wanted(grid: &Grid) -> u32 {
    let per_degree = 1.0 / grid.step;
    RESOLUTIONS
        .into_iter()
        .find(|&r| f64::from(r) > per_degree - 1e-6)
        .unwrap_or(RESOLUTIONS[RESOLUTIONS.len() - 1])
}

fn covers(pack: &Pack, grid: &Grid) -> bool {
    let (x, y) = Axes::new(grid, pack.cells_per_degree).span();
    pack.covers(x, y)
}

/// The tiles under `grid`.
fn tiles(grid: &Grid, cells_per_degree: u32) -> Vec<Tile> {
    Axes::new(grid, cells_per_degree)
        .tiles((0, 0), TILE_CELLS as i64)
        .into_iter()
        .map(|(col, row)| Tile {
            cells_per_degree,
            col: col as u32,
            row: row as u32,
        })
        .collect()
}

/// For every cell of a grid along one axis: the first cell of the source and the
/// weights of it and the ones that follow.
struct Axis {
    /// First and last cell of the source that is used.
    span: (i64, i64),
    /// Offset from `span.0`, and where the weights begin.
    cells: Vec<(usize, usize)>,
    weights: Vec<f32>,
}

impl Axis {
    /// `centre` is the middle of the first cell and `step` the distance of the
    /// cells, both in cells of the source counted from its edge.
    fn new(centre: f64, step: f64, n: usize, limit: Option<i64>) -> Self {
        let tiny = 1e-6;
        let mut starts = Vec::with_capacity(n);
        let mut weights = Vec::new();
        for k in 0..n {
            let at = centre + k as f64 * step;
            let begin = weights.len();
            let mut first;
            if step >= 1.0 - tiny {
                // The part of each source cell that lies in the cell.
                let (low, high) = (at - step / 2.0, at + step / 2.0);
                first = (low + tiny).floor() as i64;
                let last = (high - tiny).ceil() as i64;
                for cell in first..last {
                    let part = high.min((cell + 1) as f64) - low.max(cell as f64);
                    weights.push((part / step) as f32);
                }
            } else {
                // Between the middles of two source cells.
                first = (at - 0.5).floor() as i64;
                let part = at - 0.5 - first as f64;
                weights.extend([(1.0 - part) as f32, part as f32]);
                if let Some(limit) = limit {
                    if first < 0 {
                        first = 0;
                        weights[begin..].copy_from_slice(&[1.0, 0.0]);
                    } else if first + 1 >= limit {
                        first = limit - 2;
                        weights[begin..].copy_from_slice(&[0.0, 1.0]);
                    }
                }
            }
            starts.push((first, begin));
        }
        let low = starts.first().map_or(0, |s| s.0);
        let high = starts
            .last()
            .map_or(0, |s| s.0 + (weights.len() - s.1) as i64 - 1);
        Self {
            span: (low, high),
            cells: starts
                .into_iter()
                .map(|(first, begin)| ((first - low) as usize, begin))
                .collect(),
            weights,
        }
    }

    fn weights(&self, k: usize) -> (usize, &[f32]) {
        let (first, begin) = self.cells[k];
        let end = self.cells.get(k + 1).map_or(self.weights.len(), |c| c.1);
        (first, &self.weights[begin..end])
    }
}

/// How a grid lies on a source that counts its cells from 180° W and 90° S.
struct Axes {
    x: Axis,
    y: Axis,
    around: i64,
}

impl Axes {
    fn new(grid: &Grid, cells_per_degree: u32) -> Self {
        let per_degree = f64::from(cells_per_degree);
        let step = grid.step * per_degree;
        let around = 360 * i64::from(cells_per_degree);
        Self {
            x: Axis::new((grid.x0 + 180.0) * per_degree, step, grid.nx, None),
            y: Axis::new(
                (grid.y0 + 90.0) * per_degree,
                step,
                grid.ny,
                Some(around / 2),
            ),
            around,
        }
    }

    fn span(&self) -> ((i64, i64), (i64, i64)) {
        (self.x.span, self.y.span)
    }

    /// The tiles of `side` cells, counted from `first`, that hold the source.
    fn tiles(&self, first: (i64, i64), side: i64) -> Vec<(i64, i64)> {
        let (x, y) = self.span();
        let mut cols: Vec<i64> = Vec::new();
        let mut at = x.0;
        while at <= x.1 {
            let col = (at - first.0).rem_euclid(self.around) / side;
            if !cols.contains(&col) {
                cols.push(col);
            }
            at += side - (at - first.0).rem_euclid(self.around) % side;
        }
        ((y.0 - first.1) / side..=(y.1 - first.1) / side)
            .flat_map(|row| cols.iter().map(move |&col| (col, row)))
            .collect()
    }
}

/// Tiles of one resolution.
struct Mosaic {
    cells_per_degree: u32,
    side: i64,
    /// The cell where tile (0, 0) begins, from 180° W and 90° S.
    first: (i64, i64),
    tiles: HashMap<(i64, i64), Vec<i16>>,
    /// Depth of every level of a pack; without it the values are elevations.
    depths: Option<Vec<f32>>,
}

impl Mosaic {
    fn from_pack(
        pack: &Pack,
        grid: &Grid,
        progress: &mut dyn FnMut(u64, u64),
    ) -> Result<Self, Error> {
        let side = pack.side as i64;
        let places = Axes::new(grid, pack.cells_per_degree).tiles(pack.first, side);
        let wanted: Vec<_> = places
            .iter()
            .map(|&(col, row)| (col as usize, row as usize))
            .collect();
        let bytes = pack.bytes(&wanted);
        progress(0, bytes);
        let data = pack.read(&wanted)?;
        progress(bytes, bytes);
        Ok(Self {
            cells_per_degree: pack.cells_per_degree,
            side,
            first: pack.first,
            tiles: places.into_iter().zip(data).collect(),
            depths: Some(pack.depths.clone()),
        })
    }

    /// The depths of row `y` from column `x` on.
    fn row(&self, y: i64, x: i64, out: &mut [f32]) {
        let around = 360 * i64::from(self.cells_per_degree);
        let y = y - self.first.1;
        let mut done = 0;
        while done < out.len() {
            let at = (x + done as i64 - self.first.0).rem_euclid(around);
            let from = (y % self.side * self.side + at % self.side) as usize;
            let n = ((self.side - at % self.side).min(around - at) as usize).min(out.len() - done);
            let tile = &self.tiles[&(at / self.side, y / self.side)][from..from + n];
            let out = &mut out[done..done + n];
            match &self.depths {
                Some(depths) => {
                    for (o, &level) in out.iter_mut().zip(tile) {
                        *o = depths[(i32::from(level) + crate::pack::LEVELS) as usize];
                    }
                }
                None => {
                    for (o, &elevation) in out.iter_mut().zip(tile) {
                        *o = -f32::from(elevation);
                    }
                }
            }
            done += n;
        }
    }

    fn sample(&self, grid: &Grid) -> Field {
        /// What a cell is made of: parts of sea and land, and their depths.
        #[derive(Clone, Copy, Default)]
        struct Sum {
            sea: f32,
            depth: f32,
            land: f32,
            height: f32,
        }
        let axes = Axes::new(grid, self.cells_per_degree);
        let averages = grid.step * f64::from(self.cells_per_degree) >= 1.0 - 1e-6;
        let width = (axes.x.span.1 - axes.x.span.0 + 1) as usize;
        let mut field = Field::new(grid.clone(), 0.0);
        field
            .data
            .par_chunks_mut(grid.nx)
            .enumerate()
            .for_each_init(
                || (vec![0.0; width], vec![Sum::default(); grid.nx]),
                |(line, sums), (j, out)| {
                    sums.fill(Sum::default());
                    let (first, weights) = axes.y.weights(j);
                    for (k, wy) in weights.iter().enumerate().filter(|(_, w)| **w > 0.0) {
                        self.row(axes.y.span.0 + (first + k) as i64, axes.x.span.0, line);
                        for (i, sum) in sums.iter_mut().enumerate() {
                            let (first, weights) = axes.x.weights(i);
                            for (d, wx) in line[first..].iter().zip(weights) {
                                let w = wx * wy;
                                if *d > 0.0 {
                                    sum.sea += w;
                                    sum.depth += w * d;
                                } else {
                                    sum.land += w;
                                    sum.height += w * d;
                                }
                            }
                        }
                    }
                    for (o, s) in out.iter_mut().zip(sums.iter()) {
                        *o = if !averages {
                            s.depth + s.height
                        } else if s.sea >= s.land {
                            s.depth / s.sea
                        } else {
                            s.height / s.land
                        };
                    }
                },
            );
        field
    }
}

/// Turns pieces of water into land that do not touch the edge of the grid and
/// are smaller than [`POND_KM2`].
fn close_ponds(depth: &mut Field) {
    let (nx, ny) = (depth.grid.nx, depth.grid.ny);
    let mut seen: Vec<bool> = depth.data.iter().map(|&d| d <= 0.0).collect();
    let mut stack = Vec::new();
    let mut piece = Vec::new();
    // Follows the water from `start`; `piece` gets its cells while `keep` allows.
    let mut follow = |start: usize, seen: &mut [bool], piece: &mut Vec<usize>, limit: f64| {
        let mut area = 0.0;
        seen[start] = true;
        stack.push(start);
        while let Some(n) = stack.pop() {
            let (i, j) = (n % nx, n / nx);
            if area < limit {
                area += depth.grid.cell_area_m2(j) / 1e6;
                piece.push(n);
            }
            let mut go = |m: usize| {
                if !seen[m] {
                    seen[m] = true;
                    stack.push(m);
                }
            };
            if i > 0 {
                go(n - 1);
            }
            if i + 1 < nx {
                go(n + 1);
            }
            if j > 0 {
                go(n - nx);
            }
            if j + 1 < ny {
                go(n + nx);
            }
        }
        area
    };
    let edge = (0..nx)
        .flat_map(|i| [i, (ny - 1) * nx + i])
        .chain((0..ny).flat_map(|j| [j * nx, j * nx + nx - 1]));
    for n in edge {
        if !seen[n] {
            follow(n, &mut seen, &mut piece, 0.0);
        }
    }
    let mut ponds = Vec::new();
    for n in 0..nx * ny {
        if !seen[n] {
            piece.clear();
            if follow(n, &mut seen, &mut piece, POND_KM2) < POND_KM2 {
                ponds.append(&mut piece);
            }
        }
    }
    for n in ponds {
        depth.data[n] = -1.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn packs() -> Bathymetry {
        Bathymetry::open(&crate::pack::tests::folder(), Path::new("/nonexistent")).unwrap()
    }

    fn get(b: &Bathymetry, grid: &Grid) -> (Field, DepthSource) {
        b.depth(grid, &mut |_, _| {}, &AtomicBool::new(false))
            .unwrap()
    }

    /// Tiles from a formula for the elevation.
    struct Made<F>(F, Arc<Mutex<Vec<Tile>>>);
    impl<F: Fn(f64, f64) -> f64 + Send + Sync> TileSource for Made<F> {
        fn tiles(
            &self,
            tiles: &[Tile],
            _: &Path,
            progress: &mut dyn FnMut(u64, u64),
            _: &AtomicBool,
        ) -> Result<Vec<Vec<i16>>, String> {
            progress(1, 1);
            self.1.lock().unwrap().extend(tiles);
            Ok(tiles
                .iter()
                .map(|t| {
                    let per = f64::from(t.cells_per_degree);
                    let at =
                        |tile: u32, k: usize| (f64::from(tile) * 1200.0 + k as f64 + 0.5) / per;
                    (0..TILE_CELLS * TILE_CELLS)
                        .map(|n| {
                            let x = at(t.col, n % TILE_CELLS) - 180.0;
                            let y = at(t.row, n / TILE_CELLS) - 90.0;
                            (self.0)(x, y).round() as i16
                        })
                        .collect()
                })
                .collect())
        }
    }

    fn made(f: impl Fn(f64, f64) -> f64 + Send + Sync + 'static) -> Bathymetry {
        Bathymetry::open(Path::new("/nonexistent"), Path::new("/nonexistent"))
            .unwrap()
            .online(Made(f, Arc::default()))
    }

    #[test]
    fn known_places_have_their_depth() {
        let b = packs();
        // Pacific basin, Challenger Deep, Tibet.
        let world = Grid::spherical(-180.0, 180.0, -89.0, 89.0, 15).unwrap();
        let (d, source) = get(&b, &world);
        assert_eq!((source.cells_per_degree, source.problem), (15, None));
        let at = |lon, lat| {
            let (i, j) = d.grid.cell(lon, lat).unwrap();
            d.at(i, j)
        };
        assert!((5000.0..6500.0).contains(&at(-160.0, 30.0)));
        assert!((10_000.0..11_000.0).contains(&at(142.2, 11.35)));
        assert!((-101.0..-99.0).contains(&at(88.0, 32.0)));
        // A finer grid of the same place comes from the other pack and agrees.
        let near = Grid::spherical(120.0, 130.0, 20.0, 30.0, 60).unwrap();
        let (fine, source) = get(&b, &near);
        assert_eq!(source.cells_per_degree, 60);
        let mean = |f: &Field, w: f64, s: f64| {
            let cells: Vec<f64> = (0..f.data.len())
                .filter(|n| {
                    let (x, y) = (f.grid.x(n % f.grid.nx), f.grid.y(n / f.grid.nx));
                    x > w && x < w + 2.0 && y > s && y < s + 2.0
                })
                .map(|n| f64::from(f.data[n]))
                .collect();
            cells.iter().sum::<f64>() / cells.len() as f64
        };
        let (a, b) = (mean(&d, 126.0, 22.0), mean(&fine, 126.0, 22.0));
        assert!((a / b - 1.0).abs() < 0.002, "{a} {b}");
    }

    #[test]
    fn a_grid_over_the_date_line_is_the_same_as_its_halves() {
        let b = packs();
        let whole = get(&b, &Grid::spherical(170.0, 190.0, 40.0, 60.0, 15).unwrap()).0;
        let west = get(&b, &Grid::spherical(170.0, 180.0, 40.0, 60.0, 15).unwrap()).0;
        let east = get(
            &b,
            &Grid::spherical(-180.0, -170.0, 40.0, 60.0, 15).unwrap(),
        )
        .0;
        for j in 0..whole.grid.ny {
            let (a, b) = whole.row(j).split_at(150);
            // Ponds at the edge of a half are kept there.
            let same = |a: &[f32], b: &[f32]| a.iter().zip(b).filter(|(a, b)| a != b).count() < 3;
            assert!(same(a, west.row(j)) && same(b, east.row(j)), "row {j}");
        }
    }

    #[test]
    fn a_slope_is_averaged_and_interpolated_exactly() {
        let slope = |x: f64, y: f64| -(1000.0 + 100.0 * (x - 10.0) + 60.0 * (y + 20.0));
        let b = made(slope);
        // 240 to a degree averaged to 100 (not a whole ratio), and interpolated to 480.
        for per_degree in [100, 480] {
            let grid = Grid::spherical(9.0, 11.0, -21.0, -19.0, per_degree).unwrap();
            let (d, source) = get(&b, &grid);
            assert_eq!(source.cells_per_degree, 240);
            for (n, v) in d.data.iter().enumerate() {
                let exact = -slope(grid.x(n % grid.nx), grid.y(n / grid.nx));
                assert!((f64::from(*v) - exact).abs() < 1.01, "{v} {exact}");
            }
        }
    }

    #[test]
    fn a_cell_is_sea_when_half_of_it_is_and_only_its_sea_counts() {
        // Sea of 100 m in the west, land of 700 m from 10.0° + `shift` cells on.
        for (shift, sea) in [(0.4, false), (0.6, true)] {
            let coast = 10.0 + shift / 80.0;
            let b = made(move |x, _| if x < coast { -100.0 } else { 700.0 });
            let grid = Grid::spherical(9.0, 11.0, 1.0, 3.0, 80).unwrap();
            let d = get(&b, &grid).0;
            let (i, j) = grid.cell(10.0 + 0.5 / 80.0, 2.0).unwrap();
            let row = [i - 1, i, i + 1].map(|i| d.at(i, j).round());
            assert_eq!(row, [100.0, if sea { 100.0 } else { -700.0 }, -700.0]);
        }
    }

    #[test]
    fn the_deepest_water_is_found_by_latitude() {
        let b = packs();
        let area = |west, east, south, north| Area {
            west,
            east,
            south,
            north,
        };
        // The Mariana Trench at 11.4° N, across a band that ends inside a degree.
        let rows = b.deepest(&area(140.0, 144.0, 10.0, 12.5)).unwrap();
        let sides: Vec<f64> = rows.iter().map(|r| r.0).collect();
        assert_eq!(sides, [11.0, 12.0, 12.5]);
        assert!((9_500.0..11_000.0).contains(&rows[1].1), "{rows:?}");
        // The Kermadec Trench on both sides of 180°, south of the equator.
        let rows = b.deepest(&area(178.0, 184.0, -32.0, -31.0)).unwrap();
        assert_eq!(rows[0].0, 32.0);
        assert!((9_000.0..10_500.0).contains(&rows[0].1), "{rows:?}");
        // Dry land.
        assert_eq!(
            b.deepest(&area(100.0, 101.0, 45.0, 46.0)).unwrap()[0].1,
            0.0
        );
        assert!(
            Bathymetry::formula(|_, _| 1.0)
                .deepest(&area(0.0, 1.0, 0.0, 1.0))
                .is_none()
        );
    }

    #[test]
    fn only_the_tiles_of_the_grid_are_fetched() {
        let log = Arc::new(Mutex::default());
        let b = Bathymetry::open(Path::new("/nonexistent"), Path::new("/nonexistent"))
            .unwrap()
            .online(Made(|_, _| -10.0, Arc::clone(&log)));
        // 179.9–180.1° E, 0.1–0.2° N: the last and the first column.
        let grid = Grid::spherical(179.9, 180.1, 0.1, 0.2, 240).unwrap();
        let missing = b.missing_tiles(&grid);
        assert!(log.lock().unwrap().is_empty());
        get(&b, &grid);
        assert_eq!(*log.lock().unwrap(), missing);
        let tile = |col, row| Tile {
            cells_per_degree: 240,
            col,
            row,
        };
        assert_eq!(*log.lock().unwrap(), [tile(71, 18), tile(0, 18)]);
        log.lock().unwrap().clear();
        get(
            &b,
            &Grid::spherical(-75.0, -74.0, -30.0, -29.0, 30).unwrap(),
        );
        let tile = Tile {
            cells_per_degree: 60,
            col: 5,
            row: 3,
        };
        assert_eq!(*log.lock().unwrap(), [tile]);
    }

    #[test]
    fn the_sea_has_a_depth_at_a_place() {
        let world = packs();
        let at = |lat, lon| world.water_m(lat, lon).unwrap();
        // The Japan Trench, the deepest place, the same one turn further, Everest.
        assert!((6500.0..8500.0).contains(&at(38.1, 143.95)));
        assert!((10_000.0..11_000.0).contains(&at(11.35, 142.2)));
        assert_eq!(at(11.35, 142.2), at(11.35, 142.2 - 360.0));
        assert_eq!(at(27.99, 86.93), 0.0);
        for (lat, lon) in [(90.0, 180.0), (-90.0, -180.0), (0.0, 360.0)] {
            assert!(at(lat, lon) >= 0.0);
        }
        assert_eq!(made(|_, _| 4000.0).water_m(0.0, 0.0), None);
    }

    #[test]
    fn without_a_network_the_finest_pack_stands_in_and_says_so() {
        struct Offline;
        impl TileSource for Offline {
            fn tiles(
                &self,
                _: &[Tile],
                _: &Path,
                _: &mut dyn FnMut(u64, u64),
                cancel: &AtomicBool,
            ) -> Result<Vec<Vec<i16>>, String> {
                let cancelled = cancel.load(Ordering::Relaxed);
                Err(if cancelled { "cancelled" } else { "no route" }.into())
            }
        }
        let b = packs().online(Offline);
        let hualien = Grid::spherical(121.4, 122.0, 23.5, 24.5, 240).unwrap();
        assert_eq!(b.missing_tiles(&hualien).len(), 1);
        assert_eq!(packs().missing_tiles(&hualien), []);
        // The pack has it.
        let taiwan = Grid::spherical(119.0, 123.0, 21.0, 26.0, 60).unwrap();
        assert_eq!(b.missing_tiles(&taiwan), []);
        let (d, source) = get(&b, &hualien);
        assert_eq!(source.wanted_cells_per_degree, 240);
        assert_eq!(source.cells_per_degree, 60);
        assert_eq!(source.problem.as_deref(), Some("no route"));
        assert!(d.interpolate(121.9, 24.0).unwrap() > 1000.0);
        let chile = Grid::spherical(-73.0, -71.0, -31.0, -29.0, 120).unwrap();
        assert_eq!(get(&b, &chile).1.cells_per_degree, 15);
        let stopped = b.depth(&chile, &mut |_, _| {}, &AtomicBool::new(true));
        assert!(matches!(stopped, Err(Error::Cancelled)));
        let nothing =
            Bathymetry::open(Path::new("/nonexistent"), Path::new("/nonexistent")).unwrap();
        let none = nothing.depth(&chile, &mut |_, _| {}, &AtomicBool::new(false));
        assert!(matches!(none, Err(Error::Coverage)));
    }

    /// The head of the file is good, so it opens.
    #[test]
    fn a_pack_with_damaged_tiles_gives_way_to_the_coarser_one() {
        let folder = std::env::temp_dir().join(format!("qn-tiles-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let whole = crate::pack::tests::folder();
        for pack in [GLOBAL_DEPTH, WEST_PACIFIC_DEPTH] {
            let mut content = std::fs::read(whole.join(pack.file)).unwrap();
            if pack == WEST_PACIFIC_DEPTH {
                content[100_000..].fill(0);
            }
            std::fs::write(folder.join(pack.file), content).unwrap();
        }
        let b = Bathymetry::open(&folder, &folder).unwrap();
        assert!(b.has(WEST_PACIFIC_DEPTH));
        for cells_per_degree in [60, 240] {
            let grid = Grid::spherical(121.4, 122.0, 23.5, 24.5, cells_per_degree).unwrap();
            let source = get(&b, &grid).1;
            assert_eq!(source.cells_per_degree, 15);
            assert!(source.problem.is_some());
        }
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn ponds_become_land_and_bays_and_inland_seas_stay() {
        let grid = Grid::spherical(0.0, 10.0, 0.0, 10.0, 10).unwrap();
        let mut d = Field::new(grid, -50.0);
        *d.at_mut(20, 20) = 5.0; // 124 km²
        *d.at_mut(0, 50) = 5.0; // on the edge
        for n in 0..25 {
            *d.at_mut(60 + n % 5, 60 + n / 5) = 9.0; // 3000 km²
        }
        close_ponds(&mut d);
        assert_eq!(d.at(20, 20), -1.0);
        assert_eq!(d.at(0, 50), 5.0);
        assert!((60..65).all(|i| (60..65).all(|j| d.at(i, j) == 9.0)));
    }

    #[test]
    fn straits_that_carry_tsunamis_are_open_at_four_minutes() {
        let d = get(
            &packs(),
            &Grid::spherical(-180.0, 180.0, -80.0, 85.0, 15).unwrap(),
        )
        .0;
        // A box and one point of the sea on each side of the strait.
        for (name, [w, e, s, n], a, b) in [
            (
                "Tsugaru",
                [139.0, 143.0, 40.0, 43.0],
                (139.3, 41.5),
                (142.5, 41.5),
            ),
            (
                "Soya",
                [140.0, 144.0, 44.5, 47.0],
                (140.8, 45.8),
                (143.3, 45.8),
            ),
            (
                "Akashi",
                [134.6, 135.4, 34.3, 34.8],
                (134.75, 34.65),
                (135.2, 34.5),
            ),
            (
                "Osumi",
                [130.0, 131.5, 30.4, 31.3],
                (130.3, 30.9),
                (131.3, 31.0),
            ),
            (
                "Taiwan",
                [117.0, 122.0, 22.0, 26.0],
                (118.3, 22.8),
                (121.0, 25.4),
            ),
            (
                "Surigao",
                [124.8, 126.2, 9.3, 10.8],
                (126.1, 10.3),
                (125.2, 9.8),
            ),
            (
                "Sunda",
                [104.5, 106.5, -7.0, -5.0],
                (104.7, -6.6),
                (106.1, -5.5),
            ),
            (
                "Lombok",
                [115.3, 116.2, -9.1, -8.0],
                (115.8, -9.0),
                (115.8, -8.1),
            ),
            (
                "Cook",
                [173.5, 175.5, -42.0, -40.3],
                (174.9, -41.8),
                (174.2, -40.5),
            ),
            (
                "Gibraltar",
                [-7.0, -4.0, 35.0, 37.0],
                (-6.5, 35.8),
                (-4.5, 36.0),
            ),
            (
                "Messina",
                [15.0, 16.2, 37.5, 38.6],
                (15.4, 37.7),
                (15.6, 38.5),
            ),
            (
                "Oresund",
                [12.0, 13.2, 55.2, 56.3],
                (12.9, 55.3),
                (12.4, 56.2),
            ),
        ] {
            let start = d.grid.cell(a.0, a.1).unwrap();
            let goal = d.grid.cell(b.0, b.1).unwrap();
            let mut seen = std::collections::HashSet::from([start]);
            let mut stack = vec![start];
            while let Some((i, j)) = stack.pop() {
                for (i, j) in [(i - 1, j), (i + 1, j), (i, j - 1), (i, j + 1)] {
                    let (x, y) = (d.grid.x(i), d.grid.y(j));
                    if x > w && x < e && y > s && y < n && d.at(i, j) > 0.0 && seen.insert((i, j)) {
                        stack.push((i, j));
                    }
                }
            }
            assert!(
                d.at(start.0, start.1) > 0.0 && seen.contains(&goal),
                "{name}"
            );
        }
    }
}
