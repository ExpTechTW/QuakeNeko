//! The fields of a run on a map: which value a pixel shows, the picture of it,
//! and its contour lines.

use rayon::prelude::*;
use tiny_skia::{Color, Pixmap, PremultipliedColorU8};

use super::input::TsunamiGridInput;
use super::view::{Bounds, View, near};

/// The part of one grid that a map needs, thinned to about a cell a pixel.
struct Layer {
    /// Outer edge in the west and south, degrees.
    west: f64,
    south: f64,
    dlon: f64,
    dlat: f64,
    nx: usize,
    ny: usize,
    /// South to north; `NAN` where there is no value.
    data: Vec<f32>,
}

/// Values of one field over a map, from the finest grid that has one.
pub(super) struct Raster {
    /// The finest first.
    layers: Vec<Layer>,
}

/// The cells whose value counts.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Where {
    Sea,
    /// Land that got wet.
    Land,
    Everywhere,
}

/// How cells that share a pixel become one.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Thin {
    /// The value farthest from 0: a narrow crest stays.
    Strongest,
    /// The smallest: arrivals.
    Earliest,
}

pub(super) fn bounds(g: &TsunamiGridInput<'_>) -> Bounds {
    Bounds {
        west: g.west,
        east: g.east,
        south: g.south,
        north: g.north,
    }
}

/// How far a field reaches under the land of the basemap, pixels: its coast and
/// that of the bathymetry are not the same.
const UNDER_LAND_PX: f64 = 7.0;

impl Raster {
    /// `pick` gives the field of a grid.
    pub fn new<'a>(
        grids: &[TsunamiGridInput<'a>],
        pick: impl Fn(&TsunamiGridInput<'a>) -> &'a [f32],
        view: &View,
        thin: Thin,
        place: Where,
    ) -> Self {
        let mut order: Vec<&TsunamiGridInput<'a>> = grids.iter().collect();
        order.sort_by_key(|g| std::cmp::Reverse(g.cells_per_degree));
        let layers = order
            .into_iter()
            .filter_map(|g| Layer::new(g, pick(g), view, thin, place))
            .collect();
        Self { layers }
    }

    /// The value at a place, bilinear between the cells that have one; `NAN`
    /// where there is none.
    pub fn at(&self, lon: f64, lat: f64) -> f32 {
        self.layers
            .iter()
            .map(|l| l.at(lon, lat))
            .find(|v| v.is_finite())
            .unwrap_or(f32::NAN)
    }

    /// The picture of the field: `colour` turns a value into a colour.
    pub fn paint(
        &self,
        view: &View,
        colour: impl Fn(f32) -> Option<Color> + Sync,
    ) -> Option<Pixmap> {
        let mut image = Pixmap::new(view.w as u32, view.h as u32)?;
        let w = image.width() as usize;
        let lons: Vec<f64> = (0..w).map(|i| view.lonlat(i as f32 + 0.5, 0.0).0).collect();
        image
            .pixels_mut()
            .par_chunks_mut(w)
            .enumerate()
            .for_each(|(j, row)| {
                let lat = view.lonlat(0.0, j as f32 + 0.5).1;
                for (px, &lon) in row.iter_mut().zip(&lons) {
                    let v = self.at(lon, lat);
                    if let Some(c) = v.is_finite().then(|| colour(v)).flatten() {
                        *px = premultiplied(c);
                    }
                }
            });
        Some(image)
    }

    /// Values on a net of points `gap` pixels apart, smoothed `rounds` times.
    pub fn net(&self, view: &View, gap: f32, rounds: usize) -> Net {
        let nx = (view.w / gap).ceil() as usize + 1;
        let ny = (view.h / gap).ceil() as usize + 1;
        let data = (0..ny)
            .into_par_iter()
            .flat_map_iter(|j| (0..nx).map(move |i| (i, j)))
            .map(|(i, j)| {
                let (lon, lat) = view.lonlat(i as f32 * gap, j as f32 * gap);
                self.at(lon, lat)
            })
            .collect();
        let mut net = Net { gap, nx, ny, data };
        for _ in 0..rounds {
            net.smooth();
        }
        net
    }
}

fn premultiplied(c: Color) -> PremultipliedColorU8 {
    c.premultiply().to_color_u8()
}

impl Layer {
    fn new(
        g: &TsunamiGridInput<'_>,
        field: &[f32],
        view: &View,
        thin: Thin,
        place: Where,
    ) -> Option<Self> {
        if g.nx == 0 || g.ny == 0 || field.len() != g.nx * g.ny || g.depth.len() != field.len() {
            return None;
        }
        let dlon = (g.east - g.west) / g.nx as f64;
        let dlat = (g.north - g.south) / g.ny as f64;
        let area = view.bounds();
        // The part of the grid in sight, in cells; a map of the whole globe sees
        // all columns.
        let west = g.west + 360.0 * ((area.middle() - (g.west + g.east) * 0.5) / 360.0).round();
        let clip = |v: f64, n: usize| v.clamp(0.0, n as f64) as usize;
        let i0 = clip(((area.west - west) / dlon).floor() - 3.0, g.nx);
        let i1 = clip(((area.east - west) / dlon).ceil() + 3.0, g.nx);
        let j0 = clip(((area.south - g.south) / dlat).floor() - 3.0, g.ny);
        let j1 = clip(((area.north - g.south) / dlat).ceil() + 3.0, g.ny);
        if i0 >= i1 || j0 >= j1 {
            return None;
        }
        let every = ((1.0 / (dlon * view.px_per_degree())).round() as usize).max(1);
        let (nx, ny) = ((i1 - i0).div_ceil(every), (j1 - j0).div_ceil(every));
        let better = |a: f32, b: f32| match thin {
            Thin::Strongest => a.abs() > b.abs(),
            Thin::Earliest => a < b,
        };
        let counts = |sea: bool| match place {
            Where::Sea => sea,
            Where::Land => !sea,
            Where::Everywhere => true,
        };
        let mut wet = vec![false; nx * ny];
        let mut data = vec![f32::NAN; nx * ny];
        data.par_chunks_mut(nx)
            .zip(wet.par_chunks_mut(nx))
            .enumerate()
            .for_each(|(j, (row, wet))| {
                for (i, out) in row.iter_mut().enumerate() {
                    for jj in j0 + j * every..(j0 + (j + 1) * every).min(j1) {
                        for ii in i0 + i * every..(i0 + (i + 1) * every).min(i1) {
                            let k = jj * g.nx + ii;
                            let sea = g.depth[k] > 0.0;
                            wet[i] |= sea;
                            let v = field[k];
                            if v.is_finite() && counts(sea) && (out.is_nan() || better(v, *out)) {
                                *out = v;
                            }
                        }
                    }
                }
            });
        let mut layer = Self {
            west: west + i0 as f64 * dlon,
            south: g.south + j0 as f64 * dlat,
            dlon: dlon * every as f64,
            dlat: dlat * every as f64,
            nx,
            ny,
            data,
        };
        if place == Where::Sea {
            let cell_px = layer.dlon * view.px_per_degree();
            let rounds = (UNDER_LAND_PX / cell_px).ceil().clamp(1.0, 12.0) as usize;
            for _ in 0..rounds {
                layer.spread(&wet);
            }
        }
        Some(layer)
    }

    /// Gives the cells of land beside the sea the mean of their neighbours.
    fn spread(&mut self, wet: &[bool]) {
        let old = self.data.clone();
        let (nx, ny) = (self.nx, self.ny);
        self.data
            .par_chunks_mut(nx)
            .enumerate()
            .for_each(|(j, row)| {
                for (i, out) in row.iter_mut().enumerate() {
                    if out.is_finite() || wet[j * nx + i] {
                        continue;
                    }
                    let (mut sum, mut n) = (0.0, 0);
                    for jj in j.saturating_sub(1)..(j + 2).min(ny) {
                        for ii in i.saturating_sub(1)..(i + 2).min(nx) {
                            let v = old[jj * nx + ii];
                            if v.is_finite() {
                                sum += v;
                                n += 1;
                            }
                        }
                    }
                    if n > 0 {
                        *out = sum / n as f32;
                    }
                }
            });
    }

    fn at(&self, lon: f64, lat: f64) -> f32 {
        let middle = self.west + self.nx as f64 * self.dlon * 0.5;
        let x = (near(lon, middle) - self.west) / self.dlon;
        let y = (lat - self.south) / self.dlat;
        if !(x >= 0.0 && y >= 0.0 && x < self.nx as f64 && y < self.ny as f64) {
            return f32::NAN;
        }
        // The cell that holds the place says whether there is a value.
        if self.data[y as usize * self.nx + x as usize].is_nan() {
            return f32::NAN;
        }
        let split = |v: f64, n: usize| {
            let v = (v - 0.5).clamp(0.0, (n - 1) as f64);
            let k = v as usize;
            (k, (k + 1).min(n - 1), (v - k as f64) as f32)
        };
        let ((i0, i1, fx), (j0, j1, fy)) = (split(x, self.nx), split(y, self.ny));
        let (mut sum, mut weight) = (0.0, 0.0);
        for (j, wy) in [(j0, 1.0 - fy), (j1, fy)] {
            for (i, wx) in [(i0, 1.0 - fx), (i1, fx)] {
                let v = self.data[j * self.nx + i];
                if v.is_finite() {
                    sum += v * wx * wy;
                    weight += wx * wy;
                }
            }
        }
        if weight > 0.0 { sum / weight } else { f32::NAN }
    }
}

// =============================================================================
// Contour lines
// =============================================================================

/// Values at the crossings of a square net in pixels.
pub(super) struct Net {
    pub gap: f32,
    pub nx: usize,
    pub ny: usize,
    pub data: Vec<f32>,
}

/// A contour line in pixels; a closed one ends where it begins.
pub(super) type Line = Vec<(f32, f32)>;

impl Net {
    /// Mean of a point and its neighbours, the point twice.
    fn smooth(&mut self) {
        let old = self.data.clone();
        for j in 0..self.ny {
            for i in 0..self.nx {
                let k = j * self.nx + i;
                if old[k].is_nan() {
                    continue;
                }
                let (mut sum, mut n) = (2.0 * old[k], 2.0);
                for (di, dj) in [(-1i64, 0i64), (1, 0), (0, -1), (0, 1)] {
                    let (ii, jj) = (i as i64 + di, j as i64 + dj);
                    if ii < 0 || jj < 0 || ii >= self.nx as i64 || jj >= self.ny as i64 {
                        continue;
                    }
                    let v = old[jj as usize * self.nx + ii as usize];
                    if v.is_finite() {
                        sum += v;
                        n += 1.0;
                    }
                }
                self.data[k] = sum / n;
            }
        }
    }

    /// The lines on which the net has the value `level` (marching squares). A
    /// square with a missing corner has no line.
    pub fn contour(&self, level: f32) -> Vec<Line> {
        const NONE: u32 = u32::MAX;
        let (nx, ny) = (self.nx, self.ny);
        if nx < 2 || ny < 2 {
            return Vec::new();
        }
        // Edges by number: first the horizontal ones, then the vertical ones.
        let across = |i: usize, j: usize| j * nx + i;
        let down = |i: usize, j: usize| nx * ny + j * nx + i;
        let mut links = vec![[NONE; 2]; 2 * nx * ny];
        let mut used = Vec::new();
        let mut link = |a: usize, b: usize| {
            for (from, to) in [(a, b), (b, a)] {
                let slot = usize::from(links[from][0] != NONE);
                if slot == 0 {
                    used.push(from);
                }
                links[from][slot] = to as u32;
            }
        };
        for j in 0..ny - 1 {
            for i in 0..nx - 1 {
                let v = [
                    self.data[across(i, j)],
                    self.data[across(i + 1, j)],
                    self.data[across(i + 1, j + 1)],
                    self.data[across(i, j + 1)],
                ];
                if v.iter().any(|v| !v.is_finite()) {
                    continue;
                }
                let above = v.map(|v| v >= level);
                let edges = [across(i, j), down(i + 1, j), across(i, j + 1), down(i, j)];
                let cut: Vec<usize> = (0..4)
                    .filter(|&k| above[k] != above[(k + 1) % 4])
                    .map(|k| edges[k])
                    .collect();
                match cut[..] {
                    [a, b] => link(a, b),
                    // A saddle: the mean decides which corners hang together.
                    [a, b, c, d] => {
                        if (v.iter().sum::<f32>() * 0.25 >= level) == above[0] {
                            link(a, b);
                            link(c, d);
                        } else {
                            link(a, d);
                            link(b, c);
                        }
                    }
                    _ => {}
                }
            }
        }
        let point = |edge: usize| {
            let (e, vertical) = (edge % (nx * ny), edge >= nx * ny);
            let (i, j) = (e % nx, e / nx);
            let (a, b) = (
                self.data[e],
                self.data[if vertical { e + nx } else { e + 1 }],
            );
            let f = ((level - a) / (b - a)).clamp(0.0, 1.0);
            let (x, y) = (i as f32 * self.gap, j as f32 * self.gap);
            if vertical {
                (x, y + f * self.gap)
            } else {
                (x + f * self.gap, y)
            }
        };
        let mut done = vec![false; links.len()];
        let mut lines = Vec::new();
        // Open lines from their ends first, then the closed ones.
        for ends in [true, false] {
            for &start in &used {
                if done[start] || (ends && links[start][1] != NONE) {
                    continue;
                }
                let mut line = vec![point(start)];
                done[start] = true;
                let mut at = start;
                while let Some(&next) = links[at].iter().find(|&&n| n != NONE && !done[n as usize])
                {
                    at = next as usize;
                    done[at] = true;
                    line.push(point(at));
                }
                if links[at].contains(&(start as u32)) && line.len() > 2 {
                    line.push(line[0]);
                }
                lines.push(line);
            }
        }
        lines
    }
}

pub(super) fn length(line: &[(f32, f32)]) -> f32 {
    line.windows(2)
        .map(|w| (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1))
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn net(f: impl Fn(f32, f32) -> f32) -> Net {
        let (nx, ny, gap) = (61, 51, 4.0);
        Net {
            gap,
            nx,
            ny,
            data: (0..nx * ny)
                .map(|k| f((k % nx) as f32 * gap, (k / nx) as f32 * gap))
                .collect(),
        }
    }

    /// A cone has circles for contour lines.
    #[test]
    fn the_contour_of_a_cone_is_a_circle() {
        let n = net(|x, y| (x - 120.0).hypot(y - 100.0));
        for r in [20.0, 60.0, 90.0] {
            let lines = n.contour(r);
            assert_eq!(lines.len(), 1, "one line for {r}");
            let line = &lines[0];
            assert_eq!(line.first(), line.last(), "it is closed");
            for p in line {
                let d = (p.0 - 120.0).hypot(p.1 - 100.0);
                assert!((d - r).abs() < 0.15, "{d} is not {r}");
            }
            let round = length(line) / (std::f32::consts::TAU * r);
            assert!((round - 1.0).abs() < 0.01, "{round}");
        }
        assert!(n.contour(500.0).is_empty());
    }

    #[test]
    fn the_contour_of_a_plane_crosses_the_net_once() {
        let n = net(|x, _| x);
        let lines = n.contour(101.0);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].len(), 51);
        assert!(lines[0].iter().all(|p| (p.0 - 101.0).abs() < 1e-3));
    }

    /// No line where a value is missing, and the rest of the line stays.
    #[test]
    fn a_hole_breaks_a_line() {
        let n = net(|x, y| {
            if (80.0..=120.0).contains(&y) {
                f32::NAN
            } else {
                x
            }
        });
        let lines = n.contour(101.0);
        assert_eq!(lines.len(), 2);
        assert!(lines.iter().flatten().all(|p| p.1 <= 80.0 || p.1 >= 120.0));
    }

    fn grid<'a>(depth: &'a [f32], field: &'a [f32], per_degree: u32) -> TsunamiGridInput<'a> {
        let n = (depth.len() as f64).sqrt() as usize;
        let size = n as f64 / f64::from(per_degree);
        TsunamiGridInput {
            west: 175.0,
            east: 175.0 + size,
            south: -5.0,
            north: -5.0 + size,
            nx: n,
            ny: n,
            cells_per_degree: per_degree,
            parent: None,
            depth_source: "",
            depth_source_per_degree: per_degree,
            depth_wanted_per_degree: per_degree,
            depth_problem: "",
            depth,
            uplift: field,
            initial: field,
            max_eta: field,
            arrival_s: field,
            max_speed: field,
        }
    }

    /// Bilinear values are exact for a plane, also across the date line, thinned
    /// or not, and there is none on land away from the coast.
    #[test]
    fn a_raster_shows_the_field_and_no_land() {
        let n = 100;
        let lon = |k: usize| 175.0 + ((k % n) as f64 + 0.5) * 0.1;
        let lat = |k: usize| -5.0 + ((k / n) as f64 + 0.5) * 0.1;
        let field: Vec<f32> = (0..n * n)
            .map(|k| (2.0 * (lon(k) - 175.0) + lat(k) + 10.0) as f32)
            .collect();
        let depth: Vec<f32> = (0..n * n)
            .map(|k| if lon(k) > 183.0 { -5.0 } else { 100.0 })
            .collect();
        let g = grid(&depth, &field, 10);
        for (size, tolerance) in [(800.0, 1e-3), (40.0, 0.8)] {
            let view = View::fit(&bounds(&g), size, size, 0.0);
            let r = Raster::new(&[g], |g| g.max_eta, &view, Thin::Strongest, Where::Sea);
            for (x, y) in [(176.3, 0.0), (180.02, 1.7), (-178.4, -3.3)] {
                let want = 2.0 * (near(x, 180.0) - 175.0) + y + 10.0;
                let got = f64::from(r.at(x, y));
                assert!((got - want).abs() < tolerance, "{got} {want}");
            }
            // Farther inland than the field reaches under the land.
            assert!(r.at(-175.05, 0.0).is_nan(), "land");
            assert!(r.at(170.0, 0.0).is_nan(), "outside");
            // The flooded land is the other half.
            let f = Raster::new(&[g], |g| g.max_eta, &view, Thin::Strongest, Where::Land);
            assert!(f.at(-175.5, 0.0).is_finite() && f.at(178.0, 0.0).is_nan());
        }
    }

    /// The finest grid wins where it has a value.
    #[test]
    fn nested_grids_lie_on_top() {
        let (sea, one, two) = (vec![10.0; 400], vec![1.0; 400], vec![2.0; 400]);
        let outer = grid(&sea, &one, 2);
        let inner = grid(&sea, &two, 10);
        let view = View::fit(&bounds(&outer), 500.0, 500.0, 0.0);
        let r = Raster::new(
            &[outer, inner],
            |g| g.max_eta,
            &view,
            Thin::Strongest,
            Where::Sea,
        );
        assert_eq!(r.at(176.0, -4.0), 2.0);
        assert_eq!(r.at(178.0, -4.0), 1.0);
    }
}
