//! Tsunami simulation.
//!
//! A run goes through these steps:
//!
//! 1. A [`fault`] (or several) from a hypocentre, a magnitude and a mechanism;
//!    what the user leaves out comes from a scaling relation ([`scaling`]).
//! 2. The deformation of the sea floor ([`okada`]) and the initial sea surface
//!    ([`surface`]).
//! 3. The bathymetry ([`bathymetry`]) on one grid or several nested ones
//!    ([`grid`]).
//! 4. A solver of the shallow-water equations ([`solver`]).
//! 5. The results ([`outcome`]): highest water, arrival, currents, time series
//!    and the coast ([`coast`]).
//!
//! `travel_time` tells from the depth alone when a wave can arrive at the earliest.
//!
//! [`setup`] holds what was asked and every value that was used.
//!
//! The solvers are this project's own code, written from the published
//! descriptions of the schemes. They are not the original programs, and a name
//! such as "TUNAMI-N2" says which scheme is used, not whose program ran.
//!
//! Units: metres, seconds, degrees, unless a name says otherwise. Depth is
//! positive down and negative on land. Elevation of the surface is above the
//! still water level.

pub mod bathymetry;
pub mod coast;
pub mod error;
pub mod fault;
pub mod grid;
pub mod model;
pub mod okada;
pub mod outcome;
mod pack;
pub mod resolve;
pub mod run;
pub mod scaling;
pub mod setup;
pub mod slab;
pub mod solver;
pub mod surface;
#[cfg(test)]
mod testing;
mod travel_time;
pub mod world;

pub use error::Error;
pub use fault::{Fault, FaultReference};
pub use grid::{Field, Geometry, Grid};
pub use model::{Model, ModelId};
pub use outcome::{Outcome, Progress, Stage};
pub use resolve::resolve;
pub use run::run;
pub use setup::{Request, Setup};
pub use world::World;
