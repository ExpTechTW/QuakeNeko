//! Pure-Rust headless seismological location report image renderer (1920×1080 PNG).
//!
//! Uses `tiny-skia` and `ttf-parser` with no C dependencies. The image, in
//! the app's colours (docs/CHARTS.md) for its dark or light theme, holds:
//! - a Taiwan & East Asia vector basemap (`EQBM` v2) with a graticule in
//!   degrees, the epicentre `×`, the ERH circle, epicentre–station lines,
//!   stations by residual class (status colour and size; hollow when not
//!   used) with their residuals, and a legend band with the thresholds, the
//!   scale bar and north;
//! - the hypocentre: place, origin time, magnitude and depth (with its error
//!   or held flag), the other magnitudes (`ML`, `ML*`, `Mw`, `Mw*`, `Mpd`,
//!   `Md`, `Mj`, `mb`, `mB_BB`, `Ms_20`, `Ms_BB`, `Mwp`, `Mwpd`), a CMT
//!   beachball, and the parameters (ERH, ERZ, RMS, GAP, DMIN, quality,
//!   stations, phases, model);
//! - vertical waveforms on one time axis (seconds after origin) with picked
//!   and theoretical P/S, peak amplitudes and the filter;
//! - the arrivals table (distance, azimuth, residual, weight);
//! - for an automatic event's report, its state ([`ReportStamp`]): the
//!   last report's badge filled in the accent, a withdrawn one greyed under
//!   a veil with a rotated `已撤銷` stamp.
//!
//! [`render_intensity_report`] draws the intensity map's share image (the
//! map tab's 震度 mode) in the same visual language: each station's class on
//! one scale ([`intensity`]) over the basemap, the maximum, the stations per
//! class and the stations by intensity.
//!
//! [`render_tsunami_report`] draws a tsunami simulation: maps, coastal zones,
//! gauge records and every parameter of the run, on a page as high as they need.

pub mod basemap;
pub mod beachball;
pub mod intensity;
pub mod render;
pub mod text;

pub use basemap::Basemap;
pub use intensity::{IntensityScale, ScaleReadingInput};
pub use render::tsunami::{
    TsunamiCautionInput, TsunamiCoastInput, TsunamiDiagnosticsInput, TsunamiEquations,
    TsunamiEventInput, TsunamiFaultInput, TsunamiFaultReference, TsunamiGaugeInput, TsunamiGiver,
    TsunamiGridInput, TsunamiGroup, TsunamiModelInput, TsunamiParameterInput, TsunamiProvenance,
    TsunamiReportInput, TsunamiValue, TsunamiZoneInput, render_tsunami_report,
    words as tsunami_words,
};
pub use render::{
    ArrivalRowInput, CmtInput, FocalPlaneInput, HEIGHT, IntensityEventInput, IntensityReportInput,
    IntensityStationInput, LocationReportInput, MagnitudeInput, ReportStamp, StationPinInput,
    Theme, WIDTH, WaveformStripInput, render_intensity_report, render_location_report,
};
pub use text::{Align, Fonts, Style, Weight};
