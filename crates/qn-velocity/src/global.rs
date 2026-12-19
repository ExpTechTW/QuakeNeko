//! Global 1-D first-arrival travel times for regional and distant sources,
//! with bilinear interpolation in distance and source depth: the IASP91
//! table (`assets/velocity/iasp91_tt.txt`) that the automatic monitor's
//! teleseismic check uses, and the AK135 table
//! (`assets/velocity/ak135_tt.txt`) the review desk locates in when its
//! picks fit it better than the chosen model ([`GlobalModel`]).
//!
//! The text format (written by `examples/iasp91_table.rs`): `#` comment
//! lines, then `name <text>`, optionally `surface_velocity_kms <vp> <vs>`
//! (the upper crust's velocities, IASP91's [`IASP91_SURFACE_VP`] and
//! [`IASP91_SURFACE_VS`] when absent), `delta_step_deg <deg>`,
//! `delta_count <n>`, `depths_km <z0> <z1> …` (increasing, the first 0),
//! and one row per phase and depth, `P <depth> <t0> … <t(n−1)>` (P rows,
//! then S rows, each in the order of `depths_km`): the first-arrival time
//! in seconds at distances `0, step, 2·step, …` for a receiver at the
//! surface.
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

/// The bundled global tables, in the velocity directory.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GlobalModel {
    /// IASP91 (Kennett & Engdahl 1991): the automatic monitor's
    /// teleseismic check.
    Iasp91,
    /// AK135 (Kennett, Engdahl & Buland 1995): the review desk's global
    /// location.
    Ak135,
}

impl GlobalModel {
    /// Every bundled global table.
    pub const ALL: [Self; 2] = [Self::Iasp91, Self::Ak135];

    /// The table's `name`, which the locator reports as the origin's
    /// velocity model.
    pub fn name(self) -> &'static str {
        match self {
            Self::Iasp91 => "IASP91",
            Self::Ak135 => "AK135",
        }
    }

    /// The table's file name in the velocity directory.
    pub fn file_name(self) -> &'static str {
        match self {
            Self::Iasp91 => "iasp91_tt.txt",
            Self::Ak135 => "ak135_tt.txt",
        }
    }
}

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

/// First-arrival P and S times on a (distance, depth) grid.
#[derive(Clone, Debug, PartialEq)]
pub struct GlobalTravelTimes {
    name: String,
    /// The upper crust's Vp and Vs, km/s.
    surface: (f64, f64),
    delta_step: f64,
    n_delta: usize,
    depths: Vec<f64>,
    /// P times, `depths.len()` rows of `n_delta`.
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
                    let (Some(n), Some(depths)) = (n_delta, depths.as_ref()) else {
                        return Err(err(
                            line_no,
                            "a row before delta_count and depths_km".to_string(),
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
        let delta_step = delta_step.ok_or_else(|| missing("delta_step_deg"))?;
        let n_delta = n_delta.ok_or_else(|| missing("delta_count"))?;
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
            delta_step,
            n_delta,
            depths,
            p,
            s,
        })
    }

    /// Reads the table file at `path`.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, VelocityError> {
        let path = path.as_ref();
        let text = std::fs::read_to_string(path).map_err(|e| VelocityError::io(path, e))?;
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
        self.delta_step * (self.n_delta - 1) as f64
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
        let x = delta_deg / self.delta_step;
        let i = (x.floor() as usize).min(self.n_delta - 2);
        let fx = x - i as f64;
        let k = self
            .depths
            .partition_point(|&z| z <= depth_km)
            .saturating_sub(1)
            .min(self.depths.len().saturating_sub(2));
        let cell = |k: usize| {
            let r = &table[k * self.n_delta..(k + 1) * self.n_delta];
            (
                r[i] + fx * (r[i + 1] - r[i]),
                (r[i + 1] - r[i]) / self.delta_step,
            )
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
    fn global_models_name_their_files() {
        assert_eq!(GlobalModel::Iasp91.name(), "IASP91");
        assert_eq!(GlobalModel::Ak135.name(), "AK135");
        assert_eq!(GlobalModel::Iasp91.file_name(), "iasp91_tt.txt");
        assert_eq!(GlobalModel::Ak135.file_name(), "ak135_tt.txt");
        assert_eq!(GlobalModel::ALL, [GlobalModel::Iasp91, GlobalModel::Ak135]);
    }

    #[test]
    fn load_reports_a_missing_file() {
        let e = GlobalTravelTimes::load("/nonexistent/iasp91_tt.txt").unwrap_err();
        assert!(matches!(e, VelocityError::Io { .. }));
    }
}
