//! Geometry of the subducting plates (Slab2, Hayes et al., 2018).

use std::path::Path;

use crate::Error;
use crate::grid::EARTH_RADIUS_M;
use crate::world::{Cursor, read_gzip};

/// The plate interface below a place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SlabPoint {
    /// Three-letter code of the slab, such as `kur`.
    pub slab: [u8; 3],
    pub depth_km: f64,
    /// Degrees clockwise from north, the slab dips to the right.
    pub strike: f64,
    pub dip: f64,
}

/// Depth, strike and dip of one slab at the nodes of a regular grid.
#[derive(Clone, Debug)]
struct Slab {
    code: [u8; 3],
    nodes_per_degree: f64,
    west: f64,
    south: f64,
    nx: usize,
    ny: usize,
    /// Depth in km, strike and dip in degrees; `NAN` where there is no slab.
    nodes: Vec<[f32; 3]>,
}

/// All slabs.
#[derive(Clone, Debug, Default)]
pub struct Slabs {
    slabs: Vec<Slab>,
}

impl Slabs {
    /// Reads the pack that `tool/data/tsunami/slab.py` writes. `None` when there
    /// is no such file.
    pub fn read(path: &Path) -> Result<Option<Self>, Error> {
        let Some(bytes) = read_gzip(path)? else {
            return Ok(None);
        };
        Self::parse(&bytes)
            .map(Some)
            .ok_or_else(|| Error::Bathymetry(format!("{}: not a slab pack", path.display())))
    }

    fn parse(bytes: &[u8]) -> Option<Self> {
        let mut at = Cursor(bytes);
        if at.take(4)? != b"QNSL" || at.u16()? != 1 {
            return None;
        }
        let per_degree = f64::from(at.u16()?);
        let steps = [at.u16()?, at.u16()?, at.u16()?].map(f64::from);
        let count = at.u16()?;
        let mut slabs = Vec::new();
        for _ in 0..count {
            let code = at.take(4)?;
            let west = f64::from(at.i32()?) / per_degree;
            let south = f64::from(at.i32()?) / per_degree;
            let (nx, ny) = (usize::from(at.u16()?), usize::from(at.u16()?));
            let bits = at.take((nx * ny).div_ceil(8))?;
            let valid: Vec<usize> = (0..nx * ny)
                .filter(|n| bits[n / 8] & (128 >> (n % 8)) != 0)
                .collect();
            let mut nodes = vec![[f32::NAN; 3]; nx * ny];
            for (k, step) in steps.iter().enumerate() {
                let low = at.take(valid.len())?;
                let high = at.take(valid.len())?;
                let mut level = 0;
                for ((&n, &l), &h) in valid.iter().zip(low).zip(high) {
                    let folded = i32::from(u16::from_le_bytes([l, h]));
                    level += (folded >> 1) ^ -(folded & 1);
                    nodes[n][k] = (f64::from(level) / step) as f32;
                }
            }
            slabs.push(Slab {
                code: [code[0], code[1], code[2]],
                nodes_per_degree: per_degree,
                west,
                south,
                nx,
                ny,
                nodes,
            });
        }
        at.0.is_empty().then_some(Self { slabs })
    }

    /// Adds a slab whose (depth in km, strike, dip) at (longitude, latitude) is a
    /// formula, with nodes every 0.1° over west, east, south, north; for tests.
    pub fn with(
        mut self,
        code: &str,
        [west, east, south, north]: [f64; 4],
        surface: impl Fn(f64, f64) -> Option<(f64, f64, f64)>,
    ) -> Self {
        let nodes = |from: f64, to: f64| ((to - from) * 10.0).round() as usize + 1;
        let (nx, ny) = (nodes(west, east), nodes(south, north));
        let mut name = [b' '; 3];
        name.iter_mut().zip(code.bytes()).for_each(|(n, c)| *n = c);
        self.slabs.push(Slab {
            code: name,
            nodes_per_degree: 10.0,
            west,
            south,
            nx,
            ny,
            nodes: (0..nx * ny)
                .map(|n| {
                    let x = west + (n % nx) as f64 / 10.0;
                    let y = south + (n / nx) as f64 / 10.0;
                    surface(x, y).map_or([f32::NAN; 3], |(d, s, dip)| {
                        [d as f32, s as f32, dip as f32]
                    })
                })
                .collect(),
        });
        self
    }

    pub fn is_empty(&self) -> bool {
        self.slabs.is_empty()
    }

    /// Every slab below a place, the shallowest first.
    pub fn all(&self, lat: f64, lon: f64) -> Vec<SlabPoint> {
        let mut found: Vec<_> = self.slabs.iter().filter_map(|s| s.at(lat, lon)).collect();
        found.sort_by(|a, b| a.depth_km.total_cmp(&b.depth_km));
        found
    }

    /// The slab below a place. Where slabs lie above each other it is the
    /// shallowest: the one whose earthquakes move the sea floor most.
    pub fn at(&self, lat: f64, lon: f64) -> Option<SlabPoint> {
        self.all(lat, lon).into_iter().next()
    }

    /// The slab at a place, or its nearest node within `max_km`, with the distance
    /// to it in km: a hypocentre on the sea side of the trench has no slab below.
    pub fn nearest(&self, lat: f64, lon: f64, max_km: f64) -> Option<(SlabPoint, f64)> {
        if let Some(point) = self.at(lat, lon) {
            return Some((point, 0.0));
        }
        self.slabs
            .iter()
            .filter_map(|s| s.nearest(lat, lon, max_km))
            .min_by(|a, b| a.1.total_cmp(&b.1))
    }
}

impl Slab {
    /// Column and row of a place, in nodes.
    fn place(&self, lat: f64, lon: f64) -> (f64, f64) {
        let middle = self.west + (self.nx - 1) as f64 / self.nodes_per_degree / 2.0;
        let lon = lon + 360.0 * ((middle - lon) / 360.0).round();
        (
            (lon - self.west) * self.nodes_per_degree,
            (lat - self.south) * self.nodes_per_degree,
        )
    }

    fn point(&self, [depth, strike, dip]: [f64; 3]) -> SlabPoint {
        SlabPoint {
            slab: self.code,
            depth_km: depth,
            strike: strike.rem_euclid(360.0),
            dip,
        }
    }

    /// Bilinear between the nodes around the place that have a slab; none when
    /// the nearest of them has not.
    fn at(&self, lat: f64, lon: f64) -> Option<SlabPoint> {
        let (x, y) = self.place(lat, lon);
        let inside = |v: f64, n: usize| v >= -0.5 && v <= n as f64 - 0.5;
        if !inside(x, self.nx) || !inside(y, self.ny) {
            return None;
        }
        let node = |i: f64, j: f64| {
            let i = i.clamp(0.0, (self.nx - 1) as f64) as usize;
            let j = j.clamp(0.0, (self.ny - 1) as f64) as usize;
            self.nodes[j * self.nx + i].map(f64::from)
        };
        let near = node(x.round(), y.round());
        if near[0].is_nan() {
            return None;
        }
        let (i, j) = (x.floor(), y.floor());
        let (fx, fy) = (x - i, y - j);
        let (mut sum, mut weights) = ([0.0; 3], 0.0);
        for (di, dj, w) in [
            (0.0, 0.0, (1.0 - fx) * (1.0 - fy)),
            (1.0, 0.0, fx * (1.0 - fy)),
            (0.0, 1.0, (1.0 - fx) * fy),
            (1.0, 1.0, fx * fy),
        ] {
            let [depth, strike, dip] = node(i + di, j + dj);
            if !depth.is_nan() {
                // The strike as the turn from that of the nearest node.
                let turn = (strike - near[1] + 180.0).rem_euclid(360.0) - 180.0;
                for (s, v) in sum.iter_mut().zip([depth, turn, dip]) {
                    *s += w * v;
                }
                weights += w;
            }
        }
        let [depth, turn, dip] = sum.map(|s| s / weights);
        Some(self.point([depth, near[1] + turn, dip]))
    }

    fn nearest(&self, lat: f64, lon: f64, max_km: f64) -> Option<(SlabPoint, f64)> {
        let km = EARTH_RADIUS_M.to_radians() / 1000.0 / self.nodes_per_degree;
        let (x, y) = self.place(lat, lon);
        let rows = max_km / km;
        let narrow = (lat.abs() + max_km / 111.0).min(89.0).to_radians().cos();
        let columns = rows / narrow;
        let range = |v: f64, r: f64, n: usize| {
            let from = (v - r).ceil().max(0.0) as usize;
            let to = (v + r).floor().min((n - 1) as f64);
            from..(to + 1.0).max(0.0) as usize
        };
        let mut best: Option<(usize, f64)> = None;
        for j in range(y, rows, self.ny) {
            for i in range(x, columns, self.nx) {
                let n = j * self.nx + i;
                if self.nodes[n][0].is_nan() {
                    continue;
                }
                let node_lat = self.south + j as f64 / self.nodes_per_degree;
                let node_lon = self.west + i as f64 / self.nodes_per_degree;
                let d = qn_core::geo::distance_km(lat, lon, node_lat, node_lon);
                if d <= max_km && best.is_none_or(|b| d < b.1) {
                    best = Some((n, d));
                }
            }
        }
        best.map(|(n, d)| (self.point(self.nodes[n].map(f64::from)), d))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slab2() -> Slabs {
        Slabs::read(&crate::pack::tests::folder().join("slab2.bin.gz"))
            .unwrap()
            .unwrap()
    }

    /// Values of the grids of Slab2 themselves, read with netCDF4.
    #[test]
    fn slab2_is_read_as_published() {
        let slabs = slab2();
        assert_eq!(slabs.slabs.len(), 27);
        let nodes = include_str!("../tests/fixtures/slab2_nodes.tsv");
        for line in nodes.lines().filter(|l| !l.starts_with('#')) {
            let v: Vec<&str> = line.split('\t').collect();
            let number = |k: usize| v[k].parse::<f64>().unwrap();
            let (lat, lon) = (number(0), number(1));
            let (depth, strike, dip) = (number(3), number(4), number(5));
            let p = slabs
                .all(lat, lon)
                .into_iter()
                .find(|p| p.slab == v[2].as_bytes())
                .unwrap();
            assert!((p.depth_km - depth).abs() <= 0.051, "{lat} {lon} {p:?}");
            assert!((p.dip - dip).abs() <= 0.11, "{lat} {lon} {p:?}");
            let turn = (p.strike - strike + 180.0).rem_euclid(360.0) - 180.0;
            assert!(turn.abs() <= 0.51, "{lat} {lon} {p:?}");
        }
    }

    #[test]
    fn a_plane_slab_is_exact_between_the_nodes_and_strike_turns_the_short_way() {
        let slabs = Slabs::default().with("tst", [178.0, 182.0, -2.0, 2.0], |x, y| {
            Some((
                20.0 + 10.0 * (x - 178.0),
                (358.0 + 2.0 * (y + 2.0)) % 360.0,
                15.0,
            ))
        });
        let p = slabs.at(0.234, -179.366).unwrap();
        assert!((p.depth_km - (20.0 + 10.0 * 2.634)).abs() < 1e-4, "{p:?}");
        assert!(
            (p.strike - (358.0 + 2.0 * 2.234 - 360.0)).abs() < 1e-3,
            "{p:?}"
        );
        // Across north: between the nodes at 358° + 1.9° and 0°.
        let p = slabs.at(-1.02, 179.0).unwrap();
        assert!((p.strike - 359.96).abs() < 1e-3, "{p:?}");
        assert!(slabs.at(3.0, 180.0).is_none());
    }

    #[test]
    fn the_shallowest_of_several_slabs_counts() {
        let area = [140.0, 142.0, 34.0, 36.0];
        let slabs = Slabs::default()
            .with("pac", area, |_, _| Some((70.0, 200.0, 30.0)))
            .with("phs", area, |x, _| {
                (x < 141.05).then_some((25.0, 300.0, 10.0))
            });
        assert_eq!(slabs.at(35.0, 140.5).unwrap().slab, *b"phs");
        assert_eq!(slabs.at(35.0, 141.5).unwrap().slab, *b"pac");
        assert_eq!(slabs.all(35.0, 140.5).len(), 2);
    }

    #[test]
    fn beyond_the_edge_the_nearest_node_answers_within_reach() {
        let slabs = Slabs::default().with("tst", [140.0, 141.0, 30.0, 40.0], |x, _| {
            Some((10.0 + 50.0 * (141.0 - x), 180.0, 10.0))
        });
        let (p, km) = slabs.nearest(35.0, 141.5, 100.0).unwrap();
        let exact = 0.5 * 111.195 * 35f64.to_radians().cos();
        assert!((km - exact).abs() < 0.1, "{km} {exact}");
        assert_eq!(p.depth_km, 10.0);
        assert!(slabs.nearest(35.0, 141.5, 40.0).is_none());
        assert_eq!(slabs.nearest(35.0, 140.5, 40.0).unwrap().1, 0.0);
    }

    #[test]
    fn a_damaged_file_is_an_error_and_a_missing_one_is_none() {
        let dir = crate::testing::folder("slab");
        assert!(Slabs::read(&dir.join("none")).unwrap().is_none());
        std::fs::write(dir.join("bad"), b"no gzip").unwrap();
        assert!(Slabs::read(&dir.join("bad")).is_err());
        assert!(Slabs::parse(b"QNSL\x01\0").is_none());
    }
}
