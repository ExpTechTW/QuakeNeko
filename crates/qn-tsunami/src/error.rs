/// Why a simulation cannot be set up or go on.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0} is not usable: {1}")]
    Input(&'static str, String),
    #[error("the bathymetry does not cover the area")]
    Coverage,
    #[error("a data file is damaged: {0}")]
    Bathymetry(String),
    #[error("the solution grew without bound at {time_s:.0} s")]
    Unstable { time_s: f64 },
    #[error("cancelled")]
    Cancelled,
    #[error(transparent)]
    Io(#[from] std::io::Error),
}
