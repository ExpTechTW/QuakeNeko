//! Which equations a grid solves, and the depth they feel.

use super::layout::{Layout, Window};
use super::nest;
use super::real::Real;
use crate::solver::{Level, Options};

/// Ground of cells that take no part, as a depth, m.
const FAR_ABOVE_M: f32 = -1e5;

/// The equations of a grid.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Physics {
    /// Water shallower than `min_depth_m` is taken for that deep.
    Linear,
    Nonlinear {
        dispersive: bool,
        /// Higher land is left out.
        land_m: f64,
    },
}

impl Physics {
    pub fn is_nonlinear(self) -> bool {
        matches!(self, Self::Nonlinear { .. })
    }

    pub fn is_dispersive(self) -> bool {
        matches!(
            self,
            Self::Nonlinear {
                dispersive: true,
                ..
            }
        )
    }

    /// Time a cell takes, relative to linear waves.
    pub fn cost(self) -> f64 {
        match self {
            Self::Linear => 1.0,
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
        Physics::Linear => {
            for d in &mut depth {
                *d = if *d > 0.0 { d.max(least) } else { land };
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
