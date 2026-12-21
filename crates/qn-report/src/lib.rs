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

pub mod basemap;
pub mod beachball;
pub mod render;
pub mod text;

pub use basemap::Basemap;
pub use render::{
    ArrivalRowInput, CmtInput, FocalPlaneInput, HEIGHT, LocationReportInput, MagnitudeInput,
    ReportStamp, StationPinInput, Theme, WIDTH, WaveformStripInput, render_location_report,
};
pub use text::{Align, Fonts, Style, Weight};
