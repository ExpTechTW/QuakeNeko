//! Reader of the depth packs that `tool/data/tsunami/depth.py` writes.
//!
//! A pack holds the mean depth of every cell of a region, in square tiles.
//! Depths are whole levels whose distance grows with the depth. A level is
//! stored as its difference from what its neighbours to the west and south
//! suggest; the differences are sorted into streams by how rough the
//! neighbourhood is, and each tile is one zlib stream.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use flate2::read::ZlibDecoder;
use rayon::prelude::*;

use crate::Error;

const HEADER: usize = 38;
/// Limits of the roughness that part the streams.
const CONTEXTS: [i32; 13] = [1, 2, 3, 4, 6, 8, 11, 14, 18, 24, 32, 48, 80];
const STREAMS: usize = CONTEXTS.len() + 1;
/// Levels lie within ±`LEVELS`.
pub(crate) const LEVELS: i32 = 1024;

pub(crate) struct Pack {
    path: PathBuf,
    pub cells_per_degree: u32,
    /// Cells on a side of a tile.
    pub side: usize,
    cols: usize,
    rows: usize,
    /// The first column, counted from 180° W, and the first row, from 90° S.
    pub first: (i64, i64),
    /// Depth of every level from `-LEVELS`, m.
    pub depths: Vec<f32>,
    /// Where each tile begins in the file, and the end of the last one.
    starts: Vec<u64>,
}

fn damaged(path: &Path, what: &str) -> Error {
    Error::Bathymetry(format!("{}: {what}", path.display()))
}

impl Pack {
    /// Reads the head of a file. `None` when there is no such file.
    pub fn open(path: &Path) -> Result<Option<Self>, Error> {
        let mut file = match File::open(path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let size = file.metadata()?.len();
        let mut head = [0; HEADER];
        file.read_exact(&mut head)
            .map_err(|_| damaged(path, "too short"))?;
        let u16_at = |at: usize| u16::from_le_bytes([head[at], head[at + 1]]);
        let word = |at: usize| [head[at], head[at + 1], head[at + 2], head[at + 3]];
        if &head[..4] != b"QNDP" || u16_at(4) != 1 {
            return Err(damaged(path, "not a depth pack"));
        }
        let cells_per_degree = u32::from(u16_at(6));
        let [side, cols, rows] = [8, 10, 12].map(|at| usize::from(u16_at(at)));
        let [sea, sea_scale, land, land_scale] =
            [14, 18, 22, 26].map(|at| f64::from(f32::from_le_bytes(word(at))));
        let first = [30, 34].map(|at| i64::from(i32::from_le_bytes(word(at))));
        let around = 360 * i64::from(cells_per_degree);
        let fits = |first: i64, tiles: usize, all: i64| {
            first >= 0 && tiles > 0 && first + (tiles * side) as i64 <= all
        };
        if side == 0 || !fits(first[0], cols, around) || !fits(first[1], rows, around / 2) {
            return Err(damaged(path, "impossible size"));
        }
        let mut lengths = vec![0; 4 * cols * rows];
        file.read_exact(&mut lengths)
            .map_err(|_| damaged(path, "too short"))?;
        let mut starts = vec![(HEADER + lengths.len()) as u64];
        for length in lengths.as_chunks::<4>().0 {
            let length = u64::from(u32::from_le_bytes(*length));
            starts.push(starts[starts.len() - 1] + length);
        }
        if starts[starts.len() - 1] != size {
            return Err(damaged(path, "wrong length"));
        }
        let depths = (-LEVELS..=LEVELS)
            .map(|level| {
                let (step, scale) = if level > 0 {
                    (sea, sea_scale)
                } else {
                    (land, land_scale)
                };
                ((f64::from(level) * step).sinh() * scale) as f32
            })
            .collect();
        Ok(Some(Self {
            path: path.to_path_buf(),
            cells_per_degree,
            side,
            cols,
            rows,
            first: (first[0], first[1]),
            depths,
            starts,
        }))
    }

    /// Whether this is the pack in `file`.
    pub fn is(&self, file: &str) -> bool {
        self.path.ends_with(file)
    }

    /// Whether the columns `x` and the rows `y` of the whole Earth lie in the pack.
    pub fn covers(&self, x: (i64, i64), y: (i64, i64)) -> bool {
        let around = 360 * i64::from(self.cells_per_degree);
        let width = (self.cols * self.side) as i64;
        let height = (self.rows * self.side) as i64;
        let west = (x.0 - self.first.0).rem_euclid(around);
        (width == around || west + (x.1 - x.0) < width)
            && y.0 >= self.first.1
            && y.1 < self.first.1 + height
    }

    /// Whether the pack has the whole Earth.
    pub fn is_global(&self) -> bool {
        let half = 180 * self.cells_per_degree as usize;
        self.first == (0, 0) && self.cols * self.side >= 2 * half && self.rows * self.side >= half
    }

    /// Every tile, as (column, row) from the south-west.
    pub fn all(&self) -> Vec<(usize, usize)> {
        (0..self.rows)
            .flat_map(|row| (0..self.cols).map(move |col| (col, row)))
            .collect()
    }

    /// Depth of a level, m, negative on land.
    pub fn depth(&self, level: i16) -> f32 {
        self.depths[(i32::from(level) + LEVELS) as usize]
    }

    /// Bytes of some tiles in the file.
    pub fn bytes(&self, tiles: &[(usize, usize)]) -> u64 {
        let size = |&(col, row): &(usize, usize)| {
            let n = row * self.cols + col;
            self.starts[n + 1] - self.starts[n]
        };
        tiles.iter().map(size).sum()
    }

    /// The levels of some tiles, given as (column, row) from the south-west.
    pub fn read(&self, tiles: &[(usize, usize)]) -> Result<Vec<Vec<i16>>, Error> {
        let mut file = File::open(&self.path)?;
        let packed = tiles
            .iter()
            .map(|&(col, row)| {
                let mut bytes = vec![0; self.bytes(&[(col, row)]) as usize];
                file.seek(SeekFrom::Start(self.starts[row * self.cols + col]))?;
                file.read_exact(&mut bytes)?;
                Ok(bytes)
            })
            .collect::<Result<Vec<_>, std::io::Error>>()?;
        packed
            .par_iter()
            .map(|bytes| decode(bytes, self.side).ok_or_else(|| damaged(&self.path, "bad tile")))
            .collect()
    }
}

/// The levels of one tile, row by row from the south-west.
fn decode(bytes: &[u8], side: usize) -> Option<Vec<i16>> {
    let cells = side * side;
    // Every cell has one byte, and at most two more when its residual is large.
    let most = 4 * STREAMS + 3 * cells;
    let mut raw = Vec::with_capacity(4 * STREAMS + cells + cells / 8);
    ZlibDecoder::new(bytes)
        .take(most as u64 + 1)
        .read_to_end(&mut raw)
        .ok()?;
    let mut streams = [(0, 0); STREAMS];
    let mut at = 4 * STREAMS;
    for (stream, length) in streams.iter_mut().zip(raw.as_chunks::<4>().0) {
        let length = u32::from_le_bytes(*length) as usize;
        *stream = (at, at.checked_add(length)?);
        at = stream.1;
    }
    let mut large = raw.get(at..)?.as_chunks::<2>().0.iter();
    let context: Vec<u8> = (0..=CONTEXTS[CONTEXTS.len() - 1])
        .map(|rough| CONTEXTS.iter().filter(|&&limit| rough >= limit).count() as u8)
        .collect();

    let mut levels = vec![0i16; cells];
    for j in 0..side {
        for i in 0..side {
            let n = j * side + i;
            let level = |n: usize| i32::from(levels[n]);
            let (west, south, corner) = match (i, j) {
                (0, 0) => (0, 0, 0),
                (_, 0) => (level(n - 1), level(n - 1), level(n - 1)),
                (0, _) => (level(n - side), level(n - side), level(n - side)),
                _ => (level(n - 1), level(n - side), level(n - side - 1)),
            };
            let (low, high) = (west.min(south), west.max(south));
            let guess = if corner >= high {
                low
            } else if corner <= low {
                high
            } else {
                west + south - corner
            };
            let rough = (west - corner).abs() + (south - corner).abs();
            let stream =
                &mut streams[usize::from(context[context.len().min(rough as usize + 1) - 1])];
            if stream.0 >= stream.1 {
                return None;
            }
            let folded = i32::from(*raw.get(stream.0)?);
            stream.0 += 1;
            let residual = if folded == 255 {
                i32::from(i16::from_le_bytes(*large.next()?))
            } else {
                (folded >> 1) ^ -(folded & 1)
            };
            let value = guess + residual;
            if value.abs() > LEVELS {
                return None;
            }
            levels[n] = value as i16;
        }
    }
    let used = streams.iter().all(|s| s.0 == s.1) && large.next().is_none();
    used.then_some(levels)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The packs of the repository.
    pub fn folder() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/tsunami")
    }

    /// 400 cells of each pack against the means of the GEBCO grid itself.
    #[test]
    fn the_packs_hold_the_depths_of_gebco() {
        let cells = include_str!("../tests/fixtures/gebco_cells.tsv");
        for (file, per_degree) in [
            ("gebco-2026-4min.bin", 15),
            ("gebco-2026-1min-west-pacific.bin", 60),
        ] {
            let pack = Pack::open(&folder().join(file)).unwrap().unwrap();
            assert_eq!(pack.cells_per_degree, per_degree);
            let all: Vec<_> = (0..pack.rows)
                .flat_map(|r| (0..pack.cols).map(move |c| (c, r)))
                .collect();
            let tiles = pack.read(&all).unwrap();
            let mut checked = 0;
            for line in cells.lines().filter(|l| !l.starts_with('#')) {
                let v: Vec<f64> = line.split('\t').map(|v| v.parse().unwrap()).collect();
                if v[0] != f64::from(per_degree) {
                    continue;
                }
                let x = (v[1] as i64 - pack.first.0) as usize;
                let y = (v[2] as i64 - pack.first.1) as usize;
                let tile = &tiles[y / pack.side * pack.cols + x / pack.side];
                let level = tile[y % pack.side * pack.side + x % pack.side];
                let depth = f64::from(pack.depths[(i32::from(level) + LEVELS) as usize]);
                let most = if v[3] > 0.0 {
                    0.0051 * v[3].hypot(10.0)
                } else {
                    0.0255 * v[3].hypot(10.0)
                };
                assert!((depth - v[3]).abs() <= most + 0.01, "{line}: {depth}");
                checked += 1;
            }
            assert_eq!(checked, 400);
        }
    }

    #[test]
    fn a_missing_pack_is_none_and_a_damaged_one_is_an_error() {
        let dir = crate::testing::folder("pack");
        assert!(Pack::open(&dir.join("none.bin")).unwrap().is_none());
        let good = std::fs::read(folder().join("gebco-2026-4min.bin")).unwrap();
        let path = dir.join("bad.bin");
        std::fs::write(&path, &good[..good.len() - 1]).unwrap();
        assert!(matches!(Pack::open(&path), Err(Error::Bathymetry(_))));
        std::fs::write(&path, b"QNDP").unwrap();
        assert!(matches!(Pack::open(&path), Err(Error::Bathymetry(_))));
        let mut bytes = good;
        let middle = HEADER + 4 * 72 + 5000;
        bytes[middle] ^= 0x55;
        std::fs::write(&path, &bytes).unwrap();
        let pack = Pack::open(&path).unwrap().unwrap();
        assert!(matches!(pack.read(&[(0, 0)]), Err(Error::Bathymetry(_))));
    }
}
