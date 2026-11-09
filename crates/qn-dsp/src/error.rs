//! The crate's error type.

/// Why a signal-processing routine could not run.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum DspError {
    /// The routine needs at least one sample.
    #[error("empty input")]
    EmptyInput,
    /// A parameter is out of its valid range (non-finite, non-positive,
    /// above Nyquist, mis-ordered band edges, …).
    #[error("invalid parameter {name}: {reason}")]
    InvalidParameter {
        /// The parameter's name.
        name: &'static str,
        /// What is wrong with it.
        reason: String,
    },
    /// The input is too short for the operation (e.g. shorter than the
    /// padding of a zero-phase filter).
    #[error("input too short: need more than {needed} samples, got {got}")]
    TooShort {
        /// The length the input must exceed.
        needed: usize,
        /// The input's length.
        got: usize,
    },
    /// A response's input units are not displacement, velocity or acceleration.
    #[error("unsupported units: {0}")]
    UnsupportedUnits(String),
}

/// `Result` with [`DspError`].
pub type Result<T> = std::result::Result<T, DspError>;

/// An [`DspError::InvalidParameter`].
pub(crate) fn invalid(name: &'static str, reason: impl Into<String>) -> DspError {
    DspError::InvalidParameter {
        name,
        reason: reason.into(),
    }
}

/// Checks that a sampling rate is finite and positive.
pub(crate) fn check_rate(name: &'static str, fs: f64) -> Result<()> {
    if fs.is_finite() && fs > 0.0 {
        Ok(())
    } else {
        Err(invalid(name, format!("must be finite and > 0, got {fs}")))
    }
}
