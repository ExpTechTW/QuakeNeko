//! Terrain-RGB to a baked hillshade: one RG8 texture per tile (premultiplied
//! grey, alpha). Ported from TREM-Lite native (`map/dem.rs`).
//!
//! MapLibre keeps the derivatives in a texture and shades them every frame.
//! The light never moves here, so its two shaders (`hillshade_prepare`,
//! `hillshade`'s standard shading) run once per tile on a worker, and the
//! elevation is dropped. DPIP's parameters: illumination 335°, exaggeration 0.3.

use std::f32::consts::PI;

use crate::camera::lat_of;

/// Highest zoom of the terrain source (DPIP `terrainSourceMaxZoom`).
pub const MAX_ZOOM: u8 = 11;
/// Tile URL template (Mapbox terrain-RGB PNG, 512 px).
pub const URL: &str = "https://static.lb.exptech.dev/api/v1/map/terrain/{z}/{x}/{y}.png";
/// Where the source has tiles: deliberately wider than Taiwan so the edge of the
/// DEM never shows as a hard line (west, south, east, north).
pub const BOUNDS: [f64; 4] = [110.0, 10.0, 132.0, 35.0];
/// `hillshade-illumination-direction`.
pub const DIRECTION_DEG: f32 = 335.0;
/// `hillshade-exaggeration`.
pub const EXAGGERATION: f32 = 0.3;

/// A baked hillshade tile.
#[derive(Clone, Debug, PartialEq)]
pub struct Baked {
    /// Width and height in pixels.
    pub size: u32,
    /// Grey (premultiplied) and alpha per pixel.
    pub pixels: Vec<u8>,
}

/// Elevation in metres of one terrain-RGB pixel (Mapbox encoding).
pub fn elevation(px: &[u8]) -> f32 {
    f32::from(px[0]) * 6553.6 + f32::from(px[1]) * 25.6 + f32::from(px[2]) * 0.1 - 10000.0
}

/// Shades one pixel from its derivative: `[grey, alpha]`.
pub fn bake_pixel(deriv: (f32, f32), scale_factor: f32) -> [u8; 2] {
    // hillshade_prepare stores deriv/8+0.5 clamped, which clamps it to ±4.
    let dx = deriv.0.clamp(-4.0, 4.0) / scale_factor;
    let dy = deriv.1.clamp(-4.0, 4.0) / scale_factor;
    let azimuth = DIRECTION_DEG.to_radians() + PI;
    let slope = (0.625 * dx.hypot(dy)).atan();
    let aspect = if dx != 0.0 {
        dy.atan2(-dx)
    } else {
        PI / 2.0 * if dy > 0.0 { 1.0 } else { -1.0 }
    };
    let intensity = EXAGGERATION;
    let base = 1.875 - intensity * 1.75;
    let max_value = 0.5 * PI;
    let scaled = if (intensity - 0.5).abs() > f32::EPSILON {
        ((base.powf(slope) - 1.0) / (base.powf(max_value) - 1.0)) * max_value
    } else {
        slope
    };
    let strength = (intensity * 2.0).clamp(0.0, 1.0);
    let accent_alpha = (1.0 - scaled.cos()) * strength;
    let shade = (((aspect + azimuth) / PI + 0.5).rem_euclid(2.0) - 1.0).abs();
    let shade_alpha = scaled.sin() * strength;
    // Shadow is opaque black and highlight opaque white: mix() gives grey `shade`.
    let grey = shade * shade_alpha;
    let alpha = accent_alpha * (1.0 - shade_alpha) + shade_alpha;
    [
        (grey.clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
        (alpha.clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
    ]
}

/// Bakes one DEM tile. `rgb` is `size`×`size` RGB8. `None` when the size does not match.
pub fn bake(rgb: &[u8], size: u32, z: u32, y: u32) -> Option<Baked> {
    let n = size as usize;
    if rgb.len() != n * n * 3 || n < 2 {
        return None;
    }
    // Each elevation once, not nine times: every pixel reads its 3×3 neighbourhood.
    let heights: Vec<f32> = rgb
        .as_chunks::<3>()
        .0
        .iter()
        .map(|px| elevation(px))
        .collect();
    let at = |px: isize, py: isize| -> f32 {
        let x = px.clamp(0, n as isize - 1) as usize;
        let y = py.clamp(0, n as isize - 1) as usize;
        heights[y * n + x]
    };
    let zoom = z as f32;
    let factor = if zoom < 2.0 {
        0.4
    } else if zoom < 4.5 {
        0.35
    } else {
        0.3
    };
    let exaggeration = if zoom < 15.0 {
        (zoom - 15.0) * factor
    } else {
        0.0
    };
    let tile_size = size as f32;
    let scale = tile_size / 2f32.powf(exaggeration + (28.2562 - zoom));

    let tiles = 2f64.powi(z as i32);
    let lat_top = lat_of(f64::from(y) / tiles) as f32;
    let lat_bottom = lat_of(f64::from(y + 1) / tiles) as f32;

    let mut pixels = vec![0u8; n * n * 2];
    // Rows are independent: one per task, as many at once as there are cores.
    use rayon::prelude::*;
    pixels
        .par_chunks_mut(n * 2)
        .enumerate()
        .for_each(|(row, out)| {
            let py = row as isize;
            let v = (py as f32 + 0.5) / tile_size;
            let scale_factor = ((lat_top - lat_bottom) * (1.0 - v) + lat_bottom)
                .to_radians()
                .cos();
            for px in 0..n as isize {
                let a = at(px - 1, py - 1);
                let b = at(px, py - 1);
                let c = at(px + 1, py - 1);
                let d = at(px - 1, py);
                let f = at(px + 1, py);
                let g = at(px - 1, py + 1);
                let h = at(px, py + 1);
                let i = at(px + 1, py + 1);
                let deriv = (
                    ((c + f + f + i) - (a + d + d + g)) * scale,
                    ((g + h + h + i) - (a + b + b + c)) * scale,
                );
                let shaded = bake_pixel(deriv, scale_factor);
                let at = px as usize * 2;
                out[at] = shaded[0];
                out[at + 1] = shaded[1];
            }
        });
    Some(Baked { size, pixels })
}

/// Decodes a terrain-RGB PNG and bakes it. `None` for a broken or non-square image.
pub fn bake_png(png: &[u8], z: u32, y: u32) -> Option<Baked> {
    let image = image::load_from_memory_with_format(png, image::ImageFormat::Png)
        .ok()?
        .into_rgb8();
    if image.width() != image.height() {
        return None;
    }
    bake(image.as_raw(), image.width(), z, y)
}

/// Whether tile `(z, x, y)` overlaps [`BOUNDS`].
pub fn in_bounds(z: u8, x: u32, y: u32) -> bool {
    let n = f64::from(1u32 << z);
    let west = f64::from(x) / n * 360.0 - 180.0;
    let east = f64::from(x + 1) / n * 360.0 - 180.0;
    let north = lat_of(f64::from(y) / n);
    let south = lat_of(f64::from(y + 1) / n);
    east > BOUNDS[0] && west < BOUNDS[2] && north > BOUNDS[1] && south < BOUNDS[3]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terrain_rgb_decodes() {
        // 10000 m of offset at 0.1 m: (0 + 10000) / 0.1 = 100000 = 0x0186A0.
        assert!(elevation(&[0x01, 0x86, 0xA0]).abs() < 0.01);
        // Yushan's 3952 m: (3952 + 10000) / 0.1 = 139520 = 0x022100.
        assert!((elevation(&[0x02, 0x21, 0x00]) - 3952.0).abs() < 0.01);
    }

    #[test]
    fn flat_ground_casts_no_shade() {
        let rgb = [0x01u8, 0x86, 0xA0].repeat(16);
        let baked = bake(&rgb, 4, 7, 55).unwrap();
        assert!(baked.pixels.iter().all(|&v| v == 0));
    }

    #[test]
    fn a_slope_facing_away_from_the_light_is_dark_and_one_facing_it_bright() {
        // Direction 335° lights from the north-west. Ground rising eastwards faces
        // west: lit. Rising westwards faces east: shadowed.
        let lit = bake_pixel((1.0, 0.0), 1.0);
        let dark = bake_pixel((-1.0, 0.0), 1.0);
        assert!(lit[1] > 0 && dark[1] > 0);
        assert!(lit[0] > dark[0], "{lit:?} vs {dark:?}");
        // Steeper is more opaque.
        assert!(bake_pixel((3.0, 0.0), 1.0)[1] > lit[1]);
    }

    #[test]
    fn a_wrong_size_is_refused() {
        assert!(bake(&[0; 10], 4, 7, 55).is_none());
        assert!(bake_png(b"not a png", 7, 55).is_none());
    }

    #[test]
    fn dem_stops_outside_its_bounds() {
        assert!(in_bounds(7, 107, 55));
        assert!(!in_bounds(7, 10, 55));
    }

    #[test]
    fn a_real_terrain_tile_bakes_with_relief() {
        let png = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/terrain/7/107/55.png"
        ))
        .unwrap();
        let baked = bake_png(&png, 7, 55).unwrap();
        assert_eq!(baked.size, 512);
        assert_eq!(baked.pixels.len(), 512 * 512 * 2);
        let shaded = baked
            .pixels
            .as_chunks::<2>()
            .0
            .iter()
            .filter(|p| p[1] > 20)
            .count();
        // The Central Range shades a good part of the tile; the sea none of it.
        assert!(shaded > 10_000, "{shaded}");
    }
}
