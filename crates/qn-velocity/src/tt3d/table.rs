//! Per-station travel-time tables (gdms-eq `tt3d/table.go`).

use std::collections::HashMap;
use std::sync::Arc;

use qn_core::Phase;
use serde::{Deserialize, Serialize};

use crate::error::VelocityError;
use crate::gomath;

use super::frame::{Frame, flat_slow, flatten, unflatten};
use super::march::{self, MarchGrid};
use super::model::{VelocityGrid, bracket};

/// A site to build tables for. Serialised with gdms-eq's field names
/// (`Code`, `Lat`, `Lon`, `ElevKm`) so table files are interchangeable.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Station3D {
    /// The key the tables are stored and looked up under: a bare station
    /// code (`ALS`, as gdms-eq uses) or `NET.STA`.
    #[serde(rename = "Code")]
    pub code: String,
    /// Latitude, degrees.
    #[serde(rename = "Lat")]
    pub lat: f64,
    /// Longitude, degrees.
    #[serde(rename = "Lon")]
    pub lon: f64,
    /// km above sea level.
    #[serde(rename = "ElevKm")]
    pub elev_km: f64,
}

impl Station3D {
    /// A station from its code, position (degrees) and elevation (km).
    pub fn new(code: impl Into<String>, lat: f64, lon: f64, elev_km: f64) -> Self {
        Self {
            code: code.into(),
            lat,
            lon,
            elev_km,
        }
    }
}

/// Where hypocentres are looked up: every table covers it (and its own
/// station), plus `margin`, to `max_depth`. Serialised with gdms-eq's field
/// names.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Domain {
    /// Southern edge, degrees.
    #[serde(rename = "LatMin")]
    pub lat_min: f64,
    /// Northern edge, degrees.
    #[serde(rename = "LatMax")]
    pub lat_max: f64,
    /// Western edge, degrees.
    #[serde(rename = "LonMin")]
    pub lon_min: f64,
    /// Eastern edge, degrees.
    #[serde(rename = "LonMax")]
    pub lon_max: f64,
    /// km below sea level.
    #[serde(rename = "MaxDepth")]
    pub max_depth: f64,
    /// km beyond the box on every side.
    #[serde(rename = "Margin")]
    pub margin: f64,
}

impl Default for Domain {
    /// gdms-eq's `DefaultDomain`: Taiwan, the Strait to Fujian's coast, the
    /// Ryukyu arc to Miyako-jima, the Luzon Strait; 220 km deep, 20 km margin.
    fn default() -> Self {
        Self {
            lat_min: 20.5,
            lat_max: 27.0,
            lon_min: 118.0,
            lon_max: 125.0,
            max_depth: 220.0,
            margin: 20.0,
        }
    }
}

/// The default march spacing, km (gdms-eq `marchH`).
pub const DEFAULT_MARCH_H: f64 = 2.0;

/// How tables are built: the extent and the horizontal spacing. The lookup
/// table keeps every second march node horizontally (spacing `2·march_h`);
/// the vertical levels are gdms-eq's fixed schedule (1 km above sea level,
/// 0.5 km to 4 km, 1 km to 20 km, 2 km to 60 km, 4 km below), of which the
/// table keeps 2 km above sea level, 1 km to 4 km, 2 km to 60 km and 8 km
/// below.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BuildParams {
    /// The extent.
    pub domain: Domain,
    /// March spacing, km (default 2).
    pub march_h: f64,
}

impl Default for BuildParams {
    fn default() -> Self {
        Self {
            domain: Domain::default(),
            march_h: DEFAULT_MARCH_H,
        }
    }
}

impl BuildParams {
    /// Checks the parameters are usable.
    pub fn validate(&self) -> Result<(), VelocityError> {
        let d = &self.domain;
        let fin = [
            d.lat_min,
            d.lat_max,
            d.lon_min,
            d.lon_max,
            d.max_depth,
            d.margin,
            self.march_h,
        ]
        .iter()
        .all(|v| v.is_finite());
        if !fin
            || d.lat_min >= d.lat_max
            || d.lon_min >= d.lon_max
            || d.lat_min < -90.0
            || d.lat_max > 90.0
            || !(d.max_depth > 0.0 && d.max_depth < 3000.0)
            || d.margin < 0.0
            || self.march_h <= 0.0
        {
            return Err(VelocityError::InvalidGrid(format!(
                "unusable build parameters {self:?}"
            )));
        }
        Ok(())
    }
}

/// Stored deviation unit, s.
pub(crate) const DEV_UNIT: f64 = 0.002;
/// Where the reference turns from s₀ to s_far, km.
const REF_R: f64 = 10.0;

/// The march levels, km below sea level, to `max_depth`: finer near the
/// surface, where velocity changes fastest.
pub(crate) fn march_depths(max_depth: f64) -> Vec<f64> {
    let mut z = Vec::new();
    let mut v = -4.0;
    while v <= max_depth + 1e-9 {
        z.push(v);
        if v < 0.0 {
            v += 1.0;
        } else if v < 4.0 {
            v += 0.5;
        } else if v < 20.0 {
            v += 1.0;
        } else if v < 60.0 {
            v += 2.0;
        } else {
            v += 4.0;
        }
    }
    z
}

/// Whether a march level is kept in the lookup table.
pub(crate) fn lookup_depth(v: f64) -> bool {
    if v < 0.0 {
        v % 2.0 == 0.0
    } else if v <= 4.0 {
        v % 1.0 == 0.0
    } else if v <= 60.0 {
        v % 2.0 == 0.0
    } else {
        (v - 60.0) % 8.0 == 4.0
    }
}

/// A table's stored values, `[k][j][i]`: held in memory (a table just
/// built), or read in place from its mapped file. The system loads the pages
/// of a mapped file as they are read and takes them back when memory is
/// short, so the tables of a whole network cost what is read of them, not
/// 8 MB a station.
#[derive(Clone)]
pub(crate) enum Values {
    /// In memory.
    Held(Vec<i16>),
    /// `len` little-endian values from byte `at` of a table file.
    Mapped {
        file: Arc<memmap2::Mmap>,
        at: usize,
        len: usize,
    },
}

impl Values {
    /// How many values.
    pub(crate) fn len(&self) -> usize {
        match self {
            Values::Held(v) => v.len(),
            Values::Mapped { len, .. } => *len,
        }
    }

    /// The bytes of a mapped file's values.
    fn mapped(file: &memmap2::Mmap, at: usize, len: usize) -> &[[u8; 2]] {
        file[at..at + 2 * len].as_chunks::<2>().0
    }

    /// Every value, copied out.
    pub(crate) fn to_vec(&self) -> Vec<i16> {
        match self {
            Values::Held(v) => v.clone(),
            Values::Mapped { file, at, len } => Self::mapped(file, *at, *len)
                .iter()
                .map(|c| i16::from_le_bytes(*c))
                .collect(),
        }
    }

    /// Memory the values take of the process itself, bytes.
    fn held_bytes(&self) -> usize {
        match self {
            Values::Held(v) => v.len() * std::mem::size_of::<i16>(),
            Values::Mapped { .. } => 0,
        }
    }
}

impl std::fmt::Debug for Values {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let kind = match self {
            Values::Held(_) => "Held",
            Values::Mapped { .. } => "Mapped",
        };
        write!(f, "{kind}({} values)", self.len())
    }
}

/// The values, wherever they are kept.
impl PartialEq for Values {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len() && self.to_vec() == other.to_vec()
    }
}

/// One station's travel times for one phase, on a grid in the station's
/// frame. What is stored is T less a smooth reference that has the source's
/// cone — s₀·r near the station, s_far·r far from it — so the stored field is
/// smooth right up to the station and trilinear interpolation of it is
/// accurate at a 4 km spacing. Deviations are kept as `i16` multiples of 2 ms.
#[derive(Clone, Debug, PartialEq)]
pub struct Table {
    pub(crate) fr: Frame,
    pub(crate) nx: usize,
    pub(crate) ny: usize,
    pub(crate) x0: f64,
    pub(crate) y0: f64,
    pub(crate) h: f64,
    /// Flattened levels, km; shared with the station's other phase when they
    /// are the same (see [`StationTables::at_depth_both`]).
    pub(crate) z: Arc<[f64]>,
    /// The station's flattened z.
    pub(crate) zs: f64,
    /// Slowness at the station and far away (flattened, s/km).
    pub(crate) s0: f64,
    pub(crate) s_far: f64,
    /// (T − ref) / DEV_UNIT, [k][j][i].
    pub(crate) dev: Values,
}

impl Table {
    fn reference(&self, r: f64) -> f64 {
        self.reference_th(r, (r / REF_R).tanh())
    }

    /// [`Self::reference`] with `th = tanh(r / REF_R)` given.
    #[inline]
    fn reference_th(&self, r: f64, th: f64) -> f64 {
        self.s_far * r + (self.s0 - self.s_far) * REF_R * th
    }

    /// The travel time from a hypocentre at `lat`, `lon`, `depth_km` (below
    /// sea level) to the station, or `None` outside the table.
    pub fn time(&self, lat: f64, lon: f64, depth_km: f64) -> Option<f64> {
        let (x, y) = self.fr.forward(lat, lon);
        self.at(x, y, flatten(depth_km))
    }

    pub(crate) fn at(&self, x: f64, y: f64, zf: f64) -> Option<f64> {
        let lv = self.level(zf)?;
        self.at_level(x, y, zf, lv)
    }

    /// [`Self::at`] with `lv = self.level(zf)` given, for several lookups at
    /// one depth.
    #[inline]
    pub(crate) fn at_level(&self, x: f64, y: f64, zf: f64, lv: (usize, f64)) -> Option<f64> {
        let c = self.cell(x, y)?;
        Some(self.reference(self.dist(x, y, zf)) + self.deviation(c, lv) * DEV_UNIT)
    }

    /// The level below flattened `zf` and the weight of the one beneath, or
    /// `None` outside the levels (NaN too).
    #[inline]
    pub(crate) fn level(&self, zf: f64) -> Option<(usize, f64)> {
        let zl = self.z.len();
        if !(zf >= self.z[0] && zf <= self.z[zl - 1]) {
            return None;
        }
        Some(bracket(&self.z, zf))
    }

    /// The horizontal cell holding (`x`, `y`): its south-west node (i, j) and
    /// the weights of the nodes east and north; `None` outside (NaN too).
    #[inline]
    fn cell(&self, x: f64, y: f64) -> Option<(usize, usize, f64, f64)> {
        let (fx, fy) = ((x - self.x0) / self.h, (y - self.y0) / self.h);
        let inside =
            fx >= 0.0 && fy >= 0.0 && fx <= (self.nx - 1) as f64 && fy <= (self.ny - 1) as f64;
        if !inside {
            return None;
        }
        let (i, j) = (
            (fx as usize).min(self.nx - 2),
            (fy as usize).min(self.ny - 2),
        );
        Some((i, j, fx - i as f64, fy - j as f64))
    }

    /// The stored deviation interpolated trilinearly in a located cell.
    #[inline]
    fn deviation(&self, cell: (usize, usize, f64, f64), level: (usize, f64)) -> f64 {
        match &self.dev {
            Values::Held(v) => self.interpolate(cell, level, |n| v[n]),
            Values::Mapped { file, at, len } => {
                let v = Values::mapped(file, *at, *len);
                self.interpolate(cell, level, |n| i16::from_le_bytes(v[n]))
            }
        }
    }

    /// [`Self::deviation`] with `value` reading the stored values.
    #[inline]
    fn interpolate(
        &self,
        (i, j, wx, wy): (usize, usize, f64, f64),
        (k, wz): (usize, f64),
        value: impl Fn(usize) -> i16,
    ) -> f64 {
        let nxy = self.nx * self.ny;
        let mut v = 0.0;
        for dk in 0..2 {
            let ww = if dk == 0 { 1.0 - wz } else { wz };
            let base = (k + dk) * nxy + j * self.nx + i;
            let d = |o: usize| f64::from(value(base + o));
            let a = d(0) * (1.0 - wx) + d(1) * wx;
            let b = d(self.nx) * (1.0 - wx) + d(self.nx + 1) * wx;
            v += ww * (a * (1.0 - wy) + b * wy);
        }
        v
    }

    /// Distance from the station in the flat grid, km.
    #[inline]
    fn dist(&self, x: f64, y: f64, zf: f64) -> f64 {
        (x * x + y * y + (zf - self.zs) * (zf - self.zs)).sqrt()
    }

    /// Whether `o` interpolates on exactly this table's grid (levels shared,
    /// not just equal), so one cell, level and distance serve both.
    fn same_grid(&self, o: &Table) -> bool {
        self.nx == o.nx
            && self.ny == o.ny
            && self.x0.to_bits() == o.x0.to_bits()
            && self.y0.to_bits() == o.y0.to_bits()
            && self.h.to_bits() == o.h.to_bits()
            && self.zs.to_bits() == o.zs.to_bits()
            && Arc::ptr_eq(&self.z, &o.z)
    }

    /// Lookup nodes (east, north, levels).
    pub fn dims(&self) -> (usize, usize, usize) {
        (self.nx, self.ny, self.z.len())
    }

    /// Horizontal lookup spacing, km.
    pub fn spacing(&self) -> f64 {
        self.h
    }

    /// The table's south-west corner in the station's frame, km.
    pub fn origin(&self) -> (f64, f64) {
        (self.x0, self.y0)
    }

    /// The table's levels as depths, km below sea level.
    pub fn depths(&self) -> Vec<f64> {
        self.z.iter().map(|&z| unflatten(z)).collect()
    }

    /// The table's centre (the station), degrees.
    pub fn centre(&self) -> (f64, f64) {
        self.fr.centre()
    }

    /// The stored deviations, `[level][north][east]`, in units of 2 ms.
    pub fn deviations(&self) -> Vec<i16> {
        self.dev.to_vec()
    }

    /// Memory the table holds, bytes: its levels, and its values unless they
    /// are read from its file ([`Self::mapped_bytes`]).
    pub fn memory_bytes(&self) -> usize {
        self.dev.held_bytes() + self.z.len() * std::mem::size_of::<f64>()
    }

    /// The part of the table's file its values are read from, bytes; zero
    /// for a table held in memory.
    pub fn mapped_bytes(&self) -> usize {
        self.dev.len() * std::mem::size_of::<i16>() - self.dev.held_bytes()
    }
}

/// A station's P and S tables.
#[derive(Clone, Debug, PartialEq)]
pub struct StationTables {
    /// The station they were built for.
    pub station: Station3D,
    /// P travel times.
    pub p: Table,
    /// S travel times.
    pub s: Table,
}

impl StationTables {
    /// The table of `phase`.
    pub fn table(&self, phase: Phase) -> &Table {
        match phase {
            Phase::P => &self.p,
            Phase::S => &self.s,
        }
    }

    /// The travel time of `phase` from a hypocentre, or `None` outside the table.
    pub fn time(&self, phase: Phase, lat: f64, lon: f64, depth_km: f64) -> Option<f64> {
        self.table(phase).time(lat, lon, depth_km)
    }

    /// Projects `(lat, lon)` into the station's local horizontal frame once,
    /// for repeated depth lookups via [`Self::at_depth`].
    pub fn project(&self, lat: f64, lon: f64) -> (f64, f64) {
        self.p.fr.forward(lat, lon)
    }

    /// Evaluates `phase` at a pre-projected `(x, y)` and depth `depth_km`
    /// (km below sea level), or `None` outside the table.
    pub fn at_depth(&self, phase: Phase, x: f64, y: f64, depth_km: f64) -> Option<f64> {
        self.table(phase).at(x, y, flatten(depth_km))
    }

    /// P and S at once, bit for bit `(at_depth(P, ..), at_depth(S, ..))`:
    /// tables built or loaded here share their grid, and then the cell, the
    /// level and the reference cone's `tanh` are worked out once.
    pub fn at_depth_both(&self, x: f64, y: f64, depth_km: f64) -> (Option<f64>, Option<f64>) {
        let (p, s) = (&self.p, &self.s);
        let zf = flatten(depth_km);
        if !p.same_grid(s) {
            return (p.at(x, y, zf), s.at(x, y, zf));
        }
        let (Some(lv), Some(c)) = (p.level(zf), p.cell(x, y)) else {
            return (None, None);
        };
        let r = p.dist(x, y, zf);
        let th = (r / REF_R).tanh();
        (
            Some(p.reference_th(r, th) + p.deviation(c, lv) * DEV_UNIT),
            Some(s.reference_th(r, th) + s.deviation(c, lv) * DEV_UNIT),
        )
    }

    /// Makes `s` share `p`'s levels when they are bit-identical (what
    /// [`Self::at_depth_both`]'s shared path checks for).
    pub(crate) fn share_levels(&mut self) {
        let (p, s) = (&self.p.z, &self.s.z);
        if !Arc::ptr_eq(p, s)
            && p.iter()
                .map(|v| v.to_bits())
                .eq(s.iter().map(|v| v.to_bits()))
        {
            self.s.z = self.p.z.clone();
        }
    }

    /// Memory held by both tables, bytes.
    pub fn memory_bytes(&self) -> usize {
        self.p.memory_bytes() + self.s.memory_bytes()
    }

    /// The part of the tables' file their values are read from, bytes.
    pub fn mapped_bytes(&self) -> usize {
        self.p.mapped_bytes() + self.s.mapped_bytes()
    }
}

/// The march grid and lookup levels for a station (the first half of
/// gdms-eq `Build`).
pub(crate) struct Layout {
    pub(crate) fr: Frame,
    pub(crate) grid: MarchGrid,
    pub(crate) zs: f64,
    pub(crate) lookup_k: Vec<usize>,
}

pub(crate) fn layout(st: &Station3D, params: &BuildParams) -> Result<Layout, VelocityError> {
    params.validate()?;
    if !(st.lat.is_finite() && st.lon.is_finite() && st.elev_km.is_finite()) {
        return Err(VelocityError::Build {
            station: st.code.clone(),
            msg: "position is not finite".into(),
        });
    }
    let dom = &params.domain;
    let march_h = params.march_h;
    let fr = Frame::new(st.lat, st.lon);
    // The domain's outline in the station's frame, and the station.
    let (mut xmin, mut xmax, mut ymin, mut ymax) = (0.0, 0.0, 0.0, 0.0);
    for q in 0..=200 {
        let f = f64::from(q) / 200.0;
        for pt in [
            (dom.lat_min, dom.lon_min + f * (dom.lon_max - dom.lon_min)),
            (dom.lat_max, dom.lon_min + f * (dom.lon_max - dom.lon_min)),
            (dom.lat_min + f * (dom.lat_max - dom.lat_min), dom.lon_min),
            (dom.lat_min + f * (dom.lat_max - dom.lat_min), dom.lon_max),
        ] {
            let (x, y) = fr.forward(pt.0, pt.1);
            (xmin, xmax) = (gomath::min(xmin, x), gomath::max(xmax, x));
            (ymin, ymax) = (gomath::min(ymin, y), gomath::max(ymax, y));
        }
    }
    let lh = 2.0 * march_h; // lookup spacing
    let snap = |v: f64, up: bool| {
        if up {
            (v / lh).ceil() * lh
        } else {
            (v / lh).floor() * lh
        }
    };
    let (xmin, xmax) = (
        snap(xmin - dom.margin, false),
        snap(xmax + dom.margin, true),
    );
    let (ymin, ymax) = (
        snap(ymin - dom.margin, false),
        snap(ymax + dom.margin, true),
    );
    let (fnx, fny) = (
        ((xmax - xmin) / march_h).round() + 1.0,
        ((ymax - ymin) / march_h).round() + 1.0,
    );
    // (NaN sizes fail too.)
    if fnx * fny > i32::MAX as f64 || (fnx * fny).is_nan() {
        return Err(VelocityError::InvalidGrid(format!(
            "march grid {fnx}×{fny} is too large"
        )));
    }
    let mut grid = MarchGrid {
        nx: fnx as usize,
        ny: fny as usize,
        x0: xmin,
        y0: ymin,
        h: march_h,
        z: Vec::new(),
    };
    // Levels, flattened, with the station's own exactly on one.
    let zs = flatten(-st.elev_km);
    for d in march_depths(dom.max_depth) {
        let zf = flatten(d);
        if (zf - zs).abs() < 0.2 {
            continue;
        }
        grid.z.push(zf);
    }
    grid.z.push(zs);
    grid.z.sort_by(f64::total_cmp);
    let lookup_k: Vec<usize> = (0..grid.z.len())
        .filter(|&k| {
            grid.z[k] != zs && lookup_depth((unflatten(grid.z[k]) * 100.0).round() / 100.0)
        })
        .collect();
    if zs < grid.z[0] || zs > grid.z[grid.z.len() - 1] {
        return Err(VelocityError::Build {
            station: st.code.clone(),
            msg: format!("elevation {:.2} km outside the grid", st.elev_km),
        });
    }
    if lookup_k.len() < 2 {
        return Err(VelocityError::InvalidGrid(format!(
            "only {} lookup levels",
            lookup_k.len()
        )));
    }
    Ok(Layout {
        fr,
        grid,
        zs,
        lookup_k,
    })
}

/// Computes a station's P and S tables: the slowness of `model` on a grid
/// in the station's frame, fast marching from the station (by reciprocity,
/// the travel time from every hypocentre to it), stored relative to the
/// reference cone (gdms-eq `Build`; with the default `march_h` it matches
/// Go's tables within one 2 ms unit at ≤ 0.1 % of nodes, see
/// `tests/parity_3d.rs`).
pub fn build_station(
    model: &VelocityGrid,
    st: &Station3D,
    params: &BuildParams,
) -> Result<StationTables, VelocityError> {
    let Layout {
        fr,
        grid: g,
        zs,
        lookup_k,
    } = layout(st, params)?;
    // Slowness at every node, flattened, column by column.
    let mut sp = Vec::with_capacity(g.size());
    let mut ss = Vec::with_capacity(g.size());
    let sea = bracket(model.depth(), 0.0);
    let levels: Vec<_> = (g.z.iter())
        .map(|&zf| {
            let d = unflatten(zf);
            (d, bracket(model.depth(), d))
        })
        .collect();
    for j in 0..g.ny {
        let y = g.y0 + j as f64 * g.h;
        for i in 0..g.nx {
            let (lat, lon) = fr.inverse(g.x0 + i as f64 * g.h, y);
            let c = model.column(lat, lon);
            for &(d, lv) in &levels {
                let (vp, vs) = c.at_bracketed(d, lv, sea);
                sp.push(flat_slow(1.0 / vp, d) as f32);
                ss.push(flat_slow(1.0 / vs, d) as f32);
            }
        }
    }
    let levels: Arc<[f64]> = lookup_k.iter().map(|&k| g.z[k]).collect();
    let mk = |slow: &[f32], s_far: f64| -> Result<Table, VelocityError> {
        let tt = march::solve(&g, slow, 0.0, 0.0, zs)?;
        let si = (-g.x0 / g.h).round() as usize;
        let sj = (-g.y0 / g.h).round() as usize;
        let sk = g.z.partition_point(|&v| v < zs);
        let mut t = Table {
            fr,
            nx: (g.nx - 1) / 2 + 1,
            ny: (g.ny - 1) / 2 + 1,
            x0: g.x0,
            y0: g.y0,
            h: 2.0 * g.h,
            z: levels.clone(),
            zs,
            s0: f64::from(slow[g.index(si, sj, sk)]),
            s_far,
            dev: Values::Held(Vec::new()),
        };
        let mut dev = vec![0; t.nx * t.ny * t.z.len()];
        let mut clipped = 0usize;
        for (kk, &k) in lookup_k.iter().enumerate() {
            for j in 0..t.ny {
                for i in 0..t.nx {
                    let (x, y) = (t.x0 + i as f64 * t.h, t.y0 + j as f64 * t.h);
                    let r = (x * x + y * y + (g.z[k] - zs) * (g.z[k] - zs)).sqrt();
                    let mut d =
                        ((f64::from(tt.time(2 * i, 2 * j, k)) - t.reference(r)) / DEV_UNIT).round();
                    if !(d >= f64::from(i16::MIN) && d <= f64::from(i16::MAX)) {
                        clipped += 1;
                        d = d.clamp(f64::from(i16::MIN), f64::from(i16::MAX));
                    }
                    dev[(kk * t.ny + j) * t.nx + i] = d as i16;
                }
            }
        }
        if clipped > 0 {
            return Err(VelocityError::Build {
                station: st.code.clone(),
                msg: format!("{clipped} nodes outside the stored range"),
            });
        }
        t.dev = Values::Held(dev);
        Ok(t)
    };
    let p = mk(&sp, flat_slow(1.0 / 7.0, 0.0))?;
    drop(sp);
    let s = mk(&ss, flat_slow(1.0 / 4.0, 0.0))?;
    Ok(StationTables {
        station: st.clone(),
        p,
        s,
    })
}

/// The tables of a station list (gdms-eq `Set`). Cloning is cheap: tables
/// are shared.
#[derive(Clone, Debug, Default)]
pub struct TableSet {
    model: String,
    stations: HashMap<String, Arc<StationTables>>,
}

impl TableSet {
    /// An empty set for tables built through `model`.
    pub fn new(model: impl Into<String>) -> Self {
        Self {
            model: model.into(),
            stations: HashMap::new(),
        }
    }

    /// The velocity model's name.
    pub fn model(&self) -> &str {
        &self.model
    }

    /// Adds (or replaces) a station's tables under `code`.
    pub fn insert(&mut self, code: impl Into<String>, tables: Arc<StationTables>) {
        self.stations.insert(code.into(), tables);
    }

    /// The tables stored under exactly `code`.
    pub fn get(&self, code: &str) -> Option<&Arc<StationTables>> {
        self.stations.get(code)
    }

    /// Whether a station has tables under exactly `code`.
    pub fn has(&self, code: &str) -> bool {
        self.stations.contains_key(code)
    }

    /// How many stations have tables.
    pub fn len(&self) -> usize {
        self.stations.len()
    }

    /// Whether no station has tables.
    pub fn is_empty(&self) -> bool {
        self.stations.is_empty()
    }

    /// Memory the tables hold, and the part of their files they are read
    /// from, bytes.
    pub fn bytes(&self) -> (usize, usize) {
        self.stations.values().fold((0, 0), |(held, mapped), t| {
            (held + t.memory_bytes(), mapped + t.mapped_bytes())
        })
    }

    /// The station codes with tables (unordered).
    pub fn codes(&self) -> impl Iterator<Item = &str> {
        self.stations.keys().map(String::as_str)
    }

    /// The tables for a receiver id: under the full id, else under its bare
    /// station code (see [`crate::station_key_candidates`]).
    pub fn lookup(&self, receiver_id: &str) -> Option<&Arc<StationTables>> {
        crate::station_key_candidates(receiver_id).find_map(|k| self.stations.get(k))
    }

    /// The travel time of `phase` from a hypocentre to station `code`, or
    /// `None` when the station has no tables or the hypocentre is outside
    /// them.
    pub fn time(&self, code: &str, phase: Phase, lat: f64, lon: f64, depth_km: f64) -> Option<f64> {
        self.lookup(code)?.time(phase, lat, lon, depth_km)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use approx::assert_abs_diff_eq;

    #[test]
    fn depth_schedules() {
        let z = march_depths(220.0);
        assert_eq!(&z[..6], &[-4.0, -3.0, -2.0, -1.0, 0.0, 0.5]);
        assert_eq!(*z.last().unwrap(), 220.0);
        assert!(z.contains(&4.0) && z.contains(&20.0) && z.contains(&60.0) && z.contains(&64.0));
        assert!(!z.contains(&4.5) && !z.contains(&21.0) && !z.contains(&62.0));
        assert_eq!(z.len(), 4 + 8 + 16 + 20 + 41);
        let kept: Vec<f64> = z.iter().copied().filter(|&v| lookup_depth(v)).collect();
        assert_eq!(&kept[..8], &[-4.0, -2.0, 0.0, 1.0, 2.0, 3.0, 4.0, 6.0]);
        assert!(kept.contains(&60.0) && kept.contains(&64.0) && kept.contains(&72.0));
        assert!(!kept.contains(&68.0) && !kept.contains(&0.5) && !kept.contains(&-1.0));
        assert_eq!(march_depths(-5.0), Vec::<f64>::new());
    }

    /// A table whose stored deviations are linear in (i, j, k) and whose
    /// reference is zero interpolates linear fields exactly.
    #[test]
    fn interpolation_is_exact_for_linear_fields() {
        let (nx, ny) = (6, 5);
        let z = vec![0.0, 1.0, 3.0, 4.0];
        let f = |i: f64, j: f64, k: f64| 3.0 * i - 2.0 * j + 5.0 * k + 7.0;
        let mut dev = Vec::new();
        for k in 0..z.len() {
            for j in 0..ny {
                for i in 0..nx {
                    dev.push(f(i as f64, j as f64, k as f64) as i16);
                }
            }
        }
        let t = Table {
            fr: Frame::new(23.0, 121.0),
            nx,
            ny,
            x0: -10.0,
            y0: -8.0,
            h: 4.0,
            z: z.clone().into(),
            zs: 0.0,
            s0: 0.0,
            s_far: 0.0,
            dev: Values::Held(dev),
        };
        // Level index as a function of zf: piecewise linear between levels.
        let kf = |zf: f64| {
            let (k, w) = bracket(&z, zf);
            k as f64 + w
        };
        for (x, y, zf) in [
            (-10.0, -8.0, 0.0),
            (-7.3, -1.1, 0.4),
            (3.9, 7.9, 2.2),
            (10.0, 8.0, 4.0),
            (0.0, 0.0, 3.5),
        ] {
            let want = f((x + 10.0) / 4.0, (y + 8.0) / 4.0, kf(zf)) * DEV_UNIT;
            assert_abs_diff_eq!(t.at(x, y, zf).unwrap(), want, epsilon = 1e-12);
        }
        for (x, y, zf) in [
            (-10.1, 0.0, 1.0),
            (0.0, 8.1, 1.0),
            (0.0, 0.0, -0.1),
            (0.0, 0.0, 4.1),
            (f64::NAN, 0.0, 1.0),
        ] {
            assert_eq!(t.at(x, y, zf), None);
        }
        assert_eq!(t.dims(), (6, 5, 4));
        assert_eq!(t.spacing(), 4.0);
        assert_eq!(t.origin(), (-10.0, -8.0));
        assert_eq!(t.deviations().len(), 120);
        assert_eq!(t.memory_bytes(), 240 + 32);
        assert_eq!(t.mapped_bytes(), 0);
        // The reference cone: s_far·r far away, s0·r close in.
        let mut t2 = t.clone();
        t2.s0 = 0.25;
        t2.s_far = 0.125;
        assert_abs_diff_eq!(t2.reference(1e-3), 0.25e-3, epsilon = 1e-9);
        assert_abs_diff_eq!(
            t2.reference(400.0),
            0.125 * 400.0 + 0.125 * 10.0,
            epsilon = 1e-9
        );
    }

    #[test]
    fn params_validation() {
        assert!(BuildParams::default().validate().is_ok());
        let mut p = BuildParams::default();
        p.domain.lat_min = 30.0;
        assert!(p.validate().is_err());
        let p = BuildParams {
            march_h: 0.0,
            ..Default::default()
        };
        assert!(p.validate().is_err());
        let mut p = BuildParams::default();
        p.domain.max_depth = f64::NAN;
        assert!(p.validate().is_err());
        let mut p = BuildParams::default();
        p.domain.margin = -1.0;
        assert!(p.validate().is_err());
    }
}
