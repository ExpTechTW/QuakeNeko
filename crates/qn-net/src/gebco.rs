//! Depths of the sea from GEBCO's public OPeNDAP server.
//!
//! The GEBCO_2026 grid (GEBCO Compilation Group, 2026, public domain) has 15″ cells. The server of the Centre for Environmental Data Analysis gives any
//! part of it, also every n-th cell, as DAP2 binary: a text header, then the
//! elevations as big-endian 32-bit numbers, then the latitudes and longitudes.
//!
//! It is fetched in square tiles that are kept on disk, so that a place is fetched
//! once.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, SystemTime};

use flate2::Compression;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;

use crate::download::{SILENCE, agent, get, write_whole};

/// The grid on the server, without the ending that asks for the binary form.
pub const GEBCO_URL: &str = "https://dap.ceda.ac.uk/thredds/dodsC/bodc/gebco/global/gebco_2026/ice_surface_elevation/netcdf/GEBCO_2026.nc";
/// Cells on a side of a tile.
pub const TILE_CELLS: usize = 1200;

const CELLS: usize = TILE_CELLS * TILE_CELLS;
/// Cells per degree of the grid.
const GRID: u32 = 240;
/// Longest text before the data.
const MAX_HEADER: usize = 4096;
/// Bytes after the header: two lengths before each of three lists.
const DATA_BYTES: usize = 3 * 8 + 4 * CELLS + 2 * 8 * TILE_CELLS;
/// About what the server sends for a tile, bytes.
pub const TILE_BYTES: u64 = DATA_BYTES as u64;
/// Elevations outside this are no elevations, m.
const ELEVATIONS: std::ops::RangeInclusive<i32> = -11_500..=9_000;
/// Requests at the same time: more is not polite to a public server.
const AT_ONCE: usize = 3;
/// Pauses before another attempt, s.
const PAUSES: [u64; 3] = [1, 3, 9];
/// Time between two reports of the progress and looks at the cancel flag.
const TICK: Duration = Duration::from_millis(100);

/// A square of [`TILE_CELLS`] × [`TILE_CELLS`] cells. Column 0 begins at 180° W, row
/// 0 at 90° S.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GebcoTile {
    /// 240, the grid itself in tiles of 5°, or 60, every fourth cell in tiles of
    /// 20°.
    pub cells_per_degree: u32,
    pub col: u32,
    pub row: u32,
}

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum GebcoError {
    #[error("cancelled")]
    Cancelled,
    #[error("there is no tile {0:?}")]
    NoTile(GebcoTile),
    #[error("GEBCO's server: {0}")]
    Server(String),
    /// There was no connection, or every one broke off or fell silent.
    #[error("GEBCO's server: {0}")]
    Connection(String),
    #[error("GEBCO's server gave something else than the tile: {0}")]
    Reply(&'static str),
}

impl GebcoTile {
    /// Every how many cells of the grid one is taken.
    fn stride(self) -> usize {
        (GRID / self.cells_per_degree) as usize
    }

    fn exists(self) -> bool {
        let tiles = |degrees: u32| degrees * self.cells_per_degree / TILE_CELLS as u32;
        matches!(self.cells_per_degree, 60 | GRID) && self.col < tiles(360) && self.row < tiles(180)
    }

    /// Row or column of the grid of cell `k` of the tile. One of the middle cells
    /// stands for the cells that are left out.
    fn index(self, tile: u32, k: usize) -> usize {
        (tile as usize * TILE_CELLS + k) * self.stride() + self.stride() / 2
    }

    fn url(self, grid: &str) -> String {
        let range = |tile| {
            let (first, last) = (self.index(tile, 0), self.index(tile, TILE_CELLS - 1));
            format!("%5B{first}:{}:{last}%5D", self.stride())
        };
        format!(
            "{grid}.dods?elevation{}{}",
            range(self.row),
            range(self.col)
        )
    }

    fn path(self, cache: &Path) -> PathBuf {
        let Self {
            cells_per_degree,
            col,
            row,
        } = self;
        cache.join(format!(
            "gebco-2026/{cells_per_degree}-{col:02}-{row:02}.tile"
        ))
    }

    /// Whether the tile is in the folder `cache`.
    pub fn is_kept(self, cache: &Path) -> bool {
        self.path(cache).is_file()
    }

    /// Reads the answer of the server.
    fn parse(self, body: &[u8]) -> Result<Vec<i16>, GebcoError> {
        parse_dap(body, TILE_CELLS, TILE_CELLS, |j, i| {
            let degrees = |n: usize| (n as f64 + 0.5) / f64::from(GRID);
            (
                degrees(self.index(self.row, j)) - 90.0,
                degrees(self.index(self.col, i)) - 180.0,
            )
        })
    }
}

/// The elevations of a DAP2 answer with `ny` × `nx` cells, row by row from the
/// south. `place` tells the latitude and longitude that a row and column must have.
fn parse_dap(
    body: &[u8],
    ny: usize,
    nx: usize,
    place: impl Fn(usize, usize) -> (f64, f64),
) -> Result<Vec<i16>, GebcoError> {
    const MARK: &[u8] = b"\nData:\n";
    let wrong = GebcoError::Reply;
    let head = &body[..body.len().min(MAX_HEADER)];
    let end = head
        .windows(MARK.len())
        .position(|w| w == MARK)
        .ok_or(wrong("no header"))?;
    let shape = format!("Int16 elevation[lat = {ny}][lon = {nx}];");
    if !String::from_utf8_lossy(&head[..end]).contains(&shape) {
        return Err(wrong("another shape"));
    }
    let mut rest = &body[end + MARK.len()..];
    let mut list = |n: usize, size: usize| {
        let length = u32::try_from(n).map_or([0; 4], u32::to_be_bytes);
        let (lengths, more) = rest.split_at_checked(8)?;
        let (values, more) = more.split_at_checked(n * size)?;
        rest = more;
        (lengths[..4] == length && lengths[4..] == length).then_some(values)
    };
    let cells = list(ny * nx, 4).ok_or(wrong("elevations cut short"))?;
    let lat = list(ny, 8).ok_or(wrong("latitudes cut short"))?;
    let lon = list(nx, 8).ok_or(wrong("longitudes cut short"))?;
    if !rest.is_empty() {
        return Err(wrong("more than the tile"));
    }
    let at = |list: &[u8], n: usize, exact: f64| {
        let value = f64::from_be_bytes(list.as_chunks::<8>().0[n]);
        (value - exact).abs() < 1e-6
    };
    if !(0..ny).all(|j| at(lat, j, place(j, 0).0)) || !(0..nx).all(|i| at(lon, i, place(0, i).1)) {
        return Err(wrong("another place"));
    }
    cells
        .as_chunks::<4>()
        .0
        .iter()
        .map(|bytes| {
            let value = i32::from_be_bytes(*bytes);
            i16::try_from(value)
                .ok()
                .filter(|_| ELEVATIONS.contains(&value))
        })
        .collect::<Option<_>>()
        .ok_or(wrong("impossible elevations"))
}

const TILE_MARK: &[u8; 8] = b"QNGT\x01\0\0\0";

/// A tile for the disk: differences from the west, low bytes then high bytes,
/// compressed.
fn pack(cells: &[i16]) -> std::io::Result<Vec<u8>> {
    let mut planes = vec![0; 2 * cells.len()];
    let (low, high) = planes.split_at_mut(cells.len());
    let mut before = 0i16;
    for ((cell, low), high) in cells.iter().zip(low).zip(high) {
        let step = cell.wrapping_sub(before);
        before = *cell;
        // Folded so that small steps of both signs have a high byte of 0.
        [*low, *high] = ((step << 1) ^ (step >> 15)).to_le_bytes();
    }
    let mut out = ZlibEncoder::new(TILE_MARK.to_vec(), Compression::new(6));
    out.write_all(&planes)?;
    out.finish()
}

/// The cells of a tile from the disk; `None` when it is damaged.
fn unpack(bytes: &[u8]) -> Option<Vec<i16>> {
    let packed = bytes.strip_prefix(TILE_MARK)?;
    let mut planes = Vec::with_capacity(2 * CELLS + 1);
    let read = ZlibDecoder::new(packed)
        .take(2 * CELLS as u64 + 1)
        .read_to_end(&mut planes);
    if read.ok()? != 2 * CELLS {
        return None;
    }
    let (low, high) = planes.split_at(CELLS);
    let mut before = 0i16;
    let cells = low.iter().zip(high).map(|(low, high)| {
        let folded = u16::from_le_bytes([*low, *high]);
        let step = (folded >> 1) as i16 ^ -((folded & 1) as i16);
        before = before.wrapping_add(step);
        before
    });
    Some(cells.collect())
}

/// A client of the server.
#[derive(Clone, Debug)]
pub struct Gebco {
    url: String,
    agent: ureq::Agent,
    pauses: [Duration; PAUSES.len()],
}

impl Default for Gebco {
    fn default() -> Self {
        Self::new(GEBCO_URL)
    }
}

/// What the threads that fetch have in common.
struct Shared {
    client: Gebco,
    tiles: Vec<GebcoTile>,
    next: AtomicUsize,
    /// Bytes that are there of every tile.
    done: Vec<AtomicU64>,
    stop: AtomicBool,
}

impl Gebco {
    /// A client for the grid at `url`, as [`GEBCO_URL`].
    pub fn new(url: &str) -> Self {
        Self {
            url: url.to_string(),
            agent: agent(SILENCE),
            pauses: PAUSES.map(Duration::from_secs),
        }
    }

    /// The same client with other pauses before a new attempt, for tests.
    pub fn with_pauses(mut self, pause: Duration) -> Self {
        self.pauses = [pause; PAUSES.len()];
        self
    }

    /// The same client with another time without a byte after which an attempt
    /// ends, for tests.
    pub fn with_silence(mut self, silence: Duration) -> Self {
        self.agent = agent(silence);
        self
    }

    /// Elevations of every tile, m, up is positive, row by row from the south-west.
    ///
    /// Tiles in the folder `cache` are read from there, the others fetched, three at
    /// a time, and kept there. The time a file was modified is that of its last use.
    /// `progress` gets bytes done and bytes in all of what is fetched, about ten times
    /// a second. A tile is tried four times, and its bytes count from 0 again each
    /// time; all bytes are done only when every tile is good. After `cancel` this
    /// returns within a tenth of a second.
    pub fn tiles(
        &self,
        tiles: &[GebcoTile],
        cache: &Path,
        progress: &mut dyn FnMut(u64, u64),
        cancel: &AtomicBool,
    ) -> Result<Vec<Vec<i16>>, GebcoError> {
        if let Some(tile) = tiles.iter().find(|t| !t.exists()) {
            return Err(GebcoError::NoTile(*tile));
        }
        let mut cells: Vec<Option<Vec<i16>>> = Vec::with_capacity(tiles.len());
        for tile in tiles {
            if cancel.load(Ordering::Relaxed) {
                return Err(GebcoError::Cancelled);
            }
            let path = tile.path(cache);
            let kept = std::fs::read(&path).ok().and_then(|b| unpack(&b));
            if kept.is_some() {
                // One that cannot be marked only goes earlier.
                let _ = std::fs::File::options()
                    .write(true)
                    .open(&path)
                    .and_then(|file| file.set_modified(SystemTime::now()));
            }
            cells.push(kept);
        }
        let missing: Vec<usize> = (0..tiles.len()).filter(|&n| cells[n].is_none()).collect();
        if !missing.is_empty() {
            let wanted = missing.iter().map(|&n| tiles[n]).collect();
            self.fetch(wanted, progress, cancel, &mut |k, body| {
                let path = tiles[missing[k]].path(cache);
                let kept = pack(&body).and_then(|bytes| write_whole(&path, &bytes));
                if let Err(e) = kept {
                    log::warn!("gebco: {} is not kept: {e}", path.display());
                }
                cells[missing[k]] = Some(body);
            })?;
        }
        Ok(cells.into_iter().flatten().collect())
    }

    /// Fetches tiles side by side and hands each one over with its number.
    fn fetch(
        &self,
        tiles: Vec<GebcoTile>,
        progress: &mut dyn FnMut(u64, u64),
        cancel: &AtomicBool,
        ready: &mut dyn FnMut(usize, Vec<i16>),
    ) -> Result<(), GebcoError> {
        let count = tiles.len();
        let shared = Arc::new(Shared {
            client: self.clone(),
            next: AtomicUsize::new(0),
            done: tiles.iter().map(|_| AtomicU64::new(0)).collect(),
            stop: AtomicBool::new(false),
            tiles,
        });
        let (send, results) = mpsc::channel();
        for _ in 0..AT_ONCE.min(count) {
            let (shared, send) = (Arc::clone(&shared), send.clone());
            // Not joined: after a cancel a thread may still wait for the server.
            std::thread::Builder::new()
                .name("qn-gebco".into())
                .spawn(move || shared.work(&send))
                .map_err(|e| GebcoError::Server(e.to_string()))?;
        }
        drop(send);
        let total = (count * DATA_BYTES) as u64;
        let mut left = count;
        let result = loop {
            let done: u64 = shared.done.iter().map(|d| d.load(Ordering::Relaxed)).sum();
            progress(done.min(total), total);
            if left == 0 {
                break Ok(());
            }
            if cancel.load(Ordering::Relaxed) {
                break Err(GebcoError::Cancelled);
            }
            match results.recv_timeout(TICK) {
                Ok((k, Ok(cells))) => {
                    ready(k, cells);
                    left -= 1;
                }
                Ok((_, Err(e))) => break Err(e),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    break Err(GebcoError::Server("the download ended early".into()));
                }
            }
        };
        shared.stop.store(true, Ordering::Relaxed);
        result
    }
}

impl Shared {
    fn work(&self, send: &mpsc::Sender<(usize, Result<Vec<i16>, GebcoError>)>) {
        while !self.stop.load(Ordering::Relaxed) {
            let k = self.next.fetch_add(1, Ordering::Relaxed);
            let Some(tile) = self.tiles.get(k) else {
                return;
            };
            // The receiver is gone after a cancel.
            if send.send((k, self.tile(*tile, &self.done[k]))).is_err() {
                return;
            }
        }
    }

    fn tile(&self, tile: GebcoTile, done: &AtomicU64) -> Result<Vec<i16>, GebcoError> {
        let client = &self.client;
        let url = tile.url(&client.url);
        let most = (MAX_HEADER + DATA_BYTES) as u64;
        let mut pauses = client.pauses.iter();
        loop {
            // The last byte counts when the tile is good.
            let mut count = |n: u64| done.store(n.min(TILE_BYTES - 1), Ordering::Relaxed);
            let (error, again) = match get(&client.agent, &url, most, &mut count, &self.stop) {
                Ok(body) => match tile.parse(&body) {
                    Ok(cells) => {
                        done.store(TILE_BYTES, Ordering::Relaxed);
                        return Ok(cells);
                    }
                    // Also what a connection that broke off looks like.
                    Err(e) => (e, true),
                },
                Err(e) if e.lost => (GebcoError::Connection(e.message), e.again),
                Err(e) => (GebcoError::Server(e.message), e.again),
            };
            count(0);
            let Some(pause) = pauses.next().filter(|_| again) else {
                return Err(error);
            };
            log::info!("gebco: {tile:?}: {error}; trying again in {pause:?}");
            let ticks = pause.as_millis().div_ceil(TICK.as_millis());
            for _ in 0..ticks {
                if self.stop.load(Ordering::Relaxed) {
                    return Err(error);
                }
                std::thread::sleep(TICK.min(*pause));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 40 × 40 cells at Hualien as the server sent them.
    const COAST: &[u8] = include_bytes!("../tests/fixtures/gebco/hualien.dods");

    fn place(j: usize, i: usize) -> (f64, f64) {
        let degrees = |n: usize| (n as f64 + 0.5) / 240.0;
        (degrees(27348 + j) - 90.0, degrees(72372 + i) - 180.0)
    }

    #[test]
    fn a_reply_of_the_server_is_read() {
        let cells = parse_dap(COAST, 40, 40, place).unwrap();
        assert_eq!(cells.len(), 1600);
        // The first row, the last cell and the extremes, read with netCDF4 from the
        // file that GEBCO distributes.
        assert_eq!(cells[..4], [68, 62, 57, 51]);
        assert_eq!(cells[1599], -1072);
        assert_eq!(cells.iter().min(), Some(&-1606));
        assert_eq!(cells.iter().max(), Some(&1695));
    }

    #[test]
    fn a_reply_that_is_not_the_tile_is_refused() {
        let why = |body: &[u8], n: usize| parse_dap(body, n, 40, place).unwrap_err().to_string();
        assert!(why(COAST, 41).contains("another shape"));
        assert!(why(&COAST[..COAST.len() - 1], 40).contains("cut short"));
        assert!(why(&COAST[..2000], 40).contains("cut short"));
        assert!(why(b"Error {\n code = 400;\n};", 40).contains("no header"));
        let mut long = COAST.to_vec();
        long.push(0);
        assert!(why(&long, 40).contains("more than"));
        let mut far = COAST.to_vec();
        let end = far.len();
        far[end - 6] ^= 1;
        assert!(why(&far, 40).contains("another place"));
        let start = COAST.windows(7).position(|w| w == b"\nData:\n").unwrap() + 7 + 8;
        let mut high = COAST.to_vec();
        high[start..start + 4].copy_from_slice(&9001i32.to_be_bytes());
        assert!(why(&high, 40).contains("impossible"));
    }

    #[test]
    fn a_tile_asks_for_its_cells() {
        let url = |cells_per_degree, col, row| {
            let tile = GebcoTile {
                cells_per_degree,
                col,
                row,
            };
            assert!(tile.exists());
            tile.url("http://x/g.nc")
        };
        assert_eq!(
            url(240, 71, 0),
            "http://x/g.nc.dods?elevation%5B0:1:1199%5D%5B85200:1:86399%5D"
        );
        assert_eq!(
            url(60, 17, 8),
            "http://x/g.nc.dods?elevation%5B38402:4:43198%5D%5B81602:4:86398%5D"
        );
        for (cells_per_degree, col, row) in [(240, 72, 0), (240, 0, 36), (60, 18, 0), (120, 0, 0)] {
            let tile = GebcoTile {
                cells_per_degree,
                col,
                row,
            };
            assert!(!tile.exists());
        }
    }

    #[test]
    fn a_kept_tile_comes_back_and_a_damaged_one_does_not() {
        let cells: Vec<i16> = (0..CELLS)
            .map(|n| match n {
                7 => i16::MIN,
                8 => i16::MAX,
                _ => ((n % 1200) as f64 * 0.01).sin().mul_add(4000.0, -3000.0) as i16,
            })
            .collect();
        let bytes = pack(&cells).unwrap();
        assert!(bytes.len() < CELLS);
        assert_eq!(unpack(&bytes), Some(cells));
        let mut bad = bytes.clone();
        bad[bytes.len() / 2] ^= 0x10;
        assert_eq!(unpack(&bad), None);
        assert_eq!(unpack(&bytes[..bytes.len() - 5]), None);
        assert_eq!(unpack(b"QNGT"), None);
        assert_eq!(unpack(&pack(&[1, 2, 3]).unwrap()), None);
    }
}
