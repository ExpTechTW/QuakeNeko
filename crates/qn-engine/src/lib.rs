//! Application core for QuakeNeko.
//!
//! Data, time, signal processing, picking, location and magnitude live here.
//! The desktop frontend only displays what this crate returns.

pub mod assets;
mod event;
mod frame;
mod helicorder;
pub mod pyramid;
pub mod scale;
mod service;
mod spectro;
mod store;
pub mod time_axis;
mod viewport;
mod xy;

pub use event::{
    AutoOutcome, EditResult, EventSession, EventView, PickMethod, ProgressView, WindowData,
    classify_window, origin_unreliable,
};
pub use frame::{
    AxisTick, FRAME_MAGIC, FRAME_VERSION, FrameError, FrameMeta, FreqTick, GridMeta,
    HelicorderMeta, PickMark, RowMeta, SpanMeta, TickMeta, XyMeta, decode_frame, encode_frame,
};
pub use helicorder::HelicorderSpec;
pub use viewport::{
    DisplayOptions, RowKind, RowSpec, TimeWindow, ViewportId, ViewportSpec, WaveFilter,
    clamp_to_now, pan_window, resolve_window, zoom_window,
};

pub use service::{
    CatalogItem, CatalogView, ChannelLatency, Engine, EngineClock, EngineCommand, EngineConfig,
    EngineEvent, EngineHandle, EngineStopped, Inspect, LinkPhase, LinkStats, ManualClock,
    SourceConfig, is_taiwan_stream, taiwan_bhz, taiwan_fallback_streams,
};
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
