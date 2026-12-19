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
//! (its own layers, or its fallback's), [`ModelEntry::load_grid`] a 3-D grid,
//! [`ModelEntry::load_table`] a first-arrival table, and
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

use crate::error::VelocityError;
use crate::global::GlobalTravelTimes;
use crate::layered::LayeredModel;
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
    /// 1-D flat layers ([`LayeredModel`]), in the file's [`LayersFormat`].
    Layers,
    /// First-arrival P and S times on a distance–depth grid
    /// ([`GlobalTravelTimes`]).
    Table,
    /// A 3-D Vp/Vs grid in the `TWH14` format ([`VelocityGrid`]), located in
    /// through per-station tables built from it, with a 1-D fallback.
    Grid3d,
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Kind::Layers => "layers",
            Kind::Table => "table",
            Kind::Grid3d => "grid3d",
        })
    }
}

/// How a [`Kind::Layers`] file is written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LayersFormat {
    /// HYPO71-style `top vp [vs]` lines ([`LayeredModel::from_vel_str`]).
    #[default]
    Vel,
    /// Swarm's `vp top` lines, Vs = Vp / [`ModelEntry::vpvs`]
    /// ([`LayeredModel::from_swarm_str`]).
    Swarm,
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
}

impl Role {
    /// Every role.
    pub const ALL: [Role; 4] = [
        Self::Default,
        Self::Tables,
        Self::DeskGlobal,
        Self::Teleseism,
    ];
}

impl fmt::Display for Role {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Role::Default => "default",
            Role::Tables => "tables",
            Role::DeskGlobal => "desk_global",
            Role::Teleseism => "teleseism",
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
    /// How a [`Kind::Layers`] file is written.
    #[serde(default)]
    pub format: LayersFormat,
    /// Vp/Vs of a [`LayersFormat::Swarm`] file.
    #[serde(default)]
    pub vpvs: Option<f64>,
    /// Static station terms (`station,p,s[,loc]`), a path in the catalogue
    /// directory.
    #[serde(default)]
    pub station_terms: Option<String>,
    /// The id of the [`Kind::Layers`] model a [`Kind::Grid3d`] or
    /// [`Kind::Table`] model falls back on and associates in.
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
    /// kind has what it needs (a 3-D model its 1-D fallback, a Swarm file
    /// its Vp/Vs), regional models carry a validity box and only they do,
    /// and each role is on one fitting model.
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

    /// Every file the catalogue reads (data files and station terms), once
    /// each, in manifest order.
    pub fn files(&self) -> Vec<&str> {
        let mut seen = HashSet::new();
        self.models
            .iter()
            .flat_map(|m| std::iter::once(m.file.as_str()).chain(m.station_terms.as_deref()))
            .filter(|f| seen.insert(*f))
            .collect()
    }

    /// The 1-D model of `entry`: its own layers, or for a model of another
    /// kind its fallback's (named after the fallback).
    pub fn layered(&self, entry: &ModelEntry, dir: &Path) -> Result<LayeredModel, VelocityError> {
        if entry.kind == Kind::Layers {
            return entry.load_layers(dir);
        }
        let Some(id) = &entry.fallback else {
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
            m.check_kind()?;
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

    /// The model's own layers ([`Kind::Layers`] only), named [`Self::name`]
    /// (any model's 1-D model: [`Catalog::layered`]).
    pub fn load_layers(&self, dir: &Path) -> Result<LayeredModel, VelocityError> {
        self.expect(Kind::Layers)?;
        let path = self.path(dir);
        let text = crate::gz::read_to_string(&path)?;
        let origin = path.display().to_string();
        let model = match self.format {
            LayersFormat::Vel => LayeredModel::from_vel_str(origin, &text)?,
            LayersFormat::Swarm => {
                let vpvs = self.vpvs.ok_or_else(|| {
                    VelocityError::Catalog(format!("{}: a Swarm model needs vpvs", self.id))
                })?;
                LayeredModel::from_swarm_str(origin, &text, vpvs)?
            }
        };
        Ok(model.with_name(&self.name))
    }

    /// The 3-D grid ([`Kind::Grid3d`] only).
    pub fn load_grid(&self, dir: &Path) -> Result<VelocityGrid, VelocityError> {
        self.expect(Kind::Grid3d)?;
        VelocityGrid::load(self.path(dir))
    }

    /// The first-arrival table ([`Kind::Table`] only).
    pub fn load_table(&self, dir: &Path) -> Result<GlobalTravelTimes, VelocityError> {
        self.expect(Kind::Table)?;
        GlobalTravelTimes::load(self.path(dir))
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
        match (self.kind, self.format, self.vpvs) {
            (Kind::Layers, LayersFormat::Swarm, Some(r)) if !(r.is_finite() && r > 1.0) => {
                Err(format!("{id}: vpvs {r} must be a number > 1"))
            }
            (Kind::Layers, LayersFormat::Swarm, None) => {
                Err(format!("{id}: a Swarm model needs vpvs"))
            }
            (Kind::Layers, LayersFormat::Swarm, Some(_)) | (_, LayersFormat::Vel, None) => Ok(()),
            (Kind::Layers, LayersFormat::Vel, Some(_)) => {
                Err(format!("{id}: vpvs is for Swarm files only"))
            }
            (kind, _, _) => Err(format!("{id}: format and vpvs are for layers, not {kind}")),
        }
    }

    fn check_fallback(&self, catalog: &Catalog) -> Result<(), String> {
        let id = &self.id;
        match (&self.fallback, self.kind) {
            (None, Kind::Grid3d) => Err(format!("{id}: a 3-D model needs a 1-D fallback")),
            (None, _) => Ok(()),
            (Some(_), Kind::Layers) => Err(format!("{id}: a layers model has no fallback")),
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
                    && (self.kind == Kind::Layers || self.fallback.is_some())
            }
            Role::Tables => self.kind == Kind::Grid3d,
            Role::DeskGlobal | Role::Teleseism => {
                self.kind == Kind::Table && self.scope == Scope::Global
            }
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
                "taiwan_1d",
                "taiwan_h14_1d",
                "tw_ps_h14",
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
        assert_eq!(c.files().len(), 7, "the Taiwan models share one terms file");
        for role in Role::ALL {
            assert!(c.with_role(role).unwrap().has_role(role));
        }
        assert_eq!(c.with_role(Role::Default).unwrap().id, "taiwan_h14_1d");
        assert_eq!(c.with_role(Role::Tables).unwrap().id, "tw_ps_h14");
        assert_eq!(c.with_role(Role::DeskGlobal).unwrap().id, "ak135");
        assert_eq!(c.with_role(Role::Teleseism).unwrap().id, "iasp91");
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
            ["taiwan_1d", "taiwan_h14_1d", "tw_ps_h14", "swarm_default"]
        );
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
        assert!(err(&format!("{table}format = \"swarm\"\nvpvs = 1.7")).contains("not table"));
        let regional = one("").replace("\"generic\"\nregion", "\"regional\"\nregion");
        assert!(err(&regional).contains("needs a validity box"));
        let vbox = "validity = { lat = [21.3, 26.1], lon = [119.0, 125.0], \
                    station_margin_deg = 1.0, source_reach_km = 900.0 }";
        assert!(Catalog::parse(&format!("{regional}{vbox}"), "t").is_ok());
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
