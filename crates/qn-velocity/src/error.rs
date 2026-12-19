//! The crate's error type.

use std::path::PathBuf;

/// Everything that can go wrong reading, building or validating a model.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum VelocityError {
    /// A file could not be read or written.
    #[error("{}: {source}", path.display())]
    Io {
        /// The file.
        path: PathBuf,
        /// What went wrong.
        #[source]
        source: std::io::Error,
    },
    /// A text file (model, station terms) has a line that does not parse.
    #[error("{origin}:{line}: {msg}")]
    Parse {
        /// The file path or model name the text came from.
        origin: String,
        /// 1-based line number.
        line: usize,
        /// What is wrong with it.
        msg: String,
    },
    /// The model's layers or values are not physically acceptable.
    #[error("invalid velocity model: {0}")]
    InvalidModel(String),
    /// A binary model or travel-time table file is malformed.
    #[error("{}: {msg}", path.display())]
    BadFile {
        /// The file (or a name for in-memory bytes).
        path: PathBuf,
        /// What is wrong with it.
        msg: String,
    },
    /// A station's 3-D tables could not be built.
    #[error("tt3d: {station}: {msg}")]
    Build {
        /// The station's code.
        station: String,
        /// Why.
        msg: String,
    },
    /// A grid or build parameter set is unusable.
    #[error("invalid grid: {0}")]
    InvalidGrid(String),
    /// A travel-time catalogue's manifest is malformed or inconsistent
    /// ([`crate::catalog`]).
    #[error("travel-time catalogue: {0}")]
    Catalog(String),
}

impl VelocityError {
    pub(crate) fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }

    pub(crate) fn bad_file(path: impl Into<PathBuf>, msg: impl Into<String>) -> Self {
        Self::BadFile {
            path: path.into(),
            msg: msg.into(),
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
