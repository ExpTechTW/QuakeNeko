//! Application core for QuakeNeko.
//!
//! Data, time, signal processing, picking, location and magnitude live here.
//! The desktop frontend only displays what this crate returns.

pub mod assets;
mod auto;
pub mod backup;
pub mod channel_analysis;
pub mod config;
mod event;
mod frame;
mod helicorder;
mod history;
mod monitor;
pub mod pyramid;
pub mod responses;
mod saved;
pub mod scale;
mod service;
pub mod shared;
pub mod sources;
mod spectro;
pub mod stations;
mod store;
pub mod time_axis;
mod viewport;
pub mod waveform_io;
mod workspace;
mod xy;

pub use auto::{
    ABSORB_LEAD_S, AutoContext, AutoWindow, DUPLICATE_PICK_S, REFERENCE_DEPTH_KM, arrival_marks,
    grid_config, integrate,
};
pub use channel_analysis::{
    CalibrationMode, ChannelAnalysisReport, ComponentCalibrationInfo, GDMS_COUNTS_PER_GAL,
    analyze_channel_from_store,
};
pub use config::{ConfigCommand, ConfigError, ConfigStore, ConfigView, LegacySection};
pub use event::{
    AutoOutcome, AutoSummary, ChannelFill, CmtFitView, CmtView, EditResult, EventMagnitude,
    EventSession, EventView, FocalPlaneView, MessageView, PickItem, PickMethod, ProgressRow,
    ProgressView, Reference, RowState, RowUpdate, SCOPE_PICK_POST_S, SCOPE_PICK_PRE_S, SavedState,
    Scope, ScopeView, WindowData, WorkspaceEvent, classify_window, file_safe_id,
    nearest_station_channels, origin_unreliable, settled_count, with_all_components,
};
pub use frame::{
    AxisTick, FRAME_MAGIC, FRAME_VERSION, FrameError, FrameMeta, FreqTick, GridMeta,
    HelicorderMeta, PickMark, RowMeta, SpanMeta, TickMeta, XyMeta, decode_frame, encode_frame,
    frame_viewport_id,
};
pub use helicorder::HelicorderSpec;
pub use history::{
    HistoryAttempt, HistoryFallbackSource, HistoryOutcome, HistoryReport, HistoryStationReport,
};
pub use monitor::{
    AUTO_EVENTS_KEEP_S, ArrivalCircleItem, AutoEventItem, AutoMagnitude, AutoOrigin,
    MONITOR_MIN_INTERVAL_S, MONITOR_MIN_STATIONS, MonitorCirclesView, MonitorInstrument,
    MonitorPickItem, MonitorScanView, MonitorSettings, MonitorState, MonitorView, ReplayView,
    alert_magnitude, auto_event_item, auto_file_name, local_midnight, monitor_config,
    monitor_instruments, monitor_picks, read_auto_events, validate_replay, write_auto_event,
};
/// An automatic event's status, as [`AutoEventItem::status`] carries it.
pub use qn_pipeline::realtime::EventStatus;
pub use qn_report::Theme as ReportTheme;
/// The settings database, as [`SharedState::store`] holds it.
pub use qn_store::{Store, StoreChange, StoreError, peek};
pub use responses::{
    LEGACY_RESPONSES_META, LegacyError, LegacyMigration, RESPONSES_CODEC, RESPONSES_DB_FILENAME,
    RESPONSES_SCHEMA, RESPONSES_SECTION, RESPONSES_TABLE, ResponseEpochEntry, ResponseEpochSpan,
    ResponseImportStats, ResponseInventorySummary, ResponseLookup, ResponseOrigin, ResponseStore,
    ResponsesCodec, clear_responses, delete_response_epoch, has_response_at, import_response_paths,
    import_stationxml_str, install_responses, installed_responses, legacy_responses_path,
    lookup_response, migrate_legacy_responses, parse_seed_resp, parse_seiscomp_xml,
    parse_stationxml_responses, query_responses, responses_summary,
};
pub use saved::{ExportFormat, SavedEvent, SavedEventsView};
pub use spectro::{DEFAULT_SPECTRO_WINDOW_S, MAX_SPECTRO_WINDOW_S, MIN_SPECTRO_WINDOW_S};
pub use viewport::{
    DisplayOptions, RowKind, RowSpec, TimeWindow, ViewportId, ViewportSpec, WAVE_FILTER_ORDER,
    WaveFilter, clamp_to_now, pan_window, resolve_window, zoom_window,
};
pub use workspace::{SAME_PICK_S, Workspace, WsEvent, WsPick};

pub use service::{
    AvailableServerStation, CatalogItem, CatalogView, ChannelBufferInfo, ChannelDetailsReport,
    ChannelEventInfo, ChannelEventPickInfo, ChannelLatency, ChannelQcIssue, ChannelResponseDetails,
    ChannelSourceInfo, Engine, EngineClock, EngineCommand, EngineConfig, EngineEvent, EngineHandle,
    EngineStopped, HistoryFetchTarget, HistoryPlan, HistoryProgressView, HistorySourceCatalog,
    HistorySourceRequest, HistoryView, Inspect, LinkPhase, LinkStats, ManualClock, MseedLoadedView,
    SCOPE_VIEWPORT, SOURCE_STARTUP_TIMEOUT, StationQcIssue, fetch_fdsn_responses_for_channels,
    history_queries, is_taiwan_stream, plan_history_fetch, probe_history_region, taiwan_bhz,
    taiwan_fallback_streams, test_source_connection,
};
pub use shared::{ClockSpec, STORE_FILENAME, SharedState, TableRegistry};
pub use sources::{
    DataSourceConfig, HistorySourceOption, HistorySourceQuery, SourceConfig, SourceProtocol,
    SourceStatusView, SourceTestResult,
};
pub use stations::StationRegistry;
pub use store::{
    ChannelStore, Coverage, CoverageSpan, FetchError, FetchLimits, FetchRequest, ViewerId,
    VisibleWindow,
};

/// Package version of `qn-engine`.
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
mod tests {
    use super::version;

    #[test]
    fn version_matches_manifest() {
        assert_eq!(version(), env!("CARGO_PKG_VERSION"));
        assert!(!version().is_empty());
    }

    #[test]
    fn manifest_depends_on_backend_crates_only() {
        let manifest: toml::Value =
            toml::from_str(include_str!("../Cargo.toml")).expect("qn-engine Cargo.toml parses");
        let names = dependency_names(&manifest);

        for required in [
            "qn-core",
            "qn-mseed",
            "qn-net",
            "qn-dsp",
            "qn-magnitude",
            "qn-velocity",
            "qn-locate",
            "qn-picker",
            "qn-pipeline",
        ] {
            assert!(
                names.iter().any(|name| name == required),
                "qn-engine is missing backend crate {required}"
            );
        }

        let gui: Vec<_> = names
            .iter()
            .filter(|name| is_gui_dependency(name))
            .cloned()
            .collect();
        assert!(
            gui.is_empty(),
            "qn-engine must not list egui, wgpu, winit or tauri, found {gui:?}"
        );
    }

    fn is_gui_dependency(name: &str) -> bool {
        const FORBIDDEN: &[&str] = &["egui", "wgpu", "winit", "tauri"];
        FORBIDDEN.iter().any(|prefix| {
            name == *prefix
                || name
                    .strip_prefix(prefix)
                    .is_some_and(|rest| rest.starts_with('-') || rest.starts_with('_'))
        })
    }

    fn dependency_names(value: &toml::Value) -> Vec<String> {
        let mut names = Vec::new();
        collect_dependencies(value, &mut names);
        names
    }

    fn collect_dependencies(value: &toml::Value, names: &mut Vec<String>) {
        let Some(table) = value.as_table() else {
            return;
        };
        for (key, child) in table {
            if matches!(
                key.as_str(),
                "dependencies" | "dev-dependencies" | "build-dependencies"
            ) {
                let Some(deps) = child.as_table() else {
                    continue;
                };
                for (dep_name, spec) in deps {
                    names.push(dep_name.clone());
                    if let Some(package) = spec.get("package").and_then(toml::Value::as_str) {
                        names.push(package.to_string());
                    }
                }
            } else {
                collect_dependencies(child, names);
            }
        }
    }
}
