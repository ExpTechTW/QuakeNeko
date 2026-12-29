//! Completes a [`Request`].
//!
//! The order of the work: the place and the magnitude have to be given. The depth
//! and the mechanism come from the plate interface when the earthquake can lie on
//! it, else they are assumed and a caution says so. The kind of earthquake picks
//! the relation for the fault size. What is missing of length, width and slip
//! follows from the moment first and from the relation second. The place picks the
//! model; the magnitude, the area and the simulated time follow from each other.
//!
//! Every value that a run uses is in the list of parameters.

mod keys;
mod plan;
mod source;

use serde::Serialize;

use crate::bathymetry::DepthSource;
use crate::model::{self, Equations};
use crate::setup::{
    Area, Caution, Entry, Giver, Group, OpenEdge, Parameter, Provenance, Request, Setup, Value,
};
use crate::slab::SlabPoint;
use crate::{Error, ModelId, World, bathymetry, solver};

pub use keys::{CAUTION_KEYS, METHOD_KEYS, PARAMETER_KEYS, WORD_KEYS};
pub use plan::estimate_steps;

/// Settles every value of `request` and lists all of them. Fails when a value is
/// impossible or when the place or the size of the earthquake is missing. Without a
/// `world`, plate interfaces and depths of the sea are not known.
pub fn resolve(request: &Request, world: Option<&World>) -> Result<Setup, Error> {
    let ground = Ground {
        slab: &|lat, lon| world?.slabs.at(lat, lon),
        water_m: &|lat, lon| world?.bathymetry.water_m(lat, lon),
    };
    resolve_on(request, &ground)
}

/// What the ground of a place, at latitude and longitude, tells of an earthquake.
struct Ground<'a> {
    /// The plate interface under it.
    slab: &'a dyn Fn(f64, f64) -> Option<SlabPoint>,
    /// Depth of the sea, m; 0 on land.
    water_m: &'a dyn Fn(f64, f64) -> Option<f64>,
}

fn resolve_on(request: &Request, ground: &Ground<'_>) -> Result<Setup, Error> {
    let mut list = List::default();
    let source = source::settle(&request.source, ground, &mut list)?;
    let run = &request.run;

    // The sea floor.
    list.word(
        Group::SeaFloor,
        "elastic_model",
        &"okada",
        Provenance::Default,
        "usual",
    );
    let usual =
        |v: Option<Entry<bool>>, value| settled(v, || (value, Provenance::Default, "usual"));
    let horizontal = usual(request.source.horizontal, true);
    list.flag(Group::SeaFloor, "horizontal", horizontal);
    let kajiura = usual(request.source.kajiura, true);
    list.flag(Group::SeaFloor, "kajiura", kajiura);
    list.none(
        Group::SeaFloor,
        "bathymetry",
        Provenance::Missing,
        "after_start",
    );
    check("sea_level_m", run.sea_level_m, -20.0, 20.0)?;
    let sea_level = settled(run.sea_level_m, || {
        (0.0, Provenance::Default, "mean_sea_level")
    });
    list.number(Group::SeaFloor, "sea_level_m", "m", 2, sea_level);
    let fixed = |value| Settled {
        value,
        provenance: Provenance::Default,
        method: "fixed",
    };
    let shallowest = fixed(f64::from(bathymetry::SHALLOWEST_M));
    list.number(Group::SeaFloor, "min_water_m", "m", 0, shallowest);
    let pond = fixed(bathymetry::POND_KM2);
    list.number(Group::SeaFloor, "pond_km2", "km²", 0, pond);

    // The model.
    let (recommended, reason) = model::recommend(source.lat, source.lon);
    let id = settled(run.model, || (recommended, Provenance::Derived, reason));
    list.word(Group::Model, "model", &id.value, id.provenance, id.method);
    list.word(
        Group::Model,
        "recommended_model",
        &recommended,
        Provenance::Derived,
        reason,
    );
    let id = id.value;
    let info = model::model(id);
    // The grids and the time.
    let mut of_grids = List::default();
    let plan = plan::settle(run, &source, id, &mut of_grids)?;
    // COMCOT is linear on its outer grid, when it has another one.
    let linear_outside = id == ModelId::Comcot && plan.grids.len() > 1;
    let equations = if linear_outside {
        "linear_outside"
    } else {
        name(&info.equations)
    };
    list.word(
        Group::Model,
        "equations",
        &equations,
        Provenance::Derived,
        "of_model",
    );
    list.flag(
        Group::Model,
        "inundation",
        Settled::derived(info.inundation, "of_model"),
    );
    match solver::land_limit_m(id) {
        Some(limit) => list.number(Group::Model, "land_limit_m", "m", 0, fixed(limit)),
        None => list.absent(Group::Model, "land_limit_m", false),
    }
    let coriolis = usual(run.coriolis, true);
    if info.coriolis {
        list.flag(Group::Model, "coriolis", coriolis);
    } else {
        list.absent(Group::Model, "coriolis", run.coriolis.is_some());
    }
    check("manning", run.manning, 0.0, 0.2)?;
    let manning = settled(run.manning, || (0.025, Provenance::Default, "usual"));
    if info.friction {
        list.number(Group::Model, "manning", "s/m^⅓", 3, manning);
    } else {
        list.absent(Group::Model, "manning", run.manning.is_some());
    }
    check("min_depth_m", run.min_depth_m, 0.1, 1000.0)?;
    let min_depth = settled(run.min_depth_m, || (10.0, Provenance::Default, "usual"));
    if linear_outside || info.equations == Equations::LinearShallowWater {
        list.number(Group::Model, "min_depth_m", "m", 1, min_depth);
    } else if id == ModelId::Comcot {
        let provenance = unused(run.min_depth_m.is_some());
        list.none(Group::Model, "min_depth_m", provenance, "one_grid");
    } else {
        list.absent(Group::Model, "min_depth_m", run.min_depth_m.is_some());
    }
    let edge = settled(run.edge, || {
        (OpenEdge::Radiation, Provenance::Default, "usual")
    });
    list.word(
        Group::Model,
        "edge",
        &edge.value,
        edge.provenance,
        edge.method,
    );
    if edge.value == OpenEdge::Sponge {
        let width = fixed(solver::sponge_cells(id) as f64);
        list.number(Group::Model, "sponge_cells", "", 0, width);
    } else {
        let method = "radiation_edge";
        list.none(Group::Model, "sponge_cells", Provenance::Missing, method);
    }

    list.append(of_grids);

    // The results.
    check("arrival_m", run.arrival_m, 1e-4, 10.0)?;
    let arrival = settled(run.arrival_m, || (0.01, Provenance::Default, "usual"));
    list.number(Group::Output, "arrival_m", "m", 3, arrival);
    for g in &run.gauges {
        within("gauges", g.lat, -90.0, 90.0)?;
        within("gauges", g.lon, -180.0, 360.0)?;
    }
    if run.gauges.is_empty() {
        list.none(Group::Output, "gauges", Provenance::Missing, "not_given");
    } else {
        list.number(
            Group::Output,
            "gauges",
            "",
            0,
            Settled {
                value: run.gauges.len() as f64,
                provenance: Provenance::Entered,
                method: "",
            },
        );
    }

    if !info.inundation {
        list.caution("no_inundation", &[]);
    }
    Ok(Setup {
        model: id,
        name: request.source.name.as_ref().map(|n| n.value.clone()),
        time: request.source.time.map(|t| t.value),
        lat: source.lat,
        lon: source.lon,
        depth_km: request.source.depth_km.map(|d| d.value),
        mw: source.mw,
        faults: source.faults,
        horizontal: horizontal.value,
        kajiura: kajiura.value,
        grids: plan.grids,
        duration_s: plan.hours * 3600.0,
        step_s: run.step_s.map(|s| s.value),
        courant: plan.courant,
        manning: manning.value,
        coriolis: coriolis.value,
        min_depth_m: min_depth.value,
        edge: edge.value,
        sea_level_m: sea_level.value,
        arrival_m: arrival.value,
        gauges: run.gauges.clone(),
        parameters: list.parameters,
        cautions: list.cautions,
    })
}

impl Setup {
    /// Puts in what is only known when the run has started: the step of the outer
    /// grid and where the depths of each grid came from.
    pub(crate) fn started(mut self, step_s: f64, depths: &[&DepthSource]) -> Self {
        self.step_s = Some(step_s);
        let mut names: Vec<String> = Vec::new();
        for d in depths.iter().filter(|d| d.cells_per_degree > 0) {
            let name = format!("{} ({}″)", d.name, 3600.0 / f64::from(d.cells_per_degree));
            if !names.contains(&name) {
                names.push(name);
            }
        }
        for p in &mut self.parameters {
            match p.key {
                "step_s" => p.value = Value::Number(step_s),
                "bathymetry" if !names.is_empty() => {
                    p.value = Value::Text(names.join(", "));
                    p.provenance = Provenance::Default;
                    p.method = "";
                }
                _ => {}
            }
        }
        let arc_seconds = |per_degree: u32| 3600.0 / f64::from(per_degree);
        self.cautions.extend(
            depths
                .iter()
                .filter(|d| d.wanted_cells_per_degree > d.cells_per_degree)
                .filter(|d| d.cells_per_degree > 0)
                .max_by_key(|d| d.wanted_cells_per_degree)
                .map(|d| Caution {
                    key: "depth_coarser",
                    values: vec![
                        arc_seconds(d.wanted_cells_per_degree),
                        arc_seconds(d.cells_per_degree),
                    ],
                }),
        );
        self
    }
}

/// A value with where it came from.
#[derive(Clone, Copy, Debug)]
struct Settled<T> {
    value: T,
    provenance: Provenance,
    method: &'static str,
}

/// Where a value came from that is not used.
fn unused(given: bool) -> Provenance {
    if given {
        Provenance::Unused
    } else {
        Provenance::Missing
    }
}

/// The decimals that `value` was written with, 6 at most.
fn places(value: f64) -> u8 {
    (0..6)
        .find(|n| {
            let scaled = value * 10f64.powi(*n);
            (scaled - scaled.round()).abs() < 1e-6 + 1e-9 * scaled.abs()
        })
        .unwrap_or(6) as u8
}

fn provenance(from: Giver) -> Provenance {
    match from {
        Giver::User => Provenance::Entered,
        other => Provenance::Event(other),
    }
}

impl<T> Settled<T> {
    fn given(entry: Entry<T>) -> Self {
        Self {
            value: entry.value,
            provenance: provenance(entry.from),
            method: "",
        }
    }

    fn derived(value: T, method: &'static str) -> Self {
        Self {
            value,
            provenance: Provenance::Derived,
            method,
        }
    }

    /// Another value from the same place.
    fn with(self, value: T) -> Self {
        Self { value, ..self }
    }
}

/// The given value, or what `otherwise` makes.
fn settled<T>(
    given: Option<Entry<T>>,
    otherwise: impl FnOnce() -> (T, Provenance, &'static str),
) -> Settled<T> {
    given.map_or_else(
        || {
            let (value, provenance, method) = otherwise();
            Settled {
                value,
                provenance,
                method,
            }
        },
        Settled::given,
    )
}

fn within(key: &'static str, value: f64, least: f64, most: f64) -> Result<(), Error> {
    if (least..=most).contains(&value) {
        Ok(())
    } else {
        Err(Error::Input(
            key,
            format!("{value} is not between {least} and {most}"),
        ))
    }
}

fn check(key: &'static str, given: Option<Entry<f64>>, least: f64, most: f64) -> Result<(), Error> {
    given.map_or(Ok(()), |e| within(key, e.value, least, most))
}

/// The lists that `resolve` fills.
#[derive(Default)]
struct List {
    parameters: Vec<Parameter>,
    cautions: Vec<Caution>,
}

impl List {
    fn append(&mut self, mut other: Self) {
        self.parameters.append(&mut other.parameters);
        self.cautions.append(&mut other.cautions);
    }

    fn put(
        &mut self,
        group: Group,
        key: &'static str,
        value: Value,
        (unit, decimals): (&'static str, u8),
        provenance: Provenance,
        method: &'static str,
    ) {
        self.parameters.push(Parameter {
            group,
            key,
            value,
            unit,
            decimals,
            provenance,
            method,
        });
    }

    fn number(
        &mut self,
        group: Group,
        key: &'static str,
        unit: &'static str,
        decimals: u8,
        v: Settled<f64>,
    ) {
        let value = Value::Number(v.value);
        // What the user wrote is shown as it was written.
        let decimals = if v.provenance == Provenance::Entered {
            decimals.max(places(v.value))
        } else {
            decimals
        };
        self.put(group, key, value, (unit, decimals), v.provenance, v.method);
    }

    /// A number that follows from others.
    fn derived(
        &mut self,
        group: Group,
        key: &'static str,
        unit: &'static str,
        decimals: u8,
        value: f64,
        method: &'static str,
    ) {
        self.number(group, key, unit, decimals, Settled::derived(value, method));
    }

    fn flag(&mut self, group: Group, key: &'static str, v: Settled<bool>) {
        self.put(
            group,
            key,
            Value::Flag(v.value),
            ("", 0),
            v.provenance,
            v.method,
        );
    }

    fn text(&mut self, group: Group, key: &'static str, text: String, provenance: Provenance) {
        self.put(group, key, Value::Text(text), ("", 0), provenance, "");
    }

    /// A word that the interface translates, given as a type that `serde` writes
    /// as one of [`WORD_KEYS`].
    fn word(
        &mut self,
        group: Group,
        key: &'static str,
        word: &impl Serialize,
        provenance: Provenance,
        method: &'static str,
    ) {
        self.put(
            group,
            key,
            Value::Word(name(word)),
            ("", 0),
            provenance,
            method,
        );
    }

    fn area(&mut self, group: Group, key: &'static str, v: Settled<Area>) {
        let a = v.value;
        let decimals = [a.west, a.east, a.south, a.north].map(places);
        let decimals = decimals.into_iter().fold(2, u8::max).min(4);
        self.put(
            group,
            key,
            Value::Area(v.value),
            ("°", decimals),
            v.provenance,
            v.method,
        );
    }

    fn none(
        &mut self,
        group: Group,
        key: &'static str,
        provenance: Provenance,
        method: &'static str,
    ) {
        self.put(group, key, Value::None, ("", 0), provenance, method);
    }

    /// A value the model has no use for.
    fn absent(&mut self, group: Group, key: &'static str, given: bool) {
        self.none(group, key, unused(given), "not_in_model");
    }

    fn caution(&mut self, key: &'static str, values: &[f64]) {
        self.cautions.push(Caution {
            key,
            values: values.to_vec(),
        });
    }
}

/// The word in [`WORD_KEYS`] that `serde` writes for a value.
fn name(word: &impl Serialize) -> &'static str {
    let written = serde_json::to_value(word).ok();
    let written = written.as_ref().and_then(|v| v.as_str());
    WORD_KEYS
        .iter()
        .find(|k| Some(**k) == written)
        .expect("every word is in the list")
}

#[cfg(test)]
mod tests;
