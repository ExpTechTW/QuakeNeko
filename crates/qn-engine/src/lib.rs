//! Application core for QuakeNeko.
//!
//! Data, time, signal processing, picking, location and magnitude live here.
//! The desktop frontend only displays what this crate returns.

pub mod assets;
mod auto;
pub mod backup;
pub mod channel_analysis;
pub mod config;
pub mod discord;
mod event;
mod frame;
pub mod global_stations;
mod helicorder;
mod history;
pub mod intensity_map;
mod memory;
mod monitor;
mod noise_model;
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
mod tsunami;
mod viewport;
pub mod waveform_io;
mod workspace;
mod xy;

#[cfg(test)]
mod live_replay;
#[cfg(test)]
mod regional_check;

pub use auto::{AutoContext, AutoWindow};
pub use channel_analysis::{
    CalibrationMode, ChannelAnalysisReport, ComponentCalibrationInfo, GDMS_COUNTS_PER_GAL,
    analyze_channel_from_store,
};
pub use config::{ConfigCommand, ConfigError, ConfigStore, ConfigView};
pub use discord::{DiscordSettings, DiscordTarget, ImageTheme, UpdateMode, WebhookConfig};
pub use event::{
    AutoOutcome, AutoSummary, ChannelFill, CmtFitView, CmtView, DepthPhasesView, EditResult,
    EventMagnitude, EventSession, EventSource, EventView, FocalPlaneView, GlobalStationsView,
    MessageView, PickItem, ProgressRow, ProgressView, Reference, RowState, RowUpdate,
    SCOPE_PICK_POST_S, SCOPE_PICK_PRE_S, SavedState, Scope, ScopeView, SourceKind, WindowData,
    WorkspaceEvent, classify_window, file_safe_id, nearest_station_channels, origin_unreliable,
    settled_count, with_all_components,
};
pub use frame::{
    FRAME_MAGIC, FRAME_VERSION, FrameError, FrameMeta, FreqTick, GridMeta, HeldFrame,
    HelicorderMeta, PickMark, RowMeta, SpanMeta, TickMeta, WelchMeta, XyCurve, XyEvent, XyMeta,
    decode_frame, encode_frame, frame_viewport_id,
};
pub use helicorder::HelicorderSpec;
pub use history::{
    HistoryAttempt, HistoryFallbackSource, HistoryOutcome, HistoryReport, HistoryStationReport,
};
pub use intensity_map::{
    INVALID_WINDOW, IntensityMapView, IntensityStatus, MAX_INTENSITY_WINDOW_S, SUPERSEDED,
    ScaleReading, StationIntensity, StationScales, WINDOW_TOO_LONG,
};
pub use memory::{DrawingMemory, EngineMemory, TableMemory};
pub use monitor::{
    ArrivalCircleItem, AutoEventFileError, AutoEventItem, AutoMagnitude, AutoOrigin,
    MONITOR_MIN_STATIONS, MonitorCirclesView, MonitorInstrument, MonitorPickItem, MonitorScanView,
    MonitorSettings, MonitorState, MonitorView, ReplayView, TeleseismItem, auto_file_name,
    find_auto_event, local_midnight, monitor_instruments, validate_replay, write_auto_event,
};
/// An automatic event's status, as [`AutoEventItem::status`] carries it.
pub use qn_pipeline::realtime::EventStatus;
pub use qn_report::Theme as ReportTheme;
/// The settings database, as [`SharedState::store`] holds it.
pub use qn_store::{Store, StoreChange, StoreError, peek};
/// What a simulation is asked to do.
pub use qn_tsunami::Request as TsunamiRequest;
pub use responses::{
    DroppedPaths, RESPONSES_CODEC, RESPONSES_SCHEMA, RESPONSES_SECTION, RESPONSES_TABLE,
    ResponseEpochEntry, ResponseEpochSpan, ResponseHit, ResponseImportStats,
    ResponseInventorySummary, ResponseLookup, ResponseMatch, ResponseOrigin, ResponseStore,
    ResponsesCodec, classify_dropped_paths, clear_responses, clear_temporary_responses,
    combined_summary_with_revision, delete_response_epoch, delete_temporary_response_epoch,
    has_response_at, import_response_paths, import_stationxml_str, import_temporary_response_paths,
    install_responses, install_temporary_responses, installed_responses,
    installed_temporary_responses, is_response_file, looks_like_response, lookup_in_stores,
    lookup_response, lookup_response_hit, parse_stationxml_responses, query_responses,
    query_temporary_responses, responses_summary, save_temporary_response_epoch,
    save_temporary_responses,
};
pub use saved::{ExportFormat, SavedEvent, SavedEventsView};
pub use spectro::{DEFAULT_SPECTRO_WINDOW_S, MAX_SPECTRO_WINDOW_S, MIN_SPECTRO_WINDOW_S};
pub use tsunami::{
    NOT_READY, Tsunami, TsunamiCatalog, TsunamiDataState, TsunamiDataView, TsunamiErrorView,
    TsunamiEtaOf, TsunamiField, TsunamiLimits, TsunamiOutcomeView, TsunamiPrefill,
    TsunamiResolution, TsunamiRunView, TsunamiState, TsunamiView, UNKNOWN_RUN,
};
pub use viewport::{
    DisplayOptions, RowKind, RowSpec, TimeWindow, ViewportId, ViewportSpec, WAVE_FILTER_ORDER,
    WaveFilter, clamp_to_now, pan_window, resolve_window, zoom_window,
};
pub use workspace::{Workspace, WsEvent, WsPick};

pub use service::{
    AvailableServerStation, CatalogItem, CatalogView, ChannelBufferInfo, ChannelDetailsReport,
    ChannelEventInfo, ChannelEventPickInfo, ChannelLatency, ChannelQcIssue, ChannelResponseDetails,
    ChannelSourceInfo, Engine, EngineClock, EngineCommand, EngineConfig, EngineEvent, EngineHandle,
    EngineStopped, HistoryFetchTarget, HistoryPlan, HistoryProgressView, HistorySourceCatalog,
    HistorySourceRequest, HistoryView, Inspect, LinkPhase, LinkStats, ManualClock, MseedLoadedView,
    StationQcIssue, fetch_fdsn_responses_for_channels, history_queries, is_taiwan_stream,
    plan_history_fetch, probe_history_region, taiwan_bhz, taiwan_fallback_streams,
    test_source_connection,
};
pub use shared::{ClockSpec, STORE_FILENAME, SharedState, TableRegistry};
pub use sources::{
    DataSourceConfig, HistorySourceOption, HistorySourceQuery, SourceProtocol, SourceStatusView,
    SourceTestResult,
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
