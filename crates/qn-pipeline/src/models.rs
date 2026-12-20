//! The velocity-model registry: the travel-time catalogue's models
//! ([`qn_velocity::catalog`], `assets/traveltime`) by id, the 3-D model's
//! tables built in the background, and station terms, resolved into one
//! [`TravelTimeModel`] for the locator. How a model resolves follows its
//! catalogue [`Kind`]: flat layers, a first-arrival table, or a 3-D grid's
//! station tables over its 1-D fallback.
//!
//! 3-D tables take ~10 s per station to build (release build, default
//! domain). [`ModelRegistry::request_tables`] queues stations and returns at
//! once; a background thread loads each station's tables from the cache
//! directory or builds them, a few stations at a time, and publishes them
//! as they complete. [`ModelRegistry::resolve`] always answers immediately
//! with what is ready: stations without tables use the 1-D fallback (for
//! TW-PS-H14, its horizontal average) until theirs arrive, so a location
//! made while tables build is a mixed 1-D/3-D one, and the next is better.
//! The tables are those of the catalogue's [`Role::Tables`] model.
//! [`ModelRegistry::table_progress`] reports how far the builds are.
//!
//! The cache and its builder are a [`TableService`], which several
//! registries can share: a station's tables are then queued and built once
//! for all of them, and each registry reports the progress of the stations
//! it asked for.
//!
//! A regional model holds only where it describes the Earth: its
//! [`Validity`], the box its catalogue entry states
//! ([`ModelRegistry::validity`], carried by the resolved model as
//! [`ResolvedModel::validity`]; the Taiwan models' is TW-PS-H14's grid).
//! The global tables hold everywhere and resolve on their own
//! ([`ModelRegistry::resolve_global`]). The review desk locates in the
//! chosen model where its validity holds the event, in up to two models of
//! other regions whose validity does ([`other_region_models`],
//! [`ModelRegistry::resolve_other_regions`]) and in its global table
//! ([`Role::DeskGlobal`], AK135), keeping the solution its picks fit
//! clearly better ([`crate::locate::locate_desk`]).

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex, RwLock};
use qn_core::traveltime::{Receiver, Source, TravelTime, TravelTimeModel};
use qn_core::{Phase, Station};
use qn_velocity::catalog::ValidityBox;
use qn_velocity::{
    BuildParams, BundledModel, GlobalTravelTimes, Kind, LayeredModel, Model3D, Role, Scope,
    Station3D, StationTerms, TableCache, TableSet, WithStationTerms,
};
use serde::{Deserialize, Serialize};

use crate::error::{PipelineError, Result};
use crate::stations::receiver_id;

/// Which velocity model. Serialised as `{"Bundled": "<display name>"}` or
/// `{"Custom": "<name>"}` (a bundled model also reads back from its id).
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "ModelIdRepr", into = "ModelIdRepr")]
pub enum ModelId {
    /// A model of the bundled travel-time catalogue (`assets/traveltime`).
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
    /// Add the model's static (and, when present, source-specific) station
    /// terms to every travel time ([`ModelRegistry::station_terms`]; a
    /// model without any resolves without).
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

    /// Whether this is a 3-D model.
    pub fn is_3d(&self) -> bool {
        matches!(&self.model, ModelId::Bundled(b) if b.is_3d())
    }
}

/// How far beyond a regional model's box a station still belongs to the
/// network the model describes, degrees of latitude and longitude
/// ([`Validity::of_grid`]): for the Taiwan models, the reach of the 3-D
/// table builder, beyond which a station never gets tables.
pub const VALIDITY_STATION_MARGIN_DEG: f64 = 1.0;

/// A source farther than this from a regional model's box is beyond the
/// model's reach, km ([`Validity::of_grid`]): the associator's
/// ([`crate::assoc::TABLE_MAX_KM`], the reach of the 1-D tables), which the
/// monitor's teleseismic sentinel also takes as the edge of a local event.
pub const VALIDITY_SOURCE_REACH_KM: f64 = crate::assoc::TABLE_MAX_KM;

/// Where a regional model holds: a latitude–longitude box, how far beyond
/// it a station still belongs to the network the model describes, and how
/// far beyond it a source may lie. A model without one (a global table,
/// Swarm's default model, a custom model) holds everywhere.
///
/// Each regional model brings its own, in its catalogue entry
/// ([`ModelRegistry::validity`]): the Taiwan models' is TW-PS-H14's grid
/// ([`Validity::of_grid`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Validity {
    /// Southern edge, degrees.
    pub lat_min: f64,
    /// Northern edge, degrees.
    pub lat_max: f64,
    /// Western edge, degrees.
    pub lon_min: f64,
    /// Eastern edge, degrees.
    pub lon_max: f64,
    /// A station within this many degrees of the box belongs to the network.
    pub station_margin_deg: f64,
    /// A source within this many km of the box is within reach.
    pub source_reach_km: f64,
}

impl Validity {
    /// A catalogue entry's box ([`qn_velocity::ModelEntry::validity`]).
    pub fn of_box(v: &ValidityBox) -> Self {
        Self {
            lat_min: v.lat[0],
            lat_max: v.lat[1],
            lon_min: v.lon[0],
            lon_max: v.lon[1],
            station_margin_deg: v.station_margin_deg,
            source_reach_km: v.source_reach_km,
        }
    }

    /// The box of `grid`'s latitude and longitude axes, with
    /// [`VALIDITY_STATION_MARGIN_DEG`] and [`VALIDITY_SOURCE_REACH_KM`].
    pub fn of_grid(grid: &qn_velocity::VelocityGrid) -> Self {
        let edge = |a: &[f64]| (a[0], a[a.len() - 1]);
        let (lat_min, lat_max) = edge(grid.lat());
        let (lon_min, lon_max) = edge(grid.lon());
        Self {
            lat_min,
            lat_max,
            lon_min,
            lon_max,
            station_margin_deg: VALIDITY_STATION_MARGIN_DEG,
            source_reach_km: VALIDITY_SOURCE_REACH_KM,
        }
    }

    /// Whether a station at (`lat`, `lon`) belongs to the network the model
    /// describes: within [`Self::station_margin_deg`] of the box.
    pub fn holds_station(&self, lat: f64, lon: f64) -> bool {
        let m = self.station_margin_deg;
        lat >= self.lat_min - m
            && lat <= self.lat_max + m
            && lon >= self.lon_min - m
            && lon <= self.lon_max + m
    }

    /// The box's area, km²: its latitude span times its longitude span at
    /// its middle latitude.
    pub fn area_km2(&self) -> f64 {
        let mid = 0.5 * (self.lat_min + self.lat_max);
        let km = qn_core::geo::KM_PER_DEG;
        (self.lat_max - self.lat_min)
            * km
            * (self.lon_max - self.lon_min)
            * km
            * mid.to_radians().cos()
    }

    /// The great-circle distance from (`lat`, `lon`) to the box's nearest
    /// point, km (0 inside).
    pub fn distance_km(&self, lat: f64, lon: f64) -> f64 {
        let edge_lat = lat.clamp(self.lat_min, self.lat_max);
        let edge_lon = lon.clamp(self.lon_min, self.lon_max);
        qn_core::geo::distance_km(lat, lon, edge_lat, edge_lon)
    }

    /// Whether an event with picks at `stations` (latitude, longitude) and,
    /// when known, its source near `source` lies outside the model: more
    /// than half the stations with finite coordinates lie outside
    /// [`Self::holds_station`], or the source lies farther than
    /// [`Self::source_reach_km`] from the box. Neither stations nor a
    /// source: `false`.
    pub fn leaves(&self, stations: &[(f64, f64)], source: Option<(f64, f64)>) -> bool {
        let known: Vec<&(f64, f64)> = stations
            .iter()
            .filter(|(la, lo)| la.is_finite() && lo.is_finite())
            .collect();
        let outside = known
            .iter()
            .filter(|(la, lo)| !self.holds_station(*la, *lo))
            .count();
        let far_source = source.is_some_and(|(la, lo)| {
            la.is_finite() && lo.is_finite() && self.distance_km(la, lo) > self.source_reach_km
        });
        2 * outside > known.len() || far_source
    }
}

impl Default for ModelChoice {
    /// The catalogue's default model ([`Role::Default`], TW-PS-H14's 1-D
    /// average) without terms.
    fn default() -> Self {
        Self::new(BundledModel::with_role(Role::Default))
    }
}

/// How many models of other regions the review desk tries beside the
/// chosen one, at most ([`other_region_models`]).
pub const OTHER_REGION_CANDIDATES: usize = 2;

/// The bundled regional models of regions other than `chosen`'s that hold
/// an event with picks at `stations` (latitude, longitude) and, when
/// known, its source near `source`: those the event does not leave
/// ([`Validity::leaves`]), smallest box first ([`Validity::area_km2`],
/// equals in catalogue order), at most [`OTHER_REGION_CANDIDATES`]. Where
/// boxes overlap the most local model comes first: JMA2020A, B or C before
/// JMA2001.
///
/// Left out: the models of `chosen`'s own region (the user chose among
/// them), the 3-D models (their tables are built for the chosen model
/// alone; without them a 3-D model is its 1-D fallback), and every model
/// when no picked station's position is known (a box then says nothing).
/// A custom model, Swarm's default model and a global table belong to no
/// region: every region is another.
pub fn other_region_models(
    chosen: &ModelId,
    stations: &[(f64, f64)],
    source: Option<(f64, f64)>,
) -> Vec<BundledModel> {
    if !stations
        .iter()
        .any(|(la, lo)| la.is_finite() && lo.is_finite())
    {
        return Vec::new();
    }
    let region = match chosen {
        ModelId::Bundled(b) if b.scope() == Scope::Regional => Some(b.entry().region.as_str()),
        _ => None,
    };
    let mut held: Vec<(f64, BundledModel)> = BundledModel::locatable()
        .filter(|b| b.scope() == Scope::Regional && b.kind() != Kind::Grid3d)
        .filter(|b| Some(b.entry().region.as_str()) != region)
        .filter_map(|b| {
            let v = Validity::of_box(b.validity()?);
            (!v.leaves(stations, source)).then(|| (v.area_km2(), b))
        })
        .collect();
    // Stable: equal areas keep the catalogue's order.
    held.sort_by(|a, b| a.0.total_cmp(&b.0));
    held.into_iter()
        .take(OTHER_REGION_CANDIDATES)
        .map(|(_, b)| b)
        .collect()
}

/// What the association reads for earthquakes beyond its stations
/// ([`crate::assoc::AssocGrid::add_outer`], the out-of-network judge): the
/// global table for stations past 1000 km, and the other regions' 1-D
/// models the event is located in as the review desk would
/// ([`crate::locate::locate_desk`]'s region choice).
#[derive(Clone)]
pub struct FarModels {
    /// The global table (AK135, [`Role::DeskGlobal`]).
    pub global: Arc<dyn TravelTimeModel>,
    /// Every regional, not 3-D, bundled model, resolved without station
    /// terms; [`other_region_models`] picks those that hold an event.
    pub others: Vec<(BundledModel, Arc<dyn TravelTimeModel>)>,
}

impl fmt::Debug for FarModels {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FarModels")
            .field("global", &self.global.name())
            .field(
                "others",
                &self
                    .others
                    .iter()
                    .map(|(_, m)| m.name())
                    .collect::<Vec<_>>(),
            )
            .finish()
    }
}

impl FarModels {
    /// The models of [`Self::others`] whose region holds an event picked on
    /// `stations` from about `source` ([`other_region_models`] with
    /// `chosen`'s region left out).
    pub fn others_for(
        &self,
        chosen: &ModelId,
        stations: &[(f64, f64)],
        source: Option<(f64, f64)>,
    ) -> Vec<&dyn TravelTimeModel> {
        other_region_models(chosen, stations, source)
            .into_iter()
            .filter_map(|b| {
                self.others
                    .iter()
                    .find(|(m, _)| *m == b)
                    .map(|(_, t)| t.as_ref())
            })
            .collect()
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
    /// `model` is a global table in place of `choice`
    /// ([`ModelRegistry::resolve_global`]).
    pub global: bool,
    /// Where `model` holds ([`ModelRegistry::validity`]); `None`:
    /// everywhere.
    pub validity: Option<Validity>,
    /// The models for earthquakes beyond the stations
    /// ([`ModelRegistry::far_models`], attached with [`Self::with_far`]);
    /// `None`: the association searches its box alone.
    pub far: Option<Arc<FarModels>>,
}

impl fmt::Debug for ResolvedModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResolvedModel")
            .field("choice", &self.choice)
            .field("name", &self.model.name())
            .field("tables", &self.tables.as_ref().map(TableSet::len))
            .field("terms", &self.terms.as_ref().map(|t| t.len()))
            .field("global", &self.global)
            .field("validity", &self.validity)
            .field("far", &self.far)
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
            global: false,
            validity: None,
            far: None,
        }
    }

    /// This model with `far` for earthquakes beyond the stations.
    pub fn with_far(mut self, far: Option<Arc<FarModels>>) -> Self {
        self.far = far;
        self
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

/// A shared first-arrival table as a travel-time model.
struct ArcTable(Arc<GlobalTravelTimes>);

impl TravelTimeModel for ArcTable {
    fn name(&self) -> &str {
        TravelTimeModel::name(self.0.as_ref())
    }
    fn travel_time(&self, phase: Phase, src: &Source, rcv: &Receiver) -> Option<TravelTime> {
        self.0.travel_time(phase, src, rcv)
    }
}

/// The model under the station terms, by the model's catalogue [`Kind`].
enum Base {
    Layered(ArcModel),
    Table(ArcTable),
    ThreeD(Model3D<ArcModel>),
}

impl TravelTimeModel for Base {
    fn name(&self) -> &str {
        match self {
            Base::Layered(m) => m.name(),
            Base::Table(m) => m.name(),
            Base::ThreeD(m) => m.name(),
        }
    }
    fn travel_time(&self, phase: Phase, src: &Source, rcv: &Receiver) -> Option<TravelTime> {
        match self {
            Base::Layered(m) => m.travel_time(phase, src, rcv),
            Base::Table(m) => m.travel_time(phase, src, rcv),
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
    /// Every station queued, by code, at the position last asked for.
    requested: HashMap<String, Station3D>,
    building: Vec<String>,
    failed: HashSet<String>,
    /// Stations queued again after a failed build: the worker has the cache
    /// forget that failure before it builds them.
    retry: HashSet<String>,
    /// How many registries asked for each station code.
    askers: HashMap<String, usize>,
    running: bool,
    shutdown: bool,
}

struct TableBuilder {
    /// The model the tables are of ([`Role::Tables`]).
    model: BundledModel,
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

    /// Queues `stations` (inside the domain) unless one is already queued,
    /// building, built or failed at the same position: whoever asks again
    /// waits on that one build. With `retry`, a station whose build failed
    /// at that position is queued again. Returns how many were queued again
    /// after a failure.
    fn request(self: &Arc<Self>, stations: &[Station3D], retry: bool) -> usize {
        let mut s = self.state.lock();
        let mut queued = false;
        let mut retried = 0;
        for st in stations {
            if s.requested.get(&st.code) == Some(st) {
                if !(retry && s.failed.remove(&st.code)) {
                    continue;
                }
                s.retry.insert(st.code.clone());
                retried += 1;
            } else {
                s.requested.insert(st.code.clone(), st.clone());
                s.failed.remove(&st.code);
            }
            s.queue.retain(|q| q.code != st.code);
            s.queue.push_back(st.clone());
            queued = true;
        }
        if queued && !s.running && !s.shutdown {
            let worker = Arc::clone(self);
            match std::thread::Builder::new()
                .name("qn-tt3d".into())
                .spawn(move || worker.work())
            {
                Ok(_) => s.running = true,
                Err(e) => log::warn!("tt3d: no builder thread ({e}); 1-D only"),
            }
        }
        self.cv.notify_all();
        retried
    }

    /// Counts one more registry asking for each of `codes`.
    fn adopt(&self, codes: &[String]) {
        let mut s = self.state.lock();
        for code in codes {
            *s.askers.entry(code.clone()).or_default() += 1;
        }
    }

    /// A registry that asked for `codes` is gone: a station no registry
    /// asks for any more leaves the queue (a build under way finishes).
    fn release<'a>(&self, codes: impl IntoIterator<Item = &'a String>) {
        let mut s = self.state.lock();
        for code in codes {
            let Some(n) = s.askers.get_mut(code) else {
                continue;
            };
            *n = n.saturating_sub(1);
            if *n > 0 {
                continue;
            }
            s.askers.remove(code);
            let before = s.queue.len();
            s.queue.retain(|q| q.code != *code);
            if s.queue.len() != before {
                s.requested.remove(code);
                s.retry.remove(code);
            }
        }
        self.cv.notify_all();
    }

    /// How far the builds of the stations in `asked` are.
    fn progress(&self, asked: &HashMap<String, Station3D>) -> TableProgress {
        let s = self.state.lock();
        let tables = self.tables.read();
        let queued: HashSet<&str> = s.queue.iter().map(|q| q.code.as_str()).collect();
        let mut p = TableProgress::default();
        for (code, st) in asked {
            if !self.inside(st) {
                p.outside += 1;
                continue;
            }
            p.requested += 1;
            if tables.has(code) {
                p.ready += 1;
            }
            if s.building.contains(code) {
                p.building += 1;
                p.pending += 1;
            }
            if queued.contains(code.as_str()) {
                p.pending += 1;
            }
            if s.failed.contains(code) {
                p.failed += 1;
            }
        }
        p
    }

    fn wait(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut s = self.state.lock();
        while !(s.queue.is_empty() && s.building.is_empty()) {
            if !s.running {
                return false;
            }
            if self.cv.wait_until(&mut s, deadline).timed_out() {
                return s.queue.is_empty() && s.building.is_empty();
            }
        }
        true
    }

    fn shutdown(&self) {
        let mut s = self.state.lock();
        s.shutdown = true;
        s.queue.clear();
        self.cv.notify_all();
    }

    fn work(self: Arc<Self>) {
        loop {
            let (batch, again) = {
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
                let again: Vec<String> = b
                    .iter()
                    .filter(|x| s.retry.remove(&x.code))
                    .map(|x| x.code.clone())
                    .collect();
                (b, again)
            };
            // Only this thread calls `ensure`, so the cache is free here.
            for code in &again {
                self.cache.forget_failure(code);
            }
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

/// A table cache for the catalogue's 3-D model ([`Role::Tables`],
/// TW-PS-H14) and its background builder, which any number of
/// [`ModelRegistry`]s can share ([`ModelRegistry::with_tables`]). A
/// station's tables are loaded or built once for all of them: a registry
/// asking for a station that is already queued, building or built waits on
/// that one build; a failed build counts as failed in every registry that
/// asked for it; and every registry sees the tables built for any of them.
///
/// A clone shares the same builder. The builder stops, after its current
/// batch, when the last clone and the last registry using it are dropped.
#[derive(Clone)]
pub struct TableService {
    owner: Arc<ServiceOwner>,
}

/// Stops the builder once nothing refers to the service any more.
struct ServiceOwner {
    builder: Arc<TableBuilder>,
}

impl Drop for ServiceOwner {
    fn drop(&mut self) {
        self.builder.shutdown();
    }
}

impl fmt::Debug for TableService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TableService")
            .field("dir", &self.dir())
            .field("batch", &self.builder().batch)
            .finish_non_exhaustive()
    }
}

/// Identity: two handles are equal only when they share one builder.
impl PartialEq for TableService {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.owner, &other.owner)
    }
}

impl TableService {
    /// Keeps the 3-D model's tables (its grid read from the catalogue
    /// directory `velocity_dir`) in `cache_dir`, building at most `batch`
    /// stations at a time in the background (each holds ~0.3–0.5 GB while
    /// it builds). Errors when the 3-D model cannot be read or `params` are
    /// unusable.
    pub fn new(
        velocity_dir: &Path,
        cache_dir: impl Into<PathBuf>,
        params: BuildParams,
        batch: usize,
    ) -> Result<Self> {
        params.validate()?;
        let model = BundledModel::with_role(Role::Tables);
        let cache = qn_velocity::table_cache(model, velocity_dir, &cache_dir.into(), params)?;
        Ok(Self::start(cache, batch))
    }

    /// Builds the 3-D model's tables through `cache` (any velocity grid), at
    /// most `batch` stations at a time. Errors when the cache's parameters
    /// are unusable.
    pub fn with_cache(cache: TableCache, batch: usize) -> Result<Self> {
        cache.params().validate()?;
        Ok(Self::start(cache, batch))
    }

    fn start(cache: TableCache, batch: usize) -> Self {
        let batch = batch.max(1);
        let params = *cache.params();
        let model = BundledModel::with_role(Role::Tables);
        let builder = TableBuilder {
            model,
            cache: cache.with_workers(batch),
            params,
            batch,
            state: Mutex::default(),
            cv: Condvar::new(),
            tables: RwLock::new(TableSet::new(model.name())),
        };
        Self {
            owner: Arc::new(ServiceOwner {
                builder: Arc::new(builder),
            }),
        }
    }

    fn builder(&self) -> &Arc<TableBuilder> {
        &self.owner.builder
    }

    /// The model the tables are of.
    pub fn model(&self) -> BundledModel {
        self.builder().model
    }

    /// The cache directory.
    pub fn dir(&self) -> &Path {
        self.builder().cache.dir()
    }

    /// The build parameters.
    pub fn params(&self) -> &BuildParams {
        &self.builder().params
    }

    /// How many station builds have started, failed ones included; tables
    /// loaded from the cache directory are not counted.
    pub fn builds(&self) -> usize {
        self.builder().cache.builds()
    }

    /// The tables ready now, for every registry sharing the service.
    pub fn snapshot(&self) -> TableSet {
        self.builder().tables.read().clone()
    }
}

/// A registry's share of a [`TableService`]: the stations it asked for, so
/// its progress counts only those.
struct RegistryTables {
    service: TableService,
    /// Every station this registry asked for, by code, at the position
    /// asked for.
    asked: Mutex<HashMap<String, Station3D>>,
}

impl Drop for RegistryTables {
    fn drop(&mut self) {
        self.service.builder().release(self.asked.get_mut().keys());
    }
}

/// Velocity models by name, with background 3-D table builds.
///
/// `Send + Sync`: share one (e.g. in an `Arc`) between the GUI and worker
/// threads. Several registries can also share one [`TableService`]: each
/// counts its own stations' progress over the same builds. Dropping a
/// registry takes the stations only it asked for off the queue; the builder
/// stops when the last user of its service is dropped.
pub struct ModelRegistry {
    velocity_dir: PathBuf,
    layered: Mutex<HashMap<ModelId, Arc<LayeredModel>>>,
    /// Station terms by catalogue file.
    terms: Mutex<HashMap<String, Arc<StationTerms>>>,
    /// [`Self::set_station_terms`]'s, for every model.
    terms_override: Mutex<Option<Arc<StationTerms>>>,
    first_arrival: Mutex<HashMap<BundledModel, Arc<GlobalTravelTimes>>>,
    /// [`Self::far_models`]'s, once built.
    far: Mutex<Option<Arc<FarModels>>>,
    tables: Option<RegistryTables>,
}

impl fmt::Debug for ModelRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ModelRegistry")
            .field("velocity_dir", &self.velocity_dir)
            .field(
                "tables",
                &self.tables.as_ref().map(|t| t.service.dir().to_owned()),
            )
            .finish_non_exhaustive()
    }
}

impl ModelRegistry {
    /// A registry reading the bundled models' files from the catalogue
    /// directory `velocity_dir` (`assets/traveltime`, or the app's extracted
    /// copy), without 3-D tables (a 3-D model then resolves to its 1-D
    /// fallback everywhere).
    pub fn new(velocity_dir: impl Into<PathBuf>) -> Self {
        Self {
            velocity_dir: velocity_dir.into(),
            layered: Mutex::default(),
            terms: Mutex::default(),
            terms_override: Mutex::default(),
            first_arrival: Mutex::default(),
            far: Mutex::default(),
            tables: None,
        }
    }

    /// A registry that also keeps the 3-D model's tables in `cache_dir`,
    /// building at most `batch` stations at a time in the background (each
    /// holds ~0.3–0.5 GB while it builds), through a [`TableService`] of its
    /// own. Errors when the 3-D model cannot be read or `params` are
    /// unusable.
    pub fn with_table_cache(
        velocity_dir: impl Into<PathBuf>,
        cache_dir: impl Into<PathBuf>,
        params: BuildParams,
        batch: usize,
    ) -> Result<Self> {
        let velocity_dir = velocity_dir.into();
        let service = TableService::new(&velocity_dir, cache_dir, params, batch)?;
        Ok(Self::with_tables(velocity_dir, service))
    }

    /// A registry reading the bundled models from `velocity_dir` whose 3-D
    /// tables come from `service`, shared with every other registry made
    /// with it.
    pub fn with_tables(velocity_dir: impl Into<PathBuf>, service: TableService) -> Self {
        Self {
            tables: Some(RegistryTables {
                service,
                asked: Mutex::default(),
            }),
            ..Self::new(velocity_dir)
        }
    }

    /// The catalogue directory.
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

    /// Every model a locate can use: the bundled ones (but the global
    /// tables, [`BundledModel::locatable`]) and those registered.
    pub fn available(&self) -> Vec<ModelId> {
        let mut v: Vec<ModelId> = BundledModel::locatable().map(ModelId::Bundled).collect();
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

    /// The 1-D model of `id` (for a 3-D or table model, its fallback),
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

    /// The station terms `model` adds when they are on: those
    /// [`Self::set_station_terms`] gave, else the model's own (its catalogue
    /// entry's `station_terms`, loaded once per file and shared); `None` for
    /// a model without any (Swarm's default, a global table, a custom
    /// model).
    pub fn station_terms(&self, model: &ModelId) -> Result<Option<Arc<StationTerms>>> {
        if let Some(t) = self.terms_override.lock().as_ref() {
            return Ok(Some(t.clone()));
        }
        let ModelId::Bundled(b) = model else {
            return Ok(None);
        };
        let Some(file) = b.entry().station_terms.as_deref() else {
            return Ok(None);
        };
        let mut cache = self.terms.lock();
        if let Some(t) = cache.get(file) {
            return Ok(Some(t.clone()));
        }
        let Some(t) = b.load_station_terms(&self.velocity_dir)? else {
            return Ok(None);
        };
        let t = Arc::new(t);
        cache.insert(file.to_owned(), t.clone());
        Ok(Some(t))
    }

    /// Uses `terms` instead of the bundled station terms, for every model.
    pub fn set_station_terms(&self, terms: StationTerms) {
        *self.terms_override.lock() = Some(Arc::new(terms));
    }

    /// The models for earthquakes beyond the stations ([`FarModels`]): the
    /// global table ([`Role::DeskGlobal`], AK135) and every regional, not
    /// 3-D, bundled model (one that fails to load is left out, logged);
    /// built once.
    pub fn far_models(&self) -> Result<Arc<FarModels>> {
        if let Some(far) = self.far.lock().as_ref() {
            return Ok(Arc::clone(far));
        }
        let global = self.table(BundledModel::with_role(Role::DeskGlobal))?;
        let mut others: Vec<(BundledModel, Arc<dyn TravelTimeModel>)> = Vec::new();
        for b in BundledModel::locatable()
            .filter(|b| b.scope() == Scope::Regional && b.kind() != Kind::Grid3d)
        {
            match self.resolve(&ModelChoice::new(b)) {
                Ok(r) => others.push((b, r.model)),
                Err(err) => log::warn!("{} left out of the far models: {err}", b.name()),
            }
        }
        let far = Arc::new(FarModels {
            global: Arc::new(ArcTable(global)),
            others,
        });
        *self.far.lock() = Some(Arc::clone(&far));
        Ok(far)
    }

    /// The first-arrival table of `model` (a catalogue [`Kind::Table`]
    /// model, such as a global one), loaded once and shared.
    pub fn table(&self, model: BundledModel) -> Result<Arc<GlobalTravelTimes>> {
        let mut g = self.first_arrival.lock();
        if let Some(t) = g.get(&model) {
            return Ok(t.clone());
        }
        let t = Arc::new(model.load_table(&self.velocity_dir)?);
        g.insert(model, t.clone());
        Ok(t)
    }

    /// Where `model` holds, `None` for everywhere: a bundled regional
    /// model's catalogue box (the Taiwan models': TW-PS-H14's grid); global
    /// tables, Swarm's default model and custom models carry none.
    pub fn validity(&self, model: &ModelId) -> Option<Validity> {
        match model {
            ModelId::Bundled(b) => b.validity().map(Validity::of_box),
            ModelId::Custom(_) => None,
        }
    }

    /// The global table `model` in place of `choice`: no station terms
    /// (theirs are Taiwan's) and no 3-D tables; `layered` stays `choice`'s
    /// 1-D model for the parts that need one.
    pub fn resolve_global(
        &self,
        choice: &ModelChoice,
        model: BundledModel,
    ) -> Result<ResolvedModel> {
        let layered = self.layered(&choice.model)?;
        let global = self.table(model)?;
        Ok(ResolvedModel {
            choice: choice.clone(),
            layered,
            tables: None,
            terms: None,
            model: Arc::new(ArcTable(global)),
            global: true,
            validity: None,
            far: None,
        })
    }

    /// The 1-D model of `model` alone ([`Self::layered`]: its layers, a
    /// table's velocity profile cut into layers, a 3-D model's fallback),
    /// without station terms or tables: the regional part of the
    /// magnitudes' travel times for an origin located in `model`
    /// ([`crate::magnitude::located_regionally`]).
    pub fn resolve_1d_of(&self, model: BundledModel) -> Result<ResolvedModel> {
        let choice = ModelChoice::new(model);
        let layered = self.layered(&choice.model)?;
        let validity = self.validity(&choice.model);
        Ok(ResolvedModel {
            choice,
            layered: layered.clone(),
            tables: None,
            terms: None,
            model: Arc::new(Base::Layered(ArcModel(layered))),
            global: false,
            validity,
            far: None,
        })
    }

    /// The models of other regions the review desk tries beside `choice`
    /// for an event with picks at `stations` and its source near `source`
    /// ([`other_region_models`]), each resolved without station terms
    /// ([`Self::resolve`]); one that cannot be read is left out.
    pub fn resolve_other_regions(
        &self,
        choice: &ModelChoice,
        stations: &[(f64, f64)],
        source: Option<(f64, f64)>,
    ) -> Vec<ResolvedModel> {
        other_region_models(&choice.model, stations, source)
            .into_iter()
            .filter_map(|b| {
                self.resolve(&ModelChoice::new(b))
                    .inspect_err(|err| {
                        log::warn!("{} left out of the desk's models: {err}", b.id())
                    })
                    .ok()
            })
            .collect()
    }

    /// The model for `choice`, now, by its catalogue [`Kind`]: flat layers;
    /// a first-arrival table; or a 3-D model's tables, where stations whose
    /// tables are not ready (or were never requested) use the 1-D fallback.
    /// Station terms are the model's own ([`Self::station_terms`]). Its
    /// [`ResolvedModel::validity`] is [`Self::validity`]'s.
    pub fn resolve(&self, choice: &ModelChoice) -> Result<ResolvedModel> {
        let layered = self.layered(&choice.model)?;
        let terms = if choice.station_terms {
            self.station_terms(&choice.model)?
        } else {
            None
        };
        let kind = match &choice.model {
            ModelId::Bundled(b) => b.kind(),
            ModelId::Custom(_) => Kind::Layers,
        };
        let (base, tables) = match (kind, &choice.model) {
            (Kind::Grid3d, ModelId::Bundled(b)) => {
                let t = self.tables_of(*b);
                let m = Model3D::new(b.name(), t.clone(), ArcModel(layered.clone()));
                (Base::ThreeD(m), Some(t))
            }
            (Kind::Table, ModelId::Bundled(b)) => (Base::Table(ArcTable(self.table(*b)?)), None),
            _ => (Base::Layered(ArcModel(layered.clone())), None),
        };
        let model: Arc<dyn TravelTimeModel> = match &terms {
            Some(t) => Arc::new(WithStationTerms::new(base, t.clone())),
            None => Arc::new(base),
        };
        let validity = self.validity(&choice.model);
        Ok(ResolvedModel {
            choice: choice.clone(),
            layered,
            tables,
            terms,
            model,
            global: false,
            validity,
            far: None,
        })
    }

    /// The 3-D tables ready now (empty without a table cache). With a
    /// shared [`TableService`], those built for any registry sharing it.
    pub fn tables_snapshot(&self) -> TableSet {
        self.tables_of(BundledModel::with_role(Role::Tables))
    }

    /// The tables of the 3-D model `model` ready now: the table service's
    /// when they are of `model`, else none.
    fn tables_of(&self, model: BundledModel) -> TableSet {
        match &self.tables {
            Some(t) if t.service.model() == model => t.service.snapshot(),
            _ => TableSet::new(model.name()),
        }
    }

    /// Queues 3-D table builds for `stations` (keyed `NET.STA`) and returns
    /// at once. Stations this registry already asked for at the same
    /// position, and those outside the model's domain, are not queued
    /// again. A station another registry sharing the service has queued, is
    /// building or has built is not built twice: this registry waits on
    /// that build, and a failed one is not tried again. Returns how many
    /// stations this registry newly asked for inside the domain; 0 without
    /// a table cache.
    pub fn request_tables(&self, stations: &[Station]) -> usize {
        self.ask_tables(stations, false)
    }

    /// Like [`request_tables`](Self::request_tables), and a station of
    /// `stations` whose build failed at the same position is queued again.
    /// Returns how many stations were newly asked for or queued again.
    pub fn retry_tables(&self, stations: &[Station]) -> usize {
        self.ask_tables(stations, true)
    }

    fn ask_tables(&self, stations: &[Station], retry: bool) -> usize {
        let Some(t) = &self.tables else { return 0 };
        let b = t.service.builder();
        let mut asked = t.asked.lock();
        let mut fresh = Vec::new();
        let mut again = Vec::new();
        let mut adopted = Vec::new();
        for st in stations {
            if !(st.lat.is_finite() && st.lon.is_finite() && st.elev_m.is_finite()) {
                continue;
            }
            let s3 = Station3D::new(receiver_id(&st.id), st.lat, st.lon, st.elev_km());
            let known = asked.get(&s3.code) == Some(&s3);
            if !known && asked.insert(s3.code.clone(), s3.clone()).is_none() {
                adopted.push(s3.code.clone());
            }
            if !b.inside(&s3) {
                continue;
            }
            if !known {
                fresh.push(s3);
            } else if retry {
                again.push(s3);
            }
        }
        if !adopted.is_empty() {
            b.adopt(&adopted);
        }
        if !fresh.is_empty() {
            b.request(&fresh, retry);
        }
        let retried = if again.is_empty() {
            0
        } else {
            b.request(&again, true)
        };
        fresh.len() + retried
    }

    /// How far the background builds of the stations this registry asked
    /// for are.
    pub fn table_progress(&self) -> TableProgress {
        let Some(t) = &self.tables else {
            return TableProgress::default();
        };
        let asked = t.asked.lock();
        t.service.builder().progress(&asked)
    }

    /// Blocks until the builder has nothing waiting or running (for any
    /// registry sharing it), or `timeout` passes. Returns whether the
    /// builds are idle.
    pub fn wait_for_tables(&self, timeout: Duration) -> bool {
        match &self.tables {
            Some(t) => t.service.builder().wait(timeout),
            None => true,
        }
    }

    /// Stops the background builder after its current batch, for every
    /// registry sharing it; queued stations are dropped.
    pub fn shutdown(&self) {
        if let Some(t) = &self.tables {
            t.service.builder().shutdown();
        }
    }
}

#[cfg(test)]
mod tests {
    use qn_velocity::Scope;

    use super::*;

    fn assets() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/traveltime")
    }

    fn bundled(id: &str) -> BundledModel {
        BundledModel::get(id).expect("in the travel-time catalogue")
    }

    /// The Taiwan models' validity ([`ModelRegistry::validity`]).
    fn taiwan(r: &ModelRegistry) -> Validity {
        r.validity(&bundled("taiwan_h14_1d").into()).expect("a box")
    }

    #[test]
    fn the_taiwan_models_hold_on_tw_ps_h14s_grid() {
        let r = ModelRegistry::new(assets());
        let v = taiwan(&r);
        for (got, want) in [
            (v.lat_min, 21.3),
            (v.lat_max, 26.1),
            (v.lon_min, 119.0),
            (v.lon_max, 125.0),
            (v.station_margin_deg, 1.0),
            (v.source_reach_km, 900.0),
        ] {
            assert!((got - want).abs() < 1e-6, "{v:?}");
        }
        assert_eq!(taiwan(&r), v, "read once, the same");
        // The catalogue's box is the grid's, bit for bit.
        let grid = bundled("tw_ps_h14").load_grid(&assets()).unwrap();
        assert_eq!(Validity::of_grid(&grid), v);
        // A station counts within 1° of the box.
        assert!(v.holds_station(23.5, 121.0));
        assert!(v.holds_station(27.0, 126.0));
        assert!(!v.holds_station(27.2, 121.0));
        assert!(!v.holds_station(23.5, 117.9));
        assert_eq!(v.distance_km(23.5, 121.0), 0.0);
        let d = v.distance_km(30.1, 121.0);
        assert!((d - 4.0 * qn_core::geo::KM_PER_DEG).abs() < 1.0, "{d}");
    }

    #[test]
    fn networks_and_sources_outside_taiwan_leave_its_validity() {
        let v = taiwan(&ModelRegistry::new(assets()));
        let taiwan = [(23.5, 121.0), (24.0, 121.3), (22.0, 120.8), (25.1, 121.5)];
        let hokkaido = [(43.0, 141.3), (42.0, 143.2), (39.7, 140.1), (35.7, 139.7)];
        assert!(!v.leaves(&taiwan, None));
        assert!(!v.leaves(&taiwan, Some((23.8, 121.6))));
        // 434 km north of the box: still within the Taiwan models' reach.
        assert!(!v.leaves(&taiwan, Some((30.0, 121.0))));
        assert!(v.leaves(&taiwan, Some((44.0, 147.6))));
        assert!(v.leaves(&hokkaido, None));
        assert!(v.leaves(&hokkaido, Some((23.8, 121.6))));
        // More than half the stations outside, not half.
        let half = [taiwan[0], taiwan[1], hokkaido[0], hokkaido[1]];
        assert!(!v.leaves(&half, None));
        let most = [taiwan[0], hokkaido[0], hokkaido[1], hokkaido[2]];
        assert!(v.leaves(&most, None));
        // Unknown positions do not count; nothing known stays.
        let unknown = [(f64::NAN, 121.0), (23.5, f64::INFINITY)];
        assert!(!v.leaves(&unknown, None));
        assert!(!v.leaves(&[], Some((f64::NAN, 147.6))));
        let mut padded = taiwan.to_vec();
        padded.extend(unknown);
        assert!(!v.leaves(&padded, None));
        // Another box, margin and reach: the same rule.
        let small = Validity {
            lat_min: 0.0,
            lat_max: 1.0,
            lon_min: 0.0,
            lon_max: 1.0,
            station_margin_deg: 0.0,
            source_reach_km: 50.0,
        };
        assert!(small.holds_station(0.5, 1.0) && !small.holds_station(0.5, 1.01));
        assert!(!small.leaves(&[(0.5, 0.5)], Some((0.5, 1.4))));
        assert!(small.leaves(&[(0.5, 0.5)], Some((0.5, 1.5))));
    }

    #[test]
    fn the_regional_models_carry_their_catalogue_box() {
        let r = ModelRegistry::new(assets());
        let v = taiwan(&r);
        for b in BundledModel::locatable() {
            let want = b.validity().map(Validity::of_box);
            assert_eq!(want.is_some(), b.scope() == Scope::Regional, "{b:?}");
            if b.entry().region == "taiwan" {
                assert_eq!(want, Some(v), "{b:?}");
            }
            assert_eq!(r.validity(&b.into()), want, "{b:?}");
            // Carried by the resolved model.
            assert_eq!(r.resolve(&ModelChoice::new(b)).unwrap().validity, want);
        }
        for id in ["iasp91", "ak135"] {
            assert_eq!(r.validity(&bundled(id).into()), None);
        }
        assert_eq!(r.validity(&ModelId::Custom("mine".into())), None);
        let choice = ModelChoice::new(bundled("tw_ps_h14"));
        for id in ["iasp91", "ak135"] {
            let global = r.resolve_global(&choice, bundled(id)).unwrap();
            assert_eq!(global.validity, None);
        }
        let flat = LayeredModel::new("flat", vec![qn_velocity::Layer::new(0.0, 6.0, 3.5)]);
        assert_eq!(ResolvedModel::layered_only(flat.unwrap()).validity, None);
        // The box is the catalogue's: known without reading a file.
        let empty = ModelRegistry::new(std::env::temp_dir().join("qn-no-velocity-dir"));
        assert_eq!(empty.validity(&bundled("taiwan_h14_1d").into()), Some(v));
        assert_eq!(empty.validity(&bundled("swarm_default").into()), None);
    }

    /// No other region's box takes Taiwan's network (the GDMS station
    /// list) for its own: a Taiwan locate never leaves for Japan's tables.
    #[test]
    fn no_other_region_holds_taiwans_network() {
        let csv = std::fs::read_to_string(assets().join("../stations/GDMSstations.csv")).unwrap();
        let stations: Vec<(f64, f64)> = csv
            .lines()
            .filter_map(|l| {
                let f: Vec<&str> = l.split(',').collect();
                Some((f.get(2)?.parse().ok()?, f.get(3)?.parse().ok()?))
            })
            .collect();
        assert!(stations.len() > 100);
        let r = ModelRegistry::new(assets());
        // All but Dongsha and Taiping (South China Sea) are Taiwan's.
        let taiwan = taiwan(&r);
        let held = stations
            .iter()
            .filter(|&&(la, lo)| taiwan.holds_station(la, lo));
        assert_eq!(held.count(), stations.len() - 2);
        for b in BundledModel::locatable().filter(|b| b.entry().region != "taiwan") {
            let Some(v) = r.validity(&b.into()) else {
                continue;
            };
            let held = stations.iter().filter(|&&(la, lo)| v.holds_station(la, lo));
            assert_eq!(held.count(), 0, "{b:?}");
            assert!(v.leaves(&stations, Some((23.5, 121.0))), "{b:?}");
        }
    }

    fn ids(models: &[BundledModel]) -> Vec<&'static str> {
        models.iter().map(|b| b.id()).collect()
    }

    /// The far models: AK135 and every regional 1-D bundled model, built
    /// once; `others_for` names the same models as `other_region_models`;
    /// `with_far` attaches them. Without the files: an error.
    #[test]
    fn far_models_are_the_global_table_and_the_regional_models_once() {
        let r = ModelRegistry::new(assets());
        let far = r.far_models().unwrap();
        assert!(Arc::ptr_eq(&far, &r.far_models().unwrap()));
        assert_eq!(far.global.name(), bundled("ak135").name());
        assert!(!far.others.is_empty());
        assert!(
            far.others
                .iter()
                .all(|(b, _)| b.scope() == Scope::Regional && b.kind() != Kind::Grid3d)
        );
        let taiwan = ModelId::from(bundled("taiwan_h14_1d"));
        let tohoku = [(38.3, 140.9), (39.0, 141.5), (40.5, 141.3), (37.8, 140.5)];
        let off_tohoku = Some((38.5, 142.5));
        let want: Vec<String> = other_region_models(&taiwan, &tohoku, off_tohoku)
            .iter()
            .map(|b| b.name().to_string())
            .collect();
        let got: Vec<String> = far
            .others_for(&taiwan, &tohoku, off_tohoku)
            .iter()
            .map(|m| m.name().to_string())
            .collect();
        assert!(!want.is_empty());
        assert_eq!(got, want);
        assert!(format!("{far:?}").contains(far.global.name()));
        let flat = LayeredModel::new("flat", vec![qn_velocity::Layer::new(0.0, 6.0, 3.5)]);
        let m = ResolvedModel::layered_only(flat.unwrap());
        assert!(m.far.is_none());
        assert!(m.with_far(Some(far.clone())).far.is_some());
        let empty = ModelRegistry::new(std::env::temp_dir().join("qn-no-velocity-dir"));
        assert!(empty.far_models().is_err());
    }

    /// Other regions' models the desk tries: those whose box holds the
    /// picked stations (and reaches the source), never the chosen model's
    /// region, the smallest box first, at most two.
    #[test]
    fn other_regions_smallest_box_first_at_most_two() {
        let taiwan = ModelId::from(bundled("taiwan_h14_1d"));
        // Northern Honshu's coast: inside JMA2020A's box (and JMA2001's),
        // west of JMA2020B's.
        let tohoku = [
            (38.3, 140.9),
            (39.0, 141.5),
            (40.5, 141.3),
            (37.8, 140.5),
            (39.7, 141.1),
        ];
        let off_tohoku = Some((38.5, 142.5));
        assert_eq!(
            ids(&other_region_models(&taiwan, &tohoku, off_tohoku)),
            ["jma2020a", "jma2001"]
        );
        // Off the coast, where JMA2020A's and B's boxes overlap: B's is the
        // smaller, and JMA2001 is the third, left out.
        let offshore = [(38.0, 143.2), (38.8, 143.6), (39.5, 143.4), (40.2, 144.0)];
        let held: Vec<BundledModel> = ["jma2020a", "jma2020b", "jma2001"]
            .into_iter()
            .map(bundled)
            .collect();
        let area = |b: &BundledModel| Validity::of_box(b.validity().unwrap()).area_km2();
        assert!(area(&held[1]) < area(&held[0]) && area(&held[0]) < area(&held[2]));
        assert!(held.iter().all(|b| {
            !Validity::of_box(b.validity().unwrap()).leaves(&offshore, Some((39.0, 143.5)))
        }));
        assert_eq!(
            ids(&other_region_models(
                &taiwan,
                &offshore,
                Some((39.0, 143.5))
            )),
            ["jma2020b", "jma2020a"]
        );
        // Kyushu–Shikoku: JMA2020C, then JMA2001.
        let kyushu = [(33.6, 130.4), (32.8, 131.0), (33.8, 132.8), (33.2, 131.6)];
        assert_eq!(
            ids(&other_region_models(&taiwan, &kyushu, None)),
            ["jma2020c", "jma2001"]
        );
        // A source beyond JMA2020A's 300 km reach leaves it out.
        let far = Some((44.0, 147.6));
        assert!(Validity::of_box(held[0].validity().unwrap()).distance_km(44.0, 147.6) > 300.0);
        assert_eq!(
            ids(&other_region_models(&taiwan, &tohoku, far)),
            ["jma2001"]
        );
        // Japan's models are the chosen region's: no other region holds it.
        let jma = ModelId::from(bundled("jma2001"));
        assert!(other_region_models(&jma, &tohoku, off_tohoku).is_empty());
        let jma_a = ModelId::from(bundled("jma2020a"));
        assert!(other_region_models(&jma_a, &offshore, None).is_empty());
        // Taiwan's network for a chosen Japanese model: Taiwan's two 1-D
        // models (one box, catalogue order), not the 3-D one.
        let taiwan_net = [(23.5, 121.0), (24.0, 121.3), (22.0, 120.8), (25.1, 121.5)];
        assert_eq!(
            ids(&other_region_models(&jma, &taiwan_net, None)),
            ["taiwan_1d", "taiwan_h14_1d"]
        );
        // A model of no region (Swarm's default, a custom one): every region
        // is another.
        for chosen in [
            ModelId::from(bundled("swarm_default")),
            ModelId::Custom("mine".into()),
        ] {
            assert_eq!(
                ids(&other_region_models(&chosen, &tohoku, off_tohoku)),
                ["jma2020a", "jma2001"]
            );
        }
        // Nowhere a regional model holds, or no known position: none.
        let atlantic = [(10.0, -30.0), (12.0, -28.0)];
        assert!(other_region_models(&taiwan, &atlantic, None).is_empty());
        assert!(other_region_models(&taiwan, &[], off_tohoku).is_empty());
        assert!(other_region_models(&taiwan, &[(f64::NAN, 141.0)], off_tohoku).is_empty());
        // California's network: SCSN's box before NEIC WUS's.
        let socal = [
            (34.0, -118.2),
            (33.5, -116.5),
            (35.4, -119.0),
            (32.8, -115.6),
        ];
        assert_eq!(
            ids(&other_region_models(&taiwan, &socal, None)),
            ["scsn_hk", "neic_wus"]
        );
    }

    /// The registry resolves those models by their catalogue kind, without
    /// station terms, under their display names.
    #[test]
    fn other_regions_resolve_without_terms() {
        let r = ModelRegistry::new(assets());
        let choice = ModelChoice::new(bundled("taiwan_h14_1d")).with_terms(true);
        let tohoku = [(38.3, 140.9), (39.0, 141.5), (40.5, 141.3)];
        let got = r.resolve_other_regions(&choice, &tohoku, Some((38.5, 142.5)));
        let names: Vec<&str> = got.iter().map(ResolvedModel::name).collect();
        assert_eq!(names, ["JMA2020A", "JMA2001"]);
        for m in &got {
            assert!(m.terms.is_none() && !m.global && m.validity.is_some());
            assert!(!m.choice.station_terms);
        }
        // A registry without the files leaves them out.
        let empty = ModelRegistry::new(std::env::temp_dir().join("qn-no-velocity-dir"));
        assert!(
            empty
                .resolve_other_regions(&choice, &tohoku, Some((38.5, 142.5)))
                .is_empty()
        );
    }

    /// A model's 1-D model alone: JMA2001's profile cut into layers (its
    /// times within a second of JMA's table at 300 km), TW-PS-H14's 1-D
    /// fallback; never station terms or tables.
    #[test]
    fn the_1d_model_of_a_table_or_3d_model() {
        let r = ModelRegistry::new(assets());
        let src = Source {
            lat: 39.0,
            lon: 142.0,
            depth_km: 30.0,
        };
        let rcv = Receiver {
            id: "XX.FAR".into(),
            lat: 41.5,
            lon: 140.5,
            elev_km: 0.0,
        };
        let jma = bundled("jma2001");
        let one_d = r.resolve_1d_of(jma).unwrap();
        assert_eq!(one_d.choice, ModelChoice::new(jma));
        assert!(one_d.terms.is_none() && one_d.tables.is_none() && !one_d.global);
        assert!(one_d.validity.is_some());
        let layered = r.layered(&ModelId::Bundled(jma)).unwrap();
        assert!(Arc::ptr_eq(&one_d.layered, &layered));
        let table = r.resolve(&ModelChoice::new(jma)).unwrap();
        for phase in [Phase::P, Phase::S] {
            let got = one_d.model.travel_time(phase, &src, &rcv).expect("1-D");
            let want = layered.travel_time(phase, &src, &rcv).expect("layers");
            assert_eq!(got.time, want.time);
            let tab = table.model.travel_time(phase, &src, &rcv).expect("table");
            assert!(
                (got.time - tab.time).abs() < 1.0,
                "{phase:?} {got:?} {tab:?}"
            );
        }
        let h14 = r.resolve_1d_of(bundled("tw_ps_h14")).unwrap();
        assert_eq!(h14.name(), "Taiwan H14 1-D");
        assert!(h14.tables.is_none() && h14.terms.is_none());
    }

    /// Every bundled regional model resolves by its id and gives finite P
    /// and S, S after P, inside its box, through the catalogue's one path
    /// (tables, layers, and the profile-derived 1-D model of a table).
    #[test]
    fn every_regional_model_resolves_inside_its_box() {
        let r = ModelRegistry::new(assets());
        for b in BundledModel::locatable().filter(|b| b.scope() == Scope::Regional) {
            let res = r.resolve(&ModelChoice::new(b)).unwrap();
            assert_eq!(res.name(), b.name());
            let v = res.validity.expect("a regional box");
            let (lat, lon) = (0.5 * (v.lat_min + v.lat_max), 0.5 * (v.lon_min + v.lon_max));
            let src = Source {
                lat,
                lon,
                depth_km: 10.0,
            };
            let rcv = Receiver {
                id: "XX.NEAR".into(),
                lat: lat + 0.3,
                lon: lon + 0.3,
                elev_km: 0.2,
            };
            assert!(v.holds_station(rcv.lat, rcv.lon));
            for model in [
                res.model.as_ref(),
                res.layered.as_ref() as &dyn TravelTimeModel,
            ] {
                let p = model.travel_time(Phase::P, &src, &rcv).expect("P");
                let s = model.travel_time(Phase::S, &src, &rcv).expect("S");
                assert!(p.time.is_finite() && p.time > 0.0, "{b:?} {p:?}");
                assert!(s.time.is_finite() && s.time > p.time, "{b:?} {s:?}");
                assert!(p.dtdz.is_finite() && s.takeoff_deg.is_finite(), "{b:?}");
            }
        }
    }

    #[test]
    fn resolve_global_is_the_table_without_terms_or_tables() {
        let r = ModelRegistry::new(assets());
        let choice = ModelChoice::new(bundled("tw_ps_h14")).with_terms(true);
        for model in [bundled("iasp91"), bundled("ak135")] {
            let m = r.resolve_global(&choice, model).unwrap();
            assert!(m.global);
            assert_eq!(m.name(), model.name());
            assert!(m.terms.is_none() && m.tables.is_none());
            assert_eq!(m.tables_ready(), 0);
            assert_eq!(m.layered.name(), "Taiwan H14 1-D");
            assert_eq!(m.choice, choice);
            assert!(Arc::ptr_eq(
                &r.table(model).unwrap(),
                &r.table(model).unwrap()
            ));
            assert!(format!("{m:?}").contains("global: true"));
        }
        assert!(!r.resolve(&choice).unwrap().global);
        // A registry without the tables says so.
        let empty = ModelRegistry::new(std::env::temp_dir().join("qn-no-velocity-dir"));
        assert!(empty.table(bundled("ak135")).is_err());
        // Only a table model is a table.
        assert!(r.table(bundled("taiwan_1d")).is_err());
        // The table's time, through the shared model.
        let m = r.resolve_global(&choice, bundled("ak135")).unwrap();
        let table = r.table(bundled("ak135")).unwrap();
        let src = Source {
            lat: 44.0,
            lon: 147.6,
            depth_km: 40.0,
        };
        let rcv = Receiver {
            id: "JP.TEST".into(),
            lat: 43.0,
            lon: 141.3,
            elev_km: 0.0,
        };
        let got = m.travel_time(Phase::P, &src, &rcv).unwrap();
        assert_eq!(Some(got), table.travel_time(Phase::P, &src, &rcv));
    }

    #[test]
    fn layered_models_terms_and_resolve() {
        let r = ModelRegistry::new(assets());
        assert_eq!(r.velocity_dir(), assets().as_path());
        let a = r.layered(&bundled("taiwan_1d").into()).unwrap();
        let b = r.layered(&bundled("taiwan_1d").into()).unwrap();
        assert!(Arc::ptr_eq(&a, &b), "loaded once");
        assert_eq!(a.name(), "Taiwan 1-D");
        let fb = r.layered(&bundled("tw_ps_h14").into()).unwrap();
        assert_eq!(fb.name(), "Taiwan H14 1-D");
        assert!(r.layered(&ModelId::Custom("nope".into())).is_err());
        assert!(r.layered(&bundled("ak135").into()).is_err(), "no 1-D model");
        let terms = r
            .station_terms(&bundled("taiwan_1d").into())
            .unwrap()
            .expect("the Taiwan models' terms");
        assert!(terms.len() > 50, "{}", terms.len());
        // One file, loaded once, for every Taiwan model.
        for id in ["taiwan_1d", "taiwan_h14_1d", "tw_ps_h14"] {
            let again = r.station_terms(&bundled(id).into()).unwrap().unwrap();
            assert!(Arc::ptr_eq(&terms, &again), "{id}");
        }
        // Swarm's model and custom models have none.
        assert!(
            r.station_terms(&bundled("swarm_default").into())
                .unwrap()
                .is_none()
        );
        assert!(
            r.station_terms(&ModelId::Custom("x".into()))
                .unwrap()
                .is_none()
        );
        let swarm = ModelChoice::new(bundled("swarm_default")).with_terms(true);
        let swarm = r.resolve(&swarm).unwrap();
        assert_eq!(swarm.name(), "Swarm default");
        assert!(swarm.terms.is_none());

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
        let plain = r.resolve(&ModelChoice::new(bundled("taiwan_1d"))).unwrap();
        assert_eq!(plain.name(), "Taiwan 1-D");
        assert!(plain.tables.is_none() && plain.terms.is_none());
        let with = r
            .resolve(&ModelChoice::new(bundled("taiwan_1d")).with_terms(true))
            .unwrap();
        assert_eq!(with.name(), "Taiwan 1-D + station terms");
        let t0 = plain.travel_time(Phase::P, &src, &rcv).unwrap().time;
        let t1 = with.travel_time(Phase::P, &src, &rcv).unwrap().time;
        let term = terms.term("TW.ALS", Phase::P, src.lat, src.lon, src.depth_km);
        assert!((t1 - t0 - term).abs() < 1e-12 && term != 0.0);
        // 3-D without a cache: the 1-D fallback everywhere
        let d3 = r.resolve(&ModelChoice::new(bundled("tw_ps_h14"))).unwrap();
        assert_eq!(d3.name(), "TW-PS-H14 3-D");
        assert_eq!(d3.tables_ready(), 0);
        let h14 = r
            .resolve(&ModelChoice::new(bundled("taiwan_h14_1d")))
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
        assert_eq!(r.available().len(), BundledModel::locatable().count() + 1);
        let res = r.resolve(&ModelChoice::new(id.clone())).unwrap();
        assert_eq!(res.name(), "My model");
        assert!(!ModelChoice::new(id).is_3d());
        assert!(ModelChoice::new(bundled("tw_ps_h14")).is_3d());
        assert_eq!(
            ModelChoice::default().model,
            ModelId::Bundled(bundled("taiwan_h14_1d"))
        );
        let lo =
            ResolvedModel::layered_only(LayeredModel::from_vel_str("lo", "0 6.0 3.5\n").unwrap());
        assert_eq!(lo.name(), "lo");
        let t = StationTerms::from_static_csv("station,p,s\nALS,1.0,2.0\n", "test").unwrap();
        r.set_station_terms(t);
        let mine = ModelId::Custom("My model".into());
        for model in [
            mine,
            bundled("taiwan_1d").into(),
            bundled("swarm_default").into(),
        ] {
            let terms = r.station_terms(&model).unwrap().expect("the given terms");
            assert_eq!(terms.len(), 1);
        }
        let s = serde_json::to_string(&ModelChoice::new(bundled("taiwan_1d"))).unwrap();
        assert!(s.contains(r#"{"Bundled":"Taiwan 1-D"}"#), "{s}");
        assert!(serde_json::from_str::<ModelId>(r#"{"Bundled":"nope"}"#).is_err());
        assert_eq!(
            serde_json::from_str::<ModelId>(r#"{"Custom":"x"}"#).unwrap(),
            ModelId::Custom("x".into())
        );
        assert_eq!(
            serde_json::from_str::<ModelChoice>(&s).unwrap(),
            ModelChoice::new(bundled("taiwan_1d"))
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
