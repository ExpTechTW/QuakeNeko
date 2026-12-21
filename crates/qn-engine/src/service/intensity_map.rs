//! The intensity map's requests on the engine thread (`crate::intensity_map`):
//! planned and cut from the store here, read on the runner's worker.

use crossbeam_channel::Sender;
use qn_core::Epoch;

use crate::intensity_map::{IntensityMapView, IntensityReply, plan_intensity};

use super::Actor;

impl Actor {
    /// Answers `reply` with every station's intensity over `[t0, t1]`: from
    /// the cache when nothing changed, else from a worker, which reports its
    /// progress as [`super::EngineEvent::IntensityProgress`].
    pub(super) fn intensity_map(
        &mut self,
        t0: Epoch,
        t1: Epoch,
        reply: Sender<Result<IntensityMapView, String>>,
    ) {
        let plan = match plan_intensity(
            &self.store,
            &self.stations,
            t0,
            t1,
            self.intensity.responses_revision(),
        ) {
            Ok(plan) => plan,
            Err(err) => {
                let _ = reply.send(Err(err));
                return;
            }
        };
        let to = IntensityReply {
            events: self.events.clone(),
            reply,
        };
        let store = &self.store;
        let stations = &self.stations;
        self.intensity.request(
            plan.key,
            (plan.t0, plan.t1),
            || (plan.inputs(store, stations), plan.stations_of(stations)),
            to,
        );
    }
}

#[cfg(test)]
mod tests {
    use std::f64::consts::PI;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::time::Duration;

    use crossbeam_channel::{Receiver, bounded, unbounded};
    use qn_core::Nslc;

    use super::*;
    use crate::intensity_map::{IntensityRunner, IntensityStatus, SUPERSEDED, WINDOW_TOO_LONG};
    use crate::service::{EngineConfig, EngineEvent, ManualClock};

    const NOW: Epoch = 1_800_000_000.0;
    const WAIT: Duration = Duration::from_secs(30);

    fn actor() -> (Actor, Receiver<EngineEvent>) {
        let (events, rx) = unbounded();
        let (jobs, _jobs_rx) = unbounded();
        let (analysis_tx, _) = unbounded();
        let analysis = std::thread::spawn(|| {});
        let mut actor = Actor::new(
            EngineConfig::default(),
            Arc::new(ManualClock::new(NOW)),
            events,
            jobs,
            Vec::new(),
            analysis_tx,
            analysis,
        );
        // The response stores the process installs are shared with the
        // tests running beside this one, which write them: a revision
        // that never moves keeps the readings' cache keys this test's own.
        actor.intensity = IntensityRunner::default().with_revision(|| 0);
        (actor, rx)
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("qn-intensity-map-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    /// A JMA strong-motion CSV (pre-calibrated gal) of `site`: 60 s at
    /// 100 Hz from `start` (JST), a 1 Hz sine of `amp` gal on NS.
    fn write_jma(dir: &Path, site: &str, lat: f64, lon: f64, start: &str, amp: f64) {
        let mut doc = format!(
            "SITE CODE= {site}\n LAT.=   {lat:.4}\n LON.=  {lon:.4}\n \
             SAMPLING RATE= 100Hz\n UNIT  = gal(cm/s/s)\nINITIAL TIME = {start}\nNS,EW,UD\n"
        );
        for i in 0..6000 {
            let ns = amp * (2.0 * PI * f64::from(i) / 100.0).sin();
            doc.push_str(&format!("{ns:.5},0.0,0.0\n"));
        }
        std::fs::write(dir.join(format!("{site}.csv")), doc).expect("write csv");
    }

    fn ask(actor: &mut Actor, t0: Epoch, t1: Epoch) -> Result<IntensityMapView, String> {
        let (reply, answer) = bounded(1);
        actor.intensity_map(t0, t1, reply);
        answer.recv_timeout(WAIT).expect("an answer")
    }

    /// Two imported records with known PGA read their CWA and JMA classes;
    /// a third, recorded an hour later, has no data in the window and is not
    /// listed. Asking again answers from the cache; another window reads again.
    #[test]
    fn imported_records_read_per_station_and_repeat_from_the_cache() {
        let dir = temp_dir("classes");
        write_jma(&dir, "STRONG", 35.0, 139.0, "2026 12 18 12 00 00", 40.0);
        write_jma(&dir, "WEAK", 35.5, 139.5, "2026 12 18 12 00 00", 1.5);
        write_jma(&dir, "LATE", 36.0, 140.0, "2026 12 18 13 00 00", 40.0);
        let (mut actor, events) = actor();
        actor.load_mseed(vec![dir.clone()], false);
        let (t0, t1) = actor
            .store
            .buffer_span(&Nslc::new("JP", "STRONG", "", "HNZ"))
            .expect("STRONG is held");

        let view = ask(&mut actor, t0, t1).expect("a map");
        let codes: Vec<&str> = view.stations.iter().map(|s| s.station.as_str()).collect();
        assert_eq!(codes, ["JP.STRONG", "JP.WEAK"], "LATE has no data here");
        assert_eq!((view.total, view.measured, view.cached), (2, 2, false));
        let strong = &view.stations[0];
        assert_eq!(strong.status, IntensityStatus::Ok);
        assert_eq!((strong.lat, strong.lon), (35.0, 139.0));
        assert_eq!(strong.instrument, "JP.STRONG..HN");
        let scales = strong.scales.as_ref().expect("STRONG is read");
        assert_eq!(
            (
                scales.cwa.class.as_str(),
                scales.cwa_old.class.as_str(),
                scales.jma.class.as_str()
            ),
            ("4", "4", "4")
        );
        let weak = view.stations[1].scales.as_ref().expect("WEAK is read");
        assert_eq!(
            (
                weak.cwa.class.as_str(),
                weak.cwa_old.class.as_str(),
                weak.jma.class.as_str()
            ),
            ("1", "1", "1")
        );
        let last = events
            .try_iter()
            .filter_map(|event| match event {
                EngineEvent::IntensityProgress { id, done, total } => Some((id, done, total)),
                _ => None,
            })
            .last();
        assert_eq!(
            last,
            Some((view.id, 2, 2)),
            "progress counts the stations read"
        );

        let again = ask(&mut actor, t0, t1).expect("a map");
        assert!(again.cached);
        assert_eq!(again.stations, view.stations);
        assert!(
            events
                .try_iter()
                .all(|event| !matches!(event, EngineEvent::IntensityProgress { .. })),
            "a cache hit reads nothing"
        );

        let later = ask(&mut actor, t0 + 3600.0, t1 + 3600.0).expect("a map");
        assert!(!later.cached);
        let codes: Vec<&str> = later.stations.iter().map(|s| s.station.as_str()).collect();
        assert_eq!(codes, ["JP.LATE"]);

        assert_eq!(
            ask(&mut actor, t0, t0 + 3600.0),
            Err(WINDOW_TOO_LONG.to_string())
        );
        actor.intensity.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The engine answers an older request still reading with "superseded".
    #[test]
    fn a_newer_request_supersedes_an_older_one() {
        let dir = temp_dir("supersede");
        for k in 0..6 {
            write_jma(
                &dir,
                &format!("S{k}"),
                35.0,
                139.0 + f64::from(k) * 0.1,
                "2026 12 18 12 00 00",
                10.0,
            );
        }
        let (mut actor, _events) = actor();
        actor.load_mseed(vec![dir.clone()], false);
        let (t0, t1) = actor
            .store
            .buffer_span(&Nslc::new("JP", "S0", "", "HNZ"))
            .expect("S0 is held");
        let (old_reply, old_answer) = bounded(1);
        actor.intensity_map(t0, t1, old_reply);
        let fresh = ask(&mut actor, t0 + 1.0, t1);
        let old = old_answer.recv_timeout(WAIT).expect("an answer");
        assert!(fresh.is_ok(), "{fresh:?}");
        // The old one either finished before the new one came, or says so;
        // it never answers after being replaced with its own result.
        match old {
            Ok(view) => assert_eq!(view.t0, t0),
            Err(err) => assert_eq!(err, SUPERSEDED),
        }
        actor.intensity.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
