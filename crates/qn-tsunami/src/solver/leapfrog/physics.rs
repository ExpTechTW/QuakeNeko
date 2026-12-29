//! Which equations a grid solves, and the depth they feel.

use super::dispersion::Terms;
use super::layout::{Layout, Window};
use super::nest;
use super::real::Real;
use crate::solver::{Level, Options};

/// Ground of cells that take no part, as a depth, m.
const FAR_ABOVE_M: f32 = -1e5;

/// The equations of a grid.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Physics {
    Linear {
        /// Cells shallower than `min_depth_m` are land; if not, they are deepened.
        shallow_is_land: bool,
        /// See [`Terms::Missing`].
        improved: bool,
    },
    Nonlinear {
        comcot_land: bool,
        dispersive: bool,
        /// Higher land is left out.
        land_m: f64,
    },
}

impl Physics {
    pub fn is_nonlinear(self) -> bool {
        matches!(self, Self::Nonlinear { .. })
    }

    /// Whether a cell of this depth is water to these equations. Where it is not,
    /// nothing moves but what floods it.
    pub fn is_sea(self, depth_m: f32, options: &Options) -> bool {
        let shallow_is_land = matches!(
            self,
            Self::Linear {
                shallow_is_land: true,
                ..
            }
        );
        depth_m > 0.0 && !(shallow_is_land && depth_m < options.min_depth_m as f32)
    }

    pub fn terms(self) -> Option<Terms> {
        match self {
            Self::Linear { improved: true, .. } => Some(Terms::Missing),
            Self::Nonlinear {
                dispersive: true, ..
            } => Some(Terms::Whole),
            _ => None,
        }
    }

    /// Time a cell takes, relative to linear waves.
    pub fn cost(self) -> f64 {
        match self {
            Self::Linear {
                improved: false, ..
            } => 1.0,
            Self::Linear { improved: true, .. } => 2.5,
            Self::Nonlinear {
                dispersive: false, ..
            } => 3.0,
            Self::Nonlinear {
                dispersive: true, ..
            } => 5.0,
        }
    }
}

/// The depth the waves of a grid feel, with ghost cells; 0 or less is land.
/// `holes` are the parts that finer grids cover.
pub fn felt_depth<T: Real>(
    level: &Level,
    physics: Physics,
    options: &Options,
    holes: &[Window],
) -> Vec<T> {
    let layout = Layout::new(&level.depth.grid);
    let least = options.min_depth_m as f32;
    let mut depth = level.depth.data.clone();
    let mut land = -1.0;
    match physics {
        Physics::Linear { .. } => {
            for d in &mut depth {
                *d = if physics.is_sea(*d, options) {
                    d.max(least)
                } else {
                    -1.0
                };
            }
        }
        Physics::Nonlinear { land_m, .. } => {
            land = FAR_ABOVE_M;
            for d in &mut depth {
                if f64::from(-*d) > land_m {
                    *d = land;
                }
            }
        }
    }
    for hole in holes {
        nest::hide_covered(&mut depth, layout.nx, hole, land);
    }
    layout.pad(&depth, f64::from(land))
}
