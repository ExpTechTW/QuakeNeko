//! Background 3-D table builds through the registry, on a small domain so
//! a build takes well under a second: requests return at once, the 1-D
//! fallback answers until tables arrive, progress is reported, tables are
//! kept on disk and reused, and shutdown stops the builder.

mod common;

use std::time::Duration;

use common::assets;
use qn_core::traveltime::{Receiver, Source, TravelTimeModel};
use qn_core::{Phase, Station};
use qn_pipeline::models::{ModelChoice, ModelRegistry};
use qn_velocity::{BuildParams, BundledModel, Domain};

/// The travel-time catalogue's model `id`.
fn bundled(id: &str) -> BundledModel {
    BundledModel::get(id).expect("in the travel-time catalogue")
}

fn params() -> BuildParams {
    BuildParams {
        domain: Domain {
            lat_min: 23.6,
            lat_max: 24.0,
            lon_min: 121.3,
            lon_max: 121.7,
            max_depth: 30.0,
            margin: 5.0,
        },
        march_h: 2.0,
    }
}

fn rcv(st: &Station) -> Receiver {
    Receiver {
        id: st.id.to_string(),
        lat: st.lat,
        lon: st.lon,
        elev_km: st.elev_km(),
    }
}

#[test]
fn builds_in_background_and_reuses_the_cache() {
    let dir = std::env::temp_dir().join(format!("qnp-tt3d-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let a = Station::new("TW", "AAA", 23.75, 121.45, 100.0);
    let b = Station::new("TW", "BBB", 23.9, 121.6, 0.0);
    let far = Station::new("XX", "FAR", 40.0, 140.0, 0.0);
    let src = Source {
        lat: 23.8,
        lon: 121.5,
        depth_km: 10.0,
    };
    let choice = ModelChoice::new(bundled("tw_ps_h14"));
    {
        let reg = ModelRegistry::with_table_cache(assets().join("traveltime"), &dir, params(), 2)
            .unwrap();
        let fallback = reg
            .resolve(&ModelChoice::new(bundled("taiwan_h14_1d")))
            .unwrap();
        assert_eq!(reg.request_tables(&[a.clone(), b.clone(), far.clone()]), 2);
        assert_eq!(
            reg.request_tables(std::slice::from_ref(&a)),
            0,
            "asked already"
        );
        let early = reg.resolve(&choice).unwrap(); // never waits
        assert!(early.tables_ready() <= 2);
        let p = reg.table_progress();
        assert_eq!((p.requested, p.outside), (2, 1));
        assert!(reg.wait_for_tables(Duration::from_secs(300)));
        let p = reg.table_progress();
        assert_eq!(
            (p.ready, p.pending, p.failed, p.building),
            (2, 0, 0, 0),
            "{p:?}"
        );
        assert!(p.is_idle() && p.fraction() == 1.0);
        let m = reg.resolve(&choice).unwrap();
        assert_eq!(m.tables_ready(), 2);
        let snap = reg.tables_snapshot();
        assert!(snap.has("TW.AAA") && snap.has("TW.BBB") && !snap.has("XX.FAR"));
        let t3 = m.travel_time(Phase::P, &src, &rcv(&a)).unwrap().time;
        let t1 = fallback.travel_time(Phase::P, &src, &rcv(&a)).unwrap().time;
        assert!(
            (t3 - t1).abs() > 1e-6 && (t3 - t1).abs() < 1.0,
            "3-D {t3} vs 1-D {t1}"
        );
        // a station without tables: the fallback's time
        let c = Station::new("TW", "CCC", 23.7, 121.4, 0.0);
        assert_eq!(
            m.travel_time(Phase::S, &src, &rcv(&c)),
            fallback.travel_time(Phase::S, &src, &rcv(&c))
        );
        assert!(dir.join("TW.AAA.tt3d").is_file());
        // a moved station is queued again (but see the crate report:
        // qn-velocity's TableCache keeps the tables it holds in memory)
        let moved = Station::new("TW", "AAA", 23.76, 121.45, 100.0);
        assert_eq!(reg.request_tables(&[moved]), 1);
        assert!(reg.wait_for_tables(Duration::from_secs(300)));
        assert_eq!(reg.table_progress().ready, 2);
        // after shutdown nothing is built
        reg.shutdown();
        let d = Station::new("TW", "DDD", 23.8, 121.35, 0.0);
        assert_eq!(reg.request_tables(&[d]), 1);
        assert!(!reg.wait_for_tables(Duration::from_millis(200)));
    }
    // A new registry loads the kept tables instead of building them.
    let reg =
        ModelRegistry::with_table_cache(assets().join("traveltime"), &dir, params(), 2).unwrap();
    let t0 = std::time::Instant::now();
    assert_eq!(reg.request_tables(std::slice::from_ref(&b)), 1);
    assert!(reg.wait_for_tables(Duration::from_secs(300)));
    assert_eq!(reg.table_progress().ready, 1);
    eprintln!("reloaded from disk in {:.2?}", t0.elapsed());
    let _ = std::fs::remove_dir_all(&dir);
}

/// The types the application shares between threads.
#[test]
fn shared_types_are_send_and_sync() {
    fn check<T: Send + Sync>() {}
    check::<ModelRegistry>();
    check::<qn_pipeline::models::TableService>();
    check::<qn_pipeline::models::ResolvedModel>();
    check::<qn_pipeline::stations::StationIndex>();
    check::<qn_pipeline::assoc::AssocGrid>();
    check::<qn_pipeline::resp::RespSet>();
    check::<qn_pipeline::grouping::Instrument>();
    check::<qn_pipeline::autopick::AutoPickResult>();
}
