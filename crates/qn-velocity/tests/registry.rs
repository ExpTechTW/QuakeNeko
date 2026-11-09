//! The bundled-model registry.

use std::path::Path;

use qn_core::Phase;
use qn_velocity::registry::{SSST_FILE, STATION_TERMS_FILE};
use qn_velocity::{
    BuildParams, BundledModel, LayeredModel, Receiver, Source, TravelTimeModel, VelocityError,
    load_3d, load_station_terms, table_cache,
};

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/velocity");

fn dir() -> &'static Path {
    Path::new(DIR)
}

#[test]
fn names_and_files() {
    let names: Vec<&str> = BundledModel::ALL.iter().map(|m| m.name()).collect();
    assert_eq!(
        names,
        [
            "Taiwan 1-D",
            "Taiwan H14 1-D",
            "Swarm default",
            "TW-PS-H14 3-D"
        ]
    );
    for m in BundledModel::ALL {
        assert_eq!(BundledModel::from_name(m.name()), Some(m));
        assert_eq!(BundledModel::from_name(&m.name().to_uppercase()), Some(m));
        let stem = m.file_name().split('.').next().unwrap();
        assert_eq!(BundledModel::from_name(stem), Some(m));
        assert!(dir().join(m.file_name()).is_file(), "{}", m.file_name());
        assert_eq!(m.is_3d(), m == BundledModel::TwPsH14_3D);
    }
    assert_eq!(
        BundledModel::from_name(" swarm default "),
        Some(BundledModel::SwarmDefault)
    );
    assert_eq!(BundledModel::from_name("iasp91"), None);
    assert_eq!(
        (STATION_TERMS_FILE, SSST_FILE),
        ("station_terms.csv", "station_terms_ssst.csv")
    );
}

#[test]
fn layered_models_load_by_name() {
    let t = BundledModel::Taiwan1D.load_layered(dir()).unwrap();
    assert_eq!((t.name(), t.len()), ("Taiwan 1-D", 10));
    let h = BundledModel::TaiwanH14_1D.load_layered(dir()).unwrap();
    assert_eq!((h.name(), h.len()), ("Taiwan H14 1-D", 26));
    let s = BundledModel::SwarmDefault.load_layered(dir()).unwrap();
    assert_eq!((s.name(), s.len()), ("Swarm default", 5));
    assert_eq!(s.layers()[0].vs, 3.30 / 1.73);
    let f = BundledModel::TwPsH14_3D.load_layered(dir()).unwrap();
    assert_eq!(f, h, "the 3-D model's fallback is the H14 1-D model");
    assert!(matches!(
        BundledModel::Taiwan1D.load_layered(Path::new("/nonexistent")),
        Err(VelocityError::Io { .. })
    ));
}

#[test]
fn grid_only_for_the_3d_model() {
    let g = BundledModel::TwPsH14_3D.load_grid(dir()).unwrap();
    assert_eq!(g.name(), "TW-PS-H14");
    assert!(matches!(
        BundledModel::Taiwan1D.load_grid(dir()),
        Err(VelocityError::InvalidModel(_))
    ));
}

#[test]
fn load_3d_without_stations_is_the_1d_fallback() {
    let cache = std::env::temp_dir().join(format!("qn-velocity-registry-{}", std::process::id()));
    let m = load_3d(dir(), &cache, &[], BuildParams::default()).unwrap();
    assert_eq!(m.name(), "TW-PS-H14 3-D");
    assert!(m.tables().is_empty());
    let one: LayeredModel = BundledModel::TaiwanH14_1D.load_layered(dir()).unwrap();
    let r = Receiver {
        id: "TW.SSLB".into(),
        lat: 23.7876,
        lon: 120.954,
        elev_km: 0.45,
    };
    let src = Source {
        lat: 23.5,
        lon: 121.2,
        depth_km: 12.0,
    };
    assert_eq!(
        m.travel_time(Phase::P, &src, &r),
        one.travel_time(Phase::P, &src, &r)
    );
    let c = table_cache(dir(), &cache, BuildParams::default()).unwrap();
    assert_eq!(c.dir(), cache.as_path());
    let _ = std::fs::remove_dir_all(&cache);
}

#[test]
fn bundled_station_terms() {
    let t = load_station_terms(dir()).unwrap();
    assert_eq!(t.len(), 74);
    assert_eq!(t.ssst_len(), 0, "no SSST file is bundled");
    assert!(matches!(
        load_station_terms(Path::new("/nonexistent")),
        Err(VelocityError::Io { .. })
    ));
}
