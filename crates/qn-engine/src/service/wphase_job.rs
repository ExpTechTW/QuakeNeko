//! A review desk's W-phase Mww: part of its magnitude job
//! ([`super::magnitude_due`]), never a job of its own, so it locks nothing
//! and follows the run's snapshot rules.
//!
//! - **Data.** Each scope vertical 5°–90° from the epicentre reads from
//!   300 s before its P to 15 s/° × Δ + 60 s after it
//!   ([`qn_magnitude::wphase::required_span`]). Its record is fetched with
//!   the teleseismic scales' ([`Actor::spans_for`],
//!   [`qn_magnitude::fetch_span`]), from 60 s earlier still so that a P
//!   moved earlier by a relocation or a pick edit keeps it, and the desk
//!   fetches it like any span the magnitudes need ([`super::desk_spans`]).
//! - **Green's functions.** IRIS Syngine (`prem_a_10s`), those of many
//!   stations in a request and three requests at a time, each key once
//!   ([`GreensCache::get_or_fetch`]), kept under the app data directory in
//!   `wphase-gf/`; the progress counts the stations at the hypocentre's
//!   depth (`greens`, done / total), then those of the centroid-depth
//!   search (`centroid`: a depth grid round the hypocentre's,
//!   [`qn_magnitude::wphase::depth_grid`]; the solution's depth is the
//!   centroid's, never fed back to the location).
//!   Unavailable (offline, the service down): Mww's diagnostic says so
//!   (`greens_failed`) and the other magnitudes stand.
//! - **A fresh event.** The farther stations' W windows end up to 25
//!   minutes after the origin. Until they are recorded the stations within
//!   [`qn_pipeline::wphase::STAGED_MAX_DEG`] give Mww
//!   ([`qn_pipeline::wphase::measure_wphase`]), and the magnitudes are
//!   measured once more when the full set's records exist
//!   ([`Actor::note_wphase_rerun`]): at that time, by the data clock, not on
//!   a timer. Switching events drops it; a run due then never schedules
//!   another for the same time or an earlier one.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use qn_core::{Epoch, Hypocenter, MagType, StationId, Trace};
use qn_magnitude::wphase::{
    GfKey, GreensAnswer, GreensCache, GreensProvider, PROBE_TENSOR, WGreens, WphaseConfig,
};
use qn_net::{EARTHSCOPE_FDSN, FdsnError, SyngineClient, SyntheticRequest};

use super::Actor;
use super::analysis::teleseismic_vertical;
use super::stations_meta::{located_stations, station_codes};

/// How long to wait before Syngine is asked again after it was busy.
const BUSY_WAIT: Duration = Duration::from_secs(1);

/// The cache directory under the app data directory.
pub(super) const GF_DIR: &str = "wphase-gf";

/// What a magnitude job needs to invert the W phase.
pub(super) struct WphaseSetup {
    /// The FDSN base URL of the Syngine service.
    pub(super) syngine: String,
    pub(super) cfg: WphaseConfig,
    /// Where the Green's functions are kept; `None` keeps none.
    pub(super) cache: Option<PathBuf>,
    /// The data clock when the job started: which W windows exist.
    pub(super) now: Epoch,
}

/// The Green's functions from the cache, else from Syngine (and kept).
/// Once Syngine cannot be reached, the rest fail at once with the same
/// error instead of each waiting for its own timeout; a cancelled job's
/// fail at once too.
pub(super) struct SyngineGreens {
    cache: Option<GreensCache>,
    client: SyngineClient,
    length_s: f64,
    cancel: Arc<AtomicBool>,
    unreachable: std::sync::Mutex<Option<String>>,
}

impl SyngineGreens {
    pub(super) fn new(setup: &WphaseSetup, cancel: Arc<AtomicBool>) -> Self {
        Self {
            cache: setup.cache.as_ref().map(GreensCache::new),
            client: SyngineClient::new(&setup.syngine),
            length_s: setup.cfg.gf_length_s,
            cancel,
            unreachable: std::sync::Mutex::new(None),
        }
    }

    /// Those of `keys` from Syngine, in one request.
    fn fetch(&self, keys: &[GfKey]) -> Vec<GreensAnswer> {
        let Some(first) = keys.first() else {
            return Vec::new();
        };
        let request = SyntheticRequest {
            model: first.model.clone(),
            source_lat: 90.0,
            source_lon: 0.0,
            depth_m: first.depth_m,
            receivers: keys.iter().flat_map(GfKey::probes).collect(),
            moment_tensor: PROBE_TENSOR,
            components: if first.vertical_only { "Z" } else { "ZRT" }.into(),
            dt_s: first.dt_s(),
            length_s: self.length_s,
        };
        let traces = match self.ask(&request) {
            Ok(traces) => traces,
            Err(e) => return vec![Err(e); keys.len()],
        };
        let (at, _) = traces.as_chunks::<3>();
        keys.iter()
            .zip(at)
            .map(|(key, at)| {
                WGreens::from_probes(key.clone(), at.each_ref().map(Vec::as_slice))
                    .map_err(|e| e.to_string())
            })
            .collect()
    }

    /// Asks once more where Syngine was busy: a request holds many stations.
    fn ask(&self, request: &SyntheticRequest) -> Result<Vec<Vec<Trace>>, String> {
        let mut answer = self.client.synthetic(request);
        if matches!(&answer, Err(FdsnError::Http { status, .. }) if *status == 429 || *status >= 500)
        {
            std::thread::sleep(BUSY_WAIT);
            answer = self.client.synthetic(request);
        }
        answer.map_err(|e| {
            let text = e.to_string();
            if matches!(e, FdsnError::Transport(_))
                && let Ok(mut gate) = self.unreachable.lock()
            {
                gate.get_or_insert_with(|| text.clone());
            }
            text
        })
    }
}

impl GreensProvider for SyngineGreens {
    fn greens(&self, key: &GfKey) -> GreensAnswer {
        self.greens_batch(std::slice::from_ref(key))
            .pop()
            .unwrap_or_else(|| Err("no answer".into()))
    }

    /// Kept, else fetched once however many ask for a key at the same time
    /// ([`GreensCache::get_or_fetch`]) and kept.
    fn greens_batch(&self, keys: &[GfKey]) -> Vec<GreensAnswer> {
        if self.cancel.load(Ordering::SeqCst) {
            return vec![Err("cancelled".into()); keys.len()];
        }
        let fetch = |keys: &[GfKey]| {
            if let Some(e) = self.unreachable.lock().ok().and_then(|g| g.clone()) {
                return vec![Err(e); keys.len()];
            }
            self.fetch(keys)
        };
        match &self.cache {
            Some(cache) => cache.get_or_fetch(keys, &fetch),
            None => fetch(keys),
        }
    }
}

impl Actor {
    /// The W-phase part of a magnitude job: a review desk's only (an
    /// offline engine; the live monitor measures its own magnitudes).
    pub(super) fn wphase_setup(&self) -> Option<WphaseSetup> {
        if !self.cfg.offline {
            return None;
        }
        Some(WphaseSetup {
            syngine: self
                .cfg
                .syngine_url
                .clone()
                .unwrap_or_else(|| EARTHSCOPE_FDSN.to_string()),
            cfg: self.cfg.wphase.clone(),
            cache: self.cfg.data_dir.as_ref().map(|d| d.join(GF_DIR)),
            now: self.effective_now(),
        })
    }

    /// The W-phase distance of a station at `lat`, `lon` (P at `tp`) when
    /// the W phase measures it: a review desk, a P time, and the station in
    /// the W distance range. What [`qn_magnitude::fetch_span`] plans the W
    /// phase's record with.
    pub(super) fn wphase_delta(
        &self,
        hypo: &Hypocenter,
        lat: f64,
        lon: f64,
        tp: Option<Epoch>,
    ) -> Option<f64> {
        if !self.cfg.offline || tp.is_none() {
            return None;
        }
        w_distance(&self.cfg.wphase, hypo, lat, lon)
    }

    /// Whether the current event lacks the Mww a magnitude job would
    /// measure: a review desk, an origin, neither Mww nor its diagnostic,
    /// and as many scope stations with a vertical seismometer and
    /// coordinates in the W distance range as the inversion needs. A
    /// location's or auto-pick's own magnitudes have no Mww; the magnitude
    /// job then measures them again.
    pub(super) fn wphase_owed(&self) -> bool {
        if !self.cfg.offline {
            return false;
        }
        let event = self.session.workspace().current();
        let Some(origin) = event.origin.as_ref() else {
            return false;
        };
        if event.magnitudes.iter().any(|m| m.mag_type == MagType::Mww)
            || event
                .magnitude_diagnostics
                .iter()
                .any(|d| d.mag_type == "Mww")
        {
            return false;
        }
        let hypo = origin.hypo;
        let cfg = &self.cfg.wphase;
        let located = located_stations(&self.stations);
        let in_range: BTreeSet<&StationId> = self
            .session
            .channels()
            .iter()
            .filter(|nslc| teleseismic_vertical(nslc))
            .filter_map(|nslc| located.get(&station_codes(nslc)))
            .filter(|s| w_distance(cfg, &hypo, s.lat, s.lon).is_some())
            .map(|s| &s.id)
            .collect();
        in_range.len() >= cfg.min_stations.max(1)
    }

    /// A magnitude result for event `target` said when records that would
    /// change its Mww exist (`at`, data clock), or that none will (`None`).
    /// The magnitudes are measured again then, once: not for a time a
    /// rerun of the same event already reached.
    pub(super) fn note_wphase_rerun(&mut self, target: &str, at: Option<Epoch>) {
        let due = &mut self.magnitude_due;
        due.wphase_rerun = match at {
            Some(at)
                if due
                    .wphase_rerun_done
                    .as_ref()
                    .is_none_or(|(id, done)| id != target || at > *done) =>
            {
                Some((target.to_string(), at))
            }
            _ => None,
        };
    }

    /// The rerun's time has come for the current event: the magnitudes are
    /// due. Another event current: it is dropped.
    pub(super) fn take_due_wphase_rerun(&mut self) {
        let Some((id, at)) = self.magnitude_due.wphase_rerun.clone() else {
            return;
        };
        if id != self.session.current_id() {
            self.magnitude_due.wphase_rerun = None;
            return;
        }
        if self.effective_now() < at {
            return;
        }
        self.magnitude_due.wphase_rerun = None;
        self.magnitude_due.wphase_rerun_done = Some((id, at));
        if self.session.workspace().current().origin.is_some() {
            self.magnitude_due.since.get_or_insert_with(Instant::now);
        }
    }

    /// When the pending rerun is due, for the main loop to wake.
    pub(super) fn wphase_rerun_wake(&self) -> Option<Instant> {
        let (_, at) = self.magnitude_due.wphase_rerun.as_ref()?;
        let wait = (*at - self.effective_now()).max(0.0);
        Some(Instant::now() + Duration::from_secs_f64(wait.min(86_400.0)))
    }

    /// The pending rerun's time, for tests.
    #[cfg(test)]
    pub(super) fn wphase_rerun_at(&self) -> Option<Epoch> {
        self.magnitude_due.wphase_rerun.as_ref().map(|(_, at)| *at)
    }
}

/// The W-phase distance of a station at `lat`, `lon`, when in the range
/// `cfg` inverts.
fn w_distance(cfg: &WphaseConfig, hypo: &Hypocenter, lat: f64, lon: f64) -> Option<f64> {
    let (_, delta, _, _) = cfg.greens_key(hypo, lat, lon);
    (delta >= cfg.distance_deg.0 && delta <= cfg.distance_deg.1).then_some(delta)
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::Mutex;

    use crossbeam_channel::{Receiver, unbounded};
    use qn_core::{ChannelInfo, Nslc, Origin, ResponseUnits, Station};
    use qn_magnitude::wphase::testkit::{broadband_paz, ring_point, vertical_counts};
    use qn_magnitude::wphase::{geocentric_geometry, geocentric_lat};

    use super::*;
    use crate::event::{EditResult, Scope};
    use crate::service::analysis::AnalysisJob;
    use crate::service::global_stations::tests::{Listing, Record, service_with, work};
    use crate::service::jobs::Job;
    use crate::service::{EngineConfig, EngineEvent, ManualClock, Msg};

    /// The origin time; the source is on the equator at longitude 0, 30 km
    /// deep.
    const T0: Epoch = 1_800_000_000.0;
    /// Every record starts this long before the origin.
    const LEAD: f64 = 100.0;
    /// The records are this long, s, at 1 Hz.
    const LEN: usize = 2_400;

    fn hypo() -> Hypocenter {
        Hypocenter {
            time: T0,
            lat: 0.0,
            lon: 0.0,
            depth_km: 30.0,
        }
    }

    /// Syngine's Green's functions at 45°, 30 km, every 2 s
    /// (`qn-magnitude/tests/fixtures/wphase/README.md`).
    fn fixture() -> WGreens {
        WGreens::from_bytes(include_bytes!(
            "../../../qn-magnitude/tests/fixtures/wphase/gf_prem_a_10s_d30000_x4500_t2000.qngf"
        ))
        .unwrap()
    }

    /// The distances of the receivers of a request, 0.01°, each three times.
    fn distances(body: &str) -> Vec<i64> {
        let receivers = body.lines().filter(|l| l.contains("STACODE="));
        let latitude = |l: &str| l.split_whitespace().next()?.parse().ok();
        receivers
            .filter_map(latitude)
            .map(|lat| ((90.0 - geocentric_lat(lat)) * 100.0).round() as i64)
            .collect()
    }

    /// What Syngine sends for the request `body`: the vertical synthetic of
    /// [`PROBE_TENSOR`] at the north pole at each receiver, made from the
    /// fixture; `None` unless all are at 45°.
    fn synthetics(body: &str) -> Option<Vec<u8>> {
        let gf = fixture();
        let tensor = "sourcemomenttensor=1e0,-1e0,0e0,1e0,0e0,0e0";
        assert!(body.contains("sourcelatitude=90.") && body.contains(tensor));
        assert!(body.contains("components=Z\n"), "upright sensors only");
        let receivers = body.lines().filter(|l| l.contains("STACODE="));
        let traces = receivers.map(|line| {
            let mut words = line.split_whitespace();
            let mut degrees = || words.next().unwrap().parse::<f64>().unwrap();
            let (lat, lon) = (degrees(), degrees());
            let name = words.next().unwrap().strip_prefix("STACODE=").unwrap();
            if (geocentric_lat(lat) - 45.0).abs() > 1e-8 {
                return None;
            }
            let [z, ..] = gf.synthetic(PROBE_TENSOR, 180.0 - lon, 0.0);
            let id = Nslc::new("XX", name, "SE", "LXZ");
            let data = z.iter().map(|v| *v as f32).collect();
            Some(Trace::new(id, 0.0, 1.0 / gf.key.dt_s(), data))
        });
        let traces = traces.collect::<Option<Vec<_>>>()?;
        qn_mseed::write_traces(&traces, qn_mseed::Encoding::Float32, 512).ok()
    }

    /// A loopback Syngine serving the fixture for 45° at any depth (the
    /// centroid-depth search then finds every depth alike and keeps the
    /// hypocentre's), 404 otherwise. Returns its base URL and the requests
    /// it got.
    fn syngine() -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&asked);
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut raw = Vec::new();
                let mut buf = [0u8; 4096];
                // The head, then as many bytes as it says.
                let whole = |raw: &[u8]| {
                    let text = String::from_utf8_lossy(raw).to_lowercase();
                    text.split_once("\r\n\r\n").is_some_and(|(head, body)| {
                        let length = head.split_once("content-length:").map(|(_, l)| l.trim());
                        let length = length.and_then(|l| l.lines().next()?.trim().parse().ok());
                        body.len() >= length.unwrap_or(0)
                    })
                };
                while !whole(&raw) {
                    match stream.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(k) => raw.extend_from_slice(&buf[..k]),
                    }
                }
                let text = String::from_utf8_lossy(&raw).into_owned();
                let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
                assert!(head.starts_with(&format!("POST {} ", qn_net::syngine::SYNGINE_PATH)));
                log.lock().unwrap().push(body.to_string());
                let (status, payload) = match synthetics(body) {
                    Some(traces) => (200, traces),
                    None => (404, b"no such model or distance".to_vec()),
                };
                let reply = format!(
                    "HTTP/1.1 {status} Reply\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    payload.len()
                );
                let _ = stream.write_all(reply.as_bytes());
                let _ = stream.write_all(&payload);
            }
        });
        (format!("http://{addr}"), asked)
    }

    /// A station `deg` from the source at azimuth `az` with a broadband
    /// LHZ (1 Hz) and its record from `LEAD` s before the origin: the W
    /// phase of a thrust of Mw 7.27 at 45° (the fixture holds no other
    /// distance), silence elsewhere.
    fn station(name: &str, deg: f64, az: f64) -> (Station, Vec<f32>) {
        let paz = broadband_paz();
        let (lat, lon) = ring_point(deg, az);
        let mut st = Station::new("XX", name, lat, lon, 0.0);
        st.channels.push(ChannelInfo {
            loc: "00".into(),
            cha: "LHZ".into(),
            rate: 1.0,
            azimuth: 0.0,
            dip: -90.0,
            sensitivity: Some(paz.sensitivity),
            units: ResponseUnits::Velocity,
            paz: Some(paz.clone()),
            ..Default::default()
        });
        let mut data = vec![0.0f32; LEN];
        if (deg - 45.0).abs() < 1e-9 {
            let plane = qn_core::FocalPlane {
                strike: 30.0,
                dip: 40.0,
                rake: 95.0,
            };
            let mt = qn_magnitude::wphase::ned_to_rtp(qn_magnitude::double_couple(plane, 1e20));
            let (_, a, back_az) = geocentric_geometry(0.0, 0.0, lat, lon);
            let x = vertical_counts(&fixture(), mt, 12.0, a, back_az, 1.0, 1298.0, &paz, 1e-7);
            let lead = LEAD as usize;
            data[lead..lead + x.len()].copy_from_slice(&x);
        }
        (st, data)
    }

    fn lhz(name: &str) -> Nslc {
        Nslc::new("XX", name, "00", "LHZ")
    }

    /// `data` (from `LEAD` s before the origin, 1 Hz) over `[t0, t1]`, on
    /// whole seconds.
    fn slice(nslc: &Nslc, data: &[f32], t0: Epoch, t1: Epoch) -> Trace {
        let start = T0 - LEAD;
        let i0 = ((t0 - start).ceil().max(0.0) as usize).min(data.len());
        let i1 = (((t1 - start).floor() as usize) + 1).clamp(i0, data.len());
        Trace::new(nslc.clone(), start + i0 as f64, 1.0, data[i0..i1].to_vec())
    }

    struct Desk {
        actor: Actor,
        clock: Arc<ManualClock>,
        jobs: Receiver<Job>,
        analysis: Receiver<AnalysisJob>,
        _events: Receiver<EngineEvent>,
        dir: PathBuf,
    }

    impl Drop for Desk {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    /// A review desk at data-clock `now` with `stations` (name, distance,
    /// azimuth), each record held over `held`, the event located at the
    /// source in AK135 and the scope every LHZ; Syngine at `syngine`, the
    /// history service at `fdsn`; the Green's functions kept in a temporary
    /// app data directory.
    fn desk(
        now: Epoch,
        stations: &[(&str, f64, f64)],
        held: (Epoch, Epoch),
        syngine: &str,
        fdsn: Option<&str>,
    ) -> (Desk, Vec<(Nslc, Vec<f32>)>) {
        desk_of(now, stations, held, syngine, fdsn, |st| st)
    }

    /// [`desk`] with each station's metadata as `listing` gives it.
    fn desk_of(
        now: Epoch,
        stations: &[(&str, f64, f64)],
        held: (Epoch, Epoch),
        syngine: &str,
        fdsn: Option<&str>,
        listing: fn(Station) -> Station,
    ) -> (Desk, Vec<(Nslc, Vec<f32>)>) {
        static RUN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "qn-wphase-job-{}-{}",
            std::process::id(),
            RUN.fetch_add(1, Ordering::SeqCst)
        ));
        let (events, events_rx) = unbounded();
        let (jobs, jobs_rx) = unbounded();
        let (analysis_tx, analysis_rx) = unbounded();
        let clock = Arc::new(ManualClock::new(now));
        let mut actor = Actor::new(
            EngineConfig {
                offline: true,
                data_dir: Some(dir.clone()),
                syngine_url: Some(syngine.to_string()),
                wphase: WphaseConfig {
                    gf_dt_s: 2.0,
                    gf_length_s: 1300.0,
                    ..WphaseConfig::default()
                },
                magnitude_settle: Duration::ZERO,
                magnitude_relocate_settle: Duration::ZERO,
                ..EngineConfig::default()
            },
            Arc::clone(&clock) as Arc<dyn crate::service::EngineClock>,
            events,
            jobs,
            Vec::new(),
            analysis_tx,
            std::thread::spawn(|| {}),
        );
        actor.history_fdsn = fdsn.map(str::to_string);
        let mut metas = Vec::new();
        let mut records = Vec::new();
        let mut traces = Vec::new();
        for (name, deg, az) in stations {
            let (st, data) = station(name, *deg, *az);
            let nslc = lhz(name);
            traces.push(slice(&nslc, &data, held.0, held.1));
            records.push((nslc, data));
            metas.push(listing(st));
        }
        actor.take_fetched(traces, metas, held, false);
        actor.session.set_origin(
            Origin {
                hypo: hypo(),
                velocity_model: "AK135".into(),
                ..Origin::default()
            },
            Vec::new(),
            false,
        );
        actor.session.set_scope(Some(Scope {
            t0: T0 - 30.0,
            t1: T0 + 150.0,
            channels: records.iter().map(|(n, _)| n.clone()).collect(),
        }));
        actor.sync_scope();
        let desk = Desk {
            actor,
            clock,
            jobs: jobs_rx,
            analysis: analysis_rx,
            _events: events_rx,
            dir,
        };
        (desk, records)
    }

    /// The magnitude job the desk started, if any.
    fn started(desk: &Desk) -> Option<AnalysisJob> {
        desk.analysis
            .try_iter()
            .find(|job| matches!(job, AnalysisJob::Magnitudes(_)))
    }

    /// Runs `job` on the analysis worker and hands its messages to the
    /// actor; returns the progress it reported, `(stage, done, total)`.
    fn analyse(desk: &mut Desk, job: AnalysisJob) -> Vec<(String, u32, u32)> {
        let (job_tx, job_rx) = unbounded();
        let (out_tx, out_rx) = unbounded();
        job_tx.send(job).unwrap();
        drop(job_tx);
        crate::service::analysis::analysis_worker(job_rx, out_tx);
        let mut stages = Vec::new();
        for msg in out_rx.try_iter() {
            if let Msg::AnalysisProgress {
                stage, done, total, ..
            } = &msg
            {
                stages.push((stage.clone(), *done, *total));
            }
            desk.actor.on_msg(msg);
        }
        stages
    }

    /// The desk measures by itself (the origin is new) and runs the job.
    fn measure(desk: &mut Desk) -> Vec<(String, u32, u32)> {
        desk.actor.follow_magnitude_inputs();
        let job = started(desk).expect("a magnitude job");
        analyse(desk, job)
    }

    fn mww(desk: &Desk) -> Option<crate::event::MagnitudeView> {
        desk.actor
            .session
            .view()
            .magnitudes
            .into_iter()
            .find(|m| m.mag_type == "Mww")
    }

    fn mww_diagnostic(desk: &Desk) -> Option<MagnitudeDiagnostic> {
        desk.actor
            .session
            .view()
            .magnitude_diagnostics
            .into_iter()
            .find(|d| d.mag_type == "Mww")
    }

    use qn_magnitude::MagnitudeDiagnostic;

    const RING: [(&str, f64, f64); 8] = [
        ("R0", 45.0, 15.0),
        ("R1", 45.0, 60.0),
        ("R2", 45.0, 105.0),
        ("R3", 45.0, 150.0),
        ("R4", 45.0, 195.0),
        ("R5", 45.0, 240.0),
        ("R6", 45.0, 285.0),
        ("R7", 45.0, 330.0),
    ];

    /// An event whose records all exist: the magnitude job measures Mww
    /// from the eight stations, counting the Green's functions as they come
    /// from Syngine (kept in `wphase-gf/`), then those of the centroid-depth
    /// search, and Mww is the headline with its W-phase tensor shown, at
    /// the hypocentre's depth (every depth served alike). Each key is
    /// fetched once. Measured again, the Green's functions come from the
    /// cache. The run locks nothing.
    #[test]
    fn the_magnitude_job_measures_mww() {
        let (url, asked) = syngine();
        let held = (T0 - LEAD, T0 - LEAD + LEN as f64 - 1.0);
        let (mut desk, _) = desk(T0 + 86_400.0, &RING, held, &url, None);
        desk.actor.follow_magnitude_inputs();
        assert!(!desk.actor.session.is_busy(), "it locks nothing");
        let job = started(&desk).expect("a magnitude job");
        let stages = analyse(&mut desk, job);
        let greens: Vec<(u32, u32)> = stages
            .iter()
            .filter(|(s, _, _)| s == "greens")
            .map(|(_, d, t)| (*d, *t))
            .collect();
        assert_eq!(greens.first(), Some(&(0, 8)), "{stages:?}");
        assert_eq!(greens.last(), Some(&(8, 8)), "{stages:?}");
        // Seven more depths (12, 20, 40, …, 80 km) for the eight stations.
        let centroid: Vec<(u32, u32)> = stages
            .iter()
            .filter(|(s, _, _)| s == "centroid")
            .map(|(_, d, t)| (*d, *t))
            .collect();
        assert_eq!(centroid.first(), Some(&(0, 56)), "{stages:?}");
        assert_eq!(centroid.last(), Some(&(56, 56)), "{stages:?}");
        let m = mww(&desk).unwrap_or_else(|| {
            panic!("no Mww: {:?}", mww_diagnostic(&desk));
        });
        let value = m.value.expect("a value");
        assert!((value - 7.27).abs() < 0.05, "{value}");
        assert_eq!(m.n_used, 8);
        assert!(m.preferred, "Mww is the headline");
        let view = desk.actor.session.view();
        let w = view.wphase.expect("the W-phase tensor");
        assert_eq!(w.solution.n_sta, 8);
        assert_eq!(w.solution.mw, Some(value));
        assert!(w.misfit.is_some_and(|m| m < 0.3), "{:?}", w.misfit);
        assert_eq!(w.solution.depth_km, 30.0, "every depth fits alike");
        assert!(desk.actor.wphase_rerun_at().is_none());
        assert!(view.measuring.is_none());
        // The eight share one key per depth, fetched once.
        let fetched = asked.lock().unwrap().len();
        assert_eq!(fetched, 8, "{:?}", asked.lock().unwrap());
        let keys: std::collections::BTreeSet<String> =
            asked.lock().unwrap().iter().cloned().collect();
        assert_eq!(keys.len(), fetched, "each key is fetched exactly once");
        let kept = std::fs::read_dir(desk.dir.join(GF_DIR).join("prem_a_10s"))
            .unwrap()
            .count();
        assert_eq!(kept, 8);

        // Again: from the cache, the same result.
        desk.actor.compute_magnitudes();
        let job = started(&desk).expect("a magnitude job");
        analyse(&mut desk, job);
        assert_eq!(asked.lock().unwrap().len(), fetched);
        assert_eq!(mww(&desk).and_then(|m| m.value), Some(value));
    }

    /// Every magnitude, value, station count and diagnostic of a desk,
    /// and its W-phase tensor, to compare desks by.
    fn measured(desk: &Desk) -> String {
        let view = desk.actor.session.view();
        let mut out: Vec<String> = view
            .magnitudes
            .iter()
            .map(|m| format!("{} {:?} {} {}", m.mag_type, m.value, m.n_used, m.preferred))
            .collect();
        out.extend(
            view.magnitude_diagnostics
                .iter()
                .map(|d| format!("{} {} {:?}", d.mag_type, d.reason, d.detail)),
        );
        out.push(format!("{:?}", view.wphase.map(|w| w.solution)));
        out.join("\n")
    }

    /// Channels whose responses the store held already (an earlier desk
    /// fetched them) are not fetched again, and are listed with their
    /// sensitivity only. Their poles and zeros come from the store, so
    /// every scale reads the same as on the desk that fetched them: all
    /// the magnitudes, their counts and diagnostics, the W-phase tensor.
    /// With nothing stored, Mww's diagnostic says that the eight stations
    /// had no poles and zeros.
    #[test]
    fn a_stored_response_measures_as_a_fetched_one() {
        use crate::responses::{
            INSTALL_TEST_LOCK, ResponseOrigin, ResponseStore, install_responses,
        };
        let _guard = INSTALL_TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (url, _) = syngine();
        let held = (T0 - LEAD, T0 - LEAD + LEN as f64 - 1.0);
        let listed = |mut st: Station| {
            for ch in &mut st.channels {
                ch.paz = None;
            }
            st
        };
        install_responses(ResponseStore::open_in_memory().unwrap());
        let (mut bare, _) = desk_of(T0 + 86_400.0, &RING, held, &url, None, listed);
        measure(&mut bare);
        assert!(mww(&bare).is_none());
        let d = mww_diagnostic(&bare).expect("Mww's diagnostic");
        assert_eq!(d.reason, "no_response");
        assert_eq!(d.detail.as_deref(), Some("no_poles_zeros=8"));

        // The first desk fetched the responses: its stations hold them and
        // the store keeps them.
        let store = ResponseStore::open_in_memory().unwrap();
        install_responses(store.clone());
        let (mut first, records) = desk(T0 + 86_400.0, &RING, held, &url, None);
        let epochs = records
            .iter()
            .map(|(nslc, _)| {
                let mut epoch = qn_dsp::RespEpoch::from_paz(nslc, &broadband_paz(), "IU.xml");
                epoch.start = T0 - 365.0 * 86_400.0;
                epoch
            })
            .collect();
        store.insert_epochs(epochs, ResponseOrigin::Fdsn).unwrap();
        measure(&mut first);
        assert!(mww(&first).is_some_and(|m| m.n_used == 8));

        // The second has them from the store.
        let (mut second, _) = desk_of(T0 + 86_400.0, &RING, held, &url, None, listed);
        assert!(
            second
                .actor
                .stations
                .iter()
                .flat_map(|s| &s.channels)
                .all(|c| c.paz == Some(broadband_paz())),
            "the stations hold the stored poles and zeros"
        );
        measure(&mut second);
        assert_eq!(measured(&second), measured(&first));
        // Read with the sensitivity alone, the other scales differ too. (Not
        // Mwp: its P must show in the 1–5 Hz band, which these 1 Hz records
        // cannot hold.)
        let value = |desk: &Desk, scale: &str| {
            desk.actor
                .session
                .view()
                .magnitudes
                .into_iter()
                .find(|m| m.mag_type == scale)
                .and_then(|m| m.value)
        };
        for scale in ["Ms_20", "Ms_BB"] {
            let (with, without) = (value(&first, scale), value(&bare, scale));
            assert!(
                with.is_some() && without.is_some() && with != without,
                "{scale}"
            );
        }
        install_responses(ResponseStore::open_in_memory().unwrap());
    }

    /// The fetch's margin: records fetched for an origin up to a minute
    /// later than the one measured (a relocation or a pick edit moved it
    /// earlier) still start by P − 300 s, so Mww measures from all eight
    /// stations. Fetched from P − 300 s of the later origin, as before the
    /// margin, they start too late. A focus deeper than the surface waves'
    /// limit makes the W phase's lead the earliest need.
    #[test]
    fn a_p_moved_up_to_a_minute_earlier_keeps_mww() {
        let (url, _) = syngine();
        let end = T0 - LEAD + LEN as f64 - 1.0;
        let deep = |time: Epoch| Origin {
            hypo: Hypocenter {
                time,
                depth_km: 70.0,
                ..hypo()
            },
            velocity_model: "AK135".into(),
            ..Origin::default()
        };
        // Where the fetch for the origin `shift` s later starts.
        let planned = |shift: f64| {
            let (mut desk, _) = desk(T0 + 86_400.0, &RING, (T0 - LEAD, end), &url, None);
            desk.actor
                .session
                .set_origin(deep(T0 + shift), Vec::new(), false);
            let nslc = lhz("R0");
            let station = desk.actor.stations.iter().find(|s| s.id.sta == "R0");
            let spans = desk.actor.spans_for([(&nslc, station.expect("R0"))]);
            spans[&nslc].0
        };
        // The desk holding the records from `start`, the origin moved back.
        let measured = |start: Epoch| {
            let (mut desk, _) = desk(T0 + 86_400.0, &RING, (start, end), &url, None);
            desk.actor.session.set_origin(deep(T0), Vec::new(), false);
            measure(&mut desk);
            desk
        };
        for shift in [0.3, 30.0, 59.0] {
            let desk = measured(planned(shift));
            let m = mww(&desk)
                .unwrap_or_else(|| panic!("{shift} s: no Mww: {:?}", mww_diagnostic(&desk)));
            assert_eq!(m.n_used, 8, "{shift} s");
        }
        let desk = measured(planned(30.0) + qn_magnitude::FETCH_MARGIN_S);
        assert!(mww(&desk).is_none());
        let d = mww_diagnostic(&desk).expect("Mww's diagnostic");
        assert!(
            d.detail
                .as_deref()
                .is_some_and(|t| t.contains("record_starts_late=8")),
            "{d:?}"
        );
    }

    /// Syngine unreachable: Mww's diagnostic says why, the rest of the
    /// measurement is applied, and nothing is due again.
    #[test]
    fn unreachable_greens_skip_mww_only() {
        let held = (T0 - LEAD, T0 - LEAD + LEN as f64 - 1.0);
        let (mut desk, _) = desk(T0 + 86_400.0, &RING, held, "http://127.0.0.1:1", None);
        measure(&mut desk);
        assert!(mww(&desk).is_none());
        let d = mww_diagnostic(&desk).expect("Mww's diagnostic");
        assert_eq!(d.reason, "greens_failed");
        assert!(
            d.detail.as_deref().is_some_and(|t| t.contains("transport")),
            "{d:?}"
        );
        let view = desk.actor.session.view();
        assert!(
            view.magnitude_diagnostics
                .iter()
                .any(|d| d.mag_type != "Mww")
                || !view.magnitudes.is_empty(),
            "the other magnitudes were measured"
        );
        assert!(view.measuring.is_none() && view.wphase.is_none());
        assert!(desk.actor.wphase_rerun_at().is_none());
        desk.actor.follow_magnitude_inputs();
        assert!(started(&desk).is_none());
    }

    /// While the job is out, picks can be placed; the result is then
    /// dropped (its inputs changed) and the magnitudes are due again.
    #[test]
    fn the_run_locks_nothing() {
        let (url, _) = syngine();
        let held = (T0 - LEAD, T0 - LEAD + LEN as f64 - 1.0);
        let (mut desk, _) = desk(T0 + 86_400.0, &RING, held, &url, None);
        desk.actor.follow_magnitude_inputs();
        let job = started(&desk).expect("a magnitude job");
        assert!(!desk.actor.session.is_busy());
        assert_eq!(
            desk.actor
                .session
                .place(lhz("R0"), qn_core::Phase::P, T0 + 478.0),
            EditResult::Applied
        );
        analyse(&mut desk, job);
        assert!(mww(&desk).is_none(), "the result was dropped");
        desk.actor.follow_magnitude_inputs();
        let job = started(&desk).expect("measured again");
        analyse(&mut desk, job);
        assert!(mww(&desk).and_then(|m| m.value).is_some());
    }

    /// A location's own magnitudes have no Mww: with enough stations in
    /// range the desk measures again (without locking); once Mww or its
    /// diagnostic is there, a location's magnitudes stand.
    #[test]
    fn a_location_without_mww_measures_again() {
        let (url, _) = syngine();
        let held = (T0 - LEAD, T0 - LEAD + LEN as f64 - 1.0);
        let (mut desk, _) = desk(T0 + 86_400.0, &RING, held, &url, None);
        measure(&mut desk);
        assert!(mww(&desk).is_some());
        assert!(!desk.actor.wphase_owed());
        desk.actor.magnitudes_after_locate();
        assert!(started(&desk).is_none(), "Mww is there");
        let target = desk.actor.session.current_id().to_string();
        let origin = desk.actor.session.event().origin.expect("located");
        desk.actor.session.set_origin_and_magnitudes_for(
            &target,
            origin,
            Vec::new(),
            false,
            qn_pipeline::magnitude::MagnitudeOutcome {
                magnitudes: vec![qn_core::Magnitude {
                    mag_type: MagType::Mwp,
                    value: 7.1,
                    uncertainty: f64::NAN,
                    station_magnitudes: Vec::new(),
                }],
                ..Default::default()
            },
        );
        assert!(mww(&desk).is_none());
        assert!(desk.actor.wphase_owed());
        desk.actor.magnitudes_after_locate();
        assert!(!desk.actor.session.is_busy());
        let job = started(&desk).expect("measured again");
        analyse(&mut desk, job);
        assert!(mww(&desk).is_some());
    }

    /// A fresh event 1400 s after the origin: the desk holds the scope
    /// window and fetches each station's W span from its history service,
    /// up to now. The 45° stations' windows are recorded, the 80° ones'
    /// are not: Mww comes from the six near stations, and one rerun is due
    /// when the far windows end. Then the rest of the spans is fetched,
    /// the full set measured (the far stations' Green's functions are not
    /// served here), and nothing more is due. Switching events drops a
    /// pending rerun.
    #[test]
    fn a_fresh_event_measures_the_near_stations_then_once_more() {
        let (url, gf_asked) = syngine();
        let near = ["N0", "N1", "N2", "N3", "N4", "N5"];
        let mut list: Vec<(&str, f64, f64)> = near
            .iter()
            .enumerate()
            .map(|(i, n)| (*n, 45.0, 10.0 + 60.0 * i as f64))
            .collect();
        list.extend([
            ("F0", 80.0, 40.0),
            ("F1", 80.0, 130.0),
            ("F2", 80.0, 220.0),
            ("F3", 80.0, 310.0),
        ]);
        let records = Arc::new(Mutex::new(Vec::<(Nslc, Vec<f32>)>::new()));
        let served = Arc::clone(&records);
        let record: Record = Arc::new(move |nslc: &Nslc, t0: Epoch, t1: Epoch| {
            let all = served.lock().unwrap();
            let data = all
                .iter()
                .find(|(n, _)| n == nslc)
                .map(|(_, d)| d.clone())
                .unwrap_or_default();
            slice(nslc, &data, t0, t1)
        });
        let (fdsn, fdsn_asked) = service_with(Listing::Stations, record);
        let now = T0 + 1400.0;
        let held = (T0 - LEAD, T0 + 200.0);
        let (mut desk, data) = desk(now, &list, held, &url, Some(&fdsn));
        *records.lock().unwrap() = data;

        desk.actor.follow_magnitude_inputs();
        let fetch = desk.jobs.try_recv().expect("the W spans are fetched");
        let Job::DeskSpans { requests, .. } = &fetch else {
            panic!("not the desk's span fetch");
        };
        // Each station's span after its record, and before it the surface
        // waves' noise window.
        let after = requests.iter().filter(|r| r.t0 >= held.1 - 1e-6).count();
        assert_eq!(after, list.len(), "{requests:?}");
        assert_eq!(requests.len(), 2 * list.len(), "{requests:?}");
        for r in requests {
            assert!(r.t1 <= now + 1e-6, "up to now: {r:?}");
        }
        work(&mut desk.actor, fetch);
        let job = started(&desk).expect("a magnitude job");
        analyse(&mut desk, job);
        let m = mww(&desk).unwrap_or_else(|| panic!("no Mww: {:?}", mww_diagnostic(&desk)));
        assert_eq!(m.n_used, 6);
        assert!(
            m.stations.iter().all(|s| s.starts_with("XX.N")),
            "{:?}",
            m.stations
        );
        let at = desk.actor.wphase_rerun_at().expect("a rerun");
        // The far stations' P (AK135, about 760 s at 80°) plus 15 s/° × 80°
        // and 60 s.
        assert!(at > now + 400.0 && at < T0 + 2_200.0, "{}", at - T0);
        let near_queries = gf_asked.lock().unwrap().clone();
        assert!(!near_queries.is_empty());
        assert!(
            near_queries.iter().all(|q| distances(q) == [4500; 3]),
            "near stations only: {near_queries:?}"
        );
        desk.actor.follow_magnitude_inputs();
        assert!(started(&desk).is_none(), "not before its time");

        // Its time comes: the rest of the far spans, then the full set.
        desk.clock.set(at + 1.0);
        desk.actor.follow_magnitude_inputs();
        let fetch = desk.jobs.try_recv().expect("the rest of the far spans");
        let Job::DeskSpans { requests, .. } = &fetch else {
            panic!("not the desk's span fetch");
        };
        // (The near stations' teleseismic spans go on too.)
        for f in ["F0", "F1", "F2", "F3"] {
            assert!(requests.iter().any(|r| r.nslc.sta == f), "{requests:?}");
        }
        assert!(requests.iter().all(|r| r.t0 >= now - 1.0), "{requests:?}");
        work(&mut desk.actor, fetch);
        let job = started(&desk).expect("the rerun");
        analyse(&mut desk, job);
        assert_eq!(mww(&desk).map(|m| m.n_used), Some(6));
        assert!(desk.actor.wphase_rerun_at().is_none(), "once");
        let queries = gf_asked.lock().unwrap().clone();
        let far: Vec<&String> = queries[near_queries.len()..].iter().collect();
        assert_eq!(
            far.len(),
            1,
            "the far ones' one key, not served; the near ones kept"
        );
        assert!(far.iter().all(|q| distances(q) == [8000; 3]), "{far:?}");
        desk.actor.follow_magnitude_inputs();
        assert!(started(&desk).is_none());
        assert!(desk.jobs.try_recv().is_err());
        assert!(!fdsn_asked.lock().unwrap().is_empty());

        // A pending rerun is dropped when another event is current.
        let current = desk.actor.session.current_id().to_owned();
        desk.actor.note_wphase_rerun(&current, Some(at + 600.0));
        assert!(desk.actor.wphase_rerun_at().is_some());
        desk.actor.session.new_event();
        desk.actor.follow_magnitude_inputs();
        assert!(desk.actor.wphase_rerun_at().is_none());
        desk.clock.set(at + 700.0);
        desk.actor.follow_magnitude_inputs();
        assert!(started(&desk).is_none());
    }
}
