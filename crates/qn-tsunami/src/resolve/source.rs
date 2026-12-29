//! The earthquake: where, which plane, how large.

use serde::Serialize;

use super::{Ground, List, Settled, check, places, provenance, settled, unused, within};
use crate::Error;
use crate::fault::{Fault, FaultReference};
use crate::grid::Geometry;
use crate::okada::Rupture;
use crate::scaling::{self, ScalingId};
use crate::setup::{Giver, Group, Provenance, SourceRequest, Value};
use crate::slab::SlabPoint;
use crate::surface;

/// Below this depth the two sides of a plate interface no longer stick, km.
const INTERFACE_KM: f64 = 60.0;
/// Deepest plate interface whose strike is a hint for the faults above it, km.
const HINT_KM: f64 = 100.0;
/// Largest angle between a fault and the interface for an interface earthquake.
const INTERFACE_ANGLE: f64 = 35.0;
/// How far a plate interface gives a hint of the strike, km.
const NEARBY_KM: f64 = 300.0;
/// Depth of a shallow earthquake whose depth is not known, km.
const SHALLOW_KM: f64 = 15.0;
/// Crust of the collision between the Philippine Sea plate and Eurasia: west,
/// east, south, north, and depth in km.
const TAIWAN: ([f64; 4], f64) = ([119.5, 122.0, 21.8, 25.4], 45.0);
/// Strike of its mountains and of its great reverse faults, which dip to the east.
const TAIWAN_STRIKE: f64 = 20.0;

/// The earthquake with everything the grids need of it.
pub(super) struct Source {
    pub lat: f64,
    pub lon: f64,
    pub mw: f64,
    pub faults: Vec<Fault>,
    /// Middle of the faults, weighted by their moment.
    pub centre: (f64, f64),
    /// Length of the whole rupture, km.
    pub extent_km: f64,
    /// Width of what the sea floor lifts, km.
    pub wave_km: f64,
}

/// What kind of earthquake it is.
#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Interface,
    Intraslab,
    Crustal,
    Unknown,
}

/// Which plane is used.
#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Plane {
    Given,
    Other,
    Slab,
    Assumed,
}

const FAULT: Group = Group::Fault;

pub(super) fn settle(
    request: &SourceRequest,
    ground: &Ground<'_>,
    list: &mut List,
) -> Result<Source, Error> {
    for (key, given, least, most) in [
        ("lat", request.lat, -85.0, 85.0),
        ("lon", request.lon, -180.0, 360.0),
        ("depth_km", request.depth_km, 0.0, 700.0),
        ("mw", request.mw, 5.0, 10.0),
        ("strike", request.strike, 0.0, 360.0),
        ("dip", request.dip, 0.0, 90.0),
        ("rake", request.rake, -180.0, 180.0),
        ("length_km", request.length_km, 0.1, 3000.0),
        ("width_km", request.width_km, 0.1, 1000.0),
        ("slip_m", request.slip_m, 1e-3, 200.0),
        ("rigidity_gpa", request.rigidity_gpa, 1.0, 200.0),
        ("rise_s", request.rise_s, 0.0, 3600.0),
    ] {
        check(key, given, least, most)?;
    }
    if let Some([strike, dip, rake]) = request.other_plane {
        within("other_strike", strike, 0.0, 360.0)?;
        within("other_dip", dip, 0.0, 90.0)?;
        within("other_rake", rake, -180.0, 180.0)?;
    }
    if request.faults.is_empty() {
        one_fault(request, ground, list)
    } else {
        ready_faults(request, ground, list)
    }
}

/// Name, time and place.
fn event(request: &SourceRequest, lat: Settled<f64>, lon: Settled<f64>, list: &mut List) {
    match &request.name {
        Some(name) => {
            let from = provenance(name.from);
            list.text(Group::Event, "name", name.value.clone(), from);
        }
        None => list.none(Group::Event, "name", Provenance::Missing, "not_given"),
    }
    match request.time {
        Some(t) => list.put(
            Group::Event,
            "time",
            Value::Time(t.value),
            ("", 0),
            provenance(t.from),
            "",
        ),
        None => list.none(Group::Event, "time", Provenance::Missing, "not_given"),
    }
    list.number(Group::Event, "lat", "°", 3, lat);
    list.number(Group::Event, "lon", "°", 3, lon);
}

fn magnitude(request: &SourceRequest, mw: Settled<f64>, list: &mut List) {
    list.number(Group::Event, "mw", "", 2, mw);
    let scale = request.mag_type.as_deref();
    match scale {
        Some(scale) => list.text(
            Group::Event,
            "mag_type",
            scale.into(),
            request
                .mw
                .map_or(Provenance::Entered, |m| provenance(m.from)),
        ),
        None => list.none(Group::Event, "mag_type", Provenance::Missing, "not_given"),
    }
    list.derived(
        Group::Event,
        "m0",
        "N·m",
        2,
        scaling::moment(mw.value),
        "mw_to_m0",
    );
    let moment_scale = match scale {
        Some(scale) => scale.to_ascii_lowercase().starts_with("mw"),
        None => request.mw.is_none_or(|m| m.from != Giver::Magnitude),
    };
    if !moment_scale {
        list.caution("magnitude_type", &[mw.value]);
    }
}

fn slab_lines(slab: Option<SlabPoint>, list: &mut List) {
    let Some(s) = slab else {
        for key in ["slab", "slab_depth_km", "slab_strike", "slab_dip"] {
            list.none(FAULT, key, Provenance::Missing, "slab_none");
        }
        return;
    };
    let code = String::from_utf8_lossy(&s.slab).into_owned();
    list.put(
        FAULT,
        "slab",
        Value::Text(code),
        ("", 0),
        Provenance::Derived,
        "slab",
    );
    list.derived(FAULT, "slab_depth_km", "km", 1, s.depth_km, "slab");
    list.derived(FAULT, "slab_strike", "°", 0, s.strike, "slab");
    list.derived(FAULT, "slab_dip", "°", 0, s.dip, "slab");
}

/// The nearest plate interface around a place without one.
fn nearby(
    lat: f64,
    lon: f64,
    slab_at: &dyn Fn(f64, f64) -> Option<SlabPoint>,
) -> Option<SlabPoint> {
    let rings = (NEARBY_KM / 25.0) as u32;
    (1..=rings).find_map(|ring| {
        (0..36).find_map(|k| {
            let (lat, lon) =
                qn_core::geo::destination(lat, lon, f64::from(k) * 10.0, f64::from(ring) * 25.0);
            slab_at(lat, lon)
        })
    })
}

/// A plane with its slip.
#[derive(Clone, Copy)]
struct Mechanism {
    strike: f64,
    dip: f64,
    rake: f64,
}

type Vector = [f64; 3];

fn times(a: Vector, b: Vector) -> f64 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

impl Mechanism {
    fn from([strike, dip, rake]: [f64; 3]) -> Self {
        Self { strike, dip, rake }
    }

    fn is_thrust(self) -> bool {
        (45.0..=135.0).contains(&self.rake)
    }

    /// Unit vectors north, east and down: along the strike, up the dip, and the
    /// normal of the plane towards the hanging wall.
    fn frame(self) -> [Vector; 3] {
        let (ss, cs) = self.strike.to_radians().sin_cos();
        let (sd, cd) = self.dip.to_radians().sin_cos();
        [
            [cs, ss, 0.0],
            [cd * ss, -cd * cs, -sd],
            [-sd * ss, sd * cs, -cd],
        ]
    }

    /// The other plane of the same double couple: its normal is the slip of this
    /// one and its slip is the normal of this one.
    fn auxiliary(self) -> Self {
        let [along, up, mut slip] = self.frame();
        let (sin, cos) = self.rake.to_radians().sin_cos();
        let mut normal: Vector = std::array::from_fn(|k| along[k] * cos + up[k] * sin);
        if normal[2] > 0.0 {
            normal = normal.map(|v| -v);
            slip = slip.map(|v| -v);
        }
        let dip = (-normal[2]).clamp(-1.0, 1.0).acos().to_degrees();
        let strike = if normal[0].hypot(normal[1]) < 1e-9 {
            self.strike + 180.0
        } else {
            (-normal[0]).atan2(normal[1]).to_degrees()
        };
        let other = Self {
            strike: strike.rem_euclid(360.0),
            dip,
            rake: 0.0,
        };
        let [along, up, _] = other.frame();
        let rake = times(slip, up).atan2(times(slip, along)).to_degrees();
        Self { rake, ..other }
    }

    /// Angle to the plate interface.
    fn angle_to(self, slab: SlabPoint) -> f64 {
        let slab = Self {
            strike: slab.strike,
            dip: slab.dip,
            rake: 90.0,
        };
        times(self.frame()[2], slab.frame()[2])
            .clamp(-1.0, 1.0)
            .acos()
            .to_degrees()
    }
}

/// The mechanism with where each angle came from.
struct Chosen {
    plane: Plane,
    method: &'static str,
    strike: Settled<f64>,
    dip: Settled<f64>,
    rake: Settled<f64>,
    /// The plane that is not used, when the event gave it.
    left: Option<(Mechanism, Provenance)>,
}

impl Chosen {
    fn mechanism(&self) -> Mechanism {
        Mechanism {
            strike: self.strike.value,
            dip: self.dip.value,
            rake: self.rake.value,
        }
    }
}

/// `on` is the plate interface when the earthquake can lie on it, `hint` a strike
/// for other faults here and its key.
fn choose(
    request: &SourceRequest,
    on: Option<SlabPoint>,
    hint: Option<(f64, &'static str)>,
    list: &mut List,
) -> Chosen {
    if let (Some(strike), Some(dip), Some(rake)) = (request.strike, request.dip, request.rake) {
        let given = Mechanism {
            strike: strike.value,
            dip: dip.value,
            rake: rake.value,
        };
        let as_given = |method| Chosen {
            plane: Plane::Given,
            method,
            strike: Settled::given(strike),
            dip: Settled::given(dip),
            rake: Settled::given(rake),
            left: None,
        };
        let from = provenance(strike.from);
        let other = match request.other_plane {
            Some(other) if strike.from != Giver::User => Mechanism::from(other),
            _ => return as_given("plane_given"),
        };
        let (take_other, method) = if let Some(slab) = on {
            (
                other.angle_to(slab) < given.angle_to(slab),
                "plane_near_slab",
            )
        } else if given.is_thrust() {
            (other.dip < given.dip, "plane_low_dip")
        } else {
            (false, "plane_first")
        };
        let taken = if take_other { other } else { given };
        if on.is_none_or(|slab| taken.angle_to(slab) > INTERFACE_ANGLE) {
            list.caution("plane_ambiguous", &[]);
        }
        if !take_other {
            return Chosen {
                left: Some((other, from)),
                ..as_given(method)
            };
        }
        let taken = |value| Settled {
            value,
            provenance: from,
            method: "",
        };
        return Chosen {
            plane: Plane::Other,
            method,
            strike: taken(other.strike),
            dip: taken(other.dip),
            rake: taken(other.rake),
            left: Some((given, from)),
        };
    }

    let strike = settled(request.strike, || match (on, hint) {
        (Some(slab), _) => (slab.strike, Provenance::Derived, "slab"),
        (None, Some((strike, method))) => (strike, Provenance::Assumed, method),
        (None, None) => (0.0, Provenance::Assumed, "no_hint"),
    });
    let dip = settled(request.dip, || match on {
        Some(slab) => (slab.dip, Provenance::Derived, "slab"),
        None => (45.0, Provenance::Assumed, "jma_database"),
    });
    let rake = settled(request.rake, || match on {
        Some(_) => (90.0, Provenance::Derived, "thrust"),
        None => (90.0, Provenance::Assumed, "jma_database"),
    });
    if dip.provenance == Provenance::Assumed || rake.provenance == Provenance::Assumed {
        list.caution("mechanism_assumed", &[dip.value, rake.value]);
    }
    if strike.method == "no_hint" {
        list.caution("strike_assumed", &[strike.value]);
    }
    let (plane, method) = match on {
        Some(_) => (Plane::Slab, "plane_from_slab"),
        None => (Plane::Assumed, "plane_assumed"),
    };
    Chosen {
        plane,
        method,
        strike,
        dip,
        rake,
        left: None,
    }
}

/// `on`: the interface is shallow and the depth fits. `known`: whether somebody
/// determined the depth, and the mechanism.
fn kind(
    (lat, lon, depth_km): (f64, f64, f64),
    mw: f64,
    slab: Option<SlabPoint>,
    on: bool,
    mechanism: Mechanism,
    known: (bool, bool),
) -> Settled<Kind> {
    let Some(slab) = slab else {
        return if depth_km > INTERFACE_KM {
            Settled::derived(Kind::Intraslab, "deep_slab")
        } else if in_taiwan(lat, lon, depth_km) {
            Settled::derived(Kind::Crustal, "slab_none")
        } else {
            Settled::derived(Kind::Unknown, "slab_none")
        };
    };
    let fits = mechanism.is_thrust() && mechanism.angle_to(slab) <= INTERFACE_ANGLE;
    let kind = if on && fits {
        Kind::Interface
    } else if depth_km >= slab.depth_km
        || (slab.depth_km > INTERFACE_KM && depth_km >= slab.depth_km - tolerance(mw))
    {
        Kind::Intraslab
    } else {
        Kind::Crustal
    };
    let (provenance, method) = match known {
        (true, true) => (Provenance::Derived, "slab_compare"),
        (true, false) => (Provenance::Derived, "slab_compare_depth"),
        (false, true) => (Provenance::Derived, "slab_compare_mechanism"),
        (false, false) => (Provenance::Assumed, "slab_assumed"),
    };
    Settled {
        value: kind,
        provenance,
        method,
    }
}

/// How far a hypocentre may be from the interface and still count as on it, km:
/// the errors of Slab2 and of a depth without stations above it, 10 km up to Mw 7.
/// From Mw 8 it is 20 km, for hardly any other fault of a subduction zone is large
/// enough.
fn tolerance(mw: f64) -> f64 {
    10.0 + 10.0 * (mw - 7.0).clamp(0.0, 1.0)
}

fn in_taiwan(lat: f64, lon: f64, depth_km: f64) -> bool {
    let ([west, east, south, north], deepest) = TAIWAN;
    (west..=east).contains(&lon) && (south..=north).contains(&lat) && depth_km <= deepest
}

/// The relation for a kind of earthquake and why.
fn relation(
    kind: Kind,
    (lat, lon, depth_km): (f64, f64, f64),
    mw: f64,
    mechanism: Mechanism,
) -> (ScalingId, &'static str) {
    match kind {
        Kind::Interface => (ScalingId::StrasserInterface, "scaling_interface"),
        Kind::Intraslab => (ScalingId::StrasserIntraslab, "scaling_intraslab"),
        Kind::Crustal | Kind::Unknown => {
            if in_taiwan(lat, lon, depth_km) && scaling::yen_ma_is_large(mw) {
                (ScalingId::YenMa, "scaling_collision")
            } else if mechanism.is_thrust() {
                (ScalingId::BlaserReverse, "scaling_reverse")
            } else {
                (ScalingId::WellsCoppersmith, "scaling_other")
            }
        }
    }
}

/// Length, width and slip. A value that is given stays. The moment gives what it
/// can: the slip when length and width are there, one side when the slip and the
/// other side are there. Only then the relation is asked: for both sides, for the
/// side that is missing, or for the shape when only the slip is given.
fn size(
    request: &SourceRequest,
    m0: f64,
    rigidity_gpa: f64,
    relation: (f64, f64),
) -> [Settled<f64>; 3] {
    // Slip in m times area in km².
    let potency = m0 / (rigidity_gpa * 1e9) / 1e6;
    let closing = |value| Settled::derived(value, "moment_closure");
    let (length, width) = match (request.length_km, request.width_km, request.slip_m) {
        (Some(l), None, Some(d)) => (Settled::given(l), closing(potency / (l.value * d.value))),
        (None, Some(w), Some(d)) => (closing(potency / (w.value * d.value)), Settled::given(w)),
        (None, None, Some(d)) => {
            let (area, shape) = (potency / d.value, relation.0 / relation.1);
            (
                Settled::derived((area * shape).sqrt(), "moment_and_shape"),
                Settled::derived((area / shape).sqrt(), "moment_and_shape"),
            )
        }
        (length, width, _) => {
            let or = |side, value| settled(side, || (value, Provenance::Derived, "relation"));
            (or(length, relation.0), or(width, relation.1))
        }
    };
    let slip = settled(request.slip_m, || {
        (
            potency / (length.value * width.value),
            Provenance::Derived,
            "moment_closure",
        )
    });
    [length, width, slip]
}

/// Moves a fault down until its upper edge is not above the sea floor. Returns by
/// how much, km.
fn submerge(fault: &mut Fault) -> f64 {
    let (top, _) = Rupture::new(fault, Geometry::Spherical).depths_km();
    let shift = (-top).max(0.0);
    fault.depth_km += shift;
    shift
}

fn one_fault(
    request: &SourceRequest,
    ground: &Ground<'_>,
    list: &mut List,
) -> Result<Source, Error> {
    let missing = |key| Error::Input(key, "missing".into());
    let lat = Settled::given(request.lat.ok_or_else(|| missing("lat"))?);
    let lon = Settled::given(request.lon.ok_or_else(|| missing("lon"))?);
    let lon = lon.with(qn_core::geo::normalize_lon(lon.value));
    let mw = Settled::given(request.mw.ok_or_else(|| missing("mw"))?);
    let at_centroid = matches!(
        lat.provenance,
        Provenance::Event(Giver::Cmt | Giver::WPhase)
    );

    let slab = (ground.slab)(lat.value, lon.value);
    let shallow_slab = slab.filter(|s| s.depth_km <= INTERFACE_KM);
    let depth = settled(request.depth_km, || match shallow_slab {
        Some(s) => (s.depth_km, Provenance::Derived, "slab"),
        None => (SHALLOW_KM, Provenance::Assumed, "shallow"),
    });
    let place = (lat.value, lon.value, depth.value);
    // A depth that the location held says nothing against the interface.
    let held = depth.provenance == Provenance::Event(Giver::HeldDepth);
    let on =
        shallow_slab.filter(|s| held || (s.depth_km - depth.value).abs() <= tolerance(mw.value));

    event(request, lat, lon, list);
    list.number(Group::Event, "depth_km", "km", 1, depth);
    magnitude(request, mw, list);
    let (lat, lon, mw) = (lat.value, lon.value, mw.value);
    match request.depth_km {
        None => list.caution("depth_assumed", &[depth.value]),
        Some(d) if held => list.caution("depth_held", &[d.value]),
        _ => {}
    }

    slab_lines(slab, list);
    let hint = if in_taiwan(lat, lon, depth.value) {
        Some((TAIWAN_STRIKE, "taiwan_trend"))
    } else {
        slab.map(|s| (s, "slab"))
            .or_else(|| nearby(lat, lon, ground.slab).map(|s| (s, "slab_nearby")))
            .filter(|(s, _)| s.depth_km <= HINT_KM)
            .map(|(s, method)| (s.strike, method))
    };
    let chosen = choose(request, on, hint, list);
    let mechanism = chosen.mechanism();
    let known = (
        request.depth_km.is_some() && !held,
        request.dip.is_some() && request.rake.is_some(),
    );
    let kind = kind(place, mw, slab, on.is_some(), mechanism, known);
    list.word(FAULT, "setting", &kind.value, kind.provenance, kind.method);
    let kind = kind.value;
    let plane = match chosen.plane {
        Plane::Assumed => Provenance::Assumed,
        Plane::Given if chosen.left.is_none() => chosen.strike.provenance,
        _ => Provenance::Derived,
    };
    list.word(FAULT, "plane", &chosen.plane, plane, chosen.method);
    list.number(FAULT, "strike", "°", 1, chosen.strike);
    list.number(FAULT, "dip", "°", 1, chosen.dip);
    list.number(FAULT, "rake", "°", 1, chosen.rake);
    let (other, from, method) = match chosen.left {
        Some((other, from)) => (other, from, ""),
        None => (
            mechanism.auxiliary(),
            Provenance::Derived,
            "auxiliary_plane",
        ),
    };
    for (key, value) in [
        ("other_strike", other.strike),
        ("other_dip", other.dip),
        ("other_rake", other.rake),
    ] {
        let v = Settled {
            value,
            provenance: from,
            method,
        };
        list.number(FAULT, key, "°", 1, v);
    }

    let reference = settled(request.reference, || {
        let method = if at_centroid {
            "centroid_centre"
        } else {
            "hypocentre_centre"
        };
        (FaultReference::Centre, Provenance::Default, method)
    });
    list.word(
        FAULT,
        "reference",
        &reference.value,
        reference.provenance,
        reference.method,
    );
    // A hypocentre lies below the sea level, a fault in the half-space of Okada below
    // the sea floor.
    let water_km = (ground.water_m)(lat, lon).map(|m| m.max(0.0) / 1000.0);
    match water_km {
        Some(water) => {
            list.derived(FAULT, "water_depth_km", "km", 2, water, "global_depths");
            depth_datum("sea_level", "sea_level_datum", list);
        }
        None => {
            list.none(FAULT, "water_depth_km", Provenance::Missing, "no_data");
            depth_datum("sea_floor", "sea_floor_datum", list);
        }
    }
    let relation = settled(request.scaling, || {
        let (id, method) = relation(kind, place, mw, mechanism);
        (id, Provenance::Derived, method)
    });
    let rigidity = settled(request.rigidity_gpa, || {
        let (value, method) = match kind {
            Kind::Interface => (40.0, "rigidity_interface"),
            Kind::Intraslab => (60.0, "rigidity_slab"),
            Kind::Crustal | Kind::Unknown => (30.0, "rigidity_crust"),
        };
        (value, Provenance::Default, method)
    });
    let sizes = size(
        request,
        scaling::moment(mw),
        rigidity.value,
        scaling::size(relation.value, mw),
    );
    let by_relation = sizes
        .iter()
        .any(|v| matches!(v.method, "relation" | "moment_and_shape"));
    if by_relation {
        list.word(
            FAULT,
            "scaling",
            &relation.value,
            relation.provenance,
            relation.method,
        );
        let info = scaling::scaling(relation.value);
        if !(info.mw_min..=info.mw_max).contains(&mw) {
            list.caution("scaling_range", &[mw, info.mw_min, info.mw_max]);
        }
    } else if request.scaling.is_some() {
        list.none(FAULT, "scaling", Provenance::Unused, "moment_closure");
    } else {
        list.none(FAULT, "scaling", Provenance::Missing, "moment_closure");
    }
    list.number(FAULT, "rigidity_gpa", "GPa", 0, rigidity);
    let [length, width, slip] = sizes;
    let rise = settled(request.rise_s, || (0.0, Provenance::Default, "at_once"));

    let mut fault = Fault {
        lon,
        lat,
        depth_km: (depth.value - water_km.unwrap_or(0.0)).max(0.0),
        reference: reference.value,
        strike: mechanism.strike,
        dip: mechanism.dip,
        rake: mechanism.rake,
        length_km: length.value,
        width_km: width.value,
        slip_m: slip.value,
        start_s: 0.0,
        rise_s: rise.value,
    };
    let shift = submerge(&mut fault);
    if shift > 1e-6 {
        list.caution("top_shifted", &[shift]);
    }
    list.number(FAULT, "length_km", "km", 1, length);
    list.number(FAULT, "width_km", "km", 1, width);
    list.derived(
        FAULT,
        "area_km2",
        "km²",
        0,
        length.value * width.value,
        "product",
    );
    list.number(FAULT, "slip_m", "m", 2, slip);
    let faults = vec![fault];
    let source = finish(faults, (lat, lon, mw), rigidity.value, list);
    let uniform = Settled {
        value: 1.0,
        provenance: Provenance::Default,
        method: "uniform",
    };
    list.number(FAULT, "fault_count", "", 0, uniform);
    list.word(
        FAULT,
        "slip_distribution",
        &"uniform",
        Provenance::Assumed,
        "uniform",
    );
    let start = Settled {
        value: 0.0,
        provenance: Provenance::Default,
        method: "at_once",
    };
    list.number(FAULT, "start_s", "s", 0, start);
    list.number(FAULT, "rise_s", "s", 0, rise);
    list.none(
        FAULT,
        "rupture_velocity",
        Provenance::Missing,
        "not_modelled",
    );
    if reference.method == "hypocentre_centre" && length.value >= 100.0 {
        list.caution("position_assumed", &[length.value / 2.0]);
    }
    if mw >= 7.5 {
        list.caution("uniform_slip", &[mw]);
    }
    Ok(source)
}

fn depth_datum(from: &'static str, method: &'static str, list: &mut List) {
    list.word(FAULT, "depth_datum", &from, Provenance::Default, method);
}

/// Lists what follows from the finished faults, and warns of what makes them
/// unlikely or unfit.
fn finish(
    faults: Vec<Fault>,
    (lat, lon, mw): (f64, f64, f64),
    rigidity_gpa: f64,
    list: &mut List,
) -> Source {
    let ruptures: Vec<Rupture> = faults
        .iter()
        .map(|f| Rupture::new(f, Geometry::Spherical))
        .collect();
    let potency: Vec<f64> = faults
        .iter()
        .map(|f| f.length_km * f.width_km * f.slip_m.abs())
        .collect();
    let sum: f64 = potency.iter().sum();
    let mean = |v: &dyn Fn(&Rupture) -> f64| {
        ruptures
            .iter()
            .zip(&potency)
            .map(|(r, p)| v(r) * p)
            .sum::<f64>()
            / sum
    };
    // Longitudes are taken from the first fault, so the date line does no harm.
    let first = ruptures[0].lon;
    let centre = (
        mean(&|r| r.lat),
        qn_core::geo::normalize_lon(first + mean(&|r| qn_core::geo::normalize_lon(r.lon - first))),
    );
    let centre_depth = mean(&|r| r.depth_km);
    let edges = ruptures.iter().map(|r| r.depths_km());
    let (top, bottom) = edges.fold((f64::INFINITY, 0.0f64), |(top, bottom), (t, b)| {
        (top.min(t), bottom.max(b))
    });
    let area: f64 = faults.iter().map(|f| f.length_km * f.width_km).sum();
    let m0 = sum * 1e6 * rigidity_gpa * 1e9;
    let fault_mw = scaling::magnitude(m0);
    // A circular crack of the same area: 7/16 M₀/r³.
    let stress_mpa = 7.0 / 16.0 * m0 / (area * 1e6 / std::f64::consts::PI).powf(1.5) / 1e6;
    list.derived(FAULT, "fault_mw", "", 2, fault_mw, "fault_sum");
    list.derived(
        FAULT,
        "stress_drop_mpa",
        "MPa",
        1,
        stress_mpa,
        "circular_crack",
    );
    for (key, unit, decimals, value) in [
        ("centre_lat", "°", 3, centre.0),
        ("centre_lon", "°", 3, centre.1),
        ("centre_depth_km", "km", 1, centre_depth),
        ("top_depth_km", "km", 1, top),
        ("bottom_depth_km", "km", 1, bottom),
    ] {
        list.derived(FAULT, key, unit, decimals, value, "fault_geometry");
    }

    if (fault_mw - mw).abs() > 0.1 {
        list.caution("moment_mismatch", &[mw, fault_mw]);
    }
    if !(0.1..=30.0).contains(&stress_mpa) {
        list.caution("stress_drop", &[stress_mpa]);
    }
    if fault_mw < 6.5 {
        list.caution("magnitude_small", &[fault_mw]);
    }
    if centre_depth > 100.0 {
        list.caution("deep_source", &[centre_depth]);
    }
    let lifting: f64 = faults
        .iter()
        .zip(&potency)
        .map(|(f, p)| p * f.rake.to_radians().sin().abs())
        .sum();
    if lifting < 0.5 * sum {
        list.caution("strike_slip", &[faults[0].rake]);
    }

    let longest = faults.iter().map(|f| f.length_km).fold(0.0, f64::max);
    let mut apart = 0.0f64;
    for (k, a) in ruptures.iter().enumerate() {
        for b in &ruptures[k + 1..] {
            apart = apart.max(qn_core::geo::distance_km(a.lat, a.lon, b.lat, b.lon));
        }
    }
    let extent_km = apart + longest;
    let dip = mean(&|r| r.dip()).to_radians();
    let wave_km = (area / extent_km * dip.cos()).max(2.0 * centre_depth);
    Source {
        lat,
        lon,
        mw,
        faults,
        centre,
        extent_km,
        wave_km,
    }
}

/// A source model that came as rectangles.
fn ready_faults(
    request: &SourceRequest,
    ground: &Ground<'_>,
    list: &mut List,
) -> Result<Source, Error> {
    let mut faults = request.faults.clone();
    let mut shift = 0.0f64;
    for f in &mut faults {
        for (value, least, most) in [
            (f.lat, -85.0, 85.0),
            (f.lon, -180.0, 360.0),
            (f.depth_km, 0.0, 700.0),
            (f.strike, -360.0, 360.0),
            (f.dip, 0.0, 90.0),
            (f.rake, -360.0, 360.0),
            (f.length_km, 0.1, 3000.0),
            (f.width_km, 0.1, 1000.0),
            (f.slip_m, -200.0, 200.0),
            (f.start_s, 0.0, 3600.0),
            (f.rise_s, 0.0, 3600.0),
        ] {
            within("faults", value, least, most)?;
        }
        shift = shift.max(submerge(f));
    }
    if faults.iter().all(|f| f.slip_m == 0.0) {
        return Err(Error::Input("faults", "no fault slips".into()));
    }
    let rigidity = settled(request.rigidity_gpa, || {
        (40.0, Provenance::Default, "rigidity_interface")
    });
    // The lines of the event come first, but follow from the faults.
    let mut later = List::default();
    let area: f64 = faults.iter().map(|f| f.length_km * f.width_km).sum();
    let m0: f64 = faults
        .iter()
        .map(|f| f.length_km * f.width_km * f.slip_m.abs() * 1e6)
        .sum::<f64>()
        * rigidity.value
        * 1e9;
    let mw = scaling::magnitude(m0);
    let source = finish(
        faults,
        (0.0, 0.0, request.mw.map_or(mw, |m| m.value)),
        rigidity.value,
        &mut later,
    );
    let from_sum = |value| (value, Provenance::Derived, "fault_sum");
    let lat = settled(request.lat, || from_sum(source.centre.0));
    let lon = settled(request.lon, || from_sum(source.centre.1));
    let lon = lon.with(qn_core::geo::normalize_lon(lon.value));
    event(request, lat, lon, list);
    match request.depth_km {
        Some(d) => list.number(Group::Event, "depth_km", "km", 1, Settled::given(d)),
        None => list.none(Group::Event, "depth_km", Provenance::Missing, "not_given"),
    }
    let method = if request.mw.is_some() {
        "replaces_mw"
    } else {
        "fault_sum"
    };
    let mw = Settled::derived(mw, method);
    list.number(Group::Event, "mw", "", 2, mw);
    list.none(
        Group::Event,
        "mag_type",
        unused(request.mag_type.is_some()),
        "replaced_by_faults",
    );
    list.derived(Group::Event, "m0", "N·m", 2, m0, "fault_sum");

    slab_lines((ground.slab)(lat.value, lon.value), list);
    let none = |list: &mut List, key, given| {
        list.none(FAULT, key, unused(given), "replaced_by_faults");
    };
    none(list, "setting", false);
    none(list, "plane", false);
    let faults = &source.faults;
    let range = |list: &mut List, key, unit, decimals: u8, value: &dyn Fn(&Fault) -> f64| {
        let (least, most) = faults
            .iter()
            .map(value)
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), v| {
                (a.min(v), b.max(v))
            });
        let decimals = decimals.max(places(least)).max(places(most));
        let value = if most - least < 1e-9 {
            Value::Number(least)
        } else {
            let n = usize::from(decimals);
            Value::Text(format!("{least:.n$}–{most:.n$}"))
        };
        list.put(FAULT, key, value, (unit, decimals), Provenance::Entered, "");
    };
    range(list, "strike", "°", 1, &|f| f.strike);
    range(list, "dip", "°", 1, &|f| f.dip);
    range(list, "rake", "°", 1, &|f| f.rake);
    for key in ["other_strike", "other_dip", "other_rake"] {
        none(list, key, request.other_plane.is_some());
    }
    let reference = faults[0].reference;
    if faults.iter().all(|f| f.reference == reference) {
        list.word(FAULT, "reference", &reference, Provenance::Entered, "");
    } else {
        list.word(FAULT, "reference", &"given_faults", Provenance::Entered, "");
    }
    none(list, "water_depth_km", false);
    depth_datum("sea_floor", "faults_datum", list);
    none(list, "scaling", request.scaling.is_some());
    list.number(FAULT, "rigidity_gpa", "GPa", 0, rigidity);
    range(list, "length_km", "km", 1, &|f| f.length_km);
    range(list, "width_km", "km", 1, &|f| f.width_km);
    list.derived(FAULT, "area_km2", "km²", 0, area, "fault_sum");
    range(list, "slip_m", "m", 2, &|f| f.slip_m);
    list.append(later);
    let count = Settled {
        value: faults.len() as f64,
        provenance: Provenance::Entered,
        method: "",
    };
    list.number(FAULT, "fault_count", "", 0, count);
    list.word(
        FAULT,
        "slip_distribution",
        &"given_faults",
        Provenance::Entered,
        "",
    );
    range(list, "start_s", "s", 0, &|f| f.start_s);
    range(list, "rise_s", "s", 0, &|f| f.rise_s);
    list.none(
        FAULT,
        "rupture_velocity",
        Provenance::Missing,
        "not_modelled",
    );
    if shift > 1e-6 {
        list.caution("top_shifted", &[shift]);
    }
    if let Some(step_s) = surface::rounded_times(faults) {
        list.caution("slip_times_rounded", &[step_s]);
    }
    Ok(Source {
        lat: lat.value,
        lon: lon.value,
        mw: mw.value,
        ..source
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_other_plane_of_known_mechanisms() {
        // 2011 Tohoku (GCMT) and 2024 Hualien (USGS W phase).
        for (a, b) in [
            ([203.0, 10.0, 88.0], [25.0, 80.0, 90.0]),
            ([222.0, 33.0, 103.0], [26.0, 58.0, 81.0]),
        ] {
            let other = Mechanism::from(a).auxiliary();
            let turn = |x: f64, y: f64| ((x - y + 180.0).rem_euclid(360.0) - 180.0).abs();
            assert!(turn(other.strike, b[0]) < 2.0, "{a:?}: {}", other.strike);
            assert!((other.dip - b[1]).abs() < 1.0, "{a:?}: {}", other.dip);
            assert!(turn(other.rake, b[2]) < 1.5, "{a:?}: {}", other.rake);
        }
    }

    #[test]
    fn the_other_plane_of_the_other_plane_is_the_first() {
        for strike in [10.0, 200.0, 355.0] {
            for dip in [5.0, 45.0, 80.0, 90.0] {
                for rake in [-170.0, -90.0, 0.0, 30.0, 90.0, 135.0] {
                    let first = Mechanism { strike, dip, rake };
                    let back = first.auxiliary().auxiliary();
                    let (a, b) = (first.frame(), back.frame());
                    // A vertical plane has two names; the moment tensor has one.
                    let tensor = |m: Mechanism, f: [Vector; 3]| {
                        let (s, c) = m.rake.to_radians().sin_cos();
                        let slip: Vector = std::array::from_fn(|k| f[0][k] * c + f[1][k] * s);
                        [0, 1, 2].map(|i| [0, 1, 2].map(|k| slip[i] * f[2][k] + slip[k] * f[2][i]))
                    };
                    let (a, b) = (tensor(first, a), tensor(back, b));
                    for (a, b) in a.iter().flatten().zip(b.iter().flatten()) {
                        assert!((a - b).abs() < 1e-9, "{strike} {dip} {rake}");
                    }
                }
            }
        }
    }
}
