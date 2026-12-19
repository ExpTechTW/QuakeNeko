//! 1-D velocity profiles: Vp and Vs as functions of depth, given at nodes and
//! linear in depth between them — the velocity structure a regional
//! travel-time table was computed in. The travel-time catalogue keeps one
//! beside such a table (a [`Kind::Table`](crate::catalog::Kind::Table)
//! model's `profile`): its top gives the velocities a station's height is
//! added through, [`VelocityProfile::layered`] the table model's 1-D model
//! (association, magnitudes), and the table generator
//! (`examples/iasp91_table.rs`) traces rays through it.
//!
//! Two file formats ([`ProfileFormat`]):
//!
//! - [`ProfileFormat::Jma`]: the Japan Meteorological Agency's velocity
//!   structures (`vjma2001`, `vjma2020a`, …): one line per depth, `vp vs
//!   depth` (km/s, km below sea level), depth increasing from 0.
//! - [`ProfileFormat::Neic`]: the USGS NEIC travel-time models
//!   (`neic-traveltime`'s `*.mod`): a header `name n [surface radius,
//!   upper-mantle, Moho and Conrad radii]`, then `n` lines `index radius
//!   density vpv vph vsv vsh eta qmu qkappa` in increasing radius (km, g/cm³,
//!   km/s), a radius given twice being a discontinuity (a trailing line
//!   holding a single number is ignored). Depth is the
//!   surface radius (the header's, else the last sample's) less the radius;
//!   the profile takes `vpv` and `vsv` (equal to `vph` and `vsh` in every
//!   NEIC model).
//!
//! A depth given twice is a first-order discontinuity: the first node is the
//! shallower side, the second the deeper.

use std::path::Path;

use serde::Deserialize;

use crate::error::VelocityError;
use crate::layered::{Layer, LayeredModel};

/// How a profile file is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProfileFormat {
    /// JMA's velocity structures: `vp vs depth` lines.
    Jma,
    /// The USGS NEIC travel-time models' `.mod` files (radius, density,
    /// velocities).
    Neic,
}

/// The tops of the layers [`VelocityProfile::layered`] cuts a profile into,
/// km: those of the Taiwan H14 1-D average (every 2–3 km in the upper
/// crust, every 3–5 km to 60 km, coarser to 200 km), the last the top of the
/// half-space. The profile's own discontinuities above 200 km are added.
pub const LAYER_TOPS_KM: [f64; 26] = [
    0.0, 2.0, 4.0, 6.0, 9.0, 12.0, 15.0, 18.0, 21.0, 24.0, 27.0, 30.0, 33.0, 36.0, 40.0, 45.0,
    50.0, 55.0, 60.0, 70.0, 80.0, 90.0, 100.0, 120.0, 150.0, 200.0,
];

/// Vp and Vs at nodes in depth, linear between them.
#[derive(Clone, Debug, PartialEq)]
pub struct VelocityProfile {
    name: String,
    /// (depth km, vp, vs km/s), depth non-decreasing from 0.
    nodes: Vec<(f64, f64, f64)>,
}

impl VelocityProfile {
    /// A profile from its nodes, `(depth km, vp, vs km/s)` from the surface
    /// down: depths start at 0 and do not decrease (a depth at most twice),
    /// velocities are finite with `0 ≤ vs < vp` (`vs` 0 in a liquid core).
    pub fn new(
        name: impl Into<String>,
        nodes: Vec<(f64, f64, f64)>,
    ) -> Result<Self, VelocityError> {
        let name = name.into();
        let bad = |msg: String| VelocityError::InvalidModel(format!("{name}: {msg}"));
        if nodes.len() < 2 {
            return Err(bad("a profile needs at least two nodes".into()));
        }
        if nodes[0].0 != 0.0 {
            return Err(bad(format!("the first depth is {}, not 0", nodes[0].0)));
        }
        for (i, &(z, vp, vs)) in nodes.iter().enumerate() {
            if !(z.is_finite() && vp.is_finite() && vs.is_finite()) {
                return Err(bad(format!("node {i} is not finite")));
            }
            if !(vs >= 0.0 && vs < vp) {
                return Err(bad(format!(
                    "at {z} km: vp {vp}, vs {vs} (want 0 ≤ vs < vp)"
                )));
            }
        }
        for (i, w) in nodes.windows(2).enumerate() {
            if w[1].0 < w[0].0 {
                return Err(bad(format!("depth {} after {}", w[1].0, w[0].0)));
            }
            if i > 0 && w[1].0 == w[0].0 && nodes[i - 1].0 == w[0].0 {
                return Err(bad(format!("depth {} given three times", w[0].0)));
            }
        }
        Ok(Self { name, nodes })
    }

    /// Parses `text` written in `format`; `origin` names it in errors and
    /// becomes the profile's name (the NEIC header's name replaces it).
    pub fn parse(text: &str, origin: &str, format: ProfileFormat) -> Result<Self, VelocityError> {
        match format {
            ProfileFormat::Jma => Self::parse_jma(text, origin),
            ProfileFormat::Neic => Self::parse_neic(text, origin),
        }
    }

    /// Reads the profile file at `path`, plain or gzip.
    pub fn load(path: impl AsRef<Path>, format: ProfileFormat) -> Result<Self, VelocityError> {
        let path = path.as_ref();
        let text = crate::gz::read_to_string(path)?;
        Self::parse(&text, &path.display().to_string(), format)
    }

    fn parse_jma(text: &str, origin: &str) -> Result<Self, VelocityError> {
        let mut nodes = Vec::new();
        for (i, raw) in text.lines().enumerate() {
            let line = raw.trim();
            if line.is_empty() {
                continue;
            }
            let f = numbers(line, origin, i + 1)?;
            let &[vp, vs, z] = f.as_slice() else {
                return Err(VelocityError::parse(origin, i + 1, "want `vp vs depth`"));
            };
            if nodes.last().is_some_and(|&(last, _, _)| z <= last) {
                return Err(VelocityError::parse(
                    origin,
                    i + 1,
                    format!("depth {z} does not increase"),
                ));
            }
            nodes.push((z, vp, vs));
        }
        Self::new(origin, nodes)
    }

    fn parse_neic(text: &str, origin: &str) -> Result<Self, VelocityError> {
        let mut lines = text
            .lines()
            .enumerate()
            .map(|(i, l)| (i + 1, l.trim()))
            .filter(|(_, l)| !l.is_empty());
        let Some((hl, header)) = lines.next() else {
            return Err(VelocityError::parse(origin, 1, "empty file"));
        };
        let mut h = header.split_whitespace();
        let name = h.next().unwrap_or_default().to_owned();
        let count = h
            .next()
            .and_then(|n| n.parse::<usize>().ok())
            .filter(|&n| n >= 2)
            .ok_or_else(|| VelocityError::parse(origin, hl, "want `name samples [radii]`"))?;
        let radii = h
            .map(|f| f.parse::<f64>().ok().filter(|v| v.is_finite()))
            .collect::<Option<Vec<f64>>>()
            .ok_or_else(|| VelocityError::parse(origin, hl, "a radius is not a number"))?;
        let mut samples: Vec<(f64, f64, f64)> = Vec::with_capacity(count);
        let mut last_line = hl;
        for k in 0..count {
            let Some((ln, line)) = lines.next() else {
                return Err(VelocityError::parse(
                    origin,
                    last_line,
                    format!("{k} samples, the header says {count}"),
                ));
            };
            last_line = ln;
            let f = numbers(line, origin, ln)?;
            if f.len() != 10 {
                return Err(VelocityError::parse(
                    origin,
                    ln,
                    "want `index radius density vpv vph vsv vsh eta qmu qkappa`",
                ));
            }
            if f[0] != (k + 1) as f64 {
                return Err(VelocityError::parse(
                    origin,
                    ln,
                    format!("sample index {}, expected {}", f[0], k + 1),
                ));
            }
            if samples.last().is_some_and(|&(r, _, _)| f[1] < r) {
                return Err(VelocityError::parse(origin, ln, "radius decreases"));
            }
            samples.push((f[1], f[3], f[5]));
        }
        // At most one trailing line, holding a single number.
        if let Some((ln, line)) = lines.next() {
            let trailer = line.split_whitespace().count() == 1 && line.parse::<f64>().is_ok();
            if !trailer {
                return Err(VelocityError::parse(origin, ln, "text after the samples"));
            }
            if let Some((ln, _)) = lines.next() {
                return Err(VelocityError::parse(origin, ln, "text after the samples"));
            }
        }
        let outer = samples.last().map_or(0.0, |s| s.0);
        let surface = radii.first().copied().unwrap_or(outer);
        if surface != outer {
            return Err(VelocityError::parse(
                origin,
                hl,
                format!("surface radius {surface}, last sample at {outer}"),
            ));
        }
        // Depth = surface radius − radius, to a micrometre (the radii have
        // two decimals).
        let nodes = samples
            .iter()
            .rev()
            .map(|&(r, vp, vs)| (((surface - r) * 1e6).round() / 1e6, vp, vs))
            .collect();
        let name = if name.is_empty() {
            origin.to_owned()
        } else {
            name
        };
        Self::new(name, nodes)
    }

    /// The name: the NEIC header's, or what it was parsed as.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The nodes, `(depth km, vp, vs km/s)` from the surface down.
    pub fn nodes(&self) -> &[(f64, f64, f64)] {
        &self.nodes
    }

    /// The deepest node, km.
    pub fn max_depth_km(&self) -> f64 {
        self.nodes[self.nodes.len() - 1].0
    }

    /// Vp and Vs at the surface (the first node), km/s.
    pub fn surface(&self) -> (f64, f64) {
        let (_, vp, vs) = self.nodes[0];
        (vp, vs)
    }

    /// Vp and Vs (km/s) at `depth_km`: linear between the nodes around it,
    /// the deeper side at a discontinuity, the last node's below the last;
    /// `None` above the surface or for a non-finite depth.
    pub fn at(&self, depth_km: f64) -> Option<(f64, f64)> {
        if !depth_km.is_finite() || depth_km < 0.0 {
            return None;
        }
        let i = self.nodes.partition_point(|n| n.0 <= depth_km) - 1;
        let (z0, p0, s0) = self.nodes[i];
        let Some(&(z1, p1, s1)) = self.nodes.get(i + 1) else {
            return Some((p0, s0));
        };
        let f = (depth_km - z0) / (z1 - z0);
        Some((p0 + f * (p1 - p0), s0 + f * (s1 - s0)))
    }

    /// The depths of the first-order discontinuities (a depth given twice),
    /// km, shallowest first.
    pub fn discontinuities(&self) -> Vec<f64> {
        self.nodes
            .windows(2)
            .filter(|w| w[0].0 == w[1].0)
            .map(|w| w[0].0)
            .collect()
    }

    /// The top of the liquid core: the shallowest depth below which Vs is 0
    /// (the core–mantle boundary of a whole-Earth model); `None` when Vs is
    /// never 0.
    pub fn liquid_core_depth(&self) -> Option<f64> {
        self.nodes.iter().find(|n| n.2 == 0.0).map(|n| n.0)
    }

    /// The harmonic mean of Vp and Vs over `[z0, z1]` (the travel-time
    /// preserving average for a vertical ray), exact for the profile's
    /// piecewise-linear velocities.
    pub fn harmonic_mean(&self, z0: f64, z1: f64) -> Option<(f64, f64)> {
        if !(z0 >= 0.0 && z1 > z0 && z1.is_finite()) {
            return None;
        }
        // Breakpoints inside (z0, z1): every node depth.
        let mut cuts = vec![z0];
        cuts.extend(self.nodes.iter().map(|n| n.0).filter(|&z| z > z0 && z < z1));
        cuts.push(z1);
        cuts.dedup();
        let (mut sp, mut ss) = (0.0, 0.0);
        for w in cuts.windows(2) {
            let (a, b) = (w[0], w[1]);
            // Just inside the segment, on each side: the velocities at its
            // ends (the deeper side of a discontinuity at `a`, the shallower
            // at `b`).
            let (pa, sa) = self.at(a)?;
            let (pb, sb) = self.just_above(b)?;
            sp += slowness_integral(b - a, pa, pb);
            ss += slowness_integral(b - a, sa, sb);
        }
        let h = z1 - z0;
        if !(sp > 0.0 && ss > 0.0) {
            return None;
        }
        Some((h / sp, h / ss))
    }

    /// Vp and Vs just above `depth_km`: the shallower side of a
    /// discontinuity there.
    fn just_above(&self, depth_km: f64) -> Option<(f64, f64)> {
        let i = self.nodes.partition_point(|n| n.0 < depth_km);
        if i == 0 {
            return self.at(depth_km);
        }
        let (z0, p0, s0) = self.nodes[i - 1];
        let Some(&(z1, p1, s1)) = self.nodes.get(i) else {
            return Some((p0, s0));
        };
        let f = (depth_km - z0) / (z1 - z0);
        Some((p0 + f * (p1 - p0), s0 + f * (s1 - s0)))
    }

    /// The profile cut into flat layers, named `name`: tops at
    /// [`LAYER_TOPS_KM`] and the profile's discontinuities above 200 km,
    /// each layer the harmonic mean of the profile over it
    /// ([`Self::harmonic_mean`]), rounded to 0.1 m/s, the half-space below
    /// 200 km the profile's velocity there; neighbouring layers left equal
    /// by the rounding are merged. A table model's 1-D model
    /// ([`crate::Catalog::layered`]).
    pub fn layered(&self, name: impl Into<String>) -> Result<LayeredModel, VelocityError> {
        let last = LAYER_TOPS_KM[LAYER_TOPS_KM.len() - 1];
        let mut tops: Vec<f64> = LAYER_TOPS_KM.to_vec();
        tops.extend(
            self.discontinuities()
                .into_iter()
                .filter(|&z| z > 0.0 && z < last),
        );
        tops.sort_by(f64::total_cmp);
        tops.dedup();
        let round = |v: f64| (v * 1e4).round() / 1e4;
        let mut layers: Vec<Layer> = Vec::with_capacity(tops.len());
        for (k, &top) in tops.iter().enumerate() {
            let (vp, vs) = match tops.get(k + 1) {
                Some(&bottom) => self.harmonic_mean(top, bottom),
                None => self.at(top),
            }
            .ok_or_else(|| {
                VelocityError::InvalidModel(format!("{}: no velocity at {top} km", self.name))
            })?;
            let (vp, vs) = (round(vp), round(vs));
            if layers.last().is_some_and(|l| l.vp == vp && l.vs == vs) {
                continue;
            }
            layers.push(Layer::new(top, vp, vs));
        }
        LayeredModel::new(name, layers)
    }
}

/// ∫ dz / v over a segment `h` km thick where v goes linearly from `v0` to
/// `v1`.
fn slowness_integral(h: f64, v0: f64, v1: f64) -> f64 {
    if v0 <= 0.0 || v1 <= 0.0 {
        return f64::INFINITY;
    }
    if (v1 - v0).abs() <= 1e-12 * v0 {
        h / v0
    } else {
        h * (v1 / v0).ln() / (v1 - v0)
    }
}

/// The whitespace-separated numbers of `line`.
fn numbers(line: &str, origin: &str, line_no: usize) -> Result<Vec<f64>, VelocityError> {
    line.split_whitespace()
        .map(|f| {
            f.parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
                .ok_or_else(|| {
                    VelocityError::parse(origin, line_no, format!("{f:?} is not a number"))
                })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const NEIC: &str = "     toy           6               6371.00\n\
        \x20  1     0.00  13.0000  11.0000  11.0000   3.5000  3.5000 1.000  0.0000  0.0000\n\
        \x20  2  3480.00  10.0000   8.0000   8.0000   0.0000  0.0000 1.000  0.0000  0.0000\n\
        \x20  3  3480.00   5.5000  13.7000  13.7000   7.3000  7.3000 1.000  0.0000  0.0000\n\
        \x20  4  6331.00   3.3000   8.0000   8.0000   4.5000  4.5000 1.000  0.0000  0.0000\n\
        \x20  5  6331.00   2.9000   6.4000   6.4000   3.7000  3.7000 1.000  0.0000  0.0000\n\
        \x20  6  6371.00   2.6000   5.4000   5.4000   3.1000  3.1000 1.000  0.0000  0.0000\n\
        \x20     7\n";

    #[test]
    fn parses_neic_models() {
        let p = VelocityProfile::parse(NEIC, "toy.mod", ProfileFormat::Neic).unwrap();
        assert_eq!(p.name(), "toy");
        assert_eq!(
            p.nodes(),
            &[
                (0.0, 5.4, 3.1),
                (40.0, 6.4, 3.7),
                (40.0, 8.0, 4.5),
                (2891.0, 13.7, 7.3),
                (2891.0, 8.0, 0.0),
                (6371.0, 11.0, 3.5),
            ]
        );
        assert_eq!(p.surface(), (5.4, 3.1));
        assert_eq!(p.discontinuities(), vec![40.0, 2891.0]);
        assert_eq!(p.liquid_core_depth(), Some(2891.0));
        assert_eq!(p.max_depth_km(), 6371.0);
        // Linear between nodes, the deeper side at a discontinuity.
        let (vp, vs) = p.at(20.0).unwrap();
        assert!((vp - 5.9).abs() < 1e-12 && (vs - 3.4).abs() < 1e-12);
        assert_eq!(p.at(40.0), Some((8.0, 4.5)));
        assert_eq!(p.at(7000.0), Some((11.0, 3.5)));
        assert_eq!(p.at(-1.0), None);
        assert_eq!(p.at(f64::NAN), None);
        // Without the trailing count, and without the header's radius.
        let bare = NEIC
            .replace("               6371.00", "")
            .replace("     7\n", "");
        assert_eq!(
            VelocityProfile::parse(&bare, "x", ProfileFormat::Neic).unwrap(),
            p
        );
    }

    #[test]
    fn neic_errors() {
        let bad = [
            ("", "empty"),
            ("toy x\n", "want `name samples"),
            (&NEIC.replace("6371.00\n", "6370.00\n"), "surface radius"),
            (&NEIC.replace("   6  6371.00", "   7  6371.00"), "index 7"),
            (
                &NEIC.replace("6331.00   3.3000", "6400.00   3.3000"),
                "decreases",
            ),
            (
                &NEIC.replace("     7\n", "     7\nx\n"),
                "after the samples",
            ),
            (&NEIC.replace("     7\n", "  1 2\n"), "after the samples"),
            // Seven samples promised: the count line is read as the 7th.
            (
                &NEIC.replace("toy           6", "toy           7"),
                "t:8: want `index",
            ),
            (
                &NEIC.replace(" 1.000  0.0000  0.0000\n", " 1.000\n"),
                "want `index",
            ),
        ];
        for (text, want) in bad {
            let e = VelocityProfile::parse(text, "t", ProfileFormat::Neic)
                .unwrap_err()
                .to_string();
            assert!(e.contains(want), "{want}: {e}");
        }
    }

    #[test]
    fn parses_jma_structures_with_either_line_ending() {
        let text = " 4.800  2.844   0.0\r\n 4.950  2.931   0.5\r\n 5.090  3.012   1.0\r\n";
        let p = VelocityProfile::parse(text, "vjma", ProfileFormat::Jma).unwrap();
        assert_eq!(p.name(), "vjma");
        assert_eq!(p.surface(), (4.8, 2.844));
        assert_eq!(p.nodes().len(), 3);
        assert_eq!(
            VelocityProfile::parse(&text.replace('\r', ""), "vjma", ProfileFormat::Jma).unwrap(),
            p
        );
        let (vp, vs) = p.at(0.25).unwrap();
        assert!((vp - 4.875).abs() < 1e-12 && (vs - 2.8875).abs() < 1e-12);
        for (bad, want) in [
            (" 4.8 2.8 0.0\n 4.9 2.9 0.0\n", "does not increase"),
            (" 4.8 2.8\n", "want `vp vs depth`"),
            (" 4.8 2.8 x\n", "not a number"),
            (" 4.8 2.8 1.0\n 4.9 2.9 2.0\n", "first depth"),
            (" 4.8 4.9 0.0\n 4.9 2.9 1.0\n", "0 ≤ vs < vp"),
            (" 4.8 2.8 0.0\n", "two nodes"),
        ] {
            let e = VelocityProfile::parse(bad, "t", ProfileFormat::Jma)
                .unwrap_err()
                .to_string();
            assert!(e.contains(want), "{bad:?}: {e}");
        }
    }

    #[test]
    fn harmonic_means_are_exact() {
        // A constant layer over a linear gradient: 5 km/s to 10 km, then
        // 6 → 8 km/s from 10 to 30 km.
        let p = VelocityProfile::new(
            "t",
            vec![
                (0.0, 5.0, 3.0),
                (10.0, 5.0, 3.0),
                (10.0, 6.0, 3.5),
                (30.0, 8.0, 4.5),
            ],
        )
        .unwrap();
        let (vp, vs) = p.harmonic_mean(0.0, 10.0).unwrap();
        assert!((vp - 5.0).abs() < 1e-12 && (vs - 3.0).abs() < 1e-12);
        let (vp, _) = p.harmonic_mean(10.0, 30.0).unwrap();
        let want = 20.0 / (20.0 * (8.0f64 / 6.0).ln() / 2.0);
        assert!((vp - want).abs() < 1e-12, "{vp} {want}");
        // Across the discontinuity: the times add.
        let (vp, _) = p.harmonic_mean(5.0, 20.0).unwrap();
        let t = 5.0 / 5.0 + 10.0 * (7.0f64 / 6.0).ln() / 1.0;
        assert!((vp - 15.0 / t).abs() < 1e-12);
        assert!(p.harmonic_mean(5.0, 5.0).is_none());
        assert!(p.harmonic_mean(-1.0, 5.0).is_none());
    }

    #[test]
    fn layering_keeps_discontinuities_and_merges_equal_layers() {
        let p = VelocityProfile::new(
            "t",
            vec![
                (0.0, 5.0, 3.0),
                (10.5, 5.0, 3.0),
                (10.5, 6.0, 3.5),
                (35.0, 6.0, 3.5),
                (35.0, 8.0, 4.5),
                (300.0, 9.0, 5.0),
            ],
        )
        .unwrap();
        let m = p.layered("T 1-D").unwrap();
        assert_eq!(m.name(), "T 1-D");
        let layers = m.layers();
        // The constant crust stays two layers, broken at 10.5 km, not at
        // the fixed tops; the mantle gradient is cut at the fixed tops.
        assert_eq!(layers[0], Layer::new(0.0, 5.0, 3.0));
        assert_eq!(layers[1], Layer::new(10.5, 6.0, 3.5));
        assert_eq!(layers[2].top_km, 35.0);
        assert!(layers[2].vp > 8.0 && layers[2].vp < 8.02);
        let tops: Vec<f64> = layers.iter().map(|l| l.top_km).collect();
        assert_eq!(&tops[2..5], &[35.0, 36.0, 40.0]);
        let last = layers[layers.len() - 1];
        assert_eq!(last.top_km, 200.0);
        let (vp, vs) = p.at(200.0).unwrap();
        assert_eq!(
            (last.vp, last.vs),
            ((vp * 1e4).round() / 1e4, (vs * 1e4).round() / 1e4)
        );
    }

    #[test]
    fn invalid_profiles() {
        for (nodes, want) in [
            (
                vec![(0.0, 5.0, 3.0), (5.0, 6.0, 3.5), (4.0, 6.0, 3.5)],
                "after",
            ),
            (
                vec![
                    (0.0, 5.0, 3.0),
                    (5.0, 6.0, 3.5),
                    (5.0, 6.0, 3.5),
                    (5.0, 7.0, 4.0),
                ],
                "three times",
            ),
            (vec![(0.0, 5.0, 3.0), (5.0, f64::NAN, 3.5)], "not finite"),
            (vec![(0.0, 5.0, -1.0), (5.0, 6.0, 3.5)], "0 ≤ vs"),
        ] {
            let e = VelocityProfile::new("t", nodes).unwrap_err().to_string();
            assert!(e.contains(want), "{want}: {e}");
        }
        let e = VelocityProfile::load("/nonexistent/v.gz", ProfileFormat::Jma).unwrap_err();
        assert!(matches!(e, VelocityError::Io { .. }));
    }
}
