//! Teleseismic depth phases: the travel times of P (the first arrival), pP
//! and sP from a source 0–700 km deep to a receiver at the surface 15–100°
//! away, on a (distance, depth) grid with bilinear interpolation — the
//! catalogue's [`Kind::DepthPhaseTable`](crate::catalog::Kind) models,
//! AK135's (`assets/traveltime/global/ak135_depth_phases.tt.gz`,
//! [`Role::DepthPhases`](crate::catalog::Role)). The delays pP − P and
//! sP − P grow with the source's depth and hardly with its distance, which
//! is how a teleseismic focal depth is measured (Engdahl, van der Hilst &
//! Buland 1998; Bondár & Storchak 2011).
//!
//! The three phases come from the same rays (`examples/iasp91_table.rs`):
//! a ray of slowness `p` leaves the source upwards as P (pP) or S (sP),
//! reflects (converts) at the free surface, and continues as the P ray of
//! the same slowness down and back to the receiver; P is the earliest of
//! the direct rays, up- or down-going. Where a phase has several branches
//! (the upper mantle's triplications) the table holds the earliest, and
//! beyond the ray that grazes the core–mantle boundary each phase goes on
//! along that ray's slowness (Pdiff, pPdiff, sPdiff).
//!
//! The text format: `#` comment lines, then `name <text>`, the distances
//! `delta_first_deg <deg>`, `delta_step_deg <deg>` and `delta_count <n>`,
//! the source depths `depth_first_km <km>`, `depth_step_km <km>` and
//! `depth_count <n>` (both evenly spaced, at least two of each), and one
//! row per phase and depth, `<phase> <depth km> <t0> … <t(n−1)>` with
//! `<phase>` `P`, `pP` or `sP` (each phase's rows in depth order, the
//! phases in any order): the travel time in seconds at those distances, `-`
//! where the phase does not reach the receiver (pP from a deep source at
//! the shorter distances).

use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use crate::catalog::{Catalog, Role};
use crate::error::VelocityError;

/// A phase of a [`DepthPhaseTable`], by its seismological name.
#[allow(non_camel_case_types)] // pP and sP are what seismologists call them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DepthPhase {
    /// The first arrival, direct (P, Pdiff).
    P,
    /// P up from the source, reflected at the surface, then P.
    pP,
    /// S up from the source, converted to P at the surface, then P.
    sP,
}

impl DepthPhase {
    /// Every phase, in the order of [`DepthPhaseTimes`]'s fields.
    pub const ALL: [DepthPhase; 3] = [Self::P, Self::pP, Self::sP];

    /// The phase's name as the table file writes it.
    pub fn name(self) -> &'static str {
        match self {
            Self::P => "P",
            Self::pP => "pP",
            Self::sP => "sP",
        }
    }

    fn from_name(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.name() == s)
    }

    fn index(self) -> usize {
        self as usize
    }
}

impl fmt::Display for DepthPhase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// The travel times of the three phases from one source to one receiver,
/// seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DepthPhaseTimes {
    /// P, the first arrival.
    pub p: f64,
    /// pP.
    pub pp: f64,
    /// sP.
    pub sp: f64,
}

impl DepthPhaseTimes {
    /// The delays after P: (pP − P, sP − P), seconds.
    pub fn delays(&self) -> (f64, f64) {
        (self.pp - self.p, self.sp - self.p)
    }
}

/// An evenly spaced axis: `first`, `first + step`, … (`n` ≥ 2 values).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Axis {
    first: f64,
    step: f64,
    n: usize,
}

impl Axis {
    fn value(&self, i: usize) -> f64 {
        self.first + self.step * i as f64
    }

    fn last(&self) -> f64 {
        self.value(self.n - 1)
    }

    /// The cell `[i, i + 1]` holding `x` and the fraction of the way across
    /// it (the last cell for the last value); `None` outside the axis or
    /// for NaN.
    fn cell(&self, x: f64) -> Option<(usize, f64)> {
        if !(x >= self.first && x <= self.last()) {
            return None;
        }
        let u = (x - self.first) / self.step;
        let i = (u.floor() as usize).min(self.n - 2);
        Some((i, (u - i as f64).clamp(0.0, 1.0)))
    }
}

/// P, pP and sP travel times on an evenly spaced (distance, depth) grid
/// for a receiver at the surface (see the module docs). Two tables are
/// equal when their names, grids and times are, blank nodes matching blank
/// nodes.
#[derive(Clone)]
pub struct DepthPhaseTable {
    name: String,
    delta: Axis,
    depth: Axis,
    /// Per phase ([`DepthPhase::ALL`] order), `depth.n` rows of `delta.n`
    /// times; NaN where the phase does not reach.
    times: [Vec<f64>; 3],
}

impl PartialEq for DepthPhaseTable {
    fn eq(&self, other: &Self) -> bool {
        let same = |a: &[f64], b: &[f64]| {
            a.len() == b.len()
                && a.iter()
                    .zip(b)
                    .all(|(x, y)| x == y || (x.is_nan() && y.is_nan()))
        };
        self.name == other.name
            && self.delta == other.delta
            && self.depth == other.depth
            && self.times.iter().zip(&other.times).all(|(a, b)| same(a, b))
    }
}

/// The name, the grid and how many nodes of each phase are blank (the
/// times themselves are too many to print).
impl fmt::Debug for DepthPhaseTable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let blank = |t: &Vec<f64>| t.iter().filter(|v| v.is_nan()).count();
        f.debug_struct("DepthPhaseTable")
            .field("name", &self.name)
            .field(
                "delta_deg",
                &(self.delta.first, self.delta.step, self.delta.n),
            )
            .field(
                "depth_km",
                &(self.depth.first, self.depth.step, self.depth.n),
            )
            .field("blank", &self.times.each_ref().map(blank))
            .finish()
    }
}

impl DepthPhaseTable {
    /// Parses the table text; `origin` names it in errors.
    pub fn parse(text: &str, origin: &str) -> Result<Self, VelocityError> {
        let err = |line: usize, msg: String| VelocityError::parse(origin, line, msg);
        let mut name = None;
        // delta_first, delta_step, delta_count, depth_first, depth_step,
        // depth_count.
        let mut axes: [Option<f64>; 6] = [None; 6];
        const KEYS: [&str; 6] = [
            "delta_first_deg",
            "delta_step_deg",
            "delta_count",
            "depth_first_km",
            "depth_step_km",
            "depth_count",
        ];
        let mut times: [Vec<f64>; 3] = Default::default();
        let mut rows = [0usize; 3];
        let mut grid: Option<(Axis, Axis)> = None;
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
            if key == "name" {
                name = Some(fields.collect::<Vec<_>>().join(" "));
                continue;
            }
            if let Some(k) = KEYS.iter().position(|&w| w == key) {
                let f = fields.next().unwrap_or_default();
                let v = if key.ends_with("_count") {
                    f.parse::<usize>()
                        .ok()
                        .filter(|&n| n >= 2)
                        .ok_or_else(|| err(line_no, format!("{key} {f:?} must be ≥ 2")))?
                        as f64
                } else {
                    number(f)?
                };
                // Steps are positive (k = 1, 4), first values not negative
                // (k = 0, 3).
                match k {
                    1 | 4 if v <= 0.0 => {
                        return Err(err(line_no, format!("{key} {v} must be > 0")));
                    }
                    0 | 3 if v < 0.0 => {
                        return Err(err(line_no, format!("{key} {v} must be ≥ 0")));
                    }
                    _ => {}
                }
                if grid.is_some() {
                    return Err(err(line_no, format!("{key} after the rows")));
                }
                axes[k] = Some(v);
                continue;
            }
            let Some(phase) = DepthPhase::from_name(key) else {
                return Err(err(line_no, format!("unknown key {key:?}")));
            };
            if grid.is_none() {
                let mut v = [0.0; 6];
                for (k, slot) in v.iter_mut().enumerate() {
                    *slot = axes[k]
                        .ok_or_else(|| err(line_no, format!("a {key} row before {}", KEYS[k])))?;
                }
                let axis = |first: f64, step: f64, n: f64| Axis {
                    first,
                    step,
                    n: n as usize,
                };
                grid = Some((axis(v[0], v[1], v[2]), axis(v[3], v[4], v[5])));
            }
            let Some((delta, depth)) = grid else {
                unreachable!("set above");
            };
            let k = rows[phase.index()];
            if k >= depth.n {
                return Err(err(line_no, format!("more {key} rows than depths")));
            }
            let z = number(fields.next().unwrap_or_default())?;
            let want = depth.value(k);
            if (z - want).abs() > 1e-9 * want.abs().max(1.0) {
                return Err(err(
                    line_no,
                    format!("{key} row for depth {z}, expected {want}"),
                ));
            }
            let row = fields
                .map(|f| match f {
                    "-" => Ok(f64::NAN),
                    f => number(f).and_then(|t| {
                        if t < 0.0 {
                            Err(err(line_no, "negative travel time".to_string()))
                        } else {
                            Ok(t)
                        }
                    }),
                })
                .collect::<Result<Vec<f64>, _>>()?;
            if row.len() != delta.n {
                return Err(err(
                    line_no,
                    format!("{} times, expected {}", row.len(), delta.n),
                ));
            }
            times[phase.index()].extend(row);
            rows[phase.index()] += 1;
        }
        let Some((delta, depth)) = grid else {
            return Err(err(last_line, "no rows".to_string()));
        };
        for phase in DepthPhase::ALL {
            let n = rows[phase.index()];
            if n != depth.n {
                return Err(err(
                    last_line,
                    format!("{n} {phase} rows for {} depths", depth.n),
                ));
            }
        }
        Ok(Self {
            name: name.unwrap_or_default(),
            delta,
            depth,
            times,
        })
    }

    /// Reads the table file at `path`, plain or gzip.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, VelocityError> {
        let path = path.as_ref();
        let text = crate::gz::read_to_string(path)?;
        Self::parse(&text, &path.display().to_string())
    }

    /// The bundled catalogue's depth-phase table ([`Role::DepthPhases`],
    /// AK135's), read from the catalogue directory `velocity_dir` the first
    /// time it is asked for there and shared afterwards.
    pub fn bundled(velocity_dir: &Path) -> Result<Arc<Self>, VelocityError> {
        static CACHE: OnceLock<Mutex<HashMap<PathBuf, Arc<DepthPhaseTable>>>> = OnceLock::new();
        let mut cache = CACHE
            .get_or_init(Mutex::default)
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(t) = cache.get(velocity_dir) {
            return Ok(Arc::clone(t));
        }
        let entry = Catalog::bundled()
            .with_role(Role::DepthPhases)
            .expect("the bundled catalogue has every role");
        let table = Arc::new(entry.load_depth_phases(velocity_dir)?);
        cache.insert(velocity_dir.to_path_buf(), Arc::clone(&table));
        Ok(table)
    }

    /// The table's name (`AK135 depth phases`).
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The distance nodes, degrees.
    pub fn distances_deg(&self) -> Vec<f64> {
        (0..self.delta.n).map(|i| self.delta.value(i)).collect()
    }

    /// The source depth nodes, km.
    pub fn depths_km(&self) -> Vec<f64> {
        (0..self.depth.n).map(|k| self.depth.value(k)).collect()
    }

    /// The distances covered, degrees: the first and last node.
    pub fn delta_range_deg(&self) -> (f64, f64) {
        (self.delta.first, self.delta.last())
    }

    /// The source depths covered, km: the first and last node.
    pub fn depth_range_km(&self) -> (f64, f64) {
        (self.depth.first, self.depth.last())
    }

    /// The time (s) of `phase` at distance node `i` and depth node `k` as
    /// the file gives it; `None` where it is blank or outside the grid.
    pub fn node(&self, phase: DepthPhase, i: usize, k: usize) -> Option<f64> {
        if i >= self.delta.n || k >= self.depth.n {
            return None;
        }
        let t = self.times[phase.index()][k * self.delta.n + i];
        (!t.is_nan()).then_some(t)
    }

    /// The travel time (s) of `phase` from a source `depth_km` deep to a
    /// surface receiver `delta_deg` away, bilinear between the four nodes
    /// around it; `None` outside the grid, for a non-finite input, or when
    /// a node the point takes a share of is blank (on a node, or on the
    /// line between two, only those nodes count).
    pub fn time(&self, phase: DepthPhase, delta_deg: f64, depth_km: f64) -> Option<f64> {
        let (i, fx) = self.delta.cell(delta_deg)?;
        let (k, fz) = self.depth.cell(depth_km)?;
        let n = self.delta.n;
        let t = &self.times[phase.index()];
        let mut sum = 0.0;
        for (kk, wz) in [(k, 1.0 - fz), (k + 1, fz)] {
            for (ii, wx) in [(i, 1.0 - fx), (i + 1, fx)] {
                let w = wz * wx;
                if w == 0.0 {
                    continue;
                }
                let v = t[kk * n + ii];
                if v.is_nan() {
                    return None;
                }
                sum += w * v;
            }
        }
        Some(sum)
    }

    /// The times of all three phases ([`Self::time`]); `None` when any of
    /// them is.
    pub fn times(&self, delta_deg: f64, depth_km: f64) -> Option<DepthPhaseTimes> {
        Some(DepthPhaseTimes {
            p: self.time(DepthPhase::P, delta_deg, depth_km)?,
            pp: self.time(DepthPhase::pP, delta_deg, depth_km)?,
            sp: self.time(DepthPhase::sP, delta_deg, depth_km)?,
        })
    }

    /// The delays (pP − P, sP − P), seconds, from [`Self::times`].
    pub fn delays(&self, delta_deg: f64, depth_km: f64) -> Option<(f64, f64)> {
        self.times(delta_deg, depth_km).map(|t| t.delays())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Three distances (10, 12, 14°) and two depths (0, 100 km): P = 10·Δ +
    /// z/10, pP = P + z/5, sP = P + z/2; pP blank at 10° from 100 km.
    const SMALL: &str = "# test\nname Toy depth phases\n\
        delta_first_deg 10\ndelta_step_deg 2\ndelta_count 3\n\
        depth_first_km 0\ndepth_step_km 100\ndepth_count 2\n\
        P 0 100 120 140\nP 100 110 130 150\n\
        sP 0 100 120 140\nsP 100 160 180 200\n\
        pP 0 100 120 140\npP 100 - 150 170\n";

    fn small() -> DepthPhaseTable {
        DepthPhaseTable::parse(SMALL, "small").unwrap()
    }

    #[test]
    fn parses_the_axes_and_rows() {
        let t = small();
        assert_eq!(t.name(), "Toy depth phases");
        assert_eq!(t.distances_deg(), [10.0, 12.0, 14.0]);
        assert_eq!(t.depths_km(), [0.0, 100.0]);
        assert_eq!(t.delta_range_deg(), (10.0, 14.0));
        assert_eq!(t.depth_range_km(), (0.0, 100.0));
        assert_eq!(t.node(DepthPhase::P, 2, 1), Some(150.0));
        assert_eq!(t.node(DepthPhase::sP, 0, 1), Some(160.0));
        assert_eq!(t.node(DepthPhase::pP, 0, 1), None, "blank");
        assert_eq!(t.node(DepthPhase::pP, 1, 1), Some(150.0));
        assert_eq!(t.node(DepthPhase::P, 3, 0), None, "outside");
        assert_eq!(t.node(DepthPhase::P, 0, 2), None, "outside");
        let names: Vec<String> = DepthPhase::ALL.iter().map(|p| p.to_string()).collect();
        assert_eq!(names, ["P", "pP", "sP"]);
    }

    /// The toy table is linear in both, so bilinear interpolation is exact
    /// wherever no blank node takes a share.
    #[test]
    fn interpolates_bilinearly() {
        let t = small();
        for (d, z) in [(10.0, 0.0), (14.0, 100.0), (13.0, 50.0), (11.5, 20.0)] {
            let p = 10.0 * d + z / 10.0;
            assert!((t.time(DepthPhase::P, d, z).unwrap() - p).abs() < 1e-12);
            let sp = t.time(DepthPhase::sP, d, z).unwrap();
            assert!((sp - (p + z / 2.0)).abs() < 1e-12, "{d} {z}");
        }
        // pP between 12° and 14° is linear too.
        let times = t.times(13.0, 50.0).unwrap();
        assert!((times.pp - (130.0 + 5.0 + 10.0)).abs() < 1e-12);
        let (dpp, dsp) = t.delays(13.0, 50.0).unwrap();
        assert!((dpp - 10.0).abs() < 1e-12 && (dsp - 25.0).abs() < 1e-12);
        assert_eq!(times.delays(), (dpp, dsp));
    }

    #[test]
    fn blank_nodes_and_the_outside_are_none() {
        let t = small();
        // Next to the blank pP node (10°, 100 km): its cell is out, and so
        // is everything that takes a share of it.
        assert_eq!(t.time(DepthPhase::pP, 11.0, 50.0), None);
        assert_eq!(t.time(DepthPhase::pP, 10.0, 100.0), None);
        assert_eq!(t.times(11.0, 50.0), None);
        assert_eq!(t.delays(11.0, 50.0), None);
        // The other phases still are there.
        assert!(t.time(DepthPhase::P, 11.0, 50.0).is_some());
        assert!(t.time(DepthPhase::sP, 11.0, 50.0).is_some());
        // On the line at 12° the blank node takes no share.
        assert_eq!(t.time(DepthPhase::pP, 12.0, 100.0), Some(150.0));
        assert_eq!(t.time(DepthPhase::pP, 12.0, 50.0), Some(135.0));
        // Along the surface row the blank one below takes no share either.
        assert_eq!(t.time(DepthPhase::pP, 11.0, 0.0), Some(110.0));
        for (d, z) in [
            (9.99, 50.0),
            (14.01, 50.0),
            (12.0, -0.1),
            (12.0, 100.1),
            (f64::NAN, 0.0),
            (12.0, f64::INFINITY),
        ] {
            assert_eq!(t.times(d, z), None, "{d} {z}");
            assert_eq!(t.time(DepthPhase::P, d, z), None, "{d} {z}");
        }
    }

    #[test]
    fn malformed_tables_are_errors() {
        let head = "delta_first_deg 10\ndelta_step_deg 2\ndelta_count 2\n\
                    depth_first_km 0\ndepth_step_km 10\ndepth_count 2\n";
        let rows = "P 0 1 2\nP 10 1 2\npP 0 1 2\npP 10 1 2\nsP 0 1 2\nsP 10 1 2\n";
        assert!(DepthPhaseTable::parse(&format!("{head}{rows}"), "t").is_ok());
        let bad = [
            (String::new(), "no rows"),
            (rows.to_string(), "before delta_first_deg"),
            (
                format!(
                    "{}{rows}",
                    head.replace("delta_step_deg 2", "delta_step_deg 0")
                ),
                "must be > 0",
            ),
            (
                format!("{}{rows}", head.replace("depth_count 2", "depth_count 1")),
                "must be ≥ 2",
            ),
            (
                format!(
                    "{}{rows}",
                    head.replace("depth_first_km 0", "depth_first_km -5")
                ),
                "must be ≥ 0",
            ),
            (format!("{head}wat 1\n"), "unknown key"),
            (format!("{head}PP 0 1 2\n"), "unknown key"),
            (format!("{head}{rows}delta_count 3\n"), "after the rows"),
            (format!("{head}P 0 1\n"), "1 times, expected 2"),
            (format!("{head}P 5 1 2\n"), "depth 5, expected 0"),
            (format!("{head}P 0 1 x\n"), "not a finite number"),
            (format!("{head}P 0 1 -2\n"), "negative"),
            (format!("{head}{rows}P 20 1 2\n"), "more P rows"),
            (
                format!("{head}{}", rows.replace("sP 10 1 2\n", "")),
                "1 sP rows for 2 depths",
            ),
        ];
        for (text, want) in bad {
            let e = DepthPhaseTable::parse(&text, "t").unwrap_err().to_string();
            assert!(e.contains(want), "{want}: {e}");
            assert!(e.starts_with("t:"), "{e}");
        }
    }

    /// Blank nodes are equal to blank nodes; any other difference is one.
    #[test]
    fn equality_and_debug() {
        let (a, b) = (small(), small());
        assert_eq!(a, b);
        let other =
            DepthPhaseTable::parse(&SMALL.replace("pP 100 - 150", "pP 100 140 150"), "o").unwrap();
        assert_ne!(a, other);
        let renamed =
            DepthPhaseTable::parse(&SMALL.replace("Toy depth", "Other depth"), "o").unwrap();
        assert_ne!(a, renamed);
        assert_eq!(
            format!("{a:?}"),
            "DepthPhaseTable { name: \"Toy depth phases\", delta_deg: (10.0, 2.0, 3), \
             depth_km: (0.0, 100.0, 2), blank: [0, 1, 0] }"
        );
    }

    #[test]
    fn load_reports_a_missing_file() {
        let e = DepthPhaseTable::load("/nonexistent/ak135_depth_phases.tt.gz").unwrap_err();
        assert!(matches!(e, VelocityError::Io { .. }));
    }
}
