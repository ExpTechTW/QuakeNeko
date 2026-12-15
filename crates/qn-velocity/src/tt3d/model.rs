//! The 3-D Vp/Vs grid (gdms-eq `tt3d/model.go`): TW-PS-H14 in the `TWH14`
//! file format.

use std::path::Path;

use crate::error::VelocityError;
use crate::gomath;

/// A Vp/Vs grid regular in longitude and latitude, with depth levels (km
/// below sea level; negative above it). Values are stored `[depth][lat][lon]`.
#[derive(Clone, Debug, PartialEq)]
pub struct VelocityGrid {
    name: String,
    lon: Vec<f64>,
    lat: Vec<f64>,
    depth: Vec<f64>,
    vp: Vec<f32>,
    vs: Vec<f32>,
}

/// The magic at the start of a `TWH14` model file.
pub const MODEL_MAGIC: &[u8; 5] = b"TWH14";

impl VelocityGrid {
    /// A grid from its axes (each strictly increasing, at least two nodes)
    /// and its `[depth][lat][lon]` Vp and Vs values (positive, km/s).
    pub fn new(
        name: impl Into<String>,
        lon: Vec<f64>,
        lat: Vec<f64>,
        depth: Vec<f64>,
        vp: Vec<f32>,
        vs: Vec<f32>,
    ) -> Result<Self, VelocityError> {
        let g = Self {
            name: name.into(),
            lon,
            lat,
            depth,
            vp,
            vs,
        };
        g.validate().map_err(VelocityError::InvalidModel)?;
        Ok(g)
    }

    /// Reads a `TWH14` file (written by gdms-eq's `tools/export_h14.py`).
    pub fn load(path: impl AsRef<Path>) -> Result<Self, VelocityError> {
        let path = path.as_ref();
        let bytes = std::fs::read(path).map_err(|e| VelocityError::io(path, e))?;
        Self::from_bytes(path, &bytes)
    }

    /// Parses a `TWH14` file's bytes; `origin` names it in errors. Layout: 5
    /// bytes `TWH14` and 3 version bytes, a little-endian `u32` header length,
    /// a JSON header (`model`, `lon`, `lat`, `depth`; keys matched
    /// case-insensitively as Go's `encoding/json` does), then every node's
    /// Vp and then every node's Vs as little-endian `f32`.
    pub fn from_bytes(origin: &Path, b: &[u8]) -> Result<Self, VelocityError> {
        let bad = |msg: String| VelocityError::bad_file(origin, msg);
        if b.len() < 12 || &b[..5] != MODEL_MAGIC {
            return Err(bad("not a TWH14 model file".into()));
        }
        let n = u32::from_le_bytes([b[8], b[9], b[10], b[11]]) as usize;
        let end = 12usize.checked_add(n).filter(|&e| e <= b.len());
        let Some(end) = end else {
            return Err(bad("truncated header".into()));
        };
        let head: serde_json::Value =
            serde_json::from_slice(&b[12..end]).map_err(|e| bad(format!("header: {e}")))?;
        let obj = head
            .as_object()
            .ok_or_else(|| bad("header is not a JSON object".into()))?;
        let field = |key: &str| {
            obj.get(key).or_else(|| {
                obj.iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(key))
                    .map(|(_, v)| v)
            })
        };
        let axis = |key: &str| -> Result<Vec<f64>, VelocityError> {
            let v = field(key).ok_or_else(|| bad(format!("header has no `{key}` axis")))?;
            let arr = v
                .as_array()
                .ok_or_else(|| bad(format!("`{key}` is not an array")))?;
            arr.iter()
                .map(|x| {
                    x.as_f64()
                        .ok_or_else(|| bad(format!("`{key}` holds a non-number")))
                })
                .collect()
        };
        let name = match field("model") {
            None | Some(serde_json::Value::Null) => String::new(),
            Some(v) => v
                .as_str()
                .ok_or_else(|| bad("`model` is not a string".into()))?
                .to_owned(),
        };
        let (lon, lat, depth) = (axis("lon")?, axis("lat")?, axis("depth")?);
        let cells = lon
            .len()
            .checked_mul(lat.len())
            .and_then(|c| c.checked_mul(depth.len()))
            .ok_or_else(|| bad("absurd grid size".into()))?;
        let body = &b[end..];
        if cells == 0 || cells.checked_mul(8) != Some(body.len()) {
            return Err(bad(format!(
                "{} bytes of values for {cells} nodes",
                body.len()
            )));
        }
        let f = |i: usize| f32::from_le_bytes([body[i], body[i + 1], body[i + 2], body[i + 3]]);
        let vp = (0..cells).map(|i| f(4 * i)).collect();
        let vs = (0..cells).map(|i| f(4 * (cells + i))).collect();
        let g = Self {
            name,
            lon,
            lat,
            depth,
            vp,
            vs,
        };
        g.validate().map_err(bad)?;
        Ok(g)
    }

    /// Hardening beyond gdms-eq (whose `bracket` would index out of range):
    /// axes need two or more strictly increasing finite values, velocities
    /// must be finite and positive.
    fn validate(&self) -> Result<(), String> {
        for (name, a) in [
            ("lon", &self.lon),
            ("lat", &self.lat),
            ("depth", &self.depth),
        ] {
            if a.len() < 2 {
                return Err(format!(
                    "`{name}` axis needs at least 2 nodes, has {}",
                    a.len()
                ));
            }
            if !a.iter().all(|v| v.is_finite()) || a.windows(2).any(|w| w[1] <= w[0]) {
                return Err(format!(
                    "`{name}` axis must be finite and strictly increasing"
                ));
            }
        }
        let cells = self.lon.len() * self.lat.len() * self.depth.len();
        if self.vp.len() != cells || self.vs.len() != cells {
            return Err(format!(
                "{} Vp and {} Vs values for {cells} nodes",
                self.vp.len(),
                self.vs.len()
            ));
        }
        if let Some(i) = (0..cells).find(|&i| {
            !(self.vp[i].is_finite()
                && self.vp[i] > 0.0
                && self.vs[i].is_finite()
                && self.vs[i] > 0.0)
        }) {
            return Err(format!(
                "node {i}: bad velocities vp={} vs={}",
                self.vp[i], self.vs[i]
            ));
        }
        Ok(())
    }

    /// The model's name (`TW-PS-H14` for the bundled file).
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Longitudes of the grid columns, degrees.
    pub fn lon(&self) -> &[f64] {
        &self.lon
    }

    /// Latitudes of the grid rows, degrees.
    pub fn lat(&self) -> &[f64] {
        &self.lat
    }

    /// Depth levels, km below sea level.
    pub fn depth(&self) -> &[f64] {
        &self.depth
    }

    /// The stored (Vp, Vs) at node (lon index, lat index, depth index).
    pub fn node(&self, i: usize, j: usize, k: usize) -> Option<(f32, f32)> {
        if i >= self.lon.len() || j >= self.lat.len() || k >= self.depth.len() {
            return None;
        }
        let idx = (k * self.lat.len() + j) * self.lon.len() + i;
        Some((self.vp[idx], self.vs[idx]))
    }

    /// Vp and Vs (km/s) at a point, depth km below sea level: bilinear in
    /// longitude and latitude, linear between depth levels; outside the
    /// model's box, the nearest column on its edge and the nearest level
    /// beyond the deepest. Above sea level the column is no faster than at
    /// sea level, and Vs is held to at most Vp/1.4 (gdms-eq `Model.At`).
    pub fn at(&self, lat: f64, lon: f64, depth_km: f64) -> (f64, f64) {
        self.column(lat, lon).at(depth_km)
    }

    pub(crate) fn column(&self, lat: f64, lon: f64) -> Column<'_> {
        let (i, wx) = bracket(&self.lon, lon);
        let (j, wy) = bracket(&self.lat, lat);
        let nx = self.lon.len();
        Column {
            m: self,
            idx: [
                j * nx + i,
                j * nx + i + 1,
                (j + 1) * nx + i,
                (j + 1) * nx + i + 1,
            ],
            w: [
                (1.0 - wx) * (1.0 - wy),
                wx * (1.0 - wy),
                (1.0 - wx) * wy,
                wx * wy,
            ],
        }
    }
}

/// Finds `i` and the weight of `axis[i+1]` for `v`, clamped to the axis
/// (which must have at least two entries).
pub(crate) fn bracket(axis: &[f64], v: f64) -> (usize, f64) {
    let n = axis.len();
    if v <= axis[0] {
        return (0, 0.0);
    }
    if v >= axis[n - 1] {
        return (n - 2, 1.0);
    }
    let (mut lo, mut hi) = (0, n - 1);
    while hi - lo > 1 {
        let mid = (lo + hi) / 2;
        if axis[mid] <= v {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    (lo, (v - axis[lo]) / (axis[lo + 1] - axis[lo]))
}

/// The model beneath one point: the four surrounding columns' indices and
/// weights.
pub(crate) struct Column<'a> {
    m: &'a VelocityGrid,
    idx: [usize; 4],
    w: [f64; 4],
}

impl Column<'_> {
    fn level(&self, k: usize) -> (f64, f64) {
        let base = k * self.m.lon.len() * self.m.lat.len();
        let (mut vp, mut vs) = (0.0, 0.0);
        for q in 0..4 {
            vp += self.w[q] * f64::from(self.m.vp[base + self.idx[q]]);
            vs += self.w[q] * f64::from(self.m.vs[base + self.idx[q]]);
        }
        (vp, vs)
    }

    /// Vp and Vs at depth `z` in the column (see [`VelocityGrid::at`]).
    pub(crate) fn at(&self, z: f64) -> (f64, f64) {
        let d = &self.m.depth;
        let sea = if z < 0.0 { bracket(d, 0.0) } else { (0, 0.0) };
        self.at_bracketed(z, bracket(d, z), sea)
    }

    /// [`Self::at`] with the depth axis bracketed by the caller:
    /// `(k, w) = bracket(depth, z)` and, used only for `z < 0`,
    /// `(k0, w0) = bracket(depth, 0)`.
    pub(crate) fn at_bracketed(
        &self,
        z: f64,
        (k, w): (usize, f64),
        (k0, w0): (usize, f64),
    ) -> (f64, f64) {
        let (p0, s0) = self.level(k);
        let (p1, s1) = self.level(k + 1);
        let (mut vp, mut vs) = (p0 + w * (p1 - p0), s0 + w * (s1 - s0));
        if z < 0.0 {
            let (a0, b0) = self.level(k0);
            let (a1, b1) = self.level(k0 + 1);
            vp = gomath::min(vp, a0 + w0 * (a1 - a0));
            vs = gomath::min(vs, b0 + w0 * (b1 - b0));
        }
        (vp, gomath::min(vs, vp / 1.4))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bracket_cases() {
        let a = [0.0, 1.0, 3.0, 7.0];
        assert_eq!(bracket(&a, -1.0), (0, 0.0));
        assert_eq!(bracket(&a, 0.0), (0, 0.0));
        assert_eq!(bracket(&a, 0.5), (0, 0.5));
        assert_eq!(bracket(&a, 1.0), (1, 0.0));
        assert_eq!(bracket(&a, 2.0), (1, 0.5));
        assert_eq!(bracket(&a, 6.0), (2, 0.75));
        assert_eq!(bracket(&a, 7.0), (2, 1.0));
        assert_eq!(bracket(&a, 9.0), (2, 1.0));
        assert_eq!(bracket(&[2.0, 4.0], 3.0), (0, 0.5));
    }
}
