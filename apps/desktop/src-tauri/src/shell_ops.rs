//! [`Shell`] methods that forward a page command to the engine.

use std::path::PathBuf;

use qn_engine::sources::fdsn_endpoints_in_priority;
use qn_engine::{
    DataSourceConfig, EngineCommand, HelicorderSpec, HistorySourceRequest, ViewportSpec,
    plan_history_fetch,
};

use crate::intents::{EventCommand, MonitorCommand, monitor_to_engine, to_engine};
use crate::modes::Mode;
use crate::paths::open_in_file_manager;
use crate::shell::Shell;

impl Shell {
    pub(crate) fn engine_info(&self) -> &'static str {
        qn_engine::version()
    }

    pub(crate) fn send(&self, command: EngineCommand) -> Result<(), String> {
        self.engine.send(command).map_err(|err| err.to_string())
    }

    pub(crate) fn set_viewport(&self, spec: ViewportSpec) -> Result<(), String> {
        self.send(EngineCommand::SetViewport(spec))
    }

    pub(crate) fn set_helicorder(&self, spec: HelicorderSpec) -> Result<(), String> {
        self.send(EngineCommand::SetHelicorder(spec))
    }

    pub(crate) fn remove_viewport(&self, id: String) -> Result<(), String> {
        self.send(EngineCommand::RemoveViewport(id))
    }

    pub(crate) fn connect_sources(
        &self,
        sources: Vec<DataSourceConfig>,
        refresh: bool,
    ) -> Result<(), String> {
        let cmd = if refresh {
            EngineCommand::ReconnectSources(sources)
        } else {
            EngineCommand::ConnectSources(sources)
        };
        self.send(cmd)
    }

    pub(crate) fn refresh_source_fdsn(&self, id: String) -> Result<(), String> {
        self.send(EngineCommand::RefreshSourceFdsn(id))
    }

    pub(crate) fn search_available_streams(
        &self,
        query: String,
        limit: usize,
    ) -> Result<Vec<String>, String> {
        self.engine
            .search_available_streams(query, limit)
            .map(|list| list.into_iter().map(|n| n.to_string()).collect())
    }

    pub(crate) fn list_available_stations(
        &self,
    ) -> Result<Vec<qn_engine::AvailableServerStation>, String> {
        self.engine.list_available_stations()
    }

    pub(crate) fn subscribe_channels(&self, nslcs: Vec<String>) -> Result<(), String> {
        let mut parsed = Vec::with_capacity(nslcs.len());
        for raw in nslcs {
            let nslc = qn_core::Nslc::parse(&raw)
                .ok_or_else(|| format!("invalid channel code {raw:?}"))?;
            parsed.push(nslc);
        }
        if parsed.is_empty() {
            return Ok(());
        }
        self.send(EngineCommand::Subscribe(parsed))
    }

    pub(crate) fn unsubscribe_channels(&self, nslcs: Vec<String>) -> Result<(), String> {
        let mut parsed = Vec::with_capacity(nslcs.len());
        for raw in nslcs {
            let nslc = qn_core::Nslc::parse(&raw)
                .ok_or_else(|| format!("invalid channel code {raw:?}"))?;
            parsed.push(nslc);
        }
        if parsed.is_empty() {
            return Ok(());
        }
        self.send(EngineCommand::Unsubscribe(parsed))
    }

    pub(crate) fn disconnect(&self) -> Result<(), String> {
        self.send(EngineCommand::Disconnect)
    }

    pub(crate) fn event_command(&self, cmd: EventCommand) -> Result<(), String> {
        self.send(to_engine(cmd)?)
    }

    /// `monitor_replay` is for the bridge and the browser harness only: the
    /// windowed app passes `allow_replay` false and gets an error.
    pub(crate) fn monitor_command(
        &self,
        cmd: MonitorCommand,
        allow_replay: bool,
    ) -> Result<(), String> {
        self.send(monitor_to_engine(cmd, allow_replay)?)
    }

    pub(crate) fn open_auto_events_dir(&self) -> Result<(), String> {
        let Some(events_dir) = &self.events_dir else {
            return Err("auto events directory is not configured".into());
        };
        let dir = events_dir.join("auto");
        std::fs::create_dir_all(&dir).map_err(|err| format!("{}: {err}", dir.display()))?;
        open_in_file_manager(&dir)
    }

    pub(crate) fn open_saved_events_dir(&self) -> Result<(), String> {
        let Some(events_dir) = &self.events_dir else {
            return Err("saved events directory is not configured".into());
        };
        std::fs::create_dir_all(events_dir)
            .map_err(|err| format!("{}: {err}", events_dir.display()))?;
        open_in_file_manager(events_dir)
    }

    pub(crate) fn analyze_channel(
        &self,
        nslc: String,
        t0: Option<f64>,
        t1: Option<f64>,
        calibration: qn_engine::CalibrationMode,
    ) -> Result<qn_engine::ChannelAnalysisReport, String> {
        let parsed =
            qn_core::Nslc::parse(&nslc).ok_or_else(|| format!("invalid channel code {nslc:?}"))?;
        let report = self
            .engine
            .analyze_channel(parsed.clone(), t0, t1, calibration)?;
        // In Auto mode, if any present component lacks a local response, try fetching
        // FDSN `level=response` StationXML (off the actor thread) and cache it in
        // SQLite before re-running analysis once. The endpoints are the configured
        // sources', in priority order, whatever window asks (docs/STATE.md D17: a
        // manual window's engine runs no sources).
        if calibration == qn_engine::CalibrationMode::Auto && !report.calibrated {
            let missing: Vec<qn_core::Nslc> = report
                .components
                .iter()
                .filter(|c| matches!(c.status.as_str(), "missing" | "out_of_range"))
                .filter_map(|c| qn_core::Nslc::parse(&c.nslc))
                .collect();
            if !missing.is_empty() {
                let sources = match self.shared.config.view() {
                    Ok(view) => view.sources,
                    Err(err) => {
                        log::warn!("analysis: cannot read the configured sources: {err}");
                        Vec::new()
                    }
                };
                let endpoints = fdsn_endpoints_in_priority(&sources);
                let fetched = qn_engine::fetch_fdsn_responses_for_channels(
                    &endpoints,
                    &missing,
                    report.start_epoch,
                    report.end_epoch,
                );
                if fetched > 0 {
                    return self.engine.analyze_channel(parsed, t0, t1, calibration);
                }
            }
        }
        Ok(report)
    }

    pub(crate) fn inspect_channel(
        &self,
        nslc: String,
        t0: Option<f64>,
        t1: Option<f64>,
    ) -> Result<qn_engine::ChannelDetailsReport, String> {
        let parsed =
            qn_core::Nslc::parse(&nslc).ok_or_else(|| format!("invalid channel code {nslc:?}"))?;
        self.engine.inspect_channel(parsed, t0, t1)
    }

    pub(crate) fn render_report_png(
        &self,
        theme: &str,
        tz_offset_secs: i32,
    ) -> Result<Vec<u8>, String> {
        let parsed_theme = match theme {
            "light" => qn_engine::ReportTheme::Light,
            _ => qn_engine::ReportTheme::Dark,
        };
        let ver = env!("CARGO_PKG_VERSION");
        let display_ver = ver
            .split_once('-')
            .map(|(_, pre)| pre.to_string())
            .unwrap_or_else(|| ver.to_string());
        self.engine
            .render_report_png(parsed_theme, tz_offset_secs, display_ver)
    }

    /// Station metadata comes from the shared station registry, which every
    /// engine reads and writes (docs/STATE.md R3, D20).
    pub(crate) fn load_mseed(&self, paths: Vec<PathBuf>, append: bool) -> Result<usize, String> {
        let count = paths.len();
        self.send(EngineCommand::LoadMseed { paths, append })?;
        Ok(count)
    }

    /// A history fetch of archives named by source id. The endpoints,
    /// protocols, filters and fallbacks all come from one read of the
    /// configured sources (docs/STATE.md P13, D13). Refused when a source
    /// is not an enabled history source or nothing is selected.
    pub(crate) fn fetch_history(
        &self,
        t0: f64,
        t1: f64,
        requests: Vec<HistorySourceRequest>,
    ) -> Result<(), String> {
        let sources = self
            .shared
            .config
            .view()
            .map_err(|err| err.to_string())?
            .sources;
        let plan = plan_history_fetch(&sources, requests)?;
        self.send(plan.command(t0, t1))
    }

    /// Trims `host` and rejects an empty result or one that still contains
    /// whitespace, then points the shared clock at it. Smoke mode runs on the
    /// system clock and leaves it alone.
    pub(crate) fn set_ntp_server(&self, host: &str) -> Result<(), String> {
        let host = host.trim();
        if host.is_empty() || host.chars().any(char::is_whitespace) {
            return Err("NTP host must be non-empty and contain no whitespace".into());
        }
        if self.mode == Mode::Smoke {
            return Ok(());
        }
        self.shared.set_ntp_server(host);
        Ok(())
    }
}
