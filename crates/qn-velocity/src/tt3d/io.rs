//! Table files and the on-disk cache (gdms-eq `tt3d/io.go`).
//!
//! A station's tables are kept in one file: the 8-byte magic
//! `TT3D\0\0\0\x02`, a little-endian `u32` header length, a JSON header with
//! gdms-eq's field names, then the P and S tables' `i16` little-endian
//! values. Files are interchangeable with gdms-eq's: Go reads ours (it
//! ignores the optional `MarchH` field this crate adds for a non-default
//! spacing) and we read Go's.
//!
//! Tables are read in place from their mapped file ([`load_station_tables`]).
//! A file is only ever replaced by renaming a finished one over it, so what
//! is mapped never changes under a reader.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::error::VelocityError;

use super::frame::Frame;
use super::model::VelocityGrid;
use super::table::{
    BuildParams, DEFAULT_MARCH_H, Domain, Station3D, StationTables, Table, Values, build_station,
};

/// The table file magic (gdms-eq `fileMagic`).
pub const TABLE_FILE_MAGIC: &[u8; 8] = b"TT3D\x00\x00\x00\x02";
/// Changes whenever a build of a shipped model would come out different; a
/// file of another version is rebuilt (gdms-eq `version`).
pub const TABLE_FILE_VERSION: u32 = 1;

/// One table's header, with gdms-eq's field names.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TableHead {
    /// The frame's centre, degrees.
    #[serde(rename = "Lat0")]
    pub lat0: f64,
    /// The frame's centre longitude, degrees.
    #[serde(rename = "Lon0")]
    pub lon0: f64,
    /// Nodes east.
    #[serde(rename = "NX")]
    pub nx: usize,
    /// Nodes north.
    #[serde(rename = "NY")]
    pub ny: usize,
    /// x of the first column in the station's frame, km.
    #[serde(rename = "X0")]
    pub x0: f64,
    /// y of the first row, km.
    #[serde(rename = "Y0")]
    pub y0: f64,
    /// Horizontal spacing, km.
    #[serde(rename = "H")]
    pub h: f64,
    /// Flattened levels, km.
    #[serde(rename = "Z")]
    pub z: Vec<f64>,
    /// The station's flattened z, km.
    #[serde(rename = "ZS")]
    pub zs: f64,
    /// Flattened slowness at the station, s/km.
    #[serde(rename = "S0")]
    pub s0: f64,
    /// The reference cone's far-field slowness, s/km.
    #[serde(rename = "SFar")]
    pub s_far: f64,
}

/// A table file's header (gdms-eq `fileHead`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TableFileHeader {
    /// [`TABLE_FILE_VERSION`] when written.
    #[serde(rename = "Version")]
    pub version: u32,
    /// The velocity model's name.
    #[serde(rename = "Model")]
    pub model: String,
    /// The domain the tables cover.
    #[serde(rename = "Domain")]
    pub domain: Domain,
    /// The station they were built for.
    #[serde(rename = "Station")]
    pub station: Station3D,
    /// The march spacing when not gdms-eq's 2 km (absent means 2 km).
    #[serde(rename = "MarchH", default, skip_serializing_if = "Option::is_none")]
    pub march_h: Option<f64>,
    /// The P table.
    #[serde(rename = "P")]
    pub p: TableHead,
    /// The S table.
    #[serde(rename = "S")]
    pub s: TableHead,
}

impl TableFileHeader {
    /// The march spacing the tables were built with, km.
    pub fn march_h(&self) -> f64 {
        self.march_h.unwrap_or(DEFAULT_MARCH_H)
    }
}

impl Table {
    fn head(&self) -> TableHead {
        let (lat0, lon0) = self.fr.centre();
        TableHead {
            lat0,
            lon0,
            nx: self.nx,
            ny: self.ny,
            x0: self.x0,
            y0: self.y0,
            h: self.h,
            z: self.z.to_vec(),
            zs: self.zs,
            s0: self.s0,
            s_far: self.s_far,
        }
    }
}

impl TableHead {
    /// The number of stored values, after checking the header is usable.
    fn cells(&self) -> Result<usize, String> {
        let fin = [
            self.lat0, self.lon0, self.x0, self.y0, self.h, self.zs, self.s0, self.s_far,
        ]
        .iter()
        .chain(&self.z)
        .all(|v| v.is_finite());
        if !fin {
            return Err("non-finite header values".into());
        }
        if self.nx < 2 || self.ny < 2 || self.z.len() < 2 || self.h <= 0.0 {
            return Err(format!(
                "unusable table {}×{}×{} at {} km",
                self.nx,
                self.ny,
                self.z.len(),
                self.h
            ));
        }
        if self.z.windows(2).any(|w| w[1] <= w[0]) {
            return Err("levels not increasing".into());
        }
        self.nx
            .checked_mul(self.ny)
            .and_then(|c| c.checked_mul(self.z.len()))
            .filter(|&c| c <= i32::MAX as usize)
            .ok_or_else(|| format!("absurd table size {}×{}×{}", self.nx, self.ny, self.z.len()))
    }

    fn table(&self, dev: Values) -> Table {
        Table {
            fr: Frame::new(self.lat0, self.lon0),
            nx: self.nx,
            ny: self.ny,
            x0: self.x0,
            y0: self.y0,
            h: self.h,
            z: self.z.as_slice().into(),
            zs: self.zs,
            s0: self.s0,
            s_far: self.s_far,
            dev,
        }
    }
}

/// Writes a station's tables to `path` (via `path.tmp` and a rename, so a
/// reader never sees half a file).
pub fn save_station_tables(
    path: &Path,
    model_name: &str,
    params: &BuildParams,
    t: &StationTables,
) -> Result<(), VelocityError> {
    let head = TableFileHeader {
        version: TABLE_FILE_VERSION,
        model: model_name.to_owned(),
        domain: params.domain,
        station: t.station.clone(),
        march_h: (params.march_h != DEFAULT_MARCH_H).then_some(params.march_h),
        p: t.p.head(),
        s: t.s.head(),
    };
    let hb = serde_json::to_vec(&head)
        .map_err(|e| VelocityError::bad_file(path, format!("header: {e}")))?;
    let hlen =
        u32::try_from(hb.len()).map_err(|_| VelocityError::bad_file(path, "header too long"))?;
    let mut buf = Vec::with_capacity(12 + hb.len() + 2 * (t.p.dev.len() + t.s.dev.len()));
    buf.extend_from_slice(TABLE_FILE_MAGIC);
    buf.extend_from_slice(&hlen.to_le_bytes());
    buf.extend_from_slice(&hb);
    for v in [&t.p, &t.s].into_iter().flat_map(Table::deviations) {
        buf.extend_from_slice(&v.to_le_bytes());
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, &buf).map_err(|e| VelocityError::io(&tmp, e))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        // Windows refuses to replace a file that is mapped.
        let _ = std::fs::remove_file(&tmp);
        VelocityError::io(path, e)
    })
}

/// Reads a station's tables written by [`save_station_tables`] or by
/// gdms-eq. The values stay in the file, mapped: the system loads what is
/// read of them. Malformed files are errors, never panics.
pub fn load_station_tables(path: &Path) -> Result<(TableFileHeader, StationTables), VelocityError> {
    let io = |e| VelocityError::io(path, e);
    let file = std::fs::File::open(path).map_err(io)?;
    // An empty file cannot be mapped everywhere.
    if file.metadata().map_err(io)?.len() == 0 {
        return station_tables_from_bytes(path, &[]);
    }
    // SAFETY: the mapping is of a file nothing writes to in place: the cache
    // renames finished files over old ones, which leaves the mapped one as
    // it was. Another program that shortens the file would crash this one at
    // the next look at the missing part.
    let file = Arc::new(unsafe { memmap2::Mmap::map(&file) }.map_err(io)?);
    parse_tables(path, &file, |at, len| Values::Mapped {
        file: Arc::clone(&file),
        at,
        len,
    })
}

/// Parses a table file's bytes, copying the values; `origin` names it in
/// errors.
pub fn station_tables_from_bytes(
    origin: &Path,
    b: &[u8],
) -> Result<(TableFileHeader, StationTables), VelocityError> {
    parse_tables(origin, b, |at, len| {
        let values = b[at..at + 2 * len].as_chunks::<2>().0;
        Values::Held(values.iter().map(|c| i16::from_le_bytes(*c)).collect())
    })
}

/// Checks a table file's bytes `b` and makes its tables, `values` taking the
/// byte offset and the count of each table's values in them.
fn parse_tables(
    origin: &Path,
    b: &[u8],
    values: impl Fn(usize, usize) -> Values,
) -> Result<(TableFileHeader, StationTables), VelocityError> {
    let bad = |msg: String| VelocityError::bad_file(origin, msg);
    if b.len() < 12 || &b[..8] != TABLE_FILE_MAGIC {
        return Err(bad("not a table file".into()));
    }
    let n = u32::from_le_bytes([b[8], b[9], b[10], b[11]]) as usize;
    let Some(end) = 12usize.checked_add(n).filter(|&e| e <= b.len()) else {
        return Err(bad("truncated".into()));
    };
    let h: TableFileHeader =
        serde_json::from_slice(&b[12..end]).map_err(|e| bad(format!("header: {e}")))?;
    let np = h.p.cells().map_err(|e| bad(format!("P table: {e}")))?;
    let ns = h.s.cells().map_err(|e| bad(format!("S table: {e}")))?;
    let (len, want) = (b.len() - end, 2 * (np + ns));
    if len != want {
        return Err(bad(format!("{len} bytes of tables, want {want}")));
    }
    let mut st = StationTables {
        station: h.station.clone(),
        p: h.p.table(values(end, np)),
        s: h.s.table(values(end + 2 * np, ns)),
    };
    st.share_levels();
    Ok((h, st))
}

/// Whether a station code can name a file in the cache directory.
fn safe_code(code: &str) -> bool {
    !code.is_empty()
        && code != "."
        && !code.contains("..")
        && !code.contains(['/', '\\', '\0', ':'])
}

#[derive(Default)]
struct CacheState {
    set: Option<super::table::TableSet>,
    /// Builds that failed, not retried while the station is unchanged.
    failed: HashMap<String, Station3D>,
}

/// Keeps built tables in a directory, one file per station
/// (`<dir>/<code>.tt3d`), and builds the ones missing or out of date — a
/// station moved, the model, domain or spacing changed — when they are asked
/// for (gdms-eq `Cache`).
pub struct TableCache {
    dir: PathBuf,
    model: Arc<VelocityGrid>,
    params: BuildParams,
    workers: usize,
    state: Mutex<CacheState>,
    /// Station builds started, successful or not (loads are not counted).
    builds: AtomicUsize,
}

impl TableCache {
    /// A cache in `dir` for tables through `model` built with `params`;
    /// builds run on half the available cores (each holds ~0.3 GB with
    /// the default domain while it runs).
    pub fn new(dir: impl Into<PathBuf>, model: Arc<VelocityGrid>, params: BuildParams) -> Self {
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
        Self {
            dir: dir.into(),
            model,
            params,
            workers: (cores / 2).max(1),
            state: Mutex::default(),
            builds: AtomicUsize::new(0),
        }
    }

    /// Builds this many stations at a time (at least one).
    pub fn with_workers(mut self, workers: usize) -> Self {
        self.workers = workers.max(1);
        self
    }

    /// The cache directory.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The build parameters.
    pub fn params(&self) -> &BuildParams {
        &self.params
    }

    /// The file a station's tables are kept in.
    pub fn path_for(&self, code: &str) -> PathBuf {
        self.dir.join(format!("{code}.tt3d"))
    }

    /// How many station builds [`ensure`](Self::ensure) has started, failed
    /// ones included. Tables loaded from the directory are not counted.
    pub fn builds(&self) -> usize {
        self.builds.load(Ordering::Relaxed)
    }

    /// Forgets that `code`'s build failed, so the next
    /// [`ensure`](Self::ensure) asking for it tries again. Returns whether a
    /// failure was remembered. Blocks while an `ensure` runs.
    pub fn forget_failure(&self, code: &str) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.failed.remove(code).is_some()
    }

    /// Makes sure every station given has tables, loading them from the
    /// directory or building them (in parallel), and returns a snapshot of
    /// all loaded so far. Stations outside the domain by more than a degree
    /// are left to the 1-D model; a station whose build fails is logged and
    /// left out (and not retried until its position changes); codes that
    /// cannot name a file are skipped.
    pub fn ensure(&self, stations: &[Station3D]) -> super::table::TableSet {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let model_name = self.model.name().to_owned();
        let mut set = state
            .set
            .take()
            .unwrap_or_else(|| super::table::TableSet::new(&model_name));
        if let Err(e) = std::fs::create_dir_all(&self.dir) {
            log::warn!("tt3d: {}: {e}; tables will not be kept", self.dir.display());
        }
        let dom = self.params.domain;
        let mut build: Vec<Station3D> = Vec::new();
        for st in stations {
            // Already loaded for this very position, or failed there before.
            // A station that has moved since is loaded or rebuilt below.
            if set.get(&st.code).is_some_and(|t| t.station == *st)
                || state.failed.get(&st.code) == Some(st)
            {
                continue;
            }
            if build.iter().any(|b| b.code == st.code) {
                continue;
            }
            if !safe_code(&st.code) {
                log::warn!(
                    "tt3d: station code {:?} cannot name a table file; 1-D for it",
                    st.code
                );
                continue;
            }
            if !(st.lat >= dom.lat_min - 1.0
                && st.lat <= dom.lat_max + 1.0
                && st.lon >= dom.lon_min - 1.0
                && st.lon <= dom.lon_max + 1.0)
            {
                continue;
            }
            if let Ok((h, t)) = load_station_tables(&self.path_for(&st.code))
                && h.version == TABLE_FILE_VERSION
                && h.model == model_name
                && h.domain == dom
                && h.station == *st
                && h.march_h() == self.params.march_h
            {
                set.insert(st.code.clone(), Arc::new(t));
                continue;
            }
            build.push(st.clone());
        }
        if !build.is_empty() {
            build.sort_by(|a, b| a.code.cmp(&b.code));
            log::info!(
                "tt3d: building {} stations' tables ({} at a time)",
                build.len(),
                self.workers
            );
            let t0 = Instant::now();
            let done = AtomicUsize::new(0);
            let total = build.len();
            let run = |st: &Station3D| {
                self.builds.fetch_add(1, Ordering::Relaxed);
                let mut r = build_station(&self.model, st, &self.params);
                if let Ok(t) = &mut r {
                    // Saved, the tables are read from their file from now on.
                    // Not saved (or not readable: Windows may refuse to
                    // replace the mapped file of a station that moved), they
                    // stay in memory and are only rebuilt next start.
                    let path = self.path_for(&st.code);
                    match save_station_tables(&path, &model_name, &self.params, t)
                        .and_then(|()| load_station_tables(&path))
                    {
                        Ok((_, saved)) => *t = saved,
                        Err(e) => log::warn!("tt3d: {}: not saved: {e}", st.code),
                    }
                    let n = done.fetch_add(1, Ordering::Relaxed) + 1;
                    if n.is_multiple_of(20) {
                        log::info!("tt3d: {n} of {total} built, {:.0?}", t0.elapsed());
                    }
                }
                r
            };
            let results: Vec<Result<StationTables, VelocityError>> =
                match rayon::ThreadPoolBuilder::new()
                    .num_threads(self.workers)
                    .build()
                {
                    Ok(pool) => pool.install(|| build.par_iter().map(&run).collect()),
                    Err(e) => {
                        log::warn!("tt3d: no thread pool ({e}); building one at a time");
                        build.iter().map(&run).collect()
                    }
                };
            for (st, r) in build.into_iter().zip(results) {
                match r {
                    Ok(t) => set.insert(st.code.clone(), Arc::new(t)),
                    Err(e) => {
                        log::warn!("tt3d: {}: {e} (1-D for it)", st.code);
                        state.failed.insert(st.code.clone(), st);
                    }
                }
            }
            log::info!(
                "tt3d: {} built in {:.0?}",
                done.load(Ordering::Relaxed),
                t0.elapsed()
            );
        }
        state.set = Some(set.clone());
        set
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_codes() {
        assert!(safe_code("ALS"));
        assert!(safe_code("TW.ALS"));
        assert!(!safe_code(""));
        assert!(!safe_code("."));
        assert!(!safe_code("../x"));
        assert!(!safe_code("a/b"));
        assert!(!safe_code("a\\b"));
        assert!(!safe_code("a\0"));
    }
}
