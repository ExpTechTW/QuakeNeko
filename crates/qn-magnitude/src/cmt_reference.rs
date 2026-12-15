//! Verbatim copy of the CMT grid search as it was before the basis/shift
//! sharing rewrite (HEAD 6aa399c), kept only as a bit-for-bit reference for
//! `cmt::tests`. Do not edit: the tests compare the live code against it with
//! `to_bits()`.

#![allow(clippy::all)]

use std::collections::HashMap;
use std::io::{self, Read};

use parking_lot::Mutex;
use qn_core::geo::{azimuthal_gap, distance_azimuth};
use qn_dsp::{Sos, sosfiltfilt};
use rayon::prelude::*;

use super::{
    CmtBand, CmtConfig, CmtFit, CmtInput, CmtResult, GfStore, GfTrace, MomentTensor, SPAN_AFTER,
    SPAN_BEFORE, amplitude_qc, best_lag, corr, decompose_mt, drop_worst, fit_qc, fit_window,
    geo_offset, quality_grade, solve5, sos_band, standard_vr,
};

/// Old `GfStore::from_raw_bytes` (one f32 at a time through `io::Cursor`).
pub(super) fn gf_from_raw_bytes(raw: &[u8]) -> io::Result<GfStore> {
    let mut cur = io::Cursor::new(raw);
    let mut magic = [0u8; 4];
    cur.read_exact(&mut magic)?;
    if &magic != b"GFS1" {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "not a GFS1 Green's-function store",
        ));
    }

    let nd = read_i32_le(&mut cur)?;
    let nr = read_i32_le(&mut cur)?;
    let nc = read_i32_le(&mut cur)?;
    let deltat = read_f64_le(&mut cur)?;
    let depth0_m = read_f64_le(&mut cur)?;
    let ddepth_m = read_f64_le(&mut cur)?;
    let dist0_m = read_f64_le(&mut cur)?;
    let ddist_m = read_f64_le(&mut cur)?;

    if nd <= 0
        || nr <= 0
        || nc < 10
        || !deltat.is_finite()
        || deltat <= 0.0
        || !ddepth_m.is_finite()
        || ddepth_m <= 0.0
        || !ddist_m.is_finite()
        || ddist_m <= 0.0
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid GFS1 header dimensions",
        ));
    }

    let n_depth = nd as usize;
    let n_dist = nr as usize;
    let n_comp = nc as usize;
    let total = n_depth
        .checked_mul(n_dist)
        .and_then(|v| v.checked_mul(n_comp))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "GFS1 trace count overflow"))?;

    let mut traces = Vec::with_capacity(total);
    for _ in 0..total {
        let itmin = read_i32_le(&mut cur)?;
        let n = read_i32_le(&mut cur)?;
        if n < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "negative trace length in GFS1 store",
            ));
        }
        let begin = read_f32_le(&mut cur)?;
        let end = read_f32_le(&mut cur)?;
        let len = n as usize;
        let mut data = Vec::with_capacity(len);
        for _ in 0..len {
            data.push(read_f32_le(&mut cur)?);
        }
        traces.push(GfTrace {
            itmin,
            data,
            begin,
            end,
        });
    }

    Ok(GfStore {
        deltat,
        depth0_m,
        ddepth_m,
        dist0_m,
        ddist_m,
        n_depth,
        n_dist,
        n_comp,
        traces,
    })
}

fn read_i32_le(r: &mut impl Read) -> io::Result<i32> {
    let mut buf = [0u8; 4];
    r.read_exact(&mut buf)?;
    Ok(i32::from_le_bytes(buf))
}

fn read_f32_le(r: &mut impl Read) -> io::Result<f32> {
    let mut buf = [0u8; 4];
    r.read_exact(&mut buf)?;
    Ok(f32::from_le_bytes(buf))
}

fn read_f64_le(r: &mut impl Read) -> io::Result<f64> {
    let mut buf = [0u8; 8];
    r.read_exact(&mut buf)?;
    Ok(f64::from_le_bytes(buf))
}

type FilteredNode = Box<[Vec<f64>; 10]>;

pub(super) struct FilteredStore<'a> {
    store: &'a GfStore,
    sos: Vec<Sos>,
    off: i32,
    n: usize,
    nodes: Mutex<HashMap<(usize, usize), FilteredNode>>,
}

impl<'a> FilteredStore<'a> {
    pub(super) fn new(store: &'a GfStore, band: CmtBand) -> Self {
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

    fn node(&self, id: usize, ir: usize) -> Box<[Vec<f64>; 10]> {
        if let Some(cached) = self.nodes.lock().get(&(id, ir)) {
            return cached.clone();
        }
        let g: [Vec<f64>; 10] = std::array::from_fn(|c| {
            let tr = self.store.at(id, ir, c);
            let mut x: Vec<f64> = (0..self.n).map(|i| tr.value(i as i32 - self.off)).collect();
            let _ = sosfiltfilt(&self.sos, &mut x);
            x
        });
        let boxed = Box::new(g);
        let mut guard = self.nodes.lock();
        guard
            .entry((id, ir))
            .or_insert_with(|| boxed.clone())
            .clone()
    }

    pub(super) fn basis(
        &self,
        id: usize,
        dist_m: f64,
        az_deg: f64,
        baz_deg: f64,
        i0: i32,
        n: usize,
    ) -> Option<[[Vec<f64>; 3]; 5]> {
        let x = (dist_m - self.store.dist0_m) / self.store.ddist_m;
        let ir = x.floor() as isize;
        if ir < 0 || (ir as usize) >= self.store.n_dist.saturating_sub(1) {
            return None;
        }
        let start = i0 + self.off;
        if start < 0 || (start as usize) + n > self.n {
            return None;
        }
        let start = start as usize;
        let ir = ir as usize;
        let w = x - ir as f64;
        let a = self.node(id, ir);
        let c = self.node(id, ir + 1);

        let (sa, ca) = az_deg.to_radians().sin_cos();
        let (s2a, c2a) = (2.0 * az_deg).to_radians().sin_cos();
        let (sb, cb) = (baz_deg.to_radians() - std::f64::consts::PI).sin_cos();

        let full: [[Vec<f64>; 3]; 6] = std::array::from_fn(|k| {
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
                let j = start + i;
                let g = |e: usize| (1.0 - w) * a[e][j] + w * c[e][j];
                let r = f0 * g(0) + f1 * g(1) + f2 * g(2) + f5 * g(8);
                let t = f3 * g(3) + f4 * g(4);
                let dn = f0 * g(5) + f1 * g(6) + f2 * g(7) + f5 * g(9);
                north[i] = cb * r - sb * t;
                east[i] = sb * r + cb * t;
                up[i] = -dn;
            }
            [north, east, up]
        });

        let sub =
            |u: &[f64], v: &[f64]| -> Vec<f64> { u.iter().zip(v).map(|(x, y)| x - y).collect() };
        let b0 = std::array::from_fn(|q| sub(&full[0][q], &full[2][q]));
        let b1 = std::array::from_fn(|q| sub(&full[1][q], &full[2][q]));
        let [_, _, _, b2, b3, b4] = full;
        Some([b0, b1, b2, b3, b4])
    }
}

#[allow(clippy::too_many_arguments, clippy::needless_range_loop)]
pub(super) fn solve_centroid(
    f: &FilteredStore<'_>,
    ins: &[CmtInput],
    lat: f64,
    lon: f64,
    id: usize,
    shift: f64,
    shifts: Option<&[f64]>,
    unweighted: bool,
) -> ([f64; 5], f64, usize) {
    let mut a = [[0.0f64; 5]; 5];
    let mut bb = [0.0f64; 5];
    let mut dd = 0.0;
    let mut nsta = 0usize;

    let inv_dt = 1.0 / f.store.deltat;

    for (k, input) in ins.iter().enumerate() {
        let (dist, az, back_az) = distance_azimuth(lat, lon, input.lat, input.lon);
        let (from, n) = fit_window(input, f.store.deltat);
        let ss = shifts.map_or(0.0, |s| s[k]);
        let i0 = ((from - shift - ss) * inv_dt).round() as i32;
        let Some(basis) = f.basis(id, dist * 1000.0, az, back_az, i0, n) else {
            continue;
        };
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
        // Factor station weight w² out of the O(3·n·15) inner loop by linearity.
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
            let g0 = &basis[0][c][..n];
            let g1 = &basis[1][c][..n];
            let g2 = &basis[2][c][..n];
            let g3 = &basis[3][c][..n];
            let g4 = &basis[4][c][..n];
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
        if used_comp {
            dd += w2 * s_dd;
            for p in 0..5 {
                bb[p] += w2 * s_bb[p];
                for q in p..5 {
                    a[p][q] += w2 * s_a[p][q];
                }
            }
            nsta += 1;
        }
    }

    if nsta < 3 || dd == 0.0 {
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

#[allow(clippy::too_many_arguments)]
pub(super) fn synth_fits(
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
                for p in 0..5 {
                    for i in 0..n {
                        s[i] += m[p] * basis[p][c][i];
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

pub(super) fn search_once(
    store: &GfStore,
    ins: &[CmtInput],
    lat: f64,
    lon: f64,
    depth_km: f64,
    band: CmtBand,
    cfg: &CmtConfig,
) -> Option<CmtResult> {
    if ins.len() < 3 {
        return None;
    }
    let filtered = FilteredStore::new(store, band);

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

    let mut trials = Vec::new();
    for &id in &depths {
        for &dn in &cfg.offsets_km {
            for &de in &cfg.offsets_km {
                let (la, lo) = geo_offset(lat, lon, de, dn);
                for &sh in &cfg.shifts_s {
                    trials.push((la, lo, id, sh));
                }
            }
        }
    }

    let evaluated: Vec<_> = trials
        .par_iter()
        .map(|&(la, lo, id, sh)| {
            let (m, vr, _) = solve_centroid(&filtered, ins, la, lo, id, sh, None, cfg.unweighted);
            (la, lo, id, sh, m, vr)
        })
        .collect();

    let best = evaluated
        .into_iter()
        .filter(|t| t.5.is_finite() && t.5 > 0.0)
        .max_by(|a, b| a.5.total_cmp(&b.5))?;

    let (best_lat, best_lon, best_id, best_shift, mut m, _best_vr) = best;
    let mut shifts = vec![0.0f64; ins.len()];
    if !cfg.absolute_time {
        for _ in 0..2 {
            let fits = synth_fits(
                &filtered, ins, best_lat, best_lon, best_id, best_shift, m, None,
            );
            for (k, ft) in fits.iter().enumerate() {
                if let Some(ft) = ft {
                    shifts[k] = best_lag(&ins[k], ft, store.deltat, cfg.max_shift_s);
                }
            }
            let (next_m, next_vr, _) = solve_centroid(
                &filtered,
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
        &filtered,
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
pub(super) fn invert(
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
    let mut last: Option<CmtResult> = None;
    for round in 0..4 {
        let r = search_once(store, &ins, lat, lon, depth_km, band, &cfg)?;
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
