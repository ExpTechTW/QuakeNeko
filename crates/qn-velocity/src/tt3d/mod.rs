//! A 3-D velocity model: per-station first-arrival travel-time tables
//! computed by fast marching through TW-PS-H14 (Huang et al. 2014, EPSL
//! 392:177 — the joint Vp/Vs tomography of 7,587 local earthquakes at 1,050
//! stations), looked up by trilinear interpolation. A port of gdms-eq
//! `internal/tt3d`.
//!
//! Each station's table is computed with the source at the station — by
//! reciprocity, the travel time from every hypocentre to that station — on a
//! grid centred on it: azimuthal equidistant horizontally, so the distance
//! from the station is exact, and the Earth-flattening transformation
//! vertically, so a flat grid carries the sphere's curvature. The eikonal
//! equation is solved in its factored form, T = s₀·|x − x_s|·τ (Fomel, Luo &
//! Zhao 2009; the fast-marching scheme of Treister & Haber 2016), which
//! removes the point source's singularity: exact in a uniform medium, first
//! order and with a small constant elsewhere.
//!
//! - [`VelocityGrid`]: the Vp/Vs grid (`TWH14` files).
//! - [`march`]: the solver on a [`MarchGrid`].
//! - [`build_station`]: one station's P and S [`Table`]s ([`StationTables`]).
//! - [`TableCache`]: builds in parallel and keeps tables on disk, in a format
//!   interchangeable with gdms-eq's; [`TableSet`] holds the result.
//!
//! The travel-time model over these tables, with derivatives and the 1-D
//! fallback, is [`crate::Model3D`].

mod frame;
mod io;
mod march;
mod model;
mod table;

pub use frame::{EARTH_KM, Frame, flat_slow, flatten, unflatten};
pub use io::{
    TABLE_FILE_MAGIC, TABLE_FILE_VERSION, TableCache, TableFileHeader, TableHead,
    load_station_tables, save_station_tables, station_tables_from_bytes,
};
pub use march::{MarchGrid, march};
pub use model::{MODEL_MAGIC, VelocityGrid};
pub use table::{
    BuildParams, DEFAULT_MARCH_H, Domain, Station3D, StationTables, Table, TableSet, build_station,
};
