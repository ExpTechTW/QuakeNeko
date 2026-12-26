//! Centroid Moment Tensor (CMT) inversion and `Mw*`, ported from gdms-eq
//! (`internal/cmt` and `internal/focal::Decompose`).
//!
//! Long-period three-component displacement waveforms at regional broadband
//! stations (`HH` / `BH`) are fitted against band-passed synthetics from a
//! precomputed Pyrocko Green's-function store (`gf_taiwan_reg.bin.zst`).
//! The centroid is grid-searched in depth, horizontal offset, and origin shift,
//! solving the deviatoric 5-component moment tensor by linear least squares.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufReader, Read};
use std::path::Path;
use std::sync::Arc;

use num_complex::Complex64;
use parking_lot::Mutex;
use qn_core::geo::{azimuthal_gap, destination, distance_azimuth};
use qn_core::traveltime::{Receiver, Source, TravelTimeModel};
use qn_core::{
    CmtSolution, CmtWaveformFit, Epoch, FocalPlane, MagType, Magnitude, Phase, ResponseUnits,
    StationId, StationMagnitude,
};
use qn_dsp::{Band, GroundMotion, Sos, butter, remove_response_band, sosfilt, sosfiltfilt};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::compute::MagnitudeInput;
use crate::input::{Instrument3C, cut, finite_runs, group_instruments};

#[path = "gf_compact.rs"]
mod compact;

/// Moment tensor in North–East–Down (N·m): `[Mnn, Mee, Mdd, Mne, Mnd, Med]`.
pub type MomentTensor = [f64; 6];

/// Span of every prepared series relative to origin time, seconds.
const SPAN_BEFORE: f64 = 150.0;
const SPAN_AFTER: f64 = 300.0;
const PRE_P_WINDOW: f64 = 15.0;
const POST_P_WINDOW: f64 = 135.0;
const RESPONSE_PRE_FILT: [f64; 4] = [0.004, 0.008, 0.4, 0.5];
const RESPONSE_TAPER_S: f64 = 10.0;
/// Samples kept per waveform-fit trace of a [`CmtSolution`].
const MAX_FIT_SAMPLES: usize = 120;
/// Fewest stations an inversion accepts.
const MIN_STATIONS: usize = 3;

/// Maximum difference between CMT `Mw*` and spectral `Mw` / `ML` / `Mpd` before
/// rejecting the CMT solution as noise/teleseism contamination (NIED AQUA).
pub const MAX_MW_STAR_OFF: f64 = 1.0;

/// Higher-frequency fallback band tried when fewer than 8 stations stand above
/// noise in the standard band (gdms-eq `cmt.Higher`).
pub const HIGHER_BAND: CmtBand = CmtBand { lo: 0.05, hi: 0.10 };

/// Passband of the CMT inversion, Hz.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct CmtBand {
    pub lo: f64,
    pub hi: f64,
}

/// Grid search and quality-control parameters for [`invert`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CmtConfig {
    /// ± km about the hypocentre's depth (default 12).
    pub depth_range_km: f64,
    /// Horizontal centroid offsets in km (default `[-10, -5, 0, 5, 10]`).
    pub offsets_km: Vec<f64>,
    /// Centroid time shifts after origin in seconds (default `[0, 1, 2, 3, 4]`).
    pub shifts_s: Vec<f64>,
    /// Maximum per-station time shift in seconds (default 3).
    pub max_shift_s: f64,
    /// Fit every station at the centroid's own time with no per-station shift (AQUA).
    pub absolute_time: bool,
    /// Fit window length from origin time in seconds; 0 = 15 s before P for 150 s.
    pub window_s: f64,
    /// Weight all stations equally (AQUA); otherwise weight by `max(dist / 100, 0.2)`.
    pub unweighted: bool,
    /// Minimum and maximum epicentral distances in km (`max_dist_km <= 0` = store limit).
    pub min_dist_km: f64,
    pub max_dist_km: f64,
    /// Fraction of worst-fitting stations dropped after the initial round (AQUA: 0.25).
    pub drop_worst: f64,
}

impl Default for CmtConfig {
    fn default() -> Self {
        Self {
            depth_range_km: 12.0,
            offsets_km: vec![-10.0, -5.0, 0.0, 5.0, 10.0],
            shifts_s: vec![0.0, 1.0, 2.0, 3.0, 4.0],
            max_shift_s: 3.0,
            absolute_time: false,
            window_s: 0.0,
            unweighted: false,
            min_dist_km: 0.0,
            max_dist_km: 0.0,
            drop_worst: 0.0,
        }
    }
}

impl CmtConfig {
    pub fn with_defaults(&self) -> Self {
        let d = Self::default();
        let mut c = self.clone();
        if !c.depth_range_km.is_finite() || c.depth_range_km <= 0.0 {
            c.depth_range_km = d.depth_range_km;
        }
        if c.offsets_km.is_empty() {
            c.offsets_km = d.offsets_km;
        }
        if c.shifts_s.is_empty() {
            c.shifts_s = d.shifts_s;
        }
        if !c.max_shift_s.is_finite() || c.max_shift_s <= 0.0 {
            c.max_shift_s = d.max_shift_s;
        }
        c
    }
}

/// NIED AQUA / gdms-eq `cmt.Standard` band and inversion settings by magnitude.
pub fn standard_band_and_config(mag: f64) -> (CmtBand, CmtConfig) {
    let mut band = CmtBand { lo: 0.02, hi: 0.05 };
    let mut window_s = 60.0;
    if mag >= 5.0 {
        band = CmtBand { lo: 0.01, hi: 0.05 };
        window_s = 120.0;
    } else if mag >= 4.0 {
        window_s = 90.0;
    }
    let cfg = CmtConfig {
        unweighted: true,
        absolute_time: true,
        window_s,
        min_dist_km: 50.0,
        shifts_s: (-3..=6).map(f64::from).collect(),
        drop_worst: 0.25,
        ..CmtConfig::default()
    };
    (band, cfg)
}

#[derive(Clone, Debug)]
struct GfTrace {
    itmin: i32,
    data: Vec<f32>,
    begin: f32,
    end: f32,
}

impl GfTrace {
    #[inline]
    fn value(&self, i: i32) -> f64 {
        let k = i.saturating_sub(self.itmin);
        if k < 0 {
            f64::from(self.begin)
        } else if (k as usize) >= self.data.len() {
            f64::from(self.end)
        } else {
            f64::from(self.data[k as usize])
        }
    }
}

/// Precomputed Pyrocko `ConfigTypeA` (`elastic10`) Green's-function store,
/// read from the plain form (`GFS1`) or the compact one (`GFS2`,
/// `gf_compact.rs`).
#[derive(Clone, Debug)]
pub struct GfStore {
    pub deltat: f64,
    pub depth0_m: f64,
    pub ddepth_m: f64,
    pub dist0_m: f64,
    pub ddist_m: f64,
    pub n_depth: usize,
    pub n_dist: usize,
    pub n_comp: usize,
    traces: Vec<GfTrace>,
}

impl GfStore {
    /// Loads a zstd-compressed store from `path`.
    pub fn load(path: impl AsRef<Path>) -> io::Result<Self> {
        let file = File::open(path.as_ref())?;
        let mut decoder = ruzstd::decoding::StreamingDecoder::new(BufReader::new(file))
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err.to_string()))?;
        let mut raw = Vec::new();
        decoder.read_to_end(&mut raw)?;
        Self::from_raw_bytes(&raw)
    }

    fn from_raw_bytes(raw: &[u8]) -> io::Result<Self> {
        let mut cur = LeBytes(raw);
        match &cur.take::<4>()? {
            b"GFS1" => {}
            compact::MAGIC => return compact::read(cur),
            _ => return Err(invalid("not a Green's-function store")),
        }
        let header = Header::read(&mut cur)?;
        let mut traces = Vec::new();
        for _ in 0..header.traces()? {
            let itmin = cur.i32()?;
            let n = cur.i32()?;
            let n = usize::try_from(n).map_err(|_| invalid("negative trace length"))?;
            let begin = cur.f32()?;
            let end = cur.f32()?;
            let data = cur.f32s(n)?;
            traces.push(GfTrace {
                itmin,
                data,
                begin,
                end,
            });
        }
        Ok(header.store(traces))
    }

    #[inline]
    fn at(&self, id: usize, ir: usize, ig: usize) -> &GfTrace {
        &self.traces[(id * self.n_dist + ir) * self.n_comp + ig]
    }

    /// Nearest grid depth index for `depth_m` (metres) if inside the store.
    pub fn depth_index(&self, depth_m: f64) -> Option<usize> {
        let i = ((depth_m - self.depth0_m) / self.ddepth_m).round() as isize;
        if i >= 0 && (i as usize) < self.n_depth {
            Some(i as usize)
        } else {
            None
        }
    }

    /// Farthest epicentral distance (metres) covered by the store.
    pub fn max_dist_m(&self) -> f64 {
        self.dist0_m + self.ddist_m * (self.n_dist.saturating_sub(1) as f64)
    }
}

/// Moment tensor (NED, N·m) of a pure double couple with scalar moment `m0` (Aki & Richards Box 4.4).
pub fn double_couple(plane: FocalPlane, m0: f64) -> MomentTensor {
    let (sf, cf) = plane.strike.to_radians().sin_cos();
    let (s2f, c2f) = (2.0 * plane.strike).to_radians().sin_cos();
    let (sd, cd) = plane.dip.to_radians().sin_cos();
    let (s2d, c2d) = (2.0 * plane.dip).to_radians().sin_cos();
    let (sl, cl) = plane.rake.to_radians().sin_cos();
    [
        -m0 * (sd * cl * s2f + s2d * sl * sf * sf),
        m0 * (sd * cl * s2f - s2d * sl * cf * cf),
        m0 * (s2d * sl),
        m0 * (sd * cl * c2f + 0.5 * s2d * sl * s2f),
        -m0 * (cd * cl * cf + c2d * sl * sf),
        -m0 * (cd * cl * sf - c2d * sl * cf),
    ]
}

// ---------------------------------------------------------------- focal decomposition

fn plane_vectors(p: FocalPlane) -> ([f64; 3], [f64; 3]) {
    let (sf, cf) = p.strike.to_radians().sin_cos();
    let (sd, cd) = p.dip.to_radians().sin_cos();
    let (sl, cl) = p.rake.to_radians().sin_cos();
    let n = [-sd * sf, sd * cf, -cd];
    let s = [cl * cf + sl * cd * sf, cl * sf - sl * cd * cf, -sl * sd];
    (n, s)
}

fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn plane_from_vectors(mut n: [f64; 3], mut s: [f64; 3]) -> FocalPlane {
    if n[2] > 0.0 {
        n = [-n[0], -n[1], -n[2]];
        s = [-s[0], -s[1], -s[2]];
    }
    let mut dip = (-n[2]).clamp(-1.0, 1.0).acos();
    let strike = if dip.sin() < 1e-6 {
        dip = 0.0;
        s[1].atan2(s[0])
    } else {
        (-n[0]).atan2(n[1])
    };
    let (sf, cf) = strike.sin_cos();
    let (sd, cd) = dip.sin_cos();
    let rake = dot3(s, [cd * sf, -cd * cf, -sd]).atan2(dot3(s, [cf, sf, 0.0]));
    FocalPlane {
        strike: strike.to_degrees().rem_euclid(360.0),
        dip: dip.to_degrees(),
        rake: rake.to_degrees(),
    }
}

/// Returns the auxiliary nodal plane for `plane`.
pub fn auxiliary_plane(plane: FocalPlane) -> FocalPlane {
    let (n, s) = plane_vectors(plane);
    plane_from_vectors(s, n)
}

/// Jacobi eigendecomposition of symmetric 3×3 tensor `[nn, ee, dd, ne, nd, ed]`.
/// Returns eigenvalues in ascending order and corresponding unit eigenvectors.
fn eig_sym3(m: [f64; 6]) -> ([f64; 3], [[f64; 3]; 3]) {
    let mut a = [[m[0], m[3], m[4]], [m[3], m[1], m[5]], [m[4], m[5], m[2]]];
    let mut v = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    for _ in 0..50 {
        let off = a[0][1] * a[0][1] + a[0][2] * a[0][2] + a[1][2] * a[1][2];
        if off < 1e-22 {
            break;
        }
        for p in 0..2 {
            for q in (p + 1)..3 {
                if a[p][q].abs() < 1e-300 {
                    continue;
                }
                let th = (a[q][q] - a[p][p]) / (2.0 * a[p][q]);
                let t = 1.0_f64.copysign(th) / (th.abs() + (th * th + 1.0).sqrt());
                let c = 1.0 / (t * t + 1.0).sqrt();
                let s = t * c;
                for row in &mut a {
                    let akp = row[p];
                    let akq = row[q];
                    row[p] = c * akp - s * akq;
                    row[q] = s * akp + c * akq;
                }
                #[allow(clippy::needless_range_loop)]
                for k in 0..3 {
                    let apk = a[p][k];
                    let aqk = a[q][k];
                    a[p][k] = c * apk - s * aqk;
                    a[q][k] = s * apk + c * aqk;
                }
                for row in &mut v {
                    let vkp = row[p];
                    let vkq = row[q];
                    row[p] = c * vkp - s * vkq;
                    row[q] = s * vkp + c * vkq;
                }
            }
        }
    }
    let mut idx = [0usize, 1, 2];
    idx.sort_by(|&i, &j| a[i][i].total_cmp(&a[j][j]));
    let vals = [a[idx[0]][idx[0]], a[idx[1]][idx[1]], a[idx[2]][idx[2]]];
    let vecs = std::array::from_fn(|k| {
        let i = idx[k];
        [v[0][i], v[1][i], v[2][i]]
    });
    (vals, vecs)
}

/// Decomposes a NED moment tensor into `(m0_nm, dc_fraction, plane1, plane2)`.
pub fn decompose_mt(mt: MomentTensor) -> (f64, f64, FocalPlane, FocalPlane) {
    let iso = (mt[0] + mt[1] + mt[2]) / 3.0;
    let dev = [mt[0] - iso, mt[1] - iso, mt[2] - iso, mt[3], mt[4], mt[5]];
    let (vals, vecs) = eig_sym3(dev);
    let m0 = 0.5 * (vals[0].abs() + vals[2].abs());
    let big = vals[0].abs().max(vals[2].abs());
    let dc = if big > 0.0 {
        (1.0 - 2.0 * (vals[1] / big).abs()).max(0.0)
    } else {
        0.0
    };
    let t = vecs[2];
    let p = vecs[0];
    let k = std::f64::consts::FRAC_1_SQRT_2;
    let n = [(t[0] + p[0]) * k, (t[1] + p[1]) * k, (t[2] + p[2]) * k];
    let s = [(t[0] - p[0]) * k, (t[1] - p[1]) * k, (t[2] - p[2]) * k];
    let plane1 = plane_from_vectors(n, s);
    let plane2 = auxiliary_plane(plane1);
    (m0, dc, plane1, plane2)
}

// ---------------------------------------------------------------- inversion types

/// One prepared broadband station in the inversion band `[origin - 150 s, origin + 300 s]`.
#[derive(Clone, Debug)]
pub struct CmtInput {
    pub station: StationId,
    pub loc: String,
    pub lat: f64,
    pub lon: f64,
    pub dist_km: f64,
    /// Band-passed displacement `[North, East, Up]` in metres at `store.deltat`.
    pub comp: [Option<Vec<f64>>; 3],
    pub snr: [f64; 3],
    /// Predicted P arrival in seconds after origin.
    pub tp_s: f64,
    /// Fit window start & length in seconds after origin (`len_s == 0` -> `[tp - 15, 150]`).
    pub from_s: f64,
    pub len_s: f64,
}

/// One station's observed vs synthetic waveforms in its fit window.
#[derive(Clone, Debug)]
pub struct CmtFit {
    pub station: StationId,
    pub loc: String,
    pub dist_km: f64,
    pub az_deg: f64,
    pub shift_s: f64,
    pub obs: [Option<Vec<f64>>; 3],
    pub syn: [Option<Vec<f64>>; 3],
    pub cc: [f64; 3],
    pub window_from_s: f64,
    pub window_len_s: f64,
}

/// Complete CMT inversion result (gdms-eq `cmt.Result`).
#[derive(Clone, Debug)]
pub struct CmtResult {
    pub lat: f64,
    pub lon: f64,
    pub depth_km: f64,
    pub shift_s: f64,
    pub mt: MomentTensor,
    pub m0: f64,
    pub mw: f64,
    pub dc: f64,
    pub plane1: FocalPlane,
    pub plane2: FocalPlane,
    pub vr: f64,
    pub n_sta: usize,
    pub n_comp: usize,
    pub gap_deg: f64,
    pub band: CmtBand,
    pub quality: char,
    pub fits: Vec<CmtFit>,
}

/// Structured explanation for why CMT focal-mechanism / waveform-fit inversion
/// did not produce a solution.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CmtFailure {
    /// Machine-readable reason code for UI localization.
    pub reason: String,
    /// Optional human/numeric context (e.g. `"Mw* 4.8 vs ML 3.1"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Qualifying broadband stations found before failing.
    pub n_valid: usize,
    /// Minimum qualifying stations required.
    pub min_stations: usize,
}

/// Component traces at no more than [`MAX_FIT_SAMPLES`] points, for display.
fn display_traces(comps: &[Option<Vec<f64>>; 3]) -> [Option<Vec<f32>>; 3] {
    comps.each_ref().map(|c| c.as_deref().map(downsample))
}

fn downsample(xs: &[f64]) -> Vec<f32> {
    if xs.len() <= MAX_FIT_SAMPLES {
        return xs.iter().map(|&v| v as f32).collect();
    }
    let last = (xs.len() - 1) as f64;
    let denom = (MAX_FIT_SAMPLES - 1) as f64;
    (0..MAX_FIT_SAMPLES)
        .map(|k| {
            let pos = k as f64 * last / denom;
            let i0 = pos.floor() as usize;
            let i1 = (i0 + 1).min(xs.len() - 1);
            let frac = pos - i0 as f64;
            ((1.0 - frac) * xs[i0] + frac * xs[i1]) as f32
        })
        .collect()
}

impl CmtResult {
    /// Converts into a [`CmtSolution`] suitable for `qn_core::Event`.
    pub fn to_solution(&self) -> CmtSolution {
        let fits = self
            .fits
            .iter()
            .map(|ft| CmtWaveformFit {
                station: ft.station.clone(),
                loc: ft.loc.clone(),
                dist_km: ft.dist_km,
                az_deg: ft.az_deg,
                shift_s: ft.shift_s,
                window_from_s: ft.window_from_s,
                window_len_s: ft.window_len_s,
                cc: ft.cc.map(|cc| cc.is_finite().then_some(cc)),
                obs: display_traces(&ft.obs),
                syn: display_traces(&ft.syn),
            })
            .collect();
        CmtSolution {
            lat: self.lat,
            lon: self.lon,
            depth_km: self.depth_km,
            shift_s: self.shift_s,
            mt: self.mt,
            m0: self.m0,
            mw: self.mw,
            dc: self.dc,
            plane1: self.plane1,
            plane2: self.plane2,
            vr: self.vr,
            n_sta: self.n_sta,
            n_comp: self.n_comp,
            gap_deg: self.gap_deg,
            band_lo: self.band.lo,
            band_hi: self.band.hi,
            quality: self.quality,
            fits,
        }
    }

    /// Converts into a network [`Magnitude`] of type [`MagType::MwStar`].
    pub fn to_magnitude(&self) -> Option<Magnitude> {
        if !self.mw.is_finite() || self.n_sta == 0 {
            return None;
        }
        let station_magnitudes = self
            .fits
            .iter()
            .map(|fit| StationMagnitude {
                station: fit.station.clone(),
                channel: "CMT".to_string(),
                mag_type: MagType::MwStar,
                value: self.mw,
                amplitude: self.m0,
                period: Some(1.0 / self.band.lo),
                distance_km: fit.dist_km,
                used: true,
            })
            .collect();
        Some(Magnitude {
            mag_type: MagType::MwStar,
            value: self.mw,
            uncertainty: f64::NAN,
            station_magnitudes,
        })
    }
}

/// Checks whether a CMT `Mw*` agrees within [`MAX_MW_STAR_OFF`] of the first
/// finite reference magnitude (`Mw`, `ML`, `Mpd`, etc.).
pub fn mw_star_agrees(mw_star: f64, reference_mags: &[(&str, f64)]) -> Result<(), String> {
    if !mw_star.is_finite() {
        return Err("Mw* is not finite".into());
    }
    match reference_mags.iter().find(|(_, val)| val.is_finite()) {
        Some(&(name, val)) if (mw_star - val).abs() >= MAX_MW_STAR_OFF => {
            let diff = mw_star - val;
            Err(format!(
                "Mw* {mw_star:.2} is {diff:+.1} from {name} {val:.2}"
            ))
        }
        _ => Ok(()),
    }
}

// ---------------------------------------------------------------- filtering & inversion

fn sos_band(band: CmtBand, fs: f64) -> Vec<Sos> {
    let mut sos = butter(4, Band::Highpass(band.lo), fs).unwrap_or_default();
    if let Ok(lp) = butter(4, Band::Lowpass(band.hi), fs) {
        sos.extend(lp);
    }
    sos
}

fn geo_offset(lat: f64, lon: f64, east_km: f64, north_km: f64) -> (f64, f64) {
    let dist = east_km.hypot(north_km);
    if dist == 0.0 {
        return (lat, lon);
    }
    let az = east_km.atan2(north_km).to_degrees().rem_euclid(360.0);
    destination(lat, lon, az, dist)
}

/// Ten band-passed elementary seismograms of one `(depth, distance)` node.
type FilteredNode = Arc<[Vec<f64>; 10]>;

struct FilteredStore<'a> {
    store: &'a GfStore,
    sos: Vec<Sos>,
    off: i32,
    n: usize,
    nodes: Mutex<HashMap<(usize, usize), FilteredNode>>,
}

/// Five deviatoric basis seismograms `[m][N, E, U]` over one window of node
/// samples, stored flat: component `(p, c)` is `data[(3 p + c) len ..][..len]`.
struct Basis {
    len: usize,
    data: Vec<f64>,
}

impl Basis {
    #[inline]
    fn comp(&self, p: usize, c: usize) -> &[f64] {
        let o = (3 * p + c) * self.len;
        &self.data[o..o + self.len]
    }
}

impl<'a> FilteredStore<'a> {
    fn new(store: &'a GfStore, band: CmtBand) -> Self {
        let dt = store.deltat;
        let sos = sos_band(band, 1.0 / dt);
        let off = (60.0 / dt).round() as i32;
        let n = ((SPAN_AFTER + 180.0) / dt).round() as usize;
        Self {
            store,
            sos,
            off,
            n,
            nodes: Mutex::new(HashMap::new()),
        }
    }

    fn node(&self, id: usize, ir: usize) -> FilteredNode {
        if let Some(cached) = self.nodes.lock().get(&(id, ir)) {
            return Arc::clone(cached);
        }
        let g: [Vec<f64>; 10] = std::array::from_fn(|c| {
            let tr = self.store.at(id, ir, c);
            let mut x: Vec<f64> = (0..self.n).map(|i| tr.value(i as i32 - self.off)).collect();
            let _ = sosfiltfilt(&self.sos, &mut x);
            x
        });
        Arc::clone(
            self.nodes
                .lock()
                .entry((id, ir))
                .or_insert_with(|| Arc::new(g)),
        )
    }

    /// Lower distance node and interpolation weight for `dist_m`, `None`
    /// outside the store.
    fn distance_node(&self, dist_m: f64) -> Option<(usize, f64)> {
        let x = (dist_m - self.store.dist0_m) / self.store.ddist_m;
        let ir = x.floor() as isize;
        if ir < 0 || (ir as usize) >= self.store.n_dist.saturating_sub(1) {
            return None;
        }
        let ir = ir as usize;
        Some((ir, x - ir as f64))
    }

    /// Node sample index of an `n`-sample window starting `i0` store samples
    /// after origin, `None` if it leaves the filtered nodes.
    fn window_start(&self, i0: i32, n: usize) -> Option<usize> {
        let start = i0 + self.off;
        if start < 0 || (start as usize) + n > self.n {
            return None;
        }
        Some(start as usize)
    }

    /// Basis at `dist_m` for the window `[i0, i0 + n)` (store samples after origin).
    fn basis(
        &self,
        id: usize,
        dist_m: f64,
        az_deg: f64,
        baz_deg: f64,
        i0: i32,
        n: usize,
    ) -> Option<Basis> {
        let (ir, w) = self.distance_node(dist_m)?;
        let start = self.window_start(i0, n)?;
        Some(self.basis_between(id, ir, w, az_deg, baz_deg, start, n))
    }

    /// Basis over node samples `[start, start + len)` between distance nodes
    /// `ir` and `ir + 1` (weight `w`). Every sample depends only on its own
    /// node index, so a slice of a wide window equals the narrow window.
    #[allow(clippy::too_many_arguments)]
    fn basis_between(
        &self,
        id: usize,
        ir: usize,
        w: f64,
        az_deg: f64,
        baz_deg: f64,
        start: usize,
        len: usize,
    ) -> Basis {
        let a = self.node(id, ir);
        let c = self.node(id, ir + 1);

        let (sa, ca) = az_deg.to_radians().sin_cos();
        let (s2a, c2a) = (2.0 * az_deg).to_radians().sin_cos();
        let (sb, cb) = (baz_deg.to_radians() - std::f64::consts::PI).sin_cos();
        // Radiation coefficients of the six unit tensors (gdms-eq order).
        let coef: [[f64; 6]; 6] = std::array::from_fn(|k| {
            let mut m = [0.0f64; 6];
            m[k] = 1.0;
            [
                m[0] * ca * ca + m[1] * sa * sa + m[3] * s2a,
                m[4] * ca + m[5] * sa,
                m[2],
                0.5 * (m[1] - m[0]) * s2a + m[3] * c2a,
                m[5] * ca - m[4] * sa,
                m[0] * sa * sa + m[1] * ca * ca - m[3] * s2a,
            ]
        });

        let mut data = vec![0.0; 15 * len];
        for i in 0..len {
            let j = start + i;
            let g: [f64; 10] = std::array::from_fn(|e| (1.0 - w) * a[e][j] + w * c[e][j]);
            let full: [[f64; 3]; 6] = std::array::from_fn(|k| {
                let [f0, f1, f2, f3, f4, f5] = coef[k];
                let r = f0 * g[0] + f1 * g[1] + f2 * g[2] + f5 * g[8];
                let t = f3 * g[3] + f4 * g[4];
                let dn = f0 * g[5] + f1 * g[6] + f2 * g[7] + f5 * g[9];
                [cb * r - sb * t, sb * r + cb * t, -dn]
            });
            // Deviatoric basis: (Mnn - Mdd, Mee - Mdd, Mne, Mnd, Med).
            for q in 0..3 {
                data[q * len + i] = full[0][q] - full[2][q];
                data[(3 + q) * len + i] = full[1][q] - full[2][q];
                data[(6 + q) * len + i] = full[3][q];
                data[(9 + q) * len + i] = full[4][q];
                data[(12 + q) * len + i] = full[5][q];
            }
        }
        Basis { len, data }
    }
}

fn fit_window(input: &CmtInput, dt: f64) -> (f64, usize) {
    if input.len_s > 0.0 {
        (input.from_s, (input.len_s / dt).round().max(1.0) as usize)
    } else {
        (
            input.tp_s - PRE_P_WINDOW,
            ((PRE_P_WINDOW + POST_P_WINDOW) / dt).round().max(1.0) as usize,
        )
    }
}

/// Unweighted NIED AQUA variance reduction across all station fits.
pub fn standard_vr(fits: &[CmtFit]) -> f64 {
    let mut num = 0.0;
    let mut den = 0.0;
    for ft in fits {
        for c in 0..3 {
            if let (Some(obs), Some(syn)) = (&ft.obs[c], &ft.syn[c]) {
                for (&o, &s) in obs.iter().zip(syn) {
                    let d = o - s;
                    num += d * d;
                    den += o * o;
                }
            }
        }
    }
    if den == 0.0 {
        f64::NAN
    } else {
        1.0 - num / den
    }
}

fn rms_all(x: &[Option<Vec<f64>>; 3]) -> f64 {
    let mut s = 0.0;
    let mut n = 0usize;
    for comp in x.iter().flatten() {
        for &v in comp {
            s += v * v;
            n += 1;
        }
    }
    (s / n.max(1) as f64).sqrt()
}

fn corr(a: &[f64], b: &[f64]) -> f64 {
    let mut ab = 0.0;
    let mut aa = 0.0;
    let mut bb = 0.0;
    for (&x, &y) in a.iter().zip(b) {
        ab += x * y;
        aa += x * x;
        bb += y * y;
    }
    if aa == 0.0 || bb == 0.0 {
        0.0
    } else {
        ab / (aa * bb).sqrt()
    }
}

fn solve5(mut a: [[f64; 5]; 5], mut b: [f64; 5]) -> Option<[f64; 5]> {
    let tr: f64 = (0..5).map(|i| a[i][i]).sum();
    for (i, row) in a.iter_mut().enumerate() {
        row[i] += 1e-9 * tr;
    }
    for c in 0..5 {
        let mut p = c;
        for r in (c + 1)..5 {
            if a[r][c].abs() > a[p][c].abs() {
                p = r;
            }
        }
        if a[p][c] == 0.0 || !a[p][c].is_finite() {
            return None;
        }
        a.swap(c, p);
        b.swap(c, p);
        let pivot = a[c][c];
        for r in (c + 1)..5 {
            let k = a[r][c] / pivot;
            #[allow(clippy::needless_range_loop)]
            for q in c..5 {
                a[r][q] -= k * a[c][q];
            }
            b[r] -= k * b[c];
        }
    }
    let mut x = [0.0; 5];
    for r in (0..5).rev() {
        let mut s = b[r];
        for q in (r + 1)..5 {
            s -= a[r][q] * x[q];
        }
        x[r] = s / a[r][r];
        if !x[r].is_finite() {
            return None;
        }
    }
    Some(x)
}

/// One station's unweighted normal-equation sums over its fit window.
struct StationSums {
    dd: f64,
    bb: [f64; 5],
    a: [[f64; 5]; 5],
}

/// Normal-equation sums of `input` against basis samples `[off, off + n)`,
/// observed samples from `j0`; `None` if no component fits.
#[allow(clippy::needless_range_loop)]
fn station_sums(
    input: &CmtInput,
    basis: &Basis,
    off: usize,
    n: usize,
    j0: usize,
) -> Option<StationSums> {
    let mut s_dd = 0.0;
    let mut s_bb = [0.0f64; 5];
    let mut s_a = [[0.0f64; 5]; 5];
    let mut used_comp = false;
    for c in 0..3 {
        let Some(obs) = &input.comp[c] else {
            continue;
        };
        if j0 + n > obs.len() {
            continue;
        }
        used_comp = true;
        let obs_slice = &obs[j0..j0 + n];
        let g0 = &basis.comp(0, c)[off..off + n];
        let g1 = &basis.comp(1, c)[off..off + n];
        let g2 = &basis.comp(2, c)[off..off + n];
        let g3 = &basis.comp(3, c)[off..off + n];
        let g4 = &basis.comp(4, c)[off..off + n];
        for i in 0..n {
            let d = obs_slice[i];
            let g = [g0[i], g1[i], g2[i], g3[i], g4[i]];
            s_dd += d * d;
            for p in 0..5 {
                let gp = g[p];
                s_bb[p] += gp * d;
                for q in p..5 {
                    s_a[p][q] += gp * g[q];
                }
            }
        }
    }
    used_comp.then_some(StationSums {
        dd: s_dd,
        bb: s_bb,
        a: s_a,
    })
}

/// Weighted normal equations of the deviatoric moment tensor, accumulated
/// station by station.
#[derive(Clone, Default)]
struct NormalEquations {
    a: [[f64; 5]; 5],
    bb: [f64; 5],
    dd: f64,
    nsta: usize,
}

impl NormalEquations {
    /// Adds a station with weight² `w2`, factored out of the O(3·n·15) sums
    /// by linearity.
    fn add(&mut self, w2: f64, s: &StationSums) {
        self.dd += w2 * s.dd;
        for p in 0..5 {
            self.bb[p] += w2 * s.bb[p];
            for q in p..5 {
                self.a[p][q] += w2 * s.a[p][q];
            }
        }
        self.nsta += 1;
    }

    /// Moment tensor, variance reduction and station count.
    #[allow(clippy::needless_range_loop)]
    fn solve(self) -> ([f64; 5], f64, usize) {
        let Self {
            mut a,
            bb,
            dd,
            nsta,
        } = self;
        if nsta < MIN_STATIONS || dd == 0.0 {
            return ([0.0; 5], f64::NAN, nsta);
        }
        for p in 0..5 {
            for q in 0..p {
                a[p][q] = a[q][p];
            }
        }
        let Some(m) = solve5(a, bb) else {
            return ([0.0; 5], f64::NAN, nsta);
        };
        // Symmetric quadratic form: Σ_{p,q} m_p A_{pq} m_q = Σ_p m_p (A_{pp} m_p + 2 Σ_{q>p} A_{pq} m_q).
        let mut res = dd;
        for p in 0..5 {
            let mp = m[p];
            let mut cross = 0.0;
            for q in (p + 1)..5 {
                cross += a[p][q] * m[q];
            }
            res += mp * (a[p][p] * mp + 2.0 * (cross - bb[p]));
        }
        (m, 1.0 - res / dd, nsta)
    }
}

/// Solves the centroid at `(lat, lon, depth id)` for every origin shift in
/// `centroid_shifts` (plus the optional per-station shifts). Each station's
/// basis is built once over the union of its shifted windows and sliced per
/// shift; every shift sees the same additions in the same station order as a
/// one-shift solve.
#[allow(clippy::too_many_arguments)]
fn solve_centroids(
    f: &FilteredStore<'_>,
    ins: &[CmtInput],
    lat: f64,
    lon: f64,
    id: usize,
    centroid_shifts: &[f64],
    station_shifts: Option<&[f64]>,
    unweighted: bool,
) -> Vec<([f64; 5], f64, usize)> {
    let mut eqs = vec![NormalEquations::default(); centroid_shifts.len()];
    let mut starts = vec![None; centroid_shifts.len()];
    let inv_dt = 1.0 / f.store.deltat;

    for (k, input) in ins.iter().enumerate() {
        let (dist, az, back_az) = distance_azimuth(lat, lon, input.lat, input.lon);
        let (from, n) = fit_window(input, f.store.deltat);
        let ss = station_shifts.map_or(0.0, |s| s[k]);
        let Some((ir, wd)) = f.distance_node(dist * 1000.0) else {
            continue;
        };
        let (mut lo, mut hi) = (usize::MAX, 0);
        for (start, &shift) in starts.iter_mut().zip(centroid_shifts) {
            let i0 = ((from - shift - ss) * inv_dt).round() as i32;
            *start = f.window_start(i0, n);
            if let Some(s) = *start {
                lo = lo.min(s);
                hi = hi.max(s + n);
            }
        }
        if lo == usize::MAX {
            continue;
        }
        let w = if unweighted {
            1.0
        } else {
            (dist / 100.0).max(0.2)
        };
        let w2 = w * w;
        let j0_isize = ((from + SPAN_BEFORE) * inv_dt).round() as isize;
        if j0_isize < 0 {
            continue;
        }
        let j0 = j0_isize as usize;
        let basis = f.basis_between(id, ir, wd, az, back_az, lo, hi - lo);
        for (eq, start) in eqs.iter_mut().zip(&starts) {
            if let Some(s) = *start
                && let Some(sums) = station_sums(input, &basis, s - lo, n, j0)
            {
                eq.add(w2, &sums);
            }
        }
    }

    eqs.into_iter().map(NormalEquations::solve).collect()
}

/// [`solve_centroids`] for a single origin shift.
#[allow(clippy::too_many_arguments)]
fn solve_centroid(
    f: &FilteredStore<'_>,
    ins: &[CmtInput],
    lat: f64,
    lon: f64,
    id: usize,
    shift: f64,
    shifts: Option<&[f64]>,
    unweighted: bool,
) -> ([f64; 5], f64, usize) {
    solve_centroids(
        f,
        ins,
        lat,
        lon,
        id,
        std::slice::from_ref(&shift),
        shifts,
        unweighted,
    )
    .pop()
    .expect("one solution per centroid shift")
}

#[allow(clippy::too_many_arguments)]
fn synth_fits(
    f: &FilteredStore<'_>,
    ins: &[CmtInput],
    lat: f64,
    lon: f64,
    id: usize,
    shift: f64,
    m: [f64; 5],
    shifts: Option<&[f64]>,
) -> Vec<Option<CmtFit>> {
    ins.iter()
        .enumerate()
        .map(|(k, input)| {
            let (dist, az, back_az) = distance_azimuth(lat, lon, input.lat, input.lon);
            let (from, n) = fit_window(input, f.store.deltat);
            let ss = shifts.map_or(0.0, |s| s[k]);
            let i0 = ((from - shift - ss) / f.store.deltat).round() as i32;
            let basis = f.basis(id, dist * 1000.0, az, back_az, i0, n)?;
            let j0_isize = ((from + SPAN_BEFORE) / f.store.deltat).round() as isize;
            if j0_isize < 0 {
                return None;
            }
            let j0 = j0_isize as usize;
            let mut obs: [Option<Vec<f64>>; 3] = [None, None, None];
            let mut syn: [Option<Vec<f64>>; 3] = [None, None, None];
            let mut cc = [0.0; 3];
            for c in 0..3 {
                let Some(comp) = &input.comp[c] else {
                    continue;
                };
                if j0 + n > comp.len() {
                    continue;
                }
                let o = comp[j0..j0 + n].to_vec();
                let mut s = vec![0.0; n];
                for (p, &mp) in m.iter().enumerate() {
                    for (si, &b) in s.iter_mut().zip(basis.comp(p, c)) {
                        *si += mp * b;
                    }
                }
                cc[c] = corr(&o, &s);
                obs[c] = Some(o);
                syn[c] = Some(s);
            }
            Some(CmtFit {
                station: input.station.clone(),
                loc: input.loc.clone(),
                dist_km: dist,
                az_deg: az,
                shift_s: ss,
                obs,
                syn,
                cc,
                window_from_s: from,
                window_len_s: n as f64 * f.store.deltat,
            })
        })
        .collect()
}

fn best_lag(input: &CmtInput, ft: &CmtFit, dt: f64, max_s: f64) -> f64 {
    let (from, n) = fit_window(input, dt);
    let j0 = ((from + SPAN_BEFORE) / dt).round() as isize;
    let max_l = (max_s / dt).round() as isize;
    let mut best_c = f64::NEG_INFINITY;
    let mut best_l = 0isize;
    for lag in -max_l..=max_l {
        let mut c = 0.0;
        for q in 0..3 {
            let (Some(syn), Some(obs)) = (&ft.syn[q], &input.comp[q]) else {
                continue;
            };
            for (i, &sv) in syn.iter().enumerate().take(n) {
                let j = j0 + i as isize + lag;
                if j >= 0 && (j as usize) < obs.len() {
                    c += obs[j as usize] * sv;
                }
            }
        }
        if c > best_c {
            best_c = c;
            best_l = lag;
        }
    }
    -(best_l as f64) * dt
}

fn amplitude_qc(ins: Vec<CmtInput>, dt: f64) -> Vec<CmtInput> {
    let mut pts = Vec::new();
    let mut amps = vec![0.0f64; ins.len()];
    for (k, input) in ins.iter().enumerate() {
        let (from, n) = fit_window(input, dt);
        let j0 = ((from + SPAN_BEFORE) / dt).round().max(0.0) as usize;
        for comp in input.comp.iter().flatten() {
            let end = (j0 + n).min(comp.len());
            for &v in &comp[j0.min(end)..end] {
                amps[k] = amps[k].max(v.abs());
            }
        }
        if amps[k] > 0.0 {
            pts.push((input.dist_km.max(5.0).log10(), amps[k].log10()));
        }
    }
    if pts.len() < 6 {
        return ins;
    }
    let mut slopes = Vec::new();
    for i in 0..pts.len() {
        for j in (i + 1)..pts.len() {
            let dx = pts[j].0 - pts[i].0;
            if dx.abs() > 0.02 {
                slopes.push((pts[j].1 - pts[i].1) / dx);
            }
        }
    }
    if slopes.is_empty() {
        return ins;
    }
    slopes.sort_by(f64::total_cmp);
    let sl = slopes[slopes.len() / 2];
    let mut intercepts: Vec<f64> = pts.iter().map(|&(x, y)| y - sl * x).collect();
    intercepts.sort_by(f64::total_cmp);
    let c0 = intercepts[intercepts.len() / 2];
    let tol = 3.0_f64.log10();

    ins.into_iter()
        .enumerate()
        .filter(|(k, input)| {
            amps[*k] > 0.0
                && (amps[*k].log10() - (c0 + sl * input.dist_km.max(5.0).log10())).abs() <= tol
        })
        .map(|(_, input)| input)
        .collect()
}

/// What ties a [`CmtFit`] to its [`CmtInput`].
type SiteKey<'a> = (&'a StationId, &'a str);

fn fit_qc(ins: &[CmtInput], r: &CmtResult) -> Vec<CmtInput> {
    // Mean correlation and log10 observed / synthetic amplitude of every fit.
    let mut by_key: HashMap<SiteKey, (f64, Option<f64>)> = HashMap::new();
    let mut ratios = Vec::new();
    for fit in &r.fits {
        let o = rms_all(&fit.obs);
        let s = rms_all(&fit.syn);
        let ratio = (s > 0.0).then(|| (o / s).log10());
        if o > 0.0 {
            ratios.extend(ratio);
        }
        let mut cc_sum = 0.0;
        let mut n = 0usize;
        for c in 0..3 {
            if fit.obs[c].is_some() {
                cc_sum += fit.cc[c];
                n += 1;
            }
        }
        by_key.insert((&fit.station, &fit.loc), (cc_sum / n as f64, ratio));
    }
    if ratios.is_empty() {
        return ins.to_vec();
    }
    ratios.sort_by(f64::total_cmp);
    let med = ratios[ratios.len() / 2];
    let tol = 3.0_f64.log10();

    ins.iter()
        .filter(|input| {
            by_key
                .get(&(&input.station, input.loc.as_str()))
                .is_some_and(|&(cc, ratio)| {
                    cc >= 0.4 && ratio.is_some_and(|ratio| (ratio - med).abs() <= tol)
                })
        })
        .cloned()
        .collect()
}

fn drop_worst(ins: Vec<CmtInput>, r: &CmtResult, frac: f64) -> Vec<CmtInput> {
    let vr: HashMap<SiteKey, f64> = r
        .fits
        .iter()
        .map(|fit| {
            let vr = standard_vr(std::slice::from_ref(fit));
            ((&fit.station, fit.loc.as_str()), vr)
        })
        .collect();
    let mut ranked: Vec<(f64, CmtInput)> = ins
        .into_iter()
        .filter_map(|input| {
            let vr = *vr.get(&(&input.station, input.loc.as_str()))?;
            Some((vr, input))
        })
        .collect();
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0));
    let drop_n = (frac * ranked.len() as f64) as usize;
    ranked.truncate(ranked.len().saturating_sub(drop_n));
    ranked.into_iter().map(|(_, input)| input).collect()
}

fn quality_grade(n_sta: usize, vr: f64, gap_deg: f64) -> char {
    if n_sta < 5 || !vr.is_finite() || vr < 0.5 {
        return 'D';
    }
    let mut q: u8 = if vr >= 0.8 {
        0
    } else if vr >= 0.65 {
        1
    } else {
        2
    };
    if gap_deg > 270.0 {
        q = q.saturating_add(1).min(3);
    }
    (b'A' + q) as char
}

fn search_once(
    filtered: &FilteredStore<'_>,
    ins: &[CmtInput],
    lat: f64,
    lon: f64,
    depth_km: f64,
    band: CmtBand,
    cfg: &CmtConfig,
) -> Option<CmtResult> {
    if ins.len() < MIN_STATIONS {
        return None;
    }
    let store = filtered.store;

    let mut depths = Vec::new();
    let min_z = (depth_km - cfg.depth_range_km).max(store.depth0_m / 1000.0);
    let max_z = depth_km + cfg.depth_range_km + 1e-9;
    let step_z = store.ddepth_m / 1000.0;
    let mut z = min_z;
    while z <= max_z {
        if let Some(id) = store.depth_index(z * 1000.0)
            && !depths.contains(&id)
        {
            depths.push(id);
        }
        z += step_z;
    }
    if depths.is_empty() {
        return None;
    }

    // One task per centroid position; its shifts share every station's basis.
    let mut positions = Vec::new();
    for &id in &depths {
        for &dn in &cfg.offsets_km {
            for &de in &cfg.offsets_km {
                let (la, lo) = geo_offset(lat, lon, de, dn);
                positions.push((la, lo, id));
            }
        }
    }

    let evaluated: Vec<Vec<_>> = positions
        .par_iter()
        .map(|&(la, lo, id)| {
            let solved = solve_centroids(
                filtered,
                ins,
                la,
                lo,
                id,
                &cfg.shifts_s,
                None,
                cfg.unweighted,
            );
            cfg.shifts_s
                .iter()
                .zip(solved)
                .map(|(&sh, (m, vr, _))| (la, lo, id, sh, m, vr))
                .collect()
        })
        .collect();

    // Trials in (depth, north, east, shift) order: `max_by` keeps the last of
    // equal maxima, so the order decides ties.
    let best = evaluated
        .into_iter()
        .flatten()
        .filter(|t| t.5.is_finite() && t.5 > 0.0)
        .max_by(|a, b| a.5.total_cmp(&b.5))?;

    let (best_lat, best_lon, best_id, best_shift, mut m, _best_vr) = best;
    let mut shifts = vec![0.0f64; ins.len()];
    if !cfg.absolute_time {
        for _ in 0..2 {
            let fits = synth_fits(
                filtered, ins, best_lat, best_lon, best_id, best_shift, m, None,
            );
            for (k, ft) in fits.iter().enumerate() {
                if let Some(ft) = ft {
                    shifts[k] = best_lag(&ins[k], ft, store.deltat, cfg.max_shift_s);
                }
            }
            let (next_m, next_vr, _) = solve_centroid(
                filtered,
                ins,
                best_lat,
                best_lon,
                best_id,
                best_shift,
                Some(&shifts),
                cfg.unweighted,
            );
            if next_vr.is_finite() {
                m = next_m;
            }
        }
    }

    let mt: MomentTensor = [m[0], m[1], -m[0] - m[1], m[2], m[3], m[4]];
    let (m0, dc, plane1, plane2) = decompose_mt(mt);
    let mw = if m0 > 0.0 {
        (2.0 / 3.0) * (m0.log10() - 9.1)
    } else {
        f64::NAN
    };

    let raw_fits = synth_fits(
        filtered,
        ins,
        best_lat,
        best_lon,
        best_id,
        best_shift,
        m,
        Some(&shifts),
    );
    let mut fits = Vec::new();
    let mut seen_stations = std::collections::HashSet::new();
    let mut n_comp = 0usize;
    let mut azs = Vec::new();
    for ft in raw_fits.into_iter().flatten() {
        seen_stations.insert(ft.station.to_string());
        n_comp += ft.obs.iter().filter(|c| c.is_some()).count();
        azs.push(ft.az_deg);
        fits.push(ft);
    }
    fits.sort_by(|a, b| a.dist_km.total_cmp(&b.dist_km));
    let n_sta = seen_stations.len();
    let vr = standard_vr(&fits);
    let gap_deg = azimuthal_gap(&azs);
    let quality = quality_grade(n_sta, vr, gap_deg);

    Some(CmtResult {
        lat: best_lat,
        lon: best_lon,
        depth_km: (store.depth0_m + best_id as f64 * store.ddepth_m) / 1000.0,
        shift_s: best_shift,
        mt,
        m0,
        mw,
        dc,
        plane1,
        plane2,
        vr,
        n_sta,
        n_comp,
        gap_deg,
        band,
        quality,
        fits,
    })
}

/// Grid-searches the centroid and inverts the deviatoric moment tensor.
pub fn invert(
    store: &GfStore,
    inputs: &[CmtInput],
    lat: f64,
    lon: f64,
    depth_km: f64,
    band: CmtBand,
    cfg: &CmtConfig,
) -> Option<CmtResult> {
    let cfg = cfg.with_defaults();
    let mut kept: Vec<CmtInput> = inputs
        .iter()
        .filter(|input| {
            input.dist_km >= cfg.min_dist_km
                && (cfg.max_dist_km <= 0.0 || input.dist_km <= cfg.max_dist_km)
        })
        .cloned()
        .collect();
    if cfg.window_s > 0.0 {
        for input in &mut kept {
            input.from_s = 0.0;
            input.len_s = cfg.window_s;
        }
    }
    let mut ins = amplitude_qc(kept, store.deltat);
    // The band-passed nodes do not depend on the station set: filter them once
    // for all QC rounds.
    let filtered = FilteredStore::new(store, band);
    let mut last: Option<CmtResult> = None;
    for round in 0..4 {
        let r = search_once(&filtered, &ins, lat, lon, depth_km, band, &cfg)?;
        let mut keep = fit_qc(&ins, &r);
        if cfg.drop_worst > 0.0 && round == 0 {
            let g = drop_worst(keep.clone(), &r, cfg.drop_worst);
            if g.len() >= 4 {
                keep = g;
            }
        }
        let done = keep.len() == ins.len() || keep.len() < 4;
        last = Some(r);
        if done {
            break;
        }
        ins = keep;
    }
    last
}

// ---------------------------------------------------------------- waveform preparation

fn ground_motion_of(units: &ResponseUnits) -> GroundMotion {
    match units {
        ResponseUnits::Displacement => GroundMotion::Displacement,
        ResponseUnits::Acceleration => GroundMotion::Acceleration,
        ResponseUnits::Velocity | ResponseUnits::Other(_) => GroundMotion::Velocity,
    }
}

fn to_displacement(
    samples: &[f64],
    fs: f64,
    ch: &qn_core::ChannelInfo,
    sensitivity: f64,
    units: &ResponseUnits,
) -> Option<Vec<f64>> {
    let units = match &ch.paz {
        Some(paz) => &paz.input_units,
        None if sensitivity.is_finite() && sensitivity != 0.0 => units,
        None => return None,
    };
    remove_response_band(
        samples,
        fs,
        |f| match &ch.paz {
            Some(paz) => paz.response(f),
            None => Complex64::new(sensitivity, 0.0),
        },
        ground_motion_of(units),
        GroundMotion::Displacement,
        RESPONSE_PRE_FILT,
        RESPONSE_TAPER_S,
    )
    .ok()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PrepSkip {
    NoResponse,
    ShortWindow,
    LowSnr,
}

#[derive(Default)]
struct GatherStats {
    broadband_total: usize,
    in_range: usize,
    no_response: usize,
    short_window: usize,
    low_snr: usize,
}

#[allow(clippy::too_many_arguments)]
fn prepare_instrument(
    inst: &Instrument3C,
    station: &qn_core::Station,
    origin: Epoch,
    dist_km: f64,
    tp_s: f64,
    band: CmtBand,
    window_s: f64,
    deltat: f64,
) -> Result<CmtInput, PrepSkip> {
    let n = ((SPAN_BEFORE + SPAN_AFTER) / deltat).round() as usize;
    let t0 = origin - SPAN_BEFORE;
    let sos = sos_band(band, 1.0 / deltat);
    let loc = inst
        .z
        .as_ref()
        .or(inst.n.as_ref())
        .or(inst.e.as_ref())
        .map(|c| c.trace.nslc.loc.as_str())
        .unwrap_or("");

    // Determine horizontal orientation metadata from Station channels.
    let find_info = |cha: &str| {
        station
            .channels
            .iter()
            .find(|c| c.loc == loc && c.cha == cha && c.active_at(origin))
            .or_else(|| {
                station
                    .channels
                    .iter()
                    .find(|c| c.loc == loc && c.cha == cha)
            })
    };

    let ch_z = inst.z.as_ref().and_then(|c| find_info(&c.trace.nslc.cha));
    let ch_n = inst.n.as_ref().and_then(|c| find_info(&c.trace.nslc.cha));
    let ch_e = inst.e.as_ref().and_then(|c| find_info(&c.trace.nslc.cha));

    let mut z_only = inst.borehole;
    let (az_n, az_e) = match (ch_n, ch_e) {
        (Some(cn), Some(ce)) => {
            // Default offline ChannelInfo leaves azimuth = 0 for both N and E;
            // treat standard *N/*E pairs with unset azimuths as (0°, 90°).
            let (an, ae) = if cn.azimuth == 0.0
                && ce.azimuth == 0.0
                && cn.cha.ends_with('N')
                && ce.cha.ends_with('E')
            {
                (0.0, 90.0)
            } else {
                (cn.azimuth, ce.azimuth)
            };
            let diff = (ae - an).rem_euclid(360.0);
            let orth = (diff - 90.0).abs().min((diff - 270.0).abs());
            if orth > 2.0 {
                z_only = true;
            }
            (an, ae)
        }
        _ => {
            z_only = true;
            (0.0, 90.0)
        }
    };

    // Component order: [0]=N, [1]=E, [2]=Z (up).
    let comp_specs = [
        (!z_only).then_some(inst.n.as_ref().zip(ch_n)).flatten(),
        (!z_only).then_some(inst.e.as_ref().zip(ch_e)).flatten(),
        inst.z.as_ref().zip(ch_z),
    ];

    let req_end = if window_s > 0.0 {
        origin + window_s + 10.0
    } else {
        origin + tp_s + POST_P_WINDOW + 10.0
    };

    let mut ys: [Option<Vec<f64>>; 3] = [None, None, None];
    let mut cs: [Option<Vec<f64>>; 3] = [None, None, None];
    let mut rec_from = f64::NEG_INFINITY;
    let mut had_resp = false;
    let mut had_window = false;

    for (c, spec) in comp_specs.into_iter().enumerate() {
        let Some((comp, ch_info)) = spec else {
            continue;
        };
        let Some(resp) = &comp.response else {
            continue;
        };
        had_resp = true;
        let trace = &comp.trace;
        if !trace.rate.is_finite() || trace.rate <= 0.0 {
            continue;
        }
        // Require continuous coverage from at least 25 s before origin past the fit window.
        let seg_start = trace.start.max(origin - 180.0);
        let seg_end = trace.end().min(origin + SPAN_AFTER);
        if seg_start > origin - 25.0 || seg_end < req_end {
            continue;
        }
        let seg = cut(trace, seg_start, seg_end);
        if seg.data.len() < 32 || finite_runs(&seg.data) != 1 {
            continue;
        }
        had_window = true;
        let samples: Vec<f64> = seg.data.iter().map(|&v| f64::from(v)).collect();
        let actual_start = seg.start;
        let Some(disp) =
            to_displacement(&samples, trace.rate, ch_info, resp.sensitivity, &resp.units)
        else {
            continue;
        };
        rec_from = rec_from.max(actual_start - origin);
        let mut y = vec![0.0; n];
        for (k, dst) in y.iter_mut().enumerate() {
            let t = (t0 + k as f64 * deltat - actual_start) * trace.rate;
            let i = t.floor() as isize;
            *dst = if i < 0 {
                disp[0]
            } else if (i as usize) >= disp.len() - 1 {
                disp[disp.len() - 1]
            } else {
                let w = t - i as f64;
                let idx = i as usize;
                (1.0 - w) * disp[idx] + w * disp[idx + 1]
            };
        }
        let mut causal = y.clone();
        sosfilt(&sos, &mut causal);
        if sosfiltfilt(&sos, &mut y).is_err() {
            continue;
        }
        cs[c] = Some(causal);
        ys[c] = Some(y);
    }

    // Rotate non-N/E horizontal pairs (e.g. IU.TATO BH1/BH2 at 37°/127°) to North and East.
    let need_rot = (az_n.rem_euclid(360.0)).min(360.0 - az_n.rem_euclid(360.0)) > 0.5
        || ((az_e - 90.0).rem_euclid(360.0)).min(360.0 - (az_e - 90.0).rem_euclid(360.0)) > 0.5;
    if need_rot && ys[0].is_some() && ys[1].is_some() {
        let (s1, c1) = az_n.to_radians().sin_cos();
        let (s2, c2) = az_e.to_radians().sin_cos();
        for pair in [&mut ys, &mut cs] {
            if let (Some(h1), Some(h2)) = (&pair[0], &pair[1]) {
                let mut north = vec![0.0; n];
                let mut east = vec![0.0; n];
                for k in 0..n {
                    north[k] = h1[k] * c1 + h2[k] * c2;
                    east[k] = h1[k] * s1 + h2[k] * s2;
                }
                pair[0] = Some(north);
                pair[1] = Some(east);
            }
        }
    }

    let at = |s: f64| -> usize {
        (((s + SPAN_BEFORE) / deltat).round() as isize).clamp(0, n as isize) as usize
    };
    let rms = |xs: &[f64], a: usize, z: usize| -> f64 {
        let slice = &xs[a.min(xs.len())..z.min(xs.len())];
        if slice.is_empty() {
            return 0.0;
        }
        let sum: f64 = slice.iter().map(|v| v * v).sum();
        (sum / slice.len() as f64).sqrt()
    };

    let mut comp: [Option<Vec<f64>>; 3] = [None, None, None];
    let mut snr = [f64::NAN; 3];
    let mut used = 0usize;

    for c in 0..3 {
        let (Some(y), Some(csig)) = (ys[c].take(), cs[c].as_deref()) else {
            continue;
        };
        let n_from = (-SPAN_BEFORE + 2.0 / band.lo).max(rec_from + 60.0);
        let n_to = tp_s - 3.0;
        if n_to - n_from >= 20.0 {
            let noise = rms(csig, at(n_from), at(n_to));
            if noise > 0.0 {
                let (s_from, s_to) = if window_s > 0.0 {
                    (0.0, window_s)
                } else {
                    (tp_s - 5.0, tp_s + POST_P_WINDOW)
                };
                snr[c] = rms(csig, at(s_from), at(s_to)) / noise;
            }
        }
        if snr[c].is_nan() || snr[c] >= 3.0 {
            comp[c] = Some(y);
            used += 1;
        }
    }

    if used == 0 {
        return Err(if !had_resp {
            PrepSkip::NoResponse
        } else if !had_window {
            PrepSkip::ShortWindow
        } else {
            PrepSkip::LowSnr
        });
    }

    Ok(CmtInput {
        station: station.id.clone(),
        loc: loc.to_string(),
        lat: station.lat,
        lon: station.lon,
        dist_km,
        comp,
        snr,
        tp_s,
        from_s: 0.0,
        len_s: window_s,
    })
}

fn gather_inputs(
    store: &GfStore,
    input: &MagnitudeInput<'_>,
    borehole_locations: &[String],
    band: CmtBand,
    window_s: f64,
    min_dist_km: f64,
) -> (Vec<CmtInput>, GatherStats) {
    let mut stats = GatherStats::default();
    let Some(origin) = &input.event.origin else {
        return (Vec::new(), stats);
    };
    let h = origin.hypo;
    let src = Source {
        lat: h.lat,
        lon: h.lon,
        depth_km: h.depth_km,
    };
    let max_dist_km = store.max_dist_m() / 1000.0 - 3.0;
    let groups = group_instruments(input.stations, input.traces, h.time, borehole_locations);
    let mut out = Vec::new();

    for station in input.stations {
        let Some(instruments) = groups.get(&station.id) else {
            continue;
        };
        let broadband: Vec<&Instrument3C> = instruments
            .iter()
            .filter(|inst| inst.band() == "HH" || inst.band() == "BH")
            .collect();
        if broadband.is_empty() {
            continue;
        }
        stats.broadband_total += 1;
        let (dist_km, _, _) = distance_azimuth(h.lat, h.lon, station.lat, station.lon);
        if dist_km < min_dist_km.max(5.0) || dist_km > max_dist_km {
            continue;
        }
        stats.in_range += 1;
        let recv = Receiver {
            id: station.id.to_string(),
            lat: station.lat,
            lon: station.lon,
            elev_km: station.elev_km(),
        };
        let tp_s = input
            .travel_times
            .and_then(|m: &dyn TravelTimeModel| m.travel_time(Phase::P, &src, &recv))
            .map(|tt| tt.time)
            .unwrap_or_else(|| dist_km.hypot(h.depth_km) / 6.0);

        let mut sta_skip: Option<PrepSkip> = None;
        let mut sta_ok = false;
        for inst in broadband {
            match prepare_instrument(
                inst,
                station,
                h.time,
                dist_km,
                tp_s,
                band,
                window_s,
                store.deltat,
            ) {
                Ok(prepared) => {
                    out.push(prepared);
                    sta_ok = true;
                }
                Err(skip) => {
                    // Prefer the furthest stage reached if a station has multiple broadband sensors.
                    sta_skip = Some(match (sta_skip, skip) {
                        (Some(PrepSkip::LowSnr), _) | (_, PrepSkip::LowSnr) => PrepSkip::LowSnr,
                        (Some(PrepSkip::ShortWindow), _) | (_, PrepSkip::ShortWindow) => {
                            PrepSkip::ShortWindow
                        }
                        _ => PrepSkip::NoResponse,
                    });
                }
            }
        }
        if !sta_ok && let Some(skip) = sta_skip {
            match skip {
                PrepSkip::NoResponse => stats.no_response += 1,
                PrepSkip::ShortWindow => stats.short_window += 1,
                PrepSkip::LowSnr => stats.low_snr += 1,
            }
        }
    }
    (out, stats)
}

/// High-level CMT inversion returning either the [`CmtResult`] or a structured
/// [`CmtFailure`] explaining why focal mechanism / waveform fitting could not
/// be determined.
pub fn measure_cmt_diagnosed(
    store: &GfStore,
    input: &MagnitudeInput<'_>,
    borehole_locations: &[String],
    reference_mags: &[(&str, f64)],
) -> Result<CmtResult, CmtFailure> {
    let failure = |reason: &str, detail: Option<String>, n_valid: usize| CmtFailure {
        reason: reason.into(),
        detail,
        n_valid,
        min_stations: MIN_STATIONS,
    };
    let Some(origin) = input.event.origin.as_ref() else {
        return Err(failure("no_origin", None, 0));
    };
    if input.traces.is_empty() {
        return Err(failure("no_waveforms", None, 0));
    }
    let h = origin.hypo;
    let ref_mag = reference_mags
        .iter()
        .map(|&(_, v)| v)
        .find(|v| v.is_finite())
        .unwrap_or(0.0);

    let (mut band, cfg) = standard_band_and_config(ref_mag);
    let (mut ins, mut stats) = gather_inputs(
        store,
        input,
        borehole_locations,
        band,
        cfg.window_s,
        cfg.min_dist_km,
    );
    if ins.len() < 8 && band.lo < HIGHER_BAND.lo {
        let (hi, hi_stats) = gather_inputs(
            store,
            input,
            borehole_locations,
            HIGHER_BAND,
            cfg.window_s,
            cfg.min_dist_km,
        );
        if hi.len() > ins.len() {
            ins = hi;
            stats = hi_stats;
            band = HIGHER_BAND;
        }
    }
    if ins.len() < MIN_STATIONS {
        let max_km = (store.max_dist_m() / 1000.0 - 3.0).round() as i32;
        let min_km = cfg.min_dist_km.max(5.0).round() as i32;
        let (reason, detail) = if stats.broadband_total == 0 {
            ("no_broadband", None)
        } else if stats.in_range < MIN_STATIONS
            && stats.no_response == 0
            && stats.short_window == 0
            && stats.low_snr == 0
        {
            ("out_of_range", Some(format!("{min_km}–{max_km} km")))
        } else if stats.no_response >= stats.short_window
            && stats.no_response >= stats.low_snr
            && stats.no_response > 0
        {
            ("no_response", None)
        } else if stats.short_window >= stats.low_snr && stats.short_window > 0 {
            ("insufficient_window", None)
        } else if stats.low_snr > 0 {
            ("low_snr", Some(format!("{:.2}–{:.2} Hz", band.lo, band.hi)))
        } else if stats.in_range < MIN_STATIONS {
            ("out_of_range", Some(format!("{min_km}–{max_km} km")))
        } else {
            ("too_few_stations", None)
        };
        return Err(failure(reason, detail, ins.len()));
    }

    let Some(result) = invert(store, &ins, h.lat, h.lon, h.depth_km, band, &cfg) else {
        return Err(failure("inversion_failed", None, ins.len()));
    };
    if let Err(msg) = mw_star_agrees(result.mw, reference_mags) {
        return Err(failure("mag_disagreement", Some(msg), result.n_sta));
    }
    Ok(result)
}

/// High-level CMT inversion for a located event (gdms-eq `GatherFor` + `Invert` + `MwStarAgrees`).
pub fn measure_cmt(
    store: &GfStore,
    input: &MagnitudeInput<'_>,
    borehole_locations: &[String],
    reference_mags: &[(&str, f64)],
) -> Option<CmtResult> {
    measure_cmt_diagnosed(store, input, borehole_locations, reference_mags).ok()
}

// ---------------------------------------------------------------- binary helpers

/// What a store file says before its traces.
struct Header {
    /// Numbers of depths, distances and components.
    n: [i32; 3],
    /// `deltat`, `depth0_m`, `ddepth_m`, `dist0_m`, `ddist_m`.
    grid: [f64; 5],
}

impl Header {
    /// Reads the header after the magic.
    fn read(cur: &mut LeBytes) -> io::Result<Self> {
        let n = [cur.i32()?, cur.i32()?, cur.i32()?];
        let grid = [cur.f64()?, cur.f64()?, cur.f64()?, cur.f64()?, cur.f64()?];
        let [deltat, _, ddepth_m, _, ddist_m] = grid;
        let positive = |x: f64| x.is_finite() && x > 0.0;
        if n[0] <= 0
            || n[1] <= 0
            || n[2] < 10
            || ![deltat, ddepth_m, ddist_m].into_iter().all(positive)
        {
            return Err(invalid("invalid store dimensions"));
        }
        Ok(Self { n, grid })
    }

    /// How many traces follow.
    fn traces(&self) -> io::Result<usize> {
        self.n
            .iter()
            .try_fold(1usize, |total, &n| total.checked_mul(n as usize))
            .ok_or_else(|| invalid("trace count overflow"))
    }

    fn store(self, traces: Vec<GfTrace>) -> GfStore {
        let [deltat, depth0_m, ddepth_m, dist0_m, ddist_m] = self.grid;
        let [n_depth, n_dist, n_comp] = self.n.map(|n| n as usize);
        GfStore {
            deltat,
            depth0_m,
            ddepth_m,
            dist0_m,
            ddist_m,
            n_depth,
            n_dist,
            n_comp,
            traces,
        }
    }
}

fn invalid(what: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("Green's-function store: {what}"),
    )
}

/// Little-endian reader over an in-memory byte slice; running out of bytes is
/// `UnexpectedEof`, like `Read::read_exact`.
struct LeBytes<'a>(&'a [u8]);

impl LeBytes<'_> {
    fn take<const N: usize>(&mut self) -> io::Result<[u8; N]> {
        let (head, rest) = self.0.split_first_chunk::<N>().ok_or_else(truncated)?;
        self.0 = rest;
        Ok(*head)
    }

    fn i32(&mut self) -> io::Result<i32> {
        self.take().map(i32::from_le_bytes)
    }

    fn f32(&mut self) -> io::Result<f32> {
        self.take().map(f32::from_le_bytes)
    }

    fn f64(&mut self) -> io::Result<f64> {
        self.take().map(f64::from_le_bytes)
    }

    fn f32s(&mut self, len: usize) -> io::Result<Vec<f32>> {
        let bytes = len
            .checked_mul(4)
            .filter(|&b| b <= self.0.len())
            .ok_or_else(truncated)?;
        let (head, rest) = self.0.split_at(bytes);
        self.0 = rest;
        Ok(head
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&b| f32::from_le_bytes(b))
            .collect())
    }
}

fn truncated() -> io::Error {
    io::Error::new(
        io::ErrorKind::UnexpectedEof,
        "truncated Green's-function store",
    )
}

#[cfg(test)]
#[path = "cmt_reference.rs"]
mod reference;

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::OnceLock;
    use std::time::Instant;

    fn gf_store_path() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/gf/gf_taiwan_reg.bin.zst")
    }

    fn shared_store() -> &'static GfStore {
        static STORE: OnceLock<GfStore> = OnceLock::new();
        STORE.get_or_init(|| GfStore::load(gf_store_path()).expect("load Taiwan GF store"))
    }

    impl GfStore {
        /// Unfiltered 10 elementary seismograms interpolated at `dist_m` (metres).
        fn elementary(&self, id: usize, dist_m: f64, i0: i32, n: usize) -> Option<[Vec<f64>; 10]> {
            let x = (dist_m - self.dist0_m) / self.ddist_m;
            let mut ir = x.floor() as isize;
            if ir < 0 || (ir as usize) >= self.n_dist.saturating_sub(1) {
                if ir as usize == self.n_dist.saturating_sub(1) && (x - ir as f64) < 1e-9 {
                    ir -= 1;
                } else {
                    return None;
                }
            }
            let ir = ir as usize;
            let w = x - ir as f64;
            let g: [Vec<f64>; 10] = std::array::from_fn(|k| {
                let a = self.at(id, ir, k);
                let b = self.at(id, ir + 1, k);
                (0..n)
                    .map(|i| (1.0 - w) * a.value(i0 + i as i32) + w * b.value(i0 + i as i32))
                    .collect()
            });
            Some(g)
        }

        /// Unit-moment-tensor basis `[component 0..6][N, E, U][sample]` (m per N·m).
        fn basis(
            &self,
            depth_idx: usize,
            dist_m: f64,
            az_deg: f64,
            baz_deg: f64,
            i0: i32,
            n: usize,
        ) -> Option<[[Vec<f64>; 3]; 6]> {
            let g = self.elementary(depth_idx, dist_m, i0, n)?;
            let (sa, ca) = az_deg.to_radians().sin_cos();
            let (s2a, c2a) = (2.0 * az_deg).to_radians().sin_cos();
            let (sb, cb) = (baz_deg.to_radians() - std::f64::consts::PI).sin_cos();

            let b: [[Vec<f64>; 3]; 6] = std::array::from_fn(|k| {
                let mut m = [0.0f64; 6];
                m[k] = 1.0;
                let f0 = m[0] * ca * ca + m[1] * sa * sa + m[3] * s2a;
                let f1 = m[4] * ca + m[5] * sa;
                let f2 = m[2];
                let f3 = 0.5 * (m[1] - m[0]) * s2a + m[3] * c2a;
                let f4 = m[5] * ca - m[4] * sa;
                let f5 = m[0] * sa * sa + m[1] * ca * ca - m[3] * s2a;
                let mut north = vec![0.0; n];
                let mut east = vec![0.0; n];
                let mut up = vec![0.0; n];
                for i in 0..n {
                    let r = f0 * g[0][i] + f1 * g[1][i] + f2 * g[2][i] + f5 * g[8][i];
                    let t = f3 * g[3][i] + f4 * g[4][i];
                    let dn = f0 * g[5][i] + f1 * g[6][i] + f2 * g[7][i] + f5 * g[9][i];
                    north[i] = cb * r - sb * t;
                    east[i] = sb * r + cb * t;
                    up[i] = -dn;
                }
                [north, east, up]
            });
            Some(b)
        }
    }

    /// Forward synthetic displacement `[N, E, U]` (m) from a 6-component basis.
    fn synthetic(basis: &[[Vec<f64>; 3]; 6], mt: MomentTensor) -> [Vec<f64>; 3] {
        let n = basis[0][0].len();
        std::array::from_fn(|c| {
            let mut out = vec![0.0; n];
            for (k, &mk) in mt.iter().enumerate() {
                if mk == 0.0 {
                    continue;
                }
                for (dst, &src) in out.iter_mut().zip(&basis[k][c]) {
                    *dst += mk * src;
                }
            }
            out
        })
    }

    fn lcg(state: &mut u64) -> f64 {
        *state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (*state >> 11) as f64 / (1u64 << 53) as f64 - 0.5
    }

    const SRC: (f64, f64, f64) = (23.8, 121.4, 16.0);

    /// Noisy, distorted synthetic inputs with the quirks the grid search has to
    /// skip: a missing component, a component too short for the fit window, a
    /// station beyond the store's distance range, and per-station windows.
    fn noisy_inputs(store: &GfStore, band: CmtBand) -> Vec<CmtInput> {
        let (src_lat, src_lon, src_depth_km) = SRC;
        let depth_id = store.depth_index(src_depth_km * 1000.0).unwrap();
        let mt = double_couple(
            FocalPlane {
                strike: 35.0,
                dip: 50.0,
                rake: 85.0,
            },
            10f64.powf(1.5 * 4.6 + 9.1),
        );
        let sos = sos_band(band, 1.0 / store.deltat);
        let n_series = ((SPAN_BEFORE + SPAN_AFTER) / store.deltat).round() as usize;
        let i0_series = -(SPAN_BEFORE / store.deltat).round() as i32;
        let coords = [
            (24.75, 121.65),
            (24.30, 120.70),
            (23.10, 120.65),
            (22.85, 121.15),
            (23.45, 120.45),
            (25.05, 121.50),
            (24.10, 120.40),
            (22.60, 120.60),
            (23.00, 121.35),
            (24.60, 121.00),
            (22.30, 120.90),
            (25.20, 121.80),
        ];
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut out = Vec::new();
        for (k, &(slat, slon)) in coords.iter().enumerate() {
            let (dist, az, back_az) = distance_azimuth(src_lat, src_lon, slat, slon);
            let basis = store
                .basis(depth_id, dist * 1000.0, az, back_az, i0_series, n_series)
                .expect("station inside GF store");
            let mut syn = synthetic(&basis, mt);
            let gain = 1.0 + 0.6 * lcg(&mut seed);
            let lag = k % 4;
            for s in &mut syn {
                let peak = s.iter().fold(0.0f64, |m, v| m.max(v.abs()));
                s.rotate_right(lag);
                for v in s.iter_mut() {
                    *v = *v * gain + 0.2 * peak * lcg(&mut seed);
                }
                sosfiltfilt(&sos, s).unwrap();
            }
            let [sn, se, sz] = syn;
            let mut comp = [Some(sn), Some(se), Some(sz)];
            if k == 3 {
                comp[1] = None;
            }
            if k == 5 {
                comp[2].as_mut().unwrap().truncate(300);
            }
            out.push(CmtInput {
                station: StationId::new("TW", &format!("S{k:02}")),
                loc: "10".into(),
                lat: slat,
                lon: slon,
                dist_km: dist,
                comp,
                snr: [50.0, 50.0, 50.0],
                tp_s: dist.hypot(src_depth_km) / 6.0,
                from_s: if k % 3 == 0 { 50.0 } else { 0.0 },
                len_s: 90.0,
            });
        }
        // Beyond the store's distance range: the basis is None at every trial.
        let far_km = store.max_dist_m() / 1000.0 + 40.0;
        let (flat, flon) = destination(src_lat, src_lon, 20.0, far_km);
        let mut far = out[0].clone();
        far.station = StationId::new("TW", "FAR");
        far.lat = flat;
        far.lon = flon;
        far.dist_km = far_km;
        out.push(far);
        out
    }

    fn result_bits(r: &CmtResult) -> Vec<u64> {
        let mut v = vec![
            r.lat.to_bits(),
            r.lon.to_bits(),
            r.depth_km.to_bits(),
            r.shift_s.to_bits(),
        ];
        v.extend(r.mt.iter().map(|x| x.to_bits()));
        v.extend([r.m0, r.mw, r.dc].map(f64::to_bits));
        for p in [r.plane1, r.plane2] {
            v.extend([p.strike, p.dip, p.rake].map(f64::to_bits));
        }
        v.extend([
            r.vr.to_bits(),
            r.n_sta as u64,
            r.n_comp as u64,
            r.gap_deg.to_bits(),
            r.band.lo.to_bits(),
            r.band.hi.to_bits(),
            u64::from(r.quality),
            r.fits.len() as u64,
        ]);
        for f in &r.fits {
            v.extend(f.station.to_string().bytes().map(u64::from));
            v.extend(f.loc.bytes().map(u64::from));
            v.extend(
                [
                    f.dist_km,
                    f.az_deg,
                    f.shift_s,
                    f.window_from_s,
                    f.window_len_s,
                ]
                .map(f64::to_bits),
            );
            v.extend(f.cc.map(f64::to_bits));
            for c in f.obs.iter().chain(&f.syn) {
                match c {
                    None => v.push(u64::MAX),
                    Some(x) => {
                        v.push(x.len() as u64);
                        v.extend(x.iter().map(|y| y.to_bits()));
                    }
                }
            }
        }
        v
    }

    fn assert_same_result(label: &str, got: Option<&CmtResult>, want: Option<&CmtResult>) {
        match (got, want) {
            (None, None) => {}
            (Some(g), Some(w)) => {
                let (gb, wb) = (result_bits(g), result_bits(w));
                let first = gb.iter().zip(&wb).position(|(a, b)| a != b);
                assert!(
                    gb == wb,
                    "{label}: CMT result differs from the reference (len {} vs {}, first diff at {first:?})",
                    gb.len(),
                    wb.len()
                );
            }
            _ => panic!(
                "{label}: got {:?} vs reference {:?}",
                got.map(|r| r.mw),
                want.map(|r| r.mw)
            ),
        }
    }

    fn golden_configs() -> Vec<(&'static str, CmtConfig, bool)> {
        vec![
            (
                "absolute, weighted, offsets, drop_worst",
                CmtConfig {
                    depth_range_km: 4.0,
                    offsets_km: vec![-5.0, 0.0, 5.0],
                    shifts_s: vec![-2.0, 0.0, 1.0],
                    absolute_time: true,
                    window_s: 90.0,
                    min_dist_km: 40.0,
                    drop_worst: 0.25,
                    ..CmtConfig::default()
                },
                false,
            ),
            (
                "relative time, unweighted",
                CmtConfig {
                    depth_range_km: 2.0,
                    offsets_km: vec![0.0, 5.0],
                    shifts_s: vec![0.0, 1.0],
                    absolute_time: false,
                    unweighted: true,
                    window_s: 90.0,
                    ..CmtConfig::default()
                },
                false,
            ),
            (
                "per-station windows, shifts leaving the node window",
                CmtConfig {
                    depth_range_km: 2.0,
                    offsets_km: vec![0.0],
                    shifts_s: vec![0.0, 30.0, 70.0, 140.0, -400.0],
                    absolute_time: true,
                    window_s: 0.0,
                    min_dist_km: 40.0,
                    ..CmtConfig::default()
                },
                false,
            ),
            (
                "P-relative windows (len_s = 0), relative time",
                CmtConfig {
                    depth_range_km: 2.0,
                    offsets_km: vec![0.0],
                    shifts_s: vec![0.0, 1.0, 2.0],
                    drop_worst: 0.25,
                    ..CmtConfig::default()
                },
                true,
            ),
        ]
    }

    #[test]
    fn gf_parse_matches_reference_bit_for_bit() {
        let raw = compact::tests::write_plain(shared_store());
        let got = GfStore::from_raw_bytes(&raw).expect("parse");
        let want = reference::gf_from_raw_bytes(&raw).expect("reference parse");
        assert_eq!(
            [
                got.deltat,
                got.depth0_m,
                got.ddepth_m,
                got.dist0_m,
                got.ddist_m
            ]
            .map(f64::to_bits),
            [
                want.deltat,
                want.depth0_m,
                want.ddepth_m,
                want.dist0_m,
                want.ddist_m
            ]
            .map(f64::to_bits)
        );
        assert_eq!(
            (got.n_depth, got.n_dist, got.n_comp),
            (want.n_depth, want.n_dist, want.n_comp)
        );
        assert_eq!(got.traces.len(), want.traces.len());
        for (g, w) in got.traces.iter().zip(&want.traces) {
            assert_eq!(g.itmin, w.itmin);
            assert_eq!(g.begin.to_bits(), w.begin.to_bits());
            assert_eq!(g.end.to_bits(), w.end.to_bits());
            assert!(
                g.data
                    .iter()
                    .map(|x| x.to_bits())
                    .eq(w.data.iter().map(|x| x.to_bits()))
            );
        }
        // Truncated and corrupt inputs fail the same way.
        for cut in [0, 3, 4, 20, 52, 60, 70, raw.len() / 2] {
            assert_eq!(
                GfStore::from_raw_bytes(&raw[..cut])
                    .map(|_| ())
                    .map_err(|e| e.kind()),
                reference::gf_from_raw_bytes(&raw[..cut])
                    .map(|_| ())
                    .map_err(|e| e.kind()),
                "cut at {cut}"
            );
        }
    }

    #[test]
    fn filtered_basis_matches_reference_bit_for_bit() {
        let store = shared_store();
        let band = CmtBand { lo: 0.02, hi: 0.05 };
        let new = FilteredStore::new(store, band);
        let old = reference::FilteredStore::new(store, band);
        let max_m = store.max_dist_m();
        let mut seed = 7u64;
        let mut cases = 0;
        let mut some = 0;
        for id in [
            0,
            3,
            store.depth_index(16_000.0).unwrap(),
            store.n_depth - 1,
        ] {
            for _ in 0..40 {
                let dist_m = (lcg(&mut seed) + 0.5) * (max_m + 20_000.0) - 10_000.0;
                let az = (lcg(&mut seed) + 0.5) * 360.0;
                let baz = (lcg(&mut seed) + 0.5) * 360.0;
                let i0 = (lcg(&mut seed) * 1000.0).round() as i32;
                let n = 1 + ((lcg(&mut seed) + 0.5) * 400.0) as usize;
                for (i0, n) in [(i0, n), (-120, 180), (-121, 180), (780, 180), (781, 180)] {
                    cases += 1;
                    let got = new.basis(id, dist_m, az, baz, i0, n);
                    let want = old.basis(id, dist_m, az, baz, i0, n);
                    assert_eq!(got.is_some(), want.is_some(), "{id} {dist_m} {i0} {n}");
                    let (Some(got), Some(want)) = (got, want) else {
                        continue;
                    };
                    some += 1;
                    for (p, want_p) in want.iter().enumerate() {
                        for (c, want_pc) in want_p.iter().enumerate() {
                            assert!(
                                got.comp(p, c)
                                    .iter()
                                    .map(|x| x.to_bits())
                                    .eq(want_pc.iter().map(|x| x.to_bits())),
                                "basis {p}/{c} differs at {id} {dist_m} {az} {baz} {i0} {n}"
                            );
                        }
                    }
                }
            }
        }
        assert!(some > cases / 4 && some < cases, "{some} of {cases}");
    }

    #[test]
    fn invert_matches_reference_bit_for_bit() {
        let store = shared_store();
        let band = CmtBand { lo: 0.02, hi: 0.05 };
        let base = noisy_inputs(store, band);
        let (lat, lon, depth_km) = SRC;
        for (label, cfg, p_relative) in golden_configs() {
            let mut inputs = base.clone();
            if p_relative {
                for input in &mut inputs {
                    input.len_s = 0.0;
                }
            }
            let got = invert(store, &inputs, lat, lon, depth_km, band, &cfg);
            let want = reference::invert(store, &inputs, lat, lon, depth_km, band, &cfg);
            assert!(want.is_some(), "{label}: reference found no solution");
            assert_same_result(label, got.as_ref(), want.as_ref());
            // The single-round search agrees too (no QC rounds in between).
            let cfg = cfg.with_defaults();
            let filtered = FilteredStore::new(store, band);
            let got = search_once(&filtered, &inputs, lat, lon, depth_km, band, &cfg);
            let want = reference::search_once(store, &inputs, lat, lon, depth_km, band, &cfg);
            assert_same_result(label, got.as_ref(), want.as_ref());
        }
    }

    /// Earthquakes of any depth and mechanism, seen at random stations with
    /// noise and made with the plain store, inverted with it and with the
    /// asset: `QN_GF_SOURCE=plain.bin.zst cargo test --release -p qn-magnitude
    /// --lib -- --ignored --nocapture the_asset_gives`
    #[test]
    #[ignore = "needs the plain store, which is not in the repository"]
    fn the_asset_gives_the_solutions_of_the_plain_store() {
        let plain = GfStore::load(std::env::var_os("QN_GF_SOURCE").unwrap()).unwrap();
        let asset = shared_store();
        let one = |k: u64| {
            let mut seed = 0x9e37_79b9_7f4a_7c15 ^ (k * 0x1234_5678_9abc);
            let mut within = |lo: f64, hi: f64| lo + (hi - lo) * (0.5 + lcg(&mut seed));
            let mag = within(3.6, 6.8);
            let (band, cfg) = if k % 4 == 3 {
                (HIGHER_BAND, standard_band_and_config(mag).1)
            } else {
                standard_band_and_config(mag)
            };
            let (lat, lon, depth_km) = (23.8, 121.4, within(3.0, 90.0));
            let plane = FocalPlane {
                strike: within(0.0, 360.0),
                dip: within(10.0, 90.0),
                rake: within(-180.0, 180.0),
            };
            let mt = double_couple(plane, 10f64.powf(1.5 * mag + 9.1));
            let id = plain.depth_index(depth_km * 1000.0).unwrap();
            let sos = sos_band(band, 1.0 / plain.deltat);
            let n = ((SPAN_BEFORE + SPAN_AFTER) / plain.deltat).round() as usize;
            let i0 = -(SPAN_BEFORE / plain.deltat).round() as i32;
            let inputs: Vec<CmtInput> = (0..12)
                .map(|j| {
                    let (az, far) = (within(0.0, 360.0), within(5.0, 220.0));
                    let (slat, slon) = destination(lat, lon, az, far);
                    let (dist, az, back) = distance_azimuth(lat, lon, slat, slon);
                    let basis = plain.basis(id, dist * 1000.0, az, back, i0, n).unwrap();
                    let mut syn = synthetic(&basis, mt);
                    for s in &mut syn {
                        sosfiltfilt(&sos, s).unwrap();
                        let peak = s.iter().fold(0.0f64, |m, v| m.max(v.abs()));
                        let mut noise: Vec<f64> =
                            s.iter().map(|_| peak * within(-1.0, 1.0)).collect();
                        sosfiltfilt(&sos, &mut noise).unwrap();
                        s.iter_mut().zip(noise).for_each(|(v, x)| *v += x);
                    }
                    CmtInput {
                        station: StationId::new("TW", &format!("S{j:02}")),
                        loc: "10".into(),
                        lat: slat,
                        lon: slon,
                        dist_km: dist,
                        comp: syn.map(Some),
                        snr: [50.0; 3],
                        tp_s: dist.hypot(depth_km) / 6.0,
                        from_s: 0.0,
                        len_s: 0.0,
                    }
                })
                .collect();
            let [a, b] =
                [&plain, asset].map(|store| invert(store, &inputs, lat, lon, depth_km, band, &cfg));
            assert_eq!(a.is_some(), b.is_some(), "event {k}");
            let (a, b) = (a?, b?);
            let node = (a.lat, a.lon, a.depth_km, a.shift_s, a.quality, a.n_sta)
                == (b.lat, b.lon, b.depth_km, b.shift_s, b.quality, b.n_sta);
            let norm = |m: MomentTensor| {
                let [nn, ee, dd, ne, nd, ed] = m;
                (nn * nn + ee * ee + dd * dd + 2.0 * (ne * ne + nd * nd + ed * ed)).sqrt()
            };
            let tensor = norm(std::array::from_fn(|i| a.mt[i] - b.mt[i])) / norm(a.mt);
            Some((node, (a.mw - b.mw).abs(), tensor, (a.vr - b.vr).abs(), a.vr))
        };
        let all: Vec<_> = (0..400u64).into_par_iter().filter_map(one).collect();
        let worst = |mut v: Vec<f64>| {
            v.sort_by(f64::total_cmp);
            [v[v.len() / 2], v[v.len() * 99 / 100], v[v.len() - 1]]
        };
        let same = all.iter().filter(|x| x.0).count();
        println!(
            "{} solutions, {same} at the same place, time, quality and stations",
            all.len()
        );
        let mw = worst(all.iter().map(|x| x.1).collect());
        println!("median, 99 %, largest: Mw {mw:.5?}");
        assert!(all.len() > 300 && same * 100 >= 99 * all.len() && mw[2] < 0.01);
        println!("tensor {:.5?}", worst(all.iter().map(|x| x.2).collect()));
        println!(
            "variance reduction {:.5?}, itself {:.2?}",
            worst(all.iter().map(|x| x.3).collect()),
            worst(all.iter().map(|x| x.4).collect())
        );
    }

    /// `cargo test --release -p qn-magnitude --lib -- --ignored --nocapture cmt_timing`
    #[test]
    #[ignore = "timing only"]
    fn cmt_timing_reference_vs_live() {
        let store = shared_store();
        let band = CmtBand { lo: 0.02, hi: 0.05 };
        let inputs = noisy_inputs(store, band);
        let (lat, lon, depth_km) = SRC;
        let standard = CmtConfig {
            depth_range_km: 12.0,
            offsets_km: vec![-10.0, -5.0, 0.0, 5.0, 10.0],
            shifts_s: (-3..=6).map(f64::from).collect(),
            absolute_time: true,
            window_s: 90.0,
            min_dist_km: 40.0,
            drop_worst: 0.25,
            ..CmtConfig::default()
        };
        let relative = CmtConfig {
            window_s: 90.0,
            ..CmtConfig::default()
        };
        for (label, cfg) in [
            ("standard grid", &standard),
            ("default relative", &relative),
        ] {
            let mut best = [f64::INFINITY; 2];
            for _ in 0..5 {
                let t = Instant::now();
                let want = reference::invert(store, &inputs, lat, lon, depth_km, band, cfg);
                best[0] = best[0].min(t.elapsed().as_secs_f64());
                let t = Instant::now();
                let got = invert(store, &inputs, lat, lon, depth_km, band, cfg);
                best[1] = best[1].min(t.elapsed().as_secs_f64());
                assert_same_result(label, got.as_ref(), want.as_ref());
            }
            println!(
                "invert {label}: reference {:.1} ms -> live {:.1} ms ({:.1}x)",
                best[0] * 1e3,
                best[1] * 1e3,
                best[0] / best[1]
            );
        }
        let new = FilteredStore::new(store, band);
        let old = reference::FilteredStore::new(store, band);
        let id = store.depth_index(16_000.0).unwrap();
        let (dist, az, baz, i0, n) = (103_456.7, 37.0, 217.5, -20, 180);
        let _ = (
            new.basis(id, dist, az, baz, i0, n),
            old.basis(id, dist, az, baz, i0, n),
        );
        let mut best = [f64::INFINITY; 2];
        for _ in 0..5 {
            let t = Instant::now();
            for _ in 0..2000 {
                std::hint::black_box(old.basis(id, dist, az, baz, i0, n));
            }
            best[0] = best[0].min(t.elapsed().as_secs_f64() / 2000.0);
            let t = Instant::now();
            for _ in 0..2000 {
                std::hint::black_box(new.basis(id, dist, az, baz, i0, n));
            }
            best[1] = best[1].min(t.elapsed().as_secs_f64() / 2000.0);
        }
        println!(
            "FilteredStore::basis n=180: reference {:.2} us -> live {:.2} us",
            best[0] * 1e6,
            best[1] * 1e6
        );
        let raw = compact::tests::write_plain(shared_store());
        let mut best = [f64::INFINITY; 2];
        for _ in 0..5 {
            let t = Instant::now();
            std::hint::black_box(reference::gf_from_raw_bytes(&raw).unwrap());
            best[0] = best[0].min(t.elapsed().as_secs_f64());
            let t = Instant::now();
            std::hint::black_box(GfStore::from_raw_bytes(&raw).unwrap());
            best[1] = best[1].min(t.elapsed().as_secs_f64());
        }
        println!(
            "GFS1 parse: reference {:.1} ms -> live {:.1} ms",
            best[0] * 1e3,
            best[1] * 1e3
        );
    }

    #[test]
    fn double_couple_and_decompose_round_trip() {
        let plane = FocalPlane {
            strike: 25.0,
            dip: 55.0,
            rake: 70.0,
        };
        let m0 = 1.0e16; // Mw ≈ 4.6
        let mt = double_couple(plane, m0);
        // Trace of a pure double couple is zero.
        assert!((mt[0] + mt[1] + mt[2]).abs() < 1e-6 * m0);

        let (got_m0, dc, p1, p2) = decompose_mt(mt);
        assert!((got_m0 - m0).abs() / m0 < 1e-6, "got_m0={got_m0} vs {m0}");
        assert!((dc - 1.0).abs() < 1e-6, "dc={dc}");

        // Reconstructing from either nodal plane must reproduce the same moment tensor.
        let mt1 = double_couple(p1, got_m0);
        let mt2 = double_couple(p2, got_m0);
        for i in 0..6 {
            assert!((mt1[i] - mt[i]).abs() < 1e-5 * m0);
            assert!((mt2[i] - mt[i]).abs() < 1e-5 * m0);
        }
    }

    /// [`fit_qc`] and [`drop_worst`] against their definitions worked out
    /// fit by fit, over random fits with missing components, silent
    /// synthetics, repeated sites and inputs without a fit.
    #[test]
    fn station_qc_follows_its_definition() {
        let store = shared_store();
        let band = CmtBand { lo: 0.02, hi: 0.05 };
        let inputs = noisy_inputs(store, band);
        let (lat, lon, depth_km) = SRC;
        let base = invert(
            store,
            &inputs,
            lat,
            lon,
            depth_km,
            band,
            &CmtConfig::default(),
        )
        .expect("a solution");
        let codes = |v: &[CmtInput]| -> Vec<String> {
            v.iter()
                .map(|i| format!("{}.{}", i.station, i.loc))
                .collect()
        };
        let mut seed = 11u64;
        let (mut kept, mut lost) = (0, 0);
        for _ in 0..200 {
            let mut r = base.clone();
            for f in &mut r.fits {
                let gain = 10f64.powf(2.0 * lcg(&mut seed));
                let quiet = lcg(&mut seed) > 0.45;
                for c in 0..3 {
                    f.cc[c] = 0.7 + lcg(&mut seed);
                    if lcg(&mut seed) > 0.35 {
                        (f.obs[c], f.syn[c]) = (None, None);
                    }
                    for v in f.syn[c].iter_mut().flatten() {
                        *v *= if quiet { 0.0 } else { gain };
                    }
                }
            }
            let twin = (r.fits.len() as f64 * (lcg(&mut seed) + 0.5)) as usize;
            let mut twin = r.fits[twin].clone();
            twin.cc = [0.1; 3];
            r.fits.push(twin);

            let fit_of = |i: &CmtInput| {
                let same = |f: &&CmtFit| f.station == i.station && f.loc == i.loc;
                r.fits.iter().rfind(same)
            };
            let ratio = |f: &CmtFit| (rms_all(&f.obs) / rms_all(&f.syn)).log10();
            let mut ratios: Vec<f64> = r.fits.iter().map(ratio).collect();
            ratios.retain(|x| x.is_finite());
            ratios.sort_by(f64::total_cmp);
            let median = ratios[ratios.len() / 2];
            let mut want = inputs.clone();
            want.retain(|i| {
                fit_of(i).is_some_and(|f| {
                    let cc: Vec<f64> = (0..3)
                        .filter(|&c| f.obs[c].is_some())
                        .map(|c| f.cc[c])
                        .collect();
                    cc.iter().sum::<f64>() / cc.len() as f64 >= 0.4
                        && (ratio(f) - median).abs() <= 3f64.log10()
                })
            });
            let got = fit_qc(&inputs, &r);
            assert_eq!(codes(&got), codes(&want));
            kept += got.len();
            lost += inputs.len() - got.len();

            let vr = |i: &CmtInput| fit_of(i).map(|f| standard_vr(std::slice::from_ref(f)));
            let mut want = inputs.clone();
            want.retain(|i| vr(i).is_some());
            want.sort_by(|a, b| vr(b).unwrap().total_cmp(&vr(a).unwrap()));
            want.truncate(want.len() - want.len() / 4);
            assert_eq!(codes(&drop_worst(inputs.clone(), &r, 0.25)), codes(&want));
        }
        assert!(kept > 200 && lost > 200, "{kept} kept, {lost} lost");
    }

    #[test]
    fn mw_star_agreement_rejects_large_discrepancy() {
        assert!(mw_star_agrees(4.5, &[("Mw", 4.7), ("ML", 5.0)]).is_ok());
        assert!(mw_star_agrees(4.6, &[("Mw", f64::NAN), ("ML", 1.7)]).is_err());
        assert!(mw_star_agrees(4.2, &[]).is_ok());
    }

    #[test]
    fn synthetic_cmt_inversion_recovers_moment_and_mechanism() {
        let path = gf_store_path();
        assert!(
            path.exists(),
            "missing bundled GF store at {}",
            path.display()
        );
        let store = GfStore::load(&path).expect("load Taiwan GF store");
        assert!(store.n_depth > 10 && store.n_dist > 20 && store.n_comp >= 10);

        let src_lat = 23.8;
        let src_lon = 121.4;
        let src_depth_km = 16.0;
        let depth_id = store.depth_index(src_depth_km * 1000.0).unwrap();
        let true_plane = FocalPlane {
            strike: 35.0,
            dip: 50.0,
            rake: 85.0,
        };
        let true_mw = 4.6;
        let true_m0 = 10.0_f64.powf(1.5 * true_mw + 9.1);
        let true_mt = double_couple(true_plane, true_m0);

        let band = CmtBand { lo: 0.02, hi: 0.05 };
        let sos = sos_band(band, 1.0 / store.deltat);
        let n_series = ((SPAN_BEFORE + SPAN_AFTER) / store.deltat).round() as usize;
        let i0_series = -(SPAN_BEFORE / store.deltat).round() as i32;

        // 5 well-distributed Taiwan regional stations at 70–140 km.
        let sta_coords = [
            ("S01", 24.75, 121.65),
            ("S02", 24.30, 120.70),
            ("S03", 23.10, 120.65),
            ("S04", 22.85, 121.15),
            ("S05", 23.45, 120.45),
        ];

        let mut inputs = Vec::new();
        for (code, slat, slon) in sta_coords {
            let (dist, az, back_az) = distance_azimuth(src_lat, src_lon, slat, slon);
            let basis = store
                .basis(depth_id, dist * 1000.0, az, back_az, i0_series, n_series)
                .expect("station inside GF store");
            let mut syn = synthetic(&basis, true_mt);
            for s in &mut syn {
                sosfiltfilt(&sos, s).unwrap();
            }
            let [sn, se, sz] = syn;
            let comp = [Some(sn), Some(se), Some(sz)];
            inputs.push(CmtInput {
                station: StationId::new("TW", code),
                loc: "10".into(),
                lat: slat,
                lon: slon,
                dist_km: dist,
                comp,
                snr: [50.0, 50.0, 50.0],
                tp_s: dist.hypot(src_depth_km) / 6.0,
                from_s: 0.0,
                len_s: 90.0,
            });
        }

        let cfg = CmtConfig {
            depth_range_km: 4.0,
            offsets_km: vec![0.0],
            shifts_s: vec![0.0],
            absolute_time: true,
            unweighted: true,
            window_s: 90.0,
            min_dist_km: 40.0,
            ..CmtConfig::default()
        };

        let result = invert(&store, &inputs, src_lat, src_lon, src_depth_km, band, &cfg)
            .expect("CMT inversion should succeed");

        assert!(
            (result.mw - true_mw).abs() < 0.05,
            "expected Mw {true_mw:.2}, got {:.2}",
            result.mw
        );
        assert!(result.vr > 0.95, "expected VR > 0.95, got {:.3}", result.vr);
        assert!(result.dc > 0.95, "expected DC > 0.95, got {:.3}", result.dc);
        assert_eq!(result.n_sta, 5);
        assert_eq!(result.quality, 'A');
    }
}
