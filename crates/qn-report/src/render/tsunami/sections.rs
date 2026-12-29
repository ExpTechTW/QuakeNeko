//! The blocks of the page that are not maps: header, zones, gauges, parameters
//! and notes. Each draws itself from `y` downwards and returns where it ends;
//! nothing is cut, a block grows.

use qn_core::time;
use tiny_skia::{Color, Pixmap, Stroke};

use super::super::{alpha, draw_neko_logo, words as shared};
use super::canvas::{Canvas, dashed, polyline, solid, wrap};
use super::colour::coast_class;
use super::map::{coast_mark, number_tag, round_step};
use super::view::{Bounds, degree_label, near};
use super::words;
use super::{
    Facts, TsunamiCoastInput, TsunamiGaugeInput, TsunamiGiver, TsunamiParameterInput,
    TsunamiProvenance, TsunamiReportInput, TsunamiValue, TsunamiZoneInput,
};
use crate::basemap::Basemap;
use crate::text::{Align, Style};

pub(super) const PAGE_W: f32 = 2560.0;
pub(super) const LEFT: f32 = 56.0;
pub(super) const RIGHT: f32 = PAGE_W - LEFT;
pub(super) const CONTENT: f32 = RIGHT - LEFT;
/// Between the two halves of the page.
const GUTTER: f32 = 40.0;
const HALF: f32 = (CONTENT - GUTTER) / 2.0;

const TEXT: f32 = 20.0;
const LINE: f32 = 28.0;

/// Draws `text` in as many lines as `w` needs: the baseline after the last.
fn paragraph(
    c: &mut Canvas<'_>,
    x: f32,
    baseline: f32,
    w: f32,
    text: &str,
    st: &Style,
    step: f32,
) -> f32 {
    let mut y = baseline;
    for line in wrap(c.look.fonts, text, w, st) {
        c.text(&line, x, y, Align::Left, st);
        y += step;
    }
    y
}

/// The title of a section with a remark beside it, or under it when there is no
/// room: the top of what follows.
pub(super) fn heading(c: &mut Canvas<'_>, x: f32, y: f32, w: f32, title: &str, note: &str) -> f32 {
    let pal = c.look.pal;
    let st = Style::new(28.0, pal.fg).bold();
    let small = Style::new(19.0, pal.muted);
    c.hline(x, x + w, y, pal.border);
    let base = y + 44.0;
    let used = c.text(title, x, base, Align::Left, &st) + 20.0;
    if note.is_empty() {
        return base + 20.0;
    }
    let lines = wrap(c.look.fonts, note, w - used, &small);
    if lines.len() == 1 {
        c.text(note, x + used, base, Align::Left, &small);
        return base + 20.0;
    }
    paragraph(c, x, base + 32.0, w, note, &small, 26.0) - 8.0
}

/// A yellow triangle with a mark, `size` high, its middle at (`x`, `y`).
pub(super) fn warning(c: &mut Canvas<'_>, x: f32, y: f32, size: f32, fill: Color, ink: Color) {
    let r = size * 0.56;
    let points = [
        (x, y - r),
        (x + r * 1.05, y + r * 0.8),
        (x - r * 1.05, y + r * 0.8),
    ];
    let path = polyline(&points, true);
    c.stroke(path.clone(), fill, solid(size * 0.14));
    c.fill(path, fill);
    c.line(
        (x, y - r * 0.38),
        (x, y + r * 0.2),
        ink,
        solid((size * 0.11).max(1.6)),
    );
    c.circle(x, y + r * 0.54, (size * 0.065).max(1.1), ink);
}

// =============================================================================
// Times
// =============================================================================

/// `14:46` of the display zone, with the date when it is not that of the origin.
fn clock(input: &TsunamiReportInput<'_>, after_s: f64) -> Option<String> {
    let origin = input.event.time.filter(|t| t.is_finite())?;
    let local = |t: f64| t + f64::from(input.utc_offset_s);
    let (a, b) = (local(origin), local(origin + after_s));
    // The minute that the time belongs to, not the nearest one.
    let pattern = if time::format(a, "%F") == time::format(b, "%F") {
        "%H:%M"
    } else {
        "%m/%d %H:%M"
    };
    Some(time::format(b, pattern))
}

/// `14:46（26 分後）`, or `26 分後` without an origin time.
fn arrival(input: &TsunamiReportInput<'_>, after_s: Option<f64>) -> String {
    match after_s.filter(|s| s.is_finite()) {
        None => words::NOT_REACHED.into(),
        Some(s) => match clock(input, s) {
            Some(at) => format!("{at}（{}）", words::arrives(s)),
            None => words::arrives(s),
        },
    }
}

fn full_time(input: &TsunamiReportInput<'_>, t: f64) -> String {
    format!(
        "{}（{}）",
        time::format(t + f64::from(input.utc_offset_s), "%Y-%m-%d %H:%M:%S"),
        words::zone(input.utc_offset_s)
    )
}

// =============================================================================
// Header
// =============================================================================

struct Fact {
    label: String,
    value: String,
    note: String,
}

fn facts_of_event(input: &TsunamiReportInput<'_>) -> Vec<Fact> {
    let e = &input.event;
    let fact = |label: &str, value: String, note: String| Fact {
        label: label.into(),
        value,
        note,
    };
    let (when, when_note) = match e.time.filter(|t| t.is_finite()) {
        Some(t) => (full_time(input, t), String::new()),
        None => (words::NO_TIME.into(), words::NO_TIME_NOTE.into()),
    };
    let area = Basemap::embedded()
        .ok()
        .and_then(|m| m.describe_taiwan_place(near(e.lon, 0.0), e.lat));
    let fault = match input.faults[..] {
        [] => (words::NONE.to_string(), String::new()),
        [f] => (
            format!(
                "{} × {} km",
                words::number(f.length_km, 0),
                words::number(f.width_km, 0)
            ),
            format!(
                "滑移 {} m · 走向 {}° · 傾角 {}° · 滑移角 {}°",
                words::number(f.slip_m, 2),
                words::number(f.strike, 0),
                words::number(f.dip, 0),
                words::number(f.rake, 0)
            ),
        ),
        _ => {
            let most = input.faults.iter().map(|f| f.slip_m).fold(0.0, f64::max);
            (
                format!("{} 片", input.faults.len()),
                format!("最大滑移 {} m", words::number(most, 2)),
            )
        }
    };
    let parameter = |key| input.parameters.iter().find(|p| p.key == key);
    // The depth that was calculated with, when nobody measured one.
    let depth_note = parameter("depth_km")
        .map(|p| match p.provenance {
            TsunamiProvenance::Assumed => format!("計算時假設 {}", value_text(input, p)),
            TsunamiProvenance::Derived => {
                let reason = words::method(p.method).unwrap_or(p.method);
                format!("計算採用 {}：{reason}", value_text(input, p))
            }
            TsunamiProvenance::Event(g @ TsunamiGiver::HeldDepth) => words::giver(g).into(),
            _ => String::new(),
        })
        .unwrap_or_default();
    vec![
        fact(words::ORIGIN_TIME, when, when_note),
        fact(
            words::EPICENTRE,
            words::place(e.lat, e.lon, 3),
            area.unwrap_or_default(),
        ),
        fact(
            words::MAGNITUDE,
            // As the list of parameters has it.
            parameter("mw").map_or_else(
                || format!("Mw {}", words::number(e.mw, 1)),
                |p| format!("Mw {}", value_text(input, p)),
            ),
            String::new(),
        ),
        fact(
            words::DEPTH,
            match e.depth_km.filter(|d| d.is_finite()) {
                Some(d) => format!("{} km", words::number(d, 1)),
                None => words::NOT_FILLED.into(),
            },
            depth_note,
        ),
        fact(words::FAULT, fault.0, fault.1),
    ]
}

fn facts_of_run(input: &TsunamiReportInput<'_>, facts: &Facts) -> Vec<Fact> {
    let m = &input.model;
    let countries: Vec<&str> = m.countries.iter().map(|c| words::country(c)).collect();
    let mut out = vec![Fact {
        label: words::MODEL.into(),
        value: m.name.into(),
        note: format!(
            "{}{}{}{}{}",
            countries.join("、"),
            words::SEP,
            m.institute,
            words::SEP,
            words::equations(m.equations)
        ),
    }];
    out.push(Fact {
        label: words::HIGHEST_SEA.into(),
        value: facts
            .highest_sea
            .map_or(words::NONE.into(), |h| format!("{} m", words::figures(h.0))),
        note: facts
            .highest_sea
            .map(|h| words::place(h.2, h.1, 2))
            .unwrap_or_default(),
    });
    let peak = facts.highest_coast.map(|k| &input.coast[k]);
    out.push(Fact {
        label: words::HIGHEST_COAST.into(),
        value: peak.map_or(words::NO_COAST.into(), |p| {
            format!("{} m", words::figures(f64::from(p.height_m)))
        }),
        note: peak
            .map(|p| {
                let place = words::place(p.lat, p.lon, 2);
                match zone_of_peak(input, p) {
                    Some(z) => format!("{}{}{place}", z.name, words::SEP),
                    None => place,
                }
            })
            .unwrap_or_default(),
    });
    let first = input
        .coast
        .iter()
        .filter_map(|p| p.arrival_s.map(|s| (f64::from(s), p)))
        .filter(|(s, _)| s.is_finite())
        .min_by(|a, b| a.0.total_cmp(&b.0));
    out.push(Fact {
        label: words::FIRST_ARRIVAL.into(),
        value: match (first, peak) {
            (Some((s, _)), _) => arrival(input, Some(s)),
            (None, Some(_)) => words::NOT_REACHED.into(),
            (None, None) => words::NO_COAST.into(),
        },
        note: first
            .map(|(_, p)| words::place(p.lat, p.lon, 2))
            .unwrap_or_default(),
    });
    out.push(Fact {
        label: words::DURATION.into(),
        value: words::after(input.duration_s),
        note: format!("計算耗時 {}", words::took(input.diagnostics.elapsed_s)),
    });
    out
}

/// The zone whose highest point is `peak`; the highest point of the whole coast
/// may be in none.
fn zone_of_peak<'a, 'i>(
    input: &'i TsunamiReportInput<'a>,
    peak: &TsunamiCoastInput,
) -> Option<&'i TsunamiZoneInput<'a>> {
    input.zones.iter().find(|z| {
        (z.max_lat - peak.lat).abs() < 1e-6 && near(z.max_lon - peak.lon, 0.0).abs() < 1e-6
    })
}

/// Title, badge, event, the main facts and how much was filled in.
pub(super) fn header(c: &mut Canvas<'_>, input: &TsunamiReportInput<'_>, facts: &Facts) -> f32 {
    let pal = c.look.pal;
    let title = Style::new(60.0, pal.fg).bold();
    let used = c.text(words::TITLE, LEFT, 108.0, Align::Left, &title);

    // The badge: a filled plate, the first thing seen after the title.
    let st = Style::new(30.0, pal.background).bold();
    let x = LEFT + used + 36.0;
    let w = c.measure(words::NOT_OFFICIAL, &st) + 90.0;
    c.round_rect([x, 56.0, x + w, 116.0], 6.0, pal.warn);
    warning(c, x + 38.0, 87.0, 32.0, pal.background, pal.warn);
    c.text(words::NOT_OFFICIAL, x + 68.0, 97.0, Align::Left, &st);

    let brand = Style::new(32.0, pal.fg).bold();
    let used = c.text(shared::BRAND, RIGHT, 92.0, Align::Right, &brand);
    if let Some(mut logo) = Pixmap::new(48, 48) {
        draw_neko_logo(&mut logo, 0.0, 0.0, 48.0, pal.fg, pal.accent);
        c.image((RIGHT - used - 60.0) as i32, 56, logo);
    }
    c.text(
        input.app_version,
        RIGHT,
        120.0,
        Align::Right,
        &Style::new(18.0, pal.muted),
    );

    let name = input.event.name.map(str::trim).filter(|n| !n.is_empty());
    let st = Style::new(38.0, if name.is_some() { pal.fg } else { pal.muted }).bold();
    let mut y = paragraph(
        c,
        LEFT,
        176.0,
        CONTENT,
        name.unwrap_or(words::UNNAMED),
        &st,
        48.0,
    ) - 24.0;

    let rows = [facts_of_event(input), facts_of_run(input, facts)];
    let widths = fact_widths(c, &rows);
    for row in rows {
        c.hline(LEFT, RIGHT, y, pal.border);
        y = fact_row(c, &row, &widths, y + 8.0) + 14.0;
    }
    filled_in(c, input, y)
}

const FACT_GAP: f32 = 36.0;

fn fact_styles(c: &Canvas<'_>) -> [Style; 3] {
    let pal = c.look.pal;
    [
        Style::new(19.0, pal.muted),
        Style::new(31.0, pal.fg).bold(),
        Style::new(19.0, pal.muted),
    ]
}

/// Widths of the columns of all rows together. A value stays on one line, a
/// note may take two; what is left goes to the notes that could use it.
fn fact_widths(c: &Canvas<'_>, rows: &[Vec<Fact>]) -> Vec<f32> {
    let [label, value, note] = fact_styles(c);
    let n = rows.iter().map(Vec::len).max().unwrap_or(1);
    let widest = |k: usize, of: &dyn Fn(&Fact) -> f32| {
        rows.iter()
            .filter_map(|r| r.get(k))
            .map(of)
            .fold(0.0, f32::max)
    };
    let least: Vec<f32> = (0..n)
        .map(|k| {
            widest(k, &|f| {
                c.measure(&f.value, &value)
                    .max(c.measure(&f.label, &label))
                    .max(c.measure(&f.note, &note) * 0.56)
            })
        })
        .collect();
    let more: Vec<f32> = (0..n)
        .map(|k| (widest(k, &|f| c.measure(&f.note, &note)) + 1.0 - least[k]).max(0.0))
        .collect();
    let room = CONTENT - FACT_GAP * (n - 1) as f32;
    let sum: f32 = least.iter().sum();
    if sum > room {
        return least.iter().map(|w| w * room / sum).collect();
    }
    let wanted: f32 = more.iter().sum();
    let share = ((room - sum) / wanted.max(1.0)).min(1.0);
    let rest = (room - sum - wanted * share) / n as f32;
    least
        .iter()
        .zip(more)
        .map(|(w, m)| w + m * share + rest)
        .collect()
}

/// Facts side by side: the bottom.
fn fact_row(c: &mut Canvas<'_>, row: &[Fact], widths: &[f32], top: f32) -> f32 {
    let [label, value, note] = fact_styles(c);
    let mut x = LEFT;
    let mut bottom = top;
    for (f, w) in row.iter().zip(widths) {
        c.text(&f.label, x, top + 26.0, Align::Left, &label);
        let y = paragraph(c, x, top + 64.0, *w, &f.value, &value, 40.0) - 40.0;
        let y = if f.note.is_empty() {
            y + 12.0
        } else {
            paragraph(c, x, y + 30.0, *w, &f.note, &note, 26.0) - 14.0
        };
        bottom = bottom.max(y);
        x += w + FACT_GAP;
    }
    bottom
}

struct Counts {
    all: usize,
    entered: usize,
    event: usize,
    not_filled: usize,
    assumed: usize,
}

fn count(parameters: &[TsunamiParameterInput<'_>]) -> Counts {
    let of =
        |f: fn(TsunamiProvenance) -> bool| parameters.iter().filter(|p| f(p.provenance)).count();
    Counts {
        all: parameters.len(),
        entered: of(|p| matches!(p, TsunamiProvenance::Entered | TsunamiProvenance::Unused)),
        event: of(|p| matches!(p, TsunamiProvenance::Event(_))),
        not_filled: of(not_filled),
        assumed: of(|p| p == TsunamiProvenance::Assumed),
    }
}

pub(super) fn not_filled(p: TsunamiProvenance) -> bool {
    match p {
        TsunamiProvenance::Derived
        | TsunamiProvenance::Default
        | TsunamiProvenance::Assumed
        | TsunamiProvenance::Missing => true,
        TsunamiProvenance::Entered | TsunamiProvenance::Event(_) | TsunamiProvenance::Unused => {
            false
        }
    }
}

/// The strip that tells how much of the input is not the user's.
fn filled_in(c: &mut Canvas<'_>, input: &TsunamiReportInput<'_>, y: f32) -> f32 {
    let pal = c.look.pal;
    let n = count(&input.parameters);
    let bold = Style::new(24.0, pal.fg).bold();
    let plain = Style::new(20.0, pal.fg);
    let b = [LEFT, y, RIGHT, y + 54.0];
    c.round_rect(b, 4.0, pal.raised);
    let base = y + 36.0;
    let mut x = LEFT + 18.0;
    if n.all == 0 {
        c.text(words::NO_PARAMETERS, x, base, Align::Left, &plain);
        return b[3];
    }
    if n.not_filled > 0 {
        warning(c, x + 14.0, y + 28.0, 26.0, pal.warn, pal.background);
        x += 42.0;
    }
    x += c.text(
        &words::count(n.not_filled, n.assumed),
        x,
        base,
        Align::Left,
        &bold,
    ) + 32.0;
    x += c.text(
        &words::total(n.all, n.entered, n.event),
        x,
        base,
        Align::Left,
        &plain,
    ) + 32.0;
    if !input.cautions.is_empty() {
        c.text(
            &words::cautions_count(input.cautions.len()),
            x,
            base,
            Align::Left,
            &plain,
        );
    }
    b[3]
}

// =============================================================================
// Zones
// =============================================================================

/// A column of a table: its title, width and alignment.
struct Column {
    title: &'static str,
    w: f32,
    align: Align,
}

fn columns(list: &[(&'static str, f32, Align)], width: f32) -> Vec<Column> {
    let sum: f32 = list.iter().map(|c| c.1).sum();
    list.iter()
        .map(|&(title, w, align)| Column {
            title,
            w: w * width / sum,
            align,
        })
        .collect()
}

const CELL_PAD: f32 = 9.0;

impl Column {
    /// Where the text of the column stands, `x` being its left edge.
    fn at(&self, x: f32) -> f32 {
        match self.align {
            Align::Left => x + CELL_PAD,
            Align::Center => x + self.w * 0.5,
            Align::Right => x + self.w - CELL_PAD,
        }
    }

    fn room(&self) -> f32 {
        self.w - 2.0 * CELL_PAD
    }
}

fn table_head(c: &mut Canvas<'_>, cols: &[Column], x: f32, y: f32) -> f32 {
    let pal = c.look.pal;
    let st = Style::new(18.0, pal.muted);
    let mut at = x;
    for col in cols {
        c.text(col.title, col.at(at), y + 23.0, col.align, &st);
        at += col.w;
    }
    c.hline(x, at, y + 34.0, pal.border);
    y + 35.0
}

/// Where to cut a list of heights so that both halves are about as high; the
/// first is not the shorter one.
fn halves(heights: &[f32]) -> usize {
    let whole: f32 = heights.iter().sum();
    let mut sum = 0.0;
    heights
        .iter()
        .position(|h| {
            sum += h;
            sum >= whole * 0.5 - 0.01
        })
        .map_or(0, |k| k + 1)
}

/// Where the limits of a class stand in their column, right of the mark.
const CLASS_TEXT: f32 = 36.0;

pub(super) fn zones(c: &mut Canvas<'_>, input: &TsunamiReportInput<'_>, y: f32) -> f32 {
    let pal = c.look.pal;
    let mut order: Vec<&TsunamiZoneInput<'_>> = input.zones.iter().collect();
    let key = |v: f64| if v.is_finite() { v } else { f64::NEG_INFINITY };
    order.sort_by(|a, b| {
        key(b.height_m)
            .total_cmp(&key(a.height_m))
            .then(key(b.max_m).total_cmp(&key(a.max_m)))
            .then(a.name.cmp(b.name))
    });
    // The country stands in the rows only when there are several.
    let one_country = order
        .first()
        .map(|z| z.country)
        .filter(|c| !c.is_empty() && order.iter().all(|z| z.country == *c));
    let note = if order.is_empty() {
        String::new()
    } else {
        let whose = match one_country {
            Some(code) => format!("（{}）", words::country(code)),
            None => String::new(),
        };
        format!(
            "共 {} 區{whose}，依分區波高排序；格點為該區使用的海岸格點數",
            order.len()
        )
    };
    let y = heading(c, LEFT, y, CONTENT, words::ZONES, &note);
    let st = Style::new(TEXT, pal.fg);
    // Names are in the language of the country; only the bold faces have all of
    // the Japanese characters.
    let name = st.bold();
    if order.is_empty() {
        c.text(words::NO_ZONES, LEFT, y + 24.0, Align::Left, &st);
        return y + 44.0;
    }
    let cols = columns(
        &[
            (words::COL_ZONE, 250.0, Align::Left),
            (words::COL_HEIGHT, 120.0, Align::Right),
            (words::COL_CLASS, 98.0, Align::Left),
            (words::COL_MAX, 86.0, Align::Right),
            (words::COL_MEAN, 86.0, Align::Right),
            (words::COL_ARRIVAL, 302.0, Align::Left),
            (words::COL_PLACE, 200.0, Align::Left),
            (words::COL_POINTS, 62.0, Align::Right),
        ],
        HALF,
    );
    let rows: Vec<Vec<Vec<String>>> = order
        .iter()
        .map(|z| {
            // The country goes to a line of its own rather than in halves.
            let mut title = z.name.to_string();
            if one_country.is_none() && !z.country.is_empty() {
                let country = format!("（{}）", words::country(z.country));
                let whole = format!("{title}{country}");
                title = if c.measure(&whole, &name) <= cols[0].room() {
                    whole
                } else {
                    format!("{title}\n{country}")
                };
            }
            let place = if z.max_lat.is_finite() && z.max_lon.is_finite() {
                words::place(z.max_lat, z.max_lon, 2)
            } else {
                words::NONE.into()
            };
            [
                title,
                words::figures(z.height_m),
                words::zone_class(z.class).unwrap_or(z.class).into(),
                words::figures(z.max_m),
                words::figures(z.mean_m),
                arrival(input, z.arrival_s),
                place,
                z.points.to_string(),
            ]
            .iter()
            .zip(&cols)
            .enumerate()
            .map(|(n, (t, col))| {
                let room = if n == 2 {
                    col.w - CLASS_TEXT
                } else {
                    col.room()
                };
                wrap(c.look.fonts, t, room, if n == 0 { &name } else { &st })
            })
            .collect()
        })
        .collect();
    let height =
        |row: &Vec<Vec<String>>| 8.0 + 26.0 * row.iter().map(Vec::len).max().unwrap_or(1) as f32;
    let heights: Vec<f32> = rows.iter().map(height).collect();
    let cut = if rows.len() < 4 {
        rows.len()
    } else {
        halves(&heights)
    };
    let mut bottom = y;
    for (half, range) in [(0, 0..cut), (1, cut..rows.len())] {
        if range.is_empty() {
            continue;
        }
        let x = LEFT + half as f32 * (HALF + GUTTER);
        let mut top = table_head(c, &cols, x, y);
        for k in range {
            let h = heights[k];
            if k % 2 == 1 {
                c.rect([x, top, x + HALF, top + h], alpha(pal.raised, 0.55));
            }
            let mut at = x;
            for (n, (cell, col)) in rows[k].iter().zip(&cols).enumerate() {
                // The colour of the marks on the map, the limits of the country.
                let mut left = col.at(at);
                if n == 2 {
                    let class = coast_class(order[k].height_m);
                    coast_mark(c, at + 20.0, top + 18.0, class, 7.0);
                    left = at + CLASS_TEXT;
                }
                for (l, line) in cell.iter().enumerate() {
                    let base = top + 25.0 + 26.0 * l as f32;
                    let st = if n == 0 { &name } else { &st };
                    c.text(line, left, base, col.align, st);
                }
                at += col.w;
            }
            top += h;
        }
        bottom = bottom.max(top);
    }
    let small = Style::new(18.0, pal.muted);
    paragraph(
        c,
        LEFT,
        bottom + 30.0,
        CONTENT,
        words::ZONE_NOTE,
        &small,
        26.0,
    ) + 2.0
}

// =============================================================================
// Gauges
// =============================================================================

const GAUGE_COLUMNS: usize = 4;
const PLOT_H: f32 = 150.0;

pub(super) fn gauges(
    c: &mut Canvas<'_>,
    input: &TsunamiReportInput<'_>,
    facts: &Facts,
    y: f32,
) -> f32 {
    let pal = c.look.pal;
    let (shown, all) = (facts.numbered.len(), input.gauges.len());
    let note = if all == 0 {
        String::new()
    } else if shown < all {
        format!(
            "依最大波高排序，繪出 {shown} 站，另有 {} 站未繪。{}",
            all - shown,
            words::GAUGE_AXES
        )
    } else {
        format!("共 {all} 站，依最大波高排序。{}", words::GAUGE_AXES)
    };
    let mut y = heading(c, LEFT, y, CONTENT, words::GAUGES, &note);
    if shown == 0 {
        let st = Style::new(TEXT, pal.fg);
        c.text(words::NO_GAUGES, LEFT, y + 24.0, Align::Left, &st);
        return y + 44.0;
    }
    const GAP: f32 = 32.0;
    let w = (CONTENT - GAP * (GAUGE_COLUMNS - 1) as f32) / GAUGE_COLUMNS as f32;
    for (row, list) in facts.numbered.chunks(GAUGE_COLUMNS).enumerate() {
        let name = Style::new(21.0, pal.fg).bold();
        let names: Vec<Vec<String>> = list
            .iter()
            .map(|&k| {
                let g = &input.gauges[k];
                let text = if g.id.is_empty() || g.id == g.name {
                    g.name.to_string()
                } else {
                    format!("{}（{}）", g.name, g.id)
                };
                wrap(c.look.fonts, &text, w - 56.0, &name)
            })
            .collect();
        let lines = names.iter().map(Vec::len).max().unwrap_or(1);
        for (n, (&k, name_lines)) in list.iter().zip(&names).enumerate() {
            let x = LEFT + n as f32 * (w + GAP);
            let number = row * GAUGE_COLUMNS + n + 1;
            let tag = Style::new(19.0, pal.fg).bold();
            let text = number.to_string();
            let tag_w = c.measure(&text, &tag) + 16.0;
            number_tag(c, [x, y + 4.0, x + tag_w, y + 32.0], &text, &tag);
            for (l, line) in name_lines.iter().enumerate() {
                let base = y + 26.0 + 27.0 * l as f32;
                c.text(line, x + tag_w.max(36.0) + 10.0, base, Align::Left, &name);
            }
            let top = y + 27.0 * lines as f32 + 8.0;
            gauge(c, input, &input.gauges[k], x, top, w);
        }
        y += 27.0 * lines as f32 + 8.0 + 52.0 + PLOT_H + 54.0;
    }
    y
}

/// The record of one gauge.
fn gauge(
    c: &mut Canvas<'_>,
    input: &TsunamiReportInput<'_>,
    g: &TsunamiGaugeInput<'_>,
    x: f32,
    y: f32,
    w: f32,
) {
    let pal = c.look.pal;
    let small = Style::new(17.0, pal.muted);
    let about = [
        format!("水深 {} m", words::number(g.depth_m, 0)),
        format!("格距 {} km", words::number(g.cell_km, 1)),
        format!("距測站 {} km", words::number(g.distance_km, 1)),
    ]
    .join(words::SEP);
    c.text(&about, x, y + 17.0, Align::Left, &small);

    // Values, each with the mark it has in the plot.
    let st = Style::new(17.0, pal.fg);
    let base = y + 43.0;
    let mid = base - 6.0;
    let mut at = x;
    let text = match g.arrival_s.filter(|s| s.is_finite()) {
        Some(s) => {
            c.line(
                (at + 4.0, mid - 9.0),
                (at + 4.0, mid + 9.0),
                pal.muted,
                dashed(2.0, 5.0, 3.0),
            );
            at += 14.0;
            format!("{} {}", words::ARRIVES, words::arrives(s))
        }
        None => words::NO_ARRIVAL.to_string(),
    };
    at += c.text(&text, at, base, Align::Left, &st) + 20.0;
    if g.max_m.is_finite() {
        peak_mark(c, at + 6.0, mid);
        at += 18.0;
        let text = format!(
            "{} {} m（{}）",
            words::HIGHEST,
            words::figures(g.max_m),
            words::after(g.max_time_s)
        );
        at += c.text(&text, at, base, Align::Left, &st) + 20.0;
    }
    if g.min_m.is_finite() {
        let text = format!("{} {} m", words::LOWEST, words::figures(g.min_m));
        c.text(&text, at, base, Align::Left, &st);
    }

    let plot = [x + 62.0, y + 58.0, x + w, y + 58.0 + PLOT_H];
    c.rect(plot, pal.background);
    let values: Vec<f32> = g.eta.iter().copied().filter(|v| v.is_finite()).collect();
    let tick = Style::new(16.0, pal.muted);
    if values.is_empty() || !(g.step_s > 0.0 && input.duration_s > 0.0) {
        let (cx, cy) = ((plot[0] + plot[2]) * 0.5, (plot[1] + plot[3]) * 0.5 + 6.0);
        c.text(words::NO_SERIES, cx, cy, Align::Center, &tick);
        c.frame(plot, 0.0, pal.axis, 1.0);
        return;
    }
    // One axis with zero in it and round steps; a little room at both ends, so
    // that the mark of the highest value is whole.
    let (lo, hi) = values.iter().fold((0.0f64, 0.0f64), |(a, b), v| {
        (a.min(f64::from(*v)), b.max(f64::from(*v)))
    });
    let span = (hi - lo).max(1e-4);
    let (low_end, high_end) = (lo - span * 0.07, hi + span * 0.07);
    let step = round_step(span / 6.0);
    let decimals = (-step.log10().floor()).max(0.0) as usize;
    let to_y = |v: f64| {
        let f = (v - low_end) / (high_end - low_end);
        plot[3] - f as f32 * (plot[3] - plot[1])
    };
    let (k0, k1) = (
        (low_end / step).ceil() as i64,
        (high_end / step).floor() as i64,
    );
    for k in k0..=k1 {
        let v = k as f64 * step;
        let at = to_y(v).round();
        let ink = if k == 0 { pal.muted } else { pal.grid };
        c.hline(plot[0], plot[2], at.min(plot[3] - 1.0), ink);
        c.text(
            &words::number(v, decimals),
            plot[0] - 8.0,
            at + 6.0,
            Align::Right,
            &tick,
        );
    }
    // Time: whole hours, or minutes in a short run.
    let long = input.duration_s;
    let (unit, name) = if long > 2.5 * 3600.0 {
        (3600.0, "時")
    } else {
        (60.0, "分")
    };
    let steps: &[f64] = if unit == 60.0 {
        &[5.0, 10.0, 15.0, 30.0]
    } else {
        &[0.5, 1.0, 2.0, 3.0, 6.0, 12.0, 24.0]
    };
    let step_t = steps
        .iter()
        .copied()
        .find(|s| long / unit / s <= 7.0)
        .unwrap_or(24.0);
    let to_x = |s: f64| plot[0] + (s / long) as f32 * (plot[2] - plot[0]);
    for k in 0..=(long / unit / step_t + 1e-6).floor() as i64 {
        let v = k as f64 * step_t;
        let at = to_x(v * unit);
        c.rect([at - 0.5, plot[1], at + 0.5, plot[3]], pal.grid);
        let last = at > plot[2] - 30.0;
        let text = words::number(v, usize::from(step_t < 1.0));
        let (tx, align) = if last {
            (plot[2] - 24.0, Align::Right)
        } else {
            (at, Align::Center)
        };
        c.text(&text, tx, plot[3] + 21.0, align, &tick);
    }
    c.text(name, plot[2], plot[3] + 21.0, Align::Right, &tick);

    let width = plot[2] - plot[0];
    // At most two points a pixel: the highest and the lowest of its samples.
    let n = g.eta.len();
    let every = (n as f32 / width).ceil().max(1.0) as usize;
    let mut part: Vec<(f32, f32)> = Vec::new();
    let flush = |c: &mut Canvas<'_>, part: &mut Vec<(f32, f32)>| {
        if part.len() > 1 {
            c.stroke(polyline(part, false), pal.trace, solid(1.6));
        }
        part.clear();
    };
    for (k, chunk) in g.eta.chunks(every).enumerate() {
        let t = (k * every) as f64 * g.step_s;
        if t > long * 1.001 {
            break;
        }
        let finite: Vec<f64> = chunk
            .iter()
            .filter(|v| v.is_finite())
            .map(|v| f64::from(*v))
            .collect();
        if finite.is_empty() {
            flush(c, &mut part);
            continue;
        }
        let high = finite.iter().copied().fold(f64::MIN, f64::max);
        let low = finite.iter().copied().fold(f64::MAX, f64::min);
        let px = to_x(t.min(long));
        if every > 1 && high > low {
            let first_high = finite.first() == Some(&high);
            let (a, b) = if first_high { (high, low) } else { (low, high) };
            part.push((px, to_y(a)));
            part.push((px, to_y(b)));
        } else {
            part.push((px, to_y(high)));
        }
    }
    flush(c, &mut part);
    if let Some(s) = g.arrival_s.filter(|s| s.is_finite() && *s <= long) {
        let at = to_x(s);
        c.line(
            (at, plot[1]),
            (at, plot[3]),
            pal.muted,
            dashed(1.5, 6.0, 4.0),
        );
    }
    if g.max_m.is_finite() && g.max_time_s <= long && g.max_m <= high_end {
        peak_mark(c, to_x(g.max_time_s), to_y(g.max_m));
    }
    c.frame(plot, 0.0, pal.axis, 1.0);
}

fn peak_mark(c: &mut Canvas<'_>, x: f32, y: f32) {
    let pal = c.look.pal;
    c.circle(x, y, 6.0, pal.background);
    c.circle(x, y, 4.0, pal.fg);
}

// =============================================================================
// Parameters
// =============================================================================

/// The value of a parameter with its unit.
pub(super) fn value_text(input: &TsunamiReportInput<'_>, p: &TsunamiParameterInput<'_>) -> String {
    let with_unit = |text: String| match p.unit {
        "" => text,
        "°" | "″" | "′" | "%" => format!("{text}{}", p.unit),
        unit => format!("{text} {unit}"),
    };
    match p.value {
        TsunamiValue::Number(v) if !v.is_finite() => words::NONE.into(),
        TsunamiValue::Number(v) => {
            let decimals = usize::from(p.decimals);
            with_unit(if v.abs() >= 1e7 {
                words::power(v, decimals.max(1))
            } else if v.abs() >= 1e4 && decimals == 0 {
                words::grouped(v.abs() as u64)
            } else {
                words::number(v, decimals)
            })
        }
        TsunamiValue::Text(t) => with_unit(t.into()),
        TsunamiValue::Word(w) => words::value(p.key, w).unwrap_or(w).into(),
        TsunamiValue::Flag(true) => words::YES.into(),
        TsunamiValue::Flag(false) => words::NO.into(),
        TsunamiValue::Time(t) => full_time(input, t),
        TsunamiValue::Area {
            west,
            east,
            south,
            north,
        } => {
            let b = Bounds {
                west,
                east,
                south,
                north,
            };
            area_text(&b, usize::from(p.decimals), "\n")
        }
        TsunamiValue::None => words::NONE.into(),
    }
}

/// `118.00°E 至 124.00°E`, `between`, `20.00°N 至 26.00°N`.
pub(super) fn area_text(b: &Bounds, decimals: usize, between: &str) -> String {
    let edge = |v: f64, letters| degree_label(v, 0.1f64.powi(decimals as i32), letters);
    format!(
        "{} 至 {}{between}{} 至 {}",
        edge(b.west, ['E', 'W']),
        edge(b.east, ['E', 'W']),
        edge(b.south, ['N', 'S']),
        edge(b.north, ['N', 'S'])
    )
}

/// The names of the parameters; those that come once for each grid get its
/// number.
pub(super) fn names(parameters: &[TsunamiParameterInput<'_>]) -> Vec<String> {
    parameters
        .iter()
        .enumerate()
        .map(|(k, p)| {
            let word = words::parameter(p.key).unwrap_or(p.key);
            let before = parameters[..k].iter().filter(|o| o.key == p.key).count();
            word.replace("第 n 層", &format!("第 {} 層", before + 1))
        })
        .collect()
}

fn method_text(p: &TsunamiParameterInput<'_>) -> String {
    let method = words::method(p.method).unwrap_or(p.method);
    match p.provenance {
        TsunamiProvenance::Event(giver) if method.is_empty() => words::giver(giver).into(),
        TsunamiProvenance::Event(giver) => format!("{}：{method}", words::giver(giver)),
        _ => method.into(),
    }
}

const ICON: f32 = 26.0;

/// The icon of a provenance: every one has a shape of its own.
fn icon(c: &mut Canvas<'_>, p: TsunamiProvenance, x: f32, y: f32) {
    let pal = c.look.pal;
    let r = 7.5;
    match p {
        // Filled in: solid shapes.
        TsunamiProvenance::Entered => c.circle(x, y, r, pal.fg),
        TsunamiProvenance::Event(_) => {
            let d = r * 1.25;
            let points = [(x, y - d), (x + d, y), (x, y + d), (x - d, y)];
            c.fill(polyline(&points, true), pal.fg);
        }
        // Not filled in: open shapes, and the triangle for a guess.
        TsunamiProvenance::Derived => {
            c.stroke(
                tiny_skia::PathBuilder::from_circle(x, y, r),
                pal.fg,
                solid(1.8),
            );
            let half: Vec<(f32, f32)> = (0..=16)
                .map(|k| {
                    let a = std::f32::consts::PI * (k as f32 / 16.0 + 0.5);
                    (x + r * a.cos(), y + r * a.sin())
                })
                .collect();
            c.fill(polyline(&half, true), pal.fg);
        }
        TsunamiProvenance::Default => {
            c.stroke(
                tiny_skia::PathBuilder::from_circle(x, y, r),
                pal.fg,
                solid(1.8),
            );
        }
        TsunamiProvenance::Assumed => warning(c, x, y, 20.0, pal.warn, pal.background),
        TsunamiProvenance::Missing => {
            let points = [
                (x - r, y - r),
                (x + r, y - r),
                (x + r, y + r),
                (x - r, y + r),
            ];
            let line = Stroke {
                line_join: tiny_skia::LineJoin::Miter,
                ..dashed(1.8, 4.0, 3.0)
            };
            c.stroke(polyline(&points, true), pal.muted, line);
        }
        TsunamiProvenance::Unused => {
            c.stroke(
                tiny_skia::PathBuilder::from_circle(x, y, r),
                pal.muted,
                solid(1.8),
            );
            let d = r * 0.7;
            c.line((x - d, y + d), (x + d, y - d), pal.muted, solid(1.8));
        }
    }
}

/// The outlined tag of a value that was not filled in: its width.
fn not_filled_tag(c: &mut Canvas<'_>, x: f32, mid: f32) -> f32 {
    let pal = c.look.pal;
    let st = Style::new(17.0, pal.fg).bold();
    let w = c.measure(words::NOT_FILLED, &st) + 14.0;
    c.round_rect([x, mid - 13.0, x + w, mid + 13.0], 3.0, pal.background);
    c.frame([x, mid - 13.0, x + w, mid + 13.0], 3.0, pal.fg, 1.4);
    c.text(words::NOT_FILLED, x + 7.0, mid + 6.2, Align::Left, &st);
    w
}

enum Row {
    Group(&'static str),
    One {
        index: usize,
        name: Vec<String>,
        value: Vec<String>,
        method: Vec<String>,
    },
}

pub(super) fn parameters(c: &mut Canvas<'_>, input: &TsunamiReportInput<'_>, y: f32) -> f32 {
    let pal = c.look.pal;
    let n = count(&input.parameters);
    let note = format!(
        "{}。{}",
        words::count(n.not_filled, n.assumed),
        words::total(n.all, n.entered, n.event)
    );
    let st = Style::new(TEXT, pal.fg);
    if n.all == 0 {
        let y = heading(c, LEFT, y, CONTENT, words::PARAMETERS_TITLE, "");
        c.text(words::NO_PARAMETERS, LEFT, y + 24.0, Align::Left, &st);
        return y + 44.0;
    }
    let mut y = heading(c, LEFT, y, CONTENT, words::PARAMETERS_TITLE, &note);
    y = provenance_key(c, y) + 8.0;

    let cols = columns(
        &[
            (words::COL_PARAMETER, 312.0, Align::Left),
            (words::COL_VALUE, 316.0, Align::Left),
            (words::COL_SOURCE, 238.0, Align::Left),
            (words::COL_METHOD, 338.0, Align::Left),
        ],
        HALF,
    );
    let mut rows = Vec::new();
    let mut last = None;
    for (index, (p, name)) in input
        .parameters
        .iter()
        .zip(names(&input.parameters))
        .enumerate()
    {
        if last != Some(p.group) {
            rows.push(Row::Group(words::group(p.group)));
            last = Some(p.group);
        }
        let lines = |text: &str, k: usize| {
            // Values are drawn in bold, which is wider.
            let st = if k == 1 { st.bold() } else { st };
            wrap(c.look.fonts, text, cols[k].room(), &st)
        };
        rows.push(Row::One {
            index,
            name: lines(&name, 0),
            value: lines(&value_text(input, p), 1),
            method: lines(&method_text(p), 3),
        });
    }
    const GROUP_H: f32 = 42.0;
    let heights: Vec<f32> = rows
        .iter()
        .map(|r| match r {
            Row::Group(_) => GROUP_H,
            Row::One {
                name,
                value,
                method,
                ..
            } => 10.0 + 26.0 * name.len().max(value.len()).max(method.len()) as f32,
        })
        .collect();
    let mut cut = halves(&heights);
    // A heading does not stand alone at the foot of a column.
    if cut > 0 && matches!(rows[cut - 1], Row::Group(_)) {
        cut -= 1;
    }
    let mut bottom = y;
    for (half, range) in [(0, 0..cut), (1, cut..rows.len())] {
        if range.is_empty() {
            continue;
        }
        let x = LEFT + half as f32 * (HALF + GUTTER);
        let mut top = table_head(c, &cols, x, y);
        if let Row::One { index, .. } = &rows[range.start] {
            let title = words::group(input.parameters[*index].group);
            group_row(c, &format!("{title}{}", words::CONTINUED), x, top, GROUP_H);
            top += GROUP_H;
        }
        for k in range {
            let h = heights[k];
            match &rows[k] {
                Row::Group(title) => group_row(c, title, x, top, GROUP_H),
                Row::One {
                    index,
                    name,
                    value,
                    method,
                } => {
                    let p = &input.parameters[*index];
                    parameter_row(c, &cols, p.provenance, [name, value, method], x, top, h);
                }
            }
            top += h;
        }
        bottom = bottom.max(top);
    }
    bottom + 10.0
}

fn group_row(c: &mut Canvas<'_>, title: &str, x: f32, top: f32, h: f32) {
    let pal = c.look.pal;
    let st = Style::new(21.0, pal.fg).bold();
    c.text(title, x + CELL_PAD, top + h - 11.0, Align::Left, &st);
    c.hline(x, x + HALF, top + h - 1.0, pal.border);
}

fn parameter_row(
    c: &mut Canvas<'_>,
    cols: &[Column],
    p: TsunamiProvenance,
    [name, value, method]: [&Vec<String>; 3],
    x: f32,
    top: f32,
    h: f32,
) {
    let pal = c.look.pal;
    let open = not_filled(p);
    let assumed = p == TsunamiProvenance::Assumed;
    if open {
        let ground = if assumed {
            alpha(pal.warn, 0.16)
        } else {
            alpha(pal.raised, 0.8)
        };
        c.rect([x, top, x + HALF, top + h - 1.0], ground);
        let bar = if assumed { pal.warn } else { pal.muted };
        c.rect([x, top, x + 4.0, top + h - 1.0], bar);
    }
    c.hline(x, x + HALF, top + h - 1.0, pal.grid);
    let muted = matches!(p, TsunamiProvenance::Missing | TsunamiProvenance::Unused);
    let plain = Style::new(TEXT, pal.fg);
    let strong = if muted { plain } else { plain.bold() };
    let quiet = Style::new(TEXT, pal.muted);
    let base = top + 26.0;
    let mut at = x;
    let lines = |c: &mut Canvas<'_>, text: &[String], col: &Column, at: f32, st: &Style| {
        for (k, line) in text.iter().enumerate() {
            c.text(line, col.at(at), base + 26.0 * k as f32, col.align, st);
        }
    };
    lines(c, name, &cols[0], at, &plain);
    at += cols[0].w;
    lines(c, value, &cols[1], at, &strong);
    at += cols[1].w;
    let mid = base - 7.0;
    let mut px = cols[2].at(at);
    if open {
        px += not_filled_tag(c, px, mid) + 10.0;
    }
    icon(c, p, px + ICON * 0.5 - 2.0, mid);
    c.text(
        words::provenance(p),
        px + ICON + 3.0,
        base,
        Align::Left,
        &plain,
    );
    at += cols[2].w;
    lines(
        c,
        method,
        &cols[3],
        at,
        if assumed { &plain } else { &quiet },
    );
}

/// What the icons mean, in as many lines as they need.
fn provenance_key(c: &mut Canvas<'_>, y: f32) -> f32 {
    let pal = c.look.pal;
    let st = Style::new(18.0, pal.fg);
    let small = Style::new(18.0, pal.muted);
    let mut x = LEFT;
    let mut mid = y + 18.0;
    for p in [
        TsunamiProvenance::Entered,
        TsunamiProvenance::Event(TsunamiGiver::Hypocentre),
        TsunamiProvenance::Derived,
        TsunamiProvenance::Default,
        TsunamiProvenance::Assumed,
        TsunamiProvenance::Missing,
        TsunamiProvenance::Unused,
    ] {
        let (word, note) = (words::provenance(p), words::provenance_note(p));
        let tag = if not_filled(p) { 88.0 } else { 0.0 };
        let w = tag + ICON + c.measure(word, &st) + 8.0 + c.measure(note, &small);
        if x + w > RIGHT {
            x = LEFT;
            mid += 36.0;
        }
        if tag > 0.0 {
            not_filled_tag(c, x, mid);
        }
        icon(c, p, x + tag + ICON * 0.5, mid);
        let at = x + tag + ICON + 4.0;
        let used = c.text(word, at, mid + 7.0, Align::Left, &st);
        c.text(note, at + used + 8.0, mid + 7.0, Align::Left, &small);
        x += w + 34.0;
    }
    mid + 26.0
}

// =============================================================================
// Notes
// =============================================================================

/// Cautions and limits side by side.
pub(super) fn cautions(c: &mut Canvas<'_>, input: &TsunamiReportInput<'_>, y: f32) -> f32 {
    let pal = c.look.pal;
    let st = Style::new(TEXT, pal.fg);
    let note = format!("本次模擬有 {} 項", input.cautions.len());
    let right = LEFT + HALF + GUTTER;
    let mut a = heading(c, LEFT, y, HALF, words::CAUTIONS_TITLE, &note);
    for caution in &input.cautions {
        let text = words::caution(caution.key, caution.values).unwrap_or_else(|| {
            let values: Vec<String> = caution
                .values
                .iter()
                .map(|v| words::number(*v, 1))
                .collect();
            format!("{} {}", caution.key, values.join("、"))
        });
        warning(c, LEFT + 14.0, a + 14.0, 23.0, pal.warn, pal.background);
        a = paragraph(c, LEFT + 40.0, a + 21.0, HALF - 40.0, &text, &st, LINE) - 11.0;
    }
    let mut b = heading(c, right, y, HALF, words::LIMITS_TITLE, "");
    for text in words::limits(input) {
        c.circle(right + 13.0, b + 14.0, 3.5, pal.muted);
        b = paragraph(c, right + 32.0, b + 21.0, HALF - 32.0, &text, &st, LINE) - 11.0;
    }
    a.max(b) + 10.0
}

/// Diagnostics of the run beside the sources and how to cite.
pub(super) fn sources(c: &mut Canvas<'_>, input: &TsunamiReportInput<'_>, y: f32) -> f32 {
    let pal = c.look.pal;
    let d = &input.diagnostics;
    let st = Style::new(TEXT, pal.fg);
    let quiet = Style::new(TEXT, pal.muted);
    let mut a = heading(c, LEFT, y, HALF, words::DIAGNOSTICS, "");
    let rows = [
        ("步數", words::grouped(d.steps), "外層網格"),
        (
            "時間步長 Δt",
            format!("{} s", words::figures(d.step_s)),
            "外層網格",
        ),
        (
            "最大 Courant 數",
            words::number(d.courant, 3),
            "不超過 1 才穩定（依各數值方法的定義）",
        ),
        ("網格總數", words::grouped(d.cells), "所有網格"),
        (
            "海底抬升的水體積",
            format!("{} m³", words::power(d.displaced_m3, 2)),
            "只計抬升，不含沉降",
        ),
        (
            "初始海面的能量",
            format!("{} J", words::power(d.energy_j, 2)),
            "位能",
        ),
        ("計算時間", words::took(d.elapsed_s), "含讀取水深"),
    ];
    for (name, value, note) in rows {
        let base = a + 23.0;
        c.text(name, LEFT, base, Align::Left, &st);
        c.text(&value, LEFT + 230.0, base, Align::Left, &st.bold());
        c.text(note, LEFT + 500.0, base, Align::Left, &quiet);
        c.hline(LEFT, LEFT + HALF, a + 33.0, pal.grid);
        a += 34.0;
    }

    let x = LEFT + HALF + GUTTER;
    let mut b = heading(c, x, y, HALF, words::METHOD_TITLE, "");
    let m = &input.model;
    for text in [
        format!("{}：{}", m.name, m.reference),
        format!("原模式網站：{}", m.url),
        words::OWN_CODE.into(),
        words::CITE.into(),
    ] {
        b = paragraph(c, x, b + 21.0, HALF, &text, &st, LINE) - 13.0;
    }
    b = heading(c, x, b + 14.0, HALF, words::SOURCES, "");
    let mut lines: Vec<String> = Vec::new();
    for g in &input.grids {
        let line = if g.depth_source.trim().is_empty() {
            words::NO_BATHYMETRY.into()
        } else {
            words::bathymetry(g.depth_source, g.depth_source_per_degree)
        };
        if !lines.contains(&line) {
            lines.push(line);
        }
    }
    for (k, g) in input.grids.iter().enumerate() {
        let (wanted, had) = (g.depth_wanted_per_degree, g.depth_source_per_degree);
        if wanted > had && had > 0 {
            lines.push(words::coarser(k + 1, wanted, had, g.depth_problem));
        }
    }
    lines.extend(input.credits.iter().map(|s| s.to_string()));
    lines.push(words::BASEMAP.into());
    for text in lines {
        b = paragraph(c, x, b + 21.0, HALF, &text, &st, LINE) - 13.0;
    }
    a.max(b) + 14.0
}

pub(super) fn footer(c: &mut Canvas<'_>, input: &TsunamiReportInput<'_>, y: f32) -> f32 {
    let pal = c.look.pal;
    let st = Style::new(18.0, pal.muted);
    c.hline(LEFT, RIGHT, y, pal.border);
    let base = y + 34.0;
    let left = shared_line(input);
    c.text(&left, LEFT, base, Align::Left, &st);
    let right = format!(
        "{} · 製圖時間 {}",
        words::NOT_OFFICIAL,
        full_time(input, input.created)
    );
    c.text(&right, RIGHT, base, Align::Right, &st);
    base + 28.0
}

fn shared_line(input: &TsunamiReportInput<'_>) -> String {
    super::super::brand_line(input.app_version, words::REPORT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_is_cut_in_the_middle() {
        assert_eq!(halves(&[1.0; 6]), 3);
        assert_eq!(halves(&[1.0; 5]), 3);
        assert_eq!(halves(&[5.0, 1.0, 1.0]), 1);
        assert_eq!(halves(&[]), 0);
    }
}
