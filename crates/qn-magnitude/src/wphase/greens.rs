//! W-phase Green's functions: the ten Instaseis elementary seismograms the
//! IRIS Synthetics Engine serves for a source depth and an epicentral
//! distance (`qn_net::syngine`), their combination into the displacement
//! of any moment tensor at any azimuth, and an on-disk cache.
//!
//! **The elementary seismograms** (Instaseis `get_greens_function`, the
//! SeisComP definition after Minson & Dreger 2008), each the displacement
//! (m per N·m) of a source at the pole recorded on the meridian `Δ` away,
//! components Z (up), R (away from the source) and T:
//!
//! | name | source `(Mrr, Mtt, Mpp, Mrt, Mrp, Mtp)` | component |
//! |---|---|---|
//! | TSS | `(0, 0, 0, 0, 0, −1)` | T |
//! | ZSS, RSS | `(0, 1, −1, 0, 0, 0)` | Z, R |
//! | TDS | `(0, 0, 0, 0, −1, 0)` | T |
//! | ZDS, RDS | `(0, 0, 0, 1, 0, 0)` | Z, R |
//! | ZDD, RDD | `(2, −1, −1, 0, 0, 0)` | Z, R |
//! | ZEP, REP | `(1, 1, 1, 0, 0, 0)` | Z, R |
//!
//! **The combination.** A tensor `(Mrr, Mtt, Mpp, Mrt, Mrp, Mtp)` (GCMT's
//! r up, θ south, φ east) turned into the frame whose θ points at the
//! station (azimuth `a`) splits into those sources:
//!
//! ```text
//! Z = [cos2a (Mtt−Mpp)/2 − sin2a Mtp] ZSS + [−cos a Mrt + sin a Mrp] ZDS
//!   + [(2Mrr − Mtt − Mpp)/6] ZDD + [(Mrr + Mtt + Mpp)/3] ZEP        (R alike)
//! T = −[sin2a (Mtt−Mpp)/2 + cos2a Mtp] TSS + [sin a Mrt + cos a Mrp] TDS
//! N = −R cos b + T sin b,   E = −R sin b − T cos b    (b the back azimuth)
//! ```
//!
//! R and T as ObsPy's `rotate_ne_rt` (T is R turned 90° clockwise seen
//! from above, `(N, E) = (sin b, −cos b)`). The formulas, the
//! signs and the rotation reproduce Syngine's own ZNE and ZRT synthetics of
//! the same tensor to float precision (`tests/fixtures/wphase/README.md`)
//! once the distance and azimuths are taken on geocentric latitudes
//! ([`geocentric_geometry`]), which is what Syngine does with geographic
//! coordinates.
//!
//! **The cache** ([`GreensCache`]): one file per [`GfKey`] — model, depth
//! (to 100 m), distance (to 0.01°: at most 0.04 s of P and 0.15 s of
//! surface-wave travel time, against W-phase periods of 50–1000 s) and
//! sampling interval — in a directory the caller chooses, written whole
//! (to a temporary name, then renamed) so a reader never sees half a file.
//! A key is fetched once however many ask for it at the same time
//! ([`GreensCache::get_or_fetch`]): the others wait for that fetch and
//! take its answer, the Green's functions or its error.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, PoisonError};

use qn_core::Trace;

/// The ten elementary seismograms, in the order [`WGreens::g`] holds them.
pub const GF_COMPONENTS: [&str; 10] = [
    "ZSS", "ZDS", "ZDD", "ZEP", "RSS", "RDS", "RDD", "REP", "TSS", "TDS",
];

const ZSS: usize = 0;
const ZDS: usize = 1;
const ZDD: usize = 2;
const ZEP: usize = 3;
const RSS: usize = 4;
const RDS: usize = 5;
const RDD: usize = 6;
const REP: usize = 7;
const TSS: usize = 8;
const TDS: usize = 9;

/// The WGS84 semi-axes, m (Instaseis `elliptic_to_geocentric_latitude`).
const WGS84_A: f64 = 6_378_137.0;
const WGS84_B: f64 = 6_356_752.314245;

/// The geocentric latitude of geographic (WGS84) latitude `lat` (degrees):
/// `tan φc = (1 − e²) tan φ`, as Instaseis and Syngine convert.
pub fn geocentric_lat(lat: f64) -> f64 {
    let f = (WGS84_A - WGS84_B) / WGS84_A;
    let e2 = 2.0 * f - f * f;
    if lat.abs() < 1e-6 || (lat.abs() - 90.0).abs() < 1e-6 {
        return lat;
    }
    ((1.0 - e2) * lat.to_radians().tan()).atan().to_degrees()
}

/// The geographic latitude of geocentric latitude `lat` (degrees):
/// [`geocentric_lat`] inverted.
pub fn geographic_lat(lat: f64) -> f64 {
    let f = (WGS84_A - WGS84_B) / WGS84_A;
    let e2 = 2.0 * f - f * f;
    if lat.abs() < 1e-6 || (lat.abs() - 90.0).abs() < 1e-6 {
        return lat;
    }
    (lat.to_radians().tan() / (1.0 - e2)).atan().to_degrees()
}

/// Epicentral distance (degrees), azimuth from the source and back azimuth
/// from the receiver (degrees clockwise from north) on a sphere through
/// the geocentric latitudes of geographic `(lat1, lon1)` (source) and
/// `(lat2, lon2)` (receiver).
pub fn geocentric_geometry(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> (f64, f64, f64) {
    let (p1, p2) = (
        geocentric_lat(lat1).to_radians(),
        geocentric_lat(lat2).to_radians(),
    );
    let dl = (lon2 - lon1).to_radians();
    let cos_d = (p1.sin() * p2.sin() + p1.cos() * p2.cos() * dl.cos()).clamp(-1.0, 1.0);
    let delta = cos_d.acos().to_degrees();
    let az = (dl.sin() * p2.cos())
        .atan2(p1.cos() * p2.sin() - p1.sin() * p2.cos() * dl.cos())
        .to_degrees()
        .rem_euclid(360.0);
    let back_az = ((-dl).sin() * p1.cos())
        .atan2(p2.cos() * p1.sin() - p2.sin() * p1.cos() * dl.cos())
        .to_degrees()
        .rem_euclid(360.0);
    (delta, az, back_az)
}

/// What identifies a set of Green's functions: the model, the source depth
/// (whole metres, a multiple of 100), the distance (hundredths of a degree)
/// and the sampling interval (milliseconds).
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct GfKey {
    /// Syngine model name, e.g. `prem_a_10s`.
    pub model: String,
    /// Source depth, m.
    pub depth_m: u32,
    /// Epicentral distance, 0.01°.
    pub distance_cdeg: u32,
    /// Sampling interval, ms.
    pub dt_ms: u32,
}

impl GfKey {
    /// The key of `model` at `depth_km` (rounded to 100 m, never below 0),
    /// `distance_deg` (rounded to 0.01°) and `dt_s` (to 1 ms).
    pub fn new(model: &str, depth_km: f64, distance_deg: f64, dt_s: f64) -> Self {
        let depth_m = ((depth_km.max(0.0) * 10.0).round() as u32) * 100;
        Self {
            model: model.to_string(),
            depth_m,
            distance_cdeg: (distance_deg.max(0.0) * 100.0).round() as u32,
            dt_ms: (dt_s * 1000.0).round() as u32,
        }
    }

    /// The depth, km.
    pub fn depth_km(&self) -> f64 {
        f64::from(self.depth_m) / 1000.0
    }

    /// The distance, degrees.
    pub fn distance_deg(&self) -> f64 {
        f64::from(self.distance_cdeg) / 100.0
    }

    /// The sampling interval, s.
    pub fn dt_s(&self) -> f64 {
        f64::from(self.dt_ms) / 1000.0
    }

    /// The cache file's path under a cache directory:
    /// `<model>/d<depth m>_x<distance 0.01°>_t<dt ms>.qngf` (the model name
    /// reduced to letters, digits, `_` and `-`).
    pub fn file_name(&self) -> PathBuf {
        let model: String = self
            .model
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        Path::new(&model).join(format!(
            "d{}_x{:05}_t{}.qngf",
            self.depth_m, self.distance_cdeg, self.dt_ms
        ))
    }
}

/// One set of Green's functions: the ten elementary seismograms
/// ([`GF_COMPONENTS`]), displacement in m per N·m sampled every
/// `key.dt_s()` from the origin.
#[derive(Clone, Debug, PartialEq)]
pub struct WGreens {
    /// What they are.
    pub key: GfKey,
    /// `ZSS ZDS ZDD ZEP RSS RDS RDD REP TSS TDS`, equally long.
    pub g: [Vec<f64>; 10],
}

/// Why Green's functions could not be read.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum GreensError {
    /// A component is missing from the answer.
    #[error("no {0} Green's function")]
    Missing(&'static str),
    /// The traces do not start at the origin, or differ in rate or length.
    #[error("Green's functions malformed: {0}")]
    Malformed(String),
}

impl WGreens {
    /// From Syngine's traces (channel codes `ZSS` …, as
    /// `qn_net::SyngineClient::greens` returns them) whose first sample is
    /// at `origin`, sampled every `key.dt_s()`.
    pub fn from_traces(key: GfKey, traces: &[Trace], origin: f64) -> Result<Self, GreensError> {
        let dt = key.dt_s();
        let mut g: [Vec<f64>; 10] = Default::default();
        let mut len = None;
        for (k, name) in GF_COMPONENTS.iter().enumerate() {
            let tr = traces
                .iter()
                .find(|t| t.nslc.cha == *name)
                .ok_or(GreensError::Missing(name))?;
            if !(tr.rate > 0.0 && ((1.0 / tr.rate) - dt).abs() < 1e-6 * dt.max(1e-3)) {
                return Err(GreensError::Malformed(format!(
                    "{name} at {} Hz, not every {dt} s",
                    tr.rate
                )));
            }
            if (tr.start - origin).abs() > 0.5 * dt {
                return Err(GreensError::Malformed(format!(
                    "{name} starts {:.3} s from the origin",
                    tr.start - origin
                )));
            }
            if tr.data.iter().any(|v| !v.is_finite()) {
                return Err(GreensError::Malformed(format!("{name} has gaps")));
            }
            let n = *len.get_or_insert(tr.data.len());
            g[k] = tr.data.iter().take(n).map(|v| f64::from(*v)).collect();
            if g[k].len() != n {
                return Err(GreensError::Malformed(format!("{name} is shorter")));
            }
        }
        if len.unwrap_or(0) < 2 {
            return Err(GreensError::Malformed("empty".into()));
        }
        Ok(Self { key, g })
    }

    /// Samples per component.
    pub fn len(&self) -> usize {
        self.g[0].len()
    }

    /// No samples.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The displacement basis `[element][Z, N, E][sample]` (m per N·m) of
    /// the six unit tensors `Mrr, Mtt, Mpp, Mrt, Mrp, Mtp` at a station at
    /// azimuth `az_deg` from the source, back azimuth `baz_deg`.
    pub fn basis(&self, az_deg: f64, baz_deg: f64) -> [[Vec<f64>; 3]; 6] {
        let (sa, ca) = az_deg.to_radians().sin_cos();
        let (s2a, c2a) = (2.0 * az_deg).to_radians().sin_cos();
        let (sb, cb) = baz_deg.to_radians().sin_cos();
        // Coefficients of (SS, DS, DD, EP) on Z and R, and (TSS, TDS) on T,
        // for each unit tensor.
        let zr: [[f64; 4]; 6] = [
            [0.0, 0.0, 1.0 / 3.0, 1.0 / 3.0],
            [0.5 * c2a, 0.0, -1.0 / 6.0, 1.0 / 3.0],
            [-0.5 * c2a, 0.0, -1.0 / 6.0, 1.0 / 3.0],
            [0.0, -ca, 0.0, 0.0],
            [0.0, sa, 0.0, 0.0],
            [-s2a, 0.0, 0.0, 0.0],
        ];
        let t: [[f64; 2]; 6] = [
            [0.0, 0.0],
            [-0.5 * s2a, 0.0],
            [0.5 * s2a, 0.0],
            [0.0, sa],
            [0.0, ca],
            [-c2a, 0.0],
        ];
        let n = self.len();
        let g = &self.g;
        std::array::from_fn(|k| {
            let [a, b, c, d] = zr[k];
            let [e, f] = t[k];
            let mut z = vec![0.0; n];
            let mut north = vec![0.0; n];
            let mut east = vec![0.0; n];
            for i in 0..n {
                z[i] = a * g[ZSS][i] + b * g[ZDS][i] + c * g[ZDD][i] + d * g[ZEP][i];
                let r = a * g[RSS][i] + b * g[RDS][i] + c * g[RDD][i] + d * g[REP][i];
                let tt = e * g[TSS][i] + f * g[TDS][i];
                north[i] = -r * cb + tt * sb;
                east[i] = -r * sb - tt * cb;
            }
            [z, north, east]
        })
    }

    /// The displacement `[Z, N, E]` (m) of tensor `mt`
    /// (`[Mrr, Mtt, Mpp, Mrt, Mrp, Mtp]`, N·m) at azimuth `az_deg`, back
    /// azimuth `baz_deg`, for an impulsive source at the origin.
    pub fn synthetic(&self, mt: [f64; 6], az_deg: f64, baz_deg: f64) -> [Vec<f64>; 3] {
        let b = self.basis(az_deg, baz_deg);
        let n = self.len();
        std::array::from_fn(|c| {
            let mut out = vec![0.0; n];
            for (k, &m) in mt.iter().enumerate() {
                for (o, v) in out.iter_mut().zip(&b[k][c]) {
                    *o += m * v;
                }
            }
            out
        })
    }

    /// The cache file's bytes: `QNWGF1\n\0`, then little-endian the model
    /// name's length (u32) and bytes, depth (m), distance (0.01°), interval
    /// (ms) and sample count (u32 each), then the ten components as f32 —
    /// Syngine's own sample format.
    pub fn to_bytes(&self) -> Vec<u8> {
        let n = self.len();
        let mut out = Vec::with_capacity(32 + self.key.model.len() + 40 * n);
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&(self.key.model.len() as u32).to_le_bytes());
        out.extend_from_slice(self.key.model.as_bytes());
        for v in [
            self.key.depth_m,
            self.key.distance_cdeg,
            self.key.dt_ms,
            n as u32,
        ] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        for comp in &self.g {
            for v in comp {
                out.extend_from_slice(&(*v as f32).to_le_bytes());
            }
        }
        out
    }

    /// [`WGreens::to_bytes`] read back.
    pub fn from_bytes(bytes: &[u8]) -> io::Result<Self> {
        let bad = |what: &str| io::Error::new(io::ErrorKind::InvalidData, what.to_string());
        let mut rest = bytes
            .strip_prefix(MAGIC)
            .ok_or_else(|| bad("not a QuakeNeko Green's-function file"))?;
        let u32_at = |rest: &mut &[u8]| -> io::Result<u32> {
            let (head, tail) = rest
                .split_first_chunk::<4>()
                .ok_or_else(|| bad("truncated"))?;
            *rest = tail;
            Ok(u32::from_le_bytes(*head))
        };
        let model_len = u32_at(&mut rest)? as usize;
        if rest.len() < model_len {
            return Err(bad("truncated"));
        }
        let model = std::str::from_utf8(&rest[..model_len])
            .map_err(|_| bad("model name"))?
            .to_string();
        rest = &rest[model_len..];
        let depth_m = u32_at(&mut rest)?;
        let distance_cdeg = u32_at(&mut rest)?;
        let dt_ms = u32_at(&mut rest)?;
        let n = u32_at(&mut rest)? as usize;
        if rest.len() != 40 * n || n == 0 || dt_ms == 0 {
            return Err(bad("wrong length"));
        }
        let mut g: [Vec<f64>; 10] = Default::default();
        for (k, comp) in g.iter_mut().enumerate() {
            *comp = rest[4 * n * k..4 * n * (k + 1)]
                .as_chunks::<4>()
                .0
                .iter()
                .map(|&c| f64::from(f32::from_le_bytes(c)))
                .collect();
            if comp.iter().any(|v| !v.is_finite()) {
                return Err(bad("not finite"));
            }
        }
        Ok(Self {
            key: GfKey {
                model,
                depth_m,
                distance_cdeg,
                dt_ms,
            },
            g,
        })
    }
}

const MAGIC: &[u8; 8] = b"QNWGF1\n\0";

/// Where an inversion gets its Green's functions.
pub trait GreensProvider: Sync {
    /// The Green's functions of `key`, or why there are none.
    fn greens(&self, key: &GfKey) -> Result<WGreens, String>;
}

/// A fetch of Green's functions the cache falls back on (e.g. Syngine).
pub type GreensFetch = dyn Fn(&GfKey) -> Result<WGreens, String> + Send + Sync;

/// Green's functions kept on disk under a directory the caller chooses,
/// fetched (and kept) on a miss when a fetch is set.
pub struct GreensCache {
    dir: PathBuf,
    fetch: Option<Box<GreensFetch>>,
}

impl std::fmt::Debug for GreensCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GreensCache")
            .field("dir", &self.dir)
            .field("fetch", &self.fetch.is_some())
            .finish()
    }
}

impl GreensCache {
    /// A cache in `dir` (created on the first write), without a fetch.
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            fetch: None,
        }
    }

    /// The same cache, fetching with `fetch` on a miss.
    pub fn with_fetch(
        mut self,
        fetch: impl Fn(&GfKey) -> Result<WGreens, String> + Send + Sync + 'static,
    ) -> Self {
        self.fetch = Some(Box::new(fetch));
        self
    }

    /// The directory.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Where `key` is kept.
    pub fn path(&self, key: &GfKey) -> PathBuf {
        self.dir.join(key.file_name())
    }

    /// The Green's functions of `key` from disk; `Ok(None)` when not kept,
    /// an error when the file is unreadable or does not hold `key`.
    pub fn load(&self, key: &GfKey) -> io::Result<Option<WGreens>> {
        let bytes = match fs::read(self.path(key)) {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let gf = WGreens::from_bytes(&bytes)?;
        if gf.key != *key {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{} holds {:?}", self.path(key).display(), gf.key),
            ));
        }
        Ok(Some(gf))
    }

    /// Keeps `gf` (written to a temporary name in the same directory, then
    /// renamed over any older file).
    pub fn store(&self, gf: &WGreens) -> io::Result<()> {
        let path = self.path(&gf.key);
        let parent = path.parent().unwrap_or(&self.dir);
        fs::create_dir_all(parent)?;
        let tmp = parent.join(format!(
            ".{}.{}.tmp",
            path.file_name().and_then(|n| n.to_str()).unwrap_or("gf"),
            std::process::id()
        ));
        fs::write(&tmp, gf.to_bytes())?;
        fs::rename(&tmp, &path).inspect_err(|_| {
            let _ = fs::remove_file(&tmp);
        })
    }
}

impl GreensCache {
    /// The Green's functions of `key` from disk; else fetched with `fetch`
    /// and kept (an unreadable file is fetched again and replaced). A key
    /// is fetched once however many ask for it at the same time, in this
    /// process and from any cache on the same directory: the first to miss
    /// fetches, the others wait for it and take its answer — the Green's
    /// functions, or its error without asking again. A later call after a
    /// failed fetch tries again.
    pub fn get_or_fetch(
        &self,
        key: &GfKey,
        fetch: &dyn Fn(&GfKey) -> Result<WGreens, String>,
    ) -> Result<WGreens, String> {
        if let Ok(Some(gf)) = self.load(key) {
            return Ok(gf);
        }
        let path = self.path(key);
        // Joined or started under the lock of every flight; waited for
        // outside it, so that other keys go on meanwhile.
        let flight = {
            let mut flights = in_flight().lock().unwrap_or_else(PoisonError::into_inner);
            match flights.get(&path) {
                Some(f) => {
                    f.joined.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    Err(Arc::clone(f))
                }
                None => {
                    let f = Arc::new(Flight::default());
                    flights.insert(path.clone(), Arc::clone(&f));
                    Ok(f)
                }
            }
        };
        let flight = match flight {
            Ok(ours) => ours,
            Err(theirs) => return theirs.wait(),
        };
        // Lands the answer however the fetch ends (a panic included) and
        // lets the next miss fetch again.
        let mut landing = Landing {
            path,
            flight,
            answer: Err("the Green's-function fetch stopped".into()),
        };
        // A fetch that ended between the miss above and this flight kept
        // its answer on disk.
        landing.answer = match self.load(key) {
            Ok(Some(gf)) => Ok(gf),
            _ => fetch(key).and_then(|gf| {
                if gf.key != *key {
                    return Err(format!("fetched {:?} for {key:?}", gf.key));
                }
                // A cache that cannot be written still answers.
                let _ = self.store(&gf);
                Ok(gf)
            }),
        };
        landing.answer.clone()
    }
}

/// One fetch in progress and, once it ends, its answer.
#[derive(Default)]
struct Flight {
    answer: Mutex<Option<Result<WGreens, String>>>,
    landed: Condvar,
    /// How many joined it to wait for its answer.
    joined: std::sync::atomic::AtomicUsize,
}

impl Flight {
    /// The answer, once the fetch ends.
    fn wait(&self) -> Result<WGreens, String> {
        let mut answer = self.answer.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(a) = answer.as_ref() {
                return a.clone();
            }
            answer = self
                .landed
                .wait(answer)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
}

/// Gives the waiters `answer` and ends the flight when dropped.
struct Landing {
    path: PathBuf,
    flight: Arc<Flight>,
    answer: Result<WGreens, String>,
}

impl Drop for Landing {
    fn drop(&mut self) {
        *self
            .flight
            .answer
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(self.answer.clone());
        self.flight.landed.notify_all();
        in_flight()
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.path);
    }
}

/// The fetches in progress, by the file they will be kept in.
fn in_flight() -> &'static Mutex<HashMap<PathBuf, Arc<Flight>>> {
    static FLIGHTS: std::sync::OnceLock<Mutex<HashMap<PathBuf, Arc<Flight>>>> =
        std::sync::OnceLock::new();
    FLIGHTS.get_or_init(Default::default)
}

impl GreensProvider for GreensCache {
    /// From disk; else fetched once and kept ([`GreensCache::get_or_fetch`]);
    /// else why not.
    fn greens(&self, key: &GfKey) -> Result<WGreens, String> {
        match self.fetch.as_ref() {
            Some(fetch) => self.get_or_fetch(key, fetch.as_ref()),
            None => match self.load(key) {
                Ok(Some(gf)) => Ok(gf),
                _ => Err(format!("{} not cached", key.file_name().display())),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qn_core::Nslc;

    fn gf(key: GfKey, n: usize) -> WGreens {
        let g = std::array::from_fn(|k| {
            (0..n)
                .map(|i| ((i as f64 * 0.01 + k as f64).sin() * 1e-23) as f32 as f64)
                .collect()
        });
        WGreens { key, g }
    }

    /// Keys round depth to 100 m, distance to 0.01°, the interval to 1 ms,
    /// and name a file per model.
    #[test]
    fn keys() {
        let k = GfKey::new("prem_a_10s", 79.744, 46.3634, 1.0);
        assert_eq!((k.depth_m, k.distance_cdeg, k.dt_ms), (79_700, 4636, 1000));
        assert_eq!(
            (k.depth_km(), k.distance_deg(), k.dt_s()),
            (79.7, 46.36, 1.0)
        );
        assert_eq!(
            k.file_name(),
            Path::new("prem_a_10s").join("d79700_x04636_t1000.qngf")
        );
        assert_eq!(
            GfKey::new("a/../b", -3.0, 5.0, 0.5).file_name().parent(),
            Some(Path::new("a____b"))
        );
        assert_eq!(GfKey::new("m", -3.0, 5.0, 0.5).depth_m, 0);
    }

    /// The cache round trip: stored, read back to f32 precision, the key
    /// checked; a missing file is a miss, a damaged one an error; without
    /// a fetch a miss says so; with one the result is kept.
    #[test]
    fn cache_round_trip() {
        let dir = std::env::temp_dir().join(format!("qn-wgf-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let cache = GreensCache::new(&dir);
        let key = GfKey::new("prem_a_10s", 20.0, 46.36, 1.0);
        assert!(cache.load(&key).unwrap().is_none());
        assert!(cache.greens(&key).unwrap_err().contains("not cached"));
        let g = gf(key.clone(), 300);
        cache.store(&g).unwrap();
        assert_eq!(cache.load(&key).unwrap().as_ref(), Some(&g));
        assert_eq!(WGreens::from_bytes(&g.to_bytes()).unwrap(), g);
        // No temporary file is left behind.
        let left: Vec<_> = fs::read_dir(cache.path(&key).parent().unwrap())
            .unwrap()
            .collect();
        assert_eq!(left.len(), 1);
        // Another key's name holding this key's data is refused.
        let other = GfKey::new("prem_a_10s", 20.0, 46.37, 1.0);
        fs::copy(cache.path(&key), cache.path(&other)).unwrap();
        assert!(cache.load(&other).is_err());
        // A damaged file is an error to load, and fetched again.
        fs::write(cache.path(&other), b"QNWGF1\n\0junk").unwrap();
        assert!(cache.load(&other).is_err());
        let fetching = GreensCache::new(&dir).with_fetch({
            let other = other.clone();
            move |k: &GfKey| {
                assert_eq!(*k, other);
                Ok(gf(k.clone(), 50))
            }
        });
        let got = fetching.greens(&other).unwrap();
        assert_eq!(got.len(), 50);
        assert_eq!(cache.load(&other).unwrap().unwrap(), got);
        // A fetch error is passed on.
        let failing = GreensCache::new(&dir).with_fetch(|_: &GfKey| Err("HTTP 500".to_string()));
        let third = GfKey::new("prem_a_10s", 20.0, 50.0, 1.0);
        assert_eq!(failing.greens(&third).unwrap_err(), "HTTP 500");
        // Truncated and foreign bytes.
        assert!(WGreens::from_bytes(b"nope").is_err());
        let b = g.to_bytes();
        assert!(WGreens::from_bytes(&b[..b.len() - 4]).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    /// `threads` threads ask `cache` for `key` at once (its fetch, a
    /// [`gated_fetch`], answers once every other thread waits for it).
    /// Returns each answer.
    fn ask_together(
        threads: usize,
        cache: &GreensCache,
        key: &GfKey,
    ) -> Vec<Result<WGreens, String>> {
        std::thread::scope(|scope| {
            let handles: Vec<_> = (0..threads)
                .map(|_| scope.spawn(|| cache.greens(key)))
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        })
    }

    /// Until `n` have joined the flight of the file `path` (at most 10 s).
    fn until_joined(path: &Path, n: usize) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let joined = in_flight()
                .lock()
                .unwrap()
                .get(path)
                .map_or(0, |f| f.joined.load(std::sync::atomic::Ordering::SeqCst));
            if joined >= n || std::time::Instant::now() > deadline {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    /// A fetch of the file `path` that, the first time, waits until the
    /// other `threads − 1` have joined its flight; it counts its calls and
    /// answers with `answer`.
    fn gated_fetch(
        threads: usize,
        path: PathBuf,
        calls: Arc<std::sync::atomic::AtomicUsize>,
        answer: Result<usize, String>,
    ) -> impl Fn(&GfKey) -> Result<WGreens, String> + Send + Sync + 'static {
        use std::sync::atomic::Ordering;
        move |k: &GfKey| {
            if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                until_joined(&path, threads - 1);
            }
            answer.clone().map(|n| gf(k.clone(), n))
        }
    }

    /// Sixteen threads ask for one key at once: it is fetched once, every
    /// thread gets the same Green's functions, and they are kept.
    #[test]
    fn one_key_asked_at_once_is_fetched_once() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let dir = std::env::temp_dir().join(format!("qn-wgf-once-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let key = GfKey::new("prem_a_10s", 30.0, 45.0, 1.0);
        let path = GreensCache::new(&dir).path(&key);
        let calls = Arc::new(AtomicUsize::new(0));
        let cache =
            GreensCache::new(&dir).with_fetch(gated_fetch(16, path, Arc::clone(&calls), Ok(120)));
        let answers = ask_together(16, &cache, &key);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let first = answers[0].clone().expect("the Green's functions");
        assert_eq!(first.len(), 120);
        assert!(answers.iter().all(|a| a.as_ref() == Ok(&first)));
        assert_eq!(cache.load(&key).unwrap(), Some(first));
        // Asked again: from disk.
        assert!(cache.greens(&key).is_ok());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    /// The one fetch fails: every thread that waited for it gets its error
    /// and none asks again; nothing is kept, and a later call tries again.
    #[test]
    fn a_failed_fetch_answers_every_waiter_once() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let dir = std::env::temp_dir().join(format!("qn-wgf-fail-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let key = GfKey::new("prem_a_10s", 30.0, 45.0, 1.0);
        let path = GreensCache::new(&dir).path(&key);
        let calls = Arc::new(AtomicUsize::new(0));
        let cache = GreensCache::new(&dir).with_fetch(gated_fetch(
            16,
            path,
            Arc::clone(&calls),
            Err("HTTP 503".into()),
        ));
        let answers = ask_together(16, &cache, &key);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(answers.iter().all(|a| a == &Err("HTTP 503".to_string())));
        assert!(cache.load(&key).unwrap().is_none());
        assert!(cache.greens(&key).is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 2, "a later call tries again");
        let _ = fs::remove_dir_all(&dir);
    }

    /// A fetch that panics still answers the threads waiting for it (with
    /// an error) and leaves the key to be fetched again.
    #[test]
    fn a_panicking_fetch_frees_its_waiters() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let dir = std::env::temp_dir().join(format!("qn-wgf-panic-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let key = GfKey::new("prem_a_10s", 30.0, 45.0, 1.0);
        let path = GreensCache::new(&dir).path(&key);
        let calls = Arc::new(AtomicUsize::new(0));
        let cache = GreensCache::new(&dir).with_fetch({
            let calls = Arc::clone(&calls);
            move |_: &GfKey| -> Result<WGreens, String> {
                if calls.fetch_add(1, Ordering::SeqCst) > 0 {
                    return Err("again".into());
                }
                until_joined(&path, 3);
                panic!("fetch broke");
            }
        });
        let answers: Vec<Option<Result<WGreens, String>>> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..4).map(|_| scope.spawn(|| cache.greens(&key))).collect();
            handles.into_iter().map(|h| h.join().ok()).collect()
        });
        assert_eq!(
            answers.iter().filter(|a| a.is_none()).count(),
            1,
            "one panicked"
        );
        assert!(
            answers
                .iter()
                .flatten()
                .all(|a| a.as_ref().is_err_and(|e| e.contains("stopped")))
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(cache.greens(&key), Err("again".to_string()));
        let _ = fs::remove_dir_all(&dir);
    }

    /// From traces: every component, the origin, the interval; missing,
    /// late and mis-sampled answers refused.
    #[test]
    fn from_traces() {
        let key = GfKey::new("prem_a_10s", 20.0, 30.0, 1.0);
        let traces: Vec<Trace> = GF_COMPONENTS
            .iter()
            .enumerate()
            .map(|(k, c)| {
                Trace::new(
                    Nslc::new("XX", "GF001", "", c),
                    0.0,
                    1.0,
                    (0..10).map(|i| (i + k) as f32).collect(),
                )
            })
            .collect();
        let g = WGreens::from_traces(key.clone(), &traces, 0.0).unwrap();
        assert_eq!(g.len(), 10);
        assert_eq!(g.g[9][0], 9.0);
        assert_eq!(
            WGreens::from_traces(key.clone(), &traces[1..], 0.0),
            Err(GreensError::Missing("ZSS"))
        );
        assert!(WGreens::from_traces(key.clone(), &traces, 3.0).is_err());
        let half = GfKey::new("prem_a_10s", 20.0, 30.0, 0.5);
        assert!(WGreens::from_traces(half, &traces, 0.0).is_err());
    }

    /// Geocentric latitudes: Instaseis' 45° → 44.807576784°, the poles and
    /// the equator unchanged, the inverse exact; the geometry of a source
    /// on the equator and a receiver due north is the latitude difference.
    #[test]
    fn geocentric() {
        assert!((geocentric_lat(45.0) - 44.80757678401642).abs() < 1e-11);
        assert_eq!(geocentric_lat(0.0), 0.0);
        assert_eq!(geocentric_lat(-90.0), -90.0);
        for lat in [-80.0, -33.3, 0.5, 23.5, 60.0] {
            assert!((geographic_lat(geocentric_lat(lat)) - lat).abs() < 1e-10);
        }
        let (d, az, back_az) = geocentric_geometry(0.0, 10.0, 45.0, 10.0);
        assert!((d - 44.80757678401642).abs() < 1e-9);
        assert!(az.abs() < 1e-9 && (back_az - 180.0).abs() < 1e-9);
        let (_, az, back_az) = geocentric_geometry(0.0, 0.0, 0.0, 30.0);
        assert!((az - 90.0).abs() < 1e-9 && (back_az - 270.0).abs() < 1e-9);
    }

    /// The basis at a station due north (a = 0, b = 180°): Z of Mtt is
    /// ZSS/2 − ZDD/6 + ZEP/3; Mrt's Z is −ZDS; R of Mrr is (RDD + REP)/3,
    /// seen on N as +R (R points north); Mtp's T is −TSS, seen on E as +T
    /// (T points east of north at b = 180°: (N, E) = (sin b, −cos b)).
    #[test]
    fn basis_due_north() {
        let g = gf(GfKey::new("m", 10.0, 30.0, 1.0), 40);
        let b = g.basis(0.0, 180.0);
        for i in 0..40 {
            let gg = |k: usize| g.g[k][i];
            let close = |a: f64, b: f64| (a - b).abs() <= 1e-12 * b.abs().max(1e-23);
            assert!(close(
                b[1][0][i],
                gg(ZSS) / 2.0 - gg(ZDD) / 6.0 + gg(ZEP) / 3.0
            ));
            assert!(close(b[3][0][i], -gg(ZDS)));
            assert!(close(b[0][1][i], (gg(RDD) + gg(REP)) / 3.0));
            assert!(close(b[5][2][i], -gg(TSS)));
            assert!(b[0][2][i].abs() < 1e-35);
        }
        // synthetic() is the basis weighted by the tensor.
        let mt = [1.0, -2.0, 1.0, 0.5, 0.25, -0.75];
        let s = g.synthetic(mt, 0.0, 180.0);
        let want: f64 = (0..6).map(|k| mt[k] * b[k][0][7]).sum();
        assert!((s[0][7] - want).abs() < 1e-30);
    }
}
