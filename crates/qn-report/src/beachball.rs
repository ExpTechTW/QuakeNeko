//! Pure-Rust lower-hemisphere equal-area (Schmidt) focal-mechanism beachball
//! renderer onto [`tiny_skia::Pixmap`].

use std::f64::consts::PI;
use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, Stroke, Transform};

/// The colours of a beachball, as the app's `event/Beachball.tsx` draws it:
/// compression `--accent` at 85 %, dilatation `--background`, nodal planes
/// `--foreground` at 80 %, the rim `--foreground` at 75 %.
#[derive(Clone, Copy, Debug)]
pub struct BeachballColors {
    pub compression: Color,
    pub dilatation: Color,
    pub planes: Color,
    pub rim: Color,
}

/// Draws an anti-aliased focal-mechanism beachball centred at `(cx, cy)` with radius `r`.
///
/// `mt` is the 6-component North-East-Down moment tensor `[mnn, mee, mdd, mne, mnd, med]`
/// matching `qn_core::CmtSolution::mt`. Compressional quadrants ($g^T M g > 0$)
/// are filled with `colors.compression`, dilatational ones with
/// `colors.dilatation`. Line widths follow the app's: nodal planes 4.5 % and
/// the rim 5.5 % of the radius.
#[allow(clippy::too_many_arguments)]
pub fn draw_beachball(
    pixmap: &mut Pixmap,
    cx: f32,
    cy: f32,
    r: f32,
    mt: [f64; 6],
    plane1: Option<(f64, f64)>,
    plane2: Option<(f64, f64)>,
    colors: &BeachballColors,
) {
    let comp_color = colors.compression;
    let dilat_color = colors.dilatation;
    let [mnn, mee, mdd, mne, mnd, med] = mt;
    let max_m = mt.iter().map(|v| v.abs()).fold(0.0_f64, f64::max);
    if !(max_m.is_finite() && max_m > 0.0) {
        return;
    }

    // 1. Base dilatational circle.
    if let Some(circle) = PathBuilder::from_circle(cx, cy, r) {
        let mut p = Paint::default();
        p.set_color(dilat_color);
        p.anti_alias = true;
        pixmap.fill_path(&circle, &p, FillRule::Winding, Transform::identity(), None);
    }

    // 2. Rasterize compressional quadrants with 2×2 supersampling inside the disk.
    let w = pixmap.width() as i32;
    let h = pixmap.height() as i32;
    let x0 = ((cx - r - 1.0).floor() as i32).max(0);
    let x1 = ((cx + r + 1.0).ceil() as i32).min(w - 1);
    let y0 = ((cy - r - 1.0).floor() as i32).max(0);
    let y1 = ((cy + r + 1.0).ceil() as i32).min(h - 1);

    let comp_r = comp_color.red();
    let comp_g = comp_color.green();
    let comp_b = comp_color.blue();
    let comp_a = comp_color.alpha();
    let r_f64 = f64::from(r);
    let cx_f64 = f64::from(cx);
    let cy_f64 = f64::from(cy);

    let pixels = pixmap.pixels_mut();
    for py in y0..=y1 {
        for px in x0..=x1 {
            let mut hits = 0u32;
            for sy in 0..2 {
                for sx in 0..2 {
                    let fx = (f64::from(px) + 0.25 + 0.5 * f64::from(sx) - cx_f64) / r_f64;
                    let fy = (f64::from(py) + 0.25 + 0.5 * f64::from(sy) - cy_f64) / r_f64;
                    let rho2 = fx * fx + fy * fy;
                    if rho2 > 1.0 {
                        continue;
                    }
                    // Equal-area (Schmidt) lower-hemisphere projection (North-East-Down):
                    // fx = east, -fy = north; r = sqrt(2) * sin(i / 2)
                    // => g_down = 1 - r^2, scale = sqrt(2 - r^2), g_east = fx * scale, g_north = -fy * scale.
                    let g_down = 1.0 - rho2;
                    let scale = (2.0 - rho2).max(0.0).sqrt();
                    let g_east = fx * scale;
                    let g_north = -fy * scale;
                    let rad = mnn * g_north * g_north
                        + mee * g_east * g_east
                        + mdd * g_down * g_down
                        + 2.0
                            * (mne * g_north * g_east
                                + mnd * g_north * g_down
                                + med * g_east * g_down);
                    if rad > 0.0 {
                        hits += 1;
                    }
                }
            }
            if hits > 0 {
                let cov = (hits as f32 / 4.0) * comp_a;
                let idx = (py as usize) * (w as usize) + (px as usize);
                let dst = pixels[idx];
                let dr = f32::from(dst.red()) / 255.0;
                let dg = f32::from(dst.green()) / 255.0;
                let db = f32::from(dst.blue()) / 255.0;
                let da = f32::from(dst.alpha()) / 255.0;
                let out_a = cov + da * (1.0 - cov);
                let out_r = (comp_r * cov + dr * (1.0 - cov)).clamp(0.0, 1.0);
                let out_g = (comp_g * cov + dg * (1.0 - cov)).clamp(0.0, 1.0);
                let out_b = (comp_b * cov + db * (1.0 - cov)).clamp(0.0, 1.0);
                if let Some(pm) = tiny_skia::PremultipliedColorU8::from_rgba(
                    (out_r * 255.0).round() as u8,
                    (out_g * 255.0).round() as u8,
                    (out_b * 255.0).round() as u8,
                    (out_a * 255.0).round() as u8,
                ) {
                    pixels[idx] = pm;
                }
            }
        }
    }

    // 3. Draw nodal plane great-circle arcs (NP1 & NP2).
    let mut sp = Paint::default();
    sp.set_color(colors.planes);
    sp.anti_alias = true;
    let plane_stroke = Stroke {
        width: (r * 0.045).max(1.0),
        ..Stroke::default()
    };
    for (strike, dip) in [plane1, plane2].into_iter().flatten() {
        draw_nodal_plane(pixmap, cx, cy, r, strike, dip, &sp, &plane_stroke);
    }

    // 4. Outer rim.
    if let Some(circle) = PathBuilder::from_circle(cx, cy, r) {
        let mut rp = Paint::default();
        rp.set_color(colors.rim);
        rp.anti_alias = true;
        let rim_stroke = Stroke {
            width: (r * 0.055).max(1.0),
            ..Stroke::default()
        };
        pixmap.stroke_path(&circle, &rp, &rim_stroke, Transform::identity(), None);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_nodal_plane(
    pixmap: &mut Pixmap,
    cx: f32,
    cy: f32,
    r: f32,
    strike_deg: f64,
    dip_deg: f64,
    paint: &Paint<'_>,
    stroke: &Stroke,
) {
    let strike = strike_deg.to_radians();
    let dip = dip_deg.clamp(1.0, 89.9).to_radians();
    let (sf, cf) = strike.sin_cos();
    let (sd, cd) = dip.sin_cos();
    // Two orthogonal unit vectors lying inside the fault plane (East, North, Down):
    let (ux, uy, uz) = (sf, cf, 0.0);
    let (vx, vy, vz) = (cf * cd, -sf * cd, sd);
    let mut pb = PathBuilder::new();
    let steps = 48usize;
    for i in 0..=steps {
        let phi = PI * (i as f64) / (steps as f64);
        let (s, c) = phi.sin_cos();
        let g_east = c * ux + s * vx;
        let g_north = c * uy + s * vy;
        let g_down = (c * uz + s * vz).max(0.0);
        let denom = (1.0 + g_down).sqrt();
        let px = cx + (g_east / denom) as f32 * r;
        let py = cy - (g_north / denom) as f32 * r;
        if i == 0 {
            pb.move_to(px, py);
        } else {
            pb.line_to(px, py);
        }
    }
    if let Some(path) = pb.finish() {
        pixmap.stroke_path(&path, paint, stroke, Transform::identity(), None);
    }
}
