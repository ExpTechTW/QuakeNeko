//! The report picture of a simulation.

use qn_report::{
    TsunamiCautionInput, TsunamiCoastInput, TsunamiDiagnosticsInput, TsunamiEquations,
    TsunamiEventInput, TsunamiFaultInput, TsunamiFaultReference, TsunamiGaugeInput, TsunamiGiver,
    TsunamiGridInput, TsunamiGroup, TsunamiModelInput, TsunamiParameterInput, TsunamiProvenance,
    TsunamiReportInput, TsunamiValue, TsunamiZoneInput,
};
use qn_tsunami::model::{Equations, model};
use qn_tsunami::outcome::{CoastPoint, CoastZone, Diagnostics, Gauge, GridOutcome};
use qn_tsunami::setup::{Area, Caution, Giver, GridPlan, Group, Parameter, Provenance, Value};
use qn_tsunami::{Fault, FaultReference, Model, Outcome, Setup};

const SLAB2: &str = "Slab2（板塊介面）：Hayes et al. (2018), Science 362, 58–61";
const JMA_STATIONS: &str = "日本潮位站：氣象廳（気象庁ホームページ），經編輯";
const IOC_STATIONS: &str = "潮位站：Flanders Marine Institute (VLIZ) & IOC, Sea level station monitoring facility, doi:10.14284/482";
const DART_STATIONS: &str = "DART 海嘯浮標：NOAA National Data Buoy Center";
const JMA_ZONES: &str = "日本海嘯預報區：氣象廳（気象庁ホームページ），經編輯";
const CWA_ZONES: &str = "臺灣沿海分區：中央氣象署「海嘯資訊發布作業說明」(2014)";

/// Draws the picture.
pub(super) fn render(
    outcome: &Outcome,
    theme: qn_report::Theme,
    fonts: &qn_report::Fonts,
    tz_offset_secs: i32,
    version: &str,
) -> Result<Vec<u8>, String> {
    let input = input(outcome, qn_core::time::now(), tz_offset_secs, version);
    qn_report::render_tsunami_report(&input, theme, fonts)
}

/// `outcome` as the picture takes it; `created` is when it is made.
fn input<'a>(
    outcome: &'a Outcome,
    created: f64,
    tz_offset_secs: i32,
    version: &'a str,
) -> TsunamiReportInput<'a> {
    let setup = &outcome.setup;
    TsunamiReportInput {
        event: TsunamiEventInput {
            name: setup.name.as_deref(),
            time: setup.time,
            lat: setup.lat,
            lon: setup.lon,
            depth_km: setup.depth_km,
            mw: setup.mw,
        },
        model: model_of(setup),
        faults: setup.faults.iter().map(fault).collect(),
        grids: outcome.grids.iter().zip(&setup.grids).map(grid).collect(),
        coast: outcome.coast.iter().map(coast).collect(),
        zones: outcome.zones.iter().map(zone).collect(),
        gauges: outcome.gauges.iter().map(gauge).collect(),
        parameters: setup.parameters.iter().map(parameter).collect(),
        cautions: setup.cautions.iter().map(caution).collect(),
        diagnostics: diagnostics(&outcome.diagnostics),
        duration_s: setup.duration_s,
        arrival_m: setup.arrival_m,
        credits: credits(outcome),
        utc_offset_s: tz_offset_secs,
        created,
        app_version: version,
    }
}

/// The data sets behind the results, besides the depths and the basemap, whose
/// lines the picture has itself.
fn credits(outcome: &Outcome) -> Vec<&'static str> {
    let from = |ids: &str| outcome.gauges.iter().any(|g| g.id.starts_with(ids));
    let along = |ids: &str| outcome.zones.iter().any(|z| z.id.starts_with(ids));
    [
        (uses_slab(&outcome.setup), SLAB2),
        (from("jma-"), JMA_STATIONS),
        (from("ioc-"), IOC_STATIONS),
        (from("dart-"), DART_STATIONS),
        (along("jma-"), JMA_ZONES),
        (along("cwa-"), CWA_ZONES),
    ]
    .into_iter()
    .filter_map(|(used, line)| used.then_some(line))
    .collect()
}

/// Whether a plate interface was found: at the place, or near it.
fn uses_slab(setup: &Setup) -> bool {
    setup
        .parameters
        .iter()
        .any(|p| p.key == "slab" && matches!(p.value, Value::Text(_)) || p.method == "slab_nearby")
}

fn model_of(setup: &Setup) -> TsunamiModelInput<'static> {
    let &Model {
        id: _,
        name,
        institute,
        countries,
        equations,
        inundation,
        friction,
        coriolis,
        reference,
        url,
    } = model(setup.model);
    // What the list of parameters says; it knows the grids.
    let linear_outside = setup
        .parameters
        .iter()
        .any(|p| p.value == Value::Word("linear_outside"));
    TsunamiModelInput {
        name,
        institute,
        countries,
        equations: match equations {
            _ if linear_outside => TsunamiEquations::LinearOutside,
            Equations::LinearShallowWater => TsunamiEquations::LinearShallowWater,
            Equations::NonlinearShallowWater => TsunamiEquations::NonlinearShallowWater,
            Equations::Boussinesq => TsunamiEquations::Boussinesq,
        },
        inundation,
        friction,
        coriolis,
        reference,
        url,
    }
}

fn fault(f: &Fault) -> TsunamiFaultInput {
    TsunamiFaultInput {
        lat: f.lat,
        lon: f.lon,
        depth_km: f.depth_km,
        reference: match f.reference {
            FaultReference::Centre => TsunamiFaultReference::Centre,
            FaultReference::TopCentre => TsunamiFaultReference::TopCentre,
            FaultReference::TopCorner => TsunamiFaultReference::TopCorner,
        },
        strike: f.strike,
        dip: f.dip,
        rake: f.rake,
        length_km: f.length_km,
        width_km: f.width_km,
        slip_m: f.slip_m,
        start_s: f.start_s,
        rise_s: f.rise_s,
    }
}

fn grid<'a>((g, plan): (&'a GridOutcome, &GridPlan)) -> TsunamiGridInput<'a> {
    let (west, east, south, north) = g.depth.grid.edges();
    TsunamiGridInput {
        west,
        east,
        south,
        north,
        nx: g.depth.grid.nx,
        ny: g.depth.grid.ny,
        cells_per_degree: plan.cells_per_degree,
        parent: plan.parent,
        depth_source: &g.source.name,
        depth_source_per_degree: g.source.cells_per_degree,
        depth_wanted_per_degree: g.source.wanted_cells_per_degree,
        depth_problem: g.source.problem.as_deref().unwrap_or(""),
        depth: &g.depth.data,
        uplift: &g.uplift.data,
        initial: &g.initial.data,
        max_eta: &g.max_eta.data,
        arrival_s: &g.arrival_s.data,
        max_speed: &g.max_speed.data,
    }
}

fn coast(p: &CoastPoint) -> TsunamiCoastInput {
    TsunamiCoastInput {
        lat: p.lat,
        lon: p.lon,
        height_m: p.height_m,
        arrival_s: p.arrival_s,
    }
}

fn zone(z: &CoastZone) -> TsunamiZoneInput<'_> {
    TsunamiZoneInput {
        name: &z.name,
        country: &z.country,
        height_m: z.height_m,
        class: z.class,
        mean_m: z.mean_m,
        max_m: z.max_m,
        max_lat: z.max_lat,
        max_lon: z.max_lon,
        arrival_s: z.arrival_s,
        points: z.points,
    }
}

fn gauge(g: &Gauge) -> TsunamiGaugeInput<'_> {
    TsunamiGaugeInput {
        id: &g.id,
        name: &g.name,
        lat: g.lat,
        lon: g.lon,
        distance_km: g.distance_km,
        depth_m: g.depth_m,
        cell_km: g.cell_km,
        step_s: g.step_s,
        eta: &g.eta,
        arrival_s: g.arrival_s,
        max_m: g.max_m,
        max_time_s: g.max_time_s,
        min_m: g.min_m,
    }
}

fn parameter(p: &Parameter) -> TsunamiParameterInput<'_> {
    TsunamiParameterInput {
        group: match p.group {
            Group::Event => TsunamiGroup::Event,
            Group::Fault => TsunamiGroup::Fault,
            Group::SeaFloor => TsunamiGroup::SeaFloor,
            Group::Model => TsunamiGroup::Model,
            Group::Grid => TsunamiGroup::Grid,
            Group::Output => TsunamiGroup::Output,
        },
        key: p.key,
        value: match &p.value {
            Value::Number(v) => TsunamiValue::Number(*v),
            Value::Text(text) => TsunamiValue::Text(text),
            Value::Word(key) => TsunamiValue::Word(key),
            Value::Flag(on) => TsunamiValue::Flag(*on),
            Value::Time(t) => TsunamiValue::Time(*t),
            &Value::Area(Area {
                west,
                east,
                south,
                north,
            }) => TsunamiValue::Area {
                west,
                east,
                south,
                north,
            },
            Value::None => TsunamiValue::None,
        },
        unit: p.unit,
        decimals: p.decimals,
        provenance: provenance(p.provenance),
        method: p.method,
    }
}

fn provenance(from: Provenance) -> TsunamiProvenance {
    match from {
        Provenance::Entered | Provenance::Event(Giver::User) => TsunamiProvenance::Entered,
        Provenance::Event(Giver::Hypocentre) => TsunamiProvenance::Event(TsunamiGiver::Hypocentre),
        Provenance::Event(Giver::HeldDepth) => TsunamiProvenance::Event(TsunamiGiver::HeldDepth),
        Provenance::Event(Giver::Magnitude) => TsunamiProvenance::Event(TsunamiGiver::Magnitude),
        Provenance::Event(Giver::Cmt) => TsunamiProvenance::Event(TsunamiGiver::Cmt),
        Provenance::Event(Giver::WPhase) => TsunamiProvenance::Event(TsunamiGiver::WPhase),
        Provenance::Derived => TsunamiProvenance::Derived,
        Provenance::Default => TsunamiProvenance::Default,
        Provenance::Assumed => TsunamiProvenance::Assumed,
        Provenance::Missing => TsunamiProvenance::Missing,
        Provenance::Unused => TsunamiProvenance::Unused,
    }
}

fn caution(c: &Caution) -> TsunamiCautionInput<'_> {
    TsunamiCautionInput {
        key: c.key,
        values: &c.values,
    }
}

fn diagnostics(d: &Diagnostics) -> TsunamiDiagnosticsInput {
    let &Diagnostics {
        steps,
        step_s,
        courant,
        displaced_m3,
        energy_j,
        cells,
        elapsed_s,
    } = d;
    TsunamiDiagnosticsInput {
        steps,
        step_s,
        courant,
        displaced_m3,
        energy_j,
        cells,
        elapsed_s,
    }
}

#[cfg(test)]
mod tests {
    use qn_report::tsunami_words as words;
    use qn_tsunami::ModelId;
    use qn_tsunami::model::MODELS;
    use qn_tsunami::resolve::{CAUTION_KEYS, METHOD_KEYS, PARAMETER_KEYS};
    use qn_tsunami::scaling::SCALINGS;
    use qn_tsunami::setup::{Detail, Entry, OpenEdge, Request};

    use super::*;
    use crate::tsunami::tests::{outcome, request};

    fn settle(request: &Request) -> Setup {
        qn_tsunami::resolve(request, None).expect("a set-up")
    }

    #[test]
    fn the_picture_has_a_word_for_every_key() {
        let none = |keys: &[&'static str], known: &dyn Fn(&str) -> bool| -> Vec<&'static str> {
            keys.iter().copied().filter(|key| !known(key)).collect()
        };
        assert_eq!(
            none(&PARAMETER_KEYS, &|k| words::parameter(k).is_some()),
            [""; 0]
        );
        assert_eq!(none(&METHOD_KEYS, &|k| words::method(k).is_some()), [""; 0]);
        let sentence = |k: &str| words::caution(k, &[1.0; 8]).is_some();
        assert_eq!(none(&CAUTION_KEYS, &sentence), [""; 0]);
    }

    /// The words that stand as values, over the choices a request has.
    #[test]
    fn the_picture_has_a_word_for_every_choice() {
        let given = |set: &dyn Fn(&mut Request)| {
            let mut r = request("a");
            set(&mut r);
            settle(&r)
        };
        let mut setups = Vec::new();
        for m in &MODELS {
            setups.push(given(&|r| r.run.model = Some(Entry::user(m.id))));
        }
        for s in &SCALINGS {
            setups.push(given(&|r| r.source.scaling = Some(Entry::user(s.id))));
        }
        for detail in [Detail::Fast, Detail::Standard, Detail::Fine] {
            setups.push(given(&|r| r.run.detail = Some(Entry::user(detail))));
        }
        for edge in [OpenEdge::Radiation, OpenEdge::Sponge] {
            setups.push(given(&|r| r.run.edge = Some(Entry::user(edge))));
        }
        for reference in [
            FaultReference::Centre,
            FaultReference::TopCentre,
            FaultReference::TopCorner,
        ] {
            setups.push(given(&|r| {
                r.source.reference = Some(Entry::user(reference))
            }));
        }
        for p in setups.iter().flat_map(|s| &s.parameters) {
            if let Value::Word(word) = p.value {
                assert!(words::value(p.key, word).is_some(), "{}: {word}", p.key);
            }
        }
    }

    /// COMCOT is linear on its outer grid only when it has another one.
    #[test]
    fn the_picture_names_the_equations_of_the_grids() {
        for (detail, grids, equations) in [
            (Detail::Fast, 1, TsunamiEquations::NonlinearShallowWater),
            (Detail::Standard, 2, TsunamiEquations::LinearOutside),
        ] {
            let mut r = request("a");
            r.run.model = Some(Entry::user(ModelId::Comcot));
            r.run.detail = Some(Entry::user(detail));
            let setup = settle(&r);
            assert_eq!(setup.grids.len(), grids);
            assert_eq!(model_of(&setup).equations, equations);
        }
    }

    #[test]
    fn the_input_is_the_outcome() {
        let mut made = outcome(&settle(&request("a")));
        made.gauges[0].id = "ioc-abas".into();
        let input = input(&made, 1.7e9, 28_800, "1.0");
        assert_eq!(input.event.name, Some("a"));
        assert_eq!((input.event.lat, input.event.lon), (38.0, 143.0));
        assert_eq!(input.model.name, model(made.setup.model).name);
        let grid = &input.grids[0];
        assert_eq!(
            (grid.west, grid.east, grid.nx, grid.ny),
            (140.0, 144.0, 4, 2)
        );
        assert_eq!(grid.uplift, made.grids[0].uplift.data);
        assert_eq!(grid.depth_source, "made up");
        assert_eq!(input.parameters.len(), made.setup.parameters.len());
        assert_eq!(input.gauges[0].eta.len(), 3);
        // Without a plate, a zone or another station there is one line.
        assert_eq!(input.credits, [IOC_STATIONS]);
    }

    #[test]
    fn the_credits_name_what_was_used() {
        let mut made = outcome(&settle(&request("a")));
        assert_eq!(credits(&made), [""; 0]);
        let line = made.setup.parameters.iter_mut().find(|p| p.key == "slab");
        line.expect("a line").value = Value::Text("kur".into());
        assert_eq!(credits(&made), [SLAB2]);
    }

    #[test]
    fn the_picture_is_a_png() {
        let made = outcome(&settle(&request("a")));
        let fonts = crate::assets::load_report_fonts(None).unwrap();
        let png = render(&made, qn_report::Theme::Dark, &fonts, 28_800, "1.0").unwrap();
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        let width = u32::from_be_bytes(png[16..20].try_into().unwrap());
        assert_eq!(width, 2560);
    }
}
