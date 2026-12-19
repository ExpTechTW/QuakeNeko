//! The bundled models, as handles to the travel-time catalogue.

use std::collections::HashSet;
use std::path::Path;

use qn_velocity::catalog::SSST_FILE;
use qn_velocity::{BuildParams, BundledModel, Kind, Role, Scope, VelocityError, table_cache};

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/traveltime");

fn dir() -> &'static Path {
    Path::new(DIR)
}

fn bundled(id: &str) -> BundledModel {
    BundledModel::get(id).expect("in the travel-time catalogue")
}

#[test]
fn ids_names_and_files() {
    // The ids settings and the page use, and the names origins carry: as
    // before the catalogue.
    let models: Vec<(&str, &str)> = BundledModel::locatable()
        .map(|m| (m.id(), m.name()))
        .collect();
    assert_eq!(
        models,
        [
            ("taiwan_1d", "Taiwan 1-D"),
            ("taiwan_h14_1d", "Taiwan H14 1-D"),
            ("tw_ps_h14", "TW-PS-H14 3-D"),
            ("swarm_default", "Swarm default"),
        ]
    );
    let global: Vec<(&str, &str)> = BundledModel::all()
        .filter(|m| m.scope() == Scope::Global)
        .map(|m| (m.id(), m.name()))
        .collect();
    assert_eq!(global, [("iasp91", "IASP91"), ("ak135", "AK135")]);
    for m in BundledModel::all() {
        assert_eq!(BundledModel::from_name(m.name()), Some(m));
        assert_eq!(BundledModel::from_name(&m.name().to_uppercase()), Some(m));
        assert_eq!(BundledModel::from_name(m.id()), Some(m));
        assert_eq!(BundledModel::get(m.id()), Some(m));
        assert!(m.entry().path(dir()).is_file(), "{}", m.entry().file);
        assert_eq!(m.is_3d(), m == bundled("tw_ps_h14"));
        assert_eq!(m.is_3d(), m.kind() == Kind::Grid3d);
    }
    assert_eq!(
        BundledModel::from_name(" swarm default "),
        Some(bundled("swarm_default"))
    );
    assert_eq!(BundledModel::from_name("nope"), None);
    assert_eq!(BundledModel::get("Taiwan 1-D"), None, "get takes the id");
    // Handles compare and hash by id.
    let set: HashSet<BundledModel> = BundledModel::all().chain(BundledModel::all()).collect();
    assert_eq!(set.len(), BundledModel::all().count());
    assert_eq!(format!("{:?}", bundled("ak135")), "BundledModel(\"ak135\")");
    assert_eq!(SSST_FILE, "station_terms_ssst.csv");
}

#[test]
fn roles() {
    assert_eq!(
        BundledModel::with_role(Role::Default),
        bundled("taiwan_h14_1d")
    );
    assert_eq!(BundledModel::with_role(Role::Tables), bundled("tw_ps_h14"));
    assert_eq!(BundledModel::with_role(Role::DeskGlobal), bundled("ak135"));
    assert_eq!(BundledModel::with_role(Role::Teleseism), bundled("iasp91"));
    assert_eq!(
        bundled("tw_ps_h14").fallback(),
        Some(bundled("taiwan_h14_1d"))
    );
    assert_eq!(bundled("taiwan_1d").fallback(), None);
}

#[test]
fn layered_models_load_by_name() {
    let t = bundled("taiwan_1d").load_layered(dir()).unwrap();
    assert_eq!((t.name(), t.len()), ("Taiwan 1-D", 10));
    let h = bundled("taiwan_h14_1d").load_layered(dir()).unwrap();
    assert_eq!((h.name(), h.len()), ("Taiwan H14 1-D", 26));
    let s = bundled("swarm_default").load_layered(dir()).unwrap();
    assert_eq!((s.name(), s.len()), ("Swarm default", 5));
    assert_eq!(s.layers()[0].vs, 3.30 / 1.73);
    assert_eq!(
        bundled("swarm_default").entry().vpvs,
        Some(qn_velocity::SWARM_DEFAULT_VPVS)
    );
    let f = bundled("tw_ps_h14").load_layered(dir()).unwrap();
    assert_eq!(f, h, "the 3-D model's fallback is the H14 1-D model");
    assert!(matches!(
        bundled("taiwan_1d").load_layered(Path::new("/nonexistent")),
        Err(VelocityError::Io { .. })
    ));
    // A global table has no 1-D model.
    assert!(matches!(
        bundled("ak135").load_layered(dir()),
        Err(VelocityError::InvalidModel(_))
    ));
}

#[test]
fn grid_only_for_the_3d_model_and_tables_only_for_tables() {
    let g = bundled("tw_ps_h14").load_grid(dir()).unwrap();
    assert_eq!(g.name(), "TW-PS-H14");
    assert!(matches!(
        bundled("taiwan_1d").load_grid(dir()),
        Err(VelocityError::InvalidModel(_))
    ));
    let t = bundled("iasp91").load_table(dir()).unwrap();
    assert_eq!(t.name(), "IASP91");
    assert!(matches!(
        bundled("tw_ps_h14").load_table(dir()),
        Err(VelocityError::InvalidModel(_))
    ));
}

#[test]
fn table_cache_uses_the_given_directory() {
    let cache = std::env::temp_dir().join(format!("qn-velocity-registry-{}", std::process::id()));
    let c = table_cache(bundled("tw_ps_h14"), dir(), &cache, BuildParams::default()).unwrap();
    assert_eq!(c.dir(), cache.as_path());
    assert!(table_cache(bundled("taiwan_1d"), dir(), &cache, BuildParams::default()).is_err());
    let _ = std::fs::remove_dir_all(&cache);
}

#[test]
fn bundled_station_terms() {
    for id in ["taiwan_1d", "taiwan_h14_1d", "tw_ps_h14"] {
        let t = bundled(id)
            .load_station_terms(dir())
            .unwrap()
            .expect("terms");
        assert_eq!(t.len(), 74);
        assert_eq!(t.ssst_len(), 0, "no SSST file is bundled");
    }
    for id in ["swarm_default", "iasp91", "ak135"] {
        assert!(
            bundled(id).load_station_terms(dir()).unwrap().is_none(),
            "{id}"
        );
    }
    assert!(matches!(
        bundled("taiwan_h14_1d").load_station_terms(Path::new("/nonexistent")),
        Err(VelocityError::Io { .. })
    ));
}

#[test]
fn an_ssst_file_beside_the_static_terms_is_read() {
    let tmp = std::env::temp_dir().join(format!("qn-velocity-ssst-{}", std::process::id()));
    let taiwan = tmp.join("regional/taiwan");
    std::fs::create_dir_all(&taiwan).unwrap();
    let terms = Path::new(DIR).join("regional/taiwan/station_terms.csv.gz");
    std::fs::copy(&terms, taiwan.join("station_terms.csv.gz")).unwrap();
    std::fs::write(
        taiwan.join(SSST_FILE),
        "station,phase,lat,lon,depth,term\nALS,P,23.5,121.0,10,0.25\n",
    )
    .unwrap();
    let t = bundled("taiwan_h14_1d")
        .load_station_terms(&tmp)
        .unwrap()
        .expect("terms");
    assert_eq!((t.len(), t.ssst_len()), (74, 1));
    std::fs::remove_dir_all(&tmp).ok();
}
