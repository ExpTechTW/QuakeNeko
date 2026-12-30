//! Pure-Rust 1920×1080 headless seismological location report renderer.
//!
//! Layout (docs/CHARTS.md is the style standard):
//! - Map (`0..960 × 0..1000`): basemap, graticule labelled in degrees,
//!   epicentre `×`, ERH circle, epicentre–station lines, stations by residual
//!   class (status colour and triangle size) with their codes and, where they
//!   fit, their residuals.
//! - Legend band (`0..960 × 1000..1080`, outside the map data): every mark
//!   class drawn, the residual thresholds in seconds, the scale bar and north.
//! - Panel (`960..1920`): source badges and brand, place, origin time, the
//!   headline magnitude and depth (with its error or held flag), the CMT
//!   beachball, the other magnitudes, the hypocentre parameters, vertical
//!   waveforms on one time axis with picked and theoretical P/S, and the
//!   arrivals table.
//! - An automatic event's report state ([`ReportStamp`]): the last report's
//!   revision badge filled in `--accent`; a withdrawn report under a grey
//!   veil, its epicentre greyed, with a rotated `已撤銷` stamp across the
//!   centre.
//!
//! Colours copy the app's CSS tokens ([`TOKENS`]); text is zh-TW and every
//! literal lives in [`words`].

use std::collections::BTreeSet;

use qn_core::DepthSource;
use serde::{Deserialize, Serialize};
use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, Path, PathBuilder, Pixmap, Rect, Stroke, StrokeDash,
    Transform,
};

use crate::basemap::{Basemap, Ring, is_seam, lonlat_to_world, world_to_lonlat};
use crate::beachball::{BeachballColors, draw_beachball};
use crate::intensity::significant;
use crate::text::{Align, Fonts, Style};

mod intensity_report;
pub use intensity_report::{
    IntensityEventInput, IntensityReportInput, IntensityStationInput, render_intensity_report,
};

pub(crate) mod tsunami;

pub const WIDTH: u32 = 1920;
pub const HEIGHT: u32 = 1080;

const H: f32 = HEIGHT as f32;
const W: f32 = WIDTH as f32;
/// The map's data area is `0..MAP_W × 0..MAP_H`; the legend band is below it.
const MAP_W: f32 = 960.0;
const MAP_H: f32 = 1000.0;
const PANEL_X: f32 = MAP_W;
const PAD: f32 = 32.0;
const CONTENT_X: f32 = PANEL_X + PAD;
const CONTENT_R: f32 = W - PAD;
const CONTENT_W: f32 = CONTENT_R - CONTENT_X;
const EARTH_RADIUS_KM: f64 = 6371.0;

/// A station whose largest |residual| is at most this many seconds is "ok".
pub const RESIDUAL_OK_MAX_S: f64 = 0.25;
/// …at most this many seconds "warn"; above it "danger".
pub const RESIDUAL_WARN_MAX_S: f64 = 0.60;

// =============================================================================
// Words: every literal the image prints (zh-TW)
// =============================================================================

mod words {
    pub const BRAND: &str = "QuakeNeko";
    pub const REPORT: &str = "地震定位分析報告";
    pub const BASEMAP_CREDIT: &str = "底圖資料：ExpTech Studio";
    pub const ORIGIN_TIME: &str = "發震時間";

    pub const MAGNITUDE: &str = "規模";
    pub const NO_MAGNITUDE: &str = "尚未計算規模";
    pub const LOWER_BOUND: &str = "飽和下限";
    /// After a value that may be inaccurate, and before its footnote.
    pub const INACCURATE_MARK: &str = "*";
    pub const INACCURATE: &str = "*可能不準確";
    pub const PREFERRED: &str = "較佳規模";
    pub const OTHER_MAGNITUDES: &str = "其他規模";

    pub const DEPTH: &str = "震源深度";
    pub const DEPTH_FIXED: &str = "固定深度";
    pub const DEPTH_PRIOR: &str = "區域歷史深度";
    pub const DEPTH_USER: &str = "手動固定";
    pub const DEPTH_PHASES: &str = "深度相位";
    pub const FIXED: &str = "固定";
    pub const DEPTH_VERY_SHALLOW: &str = "極淺層地震";
    pub const DEPTH_SHALLOW: &str = "淺層地震";
    pub const DEPTH_INTERMEDIATE: &str = "中層地震";
    pub const DEPTH_DEEP: &str = "深層地震";

    pub const CMT: &str = "震源機制 CMT";
    pub const MW_STAR: &str = "Mw*";
    pub const VR: &str = "VR";
    pub const DC: &str = "DC";
    pub const NP1: &str = "NP1";
    pub const NP2: &str = "NP2";

    pub const LATITUDE: &str = "緯度";
    pub const LONGITUDE: &str = "經度";
    pub const ERH: &str = "水平誤差 ERH";
    pub const ERZ: &str = "垂直誤差 ERZ";
    pub const RMS: &str = "走時殘差 RMS";
    pub const GAP: &str = "方位空缺 GAP";
    pub const DMIN: &str = "最近站距 DMIN";
    pub const QUALITY: &str = "定位品質";
    pub const QUALITY_FIT: &str = "擬合";
    pub const QUALITY_GEOMETRY: &str = "幾何";
    pub const STATIONS_USED: &str = "定位測站";
    pub const PHASES_USED: &str = "定位相位";
    pub const MODEL: &str = "速度模型";
    pub const SCOPE_GLOBAL: &str = "全球模型";
    pub const SCOPE_REGIONAL: &str = "區域模型";
    pub const SCOPE_GENERIC: &str = "通用模型";

    pub const WAVEFORMS: &str = "垂直向波形";
    pub const NORMALISED: &str = "各道獨立正規化";
    pub const BANDPASS: &str = "帶通";
    pub const BANDPASS_PER_TRACE: &str = "帶通頻段見各道標示";
    pub const PEAK: &str = "峰值";
    pub const TIME_AXIS: &str = "發震後時間 (s)";
    pub const PICKED: &str = "撿拾";
    pub const THEORETICAL: &str = "理論";
    pub const PHASE_P: &str = "P";
    pub const PHASE_S: &str = "S";
    pub const PHASE_P_PRED: &str = "~P";
    pub const PHASE_S_PRED: &str = "~S";
    pub const DELTA: &str = "Δ";

    pub const ARRIVALS: &str = "測站到時";
    pub const RESIDUAL_DEFINITION: &str = "殘差 = 觀測 − 理論";
    pub const COL_STATION: &str = "測站";
    pub const COL_PHASE: &str = "相";
    pub const COL_TIME: &str = "到時";
    pub const COL_DISTANCE: &str = "震央距 (km)";
    pub const COL_AZIMUTH: &str = "方位 (°)";
    pub const COL_RESIDUAL: &str = "殘差 (s)";
    pub const COL_WEIGHT: &str = "權重";
    pub const NOT_USED_SHORT: &str = "未用";

    pub const EPICENTRE: &str = "震央";
    pub const ERROR_CIRCLE: &str = "誤差圓 ERH";
    pub const RAYPATH: &str = "震央–測站連線";
    pub const STATION_RESIDUAL: &str = "測站最大 |殘差|";
    pub const NOT_USED: &str = "未使用／無殘差";
    pub const NORTH: &str = "N";

    /// The stamp across a withdrawn report.
    pub const WITHDRAWN_STAMP: &str = "已撤銷";

    pub const KM: &str = "km";
    pub const SECONDS: &str = "s";
    pub const NONE: &str = "—";
    pub const SEP: &str = " · ";

    /// `6 站`
    pub fn stations(n: usize) -> String {
        format!("{n} 站")
    }

    /// `6 P + 5 S`
    pub fn phases(p: usize, s: usize) -> String {
        format!("{p} P + {s} S")
    }

    /// `共 11 筆 · 6 站定位`, or `顯示 20 / 共 31 筆 · 6 站定位`.
    pub fn arrivals_count(shown: usize, total: usize, stations: usize) -> String {
        if shown < total {
            format!("顯示 {shown} / 共 {total} 筆 · {stations} 站定位")
        } else {
            format!("共 {total} 筆 · {stations} 站定位")
        }
    }

    /// `另 11 筆未列出`
    pub fn more_rows(n: usize) -> String {
        format!("另 {n} 筆未列出")
    }

    /// `A（擬合 A · 幾何 B）`
    pub fn quality(grade: &str, parts: &[String]) -> String {
        if parts.is_empty() {
            grade.to_string()
        } else {
            format!("{grade}（{}）", parts.join(SEP))
        }
    }

    /// `深度 18.0 km · 5 站反演`
    pub fn cmt_meta(depth_km: f64, stations: usize) -> String {
        format!("深度 {depth_km:.1} km · {stations} 站反演")
    }

    /// The source badge texts the engine sends (`service/report.rs`).
    #[cfg(test)]
    pub const SOURCES: [&str; 5] = ["自動定位", "自動撿拾", "手動撿拾", "人工修正", "參考解"];
    /// The revision badge texts the engine sends: the desk's, and an
    /// automatic event's reports.
    #[cfg(test)]
    pub const REVISIONS: [&str; 6] = [
        "待更新",
        "更正報 #2",
        "第 1 報",
        "第 12 報",
        "最終報",
        "已撤銷",
    ];

    /// Every fixed literal above, for the font-coverage test.
    #[cfg(test)]
    pub const ALL: &[&str] = &[
        BRAND,
        REPORT,
        BASEMAP_CREDIT,
        ORIGIN_TIME,
        MAGNITUDE,
        NO_MAGNITUDE,
        LOWER_BOUND,
        INACCURATE_MARK,
        INACCURATE,
        PREFERRED,
        OTHER_MAGNITUDES,
        DEPTH,
        DEPTH_FIXED,
        DEPTH_PRIOR,
        DEPTH_USER,
        DEPTH_PHASES,
        FIXED,
        DEPTH_VERY_SHALLOW,
        DEPTH_SHALLOW,
        DEPTH_INTERMEDIATE,
        DEPTH_DEEP,
        CMT,
        MW_STAR,
        VR,
        DC,
        NP1,
        NP2,
        LATITUDE,
        LONGITUDE,
        ERH,
        ERZ,
        RMS,
        GAP,
        DMIN,
        QUALITY,
        QUALITY_FIT,
        QUALITY_GEOMETRY,
        STATIONS_USED,
        PHASES_USED,
        MODEL,
        SCOPE_GLOBAL,
        SCOPE_REGIONAL,
        SCOPE_GENERIC,
        WAVEFORMS,
        NORMALISED,
        BANDPASS,
        BANDPASS_PER_TRACE,
        PEAK,
        TIME_AXIS,
        PICKED,
        THEORETICAL,
        PHASE_P,
        PHASE_S,
        PHASE_P_PRED,
        PHASE_S_PRED,
        DELTA,
        ARRIVALS,
        RESIDUAL_DEFINITION,
        COL_STATION,
        COL_PHASE,
        COL_TIME,
        COL_DISTANCE,
        COL_AZIMUTH,
        COL_RESIDUAL,
        COL_WEIGHT,
        NOT_USED_SHORT,
        EPICENTRE,
        ERROR_CIRCLE,
        RAYPATH,
        STATION_RESIDUAL,
        NOT_USED,
        NORTH,
        WITHDRAWN_STAMP,
        "站筆共顯示另未列出深度反演（）≤≥±−–°·↑…",
    ];
}

// =============================================================================
// Colour tokens
// =============================================================================

/// Every colour the image uses: `(name, dark, light)`. A name starting with
/// `--` is the CSS token of `apps/desktop/src/index.css` it copies (the
/// `--chart-*` tokens as docs/CHARTS.md §1.1 lists them); a `map.*` name
/// copies `PALETTE` (basemap) and the label `halo` / `text` colours of
/// `apps/desktop/src/map/style.ts`; a `report.*` name is the image's own
/// (the app has no counterpart).
const TOKENS: &[(&str, u32, u32)] = &[
    ("--background", 0x0a0c0e, 0xf6f7f8),
    ("--panel", 0x0f1215, 0xedeff1),
    ("--raised", 0x171b20, 0xe2e5e8),
    ("--border", 0x252b31, 0xc9ced3),
    ("--foreground", 0xd6dde4, 0x1b2025),
    ("--muted-foreground", 0x7c8792, 0x56606a),
    ("--dim", 0x525c66, 0x8a939c),
    ("--accent", 0xe5a23a, 0x8a5806),
    ("--accent-foreground", 0x0a0c0e, 0xffffff),
    ("--ok", 0x3ecf7e, 0x157a45),
    ("--warn", 0xe3c64a, 0x7a6000),
    ("--danger", 0xf0564a, 0xb42318),
    ("--phase-p", 0x38bdf8, 0x0369a1),
    ("--phase-s", 0xc084fc, 0x7c3aed),
    ("--phase-p-pred", 0x2dd4bf, 0x0e716a),
    ("--phase-s-pred", 0xf472b6, 0xbe185d),
    ("--trace", 0xcfe2f3, 0x1b2a38),
    ("--chart-grid", 0x1a1f24, 0xdde1e5),
    ("--chart-axis", 0x252b31, 0xc9ced3),
    ("map.background", 0x1f2025, 0xe0e0e0),
    ("map.fill", 0x3f4045, 0xadadad),
    ("map.outline", 0xa9b4bc, 0x6b6b6b),
    ("map.townOutline", 0x6a6b72, 0x9a9a9a),
    ("map.halo", 0x212837, 0xf2f3f5),
    ("map.text", 0xe8ecf2, 0x25282e),
    // The veil over a withdrawn report: a neutral grey (no hue), drawn
    // translucent, that washes the image out towards the theme's middle.
    ("report.veil", 0x3a3a3a, 0x9a9a9a),
];

/// `name` of [`TOKENS`] in `theme`.
///
/// # Panics
///
/// When `name` is not in [`TOKENS`]: a programmer error the palette test
/// catches.
fn token(theme: Theme, name: &str) -> Color {
    let &(_, dark, light) = TOKENS
        .iter()
        .find(|(n, ..)| *n == name)
        .unwrap_or_else(|| panic!("no colour token {name}"));
    let v = match theme {
        Theme::Dark => dark,
        Theme::Light => light,
    };
    Color::from_rgba8((v >> 16) as u8, (v >> 8) as u8, v as u8, 255)
}

#[derive(Clone, Copy)]
struct Palette {
    background: Color,
    panel: Color,
    raised: Color,
    border: Color,
    fg: Color,
    muted: Color,
    dim: Color,
    accent: Color,
    /// Ink on an `accent` fill.
    accent_fg: Color,
    ok: Color,
    warn: Color,
    danger: Color,
    phase_p: Color,
    phase_s: Color,
    phase_p_pred: Color,
    phase_s_pred: Color,
    trace: Color,
    grid: Color,
    axis: Color,
    sea: Color,
    land: Color,
    coast: Color,
    town: Color,
    halo: Color,
    map_text: Color,
    /// The veil over a withdrawn report ([`VEIL_ALPHA`]).
    veil: Color,
}

impl Palette {
    fn new(theme: Theme) -> Self {
        let t = |name: &str| token(theme, name);
        Self {
            background: t("--background"),
            panel: t("--panel"),
            raised: t("--raised"),
            border: t("--border"),
            fg: t("--foreground"),
            muted: t("--muted-foreground"),
            dim: t("--dim"),
            accent: t("--accent"),
            accent_fg: t("--accent-foreground"),
            ok: t("--ok"),
            warn: t("--warn"),
            danger: t("--danger"),
            phase_p: t("--phase-p"),
            phase_s: t("--phase-s"),
            phase_p_pred: t("--phase-p-pred"),
            phase_s_pred: t("--phase-s-pred"),
            trace: t("--trace"),
            grid: t("--chart-grid"),
            axis: t("--chart-axis"),
            sea: t("map.background"),
            land: t("map.fill"),
            coast: t("map.outline"),
            town: t("map.townOutline"),
            halo: t("map.halo"),
            map_text: t("map.text"),
            veil: t("report.veil"),
        }
    }

    /// The beachball as `event/Beachball.tsx` draws it.
    fn beachball(&self) -> BeachballColors {
        BeachballColors {
            compression: alpha(self.accent, 0.85),
            dilatation: self.background,
            planes: alpha(self.fg, 0.80),
            rim: alpha(self.fg, 0.75),
        }
    }
}

/// `c` at `a` opacity.
fn alpha(c: Color, a: f32) -> Color {
    let mut out = c;
    out.set_alpha(a.clamp(0.0, 1.0));
    out
}

// =============================================================================
// Input
// =============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    Dark,
    Light,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StationPinInput {
    pub code: String,
    pub lat: f64,
    pub lon: f64,
    /// The station has an arrival the location used.
    pub used: bool,
    /// The station's used residual of largest magnitude, signed, in seconds
    /// (`None`: not used, or no finite residual).
    pub residual_s: Option<f64>,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArrivalRowInput {
    pub station: String,
    pub phase: String,
    /// Formatted arrival time string (e.g. `17:39:27.03`).
    pub time_str: String,
    pub distance_km: f64,
    pub azimuth_deg: f64,
    /// Observed minus theoretical, seconds (`None`: unknown).
    pub residual_s: Option<f64>,
    pub weight: f64,
    /// The location used this arrival.
    #[serde(default = "yes")]
    pub used: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MagnitudeInput {
    pub label: String,
    pub value: f64,
    pub uncertainty: Option<f64>,
    pub stations: Option<usize>,
    pub preferred: bool,
    /// The method saturates: drawn as `≥6.6`.
    #[serde(default)]
    pub lower_bound: bool,
    /// The value may be inaccurate (the engine's warnings): drawn as
    /// `6.6*`, with the footnote `*可能不準確` at the end of its line.
    #[serde(default)]
    pub inaccurate: bool,
}

/// A magnitude as the report draws it: one decimal, `≥` before a lower
/// bound, `*` after a value that may be inaccurate.
fn magnitude_text(value: f64, lower_bound: bool, inaccurate: bool) -> String {
    let sign = if lower_bound { "≥" } else { "" };
    let mark = if inaccurate {
        words::INACCURATE_MARK
    } else {
        ""
    };
    format!("{sign}{value:.1}{mark}")
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct FocalPlaneInput {
    pub strike_deg: f64,
    pub dip_deg: f64,
    pub rake_deg: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CmtInput {
    pub mw: f64,
    pub variance_reduction: f64,
    pub double_couple: f64,
    pub depth_km: f64,
    pub stations: usize,
    pub moment_tensor: [f64; 6],
    pub np1: FocalPlaneInput,
    pub np2: FocalPlaneInput,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WaveformStripInput {
    pub station: String,
    pub channel: String,
    pub distance_km: f64,
    /// Window start offset relative to origin time (seconds).
    pub start_rel_s: f64,
    /// Window duration (seconds).
    pub duration_s: f64,
    /// Samples normalised to `[-1.0, 1.0]` by [`Self::peak_amplitude`].
    pub samples: Vec<f32>,
    /// P pick time relative to origin time (seconds), if available.
    pub p_rel_s: Option<f64>,
    /// S pick time relative to origin time (seconds), if available.
    pub s_rel_s: Option<f64>,
    /// Theoretical P time relative to origin time (seconds), if known.
    #[serde(default)]
    pub p_pred_rel_s: Option<f64>,
    /// Theoretical S time relative to origin time (seconds), if known.
    #[serde(default)]
    pub s_pred_rel_s: Option<f64>,
    /// The plotted trace's peak |amplitude| in [`Self::amplitude_unit`]:
    /// the value `±1.0` stands for.
    #[serde(default)]
    pub peak_amplitude: Option<f64>,
    /// `counts`, or a physical unit when the input carries one.
    #[serde(default)]
    pub amplitude_unit: String,
    /// The band-pass applied before plotting, `[low, high]` Hz.
    #[serde(default)]
    pub bandpass_hz: Option<[f64; 2]>,
}

/// Where an issued report of an automatic event stands, when the image
/// shows it: the revision badge and what is drawn over the image.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportStamp {
    /// The event's last report (最終報): the revision badge filled in
    /// `--accent`.
    Final,
    /// The event was withdrawn (撤銷報): the image under a grey veil, the
    /// epicentre greyed, and a large rotated `已撤銷` stamp in `--danger`
    /// across the centre.
    Withdrawn,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocationReportInput {
    /// Source badge label, e.g. `"自動定位"` or `"手動撿拾"`.
    pub source_label: String,
    /// Optional revision badge, e.g. `"更正報 #2"` or an automatic event's
    /// `"第 2 報"`.
    pub revision_label: Option<String>,
    /// The report's state (`None`: the desk's report, drawn as before).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stamp: Option<ReportStamp>,
    /// Optional place override (used if outside embedded Taiwan basemap polygons).
    pub place_override: Option<String>,
    /// Origin time formatted for display, e.g. `"2026-12-13 17:39:06.87 (UTC+8)"`.
    pub origin_time_str: String,
    pub lat: f64,
    pub lon: f64,
    pub depth_km: f64,
    /// The locator held the depth at `depth_km` (a regional location whose
    /// stations cannot resolve it): drawn as fixed, without an ERZ.
    #[serde(default)]
    pub depth_fixed: bool,
    /// What decided the depth: the note under it says so for a held depth
    /// and for one from depth phases ([`depth_source_note`]).
    #[serde(default)]
    pub depth_source: DepthSource,
    pub rms_s: f64,
    pub erh_km: Option<f64>,
    pub erz_km: Option<f64>,
    pub gap_deg: f64,
    pub dmin_km: f64,
    pub p_phases: usize,
    pub s_phases: usize,
    pub used_stations: usize,
    /// Quality grade letter (`"A"`, `"B"`, `"C"`, `"D"`).
    pub quality: String,
    /// The fit (RMS, errors) part of the grade.
    #[serde(default)]
    pub quality_fit: String,
    /// The station-geometry (GAP, DMIN) part of the grade.
    #[serde(default)]
    pub quality_geometry: String,
    pub model_name: String,
    /// The model's scope in the travel-time catalogue: `global`, `regional`,
    /// `generic`, or empty when unknown.
    #[serde(default)]
    pub model_scope: String,
    pub preferred_mag_label: Option<String>,
    pub preferred_mag_value: Option<f64>,
    pub preferred_mag_err: Option<f64>,
    pub preferred_mag_stations: Option<usize>,
    /// The preferred magnitude is a lower bound (the method saturates).
    #[serde(default)]
    pub preferred_mag_lower_bound: bool,
    /// The preferred magnitude may be inaccurate (the engine's warnings).
    #[serde(default)]
    pub preferred_mag_inaccurate: bool,
    pub magnitudes: Vec<MagnitudeInput>,
    pub cmt: Option<CmtInput>,
    pub stations: Vec<StationPinInput>,
    pub arrivals: Vec<ArrivalRowInput>,
    pub waveforms: Vec<WaveformStripInput>,
    pub app_version: String,
}

/// Drawing context: the palette, the fonts and the epicentre's ink.
struct Ctx<'a> {
    pal: &'a Palette,
    fonts: &'a Fonts,
    /// The epicentre `×`: `--accent`, greyed on a withdrawn report.
    epicentre: Color,
}

/// Renders a 1920×1080 PNG report image completely headlessly in pure Rust.
pub fn render_location_report(
    input: &LocationReportInput,
    theme: Theme,
    fonts: &Fonts,
) -> Result<Vec<u8>, String> {
    let basemap = Basemap::embedded()?;
    let pal = Palette::new(theme);
    let cx = Ctx {
        pal: &pal,
        fonts,
        epicentre: epicentre_ink(&pal, input.stamp),
    };
    let mut pixmap =
        Pixmap::new(WIDTH, HEIGHT).ok_or_else(|| "failed to allocate pixmap".to_string())?;
    pixmap.fill(pal.sea);

    // 1. Map.
    let view = MapViewport::fit(input);
    draw_basemap(&mut pixmap, basemap, &view, &pal);
    let graticule = plan_graticule(&view, fonts);
    draw_graticule_lines(&mut pixmap, &graticule, &pal);
    let plan = plan_map(input, &view, fonts, &graticule.reserved());
    draw_map_marks(&mut pixmap, &cx, &plan);
    draw_graticule_labels(&mut pixmap, &cx, &graticule);

    // 2. Panel and legend band.
    draw_grounds(&mut pixmap, &pal);
    draw_legend_band(&mut pixmap, &cx, &legend_entries(&plan), &view);
    draw_panel(&mut pixmap, &cx, input, basemap);

    // 3. A withdrawn report's veil and stamp, over everything.
    if input.stamp == Some(ReportStamp::Withdrawn) {
        draw_withdrawn(&mut pixmap, &cx);
    }

    pixmap
        .encode_png()
        .map_err(|e| format!("failed to encode PNG: {e}"))
}

/// The panel and the legend band, blank, over whatever of the map lies
/// beneath.
fn draw_grounds(pixmap: &mut Pixmap, pal: &Palette) {
    fill_rect(pixmap, PANEL_X, 0.0, W - PANEL_X, H, pal.panel);
    fill_rect(pixmap, 0.0, MAP_H, MAP_W, H - MAP_H, pal.panel);
    draw_vline(pixmap, PANEL_X + 0.5, 0.0, H, pal.border, 1.0);
    draw_hline(pixmap, 0.0, MAP_W, MAP_H + 0.5, pal.border, 1.0);
}

/// The epicentre's ink: `--accent`, `--muted-foreground` (grey) on a
/// withdrawn report.
fn epicentre_ink(pal: &Palette, stamp: Option<ReportStamp>) -> Color {
    match stamp {
        Some(ReportStamp::Withdrawn) => pal.muted,
        Some(ReportStamp::Final) | None => pal.accent,
    }
}

// =============================================================================
// Map viewport & basemap
// =============================================================================

struct MapViewport {
    cx_w: f64,
    cy_w: f64,
    scale: f64,
    center_px: f32,
    center_py: f32,
    center_lat: f64,
}

impl MapViewport {
    fn fit(input: &LocationReportInput) -> Self {
        let (ex, ey) = lonlat_to_world(input.lon, input.lat);
        let mut min_x = ex;
        let mut max_x = ex;
        let mut min_y = ey;
        let mut max_y = ey;

        // Include used stations within 600 km so teleseismic outliers never crush Taiwan to a dot.
        let mut included_used = 0usize;
        for sta in &input.stations {
            if !sta.used {
                continue;
            }
            let dist = haversine_km(input.lat, input.lon, sta.lat, sta.lon);
            if dist <= 600.0 {
                let (sx, sy) = lonlat_to_world(sta.lon, sta.lat);
                min_x = min_x.min(sx);
                max_x = max_x.max(sx);
                min_y = min_y.min(sy);
                max_y = max_y.max(sy);
                included_used += 1;
            }
        }

        // If no nearby used stations, include nearby stations for geographic context.
        if included_used == 0 {
            for sta in &input.stations {
                let dist = haversine_km(input.lat, input.lon, sta.lat, sta.lon);
                if dist <= 350.0 {
                    let (sx, sy) = lonlat_to_world(sta.lon, sta.lat);
                    min_x = min_x.min(sx);
                    max_x = max_x.max(sx);
                    min_y = min_y.min(sy);
                    max_y = max_y.max(sy);
                }
            }
        }

        // Keep the epicentre comfortably framed while showing all used stations.
        let half_x = (max_x - ex).abs().max((ex - min_x).abs());
        let half_y = (max_y - ey).abs().max((ey - min_y).abs());
        let span_x = (max_x - min_x).max(half_x * 1.45);
        let span_y = (max_y - min_y).max(half_y * 1.45);

        // Minimum framing span ~1.6° latitude so coastlines keep a clean margin.
        let (_, y_n) = lonlat_to_world(input.lon, (input.lat + 0.8).min(82.0));
        let (_, y_s) = lonlat_to_world(input.lon, (input.lat - 0.8).max(-82.0));
        let min_span = (y_s - y_n).abs();

        let padded_w = (span_x.max(min_span) * 1.30).max(min_span);
        let padded_h = (span_y.max(min_span) * 1.30).max(min_span);

        let avail_w = f64::from(MAP_W) - 120.0;
        let avail_h = f64::from(MAP_H) - 120.0;
        let scale = (avail_w / padded_w).min(avail_h / padded_h);

        // Blend the bounding-box midpoint with the epicentre so it stays
        // prominent while the stations remain inside the map.
        let mid_x = (min_x + max_x) * 0.5;
        let mid_y = (min_y + max_y) * 0.5;
        let cx_w = mid_x * 0.65 + ex * 0.35;
        let cy_w = mid_y * 0.65 + ey * 0.35;
        let (_, center_lat) = world_to_lonlat(cx_w, cy_w);

        Self {
            cx_w,
            cy_w,
            scale,
            center_px: MAP_W * 0.5,
            center_py: MAP_H * 0.5,
            center_lat,
        }
    }

    fn world_to_px(&self, wx: f64, wy: f64) -> (f32, f32) {
        let px = self.center_px + ((wx - self.cx_w) * self.scale) as f32;
        let py = self.center_py + ((wy - self.cy_w) * self.scale) as f32;
        (px, py)
    }

    fn lonlat_to_px(&self, lon: f64, lat: f64) -> (f32, f32) {
        let (wx, wy) = lonlat_to_world(lon, lat);
        self.world_to_px(wx, wy)
    }

    fn px_to_lonlat(&self, px: f32, py: f32) -> (f64, f64) {
        let wx = self.cx_w + f64::from(px - self.center_px) / self.scale;
        let wy = self.cy_w + f64::from(py - self.center_py) / self.scale;
        world_to_lonlat(wx, wy)
    }

    fn km_to_px(&self, km: f64, lat: f64) -> f32 {
        let cos_lat = lat.to_radians().cos().max(0.05);
        let units_per_km = crate::basemap::WORLD / (40_075.017 * cos_lat);
        (km * units_per_km * self.scale) as f32
    }
}

fn draw_basemap(pixmap: &mut Pixmap, map: &Basemap, view: &MapViewport, pal: &Palette) {
    // Land: `map.land` holds East Asia outside Taiwan; `map.counties` and
    // `map.towns` hold Taiwan.
    let land_paint = paint(pal.land);
    for rings in [&map.land, &map.counties, &map.towns] {
        if let Some(path) = build_fill_path(rings, view) {
            pixmap.fill_path(
                &path,
                &land_paint,
                FillRule::EvenOdd,
                Transform::identity(),
                None,
            );
        }
    }
    let round = |width: f32| Stroke {
        width,
        line_join: LineJoin::Round,
        line_cap: LineCap::Round,
        ..Stroke::default()
    };
    // Coastline of the land outside Taiwan, town and county boundaries
    // (skipping tile clip seams), as the app's map draws them.
    for (rings, color, width) in [
        (&map.land, pal.coast, 0.9),
        (&map.towns, pal.town, 0.75),
        (&map.counties, pal.coast, 1.25),
    ] {
        if let Some(path) = build_border_path(rings, view) {
            stroke_path(pixmap, &path, color, &round(width));
        }
    }
}

fn build_fill_path(rings: &[Ring], view: &MapViewport) -> Option<Path> {
    let mut pb = PathBuilder::new();
    for ring in rings {
        if ring.len() < 3 || !ring_visible(ring, view) {
            continue;
        }
        for (i, pt) in ring.iter().enumerate() {
            let (px, py) = view.world_to_px(f64::from(pt[0]), f64::from(pt[1]));
            if i == 0 {
                pb.move_to(px, py);
            } else {
                pb.line_to(px, py);
            }
        }
        pb.close();
    }
    pb.finish()
}

fn build_border_path(rings: &[Ring], view: &MapViewport) -> Option<Path> {
    let mut pb = PathBuilder::new();
    for ring in rings {
        let n = ring.len();
        if n < 2 || !ring_visible(ring, view) {
            continue;
        }
        for i in 0..n {
            let a = ring[i];
            let b = ring[(i + 1) % n];
            if is_seam(a, b) {
                continue;
            }
            let (ax, ay) = view.world_to_px(f64::from(a[0]), f64::from(a[1]));
            let (bx, by) = view.world_to_px(f64::from(b[0]), f64::from(b[1]));
            pb.move_to(ax, ay);
            pb.line_to(bx, by);
        }
    }
    pb.finish()
}

/// Whether any of `ring`'s bounding box lies on the map (with a margin).
fn ring_visible(ring: &Ring, view: &MapViewport) -> bool {
    let (mut x0, mut y0, mut x1, mut y1) = (
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    );
    for pt in ring {
        let (px, py) = view.world_to_px(f64::from(pt[0]), f64::from(pt[1]));
        x0 = x0.min(px);
        x1 = x1.max(px);
        y0 = y0.min(py);
        y1 = y1.max(py);
    }
    x1 >= -64.0 && x0 <= MAP_W + 64.0 && y1 >= -64.0 && y0 <= MAP_H + 64.0
}

// =============================================================================
// Graticule
// =============================================================================

struct GraticuleLabel {
    text: String,
    x: f32,
    baseline: f32,
    align: Align,
    rect: [f32; 4],
}

struct Graticule {
    /// Pixel x of each meridian drawn.
    meridians: Vec<f32>,
    /// Pixel y of each parallel drawn.
    parallels: Vec<f32>,
    labels: Vec<GraticuleLabel>,
}

impl Graticule {
    /// The label boxes station labels must keep clear of.
    fn reserved(&self) -> Vec<[f32; 4]> {
        self.labels.iter().map(|l| l.rect).collect()
    }
}

const GRATICULE_LABEL_PX: f32 = 13.0;

/// The graticule step in degrees for a map spanning `lat_span` degrees:
/// the finest of 0.1 … 10 that draws at most 8 parallels.
fn graticule_step(lat_span: f64) -> f64 {
    [0.1, 0.2, 0.25, 0.5, 1.0, 2.0, 5.0, 10.0]
        .into_iter()
        .find(|step| lat_span / step <= 8.0)
        .unwrap_or(10.0)
}

/// `24°N`, `121.5°E`, `23.25°N`: as many decimals as `step` needs.
fn degree_label(v: f64, step: f64, pos: char, neg: char) -> String {
    let decimals = if step >= 1.0 {
        0
    } else if (step * 10.0).fract().abs() < 1e-9 {
        1
    } else {
        2
    };
    let hemi = if v >= 0.0 { pos } else { neg };
    format!("{:.*}°{hemi}", decimals, v.abs())
}

/// Meridians, parallels and their degree labels: longitudes along the top
/// edge, latitudes along the left edge.
fn plan_graticule(view: &MapViewport, fonts: &Fonts) -> Graticule {
    let (lon_min, lat_max) = view.px_to_lonlat(0.0, 0.0);
    let (lon_max, lat_min) = view.px_to_lonlat(MAP_W, MAP_H);
    let step = graticule_step((lat_max - lat_min).abs());
    let style = Style::new(GRATICULE_LABEL_PX, Color::BLACK);
    let mut out = Graticule {
        meridians: Vec::new(),
        parallels: Vec::new(),
        labels: Vec::new(),
    };
    let first = |v: f64| (v / step).ceil() as i64;
    let last = |v: f64| (v / step).floor() as i64;
    for k in first(lon_min)..=last(lon_max) {
        let lon = k as f64 * step;
        let (x, _) = view.lonlat_to_px(lon, view.center_lat);
        if !(4.0..=MAP_W - 4.0).contains(&x) {
            continue;
        }
        out.meridians.push(x);
        if (70.0..=MAP_W - 40.0).contains(&x) {
            let text = degree_label(lon, step, 'E', 'W');
            let w = fonts.measure(&text, &style);
            out.labels.push(GraticuleLabel {
                rect: [x - w * 0.5 - 3.0, 8.0, x + w * 0.5 + 3.0, 28.0],
                text,
                x,
                baseline: 23.0,
                align: Align::Center,
            });
        }
    }
    for k in first(lat_min)..=last(lat_max) {
        let lat = k as f64 * step;
        let (_, y) = view.lonlat_to_px(0.0, lat);
        if !(4.0..=MAP_H - 4.0).contains(&y) {
            continue;
        }
        out.parallels.push(y);
        if (44.0..=MAP_H - 24.0).contains(&y) {
            let text = degree_label(lat, step, 'N', 'S');
            let w = fonts.measure(&text, &style);
            out.labels.push(GraticuleLabel {
                rect: [8.0, y - 17.0, 14.0 + w + 3.0, y - 1.0],
                text,
                x: 12.0,
                baseline: y - 5.0,
                align: Align::Left,
            });
        }
    }
    out
}

fn draw_graticule_lines(pixmap: &mut Pixmap, g: &Graticule, pal: &Palette) {
    let mut pb = PathBuilder::new();
    for &x in &g.meridians {
        pb.move_to(x, 0.0);
        pb.line_to(x, MAP_H);
    }
    for &y in &g.parallels {
        pb.move_to(0.0, y);
        pb.line_to(MAP_W, y);
    }
    if let Some(path) = pb.finish() {
        stroke_path(
            pixmap,
            &path,
            alpha(pal.fg, 0.14),
            &Stroke {
                width: 1.0,
                ..Stroke::default()
            },
        );
    }
}

fn draw_graticule_labels(pixmap: &mut Pixmap, cx: &Ctx, g: &Graticule) {
    let style = Style::new(GRATICULE_LABEL_PX, cx.pal.map_text);
    for l in &g.labels {
        cx.fonts.draw_halo(
            pixmap,
            &l.text,
            l.x,
            l.baseline,
            l.align,
            &style,
            cx.pal.halo,
            3.0,
        );
    }
}

// =============================================================================
// Map marks: plan (testable) then draw
// =============================================================================

/// Every class of mark the map can draw; the legend names each one drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Mark {
    Epicentre,
    ErrorCircle,
    Raypath,
    ResidualOk,
    ResidualWarn,
    ResidualDanger,
    /// Not used by the location, or no finite residual: hollow `--dim`.
    NotUsed,
}

/// The mark of a station: by its largest |residual| when it was used and
/// has one, else [`Mark::NotUsed`] (never a "good" mark).
fn residual_mark(used: bool, residual_s: Option<f64>) -> Mark {
    match residual_s {
        Some(r) if used && r.is_finite() => {
            let a = r.abs();
            if a <= RESIDUAL_OK_MAX_S {
                Mark::ResidualOk
            } else if a <= RESIDUAL_WARN_MAX_S {
                Mark::ResidualWarn
            } else {
                Mark::ResidualDanger
            }
        }
        _ => Mark::NotUsed,
    }
}

/// How a station mark is drawn: status colour and size, or hollow.
#[derive(Clone, Copy, Debug, PartialEq)]
struct TriangleStyle {
    /// `None`: hollow.
    fill: Option<Color>,
    stroke: Color,
    radius: f32,
}

/// The station triangle of `mark`: a status colour and a size that grows
/// with the residual (the second channel); hollow `--dim` for a station not
/// used.
fn triangle_style(mark: Mark, pal: &Palette) -> TriangleStyle {
    let radius = triangle_radius(mark);
    let filled = |color: Color| TriangleStyle {
        fill: Some(color),
        stroke: pal.panel,
        radius,
    };
    match mark {
        Mark::ResidualOk => filled(pal.ok),
        Mark::ResidualWarn => filled(pal.warn),
        Mark::ResidualDanger => filled(pal.danger),
        _ => TriangleStyle {
            fill: None,
            stroke: pal.dim,
            radius,
        },
    }
}

/// A station triangle's size: it grows with the residual class.
fn triangle_radius(mark: Mark) -> f32 {
    match mark {
        Mark::ResidualOk => 7.0,
        Mark::ResidualWarn => 9.5,
        Mark::ResidualDanger => 12.0,
        _ => 6.0,
    }
}

/// How severe a station's mark is, for label priority.
fn severity(mark: Mark) -> u8 {
    match mark {
        Mark::ResidualDanger => 3,
        Mark::ResidualWarn => 2,
        Mark::ResidualOk => 1,
        _ => 0,
    }
}

#[derive(Clone, Debug)]
struct MapLabel {
    /// Left edge.
    x: f32,
    baseline: f32,
    code: String,
    /// `+0.32 s`, when it fits.
    residual: Option<String>,
    /// The box kept clear of other labels.
    #[cfg_attr(not(test), allow(dead_code))]
    rect: [f32; 4],
}

#[derive(Clone, Debug)]
struct StationMark {
    x: f32,
    y: f32,
    mark: Mark,
    label: Option<MapLabel>,
}

struct MapPlan {
    epicentre: (f32, f32),
    /// The ERH circle's radius in pixels and its value in km, when drawn.
    error_circle: Option<(f32, f64)>,
    /// Station ends of the epicentre–station lines.
    rays: Vec<(f32, f32)>,
    /// In draw order: not used first, then by severity.
    stations: Vec<StationMark>,
}

impl MapPlan {
    /// Every mark class this plan draws.
    fn drawn(&self) -> BTreeSet<Mark> {
        let mut out = BTreeSet::from([Mark::Epicentre]);
        if self.error_circle.is_some() {
            out.insert(Mark::ErrorCircle);
        }
        if !self.rays.is_empty() {
            out.insert(Mark::Raypath);
        }
        out.extend(self.stations.iter().map(|s| s.mark));
        out
    }
}

const STATION_LABEL_PX: f32 = 14.0;
const RESIDUAL_LABEL_PX: f32 = 12.5;

/// `+0.32 s`, `−0.18 s`.
fn residual_label(r: f64) -> String {
    format!("{} {}", signed(r, 2), words::SECONDS)
}

fn plan_map(
    input: &LocationReportInput,
    view: &MapViewport,
    fonts: &Fonts,
    reserved: &[[f32; 4]],
) -> MapPlan {
    let (ex, ey) = view.lonlat_to_px(input.lon, input.lat);
    let error_circle = input
        .erh_km
        .filter(|km| km.is_finite() && *km > 0.0)
        .map(|km| (view.km_to_px(km, input.lat), km))
        .filter(|(r, _)| (3.0..=MAP_H).contains(r));
    let on_map =
        |x: f32, y: f32| (8.0..=MAP_W - 8.0).contains(&x) && (8.0..=MAP_H - 8.0).contains(&y);
    let near_map = |x: f32, y: f32| {
        (-200.0..=MAP_W + 200.0).contains(&x) && (-200.0..=MAP_H + 200.0).contains(&y)
    };

    let mut rays = Vec::new();
    // (mark, input index)
    let mut stations: Vec<(StationMark, usize)> = Vec::new();
    for (i, sta) in input.stations.iter().enumerate() {
        let (x, y) = view.lonlat_to_px(sta.lon, sta.lat);
        let mark = residual_mark(sta.used, sta.residual_s);
        if mark != Mark::NotUsed && near_map(x, y) {
            rays.push((x, y));
        }
        if on_map(x, y) {
            stations.push((
                StationMark {
                    x,
                    y,
                    mark,
                    label: None,
                },
                i,
            ));
        }
    }

    // Labels: used stations, worst residual first, then nearest; each tries
    // its code with its residual, then its code alone, at eight positions.
    let mut boxes: Vec<[f32; 4]> = reserved.to_vec();
    boxes.push([ex - 18.0, ey - 18.0, ex + 18.0, ey + 18.0]);
    for (s, _) in &stations {
        if s.mark != Mark::NotUsed {
            let r = triangle_radius(s.mark) + 2.0;
            boxes.push([s.x - r, s.y - r, s.x + r, s.y + r]);
        }
    }
    let mut order: Vec<usize> = (0..stations.len())
        .filter(|&k| stations[k].0.mark != Mark::NotUsed)
        .collect();
    let dist = |k: usize| {
        let sta = &input.stations[stations[k].1];
        haversine_km(input.lat, input.lon, sta.lat, sta.lon)
    };
    order.sort_by(|&a, &b| {
        severity(stations[b].0.mark)
            .cmp(&severity(stations[a].0.mark))
            .then(dist(a).total_cmp(&dist(b)))
    });
    let code_style = Style::new(STATION_LABEL_PX, Color::BLACK);
    let res_style = Style::new(RESIDUAL_LABEL_PX, Color::BLACK);
    for k in order {
        let (s, idx) = &stations[k];
        let sta = &input.stations[*idx];
        let r = triangle_radius(s.mark);
        let code_w = fonts.measure(&sta.code, &code_style);
        let residual = sta.residual_s.filter(|v| v.is_finite()).map(residual_label);
        let texts: Vec<Option<String>> = match residual {
            Some(res) => vec![Some(res), None],
            None => vec![None],
        };
        let mut placed = None;
        'texts: for res in texts {
            let w = code_w
                + res
                    .as_ref()
                    .map_or(0.0, |t| 5.0 + fonts.measure(t, &res_style));
            let g = r + 5.0;
            let candidates = [
                (s.x + g, s.y + 5.0, Align::Left),
                (s.x - g, s.y + 5.0, Align::Right),
                (s.x, s.y - r - 7.0, Align::Center),
                (s.x, s.y + r + 18.0, Align::Center),
                (s.x + g - 2.0, s.y - r - 3.0, Align::Left),
                (s.x - g + 2.0, s.y - r - 3.0, Align::Right),
                (s.x + g - 2.0, s.y + r + 15.0, Align::Left),
                (s.x - g + 2.0, s.y + r + 15.0, Align::Right),
            ];
            for (lx, baseline, align) in candidates {
                let left = match align {
                    Align::Left => lx,
                    Align::Center => lx - w * 0.5,
                    Align::Right => lx - w,
                };
                let rect = [left - 2.0, baseline - 14.0, left + w + 2.0, baseline + 4.0];
                if rect[0] < 6.0 || rect[2] > MAP_W - 6.0 || rect[1] < 6.0 || rect[3] > MAP_H - 6.0
                {
                    continue;
                }
                if boxes.iter().any(|b| rects_overlap(rect, *b)) {
                    continue;
                }
                boxes.push(rect);
                placed = Some(MapLabel {
                    x: left,
                    baseline,
                    code: sta.code.clone(),
                    residual: res.clone(),
                    rect,
                });
                break 'texts;
            }
        }
        stations[k].0.label = placed;
    }

    let mut stations: Vec<StationMark> = stations.into_iter().map(|(s, _)| s).collect();
    stations.sort_by_key(|s| severity(s.mark));
    MapPlan {
        epicentre: (ex, ey),
        error_circle,
        rays,
        stations,
    }
}

fn draw_map_marks(pixmap: &mut Pixmap, cx: &Ctx, plan: &MapPlan) {
    let pal = cx.pal;
    let (ex, ey) = plan.epicentre;

    // 1. Epicentre–station lines.
    let mut pb = PathBuilder::new();
    for &(sx, sy) in &plan.rays {
        pb.move_to(ex, ey);
        pb.line_to(sx, sy);
    }
    if let Some(path) = pb.finish() {
        stroke_path(
            pixmap,
            &path,
            raypath_color(pal),
            &Stroke {
                width: 1.0,
                ..Stroke::default()
            },
        );
    }

    // 2. ERH circle, as the app's map draws the current event's (its
    // outline again over the epicentre, below).
    if let Some((r, _)) = plan.error_circle {
        draw_error_circle(pixmap, ex, ey, r, pal, true);
    }

    // 3. Stations, worst on top.
    for s in &plan.stations {
        draw_triangle(pixmap, s.x, s.y, &triangle_style(s.mark, pal), pal);
    }

    // 4. Labels.
    let code_style = Style::new(STATION_LABEL_PX, pal.map_text);
    let res_style = Style::new(RESIDUAL_LABEL_PX, pal.map_text);
    for label in plan.stations.iter().filter_map(|s| s.label.as_ref()) {
        let w = cx.fonts.draw_halo(
            pixmap,
            &label.code,
            label.x,
            label.baseline,
            Align::Left,
            &code_style,
            pal.halo,
            3.5,
        );
        if let Some(res) = &label.residual {
            cx.fonts.draw_halo(
                pixmap,
                res,
                label.x + w + 5.0,
                label.baseline,
                Align::Left,
                &res_style,
                pal.halo,
                3.5,
            );
        }
    }

    // 5. Epicentre, and a small error circle's outline over it.
    draw_epicentre(pixmap, ex, ey, 12.0, pal, cx.epicentre);
    if let Some((r, _)) = plan.error_circle.filter(|(r, _)| *r < 16.0) {
        draw_error_circle(pixmap, ex, ey, r, pal, false);
    }
}

fn raypath_color(pal: &Palette) -> Color {
    alpha(pal.muted, 0.6)
}

fn draw_error_circle(pixmap: &mut Pixmap, x: f32, y: f32, r: f32, pal: &Palette, fill: bool) {
    if let Some(circle) = PathBuilder::from_circle(x, y, r) {
        if fill {
            fill_path(pixmap, &circle, alpha(pal.accent, 0.14));
        }
        stroke_path(
            pixmap,
            &circle,
            pal.accent,
            &Stroke {
                width: 1.5,
                dash: StrokeDash::new(vec![4.0, 3.0], 0.0),
                ..Stroke::default()
            },
        );
    }
}

fn triangle_path(cx: f32, cy: f32, r: f32) -> Option<Path> {
    let mut pb = PathBuilder::new();
    pb.move_to(cx, cy - r * 1.05);
    pb.line_to(cx + r * 0.96, cy + r * 0.78);
    pb.line_to(cx - r * 0.96, cy + r * 0.78);
    pb.close();
    pb.finish()
}

/// A station triangle: filled with a 2 px ring in the surface colour, or
/// hollow (`--dim` over a surface-coloured halo so it shows on any land).
fn draw_triangle(pixmap: &mut Pixmap, cx: f32, cy: f32, style: &TriangleStyle, pal: &Palette) {
    let Some(path) = triangle_path(cx, cy, style.radius) else {
        return;
    };
    let round = |width: f32| Stroke {
        width,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };
    match style.fill {
        Some(fill) => {
            stroke_path(pixmap, &path, style.stroke, &round(4.0));
            fill_path(pixmap, &path, fill);
        }
        None => {
            stroke_path(pixmap, &path, alpha(pal.panel, 0.8), &round(3.6));
            stroke_path(pixmap, &path, style.stroke, &round(1.6));
        }
    }
}

/// The epicentre `×` in `ink` (`--accent`, the app's current-event colour)
/// with a surface-coloured outline.
fn draw_epicentre(pixmap: &mut Pixmap, cx: f32, cy: f32, arm: f32, pal: &Palette, ink: Color) {
    let mut pb = PathBuilder::new();
    pb.move_to(cx - arm, cy - arm);
    pb.line_to(cx + arm, cy + arm);
    pb.move_to(cx + arm, cy - arm);
    pb.line_to(cx - arm, cy + arm);
    if let Some(path) = pb.finish() {
        let width = (arm * 0.42).max(2.6);
        for (color, w) in [(pal.panel, width + 4.0), (ink, width)] {
            stroke_path(
                pixmap,
                &path,
                color,
                &Stroke {
                    width: w,
                    line_cap: LineCap::Round,
                    ..Stroke::default()
                },
            );
        }
    }
}

// =============================================================================
// Legend band
// =============================================================================

#[derive(Clone, Debug, PartialEq)]
struct LegendEntry {
    mark: Mark,
    text: String,
}

/// The legend: every mark class `plan` draws, and with any residual class
/// the whole residual scale, with its thresholds in seconds.
fn legend_entries(plan: &MapPlan) -> Vec<LegendEntry> {
    let drawn = plan.drawn();
    let entry = |mark: Mark, text: String| LegendEntry { mark, text };
    let mut out = Vec::new();
    let residual_classes = [Mark::ResidualOk, Mark::ResidualWarn, Mark::ResidualDanger];
    if residual_classes.iter().any(|m| drawn.contains(m)) {
        out.push(entry(
            Mark::ResidualOk,
            format!("≤ {RESIDUAL_OK_MAX_S:.2} {}", words::SECONDS),
        ));
        out.push(entry(
            Mark::ResidualWarn,
            format!(
                "{RESIDUAL_OK_MAX_S:.2}–{RESIDUAL_WARN_MAX_S:.2} {}",
                words::SECONDS
            ),
        ));
        out.push(entry(
            Mark::ResidualDanger,
            format!("> {RESIDUAL_WARN_MAX_S:.2} {}", words::SECONDS),
        ));
    }
    if drawn.contains(&Mark::NotUsed) {
        out.push(entry(Mark::NotUsed, words::NOT_USED.into()));
    }
    out.push(entry(Mark::Epicentre, words::EPICENTRE.into()));
    if let Some((_, km)) = plan.error_circle {
        out.push(entry(
            Mark::ErrorCircle,
            format!("{} {} {}", words::ERROR_CIRCLE, fixed(km, 2), words::KM),
        ));
    }
    if drawn.contains(&Mark::Raypath) {
        out.push(entry(Mark::Raypath, words::RAYPATH.into()));
    }
    out
}

const LEGEND_TEXT_PX: f32 = 14.0;

/// The legend band under the map: station classes on the first row, the
/// other marks on the second, the scale bar and north on the right.
fn draw_legend_band(pixmap: &mut Pixmap, cx: &Ctx, entries: &[LegendEntry], view: &MapViewport) {
    let pal = cx.pal;
    let text = Style::new(LEGEND_TEXT_PX, pal.fg);
    let rows = [MAP_H + 27.0, MAP_H + 58.0];
    let x0 = 24.0;
    let mut cursors = [x0, x0];

    let station_row = |m: Mark| {
        matches!(
            m,
            Mark::ResidualOk | Mark::ResidualWarn | Mark::ResidualDanger | Mark::NotUsed
        )
    };
    if entries.iter().any(|e| station_row(e.mark)) {
        let label = Style::new(13.0, pal.muted);
        cursors[0] += cx.fonts.draw_mid(
            pixmap,
            words::STATION_RESIDUAL,
            cursors[0],
            rows[0],
            Align::Left,
            &label,
        ) + 14.0;
    }
    for e in entries {
        let row = usize::from(!station_row(e.mark));
        let y = rows[row];
        let kx = cursors[row] + 12.0;
        match e.mark {
            Mark::Epicentre => draw_epicentre(pixmap, kx, y, 6.0, pal, cx.epicentre),
            Mark::ErrorCircle => draw_error_circle(pixmap, kx, y, 9.0, pal, true),
            Mark::Raypath => {
                draw_line(pixmap, kx - 11.0, y, kx + 11.0, y, raypath_color(pal), 1.5);
            }
            m => {
                let style = triangle_style(m, pal);
                draw_triangle(pixmap, kx, y + style.radius * 0.12, &style, pal);
            }
        }
        cursors[row] += 30.0;
        cursors[row] += cx
            .fonts
            .draw_mid(pixmap, &e.text, cursors[row], y, Align::Left, &text)
            + 22.0;
    }

    draw_scale_bar(pixmap, cx, view, MAP_W - 24.0, MAP_H + 46.0);
}

/// A scale bar ending at `right`, with `0`, the half and the full length
/// labelled, and a north arrow to its right.
fn draw_scale_bar(pixmap: &mut Pixmap, cx: &Ctx, view: &MapViewport, right: f32, y: f32) {
    let pal = cx.pal;
    let mut chosen = (50.0, view.km_to_px(50.0, view.center_lat));
    for km in [
        5.0, 10.0, 20.0, 25.0, 50.0, 100.0, 200.0, 250.0, 500.0, 1000.0,
    ] {
        let px = view.km_to_px(km, view.center_lat);
        if (90.0..=200.0).contains(&px) {
            chosen = (km, px);
            break;
        }
    }
    let (km, len) = (chosen.0, chosen.1.clamp(40.0, 240.0));
    let arrow_w = 26.0;
    let x1 = right - arrow_w - 16.0;
    let x0 = x1 - len;
    let half = (x0 + x1) * 0.5;
    // Two-segment bar: first half filled, second outlined.
    fill_rect(pixmap, x0, y - 3.0, len * 0.5, 6.0, pal.fg);
    stroke_rect(pixmap, x0, y - 3.0, len, 6.0, pal.fg, 1.0);
    let st = Style::new(12.0, pal.muted);
    cx.fonts.draw(pixmap, "0", x0, y - 9.0, Align::Center, &st);
    cx.fonts.draw(
        pixmap,
        &trim_number(km * 0.5),
        half,
        y - 9.0,
        Align::Center,
        &st,
    );
    cx.fonts.draw(
        pixmap,
        &format!("{} {}", trim_number(km), words::KM),
        x1,
        y - 9.0,
        Align::Center,
        &st,
    );

    // North arrow.
    let ax = right - arrow_w * 0.5;
    let mut pb = PathBuilder::new();
    pb.move_to(ax, y - 12.0);
    pb.line_to(ax + 7.0, y + 8.0);
    pb.line_to(ax, y + 3.0);
    pb.line_to(ax - 7.0, y + 8.0);
    pb.close();
    if let Some(path) = pb.finish() {
        fill_path(pixmap, &path, pal.fg);
    }
    cx.fonts.draw(
        pixmap,
        words::NORTH,
        ax,
        y - 16.0,
        Align::Center,
        &Style::new(12.0, pal.fg).bold(),
    );
}

// =============================================================================
// Panel
// =============================================================================

const HERO_Y: f32 = 146.0;
const HERO_H: f32 = 120.0;
const GRID_ROW_H: f32 = 44.0;
const SECTION_TITLE_PX: f32 = 16.0;
const FOOTER_RULE_Y: f32 = H - 40.0;

fn draw_panel(pixmap: &mut Pixmap, cx: &Ctx, input: &LocationReportInput, basemap: &Basemap) {
    draw_header(pixmap, cx, input, basemap);
    draw_hero(pixmap, cx, input);
    let mut y = HERO_Y + HERO_H;
    y = draw_other_magnitudes(pixmap, cx, input, y);
    draw_hline(pixmap, CONTENT_X, CONTENT_R, y + 0.5, cx.pal.border, 1.0);
    y = draw_parameters(pixmap, cx, input, y + 12.0);
    draw_hline(pixmap, CONTENT_X, CONTENT_R, y + 0.5, cx.pal.border, 1.0);
    y += 12.0;

    let bottom = FOOTER_RULE_Y - 8.0;
    let n_strips = strip_count(input, y, bottom);
    let strips = &input.waveforms[..n_strips];
    if let Some(window) = strip_window(strips) {
        y = draw_waveforms(pixmap, cx, strips, window, y);
        draw_hline(pixmap, CONTENT_X, CONTENT_R, y + 0.5, cx.pal.border, 1.0);
        y += 12.0;
    }
    if !input.arrivals.is_empty() {
        draw_arrivals(pixmap, cx, input, y, bottom);
    }
    draw_footer(pixmap, cx, input);
}

fn draw_header(pixmap: &mut Pixmap, cx: &Ctx, input: &LocationReportInput, basemap: &Basemap) {
    let pal = cx.pal;
    // Badges: where the location comes from, and its revision (filled on
    // an event's last report).
    let mut x = CONTENT_X;
    let final_report = input.stamp == Some(ReportStamp::Final);
    for (label, revision) in std::iter::once((input.source_label.as_str(), false))
        .chain(input.revision_label.as_deref().map(|label| (label, true)))
        .filter(|(s, _)| !s.trim().is_empty())
    {
        let w = if revision && final_report {
            draw_accent_badge(pixmap, cx, x, 22.0, 28.0, label)
        } else {
            draw_badge(pixmap, cx, x, 22.0, 28.0, label)
        };
        x += w + 8.0;
    }

    let place = place_name(
        basemap,
        input.lat,
        input.lon,
        input.place_override.as_deref(),
    );
    draw_brand_and_title(pixmap, cx, &place);

    // Origin time.
    let lbl = Style::new(15.0, pal.muted);
    let w = cx.fonts.draw(
        pixmap,
        words::ORIGIN_TIME,
        CONTENT_X,
        127.0,
        Align::Left,
        &lbl,
    );
    cx.fonts.draw(
        pixmap,
        &input.origin_time_str,
        CONTENT_X + w + 10.0,
        127.0,
        Align::Left,
        &Style::new(18.0, pal.fg),
    );
}

/// The place at `lat`, `lon`: the basemap's name, else the event's own, else
/// the coordinates.
fn place_name(basemap: &Basemap, lat: f64, lon: f64, own: Option<&str>) -> String {
    basemap
        .describe_taiwan_place(lon, lat)
        .or_else(|| own.filter(|s| !s.trim().is_empty()).map(str::to_string))
        .unwrap_or_else(|| format!("{}  {}", format_lat(lat), format_lon(lon)))
}

/// The brand at the panel's top right and the report's title under it.
fn draw_brand_and_title(pixmap: &mut Pixmap, cx: &Ctx, title: &str) {
    let pal = cx.pal;
    let brand = Style::new(20.0, pal.fg).bold();
    let brand_w = cx
        .fonts
        .draw_mid(pixmap, words::BRAND, CONTENT_R, 36.0, Align::Right, &brand);
    let logo_x = CONTENT_R - brand_w - 34.0;
    draw_neko_logo(pixmap, logo_x, 36.0 - 14.0, 28.0, pal.fg, pal.accent);

    let st = Style::new(34.0, pal.fg).bold();
    let title = cx.fonts.fit_text(title, CONTENT_W, &st);
    cx.fonts
        .draw(pixmap, &title, CONTENT_X, 96.0, Align::Left, &st);
}

/// A neutral badge (no status colour): its width.
fn draw_badge(pixmap: &mut Pixmap, cx: &Ctx, x: f32, y: f32, h: f32, text: &str) -> f32 {
    let st = Style::new(14.0, cx.pal.fg);
    let w = cx.fonts.measure(text, &st) + 22.0;
    fill_rounded_rect(pixmap, x, y, w, h, 4.0, cx.pal.raised);
    stroke_rounded_rect(
        pixmap,
        x + 0.5,
        y + 0.5,
        w - 1.0,
        h - 1.0,
        4.0,
        cx.pal.border,
        1.0,
    );
    cx.fonts
        .draw_mid(pixmap, text, x + w * 0.5, y + h * 0.5, Align::Center, &st);
    w
}

/// A badge filled in `--accent` with bold `--accent-foreground` ink (an
/// event's last report): its width.
fn draw_accent_badge(pixmap: &mut Pixmap, cx: &Ctx, x: f32, y: f32, h: f32, text: &str) -> f32 {
    let st = Style::new(14.0, cx.pal.accent_fg).bold();
    let w = cx.fonts.measure(text, &st) + 22.0;
    fill_rounded_rect(pixmap, x, y, w, h, 4.0, cx.pal.accent);
    cx.fonts
        .draw_mid(pixmap, text, x + w * 0.5, y + h * 0.5, Align::Center, &st);
    w
}

/// The opacity of the veil over a withdrawn report.
const VEIL_ALPHA: f32 = 0.55;
/// The withdrawn stamp's text size, letter spacing and tilt (degrees,
/// clockwise on the image: negative rises to the right).
const STAMP_PX: f32 = 168.0;
const STAMP_TRACKING: f32 = 36.0;
const STAMP_ANGLE_DEG: f32 = -12.0;

/// A withdrawn report: the whole image under a translucent grey veil, and
/// across its centre a rubber stamp `已撤銷` in `--danger` (the alert red)
/// — a double frame round bold letters, on a plate of the theme's
/// background so it reads over the map and the panel in either theme.
fn draw_withdrawn(pixmap: &mut Pixmap, cx: &Ctx) {
    let pal = cx.pal;
    fill_rect(pixmap, 0.0, 0.0, W, H, alpha(pal.veil, VEIL_ALPHA));

    let st = Style::new(STAMP_PX, pal.danger)
        .bold()
        .tracking(STAMP_TRACKING);
    let Some((letters, text_w)) =
        cx.fonts
            .outline_mid(words::WITHDRAWN_STAMP, 0.0, 0.0, Align::Center, &st)
    else {
        return;
    };
    let (pad_x, pad_y) = (STAMP_PX * 0.36, STAMP_PX * 0.26);
    let (w, h) = (text_w + 2.0 * pad_x, STAMP_PX + 2.0 * pad_y);
    let at = Transform::from_rotate(STAMP_ANGLE_DEG).post_translate(W * 0.5, H * 0.5);
    let frame = |inset: f32| {
        rounded_rect_path(
            -w * 0.5 + inset,
            -h * 0.5 + inset,
            w - 2.0 * inset,
            h - 2.0 * inset,
            18.0 - inset * 0.5,
        )
    };
    if let Some(plate) = frame(0.0) {
        pixmap.fill_path(
            &plate,
            &paint(alpha(pal.background, 0.62)),
            FillRule::Winding,
            at,
            None,
        );
    }
    for (inset, width) in [(7.0, 10.0), (22.0, 3.0)] {
        if let Some(path) = frame(inset) {
            pixmap.stroke_path(
                &path,
                &paint(pal.danger),
                &Stroke {
                    width,
                    line_join: LineJoin::Round,
                    ..Stroke::default()
                },
                at,
                None,
            );
        }
    }
    pixmap.fill_path(&letters, &paint(pal.danger), FillRule::Winding, at, None);
}

/// The headline row: magnitude, depth and (when solved) the CMT.
fn draw_hero(pixmap: &mut Pixmap, cx: &Ctx, input: &LocationReportInput) {
    let pal = cx.pal;
    let y = HERO_Y;
    let label = Style::new(14.0, pal.muted);
    let note = Style::new(14.0, pal.muted);

    // Magnitude: type and value in the primary ink.
    let x = CONTENT_X;
    cx.fonts
        .draw(pixmap, words::MAGNITUDE, x, y + 18.0, Align::Left, &label);
    match input.preferred_mag_value.filter(|v| v.is_finite()) {
        Some(v) => {
            let mut tx = x;
            if let Some(kind) = input
                .preferred_mag_label
                .as_deref()
                .filter(|k| !k.is_empty())
            {
                tx += cx.fonts.draw(
                    pixmap,
                    kind,
                    tx,
                    y + 80.0,
                    Align::Left,
                    &Style::new(30.0, pal.fg),
                ) + 10.0;
            }
            cx.fonts.draw(
                pixmap,
                &magnitude_text(
                    v,
                    input.preferred_mag_lower_bound,
                    input.preferred_mag_inaccurate,
                ),
                tx,
                y + 80.0,
                Align::Left,
                &Style::new(64.0, pal.fg).bold(),
            );
        }
        None => {
            cx.fonts.draw(
                pixmap,
                words::NONE,
                x,
                y + 80.0,
                Align::Left,
                &Style::new(64.0, pal.muted).bold(),
            );
        }
    }
    cx.fonts.draw(
        pixmap,
        &magnitude_note(
            input.preferred_mag_value.is_some(),
            input.preferred_mag_lower_bound,
            input.preferred_mag_inaccurate,
            input.preferred_mag_err,
            input.preferred_mag_stations,
        ),
        x,
        y + 106.0,
        Align::Left,
        &note,
    );

    let x = CONTENT_X + 300.0;
    draw_depth(pixmap, cx, x, &depth_value_text(input), &depth_note(input));

    // CMT.
    if let Some(cmt) = &input.cmt {
        draw_cmt(pixmap, cx, cmt, CONTENT_X + 548.0, y);
    }
}

/// The headline depth at `x`: its value, the unit and the note under it.
fn draw_depth(pixmap: &mut Pixmap, cx: &Ctx, x: f32, value: &str, note: &str) {
    let pal = cx.pal;
    let y = HERO_Y;
    let small = Style::new(14.0, pal.muted);
    let big = Style::new(52.0, pal.fg).bold();
    let unit = Style::new(22.0, pal.muted);
    cx.fonts
        .draw(pixmap, words::DEPTH, x, y + 18.0, Align::Left, &small);
    let w = cx.fonts.draw(pixmap, value, x, y + 80.0, Align::Left, &big);
    let unit_x = x + w + 8.0;
    cx.fonts
        .draw(pixmap, words::KM, unit_x, y + 80.0, Align::Left, &unit);
    cx.fonts
        .draw(pixmap, note, x, y + 106.0, Align::Left, &small);
}

/// The note under the headline magnitude: what limits it, its error and its
/// stations, or that there is none (`some` false).
fn magnitude_note(
    some: bool,
    lower_bound: bool,
    inaccurate: bool,
    error: Option<f64>,
    stations: Option<usize>,
) -> String {
    let mut parts: Vec<String> = Vec::new();
    if some && lower_bound {
        parts.push(words::LOWER_BOUND.into());
    }
    if some && inaccurate {
        parts.push(words::INACCURATE.into());
    }
    if let Some(err) = error.filter(|e| e.is_finite() && *e > 0.0) {
        parts.push(format!("±{err:.2}"));
    }
    if let Some(n) = stations.filter(|n| *n > 0) {
        parts.push(words::stations(n));
    }
    match parts.is_empty() {
        true if some => words::PREFERRED.into(),
        true => words::NO_MAGNITUDE.into(),
        false => parts.join(words::SEP),
    }
}

fn draw_cmt(pixmap: &mut Pixmap, cx: &Ctx, cmt: &CmtInput, x: f32, y: f32) {
    let pal = cx.pal;
    let r = 50.0;
    let (bx, by) = (x + r + 2.0, y + HERO_H * 0.5);
    draw_beachball(
        pixmap,
        bx,
        by,
        r,
        cmt.moment_tensor,
        Some((cmt.np1.strike_deg, cmt.np1.dip_deg)),
        Some((cmt.np2.strike_deg, cmt.np2.dip_deg)),
        &pal.beachball(),
    );
    let tx = bx + r + 16.0;
    let max_w = CONTENT_R - tx;
    let fit = |text: &str, st: &Style| cx.fonts.fit_text(text, max_w, st);
    let muted = Style::new(13.0, pal.muted);
    let plane = Style::new(15.0, pal.fg);
    cx.fonts.draw(
        pixmap,
        words::CMT,
        tx,
        y + 18.0,
        Align::Left,
        &Style::new(14.0, pal.muted),
    );
    let mw = Style::new(18.0, pal.fg).bold();
    let w = cx.fonts.draw(
        pixmap,
        &format!("{} {:.2}", words::MW_STAR, cmt.mw),
        tx,
        y + 42.0,
        Align::Left,
        &mw,
    );
    let fit_rest = |text: &str| cx.fonts.fit_text(text, max_w - w - 10.0, &muted);
    cx.fonts.draw(
        pixmap,
        &fit_rest(&format!(
            "{} {:.0}%{}{} {:.0}%",
            words::VR,
            cmt.variance_reduction,
            words::SEP,
            words::DC,
            cmt.double_couple
        )),
        tx + w + 10.0,
        y + 42.0,
        Align::Left,
        &muted,
    );
    for (np, name, baseline) in [(cmt.np1, words::NP1, 65.0), (cmt.np2, words::NP2, 86.0)] {
        cx.fonts.draw(
            pixmap,
            &fit(
                &format!(
                    "{name}  {:.0}° / {:.0}° / {:.0}°",
                    np.strike_deg, np.dip_deg, np.rake_deg
                ),
                &plane,
            ),
            tx,
            y + baseline,
            Align::Left,
            &plane,
        );
    }
    cx.fonts.draw(
        pixmap,
        &fit(&words::cmt_meta(cmt.depth_km, cmt.stations), &muted),
        tx,
        y + 107.0,
        Align::Left,
        &muted,
    );
}

/// The other magnitudes on one line under the headline, and the footnote
/// `*可能不準確` after them when any drawn is marked: its bottom.
fn draw_other_magnitudes(
    pixmap: &mut Pixmap,
    cx: &Ctx,
    input: &LocationReportInput,
    y: f32,
) -> f32 {
    let others: Vec<&MagnitudeInput> = input
        .magnitudes
        .iter()
        .filter(|m| !m.preferred && m.value.is_finite())
        .collect();
    if others.is_empty() {
        return y + 10.0;
    }
    let pal = cx.pal;
    let baseline = y + 24.0;
    let mut x = CONTENT_X;
    x += cx.fonts.draw(
        pixmap,
        words::OTHER_MAGNITUDES,
        x,
        baseline,
        Align::Left,
        &Style::new(14.0, pal.muted),
    ) + 16.0;
    let kind = Style::new(15.0, pal.muted);
    let value = Style::new(17.0, pal.fg);
    let note = Style::new(14.0, pal.muted);
    let note_w = cx.fonts.measure(words::INACCURATE, &note);
    let mut marked = false;
    for (k, m) in others.iter().enumerate() {
        let v = magnitude_text(m.value, m.lower_bound, m.inaccurate);
        let w = cx.fonts.measure(&m.label, &kind) + 6.0 + cx.fonts.measure(&v, &value);
        // Room for the footnote when this one or any after it is marked.
        let footnote = if others[k..].iter().any(|m| m.inaccurate) || marked {
            note_w + 8.0
        } else {
            0.0
        };
        if x + w + footnote > CONTENT_R {
            break;
        }
        x += cx
            .fonts
            .draw(pixmap, &m.label, x, baseline, Align::Left, &kind)
            + 6.0;
        x += cx.fonts.draw(pixmap, &v, x, baseline, Align::Left, &value) + 24.0;
        marked |= m.inaccurate;
    }
    if marked {
        cx.fonts.draw(
            pixmap,
            words::INACCURATE,
            x - 16.0,
            baseline,
            Align::Left,
            &note,
        );
    }
    y + 38.0
}

/// One cell of the parameter grid.
struct ParamCell {
    label: &'static str,
    value: String,
    /// A status dot before the value.
    status: Option<Color>,
    /// Columns the cell spans.
    span: usize,
}

/// The hypocentre parameter grid's cells, row by row (four columns).
fn parameter_cells(input: &LocationReportInput, pal: &Palette) -> Vec<ParamCell> {
    let cell = |label, value: String| ParamCell {
        label,
        value,
        status: None,
        span: 1,
    };
    let km = |v: Option<f64>| {
        v.filter(|v| v.is_finite()).map_or_else(
            || words::NONE.to_string(),
            |v| format!("{} {}", fixed(v, 2), words::KM),
        )
    };
    let quality = {
        let grade = if input.quality.trim().is_empty() {
            words::NONE
        } else {
            input.quality.as_str()
        };
        let parts: Vec<String> = [
            (words::QUALITY_FIT, &input.quality_fit),
            (words::QUALITY_GEOMETRY, &input.quality_geometry),
        ]
        .iter()
        .filter(|(_, v)| !v.trim().is_empty())
        .map(|(k, v)| format!("{k} {v}"))
        .collect();
        words::quality(grade, &parts)
    };
    let model = {
        let name = if input.model_name.trim().is_empty() {
            words::NONE.to_string()
        } else {
            input.model_name.clone()
        };
        match input.model_scope.as_str() {
            "global" => format!("{name}{}{}", words::SEP, words::SCOPE_GLOBAL),
            "regional" => format!("{name}{}{}", words::SEP, words::SCOPE_REGIONAL),
            "generic" => format!("{name}{}{}", words::SEP, words::SCOPE_GENERIC),
            _ => name,
        }
    };
    vec![
        cell(words::LATITUDE, format_lat(input.lat)),
        cell(words::LONGITUDE, format_lon(input.lon)),
        cell(words::ERH, km(input.erh_km)),
        cell(words::ERZ, erz_text(input)),
        cell(
            words::RMS,
            format!("{} {}", fixed(input.rms_s, 2), words::SECONDS),
        ),
        cell(words::GAP, format!("{:.0}°", input.gap_deg)),
        cell(
            words::DMIN,
            format!("{} {}", distance_text(input.dmin_km), words::KM),
        ),
        ParamCell {
            label: words::QUALITY,
            value: quality,
            status: Some(quality_status(&input.quality, pal)),
            span: 1,
        },
        cell(words::STATIONS_USED, words::stations(input.used_stations)),
        cell(
            words::PHASES_USED,
            words::phases(input.p_phases, input.s_phases),
        ),
        ParamCell {
            label: words::MODEL,
            value: model,
            status: None,
            span: 2,
        },
    ]
}

/// The parameter grid: its bottom.
fn draw_parameters(pixmap: &mut Pixmap, cx: &Ctx, input: &LocationReportInput, y: f32) -> f32 {
    let pal = cx.pal;
    let col_w = CONTENT_W / 4.0;
    let label = Style::new(13.0, pal.muted);
    let value = Style::new(18.0, pal.fg);
    let mut col = 0usize;
    let mut row = 0usize;
    for c in parameter_cells(input, pal) {
        if col + c.span > 4 {
            col = 0;
            row += 1;
        }
        let x = CONTENT_X + col as f32 * col_w;
        let top = y + row as f32 * GRID_ROW_H;
        cx.fonts
            .draw(pixmap, c.label, x, top + 14.0, Align::Left, &label);
        let mut vx = x;
        if let Some(status) = c.status {
            if let Some(dot) = PathBuilder::from_circle(x + 5.0, top + 30.0, 5.0) {
                fill_path(pixmap, &dot, status);
            }
            vx += 16.0;
        }
        let max_w = col_w * c.span as f32 - (vx - x) - 14.0;
        cx.fonts.draw(
            pixmap,
            &cx.fonts.fit_text(&c.value, max_w, &value),
            vx,
            top + 36.0,
            Align::Left,
            &value,
        );
        col += c.span;
    }
    y + (row + 1) as f32 * GRID_ROW_H + 6.0
}

/// The quality grade's status colour: A/B ok, C warn, D danger.
fn quality_status(q: &str, pal: &Palette) -> Color {
    match q.trim().chars().next() {
        Some('A' | 'B') => pal.ok,
        Some('C') => pal.warn,
        _ => pal.danger,
    }
}

// =============================================================================
// Waveforms
// =============================================================================

const STRIP_H: f32 = 50.0;
const STRIP_LABEL_W: f32 = 196.0;
const STRIP_TITLE_H: f32 = 30.0;
const STRIP_AXIS_H: f32 = 32.0;
const MIN_TABLE_ROWS: usize = 6;
const TABLE_TITLE_H: f32 = 28.0;
const TABLE_HEADER_H: f32 = 26.0;
const TABLE_ROW_H: f32 = 22.0;

/// The height of a waveform block of `n` strips, with the rule under it.
fn waves_height(n: usize) -> f32 {
    if n == 0 {
        0.0
    } else {
        STRIP_TITLE_H + n as f32 * STRIP_H + STRIP_AXIS_H + 12.0
    }
}

/// How many strips to draw from `y`: up to three, a fourth only when the
/// arrivals table below still holds every arrival, and fewer while the
/// table would get under [`MIN_TABLE_ROWS`] rows.
fn strip_count(input: &LocationReportInput, y: f32, bottom: f32) -> usize {
    let needed = input.arrivals.len();
    let rows_with = |n: usize| table_rows(bottom - (y + waves_height(n)));
    let mut n = input.waveforms.len().min(4);
    if n == 4 && needed > 2 * rows_with(4) {
        n = 3;
    }
    while n > 0 && needed > 0 && rows_with(n) < MIN_TABLE_ROWS.min(needed) {
        n -= 1;
    }
    n
}

/// Rows of a table in `h` px.
fn table_rows(h: f32) -> usize {
    ((h - TABLE_TITLE_H - TABLE_HEADER_H) / TABLE_ROW_H)
        .floor()
        .max(0.0) as usize
}

/// A panel section's title at `y` with a small remark beside it.
fn draw_section_title(pixmap: &mut Pixmap, cx: &Ctx, y: f32, title: &str, remark: &str) {
    let base = y + 18.0;
    let st = Style::new(SECTION_TITLE_PX, cx.pal.fg).bold();
    let w = cx
        .fonts
        .draw(pixmap, title, CONTENT_X, base, Align::Left, &st);
    let x = CONTENT_X + w + 14.0;
    let st = Style::new(13.0, cx.pal.muted);
    cx.fonts.draw(pixmap, remark, x, base, Align::Left, &st);
}

/// A phase mark on a strip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PhaseKind {
    PickedP,
    PickedS,
    TheoreticalP,
    TheoreticalS,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct PhaseStyle {
    color: Color,
    dashed: bool,
    label: &'static str,
}

/// CHARTS.md §1.2: picked P/S solid in the phase colours with a letter;
/// theoretical dashed in the prediction colours, labelled `~P` / `~S`.
fn phase_style(kind: PhaseKind, pal: &Palette) -> PhaseStyle {
    match kind {
        PhaseKind::PickedP => PhaseStyle {
            color: pal.phase_p,
            dashed: false,
            label: words::PHASE_P,
        },
        PhaseKind::PickedS => PhaseStyle {
            color: pal.phase_s,
            dashed: false,
            label: words::PHASE_S,
        },
        PhaseKind::TheoreticalP => PhaseStyle {
            color: pal.phase_p_pred,
            dashed: true,
            label: words::PHASE_P_PRED,
        },
        PhaseKind::TheoreticalS => PhaseStyle {
            color: pal.phase_s_pred,
            dashed: true,
            label: words::PHASE_S_PRED,
        },
    }
}

/// A tick of the strip time axis.
#[derive(Clone, Debug, PartialEq)]
struct AxisTick {
    t: f64,
    x: f32,
    label: String,
    /// The label survived the collision filter.
    shown: bool,
}

/// Round time steps (CHARTS.md §2.3) from 0.1 s to 2 h.
const TIME_STEPS_S: [f64; 17] = [
    0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0, 900.0, 1800.0,
    3600.0, 7200.0,
];

/// The step of a time axis over `t0..t1`: the finest round step that gives
/// at most seven ticks.
fn time_step(t0: f64, t1: f64) -> f64 {
    let count = |step: f64| ((t1 / step).floor() - (t0 / step).ceil()) as i64 + 1;
    TIME_STEPS_S
        .into_iter()
        .find(|&s| count(s) <= 7)
        .unwrap_or(7200.0)
}

/// The tick times of a time axis over `t0..t1`.
fn time_ticks(t0: f64, t1: f64) -> Vec<f64> {
    if !(t0.is_finite() && t1.is_finite() && t1 > t0) {
        return Vec::new();
    }
    let step = time_step(t0, t1);
    let first = (t0 / step).ceil() as i64;
    let last = (t1 / step).floor() as i64;
    (first..=last).map(|k| k as f64 * step).collect()
}

/// `0`, `10`, `−5`, `2.5`: seconds after origin, decimals only below 1 s steps.
fn tick_label(t: f64, step: f64) -> String {
    let decimals = usize::from(step < 1.0);
    let text = format!("{:.*}", decimals, t.abs());
    if t < 0.0 && text.chars().any(|c| c.is_ascii_digit() && c != '0') {
        format!("−{text}")
    } else {
        text
    }
}

/// Which labels to keep so none lands on the previous kept one: the Rust
/// twin of `keptTickLabels` (`wave/interact.ts`), on measured widths.
/// `labels` are `(left, width)`, left to right.
fn kept_tick_labels(labels: &[(f32, f32)], gap: f32) -> Vec<bool> {
    let mut right = f32::NEG_INFINITY;
    labels
        .iter()
        .map(|&(left, width)| {
            if width > 0.0 && left >= right + gap {
                right = left + width;
                true
            } else {
                false
            }
        })
        .collect()
}

const AXIS_LABEL_PX: f32 = 13.0;

/// The strip time axis over `t0..t1` drawn across `x0..x0 + w`.
fn strip_axis(t0: f64, t1: f64, x0: f32, w: f32, fonts: &Fonts) -> Vec<AxisTick> {
    let ticks = time_ticks(t0, t1);
    let step = time_step(t0, t1);
    let style = Style::new(AXIS_LABEL_PX, Color::BLACK);
    let mut out: Vec<AxisTick> = ticks
        .into_iter()
        .map(|t| AxisTick {
            t,
            x: x0 + ((t - t0) / (t1 - t0)) as f32 * w,
            label: tick_label(t, step),
            shown: false,
        })
        .collect();
    let boxes: Vec<(f32, f32)> = out
        .iter()
        .map(|tick| {
            let tw = fonts.measure(&tick.label, &style);
            (tick.x - tw * 0.5, tw)
        })
        .collect();
    for (tick, keep) in out.iter_mut().zip(kept_tick_labels(&boxes, 8.0)) {
        // A label hanging past the plot's right edge is dropped too.
        tick.shown = keep && tick.x + fonts.measure(&tick.label, &style) * 0.5 <= x0 + w + 2.0;
    }
    out
}

/// `1–10 Hz`
fn band_text(band: [f64; 2]) -> String {
    format!("{}–{} Hz", trim_number(band[0]), trim_number(band[1]))
}

/// The time window `strips` share: from the earliest start to the latest
/// end, seconds after origin (`None` when empty or degenerate).
fn strip_window(strips: &[WaveformStripInput]) -> Option<(f64, f64)> {
    let t0 = strips
        .iter()
        .map(|s| s.start_rel_s)
        .fold(f64::INFINITY, f64::min);
    let t1 = strips
        .iter()
        .map(|s| s.start_rel_s + s.duration_s)
        .fold(f64::NEG_INFINITY, f64::max);
    (t0.is_finite() && t1.is_finite() && t1 > t0).then_some((t0, t1))
}

/// The waveform block: title with the filter, the phase legend, the strips
/// and their time axis. Its bottom.
fn draw_waveforms(
    pixmap: &mut Pixmap,
    cx: &Ctx,
    strips: &[WaveformStripInput],
    (t0, t1): (f64, f64),
    y: f32,
) -> f32 {
    let pal = cx.pal;
    let plot_x = CONTENT_X + STRIP_LABEL_W;
    let plot_w = CONTENT_R - plot_x;
    let to_x = |t: f64| plot_x + ((t - t0) / (t1 - t0)) as f32 * plot_w;
    let in_window = |t: &f64| t.is_finite() && (t0..=t1).contains(t);

    // Title and metadata: the filter, if one.
    let bands: Vec<[f64; 2]> = {
        let mut v: Vec<[f64; 2]> = strips.iter().filter_map(|s| s.bandpass_hz).collect();
        v.dedup();
        v
    };
    let uniform_band = bands.len() == 1 && strips.iter().all(|s| s.bandpass_hz.is_some());
    let mut meta: Vec<String> = Vec::new();
    if uniform_band {
        meta.push(format!("{} {}", words::BANDPASS, band_text(bands[0])));
    } else if !bands.is_empty() {
        meta.push(words::BANDPASS_PER_TRACE.into());
    }
    meta.push(words::NORMALISED.into());
    draw_section_title(pixmap, cx, y, words::WAVEFORMS, &meta.join(words::SEP));

    // Phase legend (right): the marks drawn.
    let has_pred = strips.iter().any(|s| {
        s.p_pred_rel_s.is_some_and(|t| in_window(&t))
            || s.s_pred_rel_s.is_some_and(|t| in_window(&t))
    });
    let mut groups: Vec<(&[PhaseKind], &str)> =
        vec![(&[PhaseKind::PickedP, PhaseKind::PickedS], words::PICKED)];
    if has_pred {
        groups.push((
            &[PhaseKind::TheoreticalP, PhaseKind::TheoreticalS],
            words::THEORETICAL,
        ));
    }
    let base = y + 18.0;
    let legend_text = Style::new(13.0, pal.fg);
    let chip_w = |label: &str| cx.fonts.measure(label, &chip_style(pal)) + 8.0;
    let group_w = |kinds: &[PhaseKind], text: &str| {
        kinds
            .iter()
            .map(|&k| 5.0 + chip_w(phase_style(k, pal).label) + 6.0)
            .sum::<f32>()
            + cx.fonts.measure(text, &legend_text)
    };
    let total: f32 =
        groups.iter().map(|(k, t)| group_w(k, t)).sum::<f32>() + 18.0 * (groups.len() - 1) as f32;
    let mut lx = CONTENT_R - total;
    for (kinds, text) in &groups {
        for &kind in *kinds {
            let st = phase_style(kind, pal);
            draw_phase_line(pixmap, lx + 1.0, base - 16.0, base + 5.0, &st);
            lx += 5.0;
            lx += draw_phase_chip(pixmap, cx, lx, base - 12.0, &st) + 6.0;
        }
        lx += cx
            .fonts
            .draw(pixmap, text, lx, base, Align::Left, &legend_text)
            + 18.0;
    }

    // Plot area.
    let top = y + STRIP_TITLE_H;
    let plot_bottom = top + strips.len() as f32 * STRIP_H;
    fill_rect(
        pixmap,
        plot_x,
        top,
        plot_w,
        plot_bottom - top,
        pal.background,
    );
    let axis = strip_axis(t0, t1, plot_x, plot_w, cx.fonts);
    for tick in &axis {
        let color = if tick.t == 0.0 { pal.axis } else { pal.grid };
        draw_vline(pixmap, tick.x.round() + 0.5, top, plot_bottom, color, 1.0);
    }

    let station = Style::new(15.0, pal.fg);
    let small = Style::new(13.0, pal.muted);
    for (i, s) in strips.iter().enumerate() {
        let ry = top + i as f32 * STRIP_H;
        let mid = ry + STRIP_H * 0.5;
        if i > 0 {
            draw_hline(pixmap, plot_x, CONTENT_R, ry.round() + 0.5, pal.grid, 1.0);
        }
        draw_hline(pixmap, plot_x, CONTENT_R, mid.round() + 0.5, pal.axis, 1.0);

        // Label: station · channel, Δ, peak amplitude with unit.
        let sw = cx.fonts.draw(
            pixmap,
            &s.station,
            CONTENT_X,
            mid - 3.0,
            Align::Left,
            &station,
        );
        cx.fonts.draw(
            pixmap,
            &format!("{}{}", words::SEP, s.channel),
            CONTENT_X + sw,
            mid - 3.0,
            Align::Left,
            &small,
        );
        cx.fonts.draw(
            pixmap,
            &format!(
                "{} {} {}",
                words::DELTA,
                distance_text(s.distance_km),
                words::KM
            ),
            plot_x - 12.0,
            mid - 3.0,
            Align::Right,
            &small,
        );
        let mut line2: Vec<String> = Vec::new();
        if let Some(peak) = s.peak_amplitude.filter(|p| p.is_finite() && *p > 0.0) {
            let unit = s.amplitude_unit.trim();
            line2.push(if unit.is_empty() {
                format!("{} {}", words::PEAK, significant(peak, 4))
            } else {
                format!("{} {} {unit}", words::PEAK, significant(peak, 4))
            });
        }
        if !uniform_band && let Some(band) = s.bandpass_hz {
            line2.push(band_text(band));
        }
        if !line2.is_empty() {
            cx.fonts.draw(
                pixmap,
                &cx.fonts
                    .fit_text(&line2.join(words::SEP), STRIP_LABEL_W - 12.0, &small),
                CONTENT_X,
                mid + 15.0,
                Align::Left,
                &small,
            );
        }

        // Trace.
        if s.samples.len() >= 2 && s.duration_s > 0.0 {
            let amp = STRIP_H * 0.42;
            let n = (s.samples.len() - 1) as f64;
            let mut pb = PathBuilder::new();
            for (k, &v) in s.samples.iter().enumerate() {
                let t = s.start_rel_s + s.duration_s * k as f64 / n;
                let px = to_x(t);
                let py = mid - v.clamp(-1.0, 1.0) * amp;
                if k == 0 {
                    pb.move_to(px, py);
                } else {
                    pb.line_to(px, py);
                }
            }
            if let Some(path) = pb.finish() {
                stroke_path(
                    pixmap,
                    &path,
                    pal.trace,
                    &Stroke {
                        width: 1.2,
                        line_join: LineJoin::Round,
                        ..Stroke::default()
                    },
                );
            }
        }

        // Phase marks: picked chips at the top, theoretical at the bottom.
        let mut top_boxes: Vec<[f32; 4]> = Vec::new();
        let mut bottom_boxes: Vec<[f32; 4]> = Vec::new();
        for (t, kind) in [
            (s.p_pred_rel_s, PhaseKind::TheoreticalP),
            (s.s_pred_rel_s, PhaseKind::TheoreticalS),
            (s.p_rel_s, PhaseKind::PickedP),
            (s.s_rel_s, PhaseKind::PickedS),
        ] {
            let Some(t) = t.filter(in_window) else {
                continue;
            };
            let st = phase_style(kind, pal);
            let px = to_x(t);
            draw_phase_line(pixmap, px, ry + 1.0, ry + STRIP_H - 1.0, &st);
            let w = chip_w(st.label);
            let cxp = if px + 2.0 + w > CONTENT_R {
                px - 2.0 - w
            } else {
                px + 2.0
            };
            let (boxes, mut cy) = if st.dashed {
                (&mut bottom_boxes, ry + STRIP_H - 2.0 - CHIP_H)
            } else {
                (&mut top_boxes, ry + 2.0)
            };
            while boxes
                .iter()
                .any(|b| rects_overlap(*b, [cxp, cy, cxp + w, cy + CHIP_H]))
            {
                cy += if st.dashed {
                    -CHIP_H - 1.0
                } else {
                    CHIP_H + 1.0
                };
            }
            boxes.push([cxp, cy, cxp + w, cy + CHIP_H]);
            draw_phase_chip(pixmap, cx, cxp, cy, &st);
        }
    }

    // Axis: line, ticks, labels, and its title under the station labels.
    draw_hline(pixmap, plot_x, CONTENT_R, plot_bottom + 0.5, pal.axis, 1.0);
    let tick_style = Style::new(AXIS_LABEL_PX, pal.muted);
    for tick in &axis {
        draw_vline(
            pixmap,
            tick.x.round() + 0.5,
            plot_bottom,
            plot_bottom + 5.0,
            pal.axis,
            1.0,
        );
        if tick.shown {
            cx.fonts.draw(
                pixmap,
                &tick.label,
                tick.x,
                plot_bottom + 20.0,
                Align::Center,
                &tick_style,
            );
        }
    }
    cx.fonts.draw(
        pixmap,
        words::TIME_AXIS,
        plot_x - 12.0,
        plot_bottom + 20.0,
        Align::Right,
        &Style::new(13.0, pal.muted),
    );
    plot_bottom + STRIP_AXIS_H
}

const CHIP_H: f32 = 15.0;

fn chip_style(pal: &Palette) -> Style {
    Style::new(11.0, pal.background).bold()
}

fn draw_phase_line(pixmap: &mut Pixmap, x: f32, y0: f32, y1: f32, st: &PhaseStyle) {
    let mut pb = PathBuilder::new();
    pb.move_to(x, y0);
    pb.line_to(x, y1);
    if let Some(path) = pb.finish() {
        stroke_path(
            pixmap,
            &path,
            st.color,
            &Stroke {
                width: 1.5,
                dash: if st.dashed {
                    StrokeDash::new(vec![4.0, 3.0], 0.0)
                } else {
                    None
                },
                ..Stroke::default()
            },
        );
    }
}

/// A phase letter chip filled with the phase colour, the letter in the
/// surface colour: its width.
fn draw_phase_chip(pixmap: &mut Pixmap, cx: &Ctx, x: f32, y: f32, st: &PhaseStyle) -> f32 {
    let text = chip_style(cx.pal);
    let w = cx.fonts.measure(st.label, &text) + 8.0;
    fill_rounded_rect(pixmap, x, y, w, CHIP_H, 3.0, st.color);
    cx.fonts.draw_mid(
        pixmap,
        st.label,
        x + w * 0.5,
        y + CHIP_H * 0.5,
        Align::Center,
        &text,
    );
    w
}

// =============================================================================
// Arrivals
// =============================================================================

/// A column of a table.
#[derive(Clone, Copy)]
struct Column {
    title: &'static str,
    /// Anchor as a fraction of the table's width.
    at: f32,
    align: Align,
}

/// The titles of `columns` over the rule that starts the body, for a table
/// `w` wide at `x`.
fn draw_table_head(pixmap: &mut Pixmap, cx: &Ctx, columns: &[Column], x: f32, w: f32, y: f32) {
    let st = Style::new(13.0, cx.pal.muted);
    let mid = y + TABLE_HEADER_H * 0.5;
    for c in columns {
        cx.fonts
            .draw_mid(pixmap, c.title, x + c.at * w, mid, c.align, &st);
    }
    let rule = y + TABLE_HEADER_H - 0.5;
    draw_hline(pixmap, x, x + w, rule, cx.pal.border, 1.0);
}

/// The columns: with the arrival time when the table is one wide group.
fn arrival_columns(with_time: bool) -> Vec<Column> {
    let col = |title, at, align| Column { title, at, align };
    if with_time {
        vec![
            col(words::COL_STATION, 0.01, Align::Left),
            col(words::COL_PHASE, 0.13, Align::Center),
            col(words::COL_TIME, 0.18, Align::Left),
            col(words::COL_DISTANCE, 0.47, Align::Right),
            col(words::COL_AZIMUTH, 0.59, Align::Right),
            col(words::COL_RESIDUAL, 0.75, Align::Right),
            col(words::COL_WEIGHT, 0.86, Align::Right),
        ]
    } else {
        vec![
            col(words::COL_STATION, 0.02, Align::Left),
            col(words::COL_PHASE, 0.215, Align::Center),
            col(words::COL_DISTANCE, 0.47, Align::Right),
            col(words::COL_AZIMUTH, 0.615, Align::Right),
            col(words::COL_RESIDUAL, 0.835, Align::Right),
            col(words::COL_WEIGHT, 0.99, Align::Right),
        ]
    }
}

/// The cells of one arrival, in [`arrival_columns`] order.
fn arrival_cells(a: &ArrivalRowInput, with_time: bool) -> Vec<String> {
    let mut out = vec![a.station.clone(), a.phase.clone()];
    if with_time {
        out.push(a.time_str.clone());
    }
    out.push(distance_text(a.distance_km));
    out.push(format!("{:.0}", a.azimuth_deg));
    out.push(
        a.residual_s
            .filter(|r| r.is_finite())
            .map_or_else(|| words::NONE.to_string(), |r| signed(r, 2)),
    );
    out.push(if a.used {
        fixed(a.weight, 2)
    } else {
        words::NOT_USED_SHORT.to_string()
    });
    out
}

/// The arrivals table from `y` to `bottom`: one wide group (with arrival
/// times) when every row fits, else two groups side by side.
fn draw_arrivals(pixmap: &mut Pixmap, cx: &Ctx, input: &LocationReportInput, y: f32, bottom: f32) {
    let pal = cx.pal;
    let rows = table_rows(bottom - y).max(1);
    let total = input.arrivals.len();
    let groups = if total <= rows { 1 } else { 2 };
    let capacity = rows * groups;
    let overflow = total > capacity;
    let shown = if overflow { capacity - 1 } else { total };

    let count = words::arrivals_count(shown, total, input.used_stations);
    draw_section_title(pixmap, cx, y, words::ARRIVALS, &count);
    cx.fonts.draw(
        pixmap,
        words::RESIDUAL_DEFINITION,
        CONTENT_R,
        y + 18.0,
        Align::Right,
        &Style::new(13.0, pal.muted),
    );

    let gap = 24.0;
    let group_w = (CONTENT_W - gap * (groups - 1) as f32) / groups as f32;
    let with_time = groups == 1;
    let columns = arrival_columns(with_time);
    let header_y = y + TABLE_TITLE_H;
    let body_y = header_y + TABLE_HEADER_H;
    let body = Style::new(14.0, pal.fg);
    let body_dim = Style::new(14.0, pal.muted);
    let res_col = columns
        .iter()
        .position(|c| c.title == words::COL_RESIDUAL)
        .unwrap_or(0);
    for g in 0..groups {
        let gx = CONTENT_X + g as f32 * (group_w + gap);
        draw_table_head(pixmap, cx, &columns, gx, group_w, header_y);
        let start = g * rows;
        let end = (start + rows).min(shown);
        for (r, a) in input.arrivals[start.min(shown)..end].iter().enumerate() {
            let ry = body_y + r as f32 * TABLE_ROW_H;
            let mid = ry + TABLE_ROW_H * 0.5;
            if r % 2 == 1 {
                let stripe = alpha(pal.background, 0.55);
                fill_rect(pixmap, gx, ry, group_w, TABLE_ROW_H, stripe);
            }
            let st = if a.used { &body } else { &body_dim };
            for (c, text) in columns.iter().zip(arrival_cells(a, with_time)) {
                cx.fonts
                    .draw_mid(pixmap, &text, gx + c.at * group_w, mid, c.align, st);
            }
            // The residual's class mark, as on the map.
            let mark = residual_mark(a.used, a.residual_s);
            let style = triangle_style(mark, pal);
            let r_px = style.radius * 0.55;
            let mx = gx + columns[res_col].at * group_w - 62.0;
            draw_triangle(
                pixmap,
                mx,
                mid + r_px * 0.12,
                &TriangleStyle {
                    radius: r_px,
                    ..style
                },
                pal,
            );
        }
        if overflow && g == groups - 1 {
            let ry = body_y + (shown - start) as f32 * TABLE_ROW_H;
            cx.fonts.draw_mid(
                pixmap,
                &words::more_rows(total - shown),
                gx + columns[0].at * group_w,
                ry + TABLE_ROW_H * 0.5,
                Align::Left,
                &body_dim,
            );
        }
    }
}

/// The footer's `QuakeNeko 1.2.3 · report`, without the version when there
/// is none.
fn brand_line(version: &str, report: &str) -> String {
    let brand = words::BRAND;
    let sep = words::SEP;
    if version.trim().is_empty() {
        format!("{brand}{sep}{report}")
    } else {
        format!("{brand} {version}{sep}{report}")
    }
}

fn draw_footer(pixmap: &mut Pixmap, cx: &Ctx, input: &LocationReportInput) {
    let pal = cx.pal;
    draw_hline(
        pixmap,
        CONTENT_X,
        CONTENT_R,
        FOOTER_RULE_Y + 0.5,
        pal.border,
        1.0,
    );
    let st = Style::new(13.0, pal.muted);
    let base = FOOTER_RULE_Y + 25.0;
    let left = brand_line(&input.app_version, words::REPORT);
    cx.fonts
        .draw(pixmap, &left, CONTENT_X, base, Align::Left, &st);
    cx.fonts.draw(
        pixmap,
        words::BASEMAP_CREDIT,
        CONTENT_R,
        base,
        Align::Right,
        &st,
    );
}

// =============================================================================
// Numbers and text helpers
// =============================================================================

/// The depth headline: `19.7`, or a held depth as held (`33`).
fn depth_value_text(input: &LocationReportInput) -> String {
    let text = format!("{:.1}", input.depth_km);
    match text.strip_suffix(".0") {
        Some(whole) if input.depth_fixed => whole.to_string(),
        _ => text,
    }
}

/// What the note under a depth says about where it came from: for a held
/// depth `區域歷史深度` (past seismicity), `手動固定` (the user) or
/// `固定深度` (the conventional depth, or held for no recorded reason);
/// `深度相位` for one from depth phases; `None` for a solved one.
pub(crate) fn depth_source_note(depth_fixed: bool, source: DepthSource) -> Option<&'static str> {
    if depth_fixed {
        return Some(match source {
            DepthSource::SeismicityPrior => words::DEPTH_PRIOR,
            DepthSource::User => words::DEPTH_USER,
            _ => words::DEPTH_FIXED,
        });
    }
    (source == DepthSource::DepthPhases).then_some(words::DEPTH_PHASES)
}

/// The note under the depth: the depth class and the ERZ (`淺層地震 · ±2.2
/// km`); for a held depth only where it came from (`區域歷史深度`,
/// `固定深度`, `手動固定`: neither class nor ERZ applies to it); for one from
/// depth phases `深度相位` in place of the class.
fn depth_note(input: &LocationReportInput) -> String {
    let lead = match depth_source_note(input.depth_fixed, input.depth_source) {
        Some(note) if input.depth_fixed => return note.to_string(),
        Some(note) => note,
        None => depth_class(input.depth_km),
    };
    match input.erz_km {
        Some(erz) if erz.is_finite() => {
            format!("{lead}{}±{erz:.1} {}", words::SEP, words::KM)
        }
        _ => lead.to_string(),
    }
}

/// The ERZ cell: `2.15 km`, `固定` for a held depth, `—` when unknown.
fn erz_text(input: &LocationReportInput) -> String {
    if input.depth_fixed {
        return words::FIXED.to_string();
    }
    input.erz_km.filter(|v| v.is_finite()).map_or_else(
        || words::NONE.into(),
        |v| format!("{} {}", fixed(v, 2), words::KM),
    )
}

fn depth_class(depth_km: f64) -> &'static str {
    if depth_km < 30.0 {
        words::DEPTH_VERY_SHALLOW
    } else if depth_km < 70.0 {
        words::DEPTH_SHALLOW
    } else if depth_km < 300.0 {
        words::DEPTH_INTERMEDIATE
    } else {
        words::DEPTH_DEEP
    }
}

fn format_lat(lat: f64) -> String {
    let hemi = if lat >= 0.0 { 'N' } else { 'S' };
    format!("{:.4}°{hemi}", lat.abs())
}

fn format_lon(lon: f64) -> String {
    let hemi = if lon >= 0.0 { 'E' } else { 'W' };
    format!("{:.4}°{hemi}", lon.abs())
}

/// `v` with `decimals` decimals, `—` when not finite.
fn fixed(v: f64, decimals: usize) -> String {
    if v.is_finite() {
        format!("{v:.decimals$}")
    } else {
        words::NONE.to_string()
    }
}

/// `+0.32`, `−0.18` (a true minus, as wide as the plus and the digits), and
/// `+0.00` for anything that rounds to zero.
fn signed(v: f64, decimals: usize) -> String {
    let text = format!("{:.*}", decimals, v.abs());
    if v < 0.0 && text.chars().any(|c| c.is_ascii_digit() && c != '0') {
        format!("−{text}")
    } else {
        format!("+{text}")
    }
}

/// `25`, `2.5`: a round number without trailing zeros.
fn trim_number(v: f64) -> String {
    let text = format!("{v:.2}");
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// A distance in km: one decimal under 100 km, whole above (CHARTS.md §4).
fn distance_text(km: f64) -> String {
    if !km.is_finite() {
        words::NONE.to_string()
    } else if km.abs() < 100.0 {
        format!("{km:.1}")
    } else {
        format!("{km:.0}")
    }
}

fn rects_overlap(a: [f32; 4], b: [f32; 4]) -> bool {
    a[0] < b[2] && a[2] > b[0] && a[1] < b[3] && a[3] > b[1]
}

fn haversine_km(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let dlat = (lat2 - lat1).to_radians();
    let dlon = (lon2 - lon1).to_radians();
    let a = (dlat * 0.5).sin().powi(2)
        + lat1.to_radians().cos() * lat2.to_radians().cos() * (dlon * 0.5).sin().powi(2);
    2.0 * EARTH_RADIUS_KM * a.sqrt().min(1.0).asin()
}

// =============================================================================
// Drawing primitives
// =============================================================================

fn paint(color: Color) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color(color);
    p.anti_alias = true;
    p
}

pub(crate) fn fill_path(pixmap: &mut Pixmap, path: &Path, color: Color) {
    let (paint, at) = (paint(color), Transform::identity());
    pixmap.fill_path(path, &paint, FillRule::Winding, at, None);
}

pub(crate) fn stroke_path(pixmap: &mut Pixmap, path: &Path, color: Color, stroke: &Stroke) {
    pixmap.stroke_path(path, &paint(color), stroke, Transform::identity(), None);
}

fn fill_rect(pixmap: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, color: Color) {
    if let Some(rect) = Rect::from_xywh(x, y, w, h) {
        let mut p = paint(color);
        p.anti_alias = false;
        pixmap.fill_rect(rect, &p, Transform::identity(), None);
    }
}

fn stroke_rect(pixmap: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, color: Color, width: f32) {
    if let Some(rect) = Rect::from_xywh(x, y, w, h) {
        stroke_path(
            pixmap,
            &PathBuilder::from_rect(rect),
            color,
            &Stroke {
                width,
                ..Stroke::default()
            },
        );
    }
}

fn draw_line(pixmap: &mut Pixmap, x0: f32, y0: f32, x1: f32, y1: f32, color: Color, width: f32) {
    let mut pb = PathBuilder::new();
    pb.move_to(x0, y0);
    pb.line_to(x1, y1);
    if let Some(path) = pb.finish() {
        stroke_path(
            pixmap,
            &path,
            color,
            &Stroke {
                width,
                ..Stroke::default()
            },
        );
    }
}

fn draw_hline(pixmap: &mut Pixmap, x0: f32, x1: f32, y: f32, color: Color, width: f32) {
    draw_line(pixmap, x0, y, x1, y, color, width);
}

fn draw_vline(pixmap: &mut Pixmap, x: f32, y0: f32, y1: f32, color: Color, width: f32) {
    draw_line(pixmap, x, y0, x, y1, color, width);
}

fn rounded_rect_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<Path> {
    let r = r.min(w * 0.5).min(h * 0.5).max(0.0);
    if r <= 0.01 {
        return Rect::from_xywh(x, y, w, h).map(PathBuilder::from_rect);
    }
    let k = r * 0.552_284_8;
    let x1 = x + w;
    let y1 = y + h;
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x1 - r, y);
    pb.cubic_to(x1 - r + k, y, x1, y + r - k, x1, y + r);
    pb.line_to(x1, y1 - r);
    pb.cubic_to(x1, y1 - r + k, x1 - r + k, y1, x1 - r, y1);
    pb.line_to(x + r, y1);
    pb.cubic_to(x + r - k, y1, x, y1 - r + k, x, y1 - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    pb.close();
    pb.finish()
}

fn fill_rounded_rect(pixmap: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, color: Color) {
    if let Some(path) = rounded_rect_path(x, y, w, h, r) {
        fill_path(pixmap, &path, color);
    }
}

#[allow(clippy::too_many_arguments)]
fn stroke_rounded_rect(
    pixmap: &mut Pixmap,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    color: Color,
    width: f32,
) {
    if let Some(path) = rounded_rect_path(x, y, w, h, r) {
        stroke_path(
            pixmap,
            &path,
            color,
            &Stroke {
                width,
                ..Stroke::default()
            },
        );
    }
}

// =============================================================================
// Vector Neko Logo (1:1 with apps/desktop/src/components/NekoLogo.tsx)
// =============================================================================

fn draw_neko_logo(pixmap: &mut Pixmap, x: f32, y: f32, size: f32, fg: Color, accent: Color) {
    let s = size / 32.0;
    let at = Transform::from_scale(s, s).post_translate(x, y);
    let fill = |pixmap: &mut Pixmap, path: Option<Path>, color: Color| {
        if let Some(path) = path {
            pixmap.fill_path(&path, &paint(color), FillRule::Winding, at, None);
        }
    };
    let stroke = |pixmap: &mut Pixmap, path: Option<Path>, color: Color, width: f32| {
        let line = Stroke {
            width,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        if let Some(path) = path {
            pixmap.stroke_path(&path, &paint(color), &line, at, None);
        }
    };

    // Cat head silhouette
    let mut pb = PathBuilder::new();
    pb.move_to(5.5, 14.2);
    pb.line_to(5.5, 6.2);
    pb.cubic_to(5.5, 5.3, 6.5, 4.8, 7.2, 5.4);
    pb.line_to(12.1, 9.4);
    pb.cubic_to(13.3, 9.0, 14.6, 8.8, 16.0, 8.8);
    pb.cubic_to(17.4, 8.8, 18.7, 9.0, 19.9, 9.4);
    pb.line_to(24.8, 5.4);
    pb.cubic_to(25.5, 4.8, 26.5, 5.3, 26.5, 6.2);
    pb.line_to(26.5, 14.2);
    pb.cubic_to(27.5, 15.8, 28.0, 17.5, 28.0, 19.3);
    pb.cubic_to(28.0, 24.4, 22.8, 27.8, 16.0, 27.8);
    pb.cubic_to(9.2, 27.8, 4.0, 24.4, 4.0, 19.3);
    pb.cubic_to(4.0, 17.5, 4.5, 15.8, 5.5, 14.2);
    pb.close();
    let head = pb.finish();
    fill(pixmap, head.clone(), alpha(fg, 32.0 / 255.0));
    stroke(pixmap, head, fg, 1.85);

    // Inner ears + seismic pulse across lower face
    let mut ears = PathBuilder::new();
    ears.move_to(7.8, 11.4);
    ears.line_to(7.8, 8.5);
    ears.line_to(10.4, 10.6);
    ears.move_to(24.2, 11.4);
    ears.line_to(24.2, 8.5);
    ears.line_to(21.6, 10.6);
    stroke(pixmap, ears.finish(), accent, 1.5);

    // Eyes
    for ex in [11.8_f32, 20.2_f32] {
        fill(pixmap, PathBuilder::from_circle(ex, 15.8, 1.45), fg);
    }

    // Nose
    let mut nose = PathBuilder::new();
    nose.move_to(14.9, 18.2);
    nose.line_to(17.1, 18.2);
    nose.line_to(16.0, 19.5);
    nose.close();
    fill(pixmap, nose.finish(), accent);

    // Seismic pulse
    let mut pulse = PathBuilder::new();
    for (i, &(px, py)) in [
        (5.6, 22.2),
        (10.8, 22.2),
        (12.5, 20.1),
        (14.4, 24.6),
        (16.3, 19.4),
        (18.1, 24.1),
        (19.6, 21.4),
        (21.0, 22.2),
        (26.4, 22.2),
    ]
    .iter()
    .enumerate()
    {
        if i == 0 {
            pulse.move_to(px, py);
        } else {
            pulse.line_to(px, py);
        }
    }
    stroke(pixmap, pulse.finish(), accent, 1.75);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn repo_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    fn test_fonts() -> Fonts {
        let dir = repo_root().join("assets/fonts");
        let read = |name: &str| {
            std::fs::read(dir.join(name)).unwrap_or_else(|e| panic!("read {name}: {e}"))
        };
        Fonts::with_weights(
            vec![read("NotoSansCJKtc-Regular-subset.otf")],
            vec![
                read("mplus-2p-bold.ttf"),
                read("NotoSansTC-Black-subset.ttf"),
            ],
        )
        .expect("parse bundled fonts")
    }

    /// The same regular face with only the first bold face: no
    /// NotoSansTC-Black, so characters only that face carries are missing
    /// from the bold chain's own faces.
    fn test_fonts_mplus_only() -> Fonts {
        let dir = repo_root().join("assets/fonts");
        let read = |name: &str| {
            std::fs::read(dir.join(name)).unwrap_or_else(|e| panic!("read {name}: {e}"))
        };
        Fonts::with_weights(
            vec![read("NotoSansCJKtc-Regular-subset.otf")],
            vec![read("mplus-2p-bold.ttf")],
        )
        .expect("parse bundled fonts")
    }

    fn synth_wave(start: f64, dur: f64, p_rel: f64, s_rel: f64) -> Vec<f32> {
        let n = 720usize;
        (0..n)
            .map(|i| {
                let t = start + dur * (i as f64 / (n - 1) as f64);
                let mut v = ((t * 17.0).sin() * 0.03) as f32;
                if t >= p_rel {
                    let dt = t - p_rel;
                    v += ((-(dt * 0.25)).exp() * (dt * 19.0).sin() * 0.42) as f32;
                }
                if t >= s_rel {
                    let dt = t - s_rel;
                    v += ((-(dt * 0.14)).exp() * (dt * 11.5).sin() * 0.92) as f32;
                }
                v.clamp(-1.0, 1.0)
            })
            .collect()
    }

    /// `(code, lat, lon, Δ km, azimuth °, P residual, S residual)`: CWASN
    /// stations around a Hualien event at 23.8557°N 121.5667°E, 19.7 km
    /// (positions from `assets/stations/GDMSstations.csv`).
    #[allow(clippy::type_complexity)]
    const SAMPLE_STATIONS: &[(&str, f64, f64, f64, f64, Option<f64>, Option<f64>)] = &[
        (
            "ENLB",
            23.9036,
            121.6017,
            6.4,
            34.0,
            Some(0.04),
            Some(-0.09),
        ),
        (
            "SHUL",
            23.7875,
            121.5627,
            7.6,
            183.0,
            Some(-0.06),
            Some(0.11),
        ),
        (
            "ESL",
            23.8120,
            121.4416,
            13.6,
            249.0,
            Some(0.12),
            Some(0.21),
        ),
        (
            "HWA",
            23.9750,
            121.6135,
            14.1,
            20.0,
            Some(-0.03),
            Some(-0.14),
        ),
        ("ETM", 23.9659, 121.4928, 14.4, 329.0, Some(0.09), None),
        (
            "EGC",
            23.7078,
            121.5476,
            16.6,
            187.0,
            Some(-0.18),
            Some(-0.31),
        ),
        (
            "EGFH",
            23.6689,
            121.4275,
            25.1,
            214.0,
            Some(0.22),
            Some(0.38),
        ),
        (
            "ETLH",
            24.2068,
            121.4817,
            40.0,
            348.0,
            Some(-0.11),
            Some(0.17),
        ),
        (
            "EHYH",
            23.4940,
            121.3451,
            46.1,
            209.0,
            Some(0.27),
            Some(0.44),
        ),
        (
            "EHP",
            24.3090,
            121.7494,
            53.7,
            20.0,
            Some(0.05),
            Some(-0.23),
        ),
        (
            "ECB",
            23.3163,
            121.4512,
            61.1,
            191.0,
            Some(-0.36),
            Some(-0.71),
        ),
        ("EYUL", 23.3472, 121.3191, 61.9, 204.0, Some(0.19), None),
        (
            "WPL",
            24.0124,
            120.9573,
            64.3,
            286.0,
            Some(0.31),
            Some(0.58),
        ),
        (
            "SML",
            23.8813,
            120.9082,
            67.0,
            273.0,
            Some(0.14),
            Some(0.26),
        ),
        (
            "NNS",
            24.4374,
            121.3813,
            67.4,
            344.0,
            Some(-0.21),
            Some(0.12),
        ),
    ];

    /// `hh:mm:ss.cc` of `rel` seconds after 17:39:06.87.
    fn clock(rel: f64) -> String {
        let cs = ((17.0 * 3600.0 + 39.0 * 60.0 + 6.87 + rel) * 100.0).round() as i64;
        format!(
            "{:02}:{:02}:{:02}.{:02}",
            cs / 360_000,
            cs / 6_000 % 60,
            cs / 100 % 60,
            cs % 100
        )
    }

    /// P and S travel times at `dist_km` for a 19.7 km focus.
    fn travel(dist_km: f64) -> (f64, f64) {
        let r = dist_km.hypot(19.7);
        (r / 5.9, r / 3.45)
    }

    fn cmt() -> CmtInput {
        // Pure double-couple moment tensor in North-East-Down `[mnn, mee, mdd, mne, mnd, med]`
        // from NP1 (205° / 42° / 76°) via Aki & Richards (4.24).
        let (s, d, r) = (
            205.0_f64.to_radians(),
            42.0_f64.to_radians(),
            76.0_f64.to_radians(),
        );
        let mnn =
            -(d.sin() * r.cos() * (2.0 * s).sin() + (2.0 * d).sin() * r.sin() * s.sin().powi(2));
        let mee = d.sin() * r.cos() * (2.0 * s).sin() - (2.0 * d).sin() * r.sin() * s.cos().powi(2);
        let mdd = (2.0 * d).sin() * r.sin();
        let mne =
            d.sin() * r.cos() * (2.0 * s).cos() + 0.5 * (2.0 * d).sin() * r.sin() * (2.0 * s).sin();
        let mnd = -(d.cos() * r.cos() * s.cos() + (2.0 * d).cos() * r.sin() * s.sin());
        let med = -(d.cos() * r.cos() * s.sin() - (2.0 * d).cos() * r.sin() * s.cos());
        CmtInput {
            mw: 5.1,
            variance_reduction: 78.4,
            double_couple: 86.2,
            depth_km: 18.0,
            stations: 5,
            moment_tensor: [mnn, mee, mdd, mne, mnd, med],
            np1: FocalPlaneInput {
                strike_deg: 205.0,
                dip_deg: 42.0,
                rake_deg: 76.0,
            },
            np2: FocalPlaneInput {
                strike_deg: 43.0,
                dip_deg: 49.0,
                rake_deg: 102.0,
            },
        }
    }

    fn mag(label: &str, value: f64, preferred: bool) -> MagnitudeInput {
        MagnitudeInput {
            label: label.into(),
            value,
            uncertainty: None,
            stations: Some(6),
            preferred,
            lower_bound: false,
            inaccurate: false,
        }
    }

    /// A realistic Hualien event: 15 CWASN stations with P and S, one
    /// station whose residuals are unknown, one rejected arrival, four
    /// strips with picked and theoretical phases, six magnitudes and a CMT.
    fn sample_report() -> LocationReportInput {
        let mut stations = Vec::new();
        let mut arrivals = Vec::new();
        for &(code, lat, lon, dist, az, p_res, s_res) in SAMPLE_STATIONS {
            let (tp, ts) = travel(dist);
            for (phase, tt, res) in [("P", tp, p_res), ("S", ts, s_res)] {
                if phase == "S" && res.is_none() {
                    continue;
                }
                arrivals.push(ArrivalRowInput {
                    station: code.into(),
                    phase: phase.into(),
                    time_str: clock(tt + res.unwrap_or(0.0)),
                    distance_km: dist,
                    azimuth_deg: az,
                    residual_s: res,
                    weight: (1.0 - res.unwrap_or(0.0).abs()).clamp(0.2, 1.0),
                    used: true,
                });
            }
            let worst = [p_res, s_res]
                .into_iter()
                .flatten()
                .max_by(|a, b| a.abs().total_cmp(&b.abs()));
            stations.push(StationPinInput {
                code: code.into(),
                lat,
                lon,
                used: true,
                residual_s: worst,
            });
        }
        // Used, but with no finite residual.
        stations.push(StationPinInput {
            code: "ENA".into(),
            lat: 24.4259,
            lon: 121.7490,
            used: true,
            residual_s: None,
        });
        arrivals.push(ArrivalRowInput {
            station: "ENA".into(),
            phase: "P".into(),
            time_str: clock(travel(66.0).0),
            distance_km: 66.0,
            azimuth_deg: 16.0,
            residual_s: None,
            weight: 0.5,
            used: true,
        });
        // A rejected arrival.
        stations.push(StationPinInput {
            code: "EAH".into(),
            lat: 24.3294,
            lon: 121.7393,
            used: false,
            residual_s: None,
        });
        arrivals.push(ArrivalRowInput {
            station: "EAH".into(),
            phase: "P".into(),
            time_str: clock(travel(55.5).0 + 2.4),
            distance_km: 55.5,
            azimuth_deg: 18.0,
            residual_s: Some(2.4),
            weight: 0.0,
            used: false,
        });
        // Inventory stations without arrivals.
        for (code, lat, lon) in [
            ("TWGB", 22.82, 121.08),
            ("KMNB", 24.46, 118.39),
            ("TATO", 24.97, 121.50),
            ("ELD", 23.18, 121.03),
        ] {
            stations.push(StationPinInput {
                code: code.into(),
                lat,
                lon,
                used: false,
                residual_s: None,
            });
        }
        arrivals.sort_by(|a, b| a.distance_km.total_cmp(&b.distance_km));

        let waveforms = SAMPLE_STATIONS[..4]
            .iter()
            .zip([182_340.0, 95_210.0, 40_455.0, 63_120.0])
            .map(|(&(code, _, _, dist, _, p_res, s_res), peak)| {
                let (tp, ts) = travel(dist);
                let p = tp + p_res.unwrap_or(0.0);
                let s = ts + s_res.unwrap_or(0.0);
                WaveformStripInput {
                    station: code.into(),
                    channel: "HHZ".into(),
                    distance_km: dist,
                    start_rel_s: -6.0,
                    duration_s: 50.0,
                    samples: synth_wave(-6.0, 50.0, p, s),
                    p_rel_s: Some(p),
                    s_rel_s: Some(s),
                    p_pred_rel_s: Some(tp),
                    s_pred_rel_s: Some(ts),
                    peak_amplitude: Some(peak),
                    amplitude_unit: "counts".into(),
                    bandpass_hz: Some([1.0, 10.0]),
                }
            })
            .collect();

        LocationReportInput {
            source_label: "自動定位".into(),
            revision_label: Some("更正報 #2".into()),
            stamp: None,
            place_override: None,
            origin_time_str: "2026-12-13 17:39:06.87 (UTC+8)".into(),
            lat: 23.8557,
            lon: 121.5667,
            depth_km: 19.7,
            depth_fixed: false,
            depth_source: DepthSource::Free,
            rms_s: 0.18,
            erh_km: Some(1.42),
            erz_km: Some(2.15),
            gap_deg: 78.0,
            dmin_km: 6.4,
            p_phases: 16,
            s_phases: 13,
            used_stations: 16,
            quality: "A".into(),
            quality_fit: "A".into(),
            quality_geometry: "B".into(),
            model_name: "TW-PS-H14 3-D".into(),
            model_scope: "regional".into(),
            preferred_mag_label: Some("ML".into()),
            preferred_mag_value: Some(5.2),
            preferred_mag_err: Some(0.16),
            preferred_mag_stations: Some(14),
            preferred_mag_lower_bound: false,
            preferred_mag_inaccurate: false,
            magnitudes: vec![
                mag("ML", 5.2, true),
                mag("ML*", 5.1, false),
                mag("Mw", 5.0, false),
                mag("Mw*", 5.1, false),
                mag("Mpd", 5.3, false),
                mag("Md", 4.9, false),
            ],
            cmt: Some(cmt()),
            stations,
            arrivals,
            waveforms,
            app_version: "26w51b".into(),
        }
    }

    fn is_png_1920x1080(png: &[u8]) -> bool {
        png.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10])
            && u32::from_be_bytes([png[16], png[17], png[18], png[19]]) == WIDTH
            && u32::from_be_bytes([png[20], png[21], png[22], png[23]]) == HEIGHT
    }

    /// The note `draw_hero` draws under the headline magnitude.
    fn headline_note(r: &LocationReportInput) -> String {
        magnitude_note(
            r.preferred_mag_value.is_some(),
            r.preferred_mag_lower_bound,
            r.preferred_mag_inaccurate,
            r.preferred_mag_err,
            r.preferred_mag_stations,
        )
    }

    /// A lower bound reads `≥6.6`, a value `6.6`; both render.
    #[test]
    fn lower_bounds_are_drawn_with_a_sign() {
        assert_eq!(magnitude_text(6.58, true, false), "≥6.6");
        assert_eq!(magnitude_text(6.58, false, false), "6.6");
        let mut report = sample_report();
        report.preferred_mag_label = Some("Mw".into());
        report.preferred_mag_value = Some(6.58);
        report.preferred_mag_lower_bound = true;
        report.magnitudes[2].lower_bound = true;
        assert_eq!(headline_note(&report), "飽和下限 · ±0.16 · 14 站");
        let png = render_location_report(&report, Theme::Dark, &test_fonts()).expect("render");
        assert!(is_png_1920x1080(&png));
    }

    /// A value that may be inaccurate reads `6.6*` (`≥6.6*` when a lower
    /// bound too); the headline's note says why the mark is there, and the
    /// other magnitudes' line ends with the footnote, so the image changes.
    #[test]
    fn inaccurate_values_are_drawn_with_a_mark() {
        assert_eq!(magnitude_text(6.82, false, true), "6.8*");
        assert_eq!(magnitude_text(6.3, true, true), "≥6.3*");
        let fonts = test_fonts();
        let plain = sample_report();
        let before = render_location_report(&plain, Theme::Dark, &fonts).expect("render");
        let mut report = sample_report();
        report.preferred_mag_inaccurate = true;
        assert_eq!(headline_note(&report), "*可能不準確 · ±0.16 · 14 站");
        let headline = render_location_report(&report, Theme::Dark, &fonts).expect("render");
        assert!(is_png_1920x1080(&headline));
        assert_ne!(headline, before);
        report.preferred_mag_lower_bound = true;
        assert_eq!(
            headline_note(&report),
            "飽和下限 · *可能不準確 · ±0.16 · 14 站"
        );
        let mut other = sample_report();
        other.magnitudes[2].inaccurate = true;
        let row = render_location_report(&other, Theme::Dark, &fonts).expect("render");
        assert!(is_png_1920x1080(&row));
        assert_ne!(row, before);
    }

    /// A held depth reads as held and fixed, without a depth error.
    #[test]
    fn a_held_depth_is_drawn_fixed_without_an_erz() {
        let mut report = sample_report();
        assert_eq!(depth_value_text(&report), "19.7");
        assert_eq!(depth_note(&report), "極淺層地震 · ±2.1 km");
        assert_eq!(erz_text(&report), "2.15 km");
        report.erz_km = None;
        assert_eq!(depth_note(&report), "極淺層地震");
        assert_eq!(erz_text(&report), "—");
        report.depth_km = 33.0;
        report.depth_fixed = true;
        report.depth_source = DepthSource::Conventional;
        report.erz_km = Some(0.0);
        assert_eq!(depth_value_text(&report), "33");
        assert_eq!(depth_note(&report), "固定深度");
        assert_eq!(erz_text(&report), "固定");
        report.depth_km = 7.5;
        assert_eq!(depth_value_text(&report), "7.5");
        let png = render_location_report(&report, Theme::Light, &test_fonts()).expect("render");
        assert!(is_png_1920x1080(&png));
        // Held for each reason, the note says which; the ERZ stays `固定`.
        for (source, note) in [
            (DepthSource::SeismicityPrior, "區域歷史深度"),
            (DepthSource::User, "手動固定"),
            (DepthSource::Free, "固定深度"),
        ] {
            report.depth_source = source;
            assert_eq!(depth_note(&report), note, "{source}");
            assert_eq!(erz_text(&report), "固定", "{source}");
        }
        report.depth_source = DepthSource::SeismicityPrior;
        report.depth_km = 48.6;
        assert_eq!(depth_value_text(&report), "48.6");
        let png = render_location_report(&report, Theme::Dark, &test_fonts()).expect("render");
        assert!(is_png_1920x1080(&png));
    }

    /// A depth from depth phases is solved: its note names them in place of
    /// the class, with the ERZ.
    #[test]
    fn a_depth_from_depth_phases_says_so() {
        let mut report = sample_report();
        report.depth_source = DepthSource::DepthPhases;
        report.depth_km = 35.0;
        assert_eq!(depth_value_text(&report), "35.0");
        assert_eq!(depth_note(&report), "深度相位 · ±2.1 km");
        assert_eq!(erz_text(&report), "2.15 km");
        report.erz_km = None;
        assert_eq!(depth_note(&report), "深度相位");
        assert_eq!(depth_source_note(false, DepthSource::Free), None);
        assert_eq!(depth_source_note(false, DepthSource::Conventional), None);
        let png = render_location_report(&report, Theme::Light, &test_fonts()).expect("render");
        assert!(is_png_1920x1080(&png));
    }

    #[test]
    fn renders_valid_1920x1080_dark_and_light_pngs() {
        let fonts = test_fonts();
        let mut report = sample_report();
        for theme in [Theme::Dark, Theme::Light] {
            let png = render_location_report(&report, theme, &fonts).expect("render png");
            assert!(is_png_1920x1080(&png));
        }
        // Strips with no time span draw no waveform block.
        let mut flat = report.clone();
        for w in &mut flat.waveforms {
            w.duration_s = 0.0;
        }
        let png = render_location_report(&flat, Theme::Light, &fonts).expect("render png");
        assert!(is_png_1920x1080(&png));
        // And with nothing optional: no CMT, waveforms, arrivals or magnitudes.
        report.cmt = None;
        report.waveforms.clear();
        report.arrivals.clear();
        report.magnitudes.clear();
        report.preferred_mag_value = None;
        report.erh_km = None;
        report.stations.clear();
        let png = render_location_report(&report, Theme::Dark, &fonts).expect("render png");
        assert!(is_png_1920x1080(&png));
    }

    /// Light and dark PNGs of the sample event, written to
    /// `QN_REPORT_DUMP_DIR` (or the temporary directory) for a look.
    #[test]
    fn writes_light_and_dark_pngs_of_a_realistic_event() {
        let fonts = test_fonts();
        let report = sample_report();
        let dir = std::env::var_os("QN_REPORT_DUMP_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("qn-report"));
        std::fs::create_dir_all(&dir).expect("create the dump directory");
        for (theme, name) in [(Theme::Light, "light.png"), (Theme::Dark, "dark.png")] {
            let png = render_location_report(&report, theme, &fonts).expect("render png");
            assert!(is_png_1920x1080(&png));
            std::fs::write(dir.join(name), &png).expect("write the PNG");
        }
    }

    /// The sample event as an automatic event's report: its badge and state.
    fn stamped(label: &str, stamp: Option<ReportStamp>) -> LocationReportInput {
        LocationReportInput {
            revision_label: Some(label.into()),
            stamp,
            ..sample_report()
        }
    }

    /// The pixels of `png`, which must be the report's size.
    fn decode(png: &[u8]) -> Pixmap {
        let pixmap = Pixmap::decode_png(png).expect("the PNG decodes");
        assert_eq!((pixmap.width(), pixmap.height()), (WIDTH, HEIGHT));
        pixmap
    }

    /// Whether `a` and `b` differ anywhere in `x0..x1 × y0..y1`.
    fn region_differs(a: &Pixmap, b: &Pixmap, [x0, y0, x1, y1]: [u32; 4]) -> bool {
        (y0..y1).any(|y| (x0..x1).any(|x| a.pixel(x, y) != b.pixel(x, y)))
    }

    /// Whether `p` has a pixel of exactly `color` in `x0..x1 × y0..y1`.
    fn region_holds(p: &Pixmap, color: Color, [x0, y0, x1, y1]: [u32; 4]) -> bool {
        let want = color.premultiply().to_color_u8();
        (y0..y1).any(|y| (x0..x1).any(|x| p.pixel(x, y) == Some(want)))
    }

    /// The mean HSV saturation of `p`'s pixels outside `x0..x1 × y0..y1`.
    fn mean_saturation_outside(p: &Pixmap, [x0, y0, x1, y1]: [u32; 4]) -> f64 {
        let mut sum = 0.0;
        let mut n = 0usize;
        for y in 0..p.height() {
            for x in (0..p.width()).filter(|&x| !((x0..x1).contains(&x) && (y0..y1).contains(&y))) {
                let c = p.pixel(x, y).expect("in the image").demultiply();
                let max = c.red().max(c.green()).max(c.blue());
                let min = c.red().min(c.green()).min(c.blue());
                if max > 0 {
                    sum += f64::from(max - min) / f64::from(max);
                }
                n += 1;
            }
        }
        sum / n as f64
    }

    /// The stamp's middle: a box round the image's centre.
    const STAMP_BOX: [u32; 4] = [760, 470, 1160, 610];
    /// A box holding the whole tilted stamp (about `597..1325 × 345..735`).
    const STAMP_BOUNDS: [u32; 4] = [560, 320, 1360, 760];

    /// Every report state renders a PNG of the desk report's size.
    #[test]
    fn every_report_state_renders_at_the_desk_report_s_size() {
        let fonts = test_fonts();
        let desk =
            decode(&render_location_report(&sample_report(), Theme::Dark, &fonts).expect("render"));
        for (label, stamp) in [
            ("第 1 報", None),
            ("第 2 報", None),
            ("最終報", Some(ReportStamp::Final)),
            ("已撤銷", Some(ReportStamp::Withdrawn)),
        ] {
            for theme in [Theme::Dark, Theme::Light] {
                let png =
                    render_location_report(&stamped(label, stamp), theme, &fonts).expect("render");
                let state = decode(&png);
                assert_eq!(
                    (state.width(), state.height()),
                    (desk.width(), desk.height()),
                    "{label} {theme:?}"
                );
            }
        }
    }

    /// A withdrawn report differs from the unstamped one where the stamp
    /// is, holds the alert red there, and is greyer overall: everywhere but
    /// the red stamp itself in either theme, and in the dark theme with the
    /// stamp too (the light theme's surfaces are near-neutral already, so
    /// there the stamp's red outweighs what the veil takes away).
    #[test]
    fn a_withdrawn_report_is_veiled_and_stamped() {
        let fonts = test_fonts();
        for theme in [Theme::Dark, Theme::Light] {
            let render = |stamp| {
                decode(
                    &render_location_report(&stamped("已撤銷", stamp), theme, &fonts)
                        .expect("render"),
                )
            };
            let plain = render(None);
            let withdrawn = render(Some(ReportStamp::Withdrawn));
            assert!(region_differs(&plain, &withdrawn, STAMP_BOX), "{theme:?}");
            let pal = Palette::new(theme);
            assert!(region_holds(&withdrawn, pal.danger, STAMP_BOX), "{theme:?}");
            assert!(!region_holds(&plain, pal.danger, STAMP_BOX), "{theme:?}");
            let saturation = |p: &Pixmap, out: [u32; 4]| mean_saturation_outside(p, out);
            let (before, after) = (
                saturation(&plain, STAMP_BOUNDS),
                saturation(&withdrawn, STAMP_BOUNDS),
            );
            assert!(after < before * 0.8, "{theme:?}: {before} → {after}");
            if theme == Theme::Dark {
                let whole = [0, 0, 0, 0];
                let (before, after) = (saturation(&plain, whole), saturation(&withdrawn, whole));
                assert!(after < before * 0.8, "whole image: {before} → {after}");
            }
        }
    }

    /// The epicentre is `--accent`, greyed only on a withdrawn report.
    #[test]
    fn a_withdrawn_report_greys_the_epicentre() {
        let pal = Palette::new(Theme::Dark);
        assert_eq!(epicentre_ink(&pal, None), pal.accent);
        assert_eq!(epicentre_ink(&pal, Some(ReportStamp::Final)), pal.accent);
        assert_eq!(epicentre_ink(&pal, Some(ReportStamp::Withdrawn)), pal.muted);
    }

    /// A final report's badge is filled in `--accent`: it differs from an
    /// update's badge and from the same text unstamped, and nothing else
    /// in the image changes.
    #[test]
    fn a_final_report_s_badge_is_filled_in_the_accent() {
        let fonts = test_fonts();
        let theme = Theme::Dark;
        let pal = Palette::new(theme);
        let render = |label: &str, stamp| {
            decode(&render_location_report(&stamped(label, stamp), theme, &fonts).expect("render"))
        };
        let update = render("第 2 報", None);
        let plain = render("最終報", None);
        let last = render("最終報", Some(ReportStamp::Final));
        // The revision badge follows the source badge (`draw_header`).
        let source_w = fonts.measure("自動定位", &Style::new(14.0, pal.fg)) + 22.0;
        let x = (CONTENT_X + source_w + 8.0).ceil() as u32;
        let badge = [x, 22, x + 140, 50];
        assert!(region_differs(&update, &last, badge));
        assert!(region_differs(&plain, &last, badge));
        assert!(!region_differs(&plain, &last, [0, 60, WIDTH, HEIGHT]));
        let inside = |p: &Pixmap| p.pixel(x + 3, 36).expect("in the image");
        assert_eq!(inside(&last), pal.accent.premultiply().to_color_u8());
        assert_eq!(inside(&plain), pal.raised.premultiply().to_color_u8());
    }

    /// PNGs of the sample event as an automatic event's reports (first,
    /// second, final, withdrawn), written to `QN_REPORT_DUMP_DIR` (or the
    /// temporary directory) for a look.
    #[test]
    fn writes_pngs_of_each_report_state() {
        let fonts = test_fonts();
        let dir = std::env::var_os("QN_REPORT_DUMP_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("qn-report"));
        std::fs::create_dir_all(&dir).expect("create the dump directory");
        for (label, stamp, theme, name) in [
            ("第 1 報", None, Theme::Dark, "auto_1_dark.png"),
            ("第 2 報", None, Theme::Dark, "auto_2_dark.png"),
            (
                "最終報",
                Some(ReportStamp::Final),
                Theme::Dark,
                "auto_final_dark.png",
            ),
            (
                "已撤銷",
                Some(ReportStamp::Withdrawn),
                Theme::Dark,
                "auto_withdrawn_dark.png",
            ),
            (
                "已撤銷",
                Some(ReportStamp::Withdrawn),
                Theme::Light,
                "auto_withdrawn_light.png",
            ),
        ] {
            let png =
                render_location_report(&stamped(label, stamp), theme, &fonts).expect("render");
            assert!(is_png_1920x1080(&png));
            std::fs::write(dir.join(name), &png).expect("write the PNG");
        }
    }

    /// The palette is the app's: each `--` token as `index.css` declares it
    /// in both themes, or, for a token this reader misses there (one with a
    /// comment in front of it), as docs/CHARTS.md §1.1 lists it.
    #[test]
    fn the_palette_copies_the_css_tokens() {
        let css = std::fs::read_to_string(repo_root().join("apps/desktop/src/index.css"))
            .expect("read index.css");
        // The working tree may carry CRLF (core.autocrlf); the theme-block
        // selector below is an LF literal, so normalize line endings first.
        let css = css.replace("\r\n", "\n").replace('\r', "\n");
        let charts =
            std::fs::read_to_string(repo_root().join("docs/CHARTS.md")).expect("read CHARTS.md");
        let block = |selector: &str| -> Vec<(String, String)> {
            let start = css.find(selector).expect("theme block");
            let open = start + css[start..].find('{').expect("open");
            let close = open + css[open..].find('}').expect("close");
            css[open + 1..close]
                .split(';')
                .filter_map(|decl| {
                    let (k, v) = decl.split_once(':')?;
                    let k = k.trim();
                    k.starts_with("--")
                        .then(|| (k.to_string(), v.trim().to_string()))
                })
                .collect()
        };
        let themes = [
            (Theme::Dark, block(":root,\n.dark {")),
            (Theme::Light, block("\n.light {")),
        ];
        let resolve = |decls: &[(String, String)], mut v: String| {
            for _ in 0..8 {
                let Some(inner) = v.strip_prefix("var(").and_then(|s| s.strip_suffix(')')) else {
                    break;
                };
                let inner = inner.trim().to_string();
                v = decls
                    .iter()
                    .find(|(k, _)| *k == inner)
                    .map(|(_, v)| v.clone())
                    .unwrap_or(v);
            }
            v.to_ascii_lowercase()
        };
        let hex = |c: Color| {
            let u = c.to_color_u8();
            format!("#{:02x}{:02x}{:02x}", u.red(), u.green(), u.blue())
        };
        let mut from_charts = 0;
        for &(name, ..) in TOKENS.iter().filter(|(n, ..)| n.starts_with("--")) {
            for (i, (theme, decls)) in themes.iter().enumerate() {
                let want = match decls.iter().find(|(k, _)| k == name) {
                    Some((_, v)) => resolve(decls, v.clone()),
                    None => {
                        from_charts += 1;
                        let row = charts
                            .lines()
                            .find(|l| l.starts_with(&format!("| `{name}` |")))
                            .unwrap_or_else(|| {
                                panic!("{name} is neither in index.css nor CHARTS.md")
                            });
                        let cells: Vec<&str> =
                            row.split('|').map(|c| c.trim().trim_matches('`')).collect();
                        resolve(decls, cells[2 + i].to_string())
                    }
                };
                assert_eq!(hex(token(*theme, name)), want, "{name} {theme:?}");
            }
        }
        assert!(from_charts <= 4, "most tokens come from the stylesheet");
        // Every palette field resolves (a typo panics).
        for theme in [Theme::Dark, Theme::Light] {
            let _ = Palette::new(theme);
        }
    }

    /// A station with no residual, or not used, is a hollow `--dim`
    /// triangle, never a "good" one.
    #[test]
    fn a_missing_residual_is_drawn_hollow_not_good() {
        assert_eq!(residual_mark(true, None), Mark::NotUsed);
        assert_eq!(residual_mark(true, Some(f64::NAN)), Mark::NotUsed);
        assert_eq!(residual_mark(false, Some(0.05)), Mark::NotUsed);
        assert_eq!(residual_mark(true, Some(0.05)), Mark::ResidualOk);
        for theme in [Theme::Dark, Theme::Light] {
            let pal = Palette::new(theme);
            let hollow = triangle_style(Mark::NotUsed, &pal);
            assert_eq!(hollow.fill, None);
            assert_eq!(hollow.stroke, pal.dim);
        }
        // In the sample, ENA (used, no residual) and EAH (rejected) are
        // planned hollow.
        let report = sample_report();
        let view = MapViewport::fit(&report);
        let plan = plan_map(&report, &view, &test_fonts(), &[]);
        for code in ["ENA", "EAH"] {
            let sta = report
                .stations
                .iter()
                .find(|s| s.code == code)
                .expect("station");
            let (x, y) = view.lonlat_to_px(sta.lon, sta.lat);
            let mark = plan
                .stations
                .iter()
                .find(|s| (s.x - x).abs() < 0.01 && (s.y - y).abs() < 0.01)
                .expect("on the map");
            assert_eq!(mark.mark, Mark::NotUsed, "{code}");
            assert!(mark.label.is_none(), "{code} is not labelled as used");
        }
    }

    /// Residual classes differ in status colour and in size (the second
    /// channel), and the thresholds are 0.25 s and 0.60 s.
    #[test]
    fn residual_classes_differ_in_colour_and_size() {
        assert_eq!(residual_mark(true, Some(-0.25)), Mark::ResidualOk);
        assert_eq!(residual_mark(true, Some(0.26)), Mark::ResidualWarn);
        assert_eq!(residual_mark(true, Some(-0.60)), Mark::ResidualWarn);
        assert_eq!(residual_mark(true, Some(0.61)), Mark::ResidualDanger);
        let pal = Palette::new(Theme::Dark);
        let [ok, warn, danger] = [Mark::ResidualOk, Mark::ResidualWarn, Mark::ResidualDanger]
            .map(|m| triangle_style(m, &pal));
        assert_eq!(
            [ok.fill, warn.fill, danger.fill],
            [Some(pal.ok), Some(pal.warn), Some(pal.danger)]
        );
        assert!(ok.radius < warn.radius && warn.radius < danger.radius);
        assert!(triangle_style(Mark::NotUsed, &pal).radius >= 4.0);
    }

    /// The legend names every mark class the map draws, states the
    /// thresholds in seconds and the ERH value.
    #[test]
    fn the_legend_lists_every_mark_class_drawn() {
        let report = sample_report();
        let view = MapViewport::fit(&report);
        let plan = plan_map(&report, &view, &test_fonts(), &[]);
        let drawn = plan.drawn();
        let legend = legend_entries(&plan);
        for mark in &drawn {
            assert!(
                legend.iter().any(|e| e.mark == *mark),
                "{mark:?} is drawn but not in the legend"
            );
        }
        assert!(drawn.contains(&Mark::NotUsed) && drawn.contains(&Mark::ErrorCircle));
        assert!(drawn.contains(&Mark::ResidualDanger), "ECB −0.71 s");
        let texts: Vec<&str> = legend.iter().map(|e| e.text.as_str()).collect();
        assert!(texts.contains(&"≤ 0.25 s"), "{texts:?}");
        assert!(texts.contains(&"0.25–0.60 s"), "{texts:?}");
        assert!(texts.contains(&"> 0.60 s"), "{texts:?}");
        assert!(texts.contains(&"誤差圓 ERH 1.42 km"), "{texts:?}");
        assert!(texts.contains(&"未使用／無殘差"), "{texts:?}");

        // No residual class drawn: no residual scale, no raypath.
        let mut quiet = report.clone();
        for s in &mut quiet.stations {
            s.used = false;
        }
        quiet.erh_km = None;
        let plan = plan_map(&quiet, &view, &test_fonts(), &[]);
        let marks: Vec<Mark> = legend_entries(&plan).iter().map(|e| e.mark).collect();
        assert_eq!(marks, vec![Mark::NotUsed, Mark::Epicentre]);
    }

    /// Station labels carry the residual where it fits, never overlap one
    /// another, and stay on the map.
    #[test]
    fn station_labels_do_not_collide() {
        let report = sample_report();
        let view = MapViewport::fit(&report);
        let fonts = test_fonts();
        let graticule = plan_graticule(&view, &fonts);
        let plan = plan_map(&report, &view, &fonts, &graticule.reserved());
        let labels: Vec<&MapLabel> = plan
            .stations
            .iter()
            .filter_map(|s| s.label.as_ref())
            .collect();
        assert!(labels.len() >= 10, "most stations are labelled");
        assert!(
            labels
                .iter()
                .any(|l| l.residual.as_deref() == Some("−0.71 s")),
            "ECB"
        );
        for (i, a) in labels.iter().enumerate() {
            assert!(
                a.rect[0] >= 0.0 && a.rect[2] <= MAP_W && a.rect[1] >= 0.0 && a.rect[3] <= MAP_H
            );
            for b in &labels[i + 1..] {
                assert!(!rects_overlap(a.rect, b.rect), "{} / {}", a.code, b.code);
            }
            for g in &graticule.labels {
                assert!(!rects_overlap(a.rect, g.rect), "{} / {}", a.code, g.text);
            }
        }
    }

    /// The graticule is labelled in degrees at a round step.
    #[test]
    fn the_graticule_is_labelled_in_degrees() {
        assert_eq!(graticule_step(2.4), 0.5);
        assert_eq!(graticule_step(1.2), 0.2);
        assert_eq!(graticule_step(30.0), 5.0);
        assert_eq!(degree_label(121.5, 0.5, 'E', 'W'), "121.5°E");
        assert_eq!(degree_label(24.0, 1.0, 'N', 'S'), "24°N");
        assert_eq!(degree_label(-23.25, 0.25, 'N', 'S'), "23.25°S");
        let report = sample_report();
        let g = plan_graticule(&MapViewport::fit(&report), &test_fonts());
        assert!(g.labels.iter().filter(|l| l.text.ends_with('E')).count() >= 2);
        assert!(g.labels.iter().filter(|l| l.text.ends_with('N')).count() >= 2);
    }

    /// The strip time axis has round ticks in seconds after origin, with a
    /// tick at 0, and its labels survive the collision filter.
    #[test]
    fn the_strip_time_axis_has_round_ticks() {
        assert_eq!(time_ticks(-6.0, 44.0), vec![0.0, 10.0, 20.0, 30.0, 40.0]);
        assert_eq!(
            time_ticks(-6.0, 90.0),
            vec![0.0, 15.0, 30.0, 45.0, 60.0, 75.0, 90.0]
        );
        assert_eq!(
            time_ticks(-1.0, 2.0),
            vec![-1.0, -0.5, 0.0, 0.5, 1.0, 1.5, 2.0]
        );
        assert!(time_ticks(5.0, 5.0).is_empty());
        for (t0, t1) in [
            (-6.0, 30.0),
            (-6.0, 44.0),
            (-6.0, 90.0),
            (0.0, 600.0),
            (-2.0, 3.0),
        ] {
            let n = time_ticks(t0, t1).len();
            assert!((3..=7).contains(&n), "{t0}..{t1}: {n} ticks");
        }
        assert_eq!(tick_label(-5.0, 5.0), "−5");
        assert_eq!(tick_label(0.0, 10.0), "0");
        assert_eq!(tick_label(-0.5, 0.5), "−0.5");
        assert_eq!(tick_label(-0.0, 0.5), "0.0");

        let report = sample_report();
        assert_eq!(strip_window(&report.waveforms), Some((-6.0, 44.0)));
        assert_eq!(strip_window(&[]), None);
        let mut flat = report.waveforms[0].clone();
        flat.duration_s = 0.0;
        assert_eq!(strip_window(std::slice::from_ref(&flat)), None);

        let fonts = test_fonts();
        let axis = strip_axis(-6.0, 44.0, 1188.0, 700.0, &fonts);
        let shown: Vec<&str> = axis
            .iter()
            .filter(|t| t.shown)
            .map(|t| t.label.as_str())
            .collect();
        assert_eq!(shown, ["0", "10", "20", "30", "40"]);
        assert!(axis.windows(2).all(|w| w[0].x < w[1].x));
        assert!((axis[0].x - (1188.0 + 6.0 / 50.0 * 700.0)).abs() < 0.01);
    }

    /// Tick labels that would touch the previous kept one are dropped.
    #[test]
    fn tick_labels_never_overlap() {
        assert_eq!(
            kept_tick_labels(
                &[
                    (0.0, 20.0),
                    (25.0, 20.0),
                    (30.0, 20.0),
                    (60.0, 0.0),
                    (70.0, 10.0)
                ],
                4.0
            ),
            [true, true, false, false, true]
        );
        // A crowded axis keeps every other label at worst.
        let fonts = test_fonts();
        let axis = strip_axis(-6.0, 44.0, 0.0, 60.0, &fonts);
        let style = Style::new(AXIS_LABEL_PX, Color::BLACK);
        let kept: Vec<&AxisTick> = axis.iter().filter(|t| t.shown).collect();
        for w in kept.windows(2) {
            let right = w[0].x + fonts.measure(&w[0].label, &style) * 0.5;
            let left = w[1].x - fonts.measure(&w[1].label, &style) * 0.5;
            assert!(left >= right + 8.0);
        }
    }

    /// Picked P/S are solid in the phase colours with a letter; theoretical
    /// ones dashed in the prediction colours, labelled `~P` / `~S`.
    #[test]
    fn phase_marks_follow_the_app() {
        for theme in [Theme::Dark, Theme::Light] {
            let pal = Palette::new(theme);
            let p = phase_style(PhaseKind::PickedP, &pal);
            let s = phase_style(PhaseKind::PickedS, &pal);
            let tp = phase_style(PhaseKind::TheoreticalP, &pal);
            let ts = phase_style(PhaseKind::TheoreticalS, &pal);
            assert_eq!((p.color, p.dashed, p.label), (pal.phase_p, false, "P"));
            assert_eq!((s.color, s.dashed, s.label), (pal.phase_s, false, "S"));
            assert_eq!(
                (tp.color, tp.dashed, tp.label),
                (pal.phase_p_pred, true, "~P")
            );
            assert_eq!(
                (ts.color, ts.dashed, ts.label),
                (pal.phase_s_pred, true, "~S")
            );
        }
        // P is blue and S purple, as in the app (not red and green).
        let pal = Palette::new(Theme::Dark);
        let u = pal.phase_p.to_color_u8();
        assert!(u.blue() > u.red() && u.blue() > u.green());
        let u = pal.phase_s.to_color_u8();
        assert!(u.blue() > u.green() && u.red() > u.green());
    }

    /// The beachball wears the app's colours.
    #[test]
    fn the_beachball_matches_the_app() {
        let pal = Palette::new(Theme::Light);
        let b = pal.beachball();
        assert_eq!(b.compression, alpha(pal.accent, 0.85));
        assert_eq!(b.dilatation, pal.background);
        assert_eq!(b.planes, alpha(pal.fg, 0.80));
        assert_eq!(b.rim, alpha(pal.fg, 0.75));
    }

    /// Numbers read as in the app: significant digits, a true minus,
    /// distances with one decimal under 100 km.
    #[test]
    fn numbers_read_like_the_app() {
        assert_eq!(significant(512.34, 4), "512.3");
        assert_eq!(significant(12.344, 4), "12.34");
        assert_eq!(significant(0.0034, 4), "0.003400");
        assert_eq!(significant(182_340.0, 4), "182340");
        assert_eq!(significant(999.96, 4), "1000");
        assert_eq!(significant(0.0, 4), "0");
        assert_eq!(significant(f64::NAN, 4), "—");
        assert_eq!(signed(0.324, 2), "+0.32");
        assert_eq!(signed(-0.18, 2), "−0.18");
        assert_eq!(signed(-0.001, 2), "+0.00");
        assert_eq!(distance_text(35.14), "35.1");
        assert_eq!(distance_text(124.6), "125");
        assert_eq!(trim_number(25.0), "25");
        assert_eq!(trim_number(2.5), "2.5");
        assert_eq!(band_text([1.0, 8.2]), "1–8.2 Hz");
    }

    /// The hypocentre grid carries every parameter, the model with its
    /// scope and the quality with its parts.
    #[test]
    fn the_parameter_grid_carries_every_parameter() {
        let report = sample_report();
        let pal = Palette::new(Theme::Dark);
        let cells = parameter_cells(&report, &pal);
        let get = |label: &str| {
            cells
                .iter()
                .find(|c| c.label == label)
                .map(|c| c.value.clone())
                .unwrap_or_else(|| panic!("{label}"))
        };
        assert_eq!(get(words::LATITUDE), "23.8557°N");
        assert_eq!(get(words::LONGITUDE), "121.5667°E");
        assert_eq!(get(words::ERH), "1.42 km");
        assert_eq!(get(words::ERZ), "2.15 km");
        assert_eq!(get(words::RMS), "0.18 s");
        assert_eq!(get(words::GAP), "78°");
        assert_eq!(get(words::DMIN), "6.4 km");
        assert_eq!(get(words::QUALITY), "A（擬合 A · 幾何 B）");
        assert_eq!(get(words::STATIONS_USED), "16 站");
        assert_eq!(get(words::PHASES_USED), "16 P + 13 S");
        assert_eq!(get(words::MODEL), "TW-PS-H14 3-D · 區域模型");
        let spans: usize = cells.iter().map(|c| c.span).sum();
        assert_eq!(spans, 12, "three full rows of four");
        let mut global = report.clone();
        global.model_name = "AK135".into();
        global.model_scope = "global".into();
        let cells = parameter_cells(&global, &pal);
        assert!(cells.iter().any(|c| c.value == "AK135 · 全球模型"));
    }

    /// The arrivals table: unused rows say so, unknown residuals are `—`,
    /// and a long table splits into two groups (without the time column).
    #[test]
    fn the_arrivals_table_shows_every_row_kind() {
        let report = sample_report();
        let rejected = report.arrivals.iter().find(|a| !a.used).expect("rejected");
        let cells = arrival_cells(rejected, false);
        assert_eq!(cells, ["EAH", "P", "55.5", "18", "+2.40", "未用"]);
        assert_eq!(
            residual_mark(rejected.used, rejected.residual_s),
            Mark::NotUsed
        );
        let unknown = report
            .arrivals
            .iter()
            .find(|a| a.residual_s.is_none())
            .expect("unknown residual");
        assert_eq!(arrival_cells(unknown, true)[5], "—");
        assert_eq!(
            arrival_columns(true).len(),
            arrival_cells(unknown, true).len()
        );
        assert_eq!(
            arrival_columns(false).len(),
            arrival_cells(unknown, false).len()
        );
    }

    /// Strips give way when the arrivals table would be too short.
    #[test]
    fn strips_give_way_to_a_long_arrivals_table() {
        let mut report = sample_report();
        let (y, bottom) = (466.0, FOOTER_RULE_Y - 8.0);
        // 31 arrivals do not fit beside four strips: three.
        assert_eq!(strip_count(&report, y, bottom), 3);
        let extra = report.arrivals.clone();
        report.arrivals.extend(extra);
        assert_eq!(strip_count(&report, y, bottom), 3);
        // Too little room: strips give way to MIN_TABLE_ROWS rows.
        assert_eq!(strip_count(&report, 800.0, bottom), 0);
        assert!(table_rows(bottom - 800.0) >= MIN_TABLE_ROWS);
        report.arrivals.truncate(3);
        assert_eq!(strip_count(&report, y, bottom), 4);
        report.waveforms.truncate(1);
        assert_eq!(strip_count(&report, y, bottom), 1);
    }

    /// The regular face has every character the report prints: the
    /// literals, the badges the engine sends and every township name (and
    /// so every offshore description) of the basemap.
    #[test]
    fn the_regular_face_covers_every_literal_and_town_name() {
        let fonts = test_fonts();
        assert!(fonts.has_own(crate::text::Weight::Regular));
        let basemap = Basemap::embedded().expect("basemap");
        let mut missing: BTreeSet<char> = BTreeSet::new();
        let texts = words::ALL
            .iter()
            .chain(&words::SOURCES)
            .chain(&words::REVISIONS)
            .map(|s| s.to_string())
            .chain(basemap.town_names.iter().cloned())
            .chain(["北方東北方東方東南方南方西南方西方西北方近海外海".to_string()]);
        for text in texts {
            for ch in text.chars().filter(|c| !c.is_whitespace()) {
                if !fonts.covers(crate::text::Weight::Regular, ch) {
                    missing.insert(ch);
                }
            }
        }
        let missing: String = missing.into_iter().collect();
        assert!(missing.is_empty(), "the regular face lacks: {missing}");
    }

    /// The bold chain's own faces (mplus-2p-bold and NotoSansTC-Black,
    /// excluding the regular fallback) cover every literal and town name
    /// the report prints. A hit here would mean bold rendering silently
    /// falls back to the regular face for that character.
    #[test]
    fn the_bold_faces_cover_every_literal_and_town_name() {
        let fonts = test_fonts();
        assert!(fonts.has_own(crate::text::Weight::Bold));
        let basemap = Basemap::embedded().expect("basemap");
        let mut missing: BTreeSet<char> = BTreeSet::new();
        let texts = words::ALL
            .iter()
            .chain(&words::SOURCES)
            .chain(&words::REVISIONS)
            .map(|s| s.to_string())
            .chain(basemap.town_names.iter().cloned())
            .chain(["北方東北方東方東南方南方西南方西方西北方近海外海".to_string()]);
        for text in texts {
            for ch in text.chars().filter(|c| !c.is_whitespace()) {
                if !fonts.covers_own(crate::text::Weight::Bold, ch) {
                    missing.insert(ch);
                }
            }
        }
        let missing: String = missing.into_iter().collect();
        assert!(missing.is_empty(), "the bold faces lack: {missing}");
    }

    /// The corpus needs both bold faces: some character the report prints
    /// is in NotoSansTC-Black but not in mplus-2p-bold, so dropping the
    /// Black face from the bold chain would lose it.
    #[test]
    fn the_bold_chain_needs_both_bold_faces() {
        let fonts = test_fonts();
        let mplus_only = test_fonts_mplus_only();
        let basemap = Basemap::embedded().expect("basemap");
        let texts = words::ALL
            .iter()
            .chain(&words::SOURCES)
            .chain(&words::REVISIONS)
            .map(|s| s.to_string())
            .chain(basemap.town_names.iter().cloned())
            .chain(["北方東北方東方東南方南方西南方西方西北方近海外海".to_string()]);
        let mut black_only: BTreeSet<char> = BTreeSet::new();
        for text in texts {
            for ch in text.chars().filter(|c| !c.is_whitespace()) {
                if fonts.covers_own(crate::text::Weight::Bold, ch)
                    && !mplus_only.covers_own(crate::text::Weight::Bold, ch)
                {
                    black_only.insert(ch);
                }
            }
        }
        assert!(
            !black_only.is_empty(),
            "no corpus character requires the Black face"
        );
    }
}
