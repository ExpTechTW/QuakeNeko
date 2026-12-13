//! Cutting tile geometry into triangles, once per tile on a worker: polygon
//! fills (earcut) and stroked lines (quads with miter/bevel joins). After this
//! a tile lives on the GPU and only the camera moves it.
//!
//! The fill and stroke code is TREM-Lite native's (`map/tessellate.rs`), kept
//! byte-for-byte compatible for the basemap (pinned by a parity test against
//! TREM-Lite's golden). Lines carry their extrusion direction, not their
//! width: the shader sets the width, so a zoom never retessellates.

use bytemuck::{Pod, Zeroable};

/// A fill vertex in tile coordinates.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
pub struct FillVertex {
    /// Tile x.
    pub x: i16,
    /// Tile y.
    pub y: i16,
    /// Basemap: the town code (0 elsewhere). Streets: the style-table index.
    pub code: u16,
    /// Padding.
    pub _pad: u16,
}

/// A basemap line vertex: a point and its extrusion direction (TREM-Lite's layout).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
pub struct LineVertex {
    /// Tile x.
    pub x: i16,
    /// Tile y.
    pub y: i16,
    /// Extrusion x at 1/64 (a miter is longer than 1).
    pub nx: i8,
    /// Extrusion y at 1/64.
    pub ny: i8,
    /// Which side of the line: −1 or 1.
    pub side: i8,
    /// Padding.
    pub _pad: i8,
}

/// A street line vertex: [`LineVertex`] plus its style and distance along the line.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct StyledLineVertex {
    /// Tile x.
    pub x: i16,
    /// Tile y.
    pub y: i16,
    /// Extrusion x at 1/64.
    pub nx: i8,
    /// Extrusion y at 1/64.
    pub ny: i8,
    /// Which side of the line: −1 or 1.
    pub side: i8,
    /// Padding.
    pub _pad: i8,
    /// Style-table index.
    pub style: u16,
    /// Padding.
    pub _pad2: u16,
    /// Distance from the start of the line, tile units (for dashes).
    pub along: f32,
}

/// Longest miter, in line half-widths, before a join is bevelled instead.
const MITER_LIMIT: f32 = 2.0;
/// Fixed-point scale of the extrusion vectors.
pub const NORMAL_SCALE: f32 = 64.0;

/// An index range of one layer within a mesh's index buffer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Span {
    /// First index.
    pub start: u32,
    /// Index count.
    pub count: u32,
}

impl Span {
    /// The span from `start` to the current end of `indices`.
    pub fn since(start: usize, indices: &[u32]) -> Self {
        Self {
            start: start as u32,
            count: (indices.len() - start) as u32,
        }
    }

    /// Whether nothing is in it.
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }
}

/// The signed area (×2) of a ring; in MVT's y-down space an exterior ring is positive.
pub fn ring_area(ring: &[(i16, i16)]) -> f64 {
    let mut sum = 0.0;
    for w in ring.windows(2) {
        sum += f64::from(w[0].0) * f64::from(w[1].1) - f64::from(w[1].0) * f64::from(w[0].1);
    }
    sum
}

/// One polygon: an exterior ring and the holes that follow it.
fn fill_polygon(
    rings: &[&Vec<(i16, i16)>],
    code: u16,
    vertices: &mut Vec<FillVertex>,
    indices: &mut Vec<u32>,
) {
    let mut flat: Vec<f64> = Vec::new();
    let mut holes: Vec<usize> = Vec::new();
    let base = vertices.len() as u32;
    for (n, ring) in rings.iter().enumerate() {
        if n > 0 {
            holes.push(flat.len() / 2);
        }
        // The ring closes on its first point; earcut wants it once.
        let open = ring
            .split_last()
            .filter(|(last, rest)| rest.first() == Some(last))
            .map_or(ring.as_slice(), |(_, rest)| rest);
        for &(x, y) in open {
            flat.push(f64::from(x));
            flat.push(f64::from(y));
            vertices.push(FillVertex {
                x,
                y,
                code,
                _pad: 0,
            });
        }
    }
    match earcutr::earcut(&flat, &holes, 2) {
        Ok(triangles) => indices.extend(triangles.into_iter().map(|i| base + i as u32)),
        Err(e) => log::debug!("tile polygon could not be triangulated: {e:?}"),
    }
}

/// Fills a polygon feature's rings (MVT 2.1: each exterior ring followed by its holes).
pub fn fill_rings(
    parts: &[Vec<(i16, i16)>],
    code: u16,
    vertices: &mut Vec<FillVertex>,
    indices: &mut Vec<u32>,
) {
    let mut rings: Vec<&Vec<(i16, i16)>> = Vec::new();
    for part in parts {
        if part.len() < 3 {
            continue;
        }
        if ring_area(part) > 0.0 && !rings.is_empty() {
            fill_polygon(&rings, code, vertices, indices);
            rings.clear();
        }
        rings.push(part);
    }
    if !rings.is_empty() {
        fill_polygon(&rings, code, vertices, indices);
    }
}

/// Where stroked vertices go.
pub trait LineSink {
    /// Appends a vertex; returns its index.
    fn vertex(&mut self, x: i16, y: i16, n: (i8, i8), side: i8, along: f32) -> u32;
    /// The index buffer.
    fn indices(&mut self) -> &mut Vec<u32>;
    /// Rewrites the extrusion of vertex `index` (square caps).
    fn set_normal(&mut self, index: u32, n: (i8, i8));
}

/// A [`LineSink`] of basemap [`LineVertex`]es.
pub struct BaseLines<'a> {
    /// Vertices.
    pub vertices: &'a mut Vec<LineVertex>,
    /// Indices.
    pub indices: &'a mut Vec<u32>,
}

impl LineSink for BaseLines<'_> {
    fn vertex(&mut self, x: i16, y: i16, n: (i8, i8), side: i8, _along: f32) -> u32 {
        let at = self.vertices.len() as u32;
        self.vertices.push(LineVertex {
            x,
            y,
            nx: n.0,
            ny: n.1,
            side,
            _pad: 0,
        });
        at
    }

    fn indices(&mut self) -> &mut Vec<u32> {
        self.indices
    }

    fn set_normal(&mut self, index: u32, n: (i8, i8)) {
        if let Some(v) = self.vertices.get_mut(index as usize) {
            (v.nx, v.ny) = n;
        }
    }
}

/// A [`LineSink`] of [`StyledLineVertex`]es, all of one style.
pub struct StyledLines<'a> {
    /// Vertices.
    pub vertices: &'a mut Vec<StyledLineVertex>,
    /// Indices.
    pub indices: &'a mut Vec<u32>,
    /// The style every vertex gets.
    pub style: u16,
}

impl LineSink for StyledLines<'_> {
    fn vertex(&mut self, x: i16, y: i16, n: (i8, i8), side: i8, along: f32) -> u32 {
        let at = self.vertices.len() as u32;
        self.vertices.push(StyledLineVertex {
            x,
            y,
            nx: n.0,
            ny: n.1,
            side,
            _pad: 0,
            style: self.style,
            _pad2: 0,
            along,
        });
        at
    }

    fn indices(&mut self) -> &mut Vec<u32> {
        self.indices
    }

    fn set_normal(&mut self, index: u32, n: (i8, i8)) {
        if let Some(v) = self.vertices.get_mut(index as usize) {
            (v.nx, v.ny) = n;
        }
    }
}

/// How a line ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cap {
    /// Flat at the end point.
    Butt,
    /// Extended by half the width (stands in for MapLibre's round cap).
    Square,
}

/// Unit normal of a segment, pointing left of its direction in y-down space.
fn normal(a: (f32, f32), b: (f32, f32)) -> Option<(f32, f32)> {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len = dx.hypot(dy);
    if len < 1e-6 {
        return None;
    }
    Some((-dy / len, dx / len))
}

fn quantize(v: (f32, f32)) -> (i8, i8) {
    (
        (v.0 * NORMAL_SCALE).round().clamp(-127.0, 127.0) as i8,
        (v.1 * NORMAL_SCALE).round().clamp(-127.0, 127.0) as i8,
    )
}

fn push_pair(sink: &mut impl LineSink, x: i16, y: i16, n: (f32, f32), along: f32) -> u32 {
    let (nx, ny) = quantize(n);
    let at = sink.vertex(x, y, (nx, ny), 1, along);
    sink.vertex(x, y, (-nx, -ny), -1, along);
    at
}

/// A polyline extruded into a strip of quads, with miter joins up to the miter
/// limit and a bevel beyond it. Edges `skip_edge` accepts (a polygon's cut along
/// the tile border) are left out.
pub fn stroke(
    points: &[(i16, i16)],
    closed: bool,
    cap: Cap,
    skip_edge: impl Fn((i16, i16), (i16, i16)) -> bool,
    sink: &mut impl LineSink,
) {
    let mut run: Vec<(i16, i16)> = Vec::with_capacity(points.len());
    let mut any_skipped = false;
    for pair in points.windows(2) {
        if skip_edge(pair[0], pair[1]) {
            any_skipped = true;
            if run.len() >= 2 {
                stroke_run(&run, false, cap, sink);
            }
            run.clear();
            continue;
        }
        if run.is_empty() {
            run.push(pair[0]);
        }
        run.push(pair[1]);
    }
    if run.len() >= 2 {
        stroke_run(&run, closed && !any_skipped, cap, sink);
    }
}

fn stroke_run(points: &[(i16, i16)], closed: bool, cap: Cap, sink: &mut impl LineSink) {
    let pts: Vec<(f32, f32)> = points.iter().map(|&(x, y)| (x as f32, y as f32)).collect();
    let count = if closed && pts.first() == pts.last() {
        pts.len() - 1
    } else {
        pts.len()
    };
    if count < 2 {
        return;
    }
    let at = |i: isize| -> (f32, f32) {
        let n = count as isize;
        pts[i.rem_euclid(n) as usize]
    };
    let mut prev_end: Option<u32> = None;
    let mut first_start: Option<u32> = None;
    let mut along = 0.0f32;
    let segments = if closed { count } else { count - 1 };
    for s in 0..segments {
        let a_i = s as isize;
        let b_i = a_i + 1;
        let (a, b) = (at(a_i), at(b_i));
        let Some(n) = normal(a, b) else {
            continue;
        };
        let length = (b.0 - a.0).hypot(b.1 - a.1);
        // Join at a with the segment before it, at b with the one after.
        let prev = if closed || s > 0 {
            normal(at(a_i - 1), a)
        } else {
            None
        };
        let next = if closed || s + 1 < segments {
            normal(b, at(b_i + 1))
        } else {
            None
        };
        let (start_n, start_bevel) = join(prev, n);
        let (end_n, _) = join(Some(n), next.unwrap_or(n));
        let (ax, ay) = (a.0 as i16, a.1 as i16);
        let (bx, by) = (b.0 as i16, b.1 as i16);
        let start = push_pair(sink, ax, ay, start_n, along);
        let end = push_pair(sink, bx, by, end_n, along + length);
        sink.indices()
            .extend_from_slice(&[start, start + 1, end, end, start + 1, end + 1]);
        // A miter meets exactly; a bevel leaves a gap to close.
        if let (Some(pe), true) = (prev_end, start_bevel) {
            sink.indices()
                .extend_from_slice(&[pe, pe + 1, start, start, pe + 1, start + 1]);
        }
        if cap == Cap::Square && !closed {
            let t = ((b.0 - a.0) / length, (b.1 - a.1) / length);
            if first_start.is_none() {
                // Extend backwards from the first point.
                let c = push_pair(sink, ax, ay, (n.0 - t.0, n.1 - t.1), along);
                // push_pair negates the whole vector for the other side; fix it to −n − t.
                fix_cap_pair(sink, c, (-n.0 - t.0, -n.1 - t.1));
                sink.indices()
                    .extend_from_slice(&[c, c + 1, start, start, c + 1, start + 1]);
            }
            if s + 1 == segments {
                let c = push_pair(sink, bx, by, (n.0 + t.0, n.1 + t.1), along + length);
                fix_cap_pair(sink, c, (-n.0 + t.0, -n.1 + t.1));
                sink.indices()
                    .extend_from_slice(&[end, end + 1, c, c, end + 1, c + 1]);
            }
        }
        along += length;
        first_start.get_or_insert(start);
        prev_end = Some(end);
    }
    if let (true, Some(first), Some(last)) = (closed, first_start, prev_end) {
        sink.indices()
            .extend_from_slice(&[last, last + 1, first, first, last + 1, first + 1]);
    }
}

/// Square caps extend along the line on both sides, so the second vertex of a cap
/// pair is not the mirror of the first: rewrite it.
fn fix_cap_pair(sink: &mut impl LineSink, first: u32, other: (f32, f32)) {
    sink.set_normal(first + 1, quantize(other));
}

/// The extrusion where two segments meet. The second value says it is a bevel.
pub(crate) fn join(before: Option<(f32, f32)>, after: (f32, f32)) -> ((f32, f32), bool) {
    let Some(before) = before else {
        return (after, false);
    };
    let sum = (before.0 + after.0, before.1 + after.1);
    let len = sum.0.hypot(sum.1);
    if len < 1e-3 {
        return (after, true);
    }
    let unit = (sum.0 / len, sum.1 / len);
    // 1 / cos(half the turn) is how far the miter reaches.
    let cos = unit.0 * after.0 + unit.1 * after.1;
    let miter = if cos > 1e-3 { 1.0 / cos } else { f32::MAX };
    if miter > MITER_LIMIT {
        return (after, true);
    }
    ((unit.0 * miter, unit.1 * miter), false)
}

/// An edge that runs along a tile's own boundary is where a polygon was cut,
/// not where it ends: it must not draw a line.
pub fn on_tile_edge(extent: i16) -> impl Fn((i16, i16), (i16, i16)) -> bool + Copy {
    move |a: (i16, i16), b: (i16, i16)| {
        (a.0 <= 0 && b.0 <= 0)
            || (a.1 <= 0 && b.1 <= 0)
            || (a.0 >= extent && b.0 >= extent)
            || (a.1 >= extent && b.1 >= extent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_square_fills_with_two_triangles() {
        let ring = vec![(0, 0), (100, 0), (100, 100), (0, 100), (0, 0)];
        let (mut v, mut i) = (Vec::new(), Vec::new());
        fill_rings(&[ring], 7, &mut v, &mut i);
        assert_eq!(v.len(), 4, "closing point dropped");
        assert_eq!(i.len(), 6);
        assert!(v.iter().all(|v| v.code == 7));
    }

    #[test]
    fn a_hole_is_cut_out_and_a_second_exterior_starts_a_new_polygon() {
        // Exterior (positive area in y-down), hole (negative), then another exterior.
        let outer = vec![(0, 0), (100, 0), (100, 100), (0, 100), (0, 0)];
        let hole = vec![(25, 25), (25, 75), (75, 75), (75, 25), (25, 25)];
        let second = vec![(200, 0), (300, 0), (300, 100), (200, 100), (200, 0)];
        assert!(ring_area(&outer) > 0.0 && ring_area(&hole) < 0.0);
        let (mut v, mut i) = (Vec::new(), Vec::new());
        fill_rings(&[outer, hole, second], 0, &mut v, &mut i);
        assert_eq!(v.len(), 12);
        // A square with a square hole is 8 triangles; the second square 2.
        assert_eq!(i.len(), (8 + 2) * 3);
    }

    #[test]
    fn an_edge_along_the_tile_boundary_draws_nothing() {
        let (mut v, mut i) = (Vec::new(), Vec::new());
        let on = |a: (i16, i16), b: (i16, i16)| a.0 <= 0 && b.0 <= 0;
        stroke(
            &[(0, 0), (0, 100), (100, 100)],
            false,
            Cap::Butt,
            on,
            &mut BaseLines {
                vertices: &mut v,
                indices: &mut i,
            },
        );
        // Only the second segment remains.
        assert_eq!(i.len(), 6);
        assert!(on_tile_edge(4096)((0, 5), (0, 9)));
        assert!(on_tile_edge(4096)((4096, 5), (4100, 9)));
        assert!(!on_tile_edge(4096)((1, 5), (0, 9)));
    }

    #[test]
    fn a_sharp_corner_is_bevelled_and_a_gentle_one_mitered() {
        let (n, bevel) = join(Some((1.0, 0.0)), (0.0, 1.0));
        assert!(!bevel);
        assert!((n.0.hypot(n.1) - std::f32::consts::SQRT_2).abs() < 1e-3);
        let (_, bevel) = join(Some((1.0, 0.0)), (-0.99, 0.14));
        assert!(bevel);
    }

    #[test]
    fn a_closed_ring_is_one_strip_and_along_accumulates() {
        let (mut v, mut i) = (Vec::new(), Vec::new());
        let ring = [(0, 0), (100, 0), (100, 100), (0, 100), (0, 0)];
        stroke(
            &ring,
            true,
            Cap::Butt,
            |_, _| false,
            &mut StyledLines {
                vertices: &mut v,
                indices: &mut i,
                style: 3,
            },
        );
        // Four sides: two vertices per end, six indices per side plus one closing quad.
        assert_eq!(v.len(), 16);
        assert_eq!(i.len(), 4 * 6 + 6);
        assert!(v.iter().all(|v| v.style == 3));
        let max_along = v.iter().map(|v| v.along).fold(0.0, f32::max);
        assert!((max_along - 400.0).abs() < 1e-3, "{max_along}");
        // Pairs mirror each other.
        for pair in v.as_chunks::<2>().0 {
            assert_eq!((pair[0].nx, pair[0].ny), (-pair[1].nx, -pair[1].ny));
            assert_eq!((pair[0].side, pair[1].side), (1, -1));
        }
    }

    #[test]
    fn square_caps_extend_both_ends() {
        let (mut v, mut i) = (Vec::new(), Vec::new());
        stroke(
            &[(0, 0), (100, 0)],
            false,
            Cap::Square,
            |_, _| false,
            &mut BaseLines {
                vertices: &mut v,
                indices: &mut i,
            },
        );
        // The segment's pair at each end plus a cap pair at each end.
        assert_eq!(v.len(), 8);
        assert_eq!(i.len(), 18);
        // The start cap points backwards (−x) on both sides; the end cap forwards.
        let start_cap = &v[4..6];
        assert!(start_cap.iter().all(|c| c.nx < 0));
        assert_eq!(start_cap[0].ny, -start_cap[1].ny);
        let end_cap = &v[6..8];
        assert!(end_cap.iter().all(|c| c.nx > 0));
    }

    #[test]
    fn degenerate_lines_give_nothing() {
        let (mut v, mut i) = (Vec::new(), Vec::new());
        let mut sink = BaseLines {
            vertices: &mut v,
            indices: &mut i,
        };
        stroke(&[(5, 5)], false, Cap::Butt, |_, _| false, &mut sink);
        stroke(&[(5, 5), (5, 5)], false, Cap::Butt, |_, _| false, &mut sink);
        assert!(i.is_empty());
        assert!(Span::since(0, &i).is_empty());
    }
}
