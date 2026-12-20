//! Automatic P/S picking for QuakeNeko: PhaseNet ETHZ (a neural network, via
//! `tract-onnx`), with first-motion polarity and arrival SNR, for local and
//! regional stations; beyond 1000 km the guided onset picker ([`guided`]):
//! an event's predicted P guides an AIC onset on the band-passed vertical.
//!
//! A port of the Go service `gdms-eq` (`internal/picker`, `internal/focal`),
//! checked against it and against SeisBench/onnxruntime (see
//! `tests/fixtures/README.md`).
//!
//! ```no_run
//! use qn_picker::{PhaseNet, PhaseNetConfig, ThreeComponent};
//! # fn traces() -> Vec<qn_core::Trace> { Vec::new() }
//! let model = PhaseNet::from_path("assets/models/phasenet_ethz_100hz.onnx", PhaseNetConfig::default())?;
//! let station = ThreeComponent::from_traces(traces())?;
//! for pick in model.pick(&station)? {
//!     println!("{} {} {:.3} w{}", pick.nslc, pick.phase, pick.time, pick.weight);
//! }
//! # Ok::<(), qn_picker::PickerError>(())
//! ```
//!
//! Each call is single-threaded; [`PhaseNet`] is `Send + Sync`, so an
//! application parallelises over stations.

mod dsp;
pub mod error;
pub mod guided;
pub mod input;
pub mod phasenet;
pub mod polarity;
pub mod snr;
pub mod stream;
pub mod trigger;

pub use error::{PickerError, Result};
pub use guided::{
    GuidedConfig, GuidedMiss, GuidedPick, common_shift, median_shift, pick_guided, pick_guided_set,
};
pub use input::ThreeComponent;
pub use phasenet::{Curves, PhaseNet, PhaseNetConfig, PhaseNetOutput, RunStats, Stacking};
pub use polarity::{FirstMotion, FirstMotionStatus, first_motion, repick_aic};
pub use snr::arrival_snr;
pub use stream::{StreamOutput, StreamState};
pub use trigger::trigger_onset;
