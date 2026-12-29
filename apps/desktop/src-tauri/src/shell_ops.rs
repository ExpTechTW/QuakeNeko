//! [`Shell`] methods that forward a page command to the engine.

use std::path::PathBuf;

use qn_core::Nslc;
use qn_engine::sources::fdsn_endpoints_in_priority;
use qn_engine::{
    EngineCommand, EngineMemory, HelicorderSpec, HistorySourceRequest, ViewportSpec,
    plan_history_fetch,
};

use crate::intents::{EventCommand, MonitorCommand, monitor_to_engine, to_engine};
use crate::paths::open_in_file_manager;
use crate::shell::Shell;

/// A channel code from the page, `NET.STA.LOC.CHA` or another form
/// [`Nslc::parse`] reads; refused with the code quoted.
pub(crate) fn parse_nslc(raw: &str) -> Result<Nslc, String> {
    Nslc::parse(raw).ok_or_else(|| format!("invalid channel code {raw:?}"))
}

/// Every code of `raw` ([`parse_nslc`]); refused on the first bad one.
fn parse_nslcs(raw: &[String]) -> Result<Vec<Nslc>, String> {
    raw.iter().map(|code| parse_nslc(code)).collect()
}

/// Waveform file paths a page sends: each trimmed, the empty ones dropped.
fn mseed_paths(raw: Vec<String>) -> Vec<PathBuf> {
    raw.into_iter()
        .map(|path| path.trim().to_string())
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .collect()
}

impl Shell {
    pub(crate) fn engine_info(&self) -> &'static str {
        qn_engine::version()
    }

    pub(crate) fn send(&self, command: EngineCommand) -> Result<(), String> {
        self.engine.send(command).map_err(|err| err.to_string())
    }

    /// What the engine holds in memory; `None` when it is too busy to say.
    pub(crate) fn memory(&self) -> Option<EngineMemory> {
        self.engine.memory()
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
        let parsed = parse_nslcs(&nslcs)?;
        if parsed.is_empty() {
            return Ok(());
        }
        self.send(EngineCommand::Subscribe(parsed))
    }

    pub(crate) fn unsubscribe_channels(&self, nslcs: Vec<String>) -> Result<(), String> {
        let parsed = parse_nslcs(&nslcs)?;
        if parsed.is_empty() {
            return Ok(());
        }
        self.send(EngineCommand::Unsubscribe(parsed))
    }

    pub(crate) fn event_command(&self, cmd: EventCommand) -> Result<(), String> {
        self.send(to_engine(cmd))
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
        let parsed = parse_nslc(&nslc)?;
        let report = self
            .engine
            .analyze_channel(parsed.clone(), t0, t1, calibration)?;
        // In Auto mode, if any present component lacks a local response, try fetching
        // FDSN `level=response` StationXML (off the actor thread) and cache it in
        // SQLite before re-running analysis once. The endpoints are the configured
        // sources', in priority order, whatever window asks (docs/STATE.md, "History sources": a
        // manual window's engine runs no sources).
        if calibration == qn_engine::CalibrationMode::Auto && !report.calibrated {
            let missing: Vec<Nslc> = report
                .components
                .iter()
                .filter(|c| matches!(c.status.as_str(), "missing" | "out_of_range"))
                .filter_map(|c| Nslc::parse(&c.nslc))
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

    pub(crate) fn intensity_map(
        &self,
        t0: f64,
        t1: f64,
    ) -> Result<qn_engine::IntensityMapView, String> {
        self.engine.intensity_map(t0, t1)
    }

    pub(crate) fn inspect_channel(
        &self,
        nslc: String,
        t0: Option<f64>,
        t1: Option<f64>,
    ) -> Result<qn_engine::ChannelDetailsReport, String> {
        self.engine.inspect_channel(parse_nslc(&nslc)?, t0, t1)
    }

    pub(crate) fn render_report_png(
        &self,
        theme: &str,
        tz_offset_secs: i32,
    ) -> Result<Vec<u8>, String> {
        self.engine
            .render_report_png(report_theme(theme), tz_offset_secs, report_version())
    }

    /// The intensity map's share image of `[t0, t1]` on `scale` (the
    /// frontend's `IntensityScaleId`), as the location report's is made.
    pub(crate) fn render_intensity_png(
        &self,
        theme: &str,
        tz_offset_secs: i32,
        scale: String,
        t0: f64,
        t1: f64,
    ) -> Result<Vec<u8>, String> {
        self.engine.render_intensity_png(
            report_theme(theme),
            tz_offset_secs,
            report_version(),
            scale,
            t0,
            t1,
        )
    }

    /// The report picture of the finished tsunami simulation `id`.
    pub(crate) fn render_tsunami_png(
        &self,
        id: u64,
        theme: &str,
        tz_offset_secs: i32,
    ) -> Result<Vec<u8>, String> {
        self.engine
            .tsunami()
            .render_png(id, report_theme(theme), tz_offset_secs, &report_version())
    }

    /// Station metadata comes from the shared station registry, which every
    /// engine reads and writes (docs/STATE.md, "Station metadata").
    pub(crate) fn load_mseed(&self, paths: Vec<PathBuf>, append: bool) -> Result<usize, String> {
        let count = paths.len();
        self.send(EngineCommand::LoadMseed { paths, append })?;
        Ok(count)
    }

    /// `import_mseed_paths` from a page, in the app and over the bridge
    /// alike: each path trimmed, the empty ones dropped
    /// ([`mseed_paths`]). With none left nothing loads and the count is 0;
    /// else the count of paths sent to the engine.
    pub(crate) fn import_mseed_paths(
        &self,
        paths: Vec<String>,
        append: bool,
    ) -> Result<usize, String> {
        let paths = mseed_paths(paths);
        if paths.is_empty() {
            return Ok(0);
        }
        self.load_mseed(paths, append)
    }

    /// A history fetch of archives named by source id. The endpoints,
    /// protocols, filters and fallbacks all come from one read of the
    /// configured sources (docs/STATE.md, "History sources"). Refused when a source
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
}

/// A report image's theme: `light`, else dark.
fn report_theme(theme: &str) -> qn_engine::ReportTheme {
    match theme {
        "light" => qn_engine::ReportTheme::Light,
        _ => qn_engine::ReportTheme::Dark,
    }
}

/// The version a report image prints: the pre-release part (`26w51b`) of
/// the crate's version, else the whole of it.
fn report_version() -> String {
    let ver = env!("CARGO_PKG_VERSION");
    ver.split_once('-')
        .map(|(_, pre)| pre.to_string())
        .unwrap_or_else(|| ver.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modes::Mode;
    use crate::notice::tests::shell_with;

    #[test]
    fn mseed_paths_are_trimmed_and_empty_ones_dropped() {
        let raw = [
            "  /data/a.mseed\t",
            "",
            "   ",
            "/data/b c.sac",
            "\n/data/d.txt",
        ];
        assert_eq!(
            mseed_paths(raw.iter().map(|path| path.to_string()).collect()),
            [
                PathBuf::from("/data/a.mseed"),
                PathBuf::from("/data/b c.sac"),
                PathBuf::from("/data/d.txt"),
            ]
        );
        assert!(mseed_paths(vec![" ".into(), String::new()]).is_empty());
    }

    /// The count is of the paths left after trimming; none left loads
    /// nothing.
    #[test]
    fn import_mseed_paths_counts_the_paths_it_loads() {
        let shell = shell_with(Mode::Smoke, None);
        assert_eq!(shell.import_mseed_paths(Vec::new(), false), Ok(0));
        assert_eq!(
            shell.import_mseed_paths(vec!["  ".into(), String::new()], true),
            Ok(0)
        );
        let missing = std::env::temp_dir().join("quakeneko-no-such-file.mseed");
        let padded = format!("  {}  ", missing.display());
        assert_eq!(
            shell.import_mseed_paths(vec![padded, " ".into()], false),
            Ok(1)
        );
        shell.shutdown();
    }

    /// The error a page gets for a channel code that is not `NET.STA.LOC.CHA`.
    #[test]
    fn a_bad_channel_code_is_refused_with_its_text() {
        let shell = shell_with(Mode::Smoke, None);
        let refused = |raw: &str| format!("invalid channel code {raw:?}");
        assert_eq!(
            shell.subscribe_channels(vec!["TW.NACB..BHZ".into(), "NACB".into()]),
            Err(refused("NACB"))
        );
        assert_eq!(
            shell.unsubscribe_channels(vec!["TW.NACB".into()]),
            Err(refused("TW.NACB"))
        );
        assert_eq!(shell.subscribe_channels(Vec::new()), Ok(()));
        assert_eq!(shell.unsubscribe_channels(Vec::new()), Ok(()));
        assert_eq!(
            shell
                .inspect_channel("bad code".into(), None, None)
                .map(|_| ()),
            Err(refused("bad code"))
        );
        assert_eq!(
            shell
                .analyze_channel("".into(), None, None, qn_engine::CalibrationMode::Auto)
                .map(|_| ()),
            Err(refused(""))
        );
        shell.shutdown();
    }
}
