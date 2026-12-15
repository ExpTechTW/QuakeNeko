//! The crate's error type.

/// Why a magnitude could not be set up.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum MagnitudeError {
    /// A signal-processing step failed.
    #[error(transparent)]
    Dsp(#[from] qn_dsp::DspError),
}
