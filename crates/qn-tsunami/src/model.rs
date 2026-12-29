//! The models a run can use, and which one suits a place.

use serde::{Deserialize, Serialize};

use crate::grid::GRAVITY;

/// A numerical scheme, named after the program that made it known.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelId {
    /// Linear long waves on the sphere with the Coriolis force (Tohoku University).
    TunamiF1,
    /// Non-linear long waves with bottom friction and run-up (Tohoku University).
    TunamiN2,
    /// Linear offshore, non-linear near the coast, nested grids (Cornell, GNS).
    Comcot,
    /// Boussinesq-type dispersive waves (JAMSTEC, ANU, URS).
    Jagurs,
    /// Method of splitting along characteristics (NOAA PMEL).
    Most,
    /// Finite volumes with the f-wave Riemann solver (Clawpack).
    GeoClaw,
    /// Finite volumes, path-conservative IFCP flux with a WAF limiter (Málaga).
    HySea,
    /// Linear long waves with an active window that grows with the wave (GFZ).
    EasyWave,
}

/// The equations a model solves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Equations {
    LinearShallowWater,
    NonlinearShallowWater,
    Boussinesq,
}

/// What is known about a model, for lists and for the report.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Model {
    pub id: ModelId,
    /// The name as its authors write it.
    pub name: &'static str,
    pub institute: &'static str,
    /// ISO 3166-1 alpha-2 codes of the countries.
    pub countries: &'static [&'static str],
    pub equations: Equations,
    /// Whether land can be flooded. Where not, the coast is a wall.
    pub inundation: bool,
    pub friction: bool,
    pub coriolis: bool,
    /// The published description this project's code follows.
    pub reference: &'static str,
    /// Where the original program is found.
    pub url: &'static str,
}

/// Every model, in the order of the lists.
pub const MODELS: [Model; 8] = [
    Model {
        id: ModelId::TunamiN2,
        name: "TUNAMI-N2",
        institute: "Tohoku University",
        countries: &["JP"],
        equations: Equations::NonlinearShallowWater,
        inundation: true,
        friction: true,
        coriolis: true,
        reference: "Goto, Ogawa, Shuto & Imamura (1997), IOC Manuals and Guides 35; Imamura, Yalciner & Ozyurt (2006), TUNAMI manual v3.1",
        url: "https://www.tsunami.irides.tohoku.ac.jp/media/files/_u/project/manual-ver-3_1.pdf",
    },
    Model {
        id: ModelId::TunamiF1,
        name: "TUNAMI-F1",
        institute: "Tohoku University",
        countries: &["JP"],
        equations: Equations::LinearShallowWater,
        inundation: false,
        friction: false,
        coriolis: true,
        reference: "Goto, Ogawa, Shuto & Imamura (1997), IOC Manuals and Guides 35",
        url: "https://www.tsunami.irides.tohoku.ac.jp/media/files/_u/project/manual-ver-3_1.pdf",
    },
    Model {
        id: ModelId::Jagurs,
        name: "JAGURS",
        institute: "JAMSTEC, ANU, URS",
        countries: &["JP", "AU"],
        equations: Equations::Boussinesq,
        inundation: true,
        friction: true,
        coriolis: true,
        reference: "Baba, Takahashi, Kaneda, Ando, Matsuoka & Kato (2015), Pure Appl. Geophys. 172, 3455",
        url: "https://github.com/jagurs-admin/jagurs",
    },
    Model {
        id: ModelId::Comcot,
        name: "COMCOT",
        institute: "Cornell University, GNS Science",
        countries: &["US", "NZ"],
        equations: Equations::NonlinearShallowWater,
        inundation: true,
        friction: true,
        coriolis: true,
        reference: "Liu, Woo & Cho (1998); Wang (2009), COMCOT user manual v1.7",
        url: "https://www.gns.cri.nz/data-and-resources/comcot-a-tsunami-generation-propagation-and-run-up-model/",
    },
    Model {
        id: ModelId::Most,
        name: "MOST",
        institute: "NOAA PMEL",
        countries: &["US"],
        equations: Equations::NonlinearShallowWater,
        inundation: true,
        friction: true,
        coriolis: true,
        reference: "Titov & Synolakis (1998), J. Waterway Port Coastal Ocean Eng. 124, 157",
        url: "https://nctr.pmel.noaa.gov/model.html",
    },
    Model {
        id: ModelId::GeoClaw,
        name: "GeoClaw",
        institute: "University of Washington",
        countries: &["US"],
        equations: Equations::NonlinearShallowWater,
        inundation: true,
        friction: true,
        coriolis: true,
        reference: "LeVeque, George & Berger (2011), Acta Numerica 20, 211",
        url: "https://www.clawpack.org/geoclaw.html",
    },
    Model {
        id: ModelId::HySea,
        name: "Tsunami-HySEA",
        institute: "Universidad de Málaga",
        countries: &["ES"],
        equations: Equations::NonlinearShallowWater,
        inundation: true,
        friction: true,
        coriolis: true,
        reference: "Macías, Castro, Ortega, Escalante & González-Vida (2017), Pure Appl. Geophys. 174, 3147",
        url: "https://github.com/edanya-uma/Tsunami-HySEA",
    },
    Model {
        id: ModelId::EasyWave,
        name: "easyWave",
        institute: "GFZ Potsdam",
        countries: &["DE"],
        equations: Equations::LinearShallowWater,
        inundation: false,
        friction: false,
        coriolis: true,
        reference: "Christgau, Spazier, Schnor, Hammitzsch, Babeyko & Wächter (2014)",
        url: "https://git.gfz-potsdam.de/id2/geoperil/easyWave",
    },
];

/// What is known about a model.
pub fn model(id: ModelId) -> &'static Model {
    MODELS
        .iter()
        .find(|m| m.id == id)
        .expect("every model is in the list")
}

/// Highest Courant number of a run of `id`. The schemes are stable up to 1, that of
/// Tsunami-HySEA near a shore up to 0.83 in one direction; the rest is for currents and
/// for waves that deepen the water.
pub const fn most_courant(id: ModelId) -> f64 {
    match id {
        ModelId::HySea => 0.8,
        _ => 0.95,
    }
}

/// Courant number of a run that names none.
const COURANT: [(ModelId, f64); 8] = [
    (ModelId::TunamiF1, 0.8),
    (ModelId::TunamiN2, 0.8),
    (ModelId::Comcot, 0.8),
    (ModelId::Jagurs, 0.8),
    (ModelId::Most, 0.8),
    (ModelId::GeoClaw, 0.8),
    // That of the example that comes with the program.
    (ModelId::HySea, 0.5),
    (ModelId::EasyWave, 0.8),
];

/// Courant number of a run of `id` that names none.
pub fn courant(id: ModelId) -> f64 {
    COURANT
        .iter()
        .find(|c| c.0 == id)
        .expect("every model has one")
        .1
}

/// The Courant number of a step of one second over cells of `dx` by `dy` metres
/// in water of `depth_m`. The leapfrog schemes and Tsunami-HySEA feel both directions
/// at once, and the latter counts their sum; the others take one after the other.
pub fn courant_rate(id: ModelId, dx: f64, dy: f64, depth_m: f64) -> f64 {
    let speed = (GRAVITY * depth_m.max(0.0)).sqrt();
    match id {
        ModelId::TunamiF1
        | ModelId::TunamiN2
        | ModelId::Comcot
        | ModelId::Jagurs
        | ModelId::EasyWave => speed * dx.recip().hypot(dy.recip()),
        ModelId::Most | ModelId::GeoClaw => speed / dx.min(dy),
        ModelId::HySea => speed * (dx.recip() + dy.recip()),
    }
}

/// A box of longitudes and latitudes: west, east, south, north. `east` may pass
/// 180.
type Region = [f64; 4];

/// Where a model has a regional tradition. The first box that holds a place
/// counts.
const REGIONS: [(Region, ModelId, &str); 13] = [
    ([118.0, 123.0, 21.0, 26.5], ModelId::Comcot, "taiwan_comcot"),
    (
        [123.0, 155.0, 23.5, 47.0],
        ModelId::TunamiN2,
        "japan_tunami",
    ),
    (
        [163.0, 190.0, -55.0, -24.0],
        ModelId::Comcot,
        "new_zealand_comcot",
    ),
    // Indonesia with the Pacific side of it, then the open Indian Ocean.
    (
        [95.0, 141.0, -13.0, 6.0],
        ModelId::EasyWave,
        "indian_ocean_easywave",
    ),
    (
        [30.0, 100.0, -50.0, 28.0],
        ModelId::EasyWave,
        "indian_ocean_easywave",
    ),
    (
        [100.0, 125.0, -40.0, -8.0],
        ModelId::EasyWave,
        "indian_ocean_easywave",
    ),
    ([-35.0, 42.0, 26.0, 72.0], ModelId::HySea, "europe_hysea"),
    ([-84.0, -57.0, 9.5, 23.0], ModelId::HySea, "caribbean_hysea"),
    (
        [-89.0, -84.0, 15.5, 23.0],
        ModelId::HySea,
        "caribbean_hysea",
    ),
    (
        [-135.0, -116.0, 32.0, 51.0],
        ModelId::GeoClaw,
        "north_america_geoclaw",
    ),
    // Alaska with the Aleutians, Hawaii, and the American islands in the west.
    ([165.0, 232.0, 50.0, 72.0], ModelId::Most, "pacific_most"),
    ([196.0, 208.0, 16.0, 25.0], ModelId::Most, "pacific_most"),
    ([140.0, 150.0, 10.0, 21.0], ModelId::Most, "pacific_most"),
];

/// The model that suits an earthquake at a place, and the key of the reason.
/// The scheme does not make the result better there; its use does: results can be
/// compared with those that exist.
pub fn recommend(lat: f64, lon: f64) -> (ModelId, &'static str) {
    REGIONS
        .iter()
        .find(|([west, east, south, north], ..)| {
            let from_west = (lon - west).rem_euclid(360.0);
            from_west <= east - west && (*south..=*north).contains(&lat)
        })
        .map_or((ModelId::TunamiN2, "elsewhere_tunami"), |r| (r.1, r.2))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_get_the_model_of_their_region() {
        for (place, lat, lon, expected) in [
            ("Sanriku", 38.3, 142.4, ModelId::TunamiN2),
            ("Nankai", 33.0, 135.0, ModelId::TunamiN2),
            ("Noto", 37.5, 137.2, ModelId::TunamiN2),
            ("Ishigaki", 24.0, 124.3, ModelId::TunamiN2),
            ("Hualien", 23.8, 121.7, ModelId::Comcot),
            ("Hengchun", 21.7, 120.5, ModelId::Comcot),
            ("Hikurangi", -39.0, 178.5, ModelId::Comcot),
            ("Kermadec", -29.7, -177.3, ModelId::Comcot),
            ("Cascadia", 45.0, -125.0, ModelId::GeoClaw),
            ("Kodiak", 57.0, -152.0, ModelId::Most),
            ("Aleutians", 51.5, -178.0, ModelId::Most),
            ("Hilo", 19.3, -155.0, ModelId::Most),
            ("Crete", 35.0, 24.0, ModelId::HySea),
            ("Lisbon", 36.5, -10.0, ModelId::HySea),
            ("Puerto Rico", 19.0, -66.0, ModelId::HySea),
            ("Sumatra", 3.3, 95.9, ModelId::EasyWave),
            ("Palu", -0.2, 119.8, ModelId::EasyWave),
            ("Makran", 24.5, 63.0, ModelId::EasyWave),
            ("Manila trench", 15.0, 119.0, ModelId::TunamiN2),
            ("Maule", -36.0, -73.0, ModelId::TunamiN2),
        ] {
            assert_eq!(recommend(lat, lon).0, expected, "{place}");
            assert_eq!(recommend(lat, lon + 360.0), recommend(lat, lon));
        }
    }

    #[test]
    fn every_model_is_listed_once() {
        for m in &MODELS {
            assert_eq!(MODELS.iter().filter(|o| o.id == m.id).count(), 1);
            assert_eq!(model(m.id), m);
            assert!(courant(m.id) <= most_courant(m.id));
        }
    }
}
