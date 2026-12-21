//! The travel-time catalogue: one manifest, `catalog.toml`, describing every
//! velocity model and travel-time table in a directory — its id and display
//! name, where it holds, its data format and file, its station terms, the
//! 1-D model it falls back on, what the app uses it for, and where it comes
//! from — and the one loading path driven by it.
//!
//! QuakeNeko's own catalogue is `assets/traveltime` (its README lists every
//! model), compiled in as [`Catalog::bundled`]. The data files are read from
//! a directory the caller gives (the source tree, or the copy the app
//! extracts), gzip or plain ([`crate::gz`]). What loads a model is its
//! [`Kind`], never its name: [`Catalog::layered`] gives any model's 1-D model
//! (its own layers, its fallback's, or its velocity profile cut into layers),
//! [`ModelEntry::load_grid`] a 3-D grid, [`ModelEntry::load_table`] a
//! first-arrival table (in QuakeNeko's format or JMA's, [`Format`]),
//! [`ModelEntry::load_depth_phases`] a table of teleseismic depth phases
//! ([`DepthPhaseTable`]), [`ModelEntry::load_profile`] the 1-D velocity
//! profile a table goes with ([`VelocityProfile`]), and
//! [`ModelEntry::load_station_terms`] its station terms. The app finds the
//! models it needs by [`Role`].
//!
//! Adding a model is its data file and an entry; a data format the catalogue
//! does not read yet is also a [`Kind`] and its loader here.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

use serde::Deserialize;

use crate::depth_phases::DepthPhaseTable;
use crate::error::VelocityError;
use crate::global::GlobalTravelTimes;
use crate::layered::LayeredModel;
use crate::profile::{ProfileFormat, VelocityProfile};
use crate::terms::StationTerms;
use crate::tt3d::VelocityGrid;

/// The manifest's file name in a catalogue directory.
pub const CATALOG_FILE: &str = "catalog.toml";

/// The optional source-specific station terms, looked for beside a model's
/// static station terms file.
pub const SSST_FILE: &str = "station_terms_ssst.csv";

/// The bundled manifest, `assets/traveltime/catalog.toml` ([`Catalog::bundled`]).
pub const BUNDLED_CATALOG: &str = include_str!("../../../assets/traveltime/catalog.toml");

/// Where a model holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    /// The whole Earth (a global table).
    Global,
    /// One region, inside its [`ModelEntry::validity`].
    Regional,
    /// No particular place (a generic crust).
    Generic,
}

impl fmt::Display for Scope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Scope::Global => "global",
            Scope::Regional => "regional",
            Scope::Generic => "generic",
        })
    }
}

/// A model's data format, which picks its loader.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// 1-D flat layers ([`LayeredModel`]), in the file's [`Format`]
    /// ([`Format::Vel`] or [`Format::Swarm`]).
    Layers,
    /// First-arrival P and S times on a distance–depth grid
    /// ([`GlobalTravelTimes`]), in the file's [`Format`] ([`Format::Qn`] or
    /// [`Format::Jma`]); a regional table also has a 1-D model, its
    /// `fallback` or its velocity `profile` cut into layers.
    Table,
    /// A 3-D Vp/Vs grid in the `TWH14` format ([`VelocityGrid`]), located in
    /// through per-station tables built from it, with a 1-D fallback.
    Grid3d,
    /// Teleseismic depth phases: P, pP and sP times on a distance–depth
    /// grid ([`DepthPhaseTable`]); a global model, not located in, with no
    /// fallback.
    DepthPhaseTable,
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Kind::Layers => "layers",
            Kind::Table => "table",
            Kind::Grid3d => "grid3d",
            Kind::DepthPhaseTable => "depth_phase_table",
        })
    }
}

/// How a model's data file is written (the entry's `format`; each kind has
/// a default, [`ModelEntry::format`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    /// [`Kind::Layers`], the default: HYPO71-style `top vp [vs]` lines
    /// ([`LayeredModel::from_vel_str`]).
    Vel,
    /// [`Kind::Layers`]: Swarm's `vp top` lines, Vs = Vp /
    /// [`ModelEntry::vpvs`] ([`LayeredModel::from_swarm_str`]).
    Swarm,
    /// [`Kind::Table`], the default: QuakeNeko's table text, written by the
    /// table generator ([`GlobalTravelTimes::parse`]).
    Qn,
    /// [`Kind::Table`]: a JMA travel-time table
    /// ([`GlobalTravelTimes::parse_jma`]); the entry's `profile` (JMA's
    /// velocity structure) gives the upper crust a station's height is added
    /// through.
    Jma,
}

impl fmt::Display for Format {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Format::Vel => "vel",
            Format::Swarm => "swarm",
            Format::Qn => "qn",
            Format::Jma => "jma",
        })
    }
}

/// What the app uses a model for; each role is on at most one model, and the
/// bundled catalogue has every one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// The model a locate uses unless another is chosen, and the monitor's
    /// 1-D model.
    Default,
    /// The 3-D model whose station tables are built in the background, which
    /// the monitor associates in once some are ready.
    Tables,
    /// The global table the review desk locates in beside the chosen model.
    DeskGlobal,
    /// The global table of the monitor's teleseismic sentinel.
    Teleseism,
    /// The global table of teleseismic depth phases (pP, sP) a focal depth
    /// is measured with ([`DepthPhaseTable`]).
    DepthPhases,
}

impl Role {
    /// Every role.
    pub const ALL: [Role; 5] = [
        Self::Default,
        Self::Tables,
        Self::DeskGlobal,
        Self::Teleseism,
        Self::DepthPhases,
    ];
}

impl fmt::Display for Role {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Role::Default => "default",
            Role::Tables => "tables",
            Role::DeskGlobal => "desk_global",
            Role::Teleseism => "teleseism",
            Role::DepthPhases => "depth_phases",
        })
    }
}

/// Where a regional model holds, as its entry states it: a latitude–longitude
/// box, how far beyond it a station still belongs to the network the model
/// describes, and how far beyond it a source is within reach.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ValidityBox {
    /// Southern and northern edges, degrees.
    pub lat: [f64; 2],
    /// Western and eastern edges, degrees.
    pub lon: [f64; 2],
    /// Degrees of latitude and longitude.
    pub station_margin_deg: f64,
    /// Km.
    pub source_reach_km: f64,
}

/// One model of a catalogue.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelEntry {
    /// The stable key settings and the page use.
    pub id: String,
    /// The display name; the locator reports it as an origin's model.
    pub name: String,
    /// Where it holds.
    pub scope: Scope,
    /// Where it belongs: `global`, `taiwan`, … (`generic` for no place).
    pub region: String,
    /// The data format.
    pub kind: Kind,
    /// The data file, a `/`-separated path in the catalogue directory.
    pub file: String,
    /// How the data file is written; `None`: the kind's default
    /// ([`Self::format`]).
    #[serde(default)]
    pub format: Option<Format>,
    /// Vp/Vs of a [`Format::Swarm`] file.
    #[serde(default)]
    pub vpvs: Option<f64>,
    /// A [`Kind::Table`] model's 1-D velocity profile, a path in the
    /// catalogue directory: the structure the table was computed in
    /// ([`Self::load_profile`]).
    #[serde(default)]
    pub profile: Option<String>,
    /// How [`Self::profile`] is written.
    #[serde(default)]
    pub profile_format: Option<ProfileFormat>,
    /// Static station terms (`station,p,s[,loc]`), a path in the catalogue
    /// directory.
    #[serde(default)]
    pub station_terms: Option<String>,
    /// The id of the [`Kind::Layers`] model a [`Kind::Grid3d`] or
    /// [`Kind::Table`] model falls back on and associates in (a table with a
    /// [`Self::profile`] may instead use the profile, cut into layers).
    #[serde(default)]
    pub fallback: Option<String>,
    /// Where a regional model holds (required for them, absent otherwise).
    #[serde(default)]
    pub validity: Option<ValidityBox>,
    /// What the app uses it for.
    #[serde(default)]
    pub roles: Vec<Role>,
    /// Where the data come from and how the file was made.
    pub source: String,
    /// The terms the data are used under.
    pub licence: String,
    /// What to cite.
    pub citation: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    #[serde(default)]
    model: Vec<ModelEntry>,
}

/// A catalogue: every model its manifest describes, in manifest order.
#[derive(Clone, Debug, PartialEq)]
pub struct Catalog {
    models: Vec<ModelEntry>,
}

impl Catalog {
    /// Parses and checks a manifest; `origin` names it in errors. Ids are
    /// unique lowercase keys (`a-z`, `0-9`, `_`), no id or name stands for two
    /// models (matched in any case), paths stay inside the catalogue, each
    /// kind has what it needs (a 3-D model its 1-D fallback, a regional
    /// table a fallback or a profile, a JMA table its profile, a Swarm file
    /// its Vp/Vs; a depth-phase table is global and has no fallback),
    /// regional models carry a validity box and only they do, and each role
    /// is on one fitting model.
    pub fn parse(text: &str, origin: &str) -> Result<Self, VelocityError> {
        let manifest: Manifest =
            toml::from_str(text).map_err(|e| VelocityError::Catalog(format!("{origin}: {e}")))?;
        let catalog = Self {
            models: manifest.model,
        };
        catalog
            .check()
            .map_err(|msg| VelocityError::Catalog(format!("{origin}: {msg}")))?;
        Ok(catalog)
    }

    /// Reads the manifest of the catalogue in `dir` ([`CATALOG_FILE`]).
    pub fn load(dir: &Path) -> Result<Self, VelocityError> {
        let path = dir.join(CATALOG_FILE);
        let text = crate::gz::read_to_string(&path)?;
        Self::parse(&text, &path.display().to_string())
    }

    /// The bundled catalogue ([`BUNDLED_CATALOG`]), parsed once.
    ///
    /// # Panics
    ///
    /// When the bundled manifest is invalid or lacks a [`Role`]: it is
    /// compiled in, and the crate's tests parse it.
    pub fn bundled() -> &'static Catalog {
        static BUNDLED: OnceLock<Catalog> = OnceLock::new();
        BUNDLED.get_or_init(|| {
            let c = Catalog::parse(BUNDLED_CATALOG, "assets/traveltime/catalog.toml")
                .unwrap_or_else(|e| panic!("{e}"));
            for role in Role::ALL {
                assert!(
                    c.with_role(role).is_some(),
                    "assets/traveltime/catalog.toml: no model has the role {role}"
                );
            }
            c
        })
    }

    /// Every model, in manifest order.
    pub fn models(&self) -> &[ModelEntry] {
        &self.models
    }

    /// The model with id `id`.
    pub fn get(&self, id: &str) -> Option<&ModelEntry> {
        self.models.iter().find(|m| m.id == id)
    }

    /// The model `s` names: its id or display name, in any case, trimmed.
    pub fn find(&self, s: &str) -> Option<&ModelEntry> {
        let s = s.trim();
        self.models
            .iter()
            .find(|m| m.id.eq_ignore_ascii_case(s) || m.name.eq_ignore_ascii_case(s))
    }

    /// The model with `role`.
    pub fn with_role(&self, role: Role) -> Option<&ModelEntry> {
        self.models.iter().find(|m| m.roles.contains(&role))
    }

    /// The models a locate can be asked for: every one that is not global
    /// (the global tables are reached through their roles).
    pub fn locatable(&self) -> impl Iterator<Item = &ModelEntry> {
        self.models.iter().filter(|m| m.scope != Scope::Global)
    }

    /// Every file the catalogue reads (data files, profiles and station
    /// terms), once each, in manifest order.
    pub fn files(&self) -> Vec<&str> {
        let mut seen = HashSet::new();
        self.models
            .iter()
            .flat_map(|m| {
                std::iter::once(m.file.as_str())
                    .chain(m.profile.as_deref())
                    .chain(m.station_terms.as_deref())
            })
            .filter(|f| seen.insert(*f))
            .collect()
    }

    /// The 1-D model of `entry`: its own layers; for a model of another
    /// kind its fallback's (named after the fallback), or else its velocity
    /// profile cut into layers ([`VelocityProfile::layered`], named
    /// `"<name> 1-D"`).
    pub fn layered(&self, entry: &ModelEntry, dir: &Path) -> Result<LayeredModel, VelocityError> {
        if entry.kind == Kind::Layers {
            return entry.load_layers(dir);
        }
        let Some(id) = &entry.fallback else {
            if let Some(profile) = entry.load_profile(dir)? {
                return profile.layered(format!("{} 1-D", entry.name));
            }
            return Err(VelocityError::InvalidModel(format!(
                "{} has no 1-D model",
                entry.name
            )));
        };
        let fallback = self.get(id).ok_or_else(|| {
            VelocityError::Catalog(format!("{}: no fallback model {id:?}", entry.id))
        })?;
        fallback.load_layers(dir)
    }

    fn check(&self) -> Result<(), String> {
        let mut ids = HashSet::new();
        // Every id and name, lowercased, to the model it stands for.
        let mut keys: HashMap<String, &str> = HashMap::new();
        let mut roles: HashMap<Role, &str> = HashMap::new();
        for m in &self.models {
            let id = m.id.as_str();
            if id.is_empty()
                || !id
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
            {
                return Err(format!(
                    "model id {id:?} is not a lowercase key (a-z, 0-9, _)"
                ));
            }
            if !ids.insert(id) {
                return Err(format!("two models have the id {id:?}"));
            }
            if m.name.trim().is_empty() || m.name.trim() != m.name {
                return Err(format!("{id}: name {:?} is empty or padded", m.name));
            }
            for key in [m.id.to_ascii_lowercase(), m.name.to_ascii_lowercase()] {
                if let Some(other) = keys.insert(key.clone(), id)
                    && other != id
                {
                    return Err(format!("{key:?} names both {other} and {id}"));
                }
            }
            if m.region.trim().is_empty() {
                return Err(format!("{id}: no region"));
            }
            if m.scope == Scope::Global && m.region != "global" {
                return Err(format!("{id}: a global model's region is \"global\""));
            }
            check_path(&m.file).map_err(|e| format!("{id}: file {:?}: {e}", m.file))?;
            if let Some(t) = &m.station_terms {
                check_path(t).map_err(|e| format!("{id}: station_terms {t:?}: {e}"))?;
            }
            if let Some(p) = &m.profile {
                check_path(p).map_err(|e| format!("{id}: profile {p:?}: {e}"))?;
            }
            m.check_kind()?;
            m.check_profile()?;
            m.check_fallback(self)?;
            match (m.scope, &m.validity) {
                (Scope::Regional, None) => {
                    return Err(format!("{id}: a regional model needs a validity box"));
                }
                (Scope::Regional, Some(v)) => {
                    check_validity(v).map_err(|e| format!("{id}: validity: {e}"))?
                }
                (_, Some(_)) => {
                    return Err(format!("{id}: only a regional model has a validity box"));
                }
                (_, None) => {}
            }
            for &role in &m.roles {
                if let Some(other) = roles.insert(role, id) {
                    return Err(format!("the role {role} is on both {other} and {id}"));
                }
                m.check_role(role)?;
            }
            for (what, v) in [
                ("source", &m.source),
                ("licence", &m.licence),
                ("citation", &m.citation),
            ] {
                if v.trim().is_empty() {
                    return Err(format!("{id}: no {what}"));
                }
            }
        }
        Ok(())
    }
}

impl ModelEntry {
    /// The data file in the catalogue directory `dir`.
    pub fn path(&self, dir: &Path) -> PathBuf {
        dir.join(&self.file)
    }

    /// Whether the model has `role`.
    pub fn has_role(&self, role: Role) -> bool {
        self.roles.contains(&role)
    }

    /// Whether this is a 3-D model ([`Kind::Grid3d`]).
    pub fn is_3d(&self) -> bool {
        self.kind == Kind::Grid3d
    }

    /// How the data file is written: the entry's `format`, or its kind's
    /// default ([`Format::Vel`] for layers, [`Format::Qn`] for tables;
    /// `None` for a 3-D grid or a depth-phase table, which have one format
    /// each).
    pub fn format(&self) -> Option<Format> {
        match (self.format, self.kind) {
            (Some(f), _) => Some(f),
            (None, Kind::Layers) => Some(Format::Vel),
            (None, Kind::Table) => Some(Format::Qn),
            (None, Kind::Grid3d | Kind::DepthPhaseTable) => None,
        }
    }

    /// The model's own layers ([`Kind::Layers`] only), named [`Self::name`]
    /// (any model's 1-D model: [`Catalog::layered`]).
    pub fn load_layers(&self, dir: &Path) -> Result<LayeredModel, VelocityError> {
        self.expect(Kind::Layers)?;
        let path = self.path(dir);
        let text = crate::gz::read_to_string(&path)?;
        let origin = path.display().to_string();
        let model = match self.format() {
            Some(Format::Swarm) => {
                let vpvs = self.vpvs.ok_or_else(|| {
                    VelocityError::Catalog(format!("{}: a Swarm model needs vpvs", self.id))
                })?;
                LayeredModel::from_swarm_str(origin, &text, vpvs)?
            }
            _ => LayeredModel::from_vel_str(origin, &text)?,
        };
        Ok(model.with_name(&self.name))
    }

    /// The model's 1-D velocity profile ([`Self::profile`]); `None` for a
    /// model without one.
    pub fn load_profile(&self, dir: &Path) -> Result<Option<VelocityProfile>, VelocityError> {
        let (Some(file), Some(format)) = (&self.profile, self.profile_format) else {
            return Ok(None);
        };
        VelocityProfile::load(dir.join(file), format).map(Some)
    }

    /// The 3-D grid ([`Kind::Grid3d`] only).
    pub fn load_grid(&self, dir: &Path) -> Result<VelocityGrid, VelocityError> {
        self.expect(Kind::Grid3d)?;
        VelocityGrid::load(self.path(dir))
    }

    /// The first-arrival table ([`Kind::Table`] only), read from the
    /// catalogue directory `dir` ([`Self::parse_table`]).
    pub fn load_table(&self, dir: &Path) -> Result<GlobalTravelTimes, VelocityError> {
        self.expect(Kind::Table)?;
        let path = self.path(dir);
        let text = crate::gz::read_to_string(&path)?;
        // Only a JMA table reads its profile.
        let profile = match (&self.profile, self.format()) {
            (Some(file), Some(Format::Jma)) => {
                let path = dir.join(file);
                Some((
                    crate::gz::read_to_string(&path)?,
                    path.display().to_string(),
                ))
            }
            _ => None,
        };
        let profile = profile.as_ref().map(|(t, o)| (t.as_str(), o.as_str()));
        self.parse_table(&text, &path.display().to_string(), profile)
    }

    /// The first-arrival table ([`Kind::Table`] only) from the text of its
    /// file (`origin` names it in errors), in its [`Format`]: a JMA table
    /// is named [`Self::name`] and takes the surface velocities of its
    /// profile, `profile` = (text, origin), for the station-height term
    /// (other tables ignore `profile`).
    pub fn parse_table(
        &self,
        text: &str,
        origin: &str,
        profile: Option<(&str, &str)>,
    ) -> Result<GlobalTravelTimes, VelocityError> {
        self.expect(Kind::Table)?;
        if self.format() != Some(Format::Jma) {
            return GlobalTravelTimes::parse(text, origin);
        }
        let table = GlobalTravelTimes::parse_jma(text, origin, &self.name)?;
        let (Some((profile, profile_origin)), Some(format)) = (profile, self.profile_format) else {
            return Err(VelocityError::Catalog(format!(
                "{}: a JMA table needs its profile",
                self.id
            )));
        };
        let (vp, vs) = VelocityProfile::parse(profile, profile_origin, format)?.surface();
        table.with_surface_velocity(vp, vs).ok_or_else(|| {
            VelocityError::InvalidModel(format!("{}: surface velocities {vp} {vs}", self.id))
        })
    }

    /// The depth-phase table ([`Kind::DepthPhaseTable`] only), read from
    /// the catalogue directory `dir` ([`Self::parse_depth_phases`]).
    pub fn load_depth_phases(&self, dir: &Path) -> Result<DepthPhaseTable, VelocityError> {
        self.expect(Kind::DepthPhaseTable)?;
        let path = self.path(dir);
        let text = crate::gz::read_to_string(&path)?;
        self.parse_depth_phases(&text, &path.display().to_string())
    }

    /// The depth-phase table ([`Kind::DepthPhaseTable`] only) from the text
    /// of its file; `origin` names it in errors.
    pub fn parse_depth_phases(
        &self,
        text: &str,
        origin: &str,
    ) -> Result<DepthPhaseTable, VelocityError> {
        self.expect(Kind::DepthPhaseTable)?;
        DepthPhaseTable::parse(text, origin)
    }

    /// The model's static station terms, plus the source-specific ones of a
    /// [`SSST_FILE`] beside them when there is one; `None` for a model
    /// without station terms.
    pub fn load_station_terms(&self, dir: &Path) -> Result<Option<StationTerms>, VelocityError> {
        let Some(file) = &self.station_terms else {
            return Ok(None);
        };
        let path = dir.join(file);
        let ssst = path
            .parent()
            .map(|p| p.join(SSST_FILE))
            .filter(|p| p.is_file());
        StationTerms::load(&path, ssst.as_deref()).map(Some)
    }

    fn expect(&self, kind: Kind) -> Result<(), VelocityError> {
        if self.kind == kind {
            Ok(())
        } else {
            Err(VelocityError::InvalidModel(format!(
                "{} is a {} model, not {kind}",
                self.name, self.kind
            )))
        }
    }

    fn check_kind(&self) -> Result<(), String> {
        let id = &self.id;
        let fits = matches!(
            (self.kind, self.format),
            (_, None)
                | (Kind::Layers, Some(Format::Vel | Format::Swarm))
                | (Kind::Table, Some(Format::Qn | Format::Jma))
        );
        if !fits {
            let f = self.format.map_or(String::new(), |f| f.to_string());
            return Err(format!("{id}: format {f} is not for {} models", self.kind));
        }
        if self.kind == Kind::DepthPhaseTable && self.scope != Scope::Global {
            return Err(format!("{id}: a depth-phase table is global"));
        }
        match (self.format, self.vpvs) {
            (Some(Format::Swarm), Some(r)) if !(r.is_finite() && r > 1.0) => {
                Err(format!("{id}: vpvs {r} must be a number > 1"))
            }
            (Some(Format::Swarm), None) => Err(format!("{id}: a Swarm model needs vpvs")),
            (_, Some(_)) if self.format != Some(Format::Swarm) => {
                Err(format!("{id}: vpvs is for Swarm files only"))
            }
            _ => Ok(()),
        }
    }

    fn check_profile(&self) -> Result<(), String> {
        let id = &self.id;
        match (&self.profile, self.profile_format) {
            (None, None) if self.format == Some(Format::Jma) => {
                Err(format!("{id}: a JMA table needs its profile"))
            }
            (None, None) => Ok(()),
            (Some(_), Some(_)) if self.kind == Kind::Table => Ok(()),
            (Some(_), Some(_)) => Err(format!(
                "{id}: a profile is for table models, not {}",
                self.kind
            )),
            _ => Err(format!("{id}: profile and profile_format go together")),
        }
    }

    fn check_fallback(&self, catalog: &Catalog) -> Result<(), String> {
        let id = &self.id;
        match (&self.fallback, self.kind) {
            (None, Kind::Grid3d) => Err(format!("{id}: a 3-D model needs a 1-D fallback")),
            (None, Kind::Table) if self.scope == Scope::Regional && self.profile.is_none() => Err(
                format!("{id}: a regional table needs a 1-D model (a fallback or a profile)"),
            ),
            (None, _) => Ok(()),
            (Some(_), Kind::Layers) => Err(format!("{id}: a layers model has no fallback")),
            (Some(_), Kind::DepthPhaseTable) => {
                Err(format!("{id}: a depth-phase table has no fallback"))
            }
            (Some(f), _) => match catalog.get(f) {
                Some(m) if m.kind == Kind::Layers => Ok(()),
                Some(_) => Err(format!("{id}: fallback {f} is not a layers model")),
                None => Err(format!("{id}: no fallback model {f:?}")),
            },
        }
    }

    fn check_role(&self, role: Role) -> Result<(), String> {
        let id = &self.id;
        let fits = match role {
            Role::Default => {
                self.scope != Scope::Global
                    && (self.kind == Kind::Layers
                        || self.fallback.is_some()
                        || self.profile.is_some())
            }
            Role::Tables => self.kind == Kind::Grid3d,
            Role::DeskGlobal | Role::Teleseism => {
                self.kind == Kind::Table && self.scope == Scope::Global
            }
            Role::DepthPhases => self.kind == Kind::DepthPhaseTable && self.scope == Scope::Global,
        };
        if fits {
            Ok(())
        } else {
            Err(format!(
                "{id}: a {} {} model cannot have the role {role}",
                self.scope, self.kind
            ))
        }
    }
}

/// A relative path of plain components (no `..`, no root).
fn check_path(p: &str) -> Result<(), &'static str> {
    let path = Path::new(p);
    if p.is_empty() || p.contains('\\') {
        return Err("not a relative /-separated path");
    }
    if path.components().all(|c| matches!(c, Component::Normal(_))) {
        Ok(())
    } else {
        Err("must stay inside the catalogue directory")
    }
}

fn check_validity(v: &ValidityBox) -> Result<(), String> {
    let [s, n] = v.lat;
    let [w, e] = v.lon;
    let finite = [s, n, w, e, v.station_margin_deg, v.source_reach_km]
        .iter()
        .all(|x| x.is_finite());
    if !finite {
        return Err("values must be finite".into());
    }
    if !(-90.0 <= s && s < n && n <= 90.0) {
        return Err(format!("lat [{s}, {n}] is not a band within ±90°"));
    }
    if !(-180.0 <= w && w < e && e <= 180.0) {
        return Err(format!("lon [{w}, {e}] is not a span within ±180°"));
    }
    if v.station_margin_deg < 0.0 || v.source_reach_km < 0.0 {
        return Err("station_margin_deg and source_reach_km must be ≥ 0".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/traveltime");

    /// A valid one-model manifest with `extra` lines added to the entry.
    fn one(extra: &str) -> String {
        format!(
            "[[model]]\nid = \"m\"\nname = \"M\"\nscope = \"generic\"\nregion = \"generic\"\n\
             kind = \"layers\"\nfile = \"m.vel.gz\"\nsource = \"s\"\nlicence = \"l\"\n\
             citation = \"c\"\n{extra}"
        )
    }

    fn err(text: &str) -> String {
        Catalog::parse(text, "t.toml").unwrap_err().to_string()
    }

    #[test]
    fn the_bundled_manifest_parses_and_matches_the_directory() {
        let c = Catalog::bundled();
        assert_eq!(Catalog::load(Path::new(DIR)).unwrap(), *c);
        let ids: Vec<&str> = c.models().iter().map(|m| m.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "iasp91",
                "ak135",
                "ak135_depth_phases",
                "taiwan_1d",
                "taiwan_h14_1d",
                "tw_ps_h14",
                "jma2001",
                "jma2020a",
                "jma2020b",
                "jma2020c",
                "neic_wus",
                "neic_cus",
                "neic_ogs",
                "scsn_hk",
                "neic_cia",
                "ncs_india",
                "ncs_delhi",
                "ncs_chamoli",
                "swarm_default"
            ]
        );
        for f in c.files() {
            let path = Path::new(DIR).join(f);
            let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{f}: {e}"));
            assert!(crate::gz::is_gzip(&bytes), "{f} is not gzip");
            // Compressed as `gz::compress` does: compressing the contents
            // again gives the committed bytes.
            let plain = crate::gz::decompress(&bytes).unwrap();
            assert!(
                crate::gz::compress(&plain) == bytes,
                "{f}: not gz::compress's output"
            );
        }
        // 19 data files, 8 profiles and the one terms file the Taiwan
        // models share.
        assert_eq!(c.files().len(), 28);
        for m in c.models() {
            assert!(c.files().contains(&m.file.as_str()), "{}", m.id);
            if let Some(p) = &m.profile {
                assert!(c.files().contains(&p.as_str()), "{}", m.id);
            }
        }
        for role in Role::ALL {
            assert!(c.with_role(role).unwrap().has_role(role));
        }
        assert_eq!(c.with_role(Role::Default).unwrap().id, "taiwan_h14_1d");
        assert_eq!(c.with_role(Role::Tables).unwrap().id, "tw_ps_h14");
        assert_eq!(c.with_role(Role::DeskGlobal).unwrap().id, "ak135");
        assert_eq!(c.with_role(Role::Teleseism).unwrap().id, "iasp91");
        assert_eq!(
            c.with_role(Role::DepthPhases).unwrap().id,
            "ak135_depth_phases"
        );
        let names = Role::ALL.map(|r| r.to_string());
        assert_eq!(
            names,
            [
                "default",
                "tables",
                "desk_global",
                "teleseism",
                "depth_phases"
            ]
        );
    }

    #[test]
    fn lookups() {
        let c = Catalog::bundled();
        assert_eq!(c.get("ak135").unwrap().name, "AK135");
        assert!(c.get("AK135").is_none(), "get takes the exact id");
        assert_eq!(c.find(" ak135 ").unwrap().id, "ak135");
        assert_eq!(c.find("tw-ps-h14 3-d").unwrap().id, "tw_ps_h14");
        assert_eq!(c.find("TAIWAN_1D").unwrap().name, "Taiwan 1-D");
        assert!(c.find("nope").is_none());
        let locatable: Vec<&str> = c.locatable().map(|m| m.id.as_str()).collect();
        assert_eq!(
            locatable,
            [
                "taiwan_1d",
                "taiwan_h14_1d",
                "tw_ps_h14",
                "jma2001",
                "jma2020a",
                "jma2020b",
                "jma2020c",
                "neic_wus",
                "neic_cus",
                "neic_ogs",
                "scsn_hk",
                "neic_cia",
                "ncs_india",
                "ncs_delhi",
                "ncs_chamoli",
                "swarm_default"
            ]
        );
        assert_eq!(c.find("JMA2020A").unwrap().id, "jma2020a");
        assert_eq!(c.find("ncs chamoli").unwrap().id, "ncs_chamoli");
    }

    #[test]
    fn every_entry_loads_through_its_kind() {
        let c = Catalog::bundled();
        let dir = Path::new(DIR);
        for m in c.models() {
            match m.kind {
                Kind::Layers => {
                    let l = c.layered(m, dir).unwrap();
                    assert_eq!(l.name(), m.name);
                    assert!(m.load_grid(dir).is_err() && m.load_table(dir).is_err());
                }
                Kind::Grid3d => {
                    let g = m.load_grid(dir).unwrap();
                    assert_eq!(g.name(), "TW-PS-H14");
                    let fb = c.get(m.fallback.as_deref().unwrap()).unwrap();
                    assert_eq!(c.layered(m, dir).unwrap(), fb.load_layers(dir).unwrap());
                    assert!(m.load_layers(dir).is_err());
                }
                Kind::Table => {
                    let t = m.load_table(dir).unwrap();
                    assert_eq!(t.name(), m.name);
                    match m.load_profile(dir).unwrap() {
                        // Its 1-D model is its profile in layers, and the
                        // table's surface is the profile's.
                        Some(p) => {
                            assert_eq!(t.surface_velocity(), p.surface(), "{}", m.id);
                            let l = c.layered(m, dir).unwrap();
                            assert_eq!(l.name(), format!("{} 1-D", m.name));
                            assert_eq!(l, p.layered(format!("{} 1-D", m.name)).unwrap());
                        }
                        None => assert!(matches!(
                            c.layered(m, dir),
                            Err(VelocityError::InvalidModel(_))
                        )),
                    }
                    assert!(m.load_layers(dir).is_err() && m.load_grid(dir).is_err());
                    assert!(m.load_depth_phases(dir).is_err());
                }
                Kind::DepthPhaseTable => {
                    let t = m.load_depth_phases(dir).unwrap();
                    assert_eq!(t.name(), m.name);
                    assert_eq!(m.scope, Scope::Global);
                    assert!(m.load_table(dir).is_err() && m.load_layers(dir).is_err());
                    assert!(m.load_grid(dir).is_err() && m.load_profile(dir).unwrap().is_none());
                    assert!(matches!(
                        c.layered(m, dir),
                        Err(VelocityError::InvalidModel(_))
                    ));
                }
            }
            let terms = m.load_station_terms(dir).unwrap();
            assert_eq!(terms.is_some(), m.station_terms.is_some(), "{}", m.id);
        }
        let missing = Path::new("/nonexistent");
        let h14 = c.get("taiwan_h14_1d").unwrap();
        assert!(matches!(
            h14.load_layers(missing),
            Err(VelocityError::Io { .. })
        ));
        assert!(matches!(
            h14.load_station_terms(missing),
            Err(VelocityError::Io { .. })
        ));
    }

    #[test]
    fn formats_profiles_and_parsing_a_table() {
        let c = Catalog::bundled();
        let dir = Path::new(DIR);
        for (id, want) in [
            ("taiwan_1d", Some(Format::Vel)),
            ("swarm_default", Some(Format::Swarm)),
            ("iasp91", Some(Format::Qn)),
            ("neic_wus", Some(Format::Qn)),
            ("jma2001", Some(Format::Jma)),
            ("tw_ps_h14", None),
            ("ak135_depth_phases", None),
        ] {
            assert_eq!(c.get(id).unwrap().format(), want, "{id}");
        }
        let names = [Format::Vel, Format::Swarm, Format::Qn, Format::Jma].map(|f| f.to_string());
        assert_eq!(names, ["vel", "swarm", "qn", "jma"]);
        // The profile of a table; none for the others.
        assert!(c.get("ak135").unwrap().load_profile(dir).unwrap().is_none());
        let wus = c
            .get("neic_wus")
            .unwrap()
            .load_profile(dir)
            .unwrap()
            .unwrap();
        assert_eq!((wus.name(), wus.max_depth_km()), ("wus", 6371.0));
        let missing = c
            .get("jma2001")
            .unwrap()
            .load_profile(Path::new("/nonexistent"));
        assert!(matches!(missing, Err(VelocityError::Io { .. })));
        // A JMA table from its text takes its structure's surface
        // velocities; without the structure it is an error.
        let jma = c.get("jma2001").unwrap();
        let text = crate::gz::read_to_string(jma.path(dir)).unwrap();
        let file = jma.profile.as_deref().unwrap();
        let profile = crate::gz::read_to_string(dir.join(file)).unwrap();
        let t = jma.parse_table(&text, "t", Some((&profile, "p"))).unwrap();
        assert_eq!(t, jma.load_table(dir).unwrap());
        assert_eq!((t.name(), t.surface_velocity()), ("JMA2001", (4.8, 2.844)));
        assert!(matches!(
            jma.parse_table(&text, "t", None),
            Err(VelocityError::Catalog(_))
        ));
        // Another table ignores the profile; a non-table is an error.
        let ak = c.get("ak135").unwrap();
        let text = crate::gz::read_to_string(ak.path(dir)).unwrap();
        let with = ak.parse_table(&text, "t", Some(("junk", "p"))).unwrap();
        assert_eq!(with, ak.load_table(dir).unwrap());
        let layers = c.get("taiwan_1d").unwrap();
        assert!(matches!(
            layers.parse_table(&text, "t", None),
            Err(VelocityError::InvalidModel(_))
        ));
        // The depth-phase table from its text; only its kind parses it.
        let dp = c.get("ak135_depth_phases").unwrap();
        let text = crate::gz::read_to_string(dp.path(dir)).unwrap();
        let t = dp.parse_depth_phases(&text, "t").unwrap();
        assert_eq!(t, dp.load_depth_phases(dir).unwrap());
        assert!(matches!(
            ak.parse_depth_phases(&text, "t"),
            Err(VelocityError::InvalidModel(_))
        ));
        assert!(matches!(
            dp.parse_table(&text, "t", None),
            Err(VelocityError::InvalidModel(_))
        ));
        assert!(matches!(
            dp.load_depth_phases(Path::new("/nonexistent")),
            Err(VelocityError::Io { .. })
        ));
        assert_eq!(Kind::DepthPhaseTable.to_string(), "depth_phase_table");
    }

    #[test]
    fn manifest_errors() {
        assert!(Catalog::parse(&one(""), "t").is_ok());
        assert_eq!(Catalog::parse("", "t").unwrap().models().len(), 0);
        assert!(err("[[model]]\nid = \"m\"\n").contains("t.toml"));
        assert!(err(&one("colour = \"red\"")).contains("colour"));
        assert!(err(&one("kind2 = 1")).contains("kind2"));
        let two = format!("{}\n{}", one(""), one(""));
        assert!(err(&two).contains("two models"));
        let bad_id = one("").replace("id = \"m\"", "id = \"M x\"");
        assert!(err(&bad_id).contains("lowercase"));
        let clash = format!(
            "{}\n{}",
            one(""),
            one("").replace("id = \"m\"", "id = \"n\"")
        );
        assert!(err(&clash).contains("names both"), "{}", err(&clash));
        let up = one("").replace("m.vel.gz", "../m.vel.gz");
        assert!(err(&up).contains("inside"));
        let abs = one("").replace("m.vel.gz", "/m.vel.gz");
        assert!(err(&abs).contains("inside"));
        assert!(err(&one("vpvs = 1.73")).contains("Swarm files only"));
        assert!(err(&one("format = \"swarm\"")).contains("needs vpvs"));
        assert!(err(&one("format = \"swarm\"\nvpvs = 0.9")).contains("> 1"));
        assert!(Catalog::parse(&one("format = \"swarm\"\nvpvs = 1.73"), "t").is_ok());
        assert!(err(&one("fallback = \"m\"")).contains("no fallback"));
        let grid = one("").replace("\"layers\"", "\"grid3d\"");
        assert!(err(&grid).contains("1-D fallback"));
        let table = one("").replace("\"layers\"", "\"table\"");
        assert!(err(&format!("{table}format = \"swarm\"\nvpvs = 1.7")).contains("not for table"));
        assert!(err(&one("format = \"jma\"")).contains("not for layers"));
        assert!(err(&format!("{table}format = \"jma\"")).contains("needs its profile"));
        let profile = "profile = \"m.mod.gz\"\nprofile_format = \"neic\"";
        assert!(Catalog::parse(&format!("{table}{profile}"), "t").is_ok());
        assert!(Catalog::parse(&format!("{table}format = \"jma\"\n{profile}"), "t").is_ok());
        assert!(err(&one(profile)).contains("for table models, not layers"));
        assert!(err(&format!("{table}profile = \"m.mod.gz\"")).contains("go together"));
        assert!(err(&format!("{table}profile_format = \"jma\"")).contains("go together"));
        let outside = profile.replace("m.mod.gz", "../m.mod.gz");
        assert!(err(&format!("{table}{outside}")).contains("inside"));
        assert!(err(&format!("{table}profile_format = \"x\"")).contains("profile_format"));
        let regional = one("").replace("\"generic\"\nregion", "\"regional\"\nregion");
        assert!(err(&regional).contains("needs a validity box"));
        let vbox = "validity = { lat = [21.3, 26.1], lon = [119.0, 125.0], \
                    station_margin_deg = 1.0, source_reach_km = 900.0 }";
        assert!(Catalog::parse(&format!("{regional}{vbox}"), "t").is_ok());
        // A regional table needs a 1-D model: a fallback or a profile.
        let regional_table = format!("{}{vbox}\n", regional.replace("\"layers\"", "\"table\""));
        assert!(err(&regional_table).contains("needs a 1-D model"));
        assert!(Catalog::parse(&format!("{regional_table}{profile}"), "t").is_ok());
        let with_default = format!("{regional_table}{profile}\nroles = [\"default\"]");
        assert!(Catalog::parse(&with_default, "t").is_ok());
        assert!(err(&one(vbox)).contains("only a regional"));
        let flipped = vbox.replace("[21.3, 26.1]", "[26.1, 21.3]");
        assert!(err(&format!("{regional}{flipped}")).contains("lat"));
        let negative = vbox.replace("900.0", "-1.0");
        assert!(err(&format!("{regional}{negative}")).contains("≥ 0"));
        assert!(err(&one("roles = [\"tables\"]")).contains("tables"));
        assert!(err(&one("roles = [\"teleseism\"]")).contains("teleseism"));
        assert!(Catalog::parse(&one("roles = [\"default\"]"), "t").is_ok());
        let both = format!(
            "{}\n{}",
            one("roles = [\"default\"]"),
            one("roles = [\"default\"]")
                .replace("id = \"m\"", "id = \"n\"")
                .replace("name = \"M\"", "name = \"N\"")
        );
        assert!(err(&both).contains("on both"));
        let global = one("").replace(
            "\"generic\"\nregion = \"generic\"",
            "\"global\"\nregion = \"x\"",
        );
        assert!(err(&global).contains("global"));
        assert!(err(&one("").replace("citation = \"c\"", "citation = \" \"")).contains("citation"));
        // A depth-phase table: global, one format, no fallback, and the only
        // kind for the depth_phases role.
        let dp = one("").replace("\"layers\"", "\"depth_phase_table\"");
        assert!(err(&dp).contains("is global"));
        let dp = dp.replace(
            "\"generic\"\nregion = \"generic\"",
            "\"global\"\nregion = \"global\"",
        );
        assert!(Catalog::parse(&dp, "t").is_ok());
        assert!(Catalog::parse(&format!("{dp}roles = [\"depth_phases\"]"), "t").is_ok());
        assert!(err(&format!("{dp}format = \"qn\"")).contains("not for depth_phase_table"));
        let with_fallback = format!(
            "{dp}fallback = \"n\"\n{}",
            one("")
                .replace("id = \"m\"", "id = \"n\"")
                .replace("name = \"M\"", "name = \"N\"")
        );
        assert!(err(&with_fallback).contains("has no fallback"));
        assert!(err(&one("roles = [\"depth_phases\"]")).contains("depth_phases"));
        assert!(err(&format!("{dp}roles = [\"desk_global\"]")).contains("desk_global"));
    }

    #[test]
    fn the_taiwan_box_is_tw_ps_h14s_grid() {
        let c = Catalog::bundled();
        let grid = c
            .with_role(Role::Tables)
            .unwrap()
            .load_grid(Path::new(DIR))
            .unwrap();
        let edge = |a: &[f64]| [a[0], a[a.len() - 1]];
        for m in c.models().iter().filter(|m| m.region == "taiwan") {
            let v = m.validity.expect("a box");
            // Bit for bit: the box is the grid's axes, as the registry once
            // derived it.
            assert_eq!(v.lat, edge(grid.lat()), "{}", m.id);
            assert_eq!(v.lon, edge(grid.lon()), "{}", m.id);
            assert_eq!((v.station_margin_deg, v.source_reach_km), (1.0, 900.0));
        }
        for m in c.models().iter().filter(|m| m.scope != Scope::Regional) {
            assert!(m.validity.is_none(), "{}", m.id);
        }
    }
}
