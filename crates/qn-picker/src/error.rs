//! The crate's error type.

/// Everything that can go wrong while configuring or running a picker.
///
/// Records that are merely too short, gappy or quiet are *not* errors: they
/// give no picks (and NaN curves). Errors are reserved for input the pickers
/// cannot interpret at all and for configuration or model problems.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum PickerError {
    /// The sample rate is not finite and positive, or is below what the picker
    /// can use (PhaseNet: 20 Hz, gdms-eq's `Pickable`).
    #[error("unsupported sample rate {rate} Hz (need a finite rate of at least {min} Hz)")]
    UnsupportedRate {
        /// The offending rate, Hz.
        rate: f64,
        /// The lowest rate the picker accepts, Hz.
        min: f64,
    },
    /// A horizontal component is sampled at another rate than the vertical.
    #[error("{channel}: sample rate {found} Hz differs from the vertical's {expected} Hz")]
    RateMismatch {
        /// The channel whose rate differs.
        channel: String,
        /// The vertical's rate, Hz.
        expected: f64,
        /// The channel's rate, Hz.
        found: f64,
    },
    /// [`ThreeComponent::from_traces`](crate::ThreeComponent::from_traces) found no vertical.
    #[error("no vertical (Z) component among the traces")]
    MissingVertical,
    /// [`ThreeComponent::from_traces`](crate::ThreeComponent::from_traces) found two traces
    /// for one component.
    #[error("more than one trace for component {0}")]
    DuplicateComponent(char),
    /// A channel code whose last letter is not Z, N, E, 1 or 2.
    #[error("{channel}: component {component:?} is not one of Z, N, E, 1, 2")]
    UnknownComponent {
        /// The channel code.
        channel: String,
        /// Its component letter.
        component: char,
    },
    /// A configuration value is out of range.
    #[error("invalid configuration: {0}")]
    InvalidConfig(String),
    /// A function argument is out of range (e.g. an STA longer than the data).
    #[error("invalid argument: {0}")]
    InvalidArgument(String),
    /// The ONNX model could not be loaded, optimised or run, or has the wrong shape.
    #[error("model: {0}")]
    Model(String),
    /// Reading a model file failed.
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Shorthand for `Result<T, PickerError>`.
pub type Result<T> = std::result::Result<T, PickerError>;
