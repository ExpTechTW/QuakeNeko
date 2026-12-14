//! Embedded Taiwan & East Asia vector basemap (`EQBM` v2, z8 Web Mercator).
//!
//! Provides fast polygon decoding, seam detection, and Taiwan township/county
//! reverse geocoding for epicenter headlines.

use std::sync::OnceLock;

/// MVT extent of one z8 tile.
pub const TILE_EXTENT: i32 = 4096;
/// World size in z8 MVT world units (`256 * 4096`).
pub const WORLD: f64 = 1_048_576.0;
const EARTH_EQUATOR_KM: f64 = 40_075.017;

/// One closed ring (the last point is NOT repeated), in z8 world units.
pub type Ring = Vec<[i32; 2]>;

/// Whether the segment `a`-`b` lies on a tile clip boundary (not a real coastline/border).
pub fn is_seam(a: [i32; 2], b: [i32; 2]) -> bool {
    (a[0] == b[0] && a[0].rem_euclid(TILE_EXTENT) == 0)
        || (a[1] == b[1] && a[1].rem_euclid(TILE_EXTENT) == 0)
}

/// WGS84 `(lon, lat)` degrees -> z8 Web Mercator world units.
pub fn lonlat_to_world(lon: f64, lat: f64) -> (f64, f64) {
    let x = (lon + 180.0) / 360.0 * WORLD;
    let lat_clamped = lat.clamp(-85.0, 85.0);
    let s = lat_clamped.to_radians().sin();
    let y = (0.5 - ((1.0 + s) / (1.0 - s)).ln() / (4.0 * std::f64::consts::PI)) * WORLD;
    (x, y)
}

/// z8 Web Mercator world units -> WGS84 `(lon, lat)` degrees.
pub fn world_to_lonlat(x: f64, y: f64) -> (f64, f64) {
    let lon = x / WORLD * 360.0 - 180.0;
    let n = std::f64::consts::PI * (1.0 - 2.0 * y / WORLD);
    let lat = n.sinh().atan().to_degrees();
    (lon, lat)
}

#[derive(Debug, Clone, Copy)]
struct RingBox {
    min_x: i32,
    max_x: i32,
    min_y: i32,
    max_y: i32,
}

impl RingBox {
    fn of(ring: &[[i32; 2]]) -> Self {
        let Some((first, rest)) = ring.split_first() else {
            return Self {
                min_x: 0,
                max_x: -1,
                min_y: 0,
                max_y: -1,
            };
        };
        let mut b = Self {
            min_x: first[0],
            max_x: first[0],
            min_y: first[1],
            max_y: first[1],
        };
        for p in rest {
            b.min_x = b.min_x.min(p[0]);
            b.max_x = b.max_x.max(p[0]);
            b.min_y = b.min_y.min(p[1]);
            b.max_y = b.max_y.max(p[1]);
        }
        b
    }

    fn contains(&self, x: f64, y: f64) -> bool {
        x >= f64::from(self.min_x)
            && x <= f64::from(self.max_x)
            && y >= f64::from(self.min_y)
            && y <= f64::from(self.max_y)
    }

    fn dist_sq(&self, x: f64, y: f64) -> f64 {
        let dx = if x < f64::from(self.min_x) {
            f64::from(self.min_x) - x
        } else if x > f64::from(self.max_x) {
            x - f64::from(self.max_x)
        } else {
            0.0
        };
        let dy = if y < f64::from(self.min_y) {
            f64::from(self.min_y) - y
        } else if y > f64::from(self.max_y) {
            y - f64::from(self.max_y)
        } else {
            0.0
        };
        dx * dx + dy * dy
    }
}

/// Decoded Taiwan + East Asia basemap polygons.
#[derive(Debug, Clone)]
pub struct Basemap {
    pub land: Vec<Ring>,
    pub towns: Vec<Ring>,
    pub counties: Vec<Ring>,
    pub town_of_ring: Vec<u32>,
    pub town_names: Vec<String>,
    ring_boxes: Vec<RingBox>,
}

impl Basemap {
    /// Embedded `assets/map/basemap.bin`, decoded lazily once.
    pub fn embedded() -> Result<&'static Basemap, String> {
        static CACHE: OnceLock<Result<Basemap, String>> = OnceLock::new();
        match CACHE
            .get_or_init(|| Basemap::decode(include_bytes!("../../../assets/map/basemap.bin")))
        {
            Ok(map) => Ok(map),
            Err(err) => Err(err.clone()),
        }
    }

    /// Decodes an `EQBM` v2 binary basemap buffer.
    pub fn decode(bytes: &[u8]) -> Result<Self, String> {
        if bytes.get(..4) != Some(b"EQBM") {
            return Err("bad basemap magic".into());
        }
        if bytes.get(4).copied() != Some(2) {
            return Err("unsupported basemap version".into());
        }
        let mut cur = Cursor { buf: bytes, pos: 5 };
        let land = cur.layer()?;
        let towns = cur.layer()?;
        let counties = cur.layer()?;
        let (names, of_ring) = cur.towns(towns.len())?;
        let ring_boxes = towns.iter().map(|r| RingBox::of(r)).collect();
        Ok(Self {
            land,
            towns,
            counties,
            town_of_ring: of_ring,
            town_names: names,
            ring_boxes,
        })
    }

    /// Describes a location in Traditional Chinese using embedded Taiwan polygons:
    /// - Inside a township: `"花蓮縣壽豐鄉"`
    /// - Within 80 km offshore of Taiwan: `"花蓮縣近海"` / `"臺東縣外海"` + distance & direction
    /// - Farther away: `None` (caller falls back to reference place or formatted coordinates).
    pub fn describe_taiwan_place(&self, lon: f64, lat: f64) -> Option<String> {
        if !(lon.is_finite() && lat.is_finite()) {
            return None;
        }
        let (x, y) = lonlat_to_world(lon, lat);
        let n_towns = self.town_names.len();
        if n_towns == 0 {
            return None;
        }
        // 1. Exact point-in-polygon check (even-odd per township across tile clips).
        let mut inside = vec![false; n_towns];
        let count = self.towns.len().min(self.town_of_ring.len());
        for i in 0..count {
            let t = self.town_of_ring[i] as usize;
            if t >= n_towns || !self.ring_boxes[i].contains(x, y) {
                continue;
            }
            if point_in_ring(&self.towns[i], x, y) {
                inside[t] = !inside[t];
            }
        }
        if let Some(idx) = inside.iter().position(|&hit| hit) {
            return Some(self.town_names[idx].clone());
        }

        // 2. Nearest township edge within 150 km (offshore / coastal).
        let cos_lat = lat.to_radians().cos().max(0.05);
        let units_per_km = WORLD / (EARTH_EQUATOR_KM * cos_lat);
        let max_km = 150.0;
        let max_sq = (max_km * units_per_km).powi(2);
        let mut best: Option<(usize, f64, f64, f64)> = None;
        for i in 0..count {
            let t = self.town_of_ring[i] as usize;
            if t >= n_towns || self.ring_boxes[i].dist_sq(x, y) > max_sq {
                continue;
            }
            let (d_sq, nx, ny) = nearest_on_ring(&self.towns[i], x, y);
            if d_sq <= max_sq && best.is_none_or(|(_, bd, _, _)| d_sq < bd) {
                best = Some((t, d_sq, nx, ny));
            }
        }
        let (idx, d_sq, nx, ny) = best?;
        let dist_km = d_sq.sqrt() / units_per_km;
        let name = &self.town_names[idx];
        if dist_km <= 3.0 {
            return Some(name.clone());
        }
        // Extract county prefix (first 3 CJK chars, e.g. 花蓮縣 / 臺東縣 / 宜蘭縣 / 屏東縣).
        let county: String = name.chars().take(3).collect();
        let (nlon, nlat) = world_to_lonlat(nx, ny);
        let dir = compass_zh(nlat, nlon, lat, lon);
        let sea_word = if dist_km <= 35.0 { "近海" } else { "外海" };
        Some(format!("{county}{dir}{sea_word} {:.0} km", dist_km))
    }
}

fn compass_zh(from_lat: f64, from_lon: f64, to_lat: f64, to_lon: f64) -> &'static str {
    let dy = to_lat - from_lat;
    let dx = (to_lon - from_lon) * from_lat.to_radians().cos();
    let deg = dx.atan2(dy).to_degrees().rem_euclid(360.0);
    match ((deg + 22.5) / 45.0) as usize % 8 {
        0 => "北方",
        1 => "東北方",
        2 => "東方",
        3 => "東南方",
        4 => "南方",
        5 => "西南方",
        6 => "西方",
        _ => "西北方",
    }
}

fn point_in_ring(ring: &[[i32; 2]], x: f64, y: f64) -> bool {
    let n = ring.len();
    if n < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = n - 1;
    for i in 0..n {
        let xi = f64::from(ring[i][0]);
        let yi = f64::from(ring[i][1]);
        let xj = f64::from(ring[j][0]);
        let yj = f64::from(ring[j][1]);
        if ((yi > y) != (yj > y)) && (x < (xj - xi) * (y - yi) / (yj - yi) + xi) {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn nearest_on_ring(ring: &[[i32; 2]], px: f64, py: f64) -> (f64, f64, f64) {
    let n = ring.len();
    if n == 0 {
        return (f64::INFINITY, px, py);
    }
    let mut best_d = f64::INFINITY;
    let mut best_x = px;
    let mut best_y = py;
    let mut j = n - 1;
    for i in 0..n {
        let ax = f64::from(ring[j][0]);
        let ay = f64::from(ring[j][1]);
        let bx = f64::from(ring[i][0]);
        let by = f64::from(ring[i][1]);
        let abx = bx - ax;
        let aby = by - ay;
        let ab2 = abx * abx + aby * aby;
        let t = if ab2 == 0.0 {
            0.0
        } else {
            (((px - ax) * abx + (py - ay) * aby) / ab2).clamp(0.0, 1.0)
        };
        let cx = ax + abx * t;
        let cy = ay + aby * t;
        let d_sq = (cx - px).powi(2) + (cy - py).powi(2);
        if d_sq < best_d {
            best_d = d_sq;
            best_x = cx;
            best_y = cy;
        }
        j = i;
    }
    (best_d, best_x, best_y)
}

struct Cursor<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn remaining(&self) -> usize {
        self.buf.len().saturating_sub(self.pos)
    }

    fn varint(&mut self) -> Result<u64, String> {
        let mut out = 0u64;
        let mut shift = 0u32;
        loop {
            if shift >= 64 {
                return Err("varint overflow".into());
            }
            let byte = *self
                .buf
                .get(self.pos)
                .ok_or_else(|| "truncated basemap".to_string())?;
            self.pos += 1;
            let bits = u64::from(byte & 0x7f);
            out |= bits << shift;
            if byte & 0x80 == 0 {
                return Ok(out);
            }
            shift += 7;
        }
    }

    fn string(&mut self) -> Result<String, String> {
        let len = usize::try_from(self.varint()?).map_err(|_| "string overflow".to_string())?;
        if len > self.remaining() {
            return Err("truncated basemap".into());
        }
        let start = self.pos;
        self.pos += len;
        std::str::from_utf8(&self.buf[start..self.pos])
            .map(str::to_owned)
            .map_err(|_| "bad utf-8 in basemap".into())
    }

    fn ring(&mut self) -> Result<Ring, String> {
        let count = usize::try_from(self.varint()?).map_err(|_| "ring overflow".to_string())?;
        let mut out = Vec::with_capacity(count.min(self.remaining()));
        let (mut prev_x, mut prev_y) = (0i64, 0i64);
        for _ in 0..count {
            let dx = unzigzag(self.varint()?);
            let dy = unzigzag(self.varint()?);
            prev_x += dx;
            prev_y += dy;
            out.push([prev_x as i32, prev_y as i32]);
        }
        Ok(out)
    }

    fn layer(&mut self) -> Result<Vec<Ring>, String> {
        let n = usize::try_from(self.varint()?).map_err(|_| "layer overflow".to_string())?;
        let mut rings = Vec::with_capacity(n.min(self.remaining()));
        for _ in 0..n {
            rings.push(self.ring()?);
        }
        Ok(rings)
    }

    fn towns(&mut self, ring_count: usize) -> Result<(Vec<String>, Vec<u32>), String> {
        let town_count =
            usize::try_from(self.varint()?).map_err(|_| "town overflow".to_string())?;
        let mut names = Vec::with_capacity(town_count.min(self.remaining()));
        for _ in 0..town_count {
            let _code = self.string()?;
            names.push(self.string()?);
        }
        let n = usize::try_from(self.varint()?).map_err(|_| "index overflow".to_string())?;
        if n != ring_count {
            return Err("town ring count mismatch".into());
        }
        let mut of_ring = Vec::with_capacity(n.min(self.remaining()));
        for _ in 0..n {
            let idx = self.varint()?;
            of_ring.push(u32::try_from(idx).map_err(|_| "town index overflow".to_string())?);
        }
        Ok((names, of_ring))
    }
}

fn unzigzag(v: u64) -> i64 {
    ((v >> 1) as i64) ^ -((v & 1) as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_basemap_decodes_and_geocodes_taiwan() {
        let map = Basemap::embedded().expect("embedded basemap decodes");
        assert!(!map.land.is_empty());
        assert!(!map.counties.is_empty());
        assert!(!map.towns.is_empty());
        // Hualien Shoufeng (2024-04-03 M7.2 region)
        let place = map.describe_taiwan_place(121.56, 23.85).unwrap();
        assert!(place.contains("花蓮"), "unexpected place: {place}");
        // Offshore east of Hualien
        let offshore = map.describe_taiwan_place(122.05, 23.95).unwrap();
        assert!(
            offshore.contains("海"),
            "expected offshore label: {offshore}"
        );
        // Global land layer covers Japan / Hachijojima as well as East Asia.
        let (hj_x, hj_y) = lonlat_to_world(139.81, 33.11);
        let has_japan = map.land.iter().any(|ring| {
            ring.iter().any(|p| {
                (f64::from(p[0]) - hj_x).abs() < 800.0 && (f64::from(p[1]) - hj_y).abs() < 800.0
            })
        });
        assert!(
            has_japan,
            "embedded basemap should include Hachijojima / Japan"
        );
    }
}
