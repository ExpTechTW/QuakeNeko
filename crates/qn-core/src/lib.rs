//! Shared seismological types for QuakeNeko.
//!
//! Conventions used across every crate in the workspace:
//! - **Time** is [`Epoch`]: `f64` seconds since 1970-01-01T00:00:00 UTC. At
//!   present-day epochs an `f64` resolves ~0.2 µs, far finer than any sample.
//! - **Positions**: latitude/longitude in degrees (WGS84, treated as a sphere
//!   of radius [`geo::EARTH_RADIUS_KM`] for distances), depth in km below sea
//!   level (positive down), station elevation in metres above sea level.
//! - **Waveform samples** are stored as `f32` (raw counts unless stated);
//!   signal processing converts to `f64` internally.

pub mod event;
pub mod geo;
pub mod nslc;
pub mod packed;
pub mod pick;
pub mod samples;
pub mod serde_nan;
pub mod station;
pub mod time;
pub mod trace;
pub mod traveltime;

pub use event::{
    Arrival, CmtSolution, CmtWaveformFit, DepthSource, Detection, Event, FocalPlane, HeadlineFlags,
    Hypocenter, MOMENT_HEADLINE_MIN_STATIONS, MWP_HEADLINE_FROM, MWPD_HEADLINE_FROM, MagType,
    Magnitude, Origin, PlaneWave, SURFACE_WAVE_MAX_DEPTH_KM, SilentStation, StationMagnitude,
    TELESEISMIC_BROADBAND_FROM, headline_magnitude, teleseismic_preference,
};
pub use nslc::{Nslc, StationId};
pub use packed::Packed;
pub use pick::{Onset, Phase, Pick, PickSource, Polarity};
pub use samples::Samples;
pub use station::{ChannelInfo, Paz, ResponseUnits, Station};
pub use time::Epoch;
pub use trace::{Gap, STITCH_TOLERANCE_SAMPLES, Trace, TraceBuffer, same_rate, seam_is_clock_tear};
