//! The models of the bundled travel-time catalogue ([`Catalog::bundled`],
//! `assets/traveltime`), as handles. What a model is — its name, file,
//! format, fallback, station terms, validity and roles — comes from the
//! manifest; the files are read from a directory the caller gives.

use std::fmt;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::Arc;

use crate::catalog::{Catalog, Kind, ModelEntry, Role, Scope, ValidityBox};
use crate::depth_phases::DepthPhaseTable;
use crate::error::VelocityError;
use crate::global::GlobalTravelTimes;
use crate::layered::LayeredModel;
use crate::terms::StationTerms;
use crate::tt3d::{BuildParams, TableCache, VelocityGrid};

/// A model of the bundled catalogue. Two handles are equal when they name
/// the same model (its id).
#[derive(Clone, Copy)]
pub struct BundledModel(&'static ModelEntry);

impl PartialEq for BundledModel {
    fn eq(&self, other: &Self) -> bool {
        self.0.id == other.0.id
    }
}

impl Eq for BundledModel {}

impl Hash for BundledModel {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.id.hash(state);
    }
}

impl fmt::Debug for BundledModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "BundledModel({:?})", self.0.id)
    }
}

impl BundledModel {
    /// Every bundled model, in manifest order.
    pub fn all() -> impl Iterator<Item = Self> {
        Catalog::bundled().models().iter().map(Self)
    }

    /// The models a locate can be asked for ([`Catalog::locatable`]): every
    /// bundled model but the global tables.
    pub fn locatable() -> impl Iterator<Item = Self> {
        Catalog::bundled().locatable().map(Self)
    }

    /// The model with id `id`.
    pub fn get(id: &str) -> Option<Self> {
        Catalog::bundled().get(id).map(Self)
    }

    /// The model `s` names: its id or display name, in any case, trimmed.
    pub fn from_name(s: &str) -> Option<Self> {
        Catalog::bundled().find(s).map(Self)
    }

    /// The model with `role` (the bundled catalogue has every role).
    pub fn with_role(role: Role) -> Self {
        Self(
            Catalog::bundled()
                .with_role(role)
                .expect("the bundled catalogue has every role"),
        )
    }

    /// The stable id (settings, the page).
    pub fn id(self) -> &'static str {
        &self.0.id
    }

    /// The display name.
    pub fn name(self) -> &'static str {
        &self.0.name
    }

    /// The model's manifest entry.
    pub fn entry(self) -> &'static ModelEntry {
        self.0
    }

    /// The data format.
    pub fn kind(self) -> Kind {
        self.0.kind
    }

    /// Where it holds.
    pub fn scope(self) -> Scope {
        self.0.scope
    }

    /// Whether this is a 3-D model.
    pub fn is_3d(self) -> bool {
        self.0.is_3d()
    }

    /// Where a regional model holds; `None` for the others.
    pub fn validity(self) -> Option<&'static ValidityBox> {
        self.0.validity.as_ref()
    }

    /// The 1-D model a 3-D (or table) model falls back on.
    pub fn fallback(self) -> Option<Self> {
        self.0.fallback.as_deref().and_then(Self::get)
    }

    /// The 1-D model, named [`name`](Self::name); for a model of another kind
    /// its fallback's, named after the fallback ([`Catalog::layered`]).
    pub fn load_layered(self, velocity_dir: &Path) -> Result<LayeredModel, VelocityError> {
        Catalog::bundled().layered(self.0, velocity_dir)
    }

    /// The 3-D velocity grid (a [`Kind::Grid3d`] model only).
    pub fn load_grid(self, velocity_dir: &Path) -> Result<VelocityGrid, VelocityError> {
        self.0.load_grid(velocity_dir)
    }

    /// The first-arrival table (a [`Kind::Table`] model only).
    pub fn load_table(self, velocity_dir: &Path) -> Result<GlobalTravelTimes, VelocityError> {
        self.0.load_table(velocity_dir)
    }

    /// The depth-phase table (a [`Kind::DepthPhaseTable`] model only;
    /// [`DepthPhaseTable::bundled`] reads the bundled one once).
    pub fn load_depth_phases(self, velocity_dir: &Path) -> Result<DepthPhaseTable, VelocityError> {
        self.0.load_depth_phases(velocity_dir)
    }

    /// The model's station terms; `None` when it has none
    /// ([`ModelEntry::load_station_terms`]).
    pub fn load_station_terms(
        self,
        velocity_dir: &Path,
    ) -> Result<Option<StationTerms>, VelocityError> {
        self.0.load_station_terms(velocity_dir)
    }
}

/// A table cache in `cache_dir` for `model`'s 3-D grid, read from
/// `velocity_dir`.
pub fn table_cache(
    model: BundledModel,
    velocity_dir: &Path,
    cache_dir: &Path,
    params: BuildParams,
) -> Result<TableCache, VelocityError> {
    let grid = model.load_grid(velocity_dir)?;
    Ok(TableCache::new(cache_dir, Arc::new(grid), params))
}
