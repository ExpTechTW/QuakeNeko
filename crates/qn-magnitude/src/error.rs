//! The crate's error type.

/// Why a magnitude could not be set up.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum MagnitudeError {
    /// [`crate::MlScale::by_name`] got a name it does not know.
    #[error("unknown ML scale {0:?} (shin1993, guan2020, hutton_boore1987, iaspei)")]
    UnknownScale(String),
    /// A signal-processing step failed.
    #[error(transparent)]
    Dsp(#[from] qn_dsp::DspError),
}
