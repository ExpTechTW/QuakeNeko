//! The picture of a tsunami simulation, 2560 pixels wide and as high as its
//! content needs. A reader judges the result from it alone, so nothing is cut and
//! every parameter is listed, also those that were not filled in.
//!
//! From top to bottom:
//! - header: title, the badge that this is no official warning, the event, the
//!   main results, and how many parameters were not filled in;
//! - the main map: highest water at sea, height at the coast in classes,
//!   isochrones of the first wave, fault, mechanism, gauges and grids, with its
//!   key; beside or below it the sea floor, the initial surface, arrivals,
//!   currents and the coast on the finest grid;
//! - coastal zones, records of the gauges, all parameters, cautions and limits,
//!   diagnostics, sources and how to cite.
//!
//! The words are in [`words`], the scales in `colour` (docs/CHARTS.md §1.4).

use rayon::prelude::*;

use super::{Palette, Theme};
use crate::text::{Align, Fonts, Style};

mod canvas;
mod colour;
mod field;
mod input;
mod map;
mod sections;
mod view;
pub mod words;

pub use input::*;

use canvas::{Canvas, Look};
use sections::{CONTENT, LEFT, PAGE_W, RIGHT};
use view::Bounds;

/// Records of gauges that are drawn; the picture says how many are left out.
const GAUGES: usize = 24;

/// Renders the PNG. The width is 2560, the height depends on the content.
pub fn render_tsunami_report(
    input: &TsunamiReportInput<'_>,
    theme: Theme,
    fonts: &Fonts,
) -> Result<Vec<u8>, String> {
    let pal = Palette::new(theme);
    let look = Look {
        pal: &pal,
        fonts,
        theme,
    };
    page(input, look)?
        .raster(pal.panel)?
        .encode_png()
        .map_err(|e| format!("failed to encode PNG: {e}"))
}

/// Lays out the whole page.
fn page<'c>(input: &TsunamiReportInput<'_>, look: Look<'c>) -> Result<Canvas<'c>, String> {
    if input.grids.is_empty() {
        return Err(words::NO_GRIDS.into());
    }
    for g in &input.grids {
        let cells = g.nx * g.ny;
        let fields = [
            g.depth,
            g.uplift,
            g.initial,
            g.max_eta,
            g.arrival_s,
            g.max_speed,
        ];
        let area = [g.west, g.east, g.south, g.north];
        if cells == 0
            || fields.iter().any(|f| f.len() != cells)
            || area.iter().any(|v| !v.is_finite())
            || g.east <= g.west
            || g.north <= g.south
        {
            return Err(words::BAD_GRID.into());
        }
    }
    if ![input.event.lat, input.event.lon]
        .iter()
        .all(|v| v.is_finite())
    {
        return Err(words::NO_PLACE.into());
    }
    let facts = Facts::of(input);
    let mut c = Canvas::new(look, PAGE_W, 0.0);
    let y = sections::header(&mut c, input, &facts);
    let y = maps(&mut c, input, &facts, y + 26.0)?;
    let y = sections::zones(&mut c, input, y + 26.0);
    let y = sections::gauges(&mut c, input, &facts, y + 26.0);
    let y = sections::cautions(&mut c, input, y + 26.0);
    let y = sections::parameters(&mut c, input, y + 26.0);
    let y = sections::sources(&mut c, input, y + 26.0);
    c.h = sections::footer(&mut c, input, y + 26.0);
    Ok(c)
}

/// The main map with its key, and the small maps beside or below it.
fn maps(
    c: &mut Canvas<'_>,
    input: &TsunamiReportInput<'_>,
    facts: &Facts,
    y: f32,
) -> Result<f32, String> {
    const GAP: f32 = 36.0;
    let look = c.look;
    let note = format!(
        "範圍 {}；外層網格 {}，共 {} 層網格",
        sections::area_text(&map::whole(input), 2, "，"),
        words::cell(input.grids[0].cells_per_degree),
        input.grids.len()
    );
    let top = sections::heading(c, LEFT, y, CONTENT, words::MAIN_MAP, &note);
    let aspect = map::whole(input).aspect() as f32;
    let beside = aspect < 1.45;
    let (w, h) = if beside {
        (1540.0, (1540.0 / aspect).clamp(1180.0, 1640.0).round())
    } else {
        (CONTENT, (CONTENT / aspect).clamp(900.0, 1500.0).round())
    };
    let list = map::panels(input, facts);
    let bottom = {
        // The key is laid out first: its height is that of the column beside it.
        main_key(c, input, facts, LEFT, top + h + 14.0, w)
    };
    let side = if beside { list.len().min(2) } else { 0 };
    let mut places = Vec::new();
    if side > 0 {
        let x = LEFT + w + GAP;
        let each = ((bottom - top - GAP * (side - 1) as f32) / side as f32).floor();
        for k in 0..side {
            places.push((x, top + k as f32 * (each + GAP), RIGHT - x, each));
        }
    }
    let mut y = bottom + 30.0;
    let rest = list.len() - side;
    let mut left = rest;
    while left > 0 {
        // Four in two rows of two, not three and one.
        let n = if left == 4 { 2 } else { left.min(3) };
        let each = ((CONTENT - GAP * (n - 1) as f32) / n as f32).floor();
        let high = (each * 0.82).clamp(620.0, 860.0).round();
        for k in 0..n {
            places.push((LEFT + k as f32 * (each + GAP), y, each, high));
        }
        y += high + 24.0;
        left -= n;
    }
    let (main, small) = rayon::join(
        || map::main_map(look, input, facts, w, h),
        || {
            list.par_iter()
                .zip(&places)
                .map(|(p, &(_, _, w, h))| map::panel(look, input, facts, p, w, h))
                .collect::<Result<Vec<_>, _>>()
        },
    );
    c.insert(LEFT, top, &main?, look.pal.sea)?;
    for (part, (x, y, ..)) in small?.iter().zip(places) {
        c.insert(x, y, part, look.pal.panel)?;
    }
    Ok(y)
}

/// The keys to the colours and signs of the main map: the bottom.
fn main_key(
    c: &mut Canvas<'_>,
    input: &TsunamiReportInput<'_>,
    facts: &Facts,
    x: f32,
    y: f32,
    w: f32,
) -> f32 {
    let half = (w - 48.0) * 0.5;
    map::Key::height(facts).draw(c, x, y, half);
    map::coast_key(c, x + half + 48.0, y, half, input.model.inundation);
    let st = Style::new(19.0, c.look.pal.fg);
    let (mut at, mut mid) = (x, y + map::KEY_H + 22.0);
    for sign in map::Sign::all(input, facts) {
        let text = sign.text(facts);
        let wide = 52.0 + c.measure(&text, &st);
        if at > x && at + wide > x + w {
            at = x;
            mid += 36.0;
        }
        sign.draw(c, at, mid, input);
        c.text(&text, at + 52.0, mid + 7.0, Align::Left, &st);
        at += wide + 30.0;
    }
    mid + 20.0
}

/// What the results amount to: the figures that several blocks need.
struct Facts {
    /// Knots of the height of the water of this run.
    height_knots: &'static [f64; 8],
    /// Highest water at sea: height, longitude, latitude.
    highest_sea: Option<(f64, f64, f64)>,
    /// Index of the highest point of the coast.
    highest_coast: Option<usize>,
    /// Lowest and highest value.
    uplift: (f64, f64),
    initial: (f64, f64),
    /// Highest speed, m/s.
    fastest: f64,
    /// When nearly all of the sea is reached, seconds: a few cells behind an
    /// island or in a bay may take hours longer.
    latest_arrival: f64,
    /// The very last arrival, seconds.
    last_arrival: f64,
    /// Seconds between two isochrones.
    arrival_step: f64,
    /// Indices of the gauges whose records are drawn, the highest first; their
    /// numbers count from 1 in this order.
    numbered: Vec<usize>,
    /// The part of the sea that the source moves.
    source_view: Bounds,
    /// Which grid the map of the coast shows, and its area.
    coast_view: Option<(usize, Bounds)>,
}

impl Facts {
    fn of(input: &TsunamiReportInput<'_>) -> Self {
        let highest_sea = highest_at_sea(input, |g| g.max_eta);
        let highest = highest_sea.map_or(0.0, |h| h.0);
        let range = |pick: for<'a> fn(&TsunamiGridInput<'a>) -> &'a [f32], sea: bool| {
            input
                .grids
                .iter()
                .map(|g| extremes(g, pick(g), sea))
                .fold((0.0f64, 0.0f64), |(lo, hi), (a, b)| (lo.min(a), hi.max(b)))
        };
        let latest = latest_arrival(&input.grids[0]);
        let highest_coast = input
            .coast
            .iter()
            .enumerate()
            .filter(|(_, p)| p.height_m.is_finite())
            .max_by(|a, b| a.1.height_m.total_cmp(&b.1.height_m))
            .map(|(k, _)| k);
        let mut numbered: Vec<usize> = (0..input.gauges.len()).collect();
        let size = |k: usize| {
            let v = input.gauges[k].max_m;
            if v.is_finite() { v } else { f64::NEG_INFINITY }
        };
        numbered.sort_by(|&a, &b| size(b).total_cmp(&size(a)).then(a.cmp(&b)));
        numbered.truncate(GAUGES);
        let uplift = range(|g| g.uplift, false);
        Self {
            height_knots: colour::height_knots(highest),
            highest_sea,
            highest_coast,
            uplift,
            initial: range(|g| g.initial, true),
            fastest: highest_at_sea(input, |g| g.max_speed).map_or(0.0, |h| h.0),
            latest_arrival: latest,
            last_arrival: range(|g| g.arrival_s, true).1,
            arrival_step: colour::arrival_step(latest, 12),
            numbered,
            source_view: source_view(input, uplift.1.max(-uplift.0)),
            coast_view: map::coast_view(input, highest_coast),
        }
    }
}

fn extremes(g: &TsunamiGridInput<'_>, field: &[f32], sea: bool) -> (f64, f64) {
    let (lo, hi) = field
        .par_iter()
        .zip(g.depth)
        .filter(|(v, d)| v.is_finite() && (!sea || **d > 0.0))
        .fold(
            || (0.0f32, 0.0f32),
            |(lo, hi), (v, _)| (lo.min(*v), hi.max(*v)),
        )
        .reduce(|| (0.0, 0.0), |a, b| (a.0.min(b.0), a.1.max(b.1)));
    (f64::from(lo), f64::from(hi))
}

/// The time by which 99.5 % of the cells that the wave reaches are reached, in
/// whole minutes.
fn latest_arrival(g: &TsunamiGridInput<'_>) -> f64 {
    let mut minutes: Vec<usize> = Vec::new();
    let mut all = 0;
    for v in g.arrival_s.iter().filter(|v| v.is_finite() && **v >= 0.0) {
        let k = ((v / 60.0) as usize).min(60 * 24 * 30);
        if k >= minutes.len() {
            minutes.resize(k + 1, 0);
        }
        minutes[k] += 1;
        all += 1;
    }
    let mut sum = 0;
    minutes
        .iter()
        .position(|n| {
            sum += n;
            sum as f64 >= all as f64 * 0.995
        })
        .map_or(0.0, |k| (k + 1) as f64 * 60.0)
}

/// The highest value of a field at sea and its place (longitude, latitude), on the
/// finest grid of every place.
fn highest_at_sea(
    input: &TsunamiReportInput<'_>,
    pick: for<'a> fn(&TsunamiGridInput<'a>) -> &'a [f32],
) -> Option<(f64, f64, f64)> {
    (0..input.grids.len())
        .filter_map(|k| highest_of_grid(input, k, pick(&input.grids[k])))
        .max_by(|a, b| a.0.total_cmp(&b.0))
}

/// The same for grid `k`, without the part that a finer grid covers.
fn highest_of_grid(
    input: &TsunamiReportInput<'_>,
    k: usize,
    field: &[f32],
) -> Option<(f64, f64, f64)> {
    let g = &input.grids[k];
    let (dx, dy) = (
        (g.east - g.west) / g.nx as f64,
        (g.north - g.south) / g.ny as f64,
    );
    let place = |i: usize, j: usize| {
        (
            g.west + (i as f64 + 0.5) * dx,
            g.south + (j as f64 + 0.5) * dy,
        )
    };
    let finer: Vec<Bounds> = input
        .grids
        .iter()
        .filter(|o| o.parent == Some(k))
        .map(self::field::bounds)
        .collect();
    let best = (0..g.ny)
        .into_par_iter()
        .filter_map(|j| {
            let mut best: Option<(f32, usize, usize)> = None;
            for i in 0..g.nx {
                let n = j * g.nx + i;
                let v = field[n];
                if v.is_finite() && g.depth[n] > 0.0 && best.is_none_or(|b| v > b.0) {
                    let (lon, lat) = place(i, j);
                    if !finer.iter().any(|b| b.holds(lon, lat)) {
                        best = Some((v, i, j));
                    }
                }
            }
            best
        })
        .reduce_with(|a, b| if b.0 > a.0 { b } else { a })?;
    let (lon, lat) = place(best.1, best.2);
    Some((f64::from(best.0), lon, lat))
}

/// The faults and where the sea floor moves by more than a tenth of the most.
fn source_view(input: &TsunamiReportInput<'_>, most: f64) -> Bounds {
    let mut area = Bounds::point(input.event.lon, input.event.lat);
    for f in &input.faults {
        for (lon, lat) in view::fault_corners(f) {
            area.add(lon, lat);
        }
    }
    let g = &input.grids[0];
    if most > 0.0 {
        let least = (most * 0.1) as f32;
        let whole = field::bounds(g);
        for j in 0..g.ny {
            let row = &g.uplift[j * g.nx..(j + 1) * g.nx];
            let moved = |v: &f32| v.abs() >= least;
            let (Some(a), Some(b)) = (row.iter().position(moved), row.iter().rposition(moved))
            else {
                continue;
            };
            let lat = whole.south + (whole.north - whole.south) * (j as f64 + 0.5) / g.ny as f64;
            for i in [a, b] {
                let part = (i as f64 + 0.5) / g.nx as f64;
                area.add(whole.west + (whole.east - whole.west) * part, lat);
            }
        }
    }
    area.grown(0.14).around(0.4)
}

#[cfg(test)]
mod tests;
