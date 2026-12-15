//! Automatic P/S picking for QuakeNeko: PhaseNet ETHZ (a neural network, via
//! `tract-onnx`) and a classic STA/LTA + AIC picker.
//!
//! Both are ports of, or modelled on, the Go service `gdms-eq`
//! (`internal/picker`, `internal/focal`) and checked against it, against
//! SeisBench/onnxruntime and against ObsPy (see `tests/fixtures/README.md`).
//!
//! ```no_run
//! use qn_picker::{PhaseNet, PhaseNetConfig, Picker, ThreeComponent};
//! # fn traces() -> Vec<qn_core::Trace> { Vec::new() }
//! let model = PhaseNet::from_path("assets/models/phasenet_ethz_100hz.onnx", PhaseNetConfig::default())?;
//! let picker = Picker::from(model);
//! let station = ThreeComponent::from_traces(traces())?;
//! for pick in picker.pick(&station)? {
//!     println!("{} {} {:.3} w{}", pick.nslc, pick.phase, pick.time, pick.weight);
//! }
//! # Ok::<(), qn_picker::PickerError>(())
//! ```
//!
//! Each call is single-threaded; every picker is `Send + Sync`, so an
//! application parallelises over stations.

mod dsp;
pub mod error;
pub mod input;
pub mod phasenet;
pub mod picker;
pub mod polarity;
pub mod snr;
pub mod stalta;
pub mod stream;
pub mod trigger;

pub use error::{PickerError, Result};
pub use input::ThreeComponent;
pub use phasenet::{Curves, PhaseNet, PhaseNetConfig, PhaseNetOutput, RunStats, Stacking};
pub use picker::{PhasePicker, Picker};
pub use polarity::{FirstMotion, FirstMotionStatus, first_motion, repick_aic};
pub use snr::arrival_snr;
pub use stalta::{StaLtaConfig, StaLtaKind, StaLtaPicker};
pub use stream::{StreamOutput, StreamState};
pub use trigger::{aic_simple, classic_sta_lta, recursive_sta_lta, trigger_onset};
