//! QuakeNeko: a modern real-time seismic waveform viewer and earthquake locator.
//!
//! The binary (`src/main.rs`) only parses arguments and starts [`runtime`]; everything
//! else lives in this library so it can be unit-tested headlessly:
//!
//! - [`backend`]: the seam to whatever does the work ([`backend::Backend`], commands and
//!   messages) and the real SeedLink/FDSN backend;
//! - [`state`]: the pure application state and reducer;
//! - [`config`], [`i18n`], [`keybindings`], [`actions`], [`palette`], [`timefmt`],
//!   [`theme`], [`fonts`]: settings and presentation helpers;
//! - [`app`] and [`ui`]: the egui front end; [`runtime`] and [`gpu`]: winit + wgpu.

pub mod actions;
pub mod app;
pub mod backend;
pub mod config;
pub mod fonts;
pub mod gpu;
pub mod i18n;
pub mod keybindings;
pub mod palette;
pub mod runtime;
pub mod state;
pub mod theme;
pub mod timefmt;
pub mod ui;
