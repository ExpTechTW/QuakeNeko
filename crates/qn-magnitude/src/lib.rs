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
//! - **Mj**: JMA displacement magnitude, Tsuboi (1954)
//!   `log10 A + 1.73 log10 Δ − 0.83` on the horizontal peaks of a 5 s,
//!   h = 0.55 displacement seismograph; median of the stations within
//!   2000 km ([`measure_mj`]). Triggered records count: no pre-P window.
//! - **mb, mB_BB, Ms_20, Ms_BB**: the IASPEI (2013) standard teleseismic
//!   magnitudes — P waves on a simulated WWSSN-SP and broadband velocity
//!   with Gutenberg & Richter's Q(Δ, h) ([`q_table`]), 20°–100°; Rayleigh
//!   waves on a simulated WWSSN-LP (18–22 s) and broadband velocity
//!   (3–60 s) with `1.66 log10 Δ + 0.3`, 20°/2°–160°, focus ≤ 60 km
//!   ([`teleseismic`]).
//! - **Mwp**: the P-wave moment magnitude of Tsuboi et al. (1995) the way
//!   Early-est measures it — the peak of the integrated vertical P
//!   displacement on broadband records 5°–105° away, Bernardi et al.
//!   (2015)'s distance correction, the median ([`mwp`]).
//! - **Mwpd**: the duration–amplitude moment magnitude of Lomax & Michelini
//!   (2009) the way Early-est measures it — the larger area of the positive
//!   and negative P displacement over the rupture's duration T0 (from the
//!   1–5 Hz P envelope), 5°–90°, with Early-est's depth and size
//!   corrections ([`mwpd`]).
//! - **Mww**: the W-phase moment magnitude of Kanamori & Rivera (2008) as
//!   Duputel et al. (2012) and the USGS (Hayes et al. 2009) run it — a
//!   deviatoric moment tensor fitted to the 1–20 mHz W phase from P to
//!   P + 15 s/° × Δ at broadband stations 5°–90° away, with Syngine PREM
//!   Green's functions ([`wphase`]).
//!
//! [`fetch_span`] is the record a fetch asks for at a distant station: how
//! much each of the teleseismic scales and the W phase needs before P
//! ([`record_need`]), with a margin.
//!
//! All of them saturate for large earthquakes: [`qualifier`] says when a
//! value is only a lower bound (ML/ML* ≥ 6.5, Mpd ≥ 6.0, a spectral Mw ≥ 6.0
//! or a corner below the band, Mj ≥ 8.0, mb ≥ 6.0, mB_BB / Ms ≥ 8.0,
//! Mwp ≥ 7.5) or
//! outside its calibration (ML
//! outside Taiwan; Mj outside Japan or deeper than 60 km), and an Md above
//! 4.5 or cut short by its records is withheld ([`MdWithheld`]).
//!
//! [`compute_report`] runs them for a located event as gdms-eq's pipeline
//! does; [`combine_values`] combines station magnitudes by a [`Combine`]
//! rule. Inputs are raw counts with scalar sensitivities
//! ([`input`]); signal processing is `qn-dsp`.

pub mod cmt;
pub mod compute;
pub mod config;
pub mod error;
pub mod fetch;
pub mod input;
pub mod md;
pub mod mj;
pub mod ml;
pub mod mw;
pub mod mwp;
pub mod mwpd;
pub mod network;
pub mod pd;
pub mod q_table;
pub mod qualifier;
pub mod scale;
pub mod teleseismic;
pub mod warning;
pub mod wphase;

pub use cmt::{
    CmtBand, CmtConfig, CmtFailure, CmtFit, CmtInput, CmtResult, GfStore, HIGHER_BAND,
    MAX_MW_STAR_OFF, MomentTensor, auxiliary_plane, decompose_mt, double_couple,
    invert as invert_cmt, measure_cmt, measure_cmt_diagnosed, mw_star_agrees,
    standard_band_and_config, standard_vr, synthetic,
};
pub use compute::{
    MagnitudeDiagnostic, MagnitudeInput, MagnitudeReport, compute_report, compute_report_with_cmt,
};
pub use config::{
    HorizontalCombination, MagnitudeConfig, MdConfig, MjConfig, MlConfig, MwConfig, PdConfig,
    TeleConfig,
};
pub use error::MagnitudeError;
pub use fetch::{
    FETCH_MARGIN_S, FETCH_MAX_BEFORE_P_S, FetchScale, RecordNeed, fetch_span, record_need,
};
pub use input::{ChannelResponse, Component, Instrument3C, cut, group_instruments};
pub use md::{
    CodaFailure, MD_MAX, MdCoefficients, MdReading, MdResult, MdSite, MdWithheld, coda_duration,
    measure_md,
};
pub use mj::{
    MJ_B, MJ_C, MJ_MAX_DEPTH_KM, MjReading, MjResult, MjSite, combine_mj, in_mj_region, measure_mj,
    mj_of,
};
pub use ml::{
    ML_PRE_P_S, MlResult, MlSite, StationMl, combine_ml, measure_ml, measure_ml_one, rescale,
};
pub use mw::{
    BRUNE_K, DisplacementSpectrum, MwResult, MwSite, MwStation, StationFit,
    apply_large_event_correction, brune_corner, fit_event, implied_stress_drop,
    large_event_corrected, measure_mw, spreading, station_spectrum,
};
pub use mwp::{
    MWP_LOWER_BOUND, distance_correction as mwp_distance_correction, moment_of_mw, moment_of_peak,
    mw_of_moment, mwp_of,
};
pub use mwpd::{SourceDuration, mwpd_corrected, source_duration};
pub use network::{Combine, combine_values, median, spread};
pub use pd::{
    MPD_A, MPD_B, MPD_C, PD_MIN_LEAD_S, PdReading, PdResult, PdSite, combine_pd, measure_pd,
    mpd_of, pd_one,
};
pub use q_table::{QTable, q_pz};
pub use qualifier::{
    BoundReason, MB_BB_LOWER_BOUND, MB_LOWER_BOUND, MJ_LOWER_BOUND, ML_LOWER_BOUND,
    MPD_LOWER_BOUND, MS_LOWER_BOUND, MW_BRUNE_STRESS_DROP_MPA, MW_CORNER_BAND_FACTOR,
    MW_MAX_STRESS_DROP_MPA, MW_SPECTRAL_LOWER_BOUND, MagnitudeQualifier, SourcePlace,
    mw_lower_bound_value, qualify_value,
};
pub use scale::{MlScale, guan2020, hutton_boore1987, iaspei, shin1993};
pub use teleseismic::{
    PeakTrough, SPAN_MAX_AFTER_ORIGIN_S, SkipReason, TeleReading, TeleResult, TeleScale, TeleSite,
    TeleSkip, mb_bb_of, mb_of, measure_tele, ms_20_of, ms_bb_of, peak_to_trough, pp_time,
    required_span,
};
pub use warning::{
    WarningFacts, WarningReason, magnitude_warnings, rupture_length_km, source_duration_s,
};
