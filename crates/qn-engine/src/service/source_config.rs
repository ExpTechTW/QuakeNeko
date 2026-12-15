//! Data source configuration types and their status views.

use qn_core::Nslc;
use serde::{Deserialize, Serialize};

/// Supported waveform acquisition protocols.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceProtocol {
    #[default]
    Seedlink,
    Fdsn,
    Winston,
    Earthworm,
}

fn default_true() -> bool {
    true
}

fn default_poll_secs() -> u64 {
    10
}

/// Configurable data source supporting SeedLink, FDSN Web Services, Winston
/// Wave Server (WWS), and Earthworm WaveServerV. Multiple sources may be
/// enabled simultaneously via [`EngineCommand::ConnectSources`].
///
/// [`EngineCommand::ConnectSources`]: super::EngineCommand::ConnectSources
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataSourceConfig {
    #[serde(default)]
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub protocol: SourceProtocol,
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Endpoint: `host:port` for SeedLink / Winston / Earthworm, or base URL for FDSN.
    #[serde(default)]
    pub endpoint: String,
    /// Optional paired FDSN base URL for StationXML metadata and archive backfill.
    #[serde(default)]
    pub fdsn: String,
    /// Legacy Taiwan discovery flag (`TW.*.*.BH?` + `IU.TATO.00.BH?`, with fallback).
    #[serde(default)]
    pub discover_taiwan: bool,
    /// Comma/space-separated NSLC wildcard filter (e.g. `TW.*.*.BH?, IU.TATO.00.BH?`).
    #[serde(default)]
    pub filter: String,
    /// Live poll interval in seconds for FDSN / Winston / Earthworm sources.
    #[serde(default = "default_poll_secs")]
    pub poll_secs: u64,
    /// Whether to use the SeedLink real-time stream on a SeedLink source.
    #[serde(default = "default_true")]
    pub use_seedlink: bool,
    /// Whether to use the paired FDSN endpoint for station metadata and archive backfill.
    #[serde(default = "default_true")]
    pub use_fdsn: bool,
    /// Explicit initial stream subscription (used when neither discovery nor filter is set).
    #[serde(default)]
    pub streams: Vec<Nslc>,
}

impl DataSourceConfig {
    /// EarthScope ring server and FDSN, with Taiwan discovery.
    pub fn taiwan() -> Self {
        Self {
            id: "earthscope-tw".into(),
            name: "EarthScope".into(),
            protocol: SourceProtocol::Seedlink,
            enabled: true,
            endpoint: qn_net::DEFAULT_SEEDLINK.into(),
            fdsn: qn_net::EARTHSCOPE_FDSN.into(),
            discover_taiwan: true,
            filter: "TW.*.*.BH?, IU.TATO.00.BH?".into(),
            poll_secs: 10,
            use_seedlink: true,
            use_fdsn: true,
            streams: Vec::new(),
        }
    }

    /// Configured FDSN base URL ignoring the `use_fdsn` toggle (for probing/editing).
    pub fn configured_fdsn(&self) -> Option<&str> {
        let raw = match self.protocol {
            SourceProtocol::Fdsn => {
                if !self.endpoint.trim().is_empty() {
                    self.endpoint.trim()
                } else {
                    self.fdsn.trim()
                }
            }
            _ => self.fdsn.trim(),
        };
        (!raw.is_empty()).then_some(raw)
    }

    /// True when this SeedLink source should open a live SeedLink connection.
    /// Guarantees an enabled SeedLink source with no paired FDSN (or both flags
    /// off) still runs SeedLink instead of becoming a no-op.
    pub fn seedlink_enabled(&self) -> bool {
        if self.protocol != SourceProtocol::Seedlink {
            return false;
        }
        self.use_seedlink || self.fdsn.trim().is_empty() || !self.use_fdsn
    }

    /// True when this source should use FDSN for metadata and archive backfill.
    pub fn fdsn_enabled(&self) -> bool {
        match self.protocol {
            SourceProtocol::Fdsn => self.configured_fdsn().is_some(),
            SourceProtocol::Seedlink => self.use_fdsn && !self.fdsn.trim().is_empty(),
            SourceProtocol::Winston | SourceProtocol::Earthworm => {
                self.use_fdsn && !self.fdsn.trim().is_empty()
            }
        }
    }

    /// Effective FDSN base URL when FDSN is active on this source.
    pub fn effective_fdsn(&self) -> Option<&str> {
        self.fdsn_enabled()
            .then(|| self.configured_fdsn())
            .flatten()
    }

    /// Effective TCP `host:port` endpoint for SeedLink / Winston / Earthworm.
    pub fn effective_host(&self) -> String {
        let raw = self
            .endpoint
            .trim()
            .trim_start_matches("seedlink://")
            .trim_start_matches("slink://")
            .trim_start_matches("wws://")
            .trim_start_matches("winston://")
            .trim_start_matches("earthworm://")
            .trim_start_matches("ew://");
        if raw.is_empty() || raw.contains(':') {
            raw.to_string()
        } else {
            let port = match self.protocol {
                SourceProtocol::Seedlink => 18000,
                SourceProtocol::Winston | SourceProtocol::Earthworm => {
                    qn_net::DEFAULT_WAVESERVER_PORT
                }
                SourceProtocol::Fdsn => return raw.to_string(),
            };
            format!("{raw}:{port}")
        }
    }
}

impl From<SourceConfig> for DataSourceConfig {
    fn from(src: SourceConfig) -> Self {
        let id = src
            .name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_lowercase()
                } else {
                    '-'
                }
            })
            .collect();
        Self {
            id,
            name: src.name,
            protocol: SourceProtocol::Seedlink,
            enabled: true,
            endpoint: src.seedlink,
            fdsn: src.fdsn,
            discover_taiwan: src.discover_taiwan,
            filter: String::new(),
            poll_secs: 10,
            use_seedlink: true,
            use_fdsn: true,
            streams: src.streams,
        }
    }
}

fn is_zero(v: &usize) -> bool {
    *v == 0
}

/// Per-source connection status reported to the UI.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SourceStatusView {
    pub id: String,
    pub name: String,
    pub protocol: SourceProtocol,
    pub endpoint: String,
    pub phase: String,
    pub detail: String,
    pub channels: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub streams: Vec<String>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub available_stations: usize,
}

/// One station advertised by connected SeedLink servers (`INFO STREAMS`),
/// enriched with coordinates and site name from FDSN or the global catalog.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AvailableServerStation {
    pub net: String,
    pub sta: String,
    pub name: String,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    pub channels: Vec<String>,
    pub subscribed: bool,
}

/// Result of a one-shot connection test for any supported protocol.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SourceTestResult {
    pub ok: bool,
    pub protocol: SourceProtocol,
    pub endpoint: String,
    pub channels: usize,
    pub stations: usize,
    pub detail: String,
}

/// Where the engine connects. One source is active at a time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceConfig {
    pub name: String,
    /// SeedLink `host:port`.
    pub seedlink: String,
    /// FDSN base URL, without a trailing service path.
    pub fdsn: String,
    /// `INFO STREAMS`, then keep `TW.*.*.BH?` and `IU.TATO.00.BH?`.
    /// On failure, subscribe [`taiwan_fallback_streams`].
    ///
    /// [`taiwan_fallback_streams`]: super::taiwan_fallback_streams
    pub discover_taiwan: bool,
    /// Initial subscription when `discover_taiwan` is false.
    pub streams: Vec<Nslc>,
}

impl SourceConfig {
    /// EarthScope ring server and FDSN, with Taiwan discovery.
    pub fn taiwan() -> Self {
        Self {
            name: "EarthScope".into(),
            seedlink: qn_net::DEFAULT_SEEDLINK.into(),
            fdsn: qn_net::EARTHSCOPE_FDSN.into(),
            discover_taiwan: true,
            streams: Vec::new(),
        }
    }
}
