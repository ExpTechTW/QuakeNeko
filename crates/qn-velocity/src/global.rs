//! Global 1-D first-arrival travel times for regional and distant sources,
//! with bilinear interpolation in distance and source depth: the catalogue's
//! [`Kind::Table`](crate::catalog::Kind::Table) models — the IASP91 table
//! (`assets/traveltime/global/iasp91.tt.gz`) the automatic monitor's
//! teleseismic check uses ([`Role::Teleseism`](crate::catalog::Role)), and
//! the AK135 table (`assets/traveltime/global/ak135.tt.gz`) the review desk
//! locates in when its picks fit it better than the chosen model
//! ([`Role::DeskGlobal`](crate::catalog::Role)).
//!
//! The text format (written by `examples/iasp91_table.rs`): `#` comment
//! lines, then `name <text>`, optionally `surface_velocity_kms <vp> <vs>`
//! (the upper crust's velocities, IASP91's [`IASP91_SURFACE_VP`] and
//! [`IASP91_SURFACE_VS`] when absent), the distances — either
//! `delta_step_deg <deg>` and `delta_count <n>` (evenly spaced, the global
//! tables) or `distances_km <x0> <x1> …` (any increasing list from 0, the
//! regional tables; km along the surface, converted with
//! [`geo::KM_PER_DEG`]) — `depths_km <z0> <z1> …` (increasing, the first 0),
//! and one row per phase and depth, `P <depth> <t0> … <t(n−1)>` (P rows,
//! then S rows, each in the order of `depths_km`): the first-arrival time
//! in seconds at those distances for a receiver at the surface.
//!
//! JMA's travel-time tables load into the same type
//! ([`GlobalTravelTimes::parse_jma`]): one line per node, `P <tp> S <ts>
//! <depth km> <distance km>`, on JMA's own uneven grid.
//!
//! A table is also a [`TravelTimeModel`], so the locator can use it for
//! regional and distant earthquakes: the epicentral distance in degrees is
//! the great-circle distance over [`geo::KM_PER_DEG`], the partials come
//! from the same bilinear interpolation as the time
//! ([`GlobalTravelTimes::interpolate`]), and a station's height is added
//! through the model's upper crust
//! ([`GlobalTravelTimes::surface_velocity`]).

use std::path::Path;

use qn_core::traveltime::{Receiver, Source, TravelTime, TravelTimeModel};
use qn_core::{Phase, geo};

use crate::error::VelocityError;

/// IASP91's upper-crust P velocity (0–20 km), km/s: a station's height
/// above sea level adds its path through this layer
/// ([`GlobalTravelTimes`]'s [`TravelTimeModel`]) unless the table gives
/// its own (`surface_velocity_kms`).
pub const IASP91_SURFACE_VP: f64 = 5.8;
/// IASP91's upper-crust S velocity, km/s ([`IASP91_SURFACE_VP`]).
pub const IASP91_SURFACE_VS: f64 = 3.36;

/// A travel time with the partial derivatives of the interpolation it came
/// from ([`GlobalTravelTimes::interpolate`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Interpolated {
    /// Seconds ([`GlobalTravelTimes::time`]).
    pub time: f64,
    /// ∂t/∂Δ, s per degree.
    pub dt_ddelta: f64,
    /// ∂t/∂z for the source moving down, s/km.
    pub dt_dz: f64,
}

/// The distances of a table's columns.
#[derive(Clone, Debug, PartialEq)]
enum Distances {
    /// `0, step, 2·step, …`, `n` of them, degrees.
    Even { step: f64, n: usize },
    /// Increasing from 0, degrees (given in km, converted with
    /// [`geo::KM_PER_DEG`]).
    Listed(Vec<f64>),
}

impl Distances {
    fn len(&self) -> usize {
        match self {
            Distances::Even { n, .. } => *n,
            Distances::Listed(d) => d.len(),
        }
    }

    fn max(&self) -> f64 {
        match self {
            Distances::Even { step, n } => step * (n - 1) as f64,
            Distances::Listed(d) => d[d.len() - 1],
        }
    }

    /// The column `i` whose cell `[i, i + 1]` holds `delta` (in range), the
    /// fraction of the way across it, and its width, degrees.
    fn cell(&self, delta: f64) -> (usize, f64, f64) {
        match self {
            Distances::Even { step, n } => {
                let x = delta / step;
                let i = (x.floor() as usize).min(n - 2);
                (i, x - i as f64, *step)
            }
            Distances::Listed(d) => {
                let i = d
                    .partition_point(|&x| x <= delta)
                    .saturating_sub(1)
                    .min(d.len() - 2);
                let w = d[i + 1] - d[i];
                (i, (delta - d[i]) / w, w)
            }
        }
    }
}

/// First-arrival P and S times on a (distance, depth) grid.
#[derive(Clone, Debug, PartialEq)]
pub struct GlobalTravelTimes {
    name: String,
    /// The upper crust's Vp and Vs, km/s.
    surface: (f64, f64),
    distances: Distances,
    depths: Vec<f64>,
    /// P times, `depths.len()` rows of `distances.len()`.
    p: Vec<f64>,
    /// S times, the same shape.
    s: Vec<f64>,
}

impl GlobalTravelTimes {
    /// Parses the table text; `origin` names it in errors.
    pub fn parse(text: &str, origin: &str) -> Result<Self, VelocityError> {
        let err = |line: usize, msg: String| VelocityError::parse(origin, line, msg);
        let mut name = None;
        let mut surface = (IASP91_SURFACE_VP, IASP91_SURFACE_VS);
        let mut delta_step = None;
        let mut n_delta = None;
        let mut listed: Option<Vec<f64>> = None;
        let mut depths: Option<Vec<f64>> = None;
        let mut p = Vec::new();
        let mut s = Vec::new();
        let mut rows_p = 0usize;
        let mut rows_s = 0usize;
        let mut last_line = 0;
        for (i, raw) in text.lines().enumerate() {
            let line_no = i + 1;
            last_line = line_no;
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut fields = line.split_whitespace();
            let key = fields.next().unwrap_or_default();
            let number = |f: &str| -> Result<f64, VelocityError> {
                f.parse::<f64>()
                    .ok()
                    .filter(|v| v.is_finite())
                    .ok_or_else(|| err(line_no, format!("{f:?} is not a finite number")))
            };
            match key {
                "name" => name = Some(fields.collect::<Vec<_>>().join(" ")),
                "surface_velocity_kms" => {
                    let vp = number(fields.next().unwrap_or_default())?;
                    let vs = number(fields.next().unwrap_or_default())?;
                    if !(vp > 0.0 && vs > 0.0) {
                        return Err(err(
                            line_no,
                            format!("surface velocities {vp} {vs} must be > 0"),
                        ));
                    }
                    surface = (vp, vs);
                }
                "delta_step_deg" => {
                    let v = number(fields.next().unwrap_or_default())?;
                    if v <= 0.0 {
                        return Err(err(line_no, format!("delta step {v} must be > 0")));
                    }
                    delta_step = Some(v);
                }
                "delta_count" => {
                    let f = fields.next().unwrap_or_default();
                    let v =
                        f.parse::<usize>().ok().filter(|&n| n >= 2).ok_or_else(|| {
                            err(line_no, format!("delta count {f:?} must be ≥ 2"))
                        })?;
                    n_delta = Some(v);
                }
                "distances_km" => {
                    let v = fields.map(number).collect::<Result<Vec<f64>, _>>()?;
                    if v.len() < 2 || v[0] != 0.0 || v.windows(2).any(|w| w[1] <= w[0]) {
                        return Err(err(
                            line_no,
                            "distances must start at 0 and increase, at least two".to_string(),
                        ));
                    }
                    listed = Some(v);
                }
                "depths_km" => {
                    let v = fields.map(number).collect::<Result<Vec<f64>, _>>()?;
                    if v.is_empty() || v[0] != 0.0 || v.windows(2).any(|w| w[1] <= w[0]) {
                        return Err(err(
                            line_no,
                            "depths must start at 0 and increase".to_string(),
                        ));
                    }
                    depths = Some(v);
                }
                "P" | "S" => {
                    let n = listed.as_ref().map(Vec::len).or(n_delta);
                    let (Some(n), Some(depths)) = (n, depths.as_ref()) else {
                        return Err(err(
                            line_no,
                            "a row before delta_count (or distances_km) and depths_km".to_string(),
                        ));
                    };
                    let (rows, out) = if key == "P" {
                        (&mut rows_p, &mut p)
                    } else {
                        (&mut rows_s, &mut s)
                    };
                    let Some(&want) = depths.get(*rows) else {
                        return Err(err(line_no, format!("more {key} rows than depths")));
                    };
                    let z = number(fields.next().unwrap_or_default())?;
                    if z != want {
                        return Err(err(
                            line_no,
                            format!("{key} row for depth {z}, expected {want}"),
                        ));
                    }
                    let times = fields.map(number).collect::<Result<Vec<f64>, _>>()?;
                    if times.len() != n {
                        return Err(err(line_no, format!("{} times, expected {n}", times.len())));
                    }
                    if times.iter().any(|&t| t < 0.0) {
                        return Err(err(line_no, "negative travel time".to_string()));
                    }
                    out.extend(times);
                    *rows += 1;
                }
                other => return Err(err(line_no, format!("unknown key {other:?}"))),
            }
        }
        let missing = |what: &str| err(last_line, format!("no {what}"));
        let distances = match (listed, delta_step, n_delta) {
            (Some(km), None, None) => {
                Distances::Listed(km.iter().map(|x| x / geo::KM_PER_DEG).collect())
            }
            (Some(_), _, _) => {
                return Err(err(
                    last_line,
                    "distances_km with delta_step_deg or delta_count".to_string(),
                ));
            }
            (None, step, n) => Distances::Even {
                step: step.ok_or_else(|| missing("delta_step_deg (or distances_km)"))?,
                n: n.ok_or_else(|| missing("delta_count"))?,
            },
        };
        let depths = depths.ok_or_else(|| missing("depths_km"))?;
        if rows_p != depths.len() || rows_s != depths.len() {
            return Err(err(
                last_line,
                format!("{rows_p} P and {rows_s} S rows for {} depths", depths.len()),
            ));
        }
        Ok(Self {
            name: name.unwrap_or_default(),
            surface,
            distances,
            depths,
            p,
            s,
        })
    }

    /// Parses a JMA travel-time table (`tjma2001`, JMA2020's
    /// `tjma2020a.-00000`, …): one line per node, `P <tp> S <ts> <depth km>
    /// <distance km>`, in any order, on a full grid of distances and depths
    /// each starting at 0 (JMA's: every 2 km to 50 km, 5 km to 200 km, then
    /// 10 km, to 2000 km and 700 km). The table is named `name` and takes
    /// IASP91's upper crust until [`Self::with_surface_velocity`] gives its
    /// own. `origin` names the text in errors.
    pub fn parse_jma(text: &str, origin: &str, name: &str) -> Result<Self, VelocityError> {
        let err = |line: usize, msg: String| VelocityError::parse(origin, line, msg);
        // (depth, distance, P, S, line) per node.
        let mut nodes: Vec<(f64, f64, f64, f64, usize)> = Vec::new();
        for (i, raw) in text.lines().enumerate() {
            let line_no = i + 1;
            let line = raw.trim();
            if line.is_empty() {
                continue;
            }
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() != 6 || f[0] != "P" || f[2] != "S" {
                return Err(err(
                    line_no,
                    "want `P <tp> S <ts> <depth> <distance>`".into(),
                ));
            }
            let mut v = [0.0; 4];
            for (slot, field) in v.iter_mut().zip([f[1], f[3], f[4], f[5]]) {
                *slot = field
                    .parse::<f64>()
                    .ok()
                    .filter(|x| x.is_finite() && *x >= 0.0)
                    .ok_or_else(|| err(line_no, format!("{field:?} is not a number ≥ 0")))?;
            }
            let [tp, ts, z, x] = v;
            nodes.push((z, x, tp, ts, line_no));
        }
        let axis = |pick: fn(&(f64, f64, f64, f64, usize)) -> f64| {
            let mut a: Vec<f64> = nodes.iter().map(pick).collect();
            a.sort_by(f64::total_cmp);
            a.dedup();
            a
        };
        let depths = axis(|n| n.0);
        let km = axis(|n| n.1);
        let last = nodes.last().map_or(0, |n| n.4);
        if depths.first() != Some(&0.0) || km.len() < 2 || km[0] != 0.0 {
            return Err(err(
                last,
                "distances and depths must each start at 0, at least two distances".into(),
            ));
        }
        let (nx, nz) = (km.len(), depths.len());
        if nodes.len() != nx * nz {
            return Err(err(
                last,
                format!(
                    "{} nodes for {nx} distances × {nz} depths: not a full grid",
                    nodes.len()
                ),
            ));
        }
        let mut p = vec![f64::NAN; nx * nz];
        let mut s = vec![f64::NAN; nx * nz];
        for &(z, x, tp, ts, line_no) in &nodes {
            let k = depths.partition_point(|&d| d < z);
            let i = km.partition_point(|&d| d < x);
            let at = k * nx + i;
            if !p[at].is_nan() {
                return Err(err(line_no, format!("depth {z}, distance {x} given twice")));
            }
            p[at] = tp;
            s[at] = ts;
        }
        Ok(Self {
            name: name.to_owned(),
            surface: (IASP91_SURFACE_VP, IASP91_SURFACE_VS),
            distances: Distances::Listed(km.iter().map(|x| x / geo::KM_PER_DEG).collect()),
            depths,
            p,
            s,
        })
    }

    /// The same table with the upper crust's Vp and Vs (km/s) through which
    /// a station's height is added; `None` unless both are finite and > 0.
    pub fn with_surface_velocity(mut self, vp: f64, vs: f64) -> Option<Self> {
        if !(vp.is_finite() && vs.is_finite() && vp > 0.0 && vs > 0.0) {
            return None;
        }
        self.surface = (vp, vs);
        Some(self)
    }

    /// Reads the table file at `path`, plain or gzip.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, VelocityError> {
        let path = path.as_ref();
        let text = crate::gz::read_to_string(path)?;
        Self::parse(&text, &path.display().to_string())
    }

    /// The model's name (`IASP91`, `AK135`).
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The upper crust's Vp and Vs, km/s, through which a station's height
    /// is added ([`TravelTimeModel::travel_time`]).
    pub fn surface_velocity(&self) -> (f64, f64) {
        self.surface
    }

    /// The largest distance covered, degrees.
    pub fn max_delta_deg(&self) -> f64 {
        self.distances.max()
    }

    /// The distance nodes, degrees (a regional table's, given in km: those
    /// over [`geo::KM_PER_DEG`]).
    pub fn distances_deg(&self) -> Vec<f64> {
        match &self.distances {
            Distances::Even { step, n } => (0..*n).map(|i| *step * i as f64).collect(),
            Distances::Listed(d) => d.clone(),
        }
    }

    /// The deepest source covered, km.
    pub fn max_depth_km(&self) -> f64 {
        self.depths.last().copied().unwrap_or(0.0)
    }

    /// The depth nodes, km.
    pub fn depths_km(&self) -> &[f64] {
        &self.depths
    }

    /// The first-arrival time (s) of `phase` from a source `depth_km` deep to
    /// a surface receiver `delta_deg` away, bilinear between the nodes;
    /// `None` outside `[0, max_delta_deg] × [0, max_depth_km]` or for a
    /// non-finite input.
    pub fn time(&self, phase: Phase, delta_deg: f64, depth_km: f64) -> Option<f64> {
        self.interpolate(phase, delta_deg, depth_km).map(|i| i.time)
    }

    /// [`Self::time`] with the partial derivatives of the bilinear
    /// interpolant at that point: inside a cell ∂t/∂Δ is the distance slope
    /// of the two depth rows, blended by depth, and ∂t/∂z the difference of
    /// the rows over the depth step. On a node the cell beyond it (in
    /// distance, toward the larger distance; in depth, toward the deeper
    /// node) gives the slopes, except at the table's far edges.
    pub fn interpolate(&self, phase: Phase, delta_deg: f64, depth_km: f64) -> Option<Interpolated> {
        let table = match phase {
            Phase::P => &self.p,
            Phase::S => &self.s,
        };
        if !(delta_deg >= 0.0 && delta_deg <= self.max_delta_deg()) {
            return None;
        }
        if !(depth_km >= 0.0 && depth_km <= self.max_depth_km()) {
            return None;
        }
        let (i, fx, width) = self.distances.cell(delta_deg);
        let n = self.distances.len();
        let k = self
            .depths
            .partition_point(|&z| z <= depth_km)
            .saturating_sub(1)
            .min(self.depths.len().saturating_sub(2));
        let cell = |k: usize| {
            let r = &table[k * n..(k + 1) * n];
            (r[i] + fx * (r[i + 1] - r[i]), (r[i + 1] - r[i]) / width)
        };
        if self.depths.len() == 1 {
            let (time, dt_ddelta) = cell(0);
            return Some(Interpolated {
                time,
                dt_ddelta,
                dt_dz: 0.0,
            });
        }
        let (z0, z1) = (self.depths[k], self.depths[k + 1]);
        let fz = (depth_km - z0) / (z1 - z0);
        let ((a, sa), (b, sb)) = (cell(k), cell(k + 1));
        Some(Interpolated {
            time: a + fz * (b - a),
            dt_ddelta: sa + fz * (sb - sa),
            dt_dz: (b - a) / (z1 - z0),
        })
    }

    /// [`Self::time`] of P.
    pub fn p(&self, delta_deg: f64, depth_km: f64) -> Option<f64> {
        self.time(Phase::P, delta_deg, depth_km)
    }

    /// [`Self::time`] of S.
    pub fn s(&self, delta_deg: f64, depth_km: f64) -> Option<f64> {
        self.time(Phase::S, delta_deg, depth_km)
    }
}

impl TravelTimeModel for GlobalTravelTimes {
    fn name(&self) -> &str {
        &self.name
    }

    /// The table's time over the great-circle distance in degrees, plus the
    /// station's height through the model's upper crust
    /// ([`Self::surface_velocity`]): `elev × η₀`, where
    /// `η₀ = √(1/v₀² − p²)` is the vertical slowness there for the ray's
    /// horizontal slowness `p` — what a flat model gains by thickening its
    /// top layer under the station, as [`crate::LayeredModel`] does.
    /// ∂t/∂x and ∂t/∂y are −p·(sin az, cos az) with az the source→station
    /// azimuth and `p = ∂t/∂Δ / KM_PER_DEG` (the locator moves epicentres
    /// over the surface sphere); ∂t/∂z is the table's. The take-off angle
    /// is that of the slowness vector at the source's radius. `None` for
    /// non-finite inputs or outside the table.
    fn travel_time(&self, phase: Phase, src: &Source, rcv: &Receiver) -> Option<TravelTime> {
        let inputs = [
            src.lat,
            src.lon,
            src.depth_km,
            rcv.lat,
            rcv.lon,
            rcv.elev_km,
        ];
        if !inputs.iter().all(|v| v.is_finite()) {
            return None;
        }
        let (dist, saz, caz) = geo::distance_and_azimuth_unit(src.lat, src.lon, rcv.lat, rcv.lon);
        let it = self.interpolate(phase, dist / geo::KM_PER_DEG, src.depth_km)?;
        let p = it.dt_ddelta / geo::KM_PER_DEG;
        let v0 = match phase {
            Phase::P => self.surface.0,
            Phase::S => self.surface.1,
        };
        let eta0 = (1.0 / (v0 * v0) - p * p).max(0.0).sqrt();
        let (dtdx, dtdy) = if dist > 0.0 {
            (-p * saz, -p * caz)
        } else {
            (0.0, 0.0)
        };
        let radius = (geo::EARTH_RADIUS_KM - src.depth_km).max(1.0);
        let p_src = it.dt_ddelta.to_degrees() / radius;
        Some(TravelTime {
            time: it.time + rcv.elev_km * eta0,
            dtdx,
            dtdy,
            dtdz: it.dt_dz,
            takeoff_deg: p_src.atan2(-it.dt_dz).to_degrees(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two depths, three distances: P = 10·Δ + z/10, S = 2·P.
    const SMALL: &str = "# test\nname Linear\ndelta_step_deg 1\ndelta_count 3\n\
        depths_km 0 100\nP 0 0 10 20\nP 100 10 20 30\nS 0 0 20 40\nS 100 20 40 60\n";

    #[test]
    fn parses_and_interpolates_bilinearly() {
        let t = GlobalTravelTimes::parse(SMALL, "small").unwrap();
        assert_eq!(t.name(), "Linear");
        assert_eq!(t.surface_velocity(), (IASP91_SURFACE_VP, IASP91_SURFACE_VS));
        assert_eq!(t.max_delta_deg(), 2.0);
        assert_eq!(t.max_depth_km(), 100.0);
        assert_eq!(t.depths_km(), &[0.0, 100.0]);
        // Nodes, edges and the inside of a cell: the table is linear in
        // both, so bilinear interpolation is exact.
        for (d, z) in [
            (0.0, 0.0),
            (2.0, 100.0),
            (1.5, 50.0),
            (0.25, 75.0),
            (2.0, 0.0),
        ] {
            let want = 10.0 * d + z / 10.0;
            assert!((t.p(d, z).unwrap() - want).abs() < 1e-12, "{d} {z}");
            assert!((t.s(d, z).unwrap() - 2.0 * want).abs() < 1e-12, "{d} {z}");
            assert_eq!(t.time(Phase::P, d, z), t.p(d, z));
        }
    }

    #[test]
    fn out_of_range_is_none() {
        let t = GlobalTravelTimes::parse(SMALL, "small").unwrap();
        for (d, z) in [
            (-0.1, 10.0),
            (2.01, 10.0),
            (1.0, -1.0),
            (1.0, 100.5),
            (f64::NAN, 0.0),
            (1.0, f64::INFINITY),
        ] {
            assert_eq!(t.p(d, z), None, "{d} {z}");
            assert_eq!(t.s(d, z), None, "{d} {z}");
        }
    }

    #[test]
    fn malformed_tables_are_errors() {
        let bad = [
            ("", "no delta_step_deg"),
            ("delta_step_deg 0\n", "must be > 0"),
            ("delta_count 1\n", "must be ≥ 2"),
            ("depths_km 5 10\n", "start at 0"),
            ("depths_km 0 0\n", "start at 0"),
            ("P 0 1 2\n", "a row before"),
            ("wat 1\n", "unknown key"),
            ("surface_velocity_kms 5.8\n", "\"\" is not a finite number"),
            ("surface_velocity_kms 5.8 0\n", "must be > 0"),
        ];
        for (text, want) in bad {
            let e = GlobalTravelTimes::parse(text, "t").unwrap_err().to_string();
            assert!(e.contains(want), "{text:?}: {e}");
        }
        let head = "delta_step_deg 1\ndelta_count 2\ndepths_km 0 10\n";
        for (rows, want) in [
            ("P 0 1\n", "1 times, expected 2"),
            ("P 5 1 2\n", "depth 5, expected 0"),
            ("P 0 1 x\n", "not a finite number"),
            ("P 0 1 -2\n", "negative"),
            ("P 0 1 2\nP 10 1 2\nP 20 1 2\n", "more P rows"),
            ("P 0 1 2\nP 10 1 2\nS 0 1 2\n", "2 P and 1 S rows"),
        ] {
            let text = format!("{head}{rows}");
            let e = GlobalTravelTimes::parse(&text, "t")
                .unwrap_err()
                .to_string();
            assert!(e.contains(want), "{rows:?}: {e}");
        }
    }

    /// A table's own upper crust replaces IASP91's for the station height.
    #[test]
    fn a_table_may_give_its_surface_velocities() {
        let text = SMALL.replace("name Linear", "name Linear\nsurface_velocity_kms 5 2.5");
        let t = GlobalTravelTimes::parse(&text, "small").unwrap();
        assert_eq!(t.surface_velocity(), (5.0, 2.5));
        let rcv = |elev_km| Receiver {
            id: "XX.A".into(),
            lat: 0.0,
            lon: 0.0,
            elev_km,
        };
        let src = Source {
            lat: 0.0,
            lon: 0.0,
            depth_km: 50.0,
        };
        // The height adds elev × η₀ at the table's slowness, with the
        // table's v0.
        for (phase, v0) in [(Phase::P, 5.0), (Phase::S, 2.5)] {
            let p = t.interpolate(phase, 0.0, 50.0).unwrap().dt_ddelta / geo::KM_PER_DEG;
            let eta = (1.0 / (v0 * v0) - p * p).sqrt();
            let low = t.travel_time(phase, &src, &rcv(0.0)).unwrap().time;
            let high = t.travel_time(phase, &src, &rcv(1.0)).unwrap().time;
            assert!((high - low - eta).abs() < 1e-12, "{phase:?}");
        }
    }

    #[test]
    fn load_reports_a_missing_file() {
        let e = GlobalTravelTimes::load("/nonexistent/iasp91.tt.gz").unwrap_err();
        assert!(matches!(e, VelocityError::Io { .. }));
    }

    /// Uneven distances in km: P = x/5 + z/10 (s), S = 2·P.
    const LISTED: &str = "name Listed\nsurface_velocity_kms 5 2.9\n\
        distances_km 0 2 10 30\ndepths_km 0 10 30\n\
        P 0 0 0.4 2 6\nP 10 1 1.4 3 7\nP 30 3 3.4 5 9\n\
        S 0 0 0.8 4 12\nS 10 2 2.8 6 14\nS 30 6 6.8 10 18\n";

    #[test]
    fn listed_distances_interpolate_between_their_own_nodes() {
        let t = GlobalTravelTimes::parse(LISTED, "listed").unwrap();
        let k = geo::KM_PER_DEG;
        assert_eq!(t.max_delta_deg(), 30.0 / k);
        assert_eq!(
            t.distances_deg(),
            [0.0, 2.0 / k, 10.0 / k, 30.0 / k].to_vec()
        );
        assert_eq!(t.surface_velocity(), (5.0, 2.9));
        // Linear in both, so exact anywhere; ∂t/∂Δ in s per degree.
        for (x, z) in [
            (0.0, 0.0),
            (1.0, 5.0),
            (2.0, 10.0),
            (17.5, 22.0),
            (30.0, 30.0),
        ] {
            let want = x / 5.0 + z / 10.0;
            let i = t.interpolate(Phase::P, x / k, z).unwrap();
            assert!((i.time - want).abs() < 1e-12, "{x} {z}: {}", i.time);
            assert!((i.dt_ddelta - k / 5.0).abs() < 1e-9, "{x} {z}");
            assert!((i.dt_dz - 0.1).abs() < 1e-12, "{x} {z}");
            assert!((t.s(x / k, z).unwrap() - 2.0 * want).abs() < 1e-12);
        }
        assert_eq!(t.p(30.01 / k, 0.0), None);
        // Nodes are exact.
        assert_eq!(t.p(10.0 / k, 30.0), Some(5.0));
        let both = LISTED.replace("depths_km", "delta_step_deg 1\ndepths_km");
        let e = GlobalTravelTimes::parse(&both, "t")
            .unwrap_err()
            .to_string();
        assert!(e.contains("distances_km with"), "{e}");
        for (bad, want) in [
            ("distances_km 0 2 10 30", "distances_km 1 2 10 30"),
            ("distances_km 0 2 10 30", "distances_km 0"),
        ] {
            let e = GlobalTravelTimes::parse(&LISTED.replace(bad, want), "t")
                .unwrap_err()
                .to_string();
            assert!(e.contains("distances must start at 0"), "{e}");
        }
        let short = LISTED.replace("P 30 3 3.4 5 9", "P 30 3 3.4 5");
        let e = GlobalTravelTimes::parse(&short, "t")
            .unwrap_err()
            .to_string();
        assert!(e.contains("3 times, expected 4"), "{e}");
    }

    /// The same grid as [`LISTED`] in JMA's format, shuffled, with CRLF.
    fn jma_text() -> String {
        let mut lines = Vec::new();
        for z in [0.0, 10.0, 30.0] {
            for x in [0.0, 2.0, 10.0, 30.0] {
                let p: f64 = x / 5.0 + z / 10.0;
                lines.push(format!("P {p:8.3} S {:8.3} {z:3} {x:6}\r\n", 2.0 * p));
            }
        }
        lines.swap(0, 7);
        lines.concat()
    }

    #[test]
    fn jma_tables_load_on_their_own_grid() {
        let jma = GlobalTravelTimes::parse_jma(&jma_text(), "tjma", "Toy JMA").unwrap();
        assert_eq!(jma.name(), "Toy JMA");
        assert_eq!(
            jma.surface_velocity(),
            (IASP91_SURFACE_VP, IASP91_SURFACE_VS)
        );
        let jma = jma.with_surface_velocity(5.0, 2.9).unwrap();
        let listed = GlobalTravelTimes::parse(LISTED, "listed").unwrap();
        assert_eq!(jma.depths_km(), listed.depths_km());
        assert_eq!(jma.distances_deg(), listed.distances_deg());
        assert_eq!(jma.p, listed.p);
        assert_eq!(jma.s, listed.s);
        assert!(jma.clone().with_surface_velocity(0.0, 2.0).is_none());
        assert!(jma.clone().with_surface_velocity(5.0, f64::NAN).is_none());
        let text = jma_text();
        let first = text.lines().next().unwrap().to_owned();
        for (bad, want) in [
            (text.replacen(&first, "P 1 S 2 0", 1), "want `P <tp> S <ts>"),
            (
                text.replacen(&first, "Q 1 S 2 0 0", 1),
                "want `P <tp> S <ts>",
            ),
            (text.replacen(&first, "P x S 2 0 0", 1), "not a number"),
            (text.replacen(&first, "P -1 S 2 0 0", 1), "not a number"),
            (text.replacen(&first, "", 1), "not a full grid"),
            (format!("{text}P 1 S 2 30 30\n"), "not a full grid"),
            ("P 1 S 2 5 0\nP 1 S 2 5 10\n".to_owned(), "start at 0"),
        ] {
            let e = GlobalTravelTimes::parse_jma(&bad, "t", "T")
                .unwrap_err()
                .to_string();
            assert!(e.contains(want), "{want}: {e}");
        }
        // A duplicate in place of a node: as many lines as the grid has.
        let dup = text.replacen(&first, text.lines().nth(1).unwrap(), 1);
        let e = GlobalTravelTimes::parse_jma(&dup, "t", "T")
            .unwrap_err()
            .to_string();
        assert!(e.contains("given twice"), "{e}");
    }
}
