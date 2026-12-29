use super::*;
use crate::fault::{Fault, FaultReference};
use crate::grid::Geometry;
use crate::okada::Rupture;
use crate::scaling::{self, ScalingId};
use crate::setup::{Detail, GaugePoint, RunRequest, SourceRequest};

type SlabAt = dyn Fn(f64, f64) -> Option<SlabPoint>;

/// A plate that dips to the west under Japan from a trench at 144° E.
fn japan(_: f64, lon: f64) -> Option<SlabPoint> {
    let west = (144.0 - lon) * 88.0;
    (0.0..600.0).contains(&west).then_some(SlabPoint {
        slab: *b"kur",
        depth_km: 8.0 + west * 0.2,
        strike: 200.0,
        dip: 11.0,
    })
}

fn no_slab(_: f64, _: f64) -> Option<SlabPoint> {
    None
}

fn from<T>(value: T, from: Giver) -> Option<Entry<T>> {
    Some(Entry { value, from })
}

fn typed<T>(value: T) -> Option<Entry<T>> {
    Some(Entry::user(value))
}

fn request(lat: f64, lon: f64, mw: f64) -> Request {
    Request {
        source: SourceRequest {
            lat: typed(lat),
            lon: typed(lon),
            mw: typed(mw),
            ..SourceRequest::default()
        },
        run: RunRequest::default(),
    }
}

fn resolve_with(request: &Request, slab: &SlabAt) -> Result<Setup, Error> {
    resolve_over(request, slab, &|_, _| None)
}

fn resolve_over(
    request: &Request,
    slab: &SlabAt,
    water_m: &dyn Fn(f64, f64) -> Option<f64>,
) -> Result<Setup, Error> {
    resolve_on(request, &Ground { slab, water_m })
}

fn settle(request: &Request, slab: &SlabAt) -> Setup {
    let setup = resolve_with(request, slab).unwrap();
    known(&setup);
    setup
}

/// Every key is in its list, and the lines stand in the order of the report.
fn known(setup: &Setup) {
    let mut last = 0;
    for p in &setup.parameters {
        let place = PARAMETER_KEYS.iter().position(|k| *k == p.key);
        let place = place.unwrap_or_else(|| panic!("{} is not in PARAMETER_KEYS", p.key));
        let again = p.key.starts_with("grid_");
        assert!(
            place > last || place == 0 || again,
            "{} is out of order",
            p.key
        );
        last = place;
        assert!(
            p.method.is_empty() || METHOD_KEYS.contains(&p.method),
            "{} is not in METHOD_KEYS",
            p.method
        );
        let bare = matches!(p.provenance, Provenance::Entered | Provenance::Event(_));
        assert!(bare || !p.method.is_empty(), "{} has no reason", p.key);
        if let Value::Number(v) = p.value {
            assert!(v.is_finite(), "{}", p.key);
        }
    }
    for key in PARAMETER_KEYS {
        let count = setup.parameters.iter().filter(|p| p.key == key).count();
        let expected = if key.starts_with("grid_") {
            setup.grids.len()
        } else {
            1
        };
        assert_eq!(count, expected, "{key}");
    }
    for c in &setup.cautions {
        assert!(
            CAUTION_KEYS.contains(&c.key),
            "{} is not in CAUTION_KEYS",
            c.key
        );
        assert!(c.values.iter().all(|v| v.is_finite()));
    }
}

fn line<'a>(setup: &'a Setup, key: &str) -> &'a Parameter {
    setup.parameters.iter().find(|p| p.key == key).unwrap()
}

fn number(setup: &Setup, key: &str) -> f64 {
    match line(setup, key).value {
        Value::Number(v) => v,
        ref other => panic!("{key} is {other:?}"),
    }
}

fn word(setup: &Setup, key: &str) -> &'static str {
    match line(setup, key).value {
        Value::Word(w) => w,
        ref other => panic!("{key} is {other:?}"),
    }
}

fn cautions(setup: &Setup) -> Vec<&'static str> {
    setup.cautions.iter().map(|c| c.key).collect()
}

/// Which lines show a field. A new field has to be added here, and to the list.
fn lines_of(field: &str) -> &'static [&'static str] {
    match field {
        "model" => &["model", "equations", "inundation"],
        "name" => &["name"],
        "time" => &["time"],
        "lat" => &["lat"],
        "lon" => &["lon"],
        "depth_km" => &["depth_km", "centre_depth_km"],
        "mw" => &["mw", "m0"],
        "faults" => &["fault_count", "slip_distribution"],
        "horizontal" => &["horizontal"],
        "kajiura" => &["kajiura"],
        "grids" => &["grid_area", "grid_cell", "grid_cells", "cells"],
        "duration_s" | "hours" => &["hours"],
        "step_s" => &["step_s"],
        "courant" => &["courant"],
        "manning" => &["manning"],
        "coriolis" => &["coriolis"],
        "min_depth_m" => &["min_depth_m"],
        "edge" => &["edge"],
        "sea_level_m" => &["sea_level_m"],
        "arrival_m" => &["arrival_m"],
        "gauges" => &["gauges"],
        // Of a fault.
        "reference" => &["reference"],
        "strike" => &["strike"],
        "dip" => &["dip"],
        "rake" => &["rake"],
        "length_km" => &["length_km"],
        "width_km" => &["width_km"],
        "slip_m" => &["slip_m"],
        "start_s" => &["start_s"],
        "rise_s" => &["rise_s"],
        // Of a request.
        "mag_type" => &["mag_type"],
        "other_plane" => &["other_strike", "other_dip", "other_rake"],
        "scaling" => &["scaling"],
        "rigidity_gpa" => &["rigidity_gpa"],
        "detail" => &["detail"],
        "area" => &["area"],
        "coast" => &["coast"],
        // The lists themselves.
        "parameters" | "cautions" => &[],
        other => panic!("the field {other} has no line in the list of parameters"),
    }
}

#[test]
fn every_field_has_a_line() {
    let setup = settle(&request(38.0, 142.8, 8.0), &japan);
    let fields =
        |v: serde_json::Value| -> Vec<String> { v.as_object().unwrap().keys().cloned().collect() };
    let mut all = fields(serde_json::to_value(&setup).unwrap());
    all.extend(fields(serde_json::to_value(&setup.faults[0]).unwrap()));
    all.extend(fields(
        serde_json::to_value(SourceRequest::default()).unwrap(),
    ));
    all.extend(fields(serde_json::to_value(RunRequest::default()).unwrap()));
    for field in all {
        for key in lines_of(&field) {
            line(&setup, key);
        }
    }
}

#[test]
fn an_earthquake_on_the_plate_takes_its_geometry() {
    let setup = settle(&request(38.0, 142.8, 8.4), &japan);
    let f = &setup.faults[0];
    let slab = japan(38.0, 142.8).unwrap();
    assert_eq!((f.strike, f.dip, f.rake), (200.0, 11.0, 90.0));
    assert_eq!(number(&setup, "depth_km"), slab.depth_km);
    assert_eq!(setup.depth_km, None);
    assert_eq!(word(&setup, "setting"), "interface");
    assert_eq!(word(&setup, "scaling"), "strasser_interface");
    assert_eq!(line(&setup, "strike").method, "slab");
    assert!(!cautions(&setup).contains(&"mechanism_assumed"));
    let (l, w) = scaling::size(ScalingId::StrasserInterface, 8.4);
    assert_eq!((f.length_km, f.width_km), (l, w));
    let m0 = 40e9 * l * 1e3 * w * 1e3 * f.slip_m;
    assert!((m0 / scaling::moment(8.4) - 1.0).abs() < 1e-12);
    assert!((number(&setup, "fault_mw") - 8.4).abs() < 1e-9);
}

#[test]
fn an_unknown_mechanism_is_assumed_and_said() {
    let setup = settle(&request(-20.0, -100.0, 7.4), &no_slab);
    let f = &setup.faults[0];
    assert_eq!((f.strike, f.dip, f.rake), (0.0, 45.0, 90.0));
    for key in ["strike", "dip", "rake", "depth_km"] {
        assert_eq!(line(&setup, key).provenance, Provenance::Assumed, "{key}");
    }
    let c = cautions(&setup);
    for key in ["mechanism_assumed", "strike_assumed", "depth_assumed"] {
        assert!(c.contains(&key), "{key}");
    }
    assert_eq!(word(&setup, "setting"), "unknown");

    // East of the trench the plate next to it gives the strike, no more.
    let setup = settle(&request(38.0, 145.0, 7.4), &japan);
    assert_eq!(setup.faults[0].strike, 200.0);
    assert_eq!(line(&setup, "strike").method, "slab_nearby");
    assert_eq!(line(&setup, "strike").provenance, Provenance::Assumed);
    assert!(!cautions(&setup).contains(&"strike_assumed"));
    assert!(cautions(&setup).contains(&"mechanism_assumed"));
}

#[test]
fn a_plate_deep_below_is_no_hint_for_the_crust() {
    let deep = |_: f64, _: f64| {
        Some(SlabPoint {
            slab: *b"kur",
            depth_km: 227.0,
            strike: 187.0,
            dip: 31.0,
        })
    };
    let mut noto = request(37.5, 137.2, 7.5);
    noto.source.depth_km = typed(10.0);
    let setup = settle(&noto, &deep);
    assert_eq!(word(&setup, "setting"), "crustal");
    assert_eq!(line(&setup, "strike").method, "no_hint");
    assert_eq!(number(&setup, "slab_depth_km"), 227.0);
    // Without a depth it is taken as shallow, not as one inside the plate.
    noto.source.depth_km = None;
    assert_eq!(number(&settle(&noto, &deep), "depth_km"), 15.0);
}

#[test]
fn an_earthquake_off_the_interface_is_not_one_of_it() {
    // The interface is at 29 km here.
    let mut deep = request(38.0, 142.8, 7.2);
    deep.source.depth_km = typed(60.0);
    let setup = settle(&deep, &japan);
    assert_eq!(word(&setup, "setting"), "intraslab");
    assert_eq!(word(&setup, "scaling"), "strasser_intraslab");
    assert_eq!(setup.faults[0].dip, 45.0);

    let mut shallow = deep.clone();
    shallow.source.depth_km = typed(8.0);
    let setup = settle(&shallow, &japan);
    assert_eq!(word(&setup, "setting"), "crustal");
    assert_eq!(word(&setup, "scaling"), "blaser_reverse");

    // A great earthquake 16 km below it can hardly be on another fault.
    let mut great = deep.clone();
    great.source.depth_km = typed(45.0);
    assert_eq!(word(&settle(&great, &japan), "setting"), "intraslab");
    great.source.mw = typed(8.3);
    assert_eq!(word(&settle(&great, &japan), "setting"), "interface");

    // At the depth of the interface but a normal fault: inside the plate.
    let mut normal = request(38.0, 142.8, 7.2);
    normal.source.depth_km = typed(31.0);
    normal.source.strike = typed(200.0);
    normal.source.dip = typed(50.0);
    normal.source.rake = typed(-90.0);
    assert_eq!(word(&settle(&normal, &japan), "setting"), "intraslab");
}

#[test]
fn the_slip_grows_evenly_with_the_magnitude_in_the_crust_of_taiwan() {
    let slip = |mw: f64| {
        let mut r = request(23.9, 121.6, mw);
        r.source.depth_km = typed(15.0);
        number(&settle(&r, &no_slab), "slip_m")
    };
    let slips: Vec<f64> = (640..800).map(|m| slip(f64::from(m) / 100.0)).collect();
    for (k, pair) in slips.windows(2).enumerate() {
        let ratio = pair[1] / pair[0];
        assert!(
            (0.99..1.15).contains(&ratio),
            "Mw {}: {pair:?}",
            6.4 + k as f64 / 100.0
        );
    }
}

#[test]
fn the_crust_of_taiwan_has_its_own_relation() {
    let mut hualien = request(23.8, 121.6, 7.4);
    hualien.source.depth_km = typed(20.0);
    let setup = settle(&hualien, &no_slab);
    assert_eq!(word(&setup, "scaling"), "yen_ma");
    assert_eq!(setup.model, ModelId::Comcot);
    assert_eq!(setup.faults[0].strike, 20.0);
    assert_eq!(line(&setup, "strike").method, "taiwan_trend");
    // The Manila trench is not that crust.
    let setup = settle(&request(20.0, 120.2, 8.0), &no_slab);
    assert_eq!(word(&setup, "scaling"), "blaser_reverse");
}

#[test]
fn one_of_two_nodal_planes_is_chosen_unless_the_user_did() {
    let (steep, flat) = ([25.0, 80.0, 90.0], [205.0, 10.0, 90.0]);
    let mut r = request(38.0, 142.8, 8.0);
    r.source.depth_km = from(27.0, Giver::Hypocentre);
    r.source.strike = from(steep[0], Giver::Cmt);
    r.source.dip = from(steep[1], Giver::Cmt);
    r.source.rake = from(steep[2], Giver::Cmt);
    r.source.other_plane = Some(flat);

    let setup = settle(&r, &japan);
    assert_eq!(setup.faults[0].dip, 10.0);
    assert_eq!(word(&setup, "plane"), "other");
    assert_eq!(line(&setup, "plane").method, "plane_near_slab");
    assert_eq!(
        line(&setup, "dip").provenance,
        Provenance::Event(Giver::Cmt)
    );
    assert_eq!(number(&setup, "other_dip"), 80.0);
    assert!(!cautions(&setup).contains(&"plane_ambiguous"));

    let setup = settle(&r, &no_slab);
    assert_eq!(setup.faults[0].dip, 10.0);
    assert_eq!(line(&setup, "plane").method, "plane_low_dip");
    assert!(cautions(&setup).contains(&"plane_ambiguous"));

    r.source.strike = typed(steep[0]);
    let setup = settle(&r, &japan);
    assert_eq!(setup.faults[0].dip, 80.0);
    assert_eq!(line(&setup, "plane").method, "plane_given");
    assert!((number(&setup, "other_dip") - 10.0).abs() < 1e-9);
    assert_eq!(line(&setup, "other_dip").method, "auxiliary_plane");

    // A strike-slip mechanism says nothing about its planes.
    let mut r = request(0.0, 60.0, 7.6);
    r.source.strike = from(10.0, Giver::WPhase);
    r.source.dip = from(88.0, Giver::WPhase);
    r.source.rake = from(2.0, Giver::WPhase);
    r.source.other_plane = Some([280.0, 88.0, 178.0]);
    let setup = settle(&r, &no_slab);
    assert_eq!(line(&setup, "plane").method, "plane_first");
    assert_eq!(word(&setup, "scaling"), "wells_coppersmith");
    for key in ["plane_ambiguous", "strike_slip"] {
        assert!(cautions(&setup).contains(&key), "{key}");
    }
}

#[test]
fn what_is_given_of_the_size_stays_and_the_moment_closes() {
    let m0 = scaling::moment(8.0);
    let base = || {
        let mut r = request(38.0, 142.8, 8.0);
        r.source.rigidity_gpa = typed(35.0);
        r
    };
    let of = |r: &Request| {
        let setup = settle(r, &japan);
        let f = setup.faults[0].clone();
        let sum = 35e9 * f.length_km * f.width_km * 1e6 * f.slip_m;
        assert!((sum / m0 - 1.0).abs() < 1e-9);
        (setup, f.length_km, f.width_km, f.slip_m)
    };
    let (l, w) = scaling::size(ScalingId::StrasserInterface, 8.0);

    let mut r = base();
    r.source.length_km = typed(200.0);
    let (setup, length, width, _) = of(&r);
    assert_eq!((length, width), (200.0, w));
    assert_eq!(line(&setup, "width_km").method, "relation");
    assert_eq!(line(&setup, "slip_m").method, "moment_closure");

    let mut r = base();
    r.source.width_km = typed(70.0);
    assert_eq!((of(&r).1, of(&r).2), (l, 70.0));

    let mut r = base();
    r.source.slip_m = typed(3.0);
    let (setup, length, width, slip) = of(&r);
    assert_eq!(slip, 3.0);
    assert!((length / width - l / w).abs() < 1e-9);
    assert_eq!(line(&setup, "length_km").method, "moment_and_shape");

    let mut r = base();
    r.source.slip_m = typed(3.0);
    r.source.length_km = typed(150.0);
    r.source.scaling = typed(ScalingId::Murotani);
    let (setup, length, width, _) = of(&r);
    assert_eq!(length, 150.0);
    assert!((width - m0 / (35e9 * 150e3 * 3.0) / 1e3).abs() < 1e-6);
    // The relation the user chose had nothing to do.
    assert_eq!(line(&setup, "scaling").provenance, Provenance::Unused);

    let mut r = base();
    r.source.length_km = typed(100.0);
    r.source.width_km = typed(50.0);
    r.source.slip_m = typed(40.0);
    let setup = settle(&r, &japan);
    let c = setup.cautions.iter().find(|c| c.key == "moment_mismatch");
    let c = c.expect("the moment does not fit");
    assert_eq!(c.values[0], 8.0);
    assert!((c.values[1] - scaling::magnitude(35e9 * 5e9 * 40.0)).abs() < 1e-9);
    assert!(cautions(&setup).contains(&"stress_drop"));
}

#[test]
fn a_fault_never_reaches_above_the_sea_floor() {
    let mut r = request(-20.0, -100.0, 8.2);
    r.source.depth_km = typed(5.0);
    let setup = settle(&r, &no_slab);
    let f = &setup.faults[0];
    let (top, bottom) = Rupture::new(f, Geometry::Spherical).depths_km();
    assert!(top.abs() < 1e-9);
    let up = f.width_km / 2.0 * 45f64.to_radians().sin();
    let c = setup.cautions.iter().find(|c| c.key == "top_shifted");
    assert!((c.unwrap().values[0] - (up - 5.0)).abs() < 1e-9);
    assert!((number(&setup, "bottom_depth_km") - bottom).abs() < 1e-9);
    assert_eq!(number(&setup, "depth_km"), 5.0);

    // The depth of an upper edge is already below the sea floor.
    r.source.reference = typed(FaultReference::TopCentre);
    let setup = settle(&r, &no_slab);
    assert!(!cautions(&setup).contains(&"top_shifted"));
    assert!((number(&setup, "top_depth_km") - 5.0).abs() < 1e-9);
}

#[test]
fn what_the_event_does_not_know_is_said() {
    let mut r = request(38.0, 142.8, 7.6);
    r.source.depth_km = from(10.0, Giver::HeldDepth);
    r.source.mw = from(7.6, Giver::Magnitude);
    r.source.mag_type = Some("ML".into());
    r.source.name = from("near Honshu".into(), Giver::Hypocentre);
    // The interface is at 29 km here; the held 10 km do not speak against it.
    let on_plate = settle(&r, &japan);
    assert_eq!(word(&on_plate, "setting"), "interface");
    assert_eq!(number(&on_plate, "centre_depth_km"), 10.0);
    let setup = settle(&r, &no_slab);
    assert_eq!(
        line(&setup, "depth_km").provenance,
        Provenance::Event(Giver::HeldDepth)
    );
    assert_eq!(setup.name.as_deref(), Some("near Honshu"));
    let by = |setup: &Setup| line(setup, "name").provenance;
    assert_eq!(by(&setup), Provenance::Event(Giver::Hypocentre));
    r.source.name = typed("mine".into());
    assert_eq!(by(&settle(&r, &no_slab)), Provenance::Entered);
    assert!(cautions(&setup).contains(&"depth_held"));
    assert!(cautions(&setup).contains(&"magnitude_type"));
    assert_eq!(line(&setup, "mag_type").value, Value::Text("ML".into()));
    for (scale, warned) in [
        ("Mww", false),
        ("Mwc", false),
        ("mb", true),
        ("Ms_20", true),
    ] {
        r.source.mag_type = Some(scale.into());
        let c = cautions(&settle(&r, &no_slab)).contains(&"magnitude_type");
        assert_eq!(c, warned, "{scale}");
    }
    // An unnamed magnitude of an event is not known to be Mw; a typed one is.
    r.source.mag_type = None;
    assert!(cautions(&settle(&r, &no_slab)).contains(&"magnitude_type"));
    r.source.mw = typed(7.6);
    assert!(!cautions(&settle(&r, &no_slab)).contains(&"magnitude_type"));
}

#[test]
fn a_model_lists_what_it_does_not_use() {
    let mut r = request(38.0, 142.8, 7.8);
    r.run.model = typed(ModelId::TunamiF1);
    r.run.manning = typed(0.03);
    let setup = settle(&r, &japan);
    assert_eq!(line(&setup, "manning").provenance, Provenance::Unused);
    assert_eq!(line(&setup, "manning").method, "not_in_model");
    assert_eq!(number(&setup, "min_depth_m"), 10.0);
    assert_eq!(word(&setup, "recommended_model"), "tunami_n2");
    assert!(cautions(&setup).contains(&"no_inundation"));

    r.run.model = typed(ModelId::TunamiN2);
    r.run.min_depth_m = None;
    let setup = settle(&r, &japan);
    assert_eq!(number(&setup, "manning"), 0.03);
    assert_eq!(line(&setup, "min_depth_m").provenance, Provenance::Missing);
    assert!(!cautions(&setup).contains(&"no_inundation"));
}

#[test]
fn values_out_of_range_name_their_field() {
    let fails = |key: &str, change: &dyn Fn(&mut Request)| {
        let mut r = request(38.0, 142.8, 8.0);
        change(&mut r);
        match resolve_with(&r, &japan) {
            Err(Error::Input(at, _)) => {
                assert_eq!(at, key);
                assert!(key == "faults" || PARAMETER_KEYS.contains(&at));
            }
            other => panic!("{key}: {other:?}"),
        }
    };
    fails("lat", &|r| r.source.lat = typed(95.0));
    fails("lat", &|r| r.source.lat = None);
    fails("lon", &|r| r.source.lon = typed(f64::NAN));
    fails("lon", &|r| r.source.lon = None);
    fails("mw", &|r| r.source.mw = typed(4.9));
    fails("mw", &|r| r.source.mw = None);
    fails("depth_km", &|r| r.source.depth_km = typed(-1.0));
    fails("strike", &|r| r.source.strike = typed(361.0));
    fails("dip", &|r| r.source.dip = typed(91.0));
    fails("rake", &|r| r.source.rake = typed(-181.0));
    fails("other_dip", &|r| {
        r.source.other_plane = Some([10.0, f64::NAN, 0.0])
    });
    fails("length_km", &|r| r.source.length_km = typed(0.0));
    fails("width_km", &|r| r.source.width_km = typed(-5.0));
    fails("slip_m", &|r| r.source.slip_m = typed(0.0));
    fails("rigidity_gpa", &|r| r.source.rigidity_gpa = typed(0.0));
    fails("hours", &|r| r.run.hours = typed(0.0));
    fails("hours", &|r| r.run.hours = typed(49.0));
    fails("courant", &|r| r.run.courant = typed(0.96));
    fails("manning", &|r| r.run.manning = typed(0.3));
    fails("step_s", &|r| r.run.step_s = typed(0.0));
    fails("gauges", &|r| {
        r.run.gauges.push(GaugePoint {
            name: String::new(),
            lat: 91.0,
            lon: 0.0,
        });
    });
    let area = |west, east, south, north| Area {
        west,
        east,
        south,
        north,
    };
    fails("area", &|r| {
        r.run.area = typed(area(140.0, 150.0, 40.0, 30.0))
    });
    fails("area", &|r| {
        r.run.area = typed(area(150.0, 160.0, 30.0, 40.0))
    });
    fails("coast", &|r| {
        r.run.area = typed(area(140.0, 150.0, 30.0, 45.0));
        r.run.coast = typed(area(120.0, 122.0, 22.0, 25.0));
    });
}

/// The rules that every solver needs: cells divide those of the parent, the edges
/// are edges of its cells, and children keep away from its edge and from each
/// other. Counted in whole cells of the grid that the run makes of the plan.
fn nested_well(setup: &Setup) {
    // First and one past the last cell, counted from 0° in cells of the grid.
    let bounds = |g: &crate::setup::GridPlan| {
        let made = crate::run::plan_grid(g).unwrap();
        assert_eq!((made.nx, made.ny), (g.nx, g.ny));
        let n = f64::from(g.cells_per_degree);
        let (west, south) = (made.x0 * n - 0.5, made.y0 * n - 0.5);
        for (v, w) in [(west, g.area.west), (south, g.area.south)] {
            assert!(
                (v - v.round()).abs() < 1e-5 && (v - w * n).abs() < 1e-5,
                "{v} {w}"
            );
        }
        let (i, j) = (west.round() as i64, south.round() as i64);
        [i, i + made.nx as i64, j, j + made.ny as i64]
    };
    for (k, g) in setup.grids.iter().enumerate() {
        let Some(parent) = g.parent else {
            assert_eq!(k, 0);
            continue;
        };
        assert!(parent < k);
        let p = &setup.grids[parent];
        assert_eq!(g.cells_per_degree % p.cells_per_degree, 0);
        let ratio = i64::from(g.cells_per_degree / p.cells_per_degree);
        assert!((2..=5).contains(&ratio));
        let (inner, outer) = (bounds(g), bounds(p));
        assert!(inner.iter().all(|v| v % ratio == 0), "{g:?} in {p:?}");
        let inner = inner.map(|v| v / ratio);
        let room = [
            inner[0] - outer[0],
            outer[1] - inner[1],
            inner[2] - outer[2],
            outer[3] - inner[3],
        ];
        assert!(room.iter().all(|r| *r >= 6), "{room:?}: {g:?} in {p:?}");
        for other in setup.grids[..k].iter().filter(|o| o.parent == g.parent) {
            let o = bounds(other).map(|v| v * i64::from(p.cells_per_degree));
            let n = i64::from(other.cells_per_degree);
            let apart =
                |a: usize| inner[a] * n >= o[a + 1] + 2 * n || o[a] >= (inner[a + 1] + 2) * n;
            assert!(apart(0) || apart(2), "{g:?} and {other:?}");
        }
    }
}

/// Numbers from 0 to 1 that are the same in every run (SplitMix64).
struct Numbers(u64);

impl Numbers {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    }

    fn between(&mut self, a: f64, b: f64) -> f64 {
        a + (b - a) * self.next()
    }

    fn chance(&mut self) -> bool {
        self.next() < 0.5
    }
}

#[test]
fn every_plan_keeps_the_rules_of_the_solvers() {
    let mut n = Numbers(1);
    let (mut nested, mut cut, mut outside) = (0, 0, 0);
    for _ in 0..6000 {
        let (lat, lon) = (n.between(-70.0, 72.0), n.between(-180.0, 180.0));
        let mut r = request(lat, lon, n.between(5.5, 9.5));
        r.run.detail = typed(match (n.next() * 3.0) as u32 {
            0 => Detail::Fast,
            1 => Detail::Standard,
            _ => Detail::Fine,
        });
        // Edges at odd places, now and then across the date line or very near
        // to the source.
        if n.chance() {
            let half = 10f64.powf(n.between(-0.3, 1.7));
            r.run.area = typed(Area {
                west: lon - half * n.next(),
                east: lon + half * n.next() + 0.3,
                south: (lat - half * n.next()).max(-85.0),
                north: (lat + half * n.next() + 0.3).min(85.0),
            });
        }
        if n.chance() {
            let half = 10f64.powf(n.between(-0.7, 1.2));
            let (x, y) = (lon + n.between(-12.0, 12.0), lat + n.between(-9.0, 9.0));
            r.run.coast = typed(Area {
                west: x - half,
                east: x + half,
                south: (y - half).max(-85.0),
                north: (y + half).min(85.0),
            });
        }
        match resolve_with(&r, &no_slab) {
            Ok(setup) => {
                known(&setup);
                nested_well(&setup);
                nested += usize::from(setup.grids.len() > 1);
                cut += usize::from(cautions(&setup).contains(&"coast_cut"));
            }
            Err(Error::Input("coast", _)) if r.run.area.is_some() => outside += 1,
            Err(e) => panic!("{e}: {r:?}"),
        }
    }
    println!("{nested} with finer grids, {cut} with a cut coast, {outside} with one outside");
    assert!(nested > 1500 && cut > 50 && outside > 50);
}

#[test]
fn a_coast_at_the_edge_is_cut_and_said() {
    let mut r = request(38.0, 142.8, 8.0);
    let area = |west, east, south, north| Area {
        west,
        east,
        south,
        north,
    };
    r.run.area = typed(area(138.0, 148.0, 33.0, 43.0));
    r.run.coast = typed(area(136.0, 142.0, 36.0, 41.0));
    let setup = settle(&r, &japan);
    nested_well(&setup);
    let c = setup.grids.last().unwrap().area;
    assert!(c.west > 138.0 && c.west < 138.6 && c.east == 142.0);
    assert!(cautions(&setup).contains(&"coast_cut"));
    // Well inside, it stays as it is.
    r.run.coast = typed(area(140.0, 142.0, 36.0, 41.0));
    let setup = settle(&r, &japan);
    assert_eq!(
        setup.grids.last().unwrap().area,
        area(140.0, 142.0, 36.0, 41.0)
    );
    assert!(!cautions(&setup).contains(&"coast_cut"));
}

#[test]
fn grids_fit_the_detail_and_nest() {
    for (lat, lon) in [
        (38.0, 142.8),
        (23.8, 122.0),
        (52.0, -178.0),
        (-36.0, -73.5),
        (35.0, 24.0),
    ] {
        for mw in [6.8, 7.8, 8.8, 9.2] {
            for (detail, most) in [
                (Detail::Fast, 1.1e6),
                (Detail::Standard, 1.0e7),
                (Detail::Fine, 3.0e7),
            ] {
                let mut r = request(lat, lon, mw);
                r.run.detail = typed(detail);
                let setup = settle(&r, &no_slab);
                nested_well(&setup);
                let cells = number(&setup, "cells");
                assert!(cells <= most, "{detail:?} Mw {mw} at {lat} {lon}: {cells}");
                assert_eq!(setup.grids.len() > 1, detail != Detail::Fast);
                assert!(setup.grids[0].area.west >= -180.0);
                let steps = estimate_steps(&setup, None);
                assert!((500..100_000).contains(&steps), "{steps}");
            }
        }
    }
}

#[test]
fn the_number_of_steps_follows_the_scheme() {
    let mut r = request(0.0, -20.0, 8.0);
    r.run.area = typed(Area {
        west: -30.0,
        east: -10.0,
        south: -10.0,
        north: 10.0,
    });
    r.run.hours = typed(2.0);
    r.run.courant = typed(0.5);
    let steps = |r: &Request| estimate_steps(&settle(r, &no_slab), None) as f64;
    // 1′ cells, 9000 m: 297 m/s over 1853 m, narrower by cos 10° at the edge.
    r.run.model = typed(ModelId::GeoClaw);
    let expected = 7200.0 * 297.1 / (1853.2 * 10f64.to_radians().cos()) / 0.5;
    assert!((steps(&r) / expected - 1.0).abs() < 2e-3);
    r.run.model = typed(ModelId::TunamiN2);
    assert!((steps(&r) / expected / 2f64.sqrt() - 1.0).abs() < 0.01);
    r.run.step_s = typed(4.0);
    assert_eq!(steps(&r), 1800.0);
}

#[test]
fn the_nearest_coast_gets_the_finer_grid() {
    let finest = |lat, lon| {
        let setup = settle(&request(lat, lon, 7.6), &no_slab);
        setup.grids.last().unwrap().area
    };
    let taiwan = finest(23.8, 122.0);
    assert!(taiwan.west < 120.0 && taiwan.east > 121.9 && taiwan.north > 25.3);
    let sanriku = finest(38.3, 143.0);
    assert!(sanriku.west < 141.5 && sanriku.south < 37.0 && sanriku.north > 40.0);
    let hawaii = finest(19.0, -155.0);
    assert!(hawaii.west < -156.0 && hawaii.east > -155.5, "{hawaii:?}");
    // In the middle of the ocean there is none.
    let setup = settle(&request(-20.0, -100.0, 7.6), &no_slab);
    assert_eq!(setup.grids.len(), 1);
    assert_eq!(line(&setup, "coast").method, "no_coast");
    assert!(cautions(&setup).contains(&"coast_missing"));
}

#[test]
fn a_far_coast_widens_the_area_and_the_time() {
    let mut r = request(-36.0, -73.5, 8.8);
    r.run.coast = typed(Area {
        west: 140.0,
        east: 143.0,
        south: 36.0,
        north: 41.0,
    });
    let setup = settle(&r, &no_slab);
    nested_well(&setup);
    let (outer, coast) = (setup.grids[0].area, setup.grids.last().unwrap().area);
    assert!(outer.west < 140.0 && outer.east > 287.0, "{outer:?}");
    assert!((coast.west - 140.0).abs() < 0.2 && (coast.north - 41.0).abs() < 0.2);
    // 17 000 km: about a day.
    assert!((24.0..36.0).contains(&number(&setup, "hours")));
    assert_eq!(line(&setup, "hours").method, "crossing_time");
    assert!(cautions(&setup).contains(&"grid_coarsened"));
    assert!(!cautions(&setup).contains(&"coast_cut"));
}

#[test]
fn a_short_simulation_does_not_need_a_wide_area() {
    let mut r = request(38.0, 142.8, 8.6);
    r.run.hours = typed(1.0);
    let short = settle(&r, &japan).grids[0].area;
    r.run.hours = typed(9.0);
    let long = settle(&r, &japan).grids[0].area;
    assert!(short.north - short.south < 20.0 && long.north - long.south > 35.0);
    assert_eq!(
        settle(&request(38.0, 142.8, 8.6), &japan).grids[0].area,
        long
    );
}

#[test]
fn an_area_across_the_date_line_can_be_typed_either_way() {
    let mut r = request(-15.0, -173.0, 8.0);
    for (west, east) in [(170.0, -165.0), (170.0, 195.0), (-190.0, -165.0)] {
        r.run.area = typed(Area {
            west,
            east,
            south: -25.0,
            north: -5.0,
        });
        let setup = settle(&r, &no_slab);
        let a = setup.grids[0].area;
        assert_eq!((a.west, a.east), (170.0, 195.0));
        assert_eq!(line(&setup, "area").provenance, Provenance::Entered);
        nested_well(&setup);
    }
}

#[test]
fn small_sources_disperse_and_great_ones_do_not() {
    let warned = |r: &Request| {
        let setup = settle(r, &japan);
        let c = setup
            .cautions
            .iter()
            .find(|c| c.key == "dispersion")
            .cloned();
        c.map(|c| c.values[1])
    };
    let mut r = request(38.0, 142.8, 7.0);
    let small = warned(&r).expect("a small source disperses");
    r.run.model = typed(ModelId::Jagurs);
    assert_eq!(warned(&r), None);
    let great = warned(&request(38.0, 142.8, 9.0)).unwrap_or(f64::INFINITY);
    assert!(small < 300.0 && great > 3000.0, "{small} {great}");
}

fn patches() -> Vec<Fault> {
    (0..6)
        .map(|k| Fault {
            lon: 143.5,
            lat: 36.0 + f64::from(k) * 0.45,
            depth_km: 2.0,
            reference: FaultReference::TopCorner,
            strike: 193.0,
            dip: 8.0 + f64::from(k % 2) * 4.0,
            rake: 81.0,
            length_km: 50.0,
            width_km: 50.0,
            slip_m: f64::from(k) * 3.0,
            start_s: f64::from(k) * 15.0,
            rise_s: 30.0,
        })
        .collect()
}

#[test]
fn a_ready_source_model_replaces_the_rest() {
    let mut r = Request::default();
    r.source.faults = patches();
    r.source.scaling = typed(ScalingId::YenMa);
    let setup = settle(&r, &japan);
    assert_eq!(setup.faults, patches());
    let m0 = 40e9 * 2.5e9 * 45.0;
    assert!((setup.mw - scaling::magnitude(m0)).abs() < 1e-9);
    assert!((37.0..38.5).contains(&setup.lat) && (142.5..143.5).contains(&setup.lon));
    assert_eq!(number(&setup, "fault_count"), 6.0);
    assert_eq!(line(&setup, "dip").value, Value::Text("8.0–12.0".into()));
    assert_eq!(line(&setup, "start_s").value, Value::Text("0–75".into()));
    assert_eq!(line(&setup, "scaling").provenance, Provenance::Unused);
    assert!(!cautions(&setup).contains(&"uniform_slip"));

    // A magnitude that does not fit is not used, and that is said.
    r.source.mw = typed(9.0);
    let setup = settle(&r, &japan);
    assert!(setup.mw < 8.5);
    assert!(cautions(&setup).contains(&"moment_mismatch"));

    r.source.faults[2].dip = 95.0;
    assert!(matches!(
        resolve_with(&r, &japan),
        Err(Error::Input("faults", _))
    ));
}

#[test]
fn the_start_fills_the_last_lines() {
    let setup = settle(&request(38.0, 142.8, 8.0), &japan);
    assert_eq!(line(&setup, "step_s").value, Value::None);
    let depth = DepthSource {
        name: "GEBCO 2026".into(),
        cells_per_degree: 240,
        wanted_cells_per_degree: 240,
        problem: None,
    };
    let setup = setup.started(4.25, &[&depth, &depth]);
    assert!(!cautions(&setup).contains(&"depth_coarser"));
    assert_eq!(setup.step_s, Some(4.25));
    assert_eq!(number(&setup, "step_s"), 4.25);
    let expected = Value::Text("GEBCO 2026 (15″)".into());
    assert_eq!(line(&setup, "bathymetry").value, expected);
}

#[test]
fn coarser_depths_than_wanted_are_a_caution() {
    let depth = |cells_per_degree| DepthSource {
        name: "GEBCO 2026".into(),
        cells_per_degree,
        wanted_cells_per_degree: 240,
        problem: Some("offline".into()),
    };
    let setup = settle(&request(38.0, 142.8, 8.0), &japan).started(4.0, &[&depth(60)]);
    let caution = setup.cautions.last().unwrap();
    assert_eq!(caution.key, "depth_coarser");
    assert_eq!(caution.values, [15.0, 60.0]);
    assert!(CAUTION_KEYS.contains(&caution.key));
}

#[test]
fn every_word_is_known() {
    for m in &crate::model::MODELS {
        name(&m.id);
        name(&m.equations);
    }
    for s in &scaling::SCALINGS {
        name(&s.id);
    }
    for r in [
        FaultReference::Centre,
        FaultReference::TopCentre,
        FaultReference::TopCorner,
    ] {
        name(&r);
    }
    for d in [Detail::Fast, Detail::Standard, Detail::Fine] {
        name(&d);
    }
    for e in [OpenEdge::Radiation, OpenEdge::Sponge] {
        name(&e);
    }
}

#[test]
fn what_the_user_wrote_is_shown_as_it_was_written() {
    let mut r = request(23.83612, 121.9034, 7.64);
    r.source.strike = typed(203.25);
    r.source.dip = typed(30.0);
    r.source.rake = typed(90.0);
    r.source.rigidity_gpa = typed(32.5);
    r.source.rise_s = typed(0.4);
    r.run.model = typed(ModelId::TunamiN2);
    r.run.hours = typed(0.75);
    r.run.step_s = typed(0.004);
    r.run.manning = typed(0.0125);
    r.run.arrival_m = typed(0.0001);
    let setup = settle(&r, &no_slab);
    let shown = |key| {
        let decimals = usize::from(line(&setup, key).decimals);
        format!("{:.decimals$}", number(&setup, key))
    };
    for (key, text) in [
        ("lat", "23.83612"),
        ("lon", "121.9034"),
        ("mw", "7.64"),
        ("strike", "203.25"),
        ("dip", "30.0"),
        ("rigidity_gpa", "32.5"),
        ("rise_s", "0.4"),
        ("hours", "0.75"),
        ("step_s", "0.004"),
        ("manning", "0.0125"),
        ("arrival_m", "0.0001"),
    ] {
        assert_eq!(shown(key), text, "{key}");
    }
    // What the event says keeps the usual decimals.
    r.source.lat = from(23.836_123_456, Giver::Cmt);
    assert_eq!(line(&settle(&r, &no_slab), "lat").decimals, 3);
}

/// Hypocentres and plate interfaces are below the sea level, the half-space of the
/// deformation begins at the sea floor.
#[test]
fn the_depth_of_the_water_is_taken_off_the_depth_of_the_earthquake() {
    let trench = |_: f64, _: f64| Some(7000.0);
    let mut r = request(38.0, 143.8, 6.8);
    r.source.depth_km = typed(20.0);
    let deep = resolve_over(&r, &japan, &trench).unwrap();
    known(&deep);
    assert_eq!(number(&deep, "depth_km"), 20.0);
    assert_eq!(number(&deep, "water_depth_km"), 7.0);
    assert_eq!(word(&deep, "depth_datum"), "sea_level");
    assert!((number(&deep, "centre_depth_km") - 13.0).abs() < 1e-6);
    // The interface is compared with the depth as it was given.
    let dry = settle(&r, &japan);
    assert_eq!(word(&dry, "setting"), word(&deep, "setting"));
    assert_eq!(word(&dry, "depth_datum"), "sea_floor");
    assert!((number(&dry, "centre_depth_km") - 20.0).abs() < 1e-6);
    // A fault never rises above the floor.
    r.source.depth_km = typed(3.0);
    let shallow = resolve_over(&r, &japan, &trench).unwrap();
    assert!(number(&shallow, "top_depth_km").abs() < 1e-6);
    assert!(cautions(&shallow).contains(&"top_shifted"));
}

#[test]
fn the_reason_for_the_setting_says_what_was_known() {
    let setting = |r: &Request| {
        let setup = settle(r, &japan);
        let line = line(&setup, "setting");
        (line.provenance, line.method)
    };
    let mut r = request(38.0, 143.0, 7.8);
    assert_eq!(setting(&r), (Provenance::Assumed, "slab_assumed"));
    r.source.depth_km = typed(25.0);
    assert_eq!(setting(&r), (Provenance::Derived, "slab_compare_depth"));
    r.source.strike = typed(200.0);
    r.source.dip = typed(12.0);
    r.source.rake = typed(90.0);
    assert_eq!(setting(&r), (Provenance::Derived, "slab_compare"));
    r.source.depth_km = from(10.0, Giver::HeldDepth);
    assert_eq!(setting(&r).1, "slab_compare_mechanism");
}

/// Both planes of an earthquake that bends the plate are far from the interface.
#[test]
fn neither_plane_on_the_interface_leaves_the_choice_open() {
    let mut r = request(38.0, 143.0, 7.5);
    r.source.depth_km = from(28.0, Giver::Cmt);
    r.source.strike = from(200.0, Giver::Cmt);
    r.source.dip = from(50.0, Giver::Cmt);
    r.source.rake = from(-90.0, Giver::Cmt);
    r.source.other_plane = Some([20.0, 40.0, -90.0]);
    assert!(cautions(&settle(&r, &japan)).contains(&"plane_ambiguous"));
    r.source.dip = from(12.0, Giver::Cmt);
    r.source.rake = from(90.0, Giver::Cmt);
    r.source.other_plane = Some([20.0, 78.0, 90.0]);
    assert!(!cautions(&settle(&r, &japan)).contains(&"plane_ambiguous"));
}

#[test]
fn a_number_without_a_use_is_not_listed_as_used() {
    let mut r = request(23.8, 121.9, 7.5);
    r.run.model = typed(ModelId::Comcot);
    r.run.detail = typed(Detail::Fast);
    r.run.min_depth_m = typed(50.0);
    r.run.courant = typed(0.5);
    r.run.step_s = typed(1.0);
    let one = settle(&r, &no_slab);
    assert_eq!(one.grids.len(), 1);
    for (key, method) in [("min_depth_m", "one_grid"), ("courant", "step_given")] {
        let line = line(&one, key);
        assert_eq!(
            (&line.value, line.provenance),
            (&Value::None, Provenance::Unused)
        );
        assert_eq!(line.method, method);
    }
    r.run.detail = typed(Detail::Standard);
    r.run.step_s = None;
    let nested = settle(&r, &no_slab);
    assert!(nested.grids.len() > 1);
    assert_eq!(number(&nested, "min_depth_m"), 50.0);
    assert_eq!(number(&nested, "courant"), 0.5);
}

/// What is written into the program is a parameter as well.
#[test]
fn fixed_limits_are_listed() {
    let mut r = request(23.8, 121.9, 7.5);
    r.run.model = typed(ModelId::Comcot);
    r.run.edge = typed(OpenEdge::Sponge);
    let comcot = settle(&r, &no_slab);
    assert!(comcot.grids.len() > 1);
    assert_eq!(word(&comcot, "equations"), "linear_outside");
    assert_eq!(number(&comcot, "land_limit_m"), 50.0);
    assert_eq!(number(&comcot, "sponge_cells"), 20.0);
    assert_eq!(
        (number(&comcot, "min_water_m"), number(&comcot, "pond_km2")),
        (1.0, 2000.0)
    );
    r.run.model = typed(ModelId::GeoClaw);
    assert_eq!(number(&settle(&r, &no_slab), "sponge_cells"), 30.0);
    r.run.edge = None;
    let open = settle(&r, &no_slab);
    assert_eq!(word(&open, "equations"), "nonlinear_shallow_water");
    assert_eq!(line(&open, "sponge_cells").method, "radiation_edge");
    assert_eq!(line(&open, "land_limit_m").method, "not_in_model");
}

#[test]
fn a_deep_earthquake_is_inside_a_plate_even_where_none_is_known() {
    let mut r = request(54.9, 153.3, 8.3);
    r.source.depth_km = typed(609.0);
    let setup = settle(&r, &no_slab);
    assert_eq!(word(&setup, "setting"), "intraslab");
    assert_eq!(line(&setup, "setting").method, "deep_slab");
    assert_eq!(number(&setup, "rigidity_gpa"), 60.0);
}

#[test]
fn it_is_cheap() {
    let started = std::time::Instant::now();
    for _ in 0..20 {
        settle(&request(-20.0, -100.0, 9.0), &no_slab);
    }
    assert!(started.elapsed().as_millis() < 20 * 20);
}
