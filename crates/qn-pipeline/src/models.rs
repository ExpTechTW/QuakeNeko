//! The velocity-model registry: 1-D models by name, TW-PS-H14 3-D tables
//! built in the background, and station terms, resolved into one
//! [`TravelTimeModel`] for the locator.
//!
//! 3-D tables take ~10 s per station to build (release build, default
//! domain). [`ModelRegistry::request_tables`] queues stations and returns at
//! once; a background thread loads each station's tables from the cache
//! directory or builds them, a few stations at a time, and publishes them
//! as they complete. [`ModelRegistry::resolve`] always answers immediately
//! with what is ready: stations without tables use the 1-D fallback
//! (TW-PS-H14's horizontal average) until theirs arrive, so a location made
//! while tables build is a mixed 1-D/3-D one, and the next is better.
//! [`ModelRegistry::table_progress`] reports how far the builds are.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex, RwLock};
use qn_core::traveltime::{Receiver, Source, TravelTime, TravelTimeModel};
use qn_core::{Phase, Station};
use qn_velocity::{
    BuildParams, BundledModel, LayeredModel, Model3D, Station3D, StationTerms, TableCache,
    TableSet, WithStationTerms,
};
use serde::{Deserialize, Serialize};

use crate::error::{PipelineError, Result};
use crate::stations::receiver_id;

/// Which velocity model. Serialised as `{"Bundled": "<display name>"}` or
/// `{"Custom": "<name>"}`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "ModelIdRepr", into = "ModelIdRepr")]
pub enum ModelId {
    /// One of the models shipped in `assets/velocity`.
    Bundled(BundledModel),
    /// A 1-D model registered under this name
    /// ([`ModelRegistry::register_layered`]).
    Custom(String),
}

impl fmt::Display for ModelId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ModelId::Bundled(b) => f.write_str(b.name()),
            ModelId::Custom(s) => f.write_str(s),
        }
    }
}

#[derive(Serialize, Deserialize)]
enum ModelIdRepr {
    Bundled(String),
    Custom(String),
}

impl From<ModelId> for ModelIdRepr {
    fn from(m: ModelId) -> Self {
        match m {
            ModelId::Bundled(b) => ModelIdRepr::Bundled(b.name().to_owned()),
            ModelId::Custom(s) => ModelIdRepr::Custom(s),
        }
    }
}

impl TryFrom<ModelIdRepr> for ModelId {
    type Error = String;
    fn try_from(r: ModelIdRepr) -> std::result::Result<Self, String> {
        match r {
            ModelIdRepr::Bundled(s) => BundledModel::from_name(&s)
                .map(ModelId::Bundled)
                .ok_or_else(|| format!("unknown bundled velocity model {s:?}")),
            ModelIdRepr::Custom(s) => Ok(ModelId::Custom(s)),
        }
    }
}

impl From<BundledModel> for ModelId {
    fn from(b: BundledModel) -> Self {
        ModelId::Bundled(b)
    }
}

/// A model and whether station terms are added to it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ModelChoice {
    /// The model.
    pub model: ModelId,
    /// Add the bundled static (and, when present, source-specific) station
    /// terms to every travel time.
    pub station_terms: bool,
}

impl ModelChoice {
    /// `model` without station terms.
    pub fn new(model: impl Into<ModelId>) -> Self {
        Self {
            model: model.into(),
            station_terms: false,
        }
    }

    /// The same model with station terms on or off.
    pub fn with_terms(mut self, on: bool) -> Self {
        self.station_terms = on;
        self
    }

    /// Whether this is the 3-D model.
    pub fn is_3d(&self) -> bool {
        matches!(&self.model, ModelId::Bundled(b) if b.is_3d())
    }
}

impl Default for ModelChoice {
    /// TW-PS-H14's 1-D average without terms.
    fn default() -> Self {
        Self::new(BundledModel::TaiwanH14_1D)
    }
}

/// A model ready to use: the travel-time model the locator calls, and the
/// parts the associator needs separately.
#[derive(Clone)]
pub struct ResolvedModel {
    /// What was asked for.
    pub choice: ModelChoice,
    /// The 1-D model (for the 3-D model, its fallback).
    pub layered: Arc<LayeredModel>,
    /// The 3-D tables ready when this was resolved (3-D model only).
    pub tables: Option<TableSet>,
    /// The station terms, when on.
    pub terms: Option<Arc<StationTerms>>,
    /// Everything combined.
    pub model: Arc<dyn TravelTimeModel>,
}

impl fmt::Debug for ResolvedModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResolvedModel")
            .field("choice", &self.choice)
            .field("name", &self.model.name())
            .field("tables", &self.tables.as_ref().map(TableSet::len))
            .field("terms", &self.terms.as_ref().map(|t| t.len()))
            .finish()
    }
}

impl ResolvedModel {
    /// A resolved model around a 1-D model alone (no tables, no terms).
    pub fn layered_only(model: LayeredModel) -> Self {
        let layered = Arc::new(model);
        Self {
            choice: ModelChoice::new(ModelId::Custom(layered.name().to_owned())),
            model: Arc::new(ArcModel(layered.clone())),
            layered,
            tables: None,
            terms: None,
        }
    }

    /// The combined model's name.
    pub fn name(&self) -> &str {
        self.model.name()
    }

    /// How many stations have 3-D tables in this snapshot.
    pub fn tables_ready(&self) -> usize {
        self.tables.as_ref().map_or(0, TableSet::len)
    }
}

impl TravelTimeModel for ResolvedModel {
    fn name(&self) -> &str {
        self.model.name()
    }

    fn travel_time(&self, phase: Phase, src: &Source, rcv: &Receiver) -> Option<TravelTime> {
        self.model.travel_time(phase, src, rcv)
    }
}

/// A shared 1-D model as a travel-time model.
struct ArcModel(Arc<LayeredModel>);

impl TravelTimeModel for ArcModel {
    fn name(&self) -> &str {
        self.0.name()
    }
    fn travel_time(&self, phase: Phase, src: &Source, rcv: &Receiver) -> Option<TravelTime> {
        self.0.travel_time(phase, src, rcv)
    }
}

/// The model under the station terms.
enum Base {
    Layered(ArcModel),
    ThreeD(Model3D<ArcModel>),
}

impl TravelTimeModel for Base {
    fn name(&self) -> &str {
        match self {
            Base::Layered(m) => m.name(),
            Base::ThreeD(m) => m.name(),
        }
    }
    fn travel_time(&self, phase: Phase, src: &Source, rcv: &Receiver) -> Option<TravelTime> {
        match self {
            Base::Layered(m) => m.travel_time(phase, src, rcv),
            Base::ThreeD(m) => m.travel_time(phase, src, rcv),
        }
    }
}

/// How far the background 3-D table builds are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableProgress {
    /// Stations asked for (inside the model's domain).
    pub requested: usize,
    /// Of those, stations whose tables are loaded.
    pub ready: usize,
    /// Waiting or being built now.
    pub pending: usize,
    /// Being built (or loaded) right now.
    pub building: usize,
    /// Builds that failed (those stations stay on the 1-D model).
    pub failed: usize,
    /// Stations outside the model's domain, left to the 1-D model.
    pub outside: usize,
}

impl TableProgress {
    /// Whether nothing is waiting or building.
    pub fn is_idle(&self) -> bool {
        self.pending == 0
    }

    /// Fraction of requested stations settled (ready or failed), 0–1.
    pub fn fraction(&self) -> f64 {
        if self.requested == 0 {
            1.0
        } else {
            (self.ready + self.failed) as f64 / self.requested as f64
        }
    }
}

#[derive(Default)]
struct BuilderState {
    queue: VecDeque<Station3D>,
    /// Every station asked for, by code, with the position asked for.
    requested: HashMap<String, Station3D>,
    building: Vec<String>,
    failed: HashSet<String>,
    outside: HashSet<String>,
    running: bool,
    shutdown: bool,
}

struct TableBuilder {
    cache: TableCache,
    params: BuildParams,
    batch: usize,
    state: Mutex<BuilderState>,
    cv: Condvar,
    tables: RwLock<TableSet>,
}

impl TableBuilder {
    fn inside(&self, st: &Station3D) -> bool {
        let d = self.params.domain;
        st.lat >= d.lat_min - 1.0
            && st.lat <= d.lat_max + 1.0
            && st.lon >= d.lon_min - 1.0
            && st.lon <= d.lon_max + 1.0
    }

    fn work(self: Arc<Self>) {
        loop {
            let batch: Vec<Station3D> = {
                let mut s = self.state.lock();
                while s.queue.is_empty() && !s.shutdown {
                    self.cv.wait(&mut s);
                }
                if s.shutdown {
                    s.running = false;
                    self.cv.notify_all();
                    return;
                }
                let n = self.batch.min(s.queue.len());
                let b: Vec<Station3D> = s.queue.drain(..n).collect();
                s.building = b.iter().map(|x| x.code.clone()).collect();
                b
            };
            let set = self.cache.ensure(&batch);
            let mut s = self.state.lock();
            for st in &batch {
                if !set.has(&st.code) {
                    s.failed.insert(st.code.clone());
                }
            }
            *self.tables.write() = set;
            s.building.clear();
            self.cv.notify_all();
        }
    }
}

/// Velocity models by name, with background 3-D table builds.
///
/// `Send + Sync`: share one (e.g. in an `Arc`) between the GUI and worker
/// threads. Dropping it stops the background builder after its current
/// batch.
pub struct ModelRegistry {
    velocity_dir: PathBuf,
    layered: Mutex<HashMap<ModelId, Arc<LayeredModel>>>,
    terms: Mutex<Option<Arc<StationTerms>>>,
    builder: Option<Arc<TableBuilder>>,
}

impl fmt::Debug for ModelRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ModelRegistry")
            .field("velocity_dir", &self.velocity_dir)
            .field(
                "tables",
                &self.builder.as_ref().map(|b| b.cache.dir().to_owned()),
            )
            .finish_non_exhaustive()
    }
}

impl ModelRegistry {
    /// A registry reading the bundled models from `velocity_dir`
    /// (`assets/velocity`), without 3-D tables (the 3-D model then resolves
    /// to its 1-D fallback everywhere).
    pub fn new(velocity_dir: impl Into<PathBuf>) -> Self {
        Self {
            velocity_dir: velocity_dir.into(),
            layered: Mutex::default(),
            terms: Mutex::default(),
            builder: None,
        }
    }

    /// A registry that also keeps TW-PS-H14 tables in `cache_dir`, building
    /// at most `batch` stations at a time in the background (each holds
    /// ~0.3–0.5 GB while it builds). Errors when the 3-D model cannot be
    /// read or `params` are unusable.
    pub fn with_table_cache(
        velocity_dir: impl Into<PathBuf>,
        cache_dir: impl Into<PathBuf>,
        params: BuildParams,
        batch: usize,
    ) -> Result<Self> {
        params.validate()?;
        let velocity_dir = velocity_dir.into();
        let batch = batch.max(1);
        let cache =
            qn_velocity::table_cache(&velocity_dir, &cache_dir.into(), params)?.with_workers(batch);
        let tables = TableSet::new(BundledModel::TwPsH14_3D.name());
        Ok(Self {
            velocity_dir,
            layered: Mutex::default(),
            terms: Mutex::default(),
            builder: Some(Arc::new(TableBuilder {
                cache,
                params,
                batch,
                state: Mutex::default(),
                cv: Condvar::new(),
                tables: RwLock::new(tables),
            })),
        })
    }

    /// The velocity directory.
    pub fn velocity_dir(&self) -> &Path {
        &self.velocity_dir
    }

    /// Registers a 1-D model under `name` (replacing one of that name).
    pub fn register_layered(&self, name: &str, model: LayeredModel) -> ModelId {
        let id = ModelId::Custom(name.to_owned());
        self.layered
            .lock()
            .insert(id.clone(), Arc::new(model.with_name(name)));
        id
    }

    /// Every model available: the bundled ones and those registered.
    pub fn available(&self) -> Vec<ModelId> {
        let mut v: Vec<ModelId> = BundledModel::ALL
            .into_iter()
            .map(ModelId::Bundled)
            .collect();
        let mut custom: Vec<ModelId> = self
            .layered
            .lock()
            .keys()
            .filter(|k| matches!(k, ModelId::Custom(_)))
            .cloned()
            .collect();
        custom.sort_by_key(|k| k.to_string());
        v.extend(custom);
        v
    }

    /// The 1-D model of `id` (the 3-D model's fallback for TW-PS-H14),
    /// loaded once and shared.
    pub fn layered(&self, id: &ModelId) -> Result<Arc<LayeredModel>> {
        let mut m = self.layered.lock();
        if let Some(l) = m.get(id) {
            return Ok(l.clone());
        }
        match id {
            ModelId::Bundled(b) => {
                let l = Arc::new(b.load_layered(&self.velocity_dir)?);
                m.insert(id.clone(), l.clone());
                Ok(l)
            }
            ModelId::Custom(name) => Err(PipelineError::InvalidInput(format!(
                "no velocity model named {name:?}"
            ))),
        }
    }

    /// The bundled station terms, loaded once and shared.
    pub fn station_terms(&self) -> Result<Arc<StationTerms>> {
        let mut t = self.terms.lock();
        if let Some(x) = t.as_ref() {
            return Ok(x.clone());
        }
        let x = Arc::new(qn_velocity::load_station_terms(&self.velocity_dir)?);
        *t = Some(x.clone());
        Ok(x)
    }

    /// Uses `terms` instead of the bundled station terms.
    pub fn set_station_terms(&self, terms: StationTerms) {
        *self.terms.lock() = Some(Arc::new(terms));
    }

    /// The model for `choice`, now. For the 3-D model, stations whose tables
    /// are not ready (or were never requested) use the 1-D fallback.
    pub fn resolve(&self, choice: &ModelChoice) -> Result<ResolvedModel> {
        let layered = self.layered(&choice.model)?;
        let terms = if choice.station_terms {
            Some(self.station_terms()?)
        } else {
            None
        };
        let tables = if choice.is_3d() {
            Some(self.tables_snapshot())
        } else {
            None
        };
        let base = match &tables {
            Some(t) => Base::ThreeD(Model3D::new(
                BundledModel::TwPsH14_3D.name(),
                t.clone(),
                ArcModel(layered.clone()),
            )),
            None => Base::Layered(ArcModel(layered.clone())),
        };
        let model: Arc<dyn TravelTimeModel> = match &terms {
            Some(t) => Arc::new(WithStationTerms::new(base, t.clone())),
            None => Arc::new(base),
        };
        Ok(ResolvedModel {
            choice: choice.clone(),
            layered,
            tables,
            terms,
            model,
        })
    }

    /// The 3-D tables ready now (empty without a table cache).
    pub fn tables_snapshot(&self) -> TableSet {
        match &self.builder {
            Some(b) => b.tables.read().clone(),
            None => TableSet::new(BundledModel::TwPsH14_3D.name()),
        }
    }

    /// Queues 3-D table builds for `stations` (keyed `NET.STA`) and returns
    /// at once. Stations already asked for at the same position, and those
    /// outside the model's domain, are not queued again. Returns how many
    /// were queued; 0 without a table cache.
    pub fn request_tables(&self, stations: &[Station]) -> usize {
        let Some(b) = &self.builder else { return 0 };
        let mut s = b.state.lock();
        let mut queued = 0;
        for st in stations {
            if !(st.lat.is_finite() && st.lon.is_finite() && st.elev_m.is_finite()) {
                continue;
            }
            let s3 = Station3D::new(receiver_id(&st.id), st.lat, st.lon, st.elev_km());
            if s.requested.get(&s3.code) == Some(&s3) {
                continue;
            }
            s.requested.insert(s3.code.clone(), s3.clone());
            s.failed.remove(&s3.code);
            if !b.inside(&s3) {
                s.outside.insert(s3.code);
                continue;
            }
            s.outside.remove(&s3.code);
            s.queue.retain(|q| q.code != s3.code);
            s.queue.push_back(s3);
            queued += 1;
        }
        if queued > 0 && !s.running && !s.shutdown {
            let worker = b.clone();
            match std::thread::Builder::new()
                .name("qn-tt3d".into())
                .spawn(move || worker.work())
            {
                Ok(_) => s.running = true,
                Err(e) => log::warn!("tt3d: no builder thread ({e}); 1-D only"),
            }
        }
        b.cv.notify_all();
        queued
    }

    /// How far the background builds are.
    pub fn table_progress(&self) -> TableProgress {
        let Some(b) = &self.builder else {
            return TableProgress::default();
        };
        let s = b.state.lock();
        let tables = b.tables.read();
        let inside: Vec<&String> = s
            .requested
            .keys()
            .filter(|k| !s.outside.contains(*k))
            .collect();
        let ready = inside.iter().filter(|k| tables.has(k)).count();
        TableProgress {
            requested: inside.len(),
            ready,
            pending: s.queue.len() + s.building.len(),
            building: s.building.len(),
            failed: s.failed.len(),
            outside: s.outside.len(),
        }
    }

    /// Blocks until no build is waiting or running, or `timeout` passes.
    /// Returns whether the builds are idle.
    pub fn wait_for_tables(&self, timeout: Duration) -> bool {
        let Some(b) = &self.builder else { return true };
        let deadline = Instant::now() + timeout;
        let mut s = b.state.lock();
        while !(s.queue.is_empty() && s.building.is_empty()) {
            if !s.running {
                return false;
            }
            if b.cv.wait_until(&mut s, deadline).timed_out() {
                return s.queue.is_empty() && s.building.is_empty();
            }
        }
        true
    }

    /// Stops the background builder after its current batch; queued
    /// stations are dropped.
    pub fn shutdown(&self) {
        if let Some(b) = &self.builder {
            let mut s = b.state.lock();
            s.shutdown = true;
            s.queue.clear();
            b.cv.notify_all();
        }
    }
}

impl Drop for ModelRegistry {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assets() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/velocity")
    }

    #[test]
    fn layered_models_terms_and_resolve() {
        let r = ModelRegistry::new(assets());
        assert_eq!(r.velocity_dir(), assets().as_path());
        let a = r.layered(&BundledModel::Taiwan1D.into()).unwrap();
        let b = r.layered(&BundledModel::Taiwan1D.into()).unwrap();
        assert!(Arc::ptr_eq(&a, &b), "loaded once");
        assert_eq!(a.name(), "Taiwan 1-D");
        let fb = r.layered(&BundledModel::TwPsH14_3D.into()).unwrap();
        assert_eq!(fb.name(), "Taiwan H14 1-D");
        assert!(r.layered(&ModelId::Custom("nope".into())).is_err());
        let terms = r.station_terms().unwrap();
        assert!(terms.len() > 50, "{}", terms.len());
        assert!(Arc::ptr_eq(&terms, &r.station_terms().unwrap()));

        let src = Source {
            lat: 23.8,
            lon: 121.6,
            depth_km: 15.0,
        };
        let rcv = Receiver {
            id: "TW.ALS".into(),
            lat: 23.5084,
            lon: 120.8134,
            elev_km: 2.417,
        };
        let plain = r
            .resolve(&ModelChoice::new(BundledModel::Taiwan1D))
            .unwrap();
        assert_eq!(plain.name(), "Taiwan 1-D");
        assert!(plain.tables.is_none() && plain.terms.is_none());
        let with = r
            .resolve(&ModelChoice::new(BundledModel::Taiwan1D).with_terms(true))
            .unwrap();
        assert_eq!(with.name(), "Taiwan 1-D + station terms");
        let t0 = plain.travel_time(Phase::P, &src, &rcv).unwrap().time;
        let t1 = with.travel_time(Phase::P, &src, &rcv).unwrap().time;
        let term = terms.term("TW.ALS", Phase::P, src.lat, src.lon, src.depth_km);
        assert!((t1 - t0 - term).abs() < 1e-12 && term != 0.0);
        // 3-D without a cache: the 1-D fallback everywhere
        let d3 = r
            .resolve(&ModelChoice::new(BundledModel::TwPsH14_3D))
            .unwrap();
        assert_eq!(d3.name(), "TW-PS-H14 3-D");
        assert_eq!(d3.tables_ready(), 0);
        let h14 = r
            .resolve(&ModelChoice::new(BundledModel::TaiwanH14_1D))
            .unwrap();
        assert_eq!(
            d3.travel_time(Phase::S, &src, &rcv),
            h14.travel_time(Phase::S, &src, &rcv)
        );
        assert!(format!("{d3:?}").contains("TW-PS-H14"));
        assert_eq!(r.table_progress(), TableProgress::default());
        assert_eq!(
            r.request_tables(&[Station::new("TW", "ALS", 23.5, 120.8, 0.0)]),
            0
        );
        assert!(r.wait_for_tables(Duration::from_millis(1)));
        assert!(r.tables_snapshot().is_empty());
    }

    #[test]
    fn custom_models_and_choices() {
        let r = ModelRegistry::new(assets());
        let m = LayeredModel::from_vel_str("x", "0 5.0 3.0\n20 7.0 4.0\n").unwrap();
        let id = r.register_layered("My model", m);
        assert_eq!(id.to_string(), "My model");
        assert!(r.available().contains(&id));
        assert_eq!(r.available().len(), BundledModel::ALL.len() + 1);
        let res = r.resolve(&ModelChoice::new(id.clone())).unwrap();
        assert_eq!(res.name(), "My model");
        assert!(!ModelChoice::new(id).is_3d());
        assert!(ModelChoice::new(BundledModel::TwPsH14_3D).is_3d());
        assert_eq!(
            ModelChoice::default().model,
            ModelId::Bundled(BundledModel::TaiwanH14_1D)
        );
        let lo =
            ResolvedModel::layered_only(LayeredModel::from_vel_str("lo", "0 6.0 3.5\n").unwrap());
        assert_eq!(lo.name(), "lo");
        let t = StationTerms::from_static_csv("station,p,s\nALS,1.0,2.0\n", "test").unwrap();
        r.set_station_terms(t);
        assert_eq!(r.station_terms().unwrap().len(), 1);
        let s = serde_json::to_string(&ModelChoice::new(BundledModel::Taiwan1D)).unwrap();
        assert!(s.contains(r#"{"Bundled":"Taiwan 1-D"}"#), "{s}");
        assert!(serde_json::from_str::<ModelId>(r#"{"Bundled":"nope"}"#).is_err());
        assert_eq!(
            serde_json::from_str::<ModelId>(r#"{"Custom":"x"}"#).unwrap(),
            ModelId::Custom("x".into())
        );
        assert_eq!(
            serde_json::from_str::<ModelChoice>(&s).unwrap(),
            ModelChoice::new(BundledModel::Taiwan1D)
        );
    }

    #[test]
    fn progress_fraction() {
        let p = TableProgress {
            requested: 4,
            ready: 2,
            failed: 1,
            pending: 1,
            ..Default::default()
        };
        assert!((p.fraction() - 0.75).abs() < 1e-12);
        assert!(!p.is_idle());
        assert!(TableProgress::default().is_idle());
        assert_eq!(TableProgress::default().fraction(), 1.0);
    }

    #[test]
    fn table_cache_registry_rejects_bad_params() {
        let p = BuildParams {
            march_h: -1.0,
            ..BuildParams::default()
        };
        assert!(ModelRegistry::with_table_cache(assets(), std::env::temp_dir(), p, 1).is_err());
        assert!(
            ModelRegistry::with_table_cache(
                "/nonexistent",
                std::env::temp_dir(),
                BuildParams::default(),
                1
            )
            .is_err()
        );
    }
}
