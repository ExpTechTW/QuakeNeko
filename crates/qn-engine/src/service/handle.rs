//! [`Engine::spawn`] and the [`EngineHandle`] that talks to the actor.

use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use crossbeam_channel::{Receiver, Sender, bounded, unbounded};
use qn_core::{Epoch, Nslc};

use crate::store::CoverageSpan;
use crate::time_axis::TimeView;

use super::analysis::analysis_worker;
use super::api::{
    ChannelDetailsReport, EngineCommand, EngineConfig, EngineEvent, EngineStopped, Inspect,
};
use super::clock::EngineClock;
use super::jobs::fetch_worker;
use super::source_config::AvailableServerStation;
use super::{Actor, Msg, lock};

/// Handle to a running engine. Dropping it shuts the engine down and joins
/// its threads.
#[must_use = "dropping the handle stops the engine"]
pub struct EngineHandle {
    tx: Sender<Msg>,
    events: Receiver<EngineEvent>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

/// Spawns the engine thread and its fetch workers.
pub struct Engine;

impl Engine {
    pub fn spawn(config: EngineConfig, clock: Arc<dyn EngineClock>) -> EngineHandle {
        let (cmd_tx, cmd_rx) = unbounded();
        let (event_tx, event_rx) = unbounded();
        let (job_tx, job_rx) = unbounded();
        let (done_tx, done_rx) = unbounded();
        let (analysis_tx, analysis_rx) = unbounded();
        let workers_n = config.workers.max(1);
        let mut workers = Vec::with_capacity(workers_n);
        for i in 0..workers_n {
            let rx = job_rx.clone();
            let tx = done_tx.clone();
            let handle = std::thread::Builder::new()
                .name(format!("qn-fetch-{i}"))
                .spawn(move || fetch_worker(rx, tx))
                .expect("spawn fetch worker");
            workers.push(handle);
        }
        drop(job_rx);
        drop(done_tx);
        let to_actor = cmd_tx.clone();
        let analysis = std::thread::Builder::new()
            .name("qn-analysis".into())
            .spawn(move || analysis_worker(analysis_rx, to_actor))
            .expect("spawn analysis worker");
        let (monitor_tx, monitor_jobs) = unbounded();
        let (monitor_out, monitor_rx) = unbounded();
        let monitor = std::thread::Builder::new()
            .name("qn-monitor".into())
            .spawn(move || crate::monitor::monitor_worker(monitor_jobs, monitor_out))
            .expect("spawn monitor worker");
        let mut actor = Actor::new(
            config,
            clock,
            event_tx,
            job_tx,
            workers,
            analysis_tx,
            analysis,
        );
        actor.monitor_tx = monitor_tx;
        actor.monitor_rx = monitor_rx;
        actor.monitor_thread = Some(monitor);
        let thread = std::thread::Builder::new()
            .name("qn-engine".into())
            .spawn(move || actor.run(cmd_rx, done_rx))
            .expect("spawn engine thread");
        EngineHandle {
            tx: cmd_tx,
            events: event_rx,
            thread: Mutex::new(Some(thread)),
        }
    }
}

impl EngineHandle {
    /// Runs `cmd` on the engine thread and waits until it has been applied.
    /// `Shutdown` also joins the thread.
    pub fn send(&self, cmd: EngineCommand) -> Result<(), EngineStopped> {
        if matches!(cmd, EngineCommand::Shutdown) {
            self.shutdown();
            return Ok(());
        }
        self.roundtrip(cmd)
    }

    pub fn events(&self) -> Receiver<EngineEvent> {
        self.events.clone()
    }

    pub fn coverage(
        &self,
        nslc: &Nslc,
        t0: Epoch,
        t1: Epoch,
    ) -> Result<Vec<CoverageSpan>, EngineStopped> {
        let (reply, rx) = bounded(1);
        self.tx
            .send(Msg::Coverage {
                nslc: nslc.clone(),
                t0,
                t1,
                reply,
            })
            .map_err(|_| EngineStopped)?;
        rx.recv_timeout(Duration::from_secs(30))
            .map_err(|_| EngineStopped)
    }

    pub fn inspect(&self) -> Result<Inspect, EngineStopped> {
        let (reply, rx) = bounded(1);
        self.tx
            .send(Msg::Inspect(reply))
            .map_err(|_| EngineStopped)?;
        rx.recv_timeout(Duration::from_secs(30))
            .map_err(|_| EngineStopped)
    }

    pub fn samples(&self, nslc: &Nslc) -> Result<usize, EngineStopped> {
        let (reply, rx) = bounded(1);
        self.tx
            .send(Msg::Samples {
                nslc: nslc.clone(),
                reply,
            })
            .map_err(|_| EngineStopped)?;
        rx.recv_timeout(Duration::from_secs(30))
            .map_err(|_| EngineStopped)
    }

    /// The viewport's window at the engine clock, after clamping.
    pub fn viewport_window(&self, id: &str) -> Result<Option<TimeView>, EngineStopped> {
        let (reply, rx) = bounded(1);
        self.tx
            .send(Msg::Viewport {
                id: id.to_string(),
                reply,
            })
            .map_err(|_| EngineStopped)?;
        rx.recv_timeout(Duration::from_secs(30))
            .map_err(|_| EngineStopped)
    }

    /// Renders a 1920×1080 headless PNG location report for the active event.
    pub fn render_report_png(
        &self,
        theme: qn_report::Theme,
        tz_offset_secs: i32,
        version: String,
    ) -> Result<Vec<u8>, String> {
        let (reply, rx) = bounded(1);
        self.tx
            .send(Msg::RenderReport {
                theme,
                tz_offset_secs,
                version,
                reply,
            })
            .map_err(|_| "engine has stopped".to_string())?;
        rx.recv_timeout(Duration::from_secs(30))
            .map_err(|_| "report rendering timed out".to_string())?
    }

    /// Searches all discovered (not yet subscribed) streams from connected
    /// SeedLink servers by station, network, channel, site name, or full NSLC substring.
    pub fn search_available_streams(
        &self,
        query: String,
        limit: usize,
    ) -> Result<Vec<Nslc>, String> {
        let (reply, rx) = bounded(1);
        self.tx
            .send(Msg::SearchStreams {
                query,
                limit,
                reply,
            })
            .map_err(|_| "engine has stopped".to_string())?;
        rx.recv_timeout(Duration::from_secs(5))
            .map_err(|_| "stream search timed out".to_string())
    }

    /// Lists every station advertised by connected SeedLink servers, enriched
    /// with coordinates and site names from FDSN or the offline global catalog.
    pub fn list_available_stations(&self) -> Result<Vec<AvailableServerStation>, String> {
        let (reply, rx) = bounded(1);
        self.tx
            .send(Msg::ListAvailableStations { reply })
            .map_err(|_| "engine has stopped".to_string())?;
        rx.recv_timeout(Duration::from_secs(10))
            .map_err(|_| "available stations query timed out".to_string())
    }

    /// Runs comprehensive ground-motion & multi-country intensity analysis on
    /// `nslc` (plus its sibling 3-component channels when buffered in memory).
    pub fn analyze_channel(
        &self,
        nslc: Nslc,
        t0: Option<Epoch>,
        t1: Option<Epoch>,
        calibration: crate::channel_analysis::CalibrationMode,
    ) -> Result<crate::channel_analysis::ChannelAnalysisReport, String> {
        let (reply, rx) = bounded(1);
        self.tx
            .send(Msg::AnalyzeChannel {
                nslc,
                t0,
                t1,
                calibration,
                reply,
            })
            .map_err(|_| "engine has stopped".to_string())?;
        rx.recv_timeout(Duration::from_secs(30))
            .map_err(|_| "channel analysis timed out".to_string())?
    }

    /// Returns a comprehensive diagnostic report for one channel: station metadata,
    /// source/buffer coverage, quantitative QC metrics, instrument response details,
    /// and current event participation.
    pub fn inspect_channel(
        &self,
        nslc: Nslc,
        t0: Option<Epoch>,
        t1: Option<Epoch>,
    ) -> Result<ChannelDetailsReport, String> {
        let (reply, rx) = bounded(1);
        self.tx
            .send(Msg::InspectChannel {
                nslc,
                t0,
                t1,
                reply,
            })
            .map_err(|_| "engine has stopped".to_string())?;
        rx.recv_timeout(Duration::from_secs(10))
            .map_err(|_| "channel inspection timed out".to_string())
    }

    /// Returns the FDSN HTTP base URLs of active sources in priority order.
    pub fn active_fdsn_endpoints(&self) -> Vec<String> {
        let (reply, rx) = bounded(1);
        if self.tx.send(Msg::ActiveFdsnEndpoints { reply }).is_err() {
            return Vec::new();
        }
        rx.recv_timeout(Duration::from_secs(2)).unwrap_or_default()
    }

    pub fn shutdown(&self) {
        let (ack, _rx) = bounded(1);
        let _ = self.tx.send(Msg::Cmd(EngineCommand::Shutdown, ack));
        if let Some(thread) = lock(&self.thread).take() {
            let _ = thread.join();
        }
    }

    pub fn is_finished(&self) -> bool {
        lock(&self.thread)
            .as_ref()
            .is_none_or(|thread| thread.is_finished())
    }

    fn roundtrip(&self, cmd: EngineCommand) -> Result<(), EngineStopped> {
        let (ack, rx) = bounded(1);
        self.tx
            .send(Msg::Cmd(cmd, ack))
            .map_err(|_| EngineStopped)?;
        rx.recv_timeout(Duration::from_secs(30))
            .map_err(|_| EngineStopped)
    }
}

impl Drop for EngineHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}
