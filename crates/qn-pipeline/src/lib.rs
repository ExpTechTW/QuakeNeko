//! The processing pipeline QuakeNeko's backend calls: from raw waveforms to
//! located, measured, exported earthquakes. GUI-agnostic, synchronous and
//! thread-safe — every function is a plain call that may take a while (run
//! it on a worker thread); shared state ([`models::ModelRegistry`]) is
//! `Send + Sync`.
//!
//! | step | module | reference |
//! |---|---|---|
//! | channels → one 3-C instrument per station, cut to a window | [`grouping`] | gdms-eq `choose` (band preference) |
//! | auto-picking in parallel (PhaseNet) | [`autopick`] | gdms-eq `pipeline.Run` |
//! | picks → candidate events (REAL-style grid, best first) | [`assoc`] | gdms-eq `internal/assoc` (parity-tested) |
//! | velocity models by name; 3-D tables built in the background; station terms | [`models`] | `qn_velocity` |
//! | locate an event; predicted arrivals; rescan stations | [`locate`] | gdms-eq `pipeline.associate` |
//! | default depth for an unresolvable focus, from past seismicity | [`default_depth`] | ISC default-depth grid (Bondár & Storchak 2011) |
//! | associate → locate → rescan → gate → absorb | [`workflow`] | gdms-eq `pipeline.associate` |
//! | ML, Mw, Mpd, Md | [`magnitude`] | `qn_magnitude` (gdms-eq `measure`) |
//! | Mww and its moment tensor from the W phase | [`wphase`] | `qn_magnitude::wphase` (Kanamori & Rivera 2008) |
//! | SEED RESP files → sensitivities and poles/zeros | [`resp`] | gdms-eq `internal/resp` (parity-tested) |
//! | event JSON, HYPO71 phase/summary cards, QuakeML 1.2 | [`event_json`], [`hypo71`], [`quakeml`] | HYPO71 (Lee & Lahr 1975), QuakeML BED 1.2 |
//!
//! Station metadata are looked up through a [`stations::StationIndex`]; the
//! travel-time models see each station as `NET.STA` (per-station data fall
//! back to the bare code gdms-eq keys by).
//!
//! ```no_run
//! use qn_pipeline::autopick::{AutoPickConfig, auto_pick};
//! use qn_pipeline::grouping::{GroupConfig, group_traces};
//! use qn_pipeline::models::{ModelChoice, ModelRegistry};
//! use qn_pipeline::stations::{StationIndex, load_station_csv};
//! use qn_pipeline::workflow::{AutoLocateConfig, associate_and_locate};
//! use qn_picker::{PhaseNet, PhaseNetConfig};
//! use qn_velocity::{BundledModel, Role};
//! # fn traces() -> Vec<qn_core::Trace> { Vec::new() }
//! let stations = StationIndex::new(load_station_csv("assets/stations/GDMSstations.csv", Some("TW"))?);
//! let models = ModelRegistry::new("assets/traveltime");
//! let default = BundledModel::with_role(Role::Default);
//! let model = models.resolve(&ModelChoice::new(default).with_terms(true))?;
//! let picker = PhaseNet::from_path("assets/models/phasenet_ethz_100hz.onnx", PhaseNetConfig::default())?;
//! let (t0, t1) = (1.79e9, 1.79e9 + 120.0);
//! let instruments = group_traces(&traces(), Some((t0, t1)), &GroupConfig::default())?;
//! let picks = auto_pick(&picker, &instruments, &AutoPickConfig::default());
//! let events = associate_and_locate(&picks.picks, &stations, &model, &AutoLocateConfig::default())?;
//! for e in &events {
//!     println!("{}", qn_pipeline::hypo71::hypo71_summary_line(e)?);
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! The end-to-end tests pin the whole chain: synthetic quakes recovered to
//! within tens of metres (`tests/e2e_synthetic.rs`), and the M5.0 of
//! 2026-09-28 off Hualien reproduced against gdms-eq — identical picks,
//! identical hypocentre for the same stations and model, ML within 0.01 of
//! the catalogue (`tests/e2e_gdms.rs`, `tests/fixtures/README.md`).

#![warn(missing_docs)]

pub mod assoc;
pub mod autopick;
pub mod default_depth;
pub mod depth_phase;
pub mod error;
pub mod event_json;
pub mod grouping;
pub mod hypo71;
pub mod likelihood;
pub mod locate;
pub mod magnitude;
pub mod models;
pub mod qc;
pub mod quakeml;
pub mod realtime;
pub mod resp;
pub mod stations;
pub mod workflow;
pub mod wphase;

pub use error::{PipelineError, Result};
