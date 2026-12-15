//! Data source configuration: the types, the built-in sources, and the source
//! rules, ported from the frontend (`apps/desktop/src/engine/sources.ts`).
//!
//! Everything here is pure. Nothing opens a socket or contacts a host: the
//! built-in endpoints are configuration data only.

use std::collections::HashSet;

use qn_core::Nslc;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::history::HistoryFallbackSource;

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

impl SourceProtocol {
    /// The protocol for its wire name. Case-sensitive, like the frontend's
    /// `isSourceProtocol`.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "seedlink" => Some(Self::Seedlink),
            "fdsn" => Some(Self::Fdsn),
            "winston" => Some(Self::Winston),
            "earthworm" => Some(Self::Earthworm),
            _ => None,
        }
    }

    /// Wire name, as serde writes it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Seedlink => "seedlink",
            Self::Fdsn => "fdsn",
            Self::Winston => "winston",
            Self::Earthworm => "earthworm",
        }
    }

    /// Display label, like the frontend's `protocolLabel`.
    pub fn label(self) -> &'static str {
        match self {
            Self::Seedlink => "SeedLink",
            Self::Fdsn => "FDSN",
            Self::Winston => "Winston",
            Self::Earthworm => "Earthworm",
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_poll_secs() -> u64 {
    DEFAULT_POLL_SECS
}

/// Poll interval when none is given, s.
const DEFAULT_POLL_SECS: u64 = 10;
/// Shortest poll interval normalisation keeps, s.
const MIN_POLL_SECS: f64 = 3.0;
/// Longest poll interval normalisation keeps, s.
const MAX_POLL_SECS: f64 = 300.0;

/// Configurable data source supporting SeedLink, FDSN Web Services, Winston
/// Wave Server (WWS), and Earthworm WaveServerV. Multiple sources may be
/// enabled simultaneously via [`EngineCommand::ConnectSources`].
///
/// [`EngineCommand::ConnectSources`]: crate::EngineCommand::ConnectSources
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataSourceConfig {
    #[serde(default)]
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub protocol: SourceProtocol,
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Connect this source when the app starts (enabled sources only).
    #[serde(default = "default_true")]
    pub auto_connect: bool,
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
    /// EarthScope ring server and FDSN, with Taiwan discovery. The same as
    /// [`earthscope_source`]; kept for existing callers.
    pub fn taiwan() -> Self {
        earthscope_source()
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

    /// True for a SeedLink source running on its paired FDSN only (SeedLink off).
    pub fn is_fdsn_only(&self) -> bool {
        self.protocol == SourceProtocol::Seedlink && !self.seedlink_enabled()
    }

    /// True when SeedLink and a paired FDSN URL can be toggled independently,
    /// like the frontend's `hasDualTransports`.
    pub fn has_dual_transports(&self) -> bool {
        self.protocol == SourceProtocol::Seedlink && !self.fdsn.trim().is_empty()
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
            auto_connect: true,
            endpoint: src.seedlink,
            fdsn: src.fdsn,
            discover_taiwan: src.discover_taiwan,
            filter: String::new(),
            poll_secs: DEFAULT_POLL_SECS,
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

/// Where the engine connects: one SeedLink source.
///
/// **Deprecated:** use [`DataSourceConfig`] and [`builtin_sources`]. It stays,
/// with [`EngineCommand::Connect`], until the old APIs are removed (P21 in
/// docs/STATE.md), so the desktop shell does not change. There is no
/// `#[deprecated]` attribute yet because the shell builds with warnings denied.
///
/// [`EngineCommand::Connect`]: crate::EngineCommand::Connect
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
    /// [`taiwan_fallback_streams`]: crate::taiwan_fallback_streams
    pub discover_taiwan: bool,
    /// Initial subscription when `discover_taiwan` is false.
    pub streams: Vec<Nslc>,
}

impl SourceConfig {
    /// EarthScope ring server and FDSN, with Taiwan discovery: the
    /// [`earthscope_source`] built-in.
    pub fn taiwan() -> Self {
        let builtin = earthscope_source();
        Self {
            name: builtin.name,
            seedlink: builtin.endpoint,
            fdsn: builtin.fdsn,
            discover_taiwan: builtin.discover_taiwan,
            streams: Vec::new(),
        }
    }
}

/// Source descriptor used to discover queryable stations in History mode.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistorySourceQuery {
    pub id: String,
    #[serde(default)]
    pub protocol: SourceProtocol,
    pub endpoint: String,
    #[serde(default)]
    pub filter: String,
}

/// One archive the history picker lists, like the frontend's `HistorySourceOption`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistorySourceOption {
    pub id: String,
    pub name: String,
    pub protocol: SourceProtocol,
    pub endpoint: String,
    pub filter: String,
}

/// Id of the EarthScope built-in source.
pub const EARTHSCOPE_SOURCE_ID: &str = "earthscope-tw";
/// Id of the ExpTech Studio built-in source.
pub const EXPTECH_SOURCE_ID: &str = "exptech-studio";
/// Ids of the built-in sources, which can be disabled but not deleted.
pub const BUILTIN_SOURCE_IDS: [&str; 2] = [EARTHSCOPE_SOURCE_ID, EXPTECH_SOURCE_ID];

/// The EarthScope built-in: ring server and FDSN, with Taiwan discovery.
pub fn earthscope_source() -> DataSourceConfig {
    DataSourceConfig {
        id: EARTHSCOPE_SOURCE_ID.into(),
        name: "EarthScope".into(),
        protocol: SourceProtocol::Seedlink,
        enabled: true,
        auto_connect: true,
        endpoint: qn_net::DEFAULT_SEEDLINK.into(),
        fdsn: qn_net::EARTHSCOPE_FDSN.into(),
        discover_taiwan: true,
        filter: "TW.*.*.BH?, IU.TATO.00.BH?".into(),
        poll_secs: DEFAULT_POLL_SECS,
        use_seedlink: true,
        use_fdsn: true,
        streams: Vec::new(),
    }
}

/// The ExpTech Studio built-in (configuration data; nothing here connects).
pub fn exptech_source() -> DataSourceConfig {
    DataSourceConfig {
        id: EXPTECH_SOURCE_ID.into(),
        name: "ExpTech Studio".into(),
        protocol: SourceProtocol::Seedlink,
        enabled: true,
        auto_connect: true,
        endpoint: "seedlink.exptech.dev:18000".into(),
        fdsn: "https://fdsn.exptech.dev".into(),
        discover_taiwan: false,
        filter:
            "ET.*.*.*, TW.*.*.BH?, IU.TATO.00.BH?, IU.MAJO.00.BH?, IU.GUMO.00.BH?, IU.INCN.00.BH?"
                .into(),
        poll_secs: DEFAULT_POLL_SECS,
        use_seedlink: true,
        use_fdsn: true,
        streams: Vec::new(),
    }
}

/// The built-in sources, in their default order: EarthScope, ExpTech Studio.
pub fn builtin_sources() -> Vec<DataSourceConfig> {
    vec![earthscope_source(), exptech_source()]
}

/// True for the id of a built-in source.
pub fn is_builtin_source(id: &str) -> bool {
    BUILTIN_SOURCE_IDS.contains(&id)
}

/// A trimmed string field, or `""` when it is missing or not a string.
fn str_field<'a>(raw: &'a Value, key: &str) -> &'a str {
    raw.get(key).and_then(Value::as_str).map_or("", str::trim)
}

/// JavaScript truthiness, for `Boolean(value)`.
fn js_truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|x| x != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(_) | Value::Object(_)) => true,
    }
}

/// Normalises one raw source object (for example an item of the legacy
/// `qn.sources.v1` localStorage value), like the frontend's `normalizeSource`.
///
/// Returns `None` without an endpoint. Fields of the wrong type take their
/// defaults: protocol `seedlink`, name = endpoint, id = `fallback_id`, poll
/// 10 s (rounded, clamped to 3–300 s), enabled and auto-connect on. The
/// transports are forced to a usable pair: a SeedLink source without a paired
/// FDSN streams SeedLink only, and never has both off; an FDSN source uses FDSN
/// only; Winston and Earthworm never stream SeedLink. `streams`, which the
/// frontend does not have, is kept when it parses.
pub fn normalize_source(raw: &Value, fallback_id: &str) -> Option<DataSourceConfig> {
    let protocol = raw
        .get("protocol")
        .and_then(Value::as_str)
        .and_then(SourceProtocol::from_name)
        .unwrap_or_default();
    let endpoint = str_field(raw, "endpoint");
    if endpoint.is_empty() {
        return None;
    }
    let name = match str_field(raw, "name") {
        "" => endpoint,
        name => name,
    };
    let id = match str_field(raw, "id") {
        "" => fallback_id,
        id => id,
    };
    let fdsn = str_field(raw, "fdsn");
    let filter = str_field(raw, "filter");
    // `Math.round`: halves round up.
    let poll = raw
        .get("poll_secs")
        .and_then(Value::as_f64)
        .map_or(DEFAULT_POLL_SECS as f64, |x| (x + 0.5).floor());
    let flag = |key: &str| raw.get(key).and_then(Value::as_bool);
    let mut use_seedlink = flag("use_seedlink").unwrap_or(protocol == SourceProtocol::Seedlink);
    let mut use_fdsn =
        flag("use_fdsn").unwrap_or(protocol == SourceProtocol::Fdsn || !fdsn.is_empty());
    match protocol {
        SourceProtocol::Seedlink => {
            if fdsn.is_empty() {
                use_seedlink = true;
                use_fdsn = false;
            } else if !use_seedlink && !use_fdsn {
                // An enabled SeedLink+FDSN source never has both transports
                // off; disabling the whole source is `enabled: false`.
                use_seedlink = true;
            }
        }
        SourceProtocol::Fdsn => {
            use_seedlink = false;
            use_fdsn = true;
        }
        SourceProtocol::Winston | SourceProtocol::Earthworm => {
            use_seedlink = false;
            if fdsn.is_empty() {
                use_fdsn = false;
            }
        }
    }
    let streams = raw
        .get("streams")
        .and_then(|v| serde_json::from_value::<Vec<Nslc>>(v.clone()).ok())
        .unwrap_or_default();
    Some(DataSourceConfig {
        id: id.to_string(),
        name: name.to_string(),
        protocol,
        enabled: flag("enabled").unwrap_or(true),
        auto_connect: flag("auto_connect").unwrap_or(true),
        endpoint: endpoint.to_string(),
        fdsn: fdsn.to_string(),
        discover_taiwan: js_truthy(raw.get("discover_taiwan")),
        filter: filter.to_string(),
        poll_secs: poll.clamp(MIN_POLL_SECS, MAX_POLL_SECS) as u64,
        use_seedlink,
        use_fdsn,
        streams,
    })
}

/// Normalises a whole raw source list, like the frontend's `readSources` after
/// `JSON.parse`.
///
/// - Anything but an array gives [`builtin_sources`].
/// - Item `i` (counting from 0, skipped items included) is normalised with the
///   fallback id `src-{i+1}`; items without an endpoint are dropped.
/// - A repeated id becomes `{id}-{i+1}` (once, without a second check).
/// - An empty result gives [`builtin_sources`]; otherwise
///   [`ensure_builtin_sources`] adds or adopts the built-ins.
pub fn normalize_sources(raw: &Value) -> Vec<DataSourceConfig> {
    let Some(items) = raw.as_array() else {
        return builtin_sources();
    };
    let mut seen: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    for (i, item) in items.iter().enumerate() {
        // Non-objects have no `endpoint`, so they normalise to `None`.
        let Some(mut norm) = normalize_source(item, &format!("src-{}", i + 1)) else {
            continue;
        };
        if seen.contains(&norm.id) {
            norm.id = format!("{}-{}", norm.id, i + 1);
        }
        seen.insert(norm.id.clone());
        out.push(norm);
    }
    if out.is_empty() {
        builtin_sources()
    } else {
        ensure_builtin_sources(out)
    }
}

/// Reads a stored source list (the text of the legacy `qn.sources.v1`
/// localStorage key), like the frontend's `readSources`. Missing, empty or
/// invalid JSON gives [`builtin_sources`].
pub fn sources_from_json(text: Option<&str>) -> Vec<DataSourceConfig> {
    let Some(text) = text.filter(|t| !t.is_empty()) else {
        return builtin_sources();
    };
    match serde_json::from_str::<Value>(text) {
        Ok(value) => normalize_sources(&value),
        Err(_) => builtin_sources(),
    }
}

/// Guarantees every built-in source is in the list, like the frontend's
/// `ensureBuiltinSources`. A missing built-in adopts the first non-built-in
/// entry with the same protocol and endpoint (case-insensitive), so upgrades
/// never duplicate it; otherwise it is appended.
pub fn ensure_builtin_sources(mut list: Vec<DataSourceConfig>) -> Vec<DataSourceConfig> {
    for builtin in builtin_sources() {
        if list.iter().any(|item| item.id == builtin.id) {
            continue;
        }
        let target = builtin.endpoint.to_lowercase();
        let found = list.iter().position(|item| {
            !is_builtin_source(&item.id)
                && item.protocol == builtin.protocol
                && item.endpoint.to_lowercase() == target
        });
        match found {
            Some(idx) => list[idx].id = builtin.id,
            None => list.push(builtin),
        }
    }
    list
}

/// One transport of a dual-transport source.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Transport {
    Seedlink,
    Fdsn,
}

/// Toggles SeedLink or FDSN on a dual-transport source without ever leaving
/// both off: turning off the last active transport turns the other one on.
/// Other sources are returned unchanged. Like `toggleSourceTransport`.
pub fn toggle_transport(source: &DataSourceConfig, target: Transport) -> DataSourceConfig {
    let mut out = source.clone();
    if !source.has_dual_transports() {
        return out;
    }
    match target {
        Transport::Seedlink => {
            if source.use_seedlink {
                out.use_seedlink = false;
                out.use_fdsn = true;
            } else {
                out.use_seedlink = true;
            }
        }
        Transport::Fdsn => {
            if source.use_fdsn {
                out.use_fdsn = false;
                out.use_seedlink = true;
            } else {
                out.use_fdsn = true;
            }
        }
    }
    out
}

/// Moves `from_id` to the position of `to_id` within the enabled subset,
/// keeping disabled sources where they are. Unknown or disabled ids leave the
/// list unchanged. Like `reorderEnabledSources`.
pub fn reorder_enabled_sources(
    sources: &[DataSourceConfig],
    from_id: &str,
    to_id: &str,
) -> Vec<DataSourceConfig> {
    if from_id == to_id {
        return sources.to_vec();
    }
    let mut enabled: Vec<&DataSourceConfig> = sources.iter().filter(|s| s.enabled).collect();
    let from = enabled.iter().position(|s| s.id == from_id);
    let to = enabled.iter().position(|s| s.id == to_id);
    let (Some(from), Some(to)) = (from, to) else {
        return sources.to_vec();
    };
    let moved = enabled.remove(from);
    enabled.insert(to, moved);
    let mut next = enabled.into_iter();
    sources
        .iter()
        .map(|s| {
            if s.enabled {
                next.next().unwrap_or(s).clone()
            } else {
                s.clone()
            }
        })
        .collect()
}

/// The fields of an enabled source that its connection depends on, in the
/// frontend's order.
#[derive(Serialize)]
struct SignatureEntry<'a> {
    id: &'a str,
    protocol: SourceProtocol,
    endpoint: &'a str,
    fdsn: &'a str,
    discover_taiwan: bool,
    filter: &'a str,
    poll_secs: u64,
    use_seedlink: bool,
    use_fdsn: bool,
}

/// Canonical signature of the enabled sources and their priority order, the
/// same string as the frontend's `activeSourcesSignature`. Edits to disabled
/// sources, names, `auto_connect` and `streams` do not change it.
pub fn active_signature(sources: &[DataSourceConfig]) -> String {
    let entries: Vec<SignatureEntry<'_>> = sources
        .iter()
        .filter(|s| s.enabled)
        .map(|s| SignatureEntry {
            id: &s.id,
            protocol: s.protocol,
            endpoint: &s.endpoint,
            fdsn: &s.fdsn,
            discover_taiwan: s.discover_taiwan,
            filter: &s.filter,
            poll_secs: s.poll_secs,
            use_seedlink: s.use_seedlink,
            use_fdsn: s.use_fdsn,
        })
        .collect();
    serde_json::to_string(&entries).unwrap_or_default()
}

/// The sources to connect at startup: enabled and `auto_connect`.
pub fn startup_sources(sources: &[DataSourceConfig]) -> Vec<DataSourceConfig> {
    sources
        .iter()
        .filter(|s| s.enabled && s.auto_connect)
        .cloned()
        .collect()
}

/// Id and name of a source listed as itself: `"{name} ({protocol label})"`.
fn direct_identity(s: &DataSourceConfig) -> (String, String) {
    (s.id.clone(), format!("{} ({})", s.name, s.protocol.label()))
}

/// Id and name of a source's paired FDSN: `{id}-fdsn`, `"{name} (FDSN)"`. The
/// history picker and the fallbacks share it, so a station's chosen source is
/// recognised in the fallback list.
fn paired_fdsn_identity(s: &DataSourceConfig) -> (String, String) {
    (format!("{}-fdsn", s.id), format!("{} (FDSN)", s.name))
}

/// The archives the history picker lists (decision C1 in docs/STATE.md):
/// the enabled sources with a usable archive. FDSN, Winston and Earthworm
/// sources are listed as themselves, and SeedLink sources with FDSN on
/// (`use_fdsn`) and a paired URL as their paired FDSN. Duplicates of
/// protocol, endpoint and filter keep the first. With nothing to list, the
/// built-in EarthScope source's FDSN is listed, under the id of its paired
/// FDSN, so history keys that name it survive the pruning of
/// `stations.history_selection`.
pub fn history_sources(sources: &[DataSourceConfig]) -> Vec<HistorySourceOption> {
    let mut out = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for s in sources.iter().filter(|s| s.enabled) {
        let (key, (id, name), protocol, endpoint) = match s.protocol {
            SourceProtocol::Fdsn | SourceProtocol::Winston | SourceProtocol::Earthworm => (
                format!("{}|{}|{}", s.protocol.as_str(), s.endpoint, s.filter),
                direct_identity(s),
                s.protocol,
                s.endpoint.clone(),
            ),
            SourceProtocol::Seedlink => {
                let fdsn = s.fdsn.trim();
                if fdsn.is_empty() || !s.use_fdsn {
                    continue;
                }
                (
                    format!("fdsn|{fdsn}|{}", s.filter),
                    paired_fdsn_identity(s),
                    SourceProtocol::Fdsn,
                    fdsn.to_string(),
                )
            }
        };
        if seen.insert(key) {
            out.push(HistorySourceOption {
                id,
                name,
                protocol,
                endpoint,
                filter: s.filter.clone(),
            });
        }
    }
    if out.is_empty() {
        let builtin = earthscope_source();
        let (id, name) = paired_fdsn_identity(&builtin);
        out.push(HistorySourceOption {
            id,
            name,
            protocol: SourceProtocol::Fdsn,
            endpoint: builtin.fdsn,
            filter: builtin.filter,
        });
    }
    out
}

/// The fallback sources of a history fetch: every enabled source with
/// `use_fdsn`, in configured order, named as in [`history_sources`].
/// Endpoints are trimmed; duplicates (ignoring case and trailing slashes)
/// keep the first. A station never falls back to the source it was chosen
/// from: the ids match the picker's, so the fetch skips it.
pub fn history_fallbacks(sources: &[DataSourceConfig]) -> Vec<HistoryFallbackSource> {
    let mut out = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for s in sources {
        if !s.enabled || !s.use_fdsn {
            continue;
        }
        let endpoint = if s.protocol == SourceProtocol::Fdsn {
            s.endpoint.trim()
        } else {
            s.fdsn.trim()
        };
        if endpoint.is_empty() {
            continue;
        }
        if !seen.insert(endpoint.trim_end_matches('/').to_lowercase()) {
            continue;
        }
        let (id, name) = if s.protocol == SourceProtocol::Fdsn {
            direct_identity(s)
        } else {
            paired_fdsn_identity(s)
        };
        out.push(HistoryFallbackSource {
            id,
            name,
            endpoint: endpoint.to_string(),
        });
    }
    out
}

/// The active FDSN base URLs in source priority order: each enabled source's
/// [`DataSourceConfig::effective_fdsn`], first occurrence kept (exact match).
pub fn fdsn_endpoints_in_priority<'a, I>(sources: I) -> Vec<String>
where
    I: IntoIterator<Item = &'a DataSourceConfig>,
{
    let mut urls: Vec<String> = Vec::new();
    for s in sources {
        if !s.enabled {
            continue;
        }
        if let Some(url) = s.effective_fdsn()
            && !urls.iter().any(|u| u == url)
        {
            urls.push(url.to_string());
        }
    }
    urls
}

/// The key one SeedLink TCP connection is shared under: `host:port`, trimmed
/// and lower-case.
pub(crate) fn normalize_host_key(host: &str) -> String {
    host.trim().to_ascii_lowercase()
}

/// True when a running source can keep its stream link for `b`: the same
/// protocol, transports, discovery, filter, explicit streams, poll interval and
/// effective endpoint.
pub(crate) fn same_stream_config(a: &DataSourceConfig, b: &DataSourceConfig) -> bool {
    if a.protocol != b.protocol
        || a.seedlink_enabled() != b.seedlink_enabled()
        || a.discover_taiwan != b.discover_taiwan
        || a.filter.trim() != b.filter.trim()
        || a.streams != b.streams
        || a.poll_secs != b.poll_secs
    {
        return false;
    }
    match a.protocol {
        SourceProtocol::Fdsn => a.effective_fdsn() == b.effective_fdsn(),
        SourceProtocol::Seedlink if !a.seedlink_enabled() => true,
        SourceProtocol::Seedlink | SourceProtocol::Winston | SourceProtocol::Earthworm => {
            normalize_host_key(&a.effective_host()) == normalize_host_key(&b.effective_host())
        }
    }
}

/// True when a running source can keep its FDSN client for `b`.
pub(crate) fn same_fdsn_config(a: &DataSourceConfig, b: &DataSourceConfig) -> bool {
    a.fdsn_enabled() == b.fdsn_enabled() && a.effective_fdsn() == b.effective_fdsn()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// A realistic `qn.sources.v1` localStorage value; see the fixture README.
    const FIXTURE: &str = include_str!("../tests/fixtures/sources/qn.sources.v1.json");

    /// What the frontend's `writeSources` stores.
    fn write(list: &[DataSourceConfig]) -> String {
        serde_json::to_string(list).expect("source list serialises")
    }

    fn norm(raw: Value) -> DataSourceConfig {
        let fallback = raw["id"].as_str().unwrap_or("src-custom").to_string();
        normalize_source(&raw, &fallback).expect("source has an endpoint")
    }

    fn ids(list: &[DataSourceConfig]) -> Vec<&str> {
        list.iter().map(|s| s.id.as_str()).collect()
    }

    fn winston(id: &str, filter: &str) -> DataSourceConfig {
        DataSourceConfig {
            id: id.into(),
            name: "Local WWS".into(),
            protocol: SourceProtocol::Winston,
            enabled: true,
            auto_connect: true,
            endpoint: "127.0.0.1:16022".into(),
            fdsn: String::new(),
            discover_taiwan: false,
            filter: filter.into(),
            poll_secs: 5,
            use_seedlink: false,
            use_fdsn: false,
            streams: Vec::new(),
        }
    }

    // sources.test.ts: "defaults to EarthScope Taiwan + ExpTech Studio when
    // storage is missing or invalid".
    #[test]
    fn defaults_to_builtins_when_storage_is_missing_or_invalid() {
        assert_eq!(sources_from_json(None), builtin_sources());
        assert_eq!(sources_from_json(Some("{")), builtin_sources());
        assert_eq!(sources_from_json(Some("")), builtin_sources());
        assert_eq!(sources_from_json(Some("{}")), builtin_sources());
        assert_eq!(sources_from_json(Some("[]")), builtin_sources());
        assert_eq!(
            sources_from_json(Some(r#"[{"name":"no endpoint"}, 3, null]"#)),
            builtin_sources()
        );
        assert!(is_builtin_source(EARTHSCOPE_SOURCE_ID));
        assert!(is_builtin_source(EXPTECH_SOURCE_ID));
        assert!(!is_builtin_source("src-custom"));
    }

    #[test]
    fn builtins_match_the_frontend_defaults() {
        let [earthscope, exptech]: [DataSourceConfig; 2] =
            builtin_sources().try_into().expect("two built-ins");
        assert_eq!(earthscope.id, "earthscope-tw");
        assert_eq!(earthscope.name, "EarthScope");
        assert_eq!(earthscope.endpoint, "rtserve.earthscope.org:18000");
        assert_eq!(earthscope.fdsn, "https://service.earthscope.org");
        assert!(earthscope.discover_taiwan);
        assert_eq!(earthscope.filter, "TW.*.*.BH?, IU.TATO.00.BH?");
        assert_eq!(exptech.id, "exptech-studio");
        assert_eq!(exptech.name, "ExpTech Studio");
        assert_eq!(exptech.endpoint, "seedlink.exptech.dev:18000");
        assert_eq!(exptech.fdsn, "https://fdsn.exptech.dev");
        assert!(!exptech.discover_taiwan);
        for s in [&earthscope, &exptech] {
            assert_eq!(s.protocol, SourceProtocol::Seedlink);
            assert!(s.enabled && s.auto_connect && s.use_seedlink && s.use_fdsn);
            assert_eq!(s.poll_secs, 10);
            // Already normalised.
            assert_eq!(
                normalize_source(&serde_json::to_value(s).expect("json"), "x").as_ref(),
                Some(s)
            );
        }
        assert_eq!(DataSourceConfig::taiwan(), earthscope);
    }

    // sources.test.ts: "adopts existing ExpTech Studio without duplicating and
    // preserves disabled state".
    #[test]
    fn adopts_existing_exptech_without_duplicating_and_preserves_disabled_state() {
        let manual = norm(json!({
            "id": "src-manual-exptech",
            "name": "ExpTech Studio",
            "protocol": "seedlink",
            "endpoint": "seedlink.exptech.dev:18000",
            "fdsn": "https://fdsn.exptech.dev",
        }));
        let text = write(&[
            DataSourceConfig {
                enabled: false,
                ..earthscope_source()
            },
            manual,
        ]);
        let back = sources_from_json(Some(&text));
        assert_eq!(back.len(), 2);
        assert_eq!(back[0].id, "earthscope-tw");
        assert!(!back[0].enabled);
        assert!(back[0].auto_connect);
        assert_eq!(back[1].id, "exptech-studio");
        assert_eq!(back[1].fdsn, "https://fdsn.exptech.dev");
        assert!(is_builtin_source(&back[1].id));
    }

    #[test]
    fn adoption_ignores_endpoint_case_but_not_protocol() {
        let upper = norm(json!({"id": "mine", "endpoint": "SEEDLINK.ExpTech.dev:18000"}));
        let back = ensure_builtin_sources(vec![upper]);
        assert_eq!(ids(&back), ["exptech-studio", "earthscope-tw"]);
        assert_eq!(back[0].endpoint, "SEEDLINK.ExpTech.dev:18000");

        // An FDSN source with the same endpoint is not adopted.
        let fdsn = norm(json!({
            "id": "fdsn-copy", "protocol": "fdsn", "endpoint": "rtserve.earthscope.org:18000"
        }));
        let back = ensure_builtin_sources(vec![fdsn]);
        assert_eq!(ids(&back), ["fdsn-copy", "earthscope-tw", "exptech-studio"]);

        // A present built-in is never duplicated or adopted again.
        let back = ensure_builtin_sources(vec![
            exptech_source(),
            norm(json!({"id": "other", "endpoint": "seedlink.exptech.dev:18000"})),
        ]);
        assert_eq!(ids(&back), ["exptech-studio", "other", "earthscope-tw"]);
    }

    // sources.test.ts: "persists auto_connect and filters startup sources by
    // enabled && auto_connect".
    #[test]
    fn persists_auto_connect_and_filters_startup_sources() {
        let text = write(&[
            earthscope_source(),
            DataSourceConfig {
                auto_connect: false,
                ..exptech_source()
            },
            norm(json!({
                "id": "disabled-auto",
                "name": "Disabled",
                "protocol": "seedlink",
                "enabled": false,
                "auto_connect": true,
                "endpoint": "127.0.0.1:18000",
            })),
        ]);
        let back = sources_from_json(Some(&text));
        assert!(!back[1].auto_connect);
        assert_eq!(ids(&startup_sources(&back)), ["earthscope-tw"]);
    }

    // sources.test.ts: "round-trips multiple protocols, preserves built-ins,
    // and clamps poll interval".
    #[test]
    fn round_trips_multiple_protocols_preserves_builtins_and_clamps_poll() {
        let list = [
            earthscope_source(),
            exptech_source(),
            norm(json!({
                "id": "geofon",
                "name": "GEOFON",
                "protocol": "seedlink",
                "endpoint": "geofon.gfz-potsdam.de:18000",
                "fdsn": "https://geofon.gfz-potsdam.de",
                "filter": "GE.*.*.BHZ",
            })),
            norm(json!({
                "id": "wws",
                "name": "Local WWS",
                "protocol": "winston",
                "endpoint": "127.0.0.1:16022",
                "poll_secs": 1,
            })),
        ];
        let back = sources_from_json(Some(&write(&list)));
        assert_eq!(back.len(), 4);
        assert_eq!(back, list);
        assert_eq!(back[3].poll_secs, 3);
        assert!(!is_builtin_source(&back[2].id));
    }

    #[test]
    fn normalises_defaults_trims_and_rejects_missing_endpoints() {
        assert_eq!(normalize_source(&json!({"name": "x"}), "f"), None);
        assert_eq!(normalize_source(&json!({"endpoint": "   "}), "f"), None);
        assert_eq!(normalize_source(&json!({"endpoint": 5}), "f"), None);
        assert_eq!(normalize_source(&json!("host:1"), "f"), None);

        let s = normalize_source(
            &json!({
                "id": "  ",
                "name": "",
                "protocol": "SeedLink",
                "endpoint": "  host:18000 ",
                "fdsn": "  https://f.example  ",
                "filter": " TW.*.*.BHZ ",
                "poll_secs": "fast",
                "enabled": "yes",
                "auto_connect": 0,
                "discover_taiwan": "true",
            }),
            "src-7",
        )
        .expect("endpoint");
        assert_eq!(s.id, "src-7");
        assert_eq!(s.name, "host:18000");
        assert_eq!(s.protocol, SourceProtocol::Seedlink, "unknown protocol");
        assert_eq!(s.endpoint, "host:18000");
        assert_eq!(s.fdsn, "https://f.example");
        assert_eq!(s.filter, "TW.*.*.BHZ");
        assert_eq!(s.poll_secs, 10);
        assert!(s.enabled && s.auto_connect, "non-booleans take the default");
        assert!(s.discover_taiwan, "JavaScript truthiness");
        assert!(s.use_seedlink && s.use_fdsn);
        assert!(s.streams.is_empty());

        let poll = |p: Value| norm(json!({"endpoint": "h:1", "poll_secs": p})).poll_secs;
        assert_eq!(poll(json!(2.5)), 3);
        assert_eq!(poll(json!(10.4)), 10);
        assert_eq!(poll(json!(10.5)), 11);
        assert_eq!(poll(json!(-40)), 3);
        assert_eq!(poll(json!(300.4)), 300);
        assert_eq!(poll(json!(1e9)), 300);

        let truthy =
            |v: Value| norm(json!({"endpoint": "h:1", "discover_taiwan": v})).discover_taiwan;
        assert!(!truthy(json!(0)));
        assert!(!truthy(json!("")));
        assert!(!truthy(Value::Null));
        assert!(truthy(json!(1)));
        assert!(truthy(json!([])));

        let nslc = Nslc::new("TW", "NACB", "", "BHZ");
        let kept = norm(json!({"endpoint": "h:1", "streams": [nslc]}));
        assert_eq!(kept.streams, vec![nslc]);
        let bad = norm(json!({"endpoint": "h:1", "streams": "TW.NACB..BHZ"}));
        assert!(bad.streams.is_empty());
    }

    #[test]
    fn normalisation_forces_a_usable_transport_pair() {
        let t = |raw: Value| {
            let s = norm(raw);
            (s.use_seedlink, s.use_fdsn)
        };
        // SeedLink without FDSN: SeedLink only, whatever the flags say.
        assert_eq!(
            t(json!({"endpoint": "h:1", "use_seedlink": false, "use_fdsn": true})),
            (true, false)
        );
        // SeedLink with FDSN: never both off; either one alone is kept.
        let sl = |a: bool, b: bool| {
            t(json!({"endpoint": "h:1", "fdsn": "https://f", "use_seedlink": a, "use_fdsn": b}))
        };
        assert_eq!(sl(false, false), (true, false));
        assert_eq!(sl(false, true), (false, true));
        assert_eq!(sl(true, false), (true, false));
        assert_eq!(
            t(json!({"endpoint": "h:1", "fdsn": "https://f"})),
            (true, true)
        );
        // FDSN: FDSN only.
        assert_eq!(
            t(
                json!({"protocol": "fdsn", "endpoint": "https://f", "use_seedlink": true, "use_fdsn": false})
            ),
            (false, true)
        );
        // Winston / Earthworm: never SeedLink; FDSN only with a paired URL.
        assert_eq!(
            t(json!({"protocol": "winston", "endpoint": "h:1", "use_fdsn": true})),
            (false, false)
        );
        assert_eq!(
            t(json!({"protocol": "earthworm", "endpoint": "h:1", "fdsn": "https://f"})),
            (false, true)
        );
        assert_eq!(
            t(
                json!({"protocol": "earthworm", "endpoint": "h:1", "fdsn": "https://f", "use_fdsn": false})
            ),
            (false, false)
        );
    }

    #[test]
    fn deduplicates_ids_with_the_raw_item_index() {
        let back = normalize_sources(&json!([
            {"id": "a", "endpoint": "h:1"},
            {"endpoint": ""},
            {"id": "a", "endpoint": "h:2"},
            "junk",
            {"endpoint": "h:3"},
            {"id": "a", "endpoint": "h:4"},
        ]));
        assert_eq!(
            ids(&back),
            [
                "a",
                "a-3",
                "src-5",
                "a-6",
                "earthscope-tw",
                "exptech-studio"
            ]
        );
        // The suffix is applied once, without a second check, as in the frontend.
        let back = normalize_sources(&json!([
            {"id": "b-2", "endpoint": "h:1"},
            {"id": "b", "endpoint": "h:2"},
            {"id": "b", "endpoint": "h:3"},
        ]));
        assert_eq!(&ids(&back)[..3], ["b-2", "b", "b-3"]);
    }

    // sources.test.ts: "extracts historical query sources from FDSN,
    // WaveServer, and paired SeedLink".
    #[test]
    fn extracts_history_sources_from_fdsn_waveserver_and_paired_seedlink() {
        let list = [
            earthscope_source(),
            winston("wws", "TW.*.*.BHZ"),
            DataSourceConfig {
                id: "sl-nofdsn".into(),
                name: "Bare SeedLink".into(),
                endpoint: "127.0.0.1:18000".into(),
                fdsn: String::new(),
                discover_taiwan: false,
                filter: String::new(),
                use_fdsn: false,
                ..earthscope_source()
            },
        ];
        let history = history_sources(&list);
        let got: Vec<(SourceProtocol, &str)> = history
            .iter()
            .map(|h| (h.protocol, h.endpoint.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                (SourceProtocol::Fdsn, "https://service.earthscope.org"),
                (SourceProtocol::Winston, "127.0.0.1:16022"),
            ]
        );
        assert_eq!(history[0].id, "earthscope-tw-fdsn");
        assert_eq!(history[0].name, "EarthScope (FDSN)");
        assert_eq!(history[1].id, "wws");
        assert_eq!(history[1].name, "Local WWS (Winston)");
        assert_eq!(history[1].filter, "TW.*.*.BHZ");
    }

    // Decision C1 (docs/STATE.md D11): only enabled sources with a usable
    // archive are listed.
    #[test]
    fn history_sources_leave_out_disabled_and_fdsn_off_sources() {
        let list = [
            DataSourceConfig {
                id: "off".into(),
                name: "Off".into(),
                enabled: false,
                fdsn: "https://off.example".into(),
                ..earthscope_source()
            },
            DataSourceConfig {
                id: "sl-only".into(),
                name: "SL only".into(),
                use_fdsn: false,
                fdsn: "https://sl.example".into(),
                ..earthscope_source()
            },
            DataSourceConfig {
                enabled: false,
                ..winston("wws-off", "")
            },
            DataSourceConfig {
                id: "geofon".into(),
                name: "GEOFON".into(),
                protocol: SourceProtocol::Fdsn,
                endpoint: "https://geofon.example".into(),
                fdsn: String::new(),
                use_seedlink: false,
                ..earthscope_source()
            },
            // A Winston source is an archive itself, FDSN off or not.
            winston("wws", ""),
        ];
        let ids: Vec<String> = history_sources(&list).into_iter().map(|h| h.id).collect();
        assert_eq!(ids, ["geofon", "wws"]);
    }

    #[test]
    fn history_sources_dedupe_and_fall_back_to_earthscope() {
        let bare = DataSourceConfig {
            fdsn: String::new(),
            ..earthscope_source()
        };
        let fallback = [HistorySourceOption {
            id: "earthscope-tw-fdsn".into(),
            name: "EarthScope (FDSN)".into(),
            protocol: SourceProtocol::Fdsn,
            endpoint: "https://service.earthscope.org".into(),
            filter: "TW.*.*.BH?, IU.TATO.00.BH?".into(),
        }];
        assert_eq!(history_sources(&[bare]), fallback);
        // Every source disabled: the built-in EarthScope archive, under the
        // id its history keys use.
        let all_off: Vec<DataSourceConfig> = builtin_sources()
            .into_iter()
            .map(|s| DataSourceConfig {
                enabled: false,
                ..s
            })
            .collect();
        assert_eq!(history_sources(&all_off), fallback);
        // Same protocol, endpoint and filter: kept once. Another filter: kept.
        let list = [
            winston("a", ""),
            winston("b", ""),
            winston("c", "TW.*.*.BHZ"),
            DataSourceConfig {
                id: "copy".into(),
                fdsn: " https://service.earthscope.org ".into(),
                ..earthscope_source()
            },
            earthscope_source(),
        ];
        assert_eq!(
            history_sources(&list)
                .iter()
                .map(|h| h.id.as_str())
                .collect::<Vec<_>>(),
            ["a", "c", "copy-fdsn"]
        );
    }

    // sources.test.ts: "lists enabled FDSN sources in configured order as
    // history fallbacks".
    #[test]
    fn lists_enabled_fdsn_sources_in_configured_order_as_history_fallbacks() {
        let base = earthscope_source();
        let list = [
            exptech_source(),
            DataSourceConfig {
                id: "off".into(),
                name: "Off".into(),
                enabled: false,
                fdsn: "https://off.example".into(),
                ..base.clone()
            },
            DataSourceConfig {
                id: "sl-only".into(),
                name: "SL only".into(),
                use_fdsn: false,
                fdsn: "https://sl.example".into(),
                ..base.clone()
            },
            DataSourceConfig {
                id: "geofon".into(),
                name: "GEOFON".into(),
                protocol: SourceProtocol::Fdsn,
                endpoint: " https://geofon.example/ ".into(),
                fdsn: String::new(),
                use_seedlink: false,
                ..base.clone()
            },
            base.clone(),
            // Same FDSN as EarthScope with a trailing slash: kept once.
            DataSourceConfig {
                id: "earthscope-copy".into(),
                fdsn: "https://SERVICE.earthscope.org/".into(),
                ..base.clone()
            },
            DataSourceConfig {
                id: "ws".into(),
                name: "Winston".into(),
                protocol: SourceProtocol::Winston,
                endpoint: "127.0.0.1:16022".into(),
                fdsn: String::new(),
                use_seedlink: false,
                use_fdsn: false,
                ..base.clone()
            },
        ];
        let fallback = |id: &str, name: &str, endpoint: &str| HistoryFallbackSource {
            id: id.into(),
            name: name.into(),
            endpoint: endpoint.into(),
        };
        assert_eq!(
            history_fallbacks(&list),
            [
                fallback(
                    "exptech-studio-fdsn",
                    "ExpTech Studio (FDSN)",
                    "https://fdsn.exptech.dev"
                ),
                fallback("geofon", "GEOFON (FDSN)", "https://geofon.example/"),
                fallback(
                    "earthscope-tw-fdsn",
                    "EarthScope (FDSN)",
                    "https://service.earthscope.org"
                ),
            ]
        );
        // The ids match the history picker's, so a station's chosen source is
        // recognised in the fallback list.
        let picker: Vec<String> = history_sources(&list).into_iter().map(|h| h.id).collect();
        assert!(picker.contains(&"exptech-studio-fdsn".to_string()));
        assert!(picker.contains(&"earthscope-tw-fdsn".to_string()));
    }

    // sources.test.ts: "toggles SeedLink/FDSN independently without ever
    // turning both off".
    #[test]
    fn toggles_seedlink_and_fdsn_without_turning_both_off() {
        let both = exptech_source();
        assert!(both.use_seedlink && both.use_fdsn);

        let fdsn_only = toggle_transport(&both, Transport::Seedlink);
        assert!(!fdsn_only.use_seedlink && fdsn_only.use_fdsn);

        // Turning off FDSN when SeedLink is already off flips to SeedLink only.
        let sl_only = toggle_transport(&fdsn_only, Transport::Fdsn);
        assert!(sl_only.use_seedlink && !sl_only.use_fdsn);

        // Turning off SeedLink when FDSN is off flips back to FDSN only.
        let back_fdsn = toggle_transport(&sl_only, Transport::Seedlink);
        assert!(!back_fdsn.use_seedlink && back_fdsn.use_fdsn);

        // Turning on SeedLink while FDSN is on re-enables both.
        let both_again = toggle_transport(&back_fdsn, Transport::Seedlink);
        assert!(both_again.use_seedlink && both_again.use_fdsn);

        // Turning FDSN back on from SeedLink only.
        let fdsn_on = toggle_transport(&sl_only, Transport::Fdsn);
        assert!(fdsn_on.use_seedlink && fdsn_on.use_fdsn);

        // Sources without dual transports are returned unchanged.
        let single = DataSourceConfig {
            fdsn: "  ".into(),
            ..exptech_source()
        };
        assert!(!single.has_dual_transports());
        assert_eq!(toggle_transport(&single, Transport::Seedlink), single);
        let ws = winston("ws", "");
        assert_eq!(toggle_transport(&ws, Transport::Fdsn), ws);
    }

    // sources.test.ts: "reorders enabled sources for FDSN priority and ignores
    // disabled/auto_connect in active signature".
    #[test]
    fn reorders_enabled_sources_and_signature_ignores_disabled_and_auto_connect() {
        let base = vec![
            earthscope_source(),
            exptech_source(),
            norm(json!({
                "id": "disabled-one",
                "name": "Disabled",
                "protocol": "seedlink",
                "enabled": false,
                "endpoint": "127.0.0.1:18000",
            })),
        ];
        let reordered = reorder_enabled_sources(&base, "exptech-studio", "earthscope-tw");
        assert_eq!(
            ids(&reordered),
            ["exptech-studio", "earthscope-tw", "disabled-one"]
        );
        assert_ne!(active_signature(&reordered), active_signature(&base));

        // Editing a disabled source or toggling auto_connect does not alter it.
        let tweaked: Vec<DataSourceConfig> = base
            .iter()
            .map(|s| {
                if s.id == "disabled-one" {
                    DataSourceConfig {
                        name: "Renamed".into(),
                        endpoint: "127.0.0.1:18001".into(),
                        ..s.clone()
                    }
                } else {
                    DataSourceConfig {
                        auto_connect: false,
                        ..s.clone()
                    }
                }
            })
            .collect();
        assert_eq!(active_signature(&tweaked), active_signature(&base));
    }

    #[test]
    fn reorder_keeps_disabled_positions_and_ignores_unknown_ids() {
        let off = |id: &str| DataSourceConfig {
            id: id.into(),
            enabled: false,
            ..winston(id, "")
        };
        let on = |id: &str| winston(id, "");
        let list = vec![on("a"), off("x"), on("b"), on("c"), off("y")];
        assert_eq!(
            ids(&reorder_enabled_sources(&list, "c", "a")),
            ["c", "x", "a", "b", "y"]
        );
        assert_eq!(
            ids(&reorder_enabled_sources(&list, "a", "c")),
            ["b", "x", "c", "a", "y"]
        );
        for (from, to) in [("a", "a"), ("a", "x"), ("nope", "b"), ("y", "a")] {
            assert_eq!(
                reorder_enabled_sources(&list, from, to),
                list,
                "{from}->{to}"
            );
        }
    }

    #[test]
    fn active_signature_is_the_frontend_string() {
        let expected = concat!(
            r#"[{"id":"earthscope-tw","protocol":"seedlink","endpoint":"rtserve.earthscope.org:18000","#,
            r#""fdsn":"https://service.earthscope.org","discover_taiwan":true,"#,
            r#""filter":"TW.*.*.BH?, IU.TATO.00.BH?","poll_secs":10,"use_seedlink":true,"use_fdsn":true},"#,
            r#"{"id":"exptech-studio","protocol":"seedlink","endpoint":"seedlink.exptech.dev:18000","#,
            r#""fdsn":"https://fdsn.exptech.dev","discover_taiwan":false,"#,
            r#""filter":"ET.*.*.*, TW.*.*.BH?, IU.TATO.00.BH?, IU.MAJO.00.BH?, IU.GUMO.00.BH?, IU.INCN.00.BH?","#,
            r#""poll_secs":10,"use_seedlink":true,"use_fdsn":true}]"#,
        );
        assert_eq!(active_signature(&builtin_sources()), expected);
        assert_eq!(active_signature(&[]), "[]");
        // Names and explicit streams are not part of it; transports are.
        let mut renamed = builtin_sources();
        renamed[0].name = "Other".into();
        renamed[0].streams = vec![Nslc::new("TW", "NACB", "", "BHZ")];
        assert_eq!(active_signature(&renamed), expected);
        let toggled = vec![
            toggle_transport(&earthscope_source(), Transport::Seedlink),
            exptech_source(),
        ];
        assert_ne!(active_signature(&toggled), expected);
    }

    #[test]
    fn fdsn_endpoints_follow_priority_order() {
        let list = vec![
            earthscope_source(),
            DataSourceConfig {
                use_fdsn: false,
                ..exptech_source()
            },
            DataSourceConfig {
                id: "off".into(),
                enabled: false,
                fdsn: "https://off.example".into(),
                ..earthscope_source()
            },
            DataSourceConfig {
                id: "geofon".into(),
                protocol: SourceProtocol::Fdsn,
                endpoint: " https://geofon.example ".into(),
                fdsn: String::new(),
                ..earthscope_source()
            },
            DataSourceConfig {
                id: "dup".into(),
                fdsn: "https://service.earthscope.org".into(),
                ..earthscope_source()
            },
            DataSourceConfig {
                fdsn: "https://ws-meta.example".into(),
                use_fdsn: true,
                ..winston("ws", "")
            },
            winston("ws-bare", ""),
        ];
        assert_eq!(
            fdsn_endpoints_in_priority(&list),
            [
                "https://service.earthscope.org",
                "https://geofon.example",
                "https://ws-meta.example",
            ]
        );
        // Reordering the enabled sources reorders the priority.
        let reordered = reorder_enabled_sources(&list, "geofon", "earthscope-tw");
        assert_eq!(
            fdsn_endpoints_in_priority(&reordered)[..2],
            ["https://geofon.example", "https://service.earthscope.org"]
        );
        // The same list from the running set (references) gives the same result.
        assert_eq!(
            fdsn_endpoints_in_priority(list.iter()),
            fdsn_endpoints_in_priority(&list)
        );
        assert!(fdsn_endpoints_in_priority(&[]).is_empty());
    }

    #[test]
    fn stream_and_fdsn_comparison_use_effective_values() {
        let a = earthscope_source();
        let b = DataSourceConfig {
            name: "Renamed".into(),
            auto_connect: false,
            endpoint: " RTSERVE.earthscope.org:18000 ".into(),
            filter: format!(" {} ", a.filter),
            ..a.clone()
        };
        assert!(same_stream_config(&a, &b));
        assert!(same_fdsn_config(&a, &b));
        let other_host = DataSourceConfig {
            endpoint: "other:18000".into(),
            ..a.clone()
        };
        assert!(!same_stream_config(&a, &other_host));
        let fdsn_off = DataSourceConfig {
            use_fdsn: false,
            ..a.clone()
        };
        assert!(same_stream_config(&a, &fdsn_off));
        assert!(!same_fdsn_config(&a, &fdsn_off));
        // An FDSN-only SeedLink source ignores its SeedLink host.
        let fdsn_only = toggle_transport(&a, Transport::Seedlink);
        assert!(fdsn_only.is_fdsn_only());
        let moved = DataSourceConfig {
            endpoint: "elsewhere:18000".into(),
            ..fdsn_only.clone()
        };
        assert!(same_stream_config(&fdsn_only, &moved));
        assert_eq!(
            normalize_host_key(" Host.Example:18000 "),
            "host.example:18000"
        );
    }

    #[test]
    fn legacy_json_without_auto_connect_defaults_to_on() {
        let s: DataSourceConfig =
            serde_json::from_str(r#"{"name":"Old","endpoint":"h:1"}"#).expect("parses");
        assert!(s.enabled && s.auto_connect && s.use_seedlink && s.use_fdsn);
        assert_eq!(s.poll_secs, 10);
        assert_eq!(s.protocol, SourceProtocol::Seedlink);
        let off: DataSourceConfig =
            serde_json::from_str(r#"{"name":"Old","endpoint":"h:1","auto_connect":false}"#)
                .expect("parses");
        assert!(!off.auto_connect);
    }

    #[test]
    fn deprecated_source_config_maps_to_the_earthscope_builtin() {
        let legacy = SourceConfig::taiwan();
        let builtin = earthscope_source();
        assert_eq!(legacy.name, builtin.name);
        assert_eq!(legacy.seedlink, builtin.endpoint);
        assert_eq!(legacy.fdsn, builtin.fdsn);
        assert!(legacy.discover_taiwan);
        let converted = DataSourceConfig::from(legacy);
        assert_eq!(converted.id, "earthscope");
        assert!(converted.enabled && converted.auto_connect);
        assert!(converted.filter.is_empty());
    }

    #[test]
    fn protocol_names_and_labels() {
        for p in [
            SourceProtocol::Seedlink,
            SourceProtocol::Fdsn,
            SourceProtocol::Winston,
            SourceProtocol::Earthworm,
        ] {
            assert_eq!(SourceProtocol::from_name(p.as_str()), Some(p));
            assert_eq!(
                serde_json::to_value(p).expect("json"),
                Value::String(p.as_str().into())
            );
        }
        assert_eq!(SourceProtocol::from_name("FDSN"), None);
        assert_eq!(
            [
                SourceProtocol::Seedlink,
                SourceProtocol::Fdsn,
                SourceProtocol::Winston,
                SourceProtocol::Earthworm
            ]
            .map(SourceProtocol::label),
            ["SeedLink", "FDSN", "Winston", "Earthworm"]
        );
    }

    #[test]
    fn golden_local_storage_value_round_trips_with_auto_connect() {
        let parsed: Vec<DataSourceConfig> =
            serde_json::from_str(FIXTURE).expect("fixture deserialises");
        assert_eq!(
            ids(&parsed),
            [
                "earthscope-tw",
                "exptech-studio",
                "src-geofon-gfz-2kq-1",
                "src-geonet-nz-fdsn-5yd-2",
                "src-local-winston-wws-9c1-3",
            ]
        );
        assert_eq!(
            parsed.iter().map(|s| s.auto_connect).collect::<Vec<_>>(),
            [true, false, true, false, false]
        );

        // Serialise and read back: nothing lost.
        let text = write(&parsed);
        let again: Vec<DataSourceConfig> = serde_json::from_str(&text).expect("round trip");
        assert_eq!(again, parsed);

        // Every field of the stored value comes back with the same value; the
        // only addition is the Rust-only `streams`.
        let stored: Value = serde_json::from_str(FIXTURE).expect("json");
        let written: Value = serde_json::from_str(&text).expect("json");
        let (Value::Array(stored), Value::Array(written)) = (&stored, &written) else {
            panic!("both are arrays");
        };
        for (item, out) in stored.iter().zip(written) {
            let (Value::Object(item), Value::Object(out)) = (item, out) else {
                panic!("items are objects");
            };
            for (key, value) in item {
                assert_eq!(out.get(key), Some(value), "{key}");
            }
            let extra: Vec<&String> = out.keys().filter(|k| !item.contains_key(*k)).collect();
            assert_eq!(extra, ["streams"]);
        }

        // The stored value is already normalised, with both built-ins.
        assert_eq!(sources_from_json(Some(FIXTURE)), parsed);
        assert_eq!(normalize_sources(&Value::Array(stored.clone())), parsed);
    }

    #[test]
    fn golden_local_storage_value_derived_lists() {
        let parsed = sources_from_json(Some(FIXTURE));
        assert_eq!(
            ids(&startup_sources(&parsed)),
            ["earthscope-tw", "src-geofon-gfz-2kq-1"]
        );
        assert!(parsed[2].is_fdsn_only());
        assert_eq!(
            fdsn_endpoints_in_priority(&parsed),
            [
                "https://service.earthscope.org",
                "https://fdsn.exptech.dev",
                "https://geofon.gfz-potsdam.de",
            ]
        );
        assert_eq!(
            history_fallbacks(&parsed)
                .iter()
                .map(|f| f.id.as_str())
                .collect::<Vec<_>>(),
            [
                "earthscope-tw-fdsn",
                "exptech-studio-fdsn",
                "src-geofon-gfz-2kq-1-fdsn",
            ]
        );
        // The picker leaves out the disabled GeoNet source (decision C1).
        assert_eq!(
            history_sources(&parsed)
                .iter()
                .map(|h| h.name.as_str())
                .collect::<Vec<_>>(),
            [
                "EarthScope (FDSN)",
                "ExpTech Studio (FDSN)",
                "GEOFON (GFZ) (FDSN)",
                "Local Winston (WWS) (Winston)",
            ]
        );
    }
}
