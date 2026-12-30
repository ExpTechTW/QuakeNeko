//! [`Engine::spawn`] and the [`EngineHandle`] that talks to the actor.

use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use crossbeam_channel::{Receiver, Sender, bounded, unbounded};
use qn_core::{Epoch, Nslc};

use crate::memory::EngineMemory;
use crate::store::CoverageSpan;
use crate::time_axis::TimeView;
use crate::tsunami::{Tsunami, TsunamiPrefill};

use super::analysis::analysis_worker;
use super::api::{
    ChannelDetailsReport, EngineCommand, EngineConfig, EngineEvent, EngineStopped, Inspect,
};
use super::clock::EngineClock;
use super::jobs::fetch_worker;
use super::streams::AvailableServerStation;
use super::{Actor, Msg, lock};

/// Handle to a running engine. Dropping it shuts the engine down and joins
/// its threads.
#[must_use = "dropping the handle stops the engine"]
pub struct EngineHandle {
    tx: Sender<Msg>,
    events: Receiver<EngineEvent>,
    tsunami: Tsunami,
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
        let tsunami = actor.tsunami.clone();
        let thread = std::thread::Builder::new()
            .name("qn-engine".into())
            .spawn(move || actor.run(cmd_rx, done_rx))
            .expect("spawn engine thread");
        EngineHandle {
            tx: cmd_tx,
            events: event_rx,
            tsunami,
            thread: Mutex::new(Some(thread)),
        }
    }
}

/// How long a round trip waits for the engine's reply, unless it says
/// otherwise.
const REPLY_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a Discord test message may take: it waits behind the reports
/// the Discord worker is delivering (and their retries).
const DISCORD_TEST_TIMEOUT: Duration = Duration::from_secs(90);
/// How long an intensity map request may read: every station of a long
/// window, deconvolved.
const INTENSITY_TIMEOUT: Duration = Duration::from_secs(600);

/// Why a round trip to the engine thread failed.
enum AskError {
    /// The engine thread has exited.
    Stopped,
    /// No reply in time.
    TimedOut,
}

impl From<AskError> for EngineStopped {
    fn from(_: AskError) -> Self {
        EngineStopped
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
        Ok(self.ask(|ack| Msg::Cmd(cmd, ack), REPLY_TIMEOUT)?)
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
        let nslc = nslc.clone();
        Ok(self.ask(
            |reply| Msg::Coverage {
                nslc,
                t0,
                t1,
                reply,
            },
            REPLY_TIMEOUT,
        )?)
    }

    pub fn inspect(&self) -> Result<Inspect, EngineStopped> {
        Ok(self.ask(Msg::Inspect, REPLY_TIMEOUT)?)
    }

    /// Whether any workspace event is dirty (unsaved). Short deadline: a
    /// caller that cannot get an answer in time treats the workspace as
    /// dirty (fail-closed), so this must not wait behind long work.
    pub fn workspace_dirty(&self) -> Result<bool, EngineStopped> {
        self.ask(
            |reply| Msg::WorkspaceDirty { reply },
            Duration::from_secs(1),
        )
        .map_err(|_| EngineStopped)
    }

    /// What the engine holds in memory; `None` when it has stopped or is too
    /// busy to answer within a second.
    pub fn memory(&self) -> Option<EngineMemory> {
        self.ask(Msg::Memory, Duration::from_secs(1)).ok()
    }

    pub fn samples(&self, nslc: &Nslc) -> Result<usize, EngineStopped> {
        let nslc = nslc.clone();
        Ok(self.ask(|reply| Msg::Samples { nslc, reply }, REPLY_TIMEOUT)?)
    }

    /// The viewport's window at the engine clock, after clamping.
    pub fn viewport_window(&self, id: &str) -> Result<Option<TimeView>, EngineStopped> {
        let id = id.to_string();
        Ok(self.ask(|reply| Msg::Viewport { id, reply }, REPLY_TIMEOUT)?)
    }

    /// Renders a 1920×1080 headless PNG location report for the active event.
    pub fn render_report_png(
        &self,
        theme: qn_report::Theme,
        tz_offset_secs: i32,
        version: String,
    ) -> Result<Vec<u8>, String> {
        self.ask_text(
            |reply| Msg::RenderReport {
                theme,
                tz_offset_secs,
                version,
                reply,
            },
            REPLY_TIMEOUT,
            "report rendering timed out",
        )?
    }

    /// Renders the intensity map's 1920×1080 PNG share image of `[t0, t1]`
    /// on `scale` (a frontend `IntensityScaleId`: `cwa`, `cwa_old`, `jma`,
    /// `lpgm`, `mmi`, `csis`), with the current event when it is located.
    /// The view is the 震度 mode's of that window, else read as a map
    /// request reads it. Fails on an unknown scale, a window the map
    /// refuses ([`crate::intensity_map::INVALID_WINDOW`],
    /// [`crate::intensity_map::WINDOW_TOO_LONG`]), or when no station was
    /// read.
    pub fn render_intensity_png(
        &self,
        theme: qn_report::Theme,
        tz_offset_secs: i32,
        version: String,
        scale: String,
        t0: Epoch,
        t1: Epoch,
    ) -> Result<Vec<u8>, String> {
        self.ask_text(
            |reply| Msg::RenderIntensityReport {
                theme,
                tz_offset_secs,
                version,
                scale,
                t0,
                t1,
                reply,
            },
            INTENSITY_TIMEOUT,
            "intensity map image timed out",
        )?
    }

    /// Posts a Discord test message to `target` (a saved webhook by index,
    /// or a URL) and waits for Discord's answer. The error is the text for
    /// the user, the URL masked. Only the live engine sends.
    pub fn discord_test(&self, target: crate::discord::DiscordTarget) -> Result<(), String> {
        self.ask_text(
            |reply| Msg::DiscordTest { target, reply },
            DISCORD_TEST_TIMEOUT,
            "the Discord test message timed out",
        )?
    }

    /// Searches all discovered (not yet subscribed) streams from connected
    /// SeedLink servers by station, network, channel, site name, or full NSLC substring.
    pub fn search_available_streams(
        &self,
        query: String,
        limit: usize,
    ) -> Result<Vec<Nslc>, String> {
        self.ask_text(
            |reply| Msg::SearchStreams {
                query,
                limit,
                reply,
            },
            Duration::from_secs(5),
            "stream search timed out",
        )
    }

    /// Lists every station advertised by connected SeedLink servers, enriched
    /// with coordinates and site names from FDSN or the offline global catalog.
    pub fn list_available_stations(&self) -> Result<Vec<AvailableServerStation>, String> {
        self.ask_text(
            |reply| Msg::ListAvailableStations { reply },
            Duration::from_secs(10),
            "available stations query timed out",
        )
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
        self.ask_text(
            |reply| Msg::AnalyzeChannel {
                nslc,
                t0,
                t1,
                calibration,
                reply,
            },
            REPLY_TIMEOUT,
            "channel analysis timed out",
        )?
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
        self.ask_text(
            |reply| Msg::InspectChannel {
                nslc,
                t0,
                t1,
                reply,
            },
            Duration::from_secs(10),
            "channel inspection timed out",
        )
    }

    /// Reads the seismic intensity of every station with data in `[t0, t1]`
    /// (`crate::intensity_map`), off the engine thread; the same window with
    /// nothing changed answers from the cache. Fails with
    /// [`crate::intensity_map::SUPERSEDED`] when a newer request replaced
    /// this one, [`crate::intensity_map::WINDOW_TOO_LONG`] or
    /// [`crate::intensity_map::INVALID_WINDOW`].
    pub fn intensity_map(
        &self,
        t0: Epoch,
        t1: Epoch,
    ) -> Result<crate::intensity_map::IntensityMapView, String> {
        self.ask_text(
            |reply| Msg::IntensityMap { t0, t1, reply },
            INTENSITY_TIMEOUT,
            "intensity map timed out",
        )?
    }

    /// The tsunami simulations of this engine. They answer without the engine
    /// thread.
    pub fn tsunami(&self) -> &Tsunami {
        &self.tsunami
    }

    /// The request of a simulation filled in from an event. Fails with
    /// `no_location` or `unknown_event`.
    pub fn tsunami_request(&self, prefill: TsunamiPrefill) -> Result<qn_tsunami::Request, String> {
        self.ask_text(
            |reply| Msg::TsunamiRequest { prefill, reply },
            REPLY_TIMEOUT,
            "reading the event timed out",
        )?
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

    /// Sends the message `make` builds around a reply channel and waits up
    /// to `timeout` for the reply.
    fn ask<T>(
        &self,
        make: impl FnOnce(Sender<T>) -> Msg,
        timeout: Duration,
    ) -> Result<T, AskError> {
        let (reply, rx) = bounded(1);
        self.tx.send(make(reply)).map_err(|_| AskError::Stopped)?;
        rx.recv_timeout(timeout).map_err(|_| AskError::TimedOut)
    }

    /// [`Self::ask`] with its errors as text: "engine has stopped", or
    /// `timed_out`.
    fn ask_text<T>(
        &self,
        make: impl FnOnce(Sender<T>) -> Msg,
        timeout: Duration,
        timed_out: &str,
    ) -> Result<T, String> {
        self.ask(make, timeout).map_err(|err| match err {
            AskError::Stopped => "engine has stopped".to_string(),
            AskError::TimedOut => timed_out.to_string(),
        })
    }
}

impl Drop for EngineHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::channel_analysis::CalibrationMode;
    use crate::service::ManualClock;

    /// Every round trip answers while the engine runs; once it has stopped,
    /// each fails at once: `EngineStopped`, or "engine has stopped".
    #[test]
    fn round_trips_answer_then_fail_once_stopped() {
        let config = EngineConfig {
            offline: true,
            // Refused at once: never the real catalogue.
            catalog_url: Some("http://127.0.0.1:1".into()),
            ..EngineConfig::default()
        };
        let engine = Engine::spawn(config, Arc::new(ManualClock::new(1.7e9)));
        let nslc = Nslc::new("TW", "NACB", "", "BHZ");
        let stopped = Err("engine has stopped".to_string());

        assert_eq!(engine.send(EngineCommand::Disconnect), Ok(()));
        assert!(engine.coverage(&nslc, 0.0, 1.0).is_ok());
        assert!(engine.inspect().is_ok());
        assert_eq!(engine.samples(&nslc), Ok(0));
        assert_eq!(engine.memory(), Some(EngineMemory::default()));
        assert_eq!(engine.viewport_window("none"), Ok(None));
        assert_eq!(
            engine.search_available_streams("NACB".into(), 5),
            Ok(Vec::new())
        );
        assert_eq!(engine.list_available_stations(), Ok(Vec::new()));
        let report = engine.inspect_channel(nslc.clone(), None, None).unwrap();
        assert_eq!(report.nslc, "TW.NACB..BHZ");
        let png = engine.render_report_png(qn_report::Theme::Dark, 0, "test".into());
        assert!(png.is_err_and(|err| err != "engine has stopped" && !err.contains("timed out")));
        let intensity = |scale: &str| {
            engine.render_intensity_png(
                qn_report::Theme::Dark,
                0,
                "test".into(),
                scale.into(),
                1.7e9,
                1.7e9 + 60.0,
            )
        };
        assert_eq!(
            intensity("cwa"),
            Err(crate::service::intensity_report::NOTHING_MEASURED.to_string())
        );
        assert!(intensity("shindo").is_err_and(|err| err.contains("shindo")));
        let analysis = engine.analyze_channel(nslc.clone(), None, None, CalibrationMode::Auto);
        assert!(
            analysis
                .err()
                .is_none_or(|err| err != "engine has stopped" && !err.contains("timed out"))
        );

        engine.shutdown();
        assert!(engine.is_finished());
        assert_eq!(engine.send(EngineCommand::Disconnect), Err(EngineStopped));
        assert_eq!(engine.coverage(&nslc, 0.0, 1.0), Err(EngineStopped));
        assert!(matches!(engine.inspect(), Err(EngineStopped)));
        assert_eq!(engine.samples(&nslc), Err(EngineStopped));
        assert_eq!(engine.viewport_window("none"), Err(EngineStopped));
        assert_eq!(
            engine.search_available_streams("NACB".into(), 5),
            stopped.clone().map(|()| Vec::new())
        );
        assert_eq!(
            engine.list_available_stations(),
            stopped.clone().map(|()| Vec::new())
        );
        assert_eq!(
            engine.inspect_channel(nslc.clone(), None, None).err(),
            stopped.clone().err()
        );
        assert_eq!(
            engine
                .render_report_png(qn_report::Theme::Dark, 0, "test".into())
                .err(),
            stopped.clone().err()
        );
        assert_eq!(
            engine
                .render_intensity_png(
                    qn_report::Theme::Dark,
                    0,
                    "test".into(),
                    "cwa".into(),
                    1.7e9,
                    1.7e9 + 60.0
                )
                .err(),
            stopped.clone().err()
        );
        assert_eq!(
            engine
                .analyze_channel(nslc, None, None, CalibrationMode::Auto)
                .err(),
            stopped.err()
        );
    }

    #[test]
    fn workspace_dirty_reports_any_dirty_event() {
        let config = EngineConfig {
            offline: true,
            catalog_url: Some("http://127.0.0.1:1".into()),
            ..EngineConfig::default()
        };
        let engine = Engine::spawn(config, Arc::new(ManualClock::new(1.7e9)));
        assert_eq!(engine.workspace_dirty(), Ok(false));
        assert_eq!(engine.send(EngineCommand::NewEvent), Ok(()));
        assert_eq!(
            engine.send(EngineCommand::PlacePick {
                nslc: Nslc::new("TW", "NACB", "", "BHZ"),
                phase: qn_core::Phase::P,
                time: 1.7e9 - 1000.0,
            }),
            Ok(())
        );
        assert_eq!(engine.workspace_dirty(), Ok(true));
        // A fresh blank current event does not clean the earlier one.
        assert_eq!(engine.send(EngineCommand::NewEvent), Ok(()));
        assert_eq!(engine.workspace_dirty(), Ok(true));
        engine.shutdown();
    }
}
