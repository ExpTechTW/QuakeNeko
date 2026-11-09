//! Pure geometry: turns column envelopes and sample runs into
//! [`SegmentInstance`]s — anti-aliased line segments in physical pixels — for
//! the GPU renderer (or the CPU fallback). No GPU access here, so everything
//! is unit-tested.

use crate::pyramid::{Column, LineRun};
use crate::scale::AmplitudeTransform;
use crate::style::EnvelopeStyle;
use bytemuck::{Pod, Zeroable};
use egui::{Color32, Mesh, Pos2, Rect};

/// One anti-aliased line segment with round caps (a capsule), in absolute
/// physical-pixel coordinates (y down). A zero-length segment draws a dot.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct SegmentInstance {
    pub p0: [f32; 2],
    pub p1: [f32; 2],
    /// Fragments outside `[clip_y[0], clip_y[1]]` are not drawn.
    pub clip_y: [f32; 2],
    /// Half the stroke width (physical px).
    pub half_width: f32,
    /// Premultiplied sRGBA bytes of an [`egui::Color32`], little-endian packed.
    pub color: u32,
}

impl SegmentInstance {
    /// A segment from `p0` to `p1`.
    pub fn new(
        p0: [f32; 2],
        p1: [f32; 2],
        half_width: f32,
        color: Color32,
        clip_y: [f32; 2],
    ) -> Self {
        Self {
            p0,
            p1,
            clip_y,
            half_width,
            color: pack_color(color),
        }
    }

    /// The colour as [`Color32`].
    pub fn color32(&self) -> Color32 {
        let [r, g, b, a] = self.color.to_le_bytes();
        Color32::from_rgba_premultiplied(r, g, b, a)
    }
}

/// Packs a colour for [`SegmentInstance::color`].
pub fn pack_color(c: Color32) -> u32 {
    u32::from_le_bytes(c.to_array())
}

/// Where one trace is drawn: band position and amplitude mapping, physical px.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BandMapping {
    /// Band centre y.
    pub y_center: f32,
    /// Half the band height (the amplitude transform maps its range here).
    pub half_height: f32,
    /// The trace may draw within this y range.
    pub clip_y: [f32; 2],
    pub amp: AmplitudeTransform,
}

impl BandMapping {
    /// Screen y of value `v`, clamped to a few pixels outside the clip range
    /// so huge values never produce huge quads.
    pub fn y(&self, v: f32) -> f32 {
        let y = self
            .amp
            .value_to_y(v as f64, self.y_center, self.half_height);
        let (lo, hi) = (self.clip_y[0] - 4.0, self.clip_y[1] + 4.0);
        if y.is_nan() {
            self.y_center
        } else {
            y.clamp(lo, hi)
        }
    }

    /// Unclamped screen y of value `v`.
    pub fn y_raw(&self, v: f32) -> f32 {
        self.amp
            .value_to_y(v as f64, self.y_center, self.half_height)
    }
}

/// How a trace is stroked.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TraceDraw {
    pub color: Color32,
    /// Line half width, physical px.
    pub half_width: f32,
    pub envelope: EnvelopeStyle,
    /// Fill alpha (0–1) for [`EnvelopeStyle::Outline`] with fill.
    pub fill_alpha: f32,
    /// Colour of clip marks at the band edges (`None` disables them).
    pub clip_color: Option<Color32>,
    /// Draw sample dots when samples are at least this far apart (px; 0 = never).
    pub sample_dots_min_px: f32,
}

impl Default for TraceDraw {
    fn default() -> Self {
        Self {
            color: Color32::WHITE,
            half_width: 0.6,
            envelope: EnvelopeStyle::Solid,
            fill_alpha: 0.25,
            clip_color: None,
            sample_dots_min_px: 0.0,
        }
    }
}

/// Appends instances for decimated columns. Column `i` is centred at
/// `x_first + i · col_w` (physical px). Consecutive non-empty columns are
/// joined (each bar also covers the previous column's last sample), so the
/// trace stays continuous; empty columns leave gaps.
pub fn push_columns(
    out: &mut Vec<SegmentInstance>,
    cols: &[Column],
    x_first: f32,
    col_w: f32,
    band: &BandMapping,
    draw: &TraceDraw,
) {
    let clip = band.clip_y;
    let bar_hw = draw.half_width.max(col_w * 0.5);
    let mut prev: Option<(f32, f32, f32)> = None; // (x, y_top, y_bottom) of previous outline point
    let mut prev_last: Option<f32> = None;
    let fill_color = match draw.envelope {
        EnvelopeStyle::Outline { fill: true } => {
            Some(draw.color.gamma_multiply(draw.fill_alpha.clamp(0.0, 1.0)))
        }
        _ => None,
    };
    for (i, c) in cols.iter().enumerate() {
        if c.is_empty() {
            prev = None;
            prev_last = None;
            continue;
        }
        let x = x_first + i as f32 * col_w;
        let (ya, yb) = (band.y(c.hi), band.y(c.lo));
        let (mut top, mut bot) = (ya.min(yb), ya.max(yb));
        if let Some(pl) = prev_last {
            let yp = band.y(pl);
            top = top.min(yp);
            bot = bot.max(yp);
        }
        match draw.envelope {
            EnvelopeStyle::Solid => {
                out.push(SegmentInstance::new(
                    [x, top],
                    [x, bot],
                    bar_hw,
                    draw.color,
                    clip,
                ));
            }
            EnvelopeStyle::Outline { .. } => {
                if let Some(fc) = fill_color {
                    out.push(SegmentInstance::new(
                        [x, top],
                        [x, bot],
                        col_w * 0.5,
                        fc,
                        clip,
                    ));
                }
                let (t, b) = (ya.min(yb), ya.max(yb));
                match prev {
                    Some((px, pt, pb)) => {
                        out.push(SegmentInstance::new(
                            [px, pt],
                            [x, t],
                            draw.half_width,
                            draw.color,
                            clip,
                        ));
                        out.push(SegmentInstance::new(
                            [px, pb],
                            [x, b],
                            draw.half_width,
                            draw.color,
                            clip,
                        ));
                    }
                    None => out.push(SegmentInstance::new(
                        [x, t],
                        [x, b],
                        draw.half_width,
                        draw.color,
                        clip,
                    )),
                }
                prev = Some((x, t, b));
            }
        }
        if let Some(cc) = draw.clip_color {
            push_clip_marks(
                out,
                x - 0.5 * col_w,
                x + 0.5 * col_w,
                band.y_raw(c.hi),
                band.y_raw(c.lo),
                clip,
                cc,
            );
        }
        prev_last = Some(c.last);
    }
}

fn push_clip_marks(
    out: &mut Vec<SegmentInstance>,
    x0: f32,
    x1: f32,
    ya: f32,
    yb: f32,
    clip: [f32; 2],
    color: Color32,
) {
    let (top, bot) = (ya.min(yb), ya.max(yb));
    if top < clip[0] {
        let y = clip[0] + 1.0;
        out.push(SegmentInstance::new([x0, y], [x1, y], 1.0, color, clip));
    }
    if bot > clip[1] {
        let y = clip[1] - 1.0;
        out.push(SegmentInstance::new([x0, y], [x1, y], 1.0, color, clip));
    }
}

/// Appends a polyline through the samples of each run (zoomed in below one
/// sample per column). `time_to_x` maps epoch seconds to physical px. Runs
/// are separate (gaps stay open); non-finite samples break the line. Dots
/// are drawn on the samples when they are at least
/// `draw.sample_dots_min_px` apart.
pub fn push_line_runs(
    out: &mut Vec<SegmentInstance>,
    runs: &[LineRun<'_>],
    time_to_x: impl Fn(f64) -> f32,
    band: &BandMapping,
    draw: &TraceDraw,
) {
    let clip = band.clip_y;
    for run in runs {
        if run.data.is_empty() || run.rate.is_nan() || run.rate <= 0.0 {
            continue;
        }
        let px_per_sample = (time_to_x(run.time_at(1)) - time_to_x(run.time_at(0))).abs();
        let dots = draw.sample_dots_min_px > 0.0 && px_per_sample >= draw.sample_dots_min_px;
        let mut prev: Option<[f32; 2]> = None;
        for (j, &v) in run.data.iter().enumerate() {
            if !v.is_finite() {
                prev = None;
                continue;
            }
            let p = [time_to_x(run.time_at(j)), band.y(v)];
            match prev {
                Some(q) => out.push(SegmentInstance::new(
                    q,
                    p,
                    draw.half_width,
                    draw.color,
                    clip,
                )),
                None if run.data.len() == 1 || next_is_gap(run.data, j) => {
                    out.push(SegmentInstance::new(
                        p,
                        p,
                        draw.half_width,
                        draw.color,
                        clip,
                    ));
                }
                None => {}
            }
            if dots {
                out.push(SegmentInstance::new(
                    p,
                    p,
                    draw.half_width + 1.25,
                    draw.color,
                    clip,
                ));
            }
            if let Some(cc) = draw.clip_color
                && let Some(q) = prev
            {
                push_clip_marks(out, q[0], p[0], band.y_raw(v), band.y_raw(v), clip, cc);
            }
            prev = Some(p);
        }
    }
}

fn next_is_gap(data: &[f32], j: usize) -> bool {
    data.get(j + 1).is_none_or(|v| !v.is_finite())
}

/// CPU fallback: converts instances to an egui mesh in points (no
/// distance-field anti-aliasing; clip ranges are applied by clamping).
pub fn instances_to_mesh(instances: &[SegmentInstance], pixels_per_point: f32) -> Mesh {
    let s = if pixels_per_point > 0.0 && pixels_per_point.is_finite() {
        1.0 / pixels_per_point
    } else {
        1.0
    };
    let mut mesh = Mesh::default();
    for inst in instances {
        let [y0c, y1c] = inst.clip_y;
        let clamp = |p: [f32; 2]| [p[0], p[1].clamp(y0c.min(y1c), y1c.max(y0c))];
        let (a, b) = (clamp(inst.p0), clamp(inst.p1));
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let len = (dx * dx + dy * dy).sqrt();
        let (ux, uy) = if len > 1e-6 {
            (dx / len, dy / len)
        } else {
            (0.0, 1.0)
        };
        let hw = inst.half_width.max(0.5);
        let (nx, ny) = (-uy * hw, ux * hw);
        // Extend along the segment by the half width (square caps).
        let (ex, ey) = (ux * hw, uy * hw);
        let corners = [
            [a[0] - ex + nx, a[1] - ey + ny],
            [b[0] + ex + nx, b[1] + ey + ny],
            [b[0] + ex - nx, b[1] + ey - ny],
            [a[0] - ex - nx, a[1] - ey - ny],
        ];
        let base = mesh.vertices.len() as u32;
        let color = inst.color32();
        for c in corners {
            mesh.colored_vertex(Pos2::new(c[0] * s, c[1] * s), color);
        }
        mesh.add_triangle(base, base + 1, base + 2);
        mesh.add_triangle(base, base + 2, base + 3);
    }
    mesh
}

/// The bounding box of the instances in physical px (including stroke width).
pub fn bounds(instances: &[SegmentInstance]) -> Option<Rect> {
    let mut r: Option<Rect> = None;
    for i in instances {
        let hw = i.half_width;
        let b =
            Rect::from_two_pos(Pos2::new(i.p0[0], i.p0[1]), Pos2::new(i.p1[0], i.p1[1])).expand(hw);
        r = Some(r.map_or(b, |r| r.union(b)));
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn band() -> BandMapping {
        BandMapping {
            y_center: 100.0,
            half_height: 50.0,
            clip_y: [50.0, 150.0],
            amp: AmplitudeTransform {
                center: 0.0,
                half_range: 10.0,
                invert: false,
            },
        }
    }

    fn col(lo: f32, hi: f32, first: f32, last: f32) -> Column {
        Column {
            lo,
            hi,
            first,
            last,
            count: 4,
        }
    }

    #[test]
    fn instance_layout_is_gpu_friendly() {
        assert_eq!(std::mem::size_of::<SegmentInstance>(), 32);
        let c = Color32::from_rgba_premultiplied(10, 20, 30, 40);
        let i = SegmentInstance::new([1.0, 2.0], [3.0, 4.0], 0.5, c, [0.0, 9.0]);
        assert_eq!(i.color32(), c);
        assert_eq!(pack_color(c).to_le_bytes(), [10, 20, 30, 40]);
        let bytes: &[u8] = bytemuck::bytes_of(&i);
        assert_eq!(bytes.len(), 32);
    }

    #[test]
    fn band_mapping_clamps() {
        let b = band();
        assert_eq!(b.y(0.0), 100.0);
        assert_eq!(b.y(10.0), 50.0);
        assert_eq!(b.y(-10.0), 150.0);
        assert_eq!(b.y(1e9), 46.0);
        assert_eq!(b.y(-1e9), 154.0);
        assert_eq!(b.y(f32::NAN), 100.0);
        assert_eq!(b.y_raw(20.0), 0.0);
    }

    #[test]
    fn solid_columns_are_continuous_bars() {
        let cols = [
            col(-2.0, 2.0, 0.0, 2.0),
            Column::EMPTY,
            col(4.0, 6.0, 4.0, 6.0),
            col(-1.0, 1.0, 1.0, -1.0),
        ];
        let draw = TraceDraw {
            half_width: 0.6,
            ..Default::default()
        };
        let mut out = Vec::new();
        push_columns(&mut out, &cols, 10.5, 1.0, &band(), &draw);
        assert_eq!(out.len(), 3, "the empty column is skipped");
        assert_eq!(out[0].p0, [10.5, 90.0]);
        assert_eq!(out[0].p1, [10.5, 110.0]);
        assert_eq!(out[0].half_width, 0.6);
        // Column 2 follows a gap: no joining.
        assert_eq!((out[1].p0, out[1].p1), ([12.5, 70.0], [12.5, 80.0]));
        // Column 3 is joined to column 2's last sample (6 → y 70).
        assert_eq!((out[2].p0, out[2].p1), ([13.5, 70.0], [13.5, 105.0]));
        // Wide columns make bars at least as wide as the column.
        let mut out = Vec::new();
        push_columns(&mut out, &cols[..1], 0.0, 3.0, &band(), &draw);
        assert_eq!(out[0].half_width, 1.5);
    }

    #[test]
    fn inverted_band_flips_bars() {
        let mut b = band();
        b.amp.invert = true;
        let mut out = Vec::new();
        push_columns(
            &mut out,
            &[col(0.0, 5.0, 0.0, 5.0)],
            0.0,
            1.0,
            &b,
            &TraceDraw::default(),
        );
        assert_eq!((out[0].p0[1], out[0].p1[1]), (100.0, 125.0));
    }

    #[test]
    fn clip_marks_when_exceeding_band() {
        let draw = TraceDraw {
            clip_color: Some(Color32::RED),
            ..Default::default()
        };
        let mut out = Vec::new();
        push_columns(
            &mut out,
            &[col(-50.0, 50.0, 0.0, 0.0)],
            5.0,
            2.0,
            &band(),
            &draw,
        );
        assert_eq!(out.len(), 3);
        assert_eq!(out[1].p0, [4.0, 51.0]);
        assert_eq!(out[1].p1, [6.0, 51.0]);
        assert_eq!(out[2].p0[1], 149.0);
        assert_eq!(out[1].color32(), Color32::RED);
        // Bars are clamped near the clip range.
        assert_eq!((out[0].p0[1], out[0].p1[1]), (46.0, 154.0));
        assert_eq!(out[0].clip_y, [50.0, 150.0]);
    }

    #[test]
    fn outline_mode_draws_edges_and_fill() {
        let cols = [
            col(-1.0, 1.0, 0.0, 0.0),
            col(-2.0, 2.0, 0.0, 0.0),
            Column::EMPTY,
            col(0.0, 0.0, 0.0, 0.0),
        ];
        let draw = TraceDraw {
            envelope: EnvelopeStyle::Outline { fill: true },
            fill_alpha: 0.5,
            ..Default::default()
        };
        let mut out = Vec::new();
        push_columns(&mut out, &cols, 0.0, 1.0, &band(), &draw);
        // col0: fill + vertical start; col1: fill + top edge + bottom edge; col3: fill + vertical start.
        assert_eq!(out.len(), 7);
        assert_eq!(out[0].color32(), Color32::WHITE.gamma_multiply(0.5));
        assert_eq!((out[3].p0, out[3].p1), ([0.0, 95.0], [1.0, 90.0]));
        assert_eq!((out[4].p0, out[4].p1), ([0.0, 105.0], [1.0, 110.0]));
        let draw = TraceDraw {
            envelope: EnvelopeStyle::Outline { fill: false },
            ..Default::default()
        };
        let mut out = Vec::new();
        push_columns(&mut out, &cols, 0.0, 1.0, &band(), &draw);
        assert_eq!(out.len(), 4);
    }

    fn run(data: &[f32]) -> LineRun<'_> {
        LineRun {
            start: 100.0,
            rate: 10.0,
            data,
        }
    }

    #[test]
    fn line_runs_connect_samples_and_break_on_nan() {
        let data = [0.0, 1.0, f32::NAN, 2.0, 3.0, f32::NAN, 4.0];
        let x = |t: f64| ((t - 100.0) * 100.0) as f32; // 10 px per sample
        let mut out = Vec::new();
        push_line_runs(&mut out, &[run(&data)], x, &band(), &TraceDraw::default());
        // 0-1, 2-3 segments plus a dot for the isolated last sample.
        assert_eq!(out.len(), 3);
        assert_eq!((out[0].p0, out[0].p1), ([0.0, 100.0], [10.0, 95.0]));
        assert_eq!((out[1].p0, out[1].p1), ([30.0, 90.0], [40.0, 85.0]));
        assert_eq!(out[2].p0, out[2].p1);
        // With dots enabled every finite sample gets one.
        let draw = TraceDraw {
            sample_dots_min_px: 5.0,
            ..Default::default()
        };
        let mut out = Vec::new();
        push_line_runs(&mut out, &[run(&data)], x, &band(), &draw);
        assert_eq!(out.iter().filter(|i| i.p0 == i.p1).count(), 5 + 1);
        // Dots disabled when samples are closer than the threshold.
        let draw = TraceDraw {
            sample_dots_min_px: 50.0,
            ..Default::default()
        };
        let mut out = Vec::new();
        push_line_runs(&mut out, &[run(&data)], x, &band(), &draw);
        assert_eq!(out.len(), 3);
    }

    #[test]
    fn line_runs_handle_degenerate_input() {
        let mut out = Vec::new();
        let x = |t: f64| t as f32;
        push_line_runs(&mut out, &[run(&[])], x, &band(), &TraceDraw::default());
        push_line_runs(
            &mut out,
            &[LineRun {
                start: 0.0,
                rate: 0.0,
                data: &[1.0],
            }],
            x,
            &band(),
            &TraceDraw::default(),
        );
        assert!(out.is_empty());
        push_line_runs(&mut out, &[run(&[5.0])], x, &band(), &TraceDraw::default());
        assert_eq!(out.len(), 1);
        let draw = TraceDraw {
            clip_color: Some(Color32::RED),
            ..Default::default()
        };
        let mut out = Vec::new();
        push_line_runs(
            &mut out,
            &[run(&[0.0, 100.0])],
            |t| ((t - 100.0) * 100.0) as f32,
            &band(),
            &draw,
        );
        assert_eq!(out.len(), 2, "segment + clip mark");
    }

    #[test]
    fn mesh_fallback_and_bounds() {
        let inst = [SegmentInstance::new(
            [0.0, 0.0],
            [10.0, 0.0],
            1.0,
            Color32::RED,
            [-5.0, 5.0],
        )];
        let m = instances_to_mesh(&inst, 2.0);
        assert_eq!(m.vertices.len(), 4);
        assert_eq!(m.indices.len(), 6);
        let r = m.calc_bounds();
        assert_eq!((r.min.x, r.max.x), (-0.5, 5.5));
        assert_eq!((r.min.y, r.max.y), (-0.5, 0.5));
        let b = bounds(&inst).unwrap();
        assert_eq!(
            (b.min.x, b.max.x, b.min.y, b.max.y),
            (-1.0, 11.0, -1.0, 1.0)
        );
        assert!(bounds(&[]).is_none());
        let clipped = [SegmentInstance::new(
            [0.0, -100.0],
            [0.0, 100.0],
            0.5,
            Color32::RED,
            [0.0, 10.0],
        )];
        let r = instances_to_mesh(&clipped, 1.0).calc_bounds();
        assert!(r.min.y >= -0.6 && r.max.y <= 10.6);
        assert_eq!(instances_to_mesh(&inst, 0.0).vertices.len(), 4);
    }
}
