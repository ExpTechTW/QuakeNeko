//! One 3-D table service shared by several registries (docs/STATE.md,
//! "Travel-time tables"): a station's tables are built once for all of them, whoever asks
//! while a build is queued or running waits on it, a failed build counts as
//! failed everywhere and can be retried, and a registry that goes away takes
//! only its own stations off the queue. Synthetic velocity grids and a small
//! domain keep every build well under a second.

mod common;

use std::path::PathBuf;
use std::sync::{Arc, Barrier};
use std::thread;
use std::time::Duration;

use common::assets;
use qn_core::Station;
use qn_core::traveltime::{Receiver, Source, TravelTimeModel};
use qn_pipeline::models::{ModelChoice, ModelRegistry, TableService};
use qn_velocity::tt3d::{build_station, save_station_tables};
use qn_velocity::{BuildParams, BundledModel, Domain, Station3D, TableCache, VelocityGrid};

/// The travel-time catalogue's model `id`.
fn bundled(id: &str) -> BundledModel {
    BundledModel::get(id).expect("in the travel-time catalogue")
}

const WAIT: Duration = Duration::from_secs(120);

/// A scratch directory under the system temp dir, removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "qnp-tables-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&p).unwrap();
        Self(p)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn params() -> BuildParams {
    BuildParams {
        domain: Domain {
            lat_min: 23.5,
            lat_max: 24.0,
            lon_min: 120.8,
            lon_max: 121.2,
            max_depth: 40.0,
            margin: 10.0,
        },
        march_h: 2.0,
    }
}

/// A grid of one velocity everywhere around the domain.
fn uniform(name: &str, vp: f32, vs: f32) -> Arc<VelocityGrid> {
    Arc::new(
        VelocityGrid::new(
            name,
            vec![120.0, 122.0],
            vec![23.0, 24.5],
            vec![-5.0, 50.0],
            vec![vp; 8],
            vec![vs; 8],
        )
        .unwrap(),
    )
}

/// Builds succeed: a plain crust.
fn crust() -> Arc<VelocityGrid> {
    uniform("crust", 6.0, 3.5)
}

/// Builds fail: travel times through this grid overflow the stored range.
fn slow() -> Arc<VelocityGrid> {
    uniform("slow", 0.2, 0.1)
}

fn service(grid: Arc<VelocityGrid>, dir: &TempDir) -> TableService {
    TableService::with_cache(TableCache::new(&dir.0, grid, params()), 1).unwrap()
}

fn registry(service: &TableService) -> ModelRegistry {
    ModelRegistry::with_tables(assets().join("traveltime"), service.clone())
}

fn station(sta: &str, lat: f64, lon: f64) -> Station {
    Station::new("TW", sta, lat, lon, 100.0)
}

fn s3(st: &Station) -> Station3D {
    Station3D::new(st.id.to_string(), st.lat, st.lon, st.elev_km())
}

#[test]
fn registries_sharing_a_service_build_a_station_once() {
    let dir = TempDir::new("once");
    let service = service(crust(), &dir);
    assert_eq!(service.dir(), dir.0.as_path());
    assert_eq!(service.params(), &params());
    assert!(format!("{service:?}").starts_with("TableService"));
    let (a, b) = (registry(&service), registry(&service));
    let aaa = station("AAA", 23.75, 121.0);
    let far = station("FAR", 40.0, 140.0);

    // Each registry counts the stations it newly asked for; the second asks
    // while the first's build is queued or running and waits on it.
    assert_eq!(a.request_tables(&[aaa.clone(), far.clone()]), 1);
    assert_eq!(b.request_tables(std::slice::from_ref(&aaa)), 1);
    assert_eq!(
        a.request_tables(std::slice::from_ref(&aaa)),
        0,
        "asked already"
    );
    assert!(a.wait_for_tables(WAIT) && b.wait_for_tables(WAIT));
    assert_eq!(service.builds(), 1, "one build for both registries");

    // Each registry reports its own stations' progress.
    let pa = a.table_progress();
    assert_eq!(
        (pa.requested, pa.ready, pa.pending, pa.failed, pa.outside),
        (1, 1, 0, 0, 1),
        "{pa:?}"
    );
    let pb = b.table_progress();
    assert_eq!(
        (pb.requested, pb.ready, pb.pending, pb.failed, pb.outside),
        (1, 1, 0, 0, 0),
        "{pb:?}"
    );

    // Both see the very same tables, and locate through them alike.
    let code = aaa.id.to_string();
    let (ta, tb) = (a.tables_snapshot(), b.tables_snapshot());
    assert!(Arc::ptr_eq(
        ta.get(&code).expect("A's tables"),
        tb.get(&code).expect("B's tables")
    ));
    assert!(Arc::ptr_eq(
        service.snapshot().get(&code).unwrap(),
        ta.get(&code).unwrap()
    ));
    let choice = ModelChoice::new(bundled("tw_ps_h14"));
    let src = Source {
        lat: 23.8,
        lon: 121.05,
        depth_km: 10.0,
    };
    let rcv = Receiver {
        id: code.clone(),
        lat: aaa.lat,
        lon: aaa.lon,
        elev_km: aaa.elev_km(),
    };
    let (ma, mb) = (a.resolve(&choice).unwrap(), b.resolve(&choice).unwrap());
    assert_eq!((ma.tables_ready(), mb.tables_ready()), (1, 1));
    let t = ma.travel_time(qn_core::Phase::P, &src, &rcv).unwrap();
    assert_eq!(Some(t), mb.travel_time(qn_core::Phase::P, &src, &rcv));

    // A registry asking later gets the built tables at once.
    let c = registry(&service);
    assert_eq!(c.request_tables(std::slice::from_ref(&aaa)), 1);
    let pc = c.table_progress();
    assert_eq!((pc.ready, pc.pending), (1, 0), "{pc:?}");
    assert!(c.wait_for_tables(WAIT));
    assert_eq!(service.builds(), 1);
    assert!(dir.0.join("TW.AAA.tt3d").is_file(), "kept on disk once");

    // Clones are the same service; another service is not.
    assert_eq!(service, service.clone());
    let other_dir = TempDir::new("other");
    assert_ne!(service, self::service(crust(), &other_dir));
}

#[test]
fn concurrent_requests_build_each_station_once() {
    let dir = TempDir::new("threads");
    let service = service(crust(), &dir);
    let stations = vec![station("AAA", 23.75, 121.0), station("BBB", 23.6, 120.9)];
    let shared = Arc::new(registry(&service));
    let threads = 8;
    let gate = Arc::new(Barrier::new(threads));
    let handles: Vec<_> = (0..threads)
        .map(|i| {
            let gate = Arc::clone(&gate);
            let stations = stations.clone();
            let service = service.clone();
            let shared = Arc::clone(&shared);
            thread::spawn(move || {
                // Half the threads have registries of their own, half share
                // one registry.
                let own = (i % 2 == 0).then(|| registry(&service));
                let reg = own.as_ref().unwrap_or(&shared);
                gate.wait();
                reg.request_tables(&stations);
                assert!(reg.wait_for_tables(WAIT));
                let p = reg.table_progress();
                assert_eq!((p.requested, p.ready, p.failed), (2, 2, 0), "{p:?}");
                let snap = reg.tables_snapshot();
                stations
                    .iter()
                    .map(|st| Arc::clone(snap.get(&st.id.to_string()).unwrap()))
                    .collect::<Vec<_>>()
            })
        })
        .collect();
    let seen: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    assert_eq!(service.builds(), 2, "one build per station");
    for tables in &seen[1..] {
        for (got, first) in tables.iter().zip(&seen[0]) {
            assert!(Arc::ptr_eq(got, first), "every thread has the same tables");
        }
    }
}

#[test]
fn a_failed_build_reaches_every_registry_and_can_be_retried() {
    let dir = TempDir::new("fail");
    let service = service(slow(), &dir);
    let (a, b) = (registry(&service), registry(&service));
    let st = station("SLW", 23.7, 121.0);
    let one = std::slice::from_ref(&st);
    assert_eq!(a.request_tables(one), 1);
    assert_eq!(b.request_tables(one), 1);
    assert!(a.wait_for_tables(WAIT) && b.wait_for_tables(WAIT));
    assert_eq!(service.builds(), 1);
    let failed = |reg: &ModelRegistry| {
        let p = reg.table_progress();
        assert_eq!((p.requested, p.pending), (1, 0), "{p:?}");
        (p.ready, p.failed)
    };
    assert_eq!(failed(&a), (0, 1), "the first asker sees the failure");
    assert_eq!(failed(&b), (0, 1), "so does the one that waited on it");

    // A registry asking later is told at once, and nothing is rebuilt; nor
    // does asking again retry.
    let c = registry(&service);
    assert_eq!(c.request_tables(one), 1);
    assert_eq!(failed(&c), (0, 1));
    assert_eq!(b.request_tables(one), 0);
    assert!(c.wait_for_tables(WAIT));
    assert_eq!(service.builds(), 1, "a failure is not retried by a request");

    // A retry builds again, and fails again everywhere.
    assert_eq!(a.retry_tables(one), 1);
    assert!(a.wait_for_tables(WAIT));
    assert_eq!(service.builds(), 2, "the retry built it again");
    for reg in [&a, &b, &c] {
        assert_eq!(failed(reg), (0, 1));
    }

    // With good tables on disk for the station, a retry loads them and
    // every registry has them.
    let good = build_station(&crust(), &s3(&st), &params()).unwrap();
    save_station_tables(&dir.0.join("TW.SLW.tt3d"), "slow", &params(), &good).unwrap();
    assert_eq!(b.retry_tables(one), 1);
    assert!(b.wait_for_tables(WAIT));
    for reg in [&a, &b, &c] {
        assert_eq!(failed(reg), (1, 0));
    }
    assert_eq!(service.builds(), 2, "loaded, not built");
    assert_eq!(a.retry_tables(one), 0, "nothing failed: nothing to retry");
}

#[test]
fn a_dropped_registry_takes_only_its_own_stations_off_the_queue() {
    let dir = TempDir::new("drop");
    let service = service(crust(), &dir);
    // Stop the builder so the queue stays as asked.
    let watcher = registry(&service);
    watcher.shutdown();
    let (aaa, bbb) = (station("AAA", 23.75, 121.0), station("BBB", 23.6, 120.9));
    let a = registry(&service);
    let b = registry(&service);
    assert_eq!(a.request_tables(std::slice::from_ref(&aaa)), 1);
    assert_eq!(b.request_tables(&[aaa.clone(), bbb.clone()]), 2);
    assert_eq!(b.table_progress().pending, 2);
    assert!(!watcher.wait_for_tables(Duration::from_millis(1)));

    // AAA is still wanted by B.
    drop(a);
    assert_eq!(b.table_progress().pending, 2);
    assert!(!watcher.wait_for_tables(Duration::from_millis(1)));

    // Nobody wants either any more.
    drop(b);
    assert!(
        watcher.wait_for_tables(Duration::from_millis(1)),
        "queue empty"
    );
    assert_eq!(service.builds(), 0);
}
