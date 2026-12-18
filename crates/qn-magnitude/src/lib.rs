//! Earthquake magnitudes for QuakeNeko, ported from gdms-eq
//! (`internal/magnitude`, `internal/moment`) with its defaults, windows,
//! thresholds and combination rules:
//!
//! - **ML**: Wood-Anderson peaks on both horizontals (vector sum), Shin
//!   (1993) attenuation (CWA), pre-filter band fallback, borehole
//!   correction; mean within 0.5 of the median ([`measure_ml`]); ML* on
//!   Guan et al. (2020) by [`rescale`]; Hutton & Boore (1987) and IASPEI
//!   (2013) scales for use outside Taiwan ([`MlScale`]).
//! - **Mpd**: peak P displacement, `1.088 log Pd + 1.673 log R + 5.003`;
//!   median within 0.5 of the median ([`measure_pd`]).
//! - **Mw**: Brune fits to S displacement spectra with a shared corner,
//!   median, large-event correction ([`measure_mw`]).
//! - **Md**: HYPO71/Swarm duration magnitude with configurable coefficients
//!   and an automatic coda duration ([`measure_md`]).
//!
//! All of them saturate for large earthquakes: [`qualifier`] says when a
//! value is only a lower bound (ML/ML* ≥ 6.5, Mpd ≥ 6.0, a spectral Mw ≥ 6.0
//! or a corner below the band) or outside Taiwan's calibration, and an Md
//! above 4.5 or cut short by its records is withheld ([`MdWithheld`]).
//!
//! [`compute_report`] runs them for a located event as gdms-eq's pipeline
//! does; [`combine_values`] combines station magnitudes by a [`Combine`]
//! rule. Inputs are raw counts with scalar sensitivities
//! ([`input`]); signal processing is `qn-dsp`.

pub mod cmt;
pub mod compute;
pub mod config;
pub mod error;
pub mod input;
pub mod md;
pub mod ml;
pub mod mw;
pub mod network;
pub mod pd;
pub mod qualifier;
pub mod scale;

pub use cmt::{
    CmtBand, CmtConfig, CmtFailure, CmtFit, CmtInput, CmtResult, GfStore, HIGHER_BAND,
    MAX_MW_STAR_OFF, MomentTensor, auxiliary_plane, decompose_mt, double_couple,
    invert as invert_cmt, measure_cmt, measure_cmt_diagnosed, mw_star_agrees,
    standard_band_and_config, standard_vr, synthetic,
};
pub use compute::{
    MagnitudeDiagnostic, MagnitudeInput, MagnitudeReport, compute_report, compute_report_with_cmt,
};
pub use config::{HorizontalCombination, MagnitudeConfig, MdConfig, MlConfig, MwConfig, PdConfig};
pub use error::MagnitudeError;
pub use input::{ChannelResponse, Component, Instrument3C, cut, group_instruments};
pub use md::{
    CodaFailure, MD_MAX, MdCoefficients, MdReading, MdResult, MdSite, MdWithheld, coda_duration,
    measure_md,
};
pub use ml::{MlResult, MlSite, StationMl, combine_ml, measure_ml, measure_ml_one, rescale};
pub use mw::{
    DisplacementSpectrum, MwResult, MwSite, MwStation, StationFit, apply_large_event_correction,
    fit_event, large_event_corrected, measure_mw, spreading, station_spectrum,
};
pub use network::{Combine, combine_values, median, spread};
pub use pd::{
    MPD_A, MPD_B, MPD_C, PdReading, PdResult, PdSite, combine_pd, measure_pd, mpd_of, pd_one,
};
pub use qualifier::{
    BoundReason, ML_LOWER_BOUND, MPD_LOWER_BOUND, MW_CORNER_BAND_FACTOR, MW_SPECTRAL_LOWER_BOUND,
    MagnitudeQualifier, mw_lower_bound_value, qualify_value,
};
pub use scale::{MlScale, guan2020, hutton_boore1987, iaspei, shin1993};
