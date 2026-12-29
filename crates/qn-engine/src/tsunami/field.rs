//! A field of a simulation as the map draws it: bytes in Web Mercator.

use std::f64::consts::FRAC_PI_4;

use qn_tsunami::Field;
use serde::{Deserialize, Serialize};

/// The longest side of a picture, pixels.
const LONGEST: usize = 1600;
/// Numbers before the values: west, east, south, north, width, height, time, 0.
const HEADER: usize = 8;

/// What a picture shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TsunamiField {
    Surface,
    MaxEta,
    MinEta,
    ArrivalS,
    MaxSpeed,
    Uplift,
    Initial,
    Depth,
}

/// Which value a pixel keeps of the cells inside it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Keep {
    /// The one farthest from zero.
    Largest,
    /// The smallest: of arrivals, the first.
    First,
}

/// Web Mercator's y of a latitude, for a sphere of radius 1.
fn mercator(lat: f64) -> f64 {
    (FRAC_PI_4 + lat.to_radians() / 2.0).tan().ln()
}

fn latitude(y: f64) -> f64 {
    y.sinh().atan().to_degrees()
}

/// The picture of `field`: [`HEADER`] `f64`, then the values as `f32`, all
/// little-endian, rows from north to south at equal steps of Web Mercator's y.
/// `shown` says which cells have a value, by their index.
pub(super) fn picture(
    field: &Field,
    keep: Keep,
    shown: impl Fn(usize) -> bool,
    time_s: f64,
) -> Vec<u8> {
    let g = &field.grid;
    let (west, east, south, north) = g.edges();
    let (top, bottom) = (mercator(north), mercator(south));
    // Pixels are as wide as the cells and square, unless that is too many.
    let tall = (top - bottom) / (east - west).to_radians();
    let scale = (LONGEST as f64 / (g.nx as f64 * tall.max(1.0))).min(1.0);
    let side = |cells: f64| ((cells * scale).round() as usize).clamp(1, LONGEST);
    let (width, height) = (side(g.nx as f64), side(g.nx as f64 * tall));

    let column: Vec<usize> = (0..g.nx)
        .map(|i| (i * 2 + 1) * width / (g.nx * 2))
        .collect();
    let to_row = height as f64 / (top - bottom);
    let row_of = |j: usize| (((top - mercator(g.y(j))) * to_row) as usize).min(height - 1);
    let mut values = vec![f32::NAN; width * height];
    let mut filled = vec![false; height];
    for j in 0..g.ny {
        let r = row_of(j);
        filled[r] = true;
        add_row(
            field,
            j,
            &column,
            keep,
            &shown,
            &mut values[r * width..][..width],
        );
    }
    // Towards the poles a cell is higher than a pixel.
    for r in (0..height).filter(|&r| !filled[r]) {
        let lat = latitude(top - (r as f64 + 0.5) / to_row);
        let j = (((lat - south) / g.step) as usize).min(g.ny - 1);
        add_row(
            field,
            j,
            &column,
            keep,
            &shown,
            &mut values[r * width..][..width],
        );
    }

    let header: [f64; HEADER] = [
        west,
        east,
        south,
        north,
        width as f64,
        height as f64,
        time_s,
        0.0,
    ];
    let mut bytes = Vec::with_capacity(HEADER * 8 + values.len() * 4);
    bytes.extend(header.iter().flat_map(|v| v.to_le_bytes()));
    bytes.extend(values.iter().flat_map(|v| v.to_le_bytes()));
    bytes
}

/// Puts row `j` of `field` into a row of pixels.
fn add_row(
    field: &Field,
    j: usize,
    column: &[usize],
    keep: Keep,
    shown: &impl Fn(usize) -> bool,
    pixels: &mut [f32],
) {
    let start = j * field.grid.nx;
    for (i, (&v, &c)) in field.row(j).iter().zip(column).enumerate() {
        if !v.is_finite() || !shown(start + i) {
            continue;
        }
        let pixel = &mut pixels[c];
        let better = match keep {
            Keep::Largest => v.abs() > pixel.abs(),
            Keep::First => v < *pixel,
        };
        if better || pixel.is_nan() {
            *pixel = v;
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use std::f64::consts::PI;

    use qn_tsunami::Grid;

    use super::*;

    /// A picture taken apart again.
    pub(in crate::tsunami) struct Read {
        pub header: Vec<f64>,
        pub width: usize,
        pub height: usize,
        pub values: Vec<f32>,
    }

    pub(in crate::tsunami) fn read(bytes: &[u8]) -> Read {
        let (head, body) = bytes.split_at(HEADER * 8);
        let header: Vec<f64> = head
            .as_chunks::<8>()
            .0
            .iter()
            .map(|b| f64::from_le_bytes(*b))
            .collect();
        let values: Vec<f32> = body
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b))
            .collect();
        let (width, height) = (header[4] as usize, header[5] as usize);
        assert_eq!(values.len(), width * height);
        Read {
            header,
            width,
            height,
            values,
        }
    }

    fn whole(field: &Field) -> Read {
        read(&picture(field, Keep::Largest, |_| true, f64::NAN))
    }

    /// The latitude in the middle of row `r`, by the map's own formula:
    /// `y = (1 − ln(tan φ + sec φ)/π)/2` runs evenly from the top to the
    /// bottom edge.
    fn row_latitude(p: &Read, r: usize) -> f64 {
        let y = |lat: f64| {
            let phi = lat.to_radians();
            (1.0 - (phi.tan() + 1.0 / phi.cos()).ln() / PI) / 2.0
        };
        let (top, bottom) = (y(p.header[3]), y(p.header[2]));
        let at = top + (bottom - top) * (r as f64 + 0.5) / p.height as f64;
        (PI * (1.0 - 2.0 * at)).sinh().atan().to_degrees()
    }

    #[test]
    fn rows_are_even_in_web_mercator() {
        // The value is the latitude, from the equator to 60° N.
        let grid = Grid::spherical(130.0, 160.0, 0.0, 60.0, 15).unwrap();
        let step = grid.step;
        let p = whole(&Field::from_fn(grid, |_, lat| lat));
        for (edge, want) in p.header.iter().zip([130.0, 160.0, 0.0, 60.0]) {
            assert!((edge - want).abs() < 1e-9, "{edge} for {want}");
        }
        // y(60° N) is 1.3170 and the width 30° is 0.5236.
        assert_eq!((p.width, p.height), (450, 1132));
        for r in 0..p.height {
            let (got, want) = (f64::from(p.values[r * p.width]), row_latitude(&p, r));
            assert!((got - want).abs() <= step, "row {r}: {got} for {want}");
        }
        let north = f64::from(p.values[0]);
        assert!(north > 59.9 && f64::from(p.values[p.values.len() - 1]) < 0.1);
    }

    #[test]
    fn columns_are_even_in_longitude_across_the_date_line() {
        let grid = Grid::spherical(170.0, 200.0, -10.0, 10.0, 4).unwrap();
        let p = whole(&Field::from_fn(grid, |lon, _| lon));
        assert_eq!(p.header[..4], [170.0, 200.0, -10.0, 10.0]);
        assert_eq!(p.width, 120);
        for c in 0..p.width {
            let want = 170.0 + 30.0 * (c as f64 + 0.5) / p.width as f64;
            assert!((f64::from(p.values[c]) - want).abs() < 1e-3);
        }
    }

    /// 7200 × 3600 cells are drawn on 1600 pixels, and one high cell among
    /// them is still there, at its place.
    #[test]
    fn a_thinned_picture_keeps_the_extremes() {
        let grid = Grid::spherical(120.0, 240.0, -30.0, 30.0, 60).unwrap();
        let (i, j) = grid.cell(200.25, 12.3).unwrap();
        let mut field = Field::new(grid, 0.1);
        *field.at_mut(i, j) = -7.5;
        *field.at_mut(i + 1, j) = 3.0;
        let p = whole(&field);
        assert_eq!(p.width, LONGEST);
        assert!(p.height <= LONGEST);
        let at = p.values.iter().position(|v| *v == -7.5).expect("the peak");
        let (r, c) = (at / p.width, at % p.width);
        let lon = 120.0 + 120.0 * (c as f64 + 0.5) / p.width as f64;
        assert!((lon - 200.25).abs() < 0.1, "{lon}");
        assert!((row_latitude(&p, r) - 12.3).abs() < 0.1);
        assert_eq!(p.values.iter().filter(|v| **v < 0.0).count(), 1);
    }

    #[test]
    fn a_thinned_arrival_is_the_first_of_the_pixel() {
        let grid = Grid::spherical(0.0, 100.0, 0.0, 10.0, 40).unwrap();
        let field = Field::from_fn(grid, |lon, _| lon * 100.0);
        let p = read(&picture(&field, Keep::First, |_| true, f64::NAN));
        // 4000 cells on 1600 pixels: 2.5 to a pixel.
        for c in 0..p.width {
            let left = 10_000.0 * c as f64 / p.width as f64;
            let first = f64::from(p.values[c]);
            assert!((left..left + 2.5).contains(&first), "{c}: {first}");
        }
    }

    #[test]
    fn cells_without_a_value_are_nan() {
        let grid = Grid::spherical(0.0, 2.0, 0.0, 1.0, 1).unwrap();
        let mut field = Field::new(grid, 1.0);
        field.data[1] = f32::NEG_INFINITY;
        let bytes = picture(&field, Keep::Largest, |_| true, 90.0);
        let p = read(&bytes);
        assert_eq!((p.width, p.height), (2, 1));
        assert_eq!(p.values[0], 1.0);
        assert!(p.values[1].is_nan());
        assert_eq!(p.header[6..], [90.0, 0.0]);
        let hidden = read(&picture(&field, Keep::Largest, |k| k != 0, 90.0));
        assert!(hidden.values.iter().all(|v| v.is_nan()));
    }
}
