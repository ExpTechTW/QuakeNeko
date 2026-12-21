//! The crate's error type.

use std::path::PathBuf;

/// Everything that can go wrong in the pipeline.
///
/// Errors from the crates the pipeline drives are wrapped as they are; the
/// pipeline's own failures (bad input, unreadable files, formats that cannot
/// hold a value) have their own variants.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum PipelineError {
    /// A picker could not be run (bad rate, model problem, …).
    #[error("picker: {0}")]
    Picker(#[from] qn_picker::PickerError),
    /// The locator failed (too few phases, no solution, bad input).
    #[error("locate: {0}")]
    Locate(#[from] qn_locate::LocateError),
    /// A velocity model, station-terms file or travel-time table failed.
    #[error("velocity: {0}")]
    Velocity(#[from] qn_velocity::VelocityError),
    /// A JSON document could not be written or read.
    #[error("JSON: {0}")]
    Json(#[from] serde_json::Error),
    /// The default-depth grid could not be read
    /// ([`crate::default_depth::DefaultDepthGrid`]).
    #[error("default depth: {0}")]
    DefaultDepth(#[from] crate::default_depth::DefaultDepthError),
    /// A file could not be read or written.
    #[error("{}: {source}", path.display())]
    Io {
        /// The file.
        path: PathBuf,
        /// What went wrong.
        #[source]
        source: std::io::Error,
    },
    /// A text file (RESP, station list, …) has a line that does not parse.
    #[error("{origin}:{line}: {msg}")]
    Parse {
        /// The file or source the text came from.
        origin: String,
        /// 1-based line number (0 when not line-oriented).
        line: usize,
        /// What is wrong.
        msg: String,
    },
    /// A document is of another kind or a newer version than this build reads.
    #[error("unsupported document: {0}")]
    Format(String),
    /// An argument or configuration value is out of range.
    #[error("invalid input: {0}")]
    InvalidInput(String),
    /// A value cannot be written in a fixed-column format (e.g. a station
    /// code longer than HYPO71's four characters).
    #[error("cannot export: {0}")]
    Export(String),
}

impl PipelineError {
    pub(crate) fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }

    pub(crate) fn parse(origin: impl Into<String>, line: usize, msg: impl Into<String>) -> Self {
        Self::Parse {
            origin: origin.into(),
            line,
            msg: msg.into(),
        }
    }
}

/// Shorthand for `Result<T, PipelineError>`.
pub type Result<T> = std::result::Result<T, PipelineError>;
