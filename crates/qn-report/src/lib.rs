//! Pure-Rust headless seismological location report image renderer (1920×1080 PNG).
//!
//! Inspired by ExpTech Studio's `eq-report-pic`: uses `tiny-skia` and `ttf-parser`
//! with zero C dependencies to render publication-grade Dark & Light share cards
//! containing:
//! - High-resolution Taiwan & East Asia vector basemap (`EQBM` v2)
//! - Epicenter `×` with ERH circle, station triangles colored by P/S residual,
//!   raypaths, lat/lon graticule, and scale bar
//! - Detailed hypocenter metrics (origin time, coordinates, depth, RMS, ERH, ERZ,
//!   GAP, DMIN, phase count, quality grade, velocity model)
//! - Full magnitude suite (`ML`, `ML*`, `Mw`, `Mw*`, `Mpd`, `Md`, `Mj`, `mb`,
//!   `mB_BB`, `Ms_20`, `Ms_BB`; six chips at most) + vector CMT
//!   focal-mechanism beachball (`NP1`/`NP2`, `VR`, `DC`)
//! - Multi-station normalized vertical waveforms with P/S pick markers
//! - Compact station arrivals table

pub mod basemap;
pub mod beachball;
pub mod render;
pub mod text;

pub use basemap::Basemap;
pub use render::{
    ArrivalRowInput, CmtInput, FocalPlaneInput, HEIGHT, LocationReportInput, MagnitudeInput,
    StationPinInput, Theme, WIDTH, WaveformStripInput, render_location_report,
};
pub use text::{Align, Fonts, Style};
