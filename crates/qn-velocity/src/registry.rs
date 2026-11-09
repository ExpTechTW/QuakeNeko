//! The models bundled with QuakeNeko (`assets/velocity/`), by name. Files
//! are read from a directory the caller gives; nothing is hard-coded.

use std::path::Path;
use std::sync::Arc;

use crate::error::VelocityError;
use crate::layered::{LayeredModel, SWARM_DEFAULT_VPVS};
use crate::model3d::Model3D;
use crate::terms::StationTerms;
use crate::tt3d::{BuildParams, Station3D, TableCache, VelocityGrid};

/// The static station terms file in the velocity directory.
pub const STATION_TERMS_FILE: &str = "station_terms.csv";
/// The optional source-specific station terms file.
pub const SSST_FILE: &str = "station_terms_ssst.csv";

/// A bundled velocity model.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BundledModel {
    /// gdms-server's regional Taiwan crust (Moho 33 km).
    Taiwan1D,
    /// The horizontal average of TW-PS-H14 as layers.
    TaiwanH14_1D,
    /// Swarm's HYPO71 default crustal model, Vp/Vs 1.73.
    SwarmDefault,
    /// TW-PS-H14 per-station 3-D tables, with the H14 1-D model outside them.
    TwPsH14_3D,
}

impl BundledModel {
    /// Every bundled model.
    pub const ALL: [BundledModel; 4] = [
        Self::Taiwan1D,
        Self::TaiwanH14_1D,
        Self::SwarmDefault,
        Self::TwPsH14_3D,
    ];

    /// The display name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Taiwan1D => "Taiwan 1-D",
            Self::TaiwanH14_1D => "Taiwan H14 1-D",
            Self::SwarmDefault => "Swarm default",
            Self::TwPsH14_3D => "TW-PS-H14 3-D",
        }
    }

    /// The model file in the velocity directory.
    pub fn file_name(self) -> &'static str {
        match self {
            Self::Taiwan1D => "taiwan_1d.vel",
            Self::TaiwanH14_1D => "taiwan_h14_1d.vel",
            Self::SwarmDefault => "swarm_default.txt",
            Self::TwPsH14_3D => "tw_ps_h14.bin",
        }
    }

    /// The model named `s` (its display name or file stem, any case).
    pub fn from_name(s: &str) -> Option<Self> {
        let s = s.trim();
        Self::ALL.into_iter().find(|m| {
            let stem = m.file_name().split('.').next().unwrap_or_default();
            m.name().eq_ignore_ascii_case(s) || stem.eq_ignore_ascii_case(s)
        })
    }

    /// Whether this is the 3-D model.
    pub fn is_3d(self) -> bool {
        self == Self::TwPsH14_3D
    }

    /// The 1-D model, named [`name`](Self::name). For the 3-D model, its 1-D
    /// fallback, "Taiwan H14 1-D".
    pub fn load_layered(self, velocity_dir: &Path) -> Result<LayeredModel, VelocityError> {
        match self {
            Self::SwarmDefault => Ok(LayeredModel::load_swarm(
                velocity_dir.join(self.file_name()),
                SWARM_DEFAULT_VPVS,
            )?
            .with_name(self.name())),
            Self::TwPsH14_3D => Self::TaiwanH14_1D.load_layered(velocity_dir),
            _ => {
                Ok(LayeredModel::load_vel(velocity_dir.join(self.file_name()))?
                    .with_name(self.name()))
            }
        }
    }

    /// The 3-D velocity grid (only for [`TwPsH14_3D`](Self::TwPsH14_3D)).
    pub fn load_grid(self, velocity_dir: &Path) -> Result<VelocityGrid, VelocityError> {
        if !self.is_3d() {
            return Err(VelocityError::InvalidModel(format!(
                "{} is not a 3-D model",
                self.name()
            )));
        }
        VelocityGrid::load(velocity_dir.join(self.file_name()))
    }
}

/// A table cache for TW-PS-H14 in `cache_dir`.
pub fn table_cache(
    velocity_dir: &Path,
    cache_dir: &Path,
    params: BuildParams,
) -> Result<TableCache, VelocityError> {
    let grid = BundledModel::TwPsH14_3D.load_grid(velocity_dir)?;
    Ok(TableCache::new(cache_dir, Arc::new(grid), params))
}

/// The TW-PS-H14 3-D model for `stations`: their tables loaded from
/// `cache_dir` or built (in parallel, ~10 s per station with the default
/// domain), the H14 1-D model for everything else.
pub fn load_3d(
    velocity_dir: &Path,
    cache_dir: &Path,
    stations: &[Station3D],
    params: BuildParams,
) -> Result<Model3D<LayeredModel>, VelocityError> {
    let fallback = BundledModel::TwPsH14_3D.load_layered(velocity_dir)?;
    let tables = table_cache(velocity_dir, cache_dir, params)?.ensure(stations);
    Ok(Model3D::new(
        BundledModel::TwPsH14_3D.name(),
        tables,
        fallback,
    ))
}

/// The bundled station terms: [`STATION_TERMS_FILE`], plus [`SSST_FILE`]
/// when present.
pub fn load_station_terms(velocity_dir: &Path) -> Result<StationTerms, VelocityError> {
    let ssst = velocity_dir.join(SSST_FILE);
    StationTerms::load(
        velocity_dir.join(STATION_TERMS_FILE),
        ssst.is_file().then_some(ssst.as_path()),
    )
}
