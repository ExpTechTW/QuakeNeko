//! User configuration: a TOML file in the platform config directory.
//!
//! Every section is `#[serde(default)]`, so partial or older files load and unknown
//! fields are ignored. Saving is atomic (temporary file + rename). The dock layout is
//! kept separately in `layout.json` next to `config.toml`.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use anyhow::Context;
use qn_core::Nslc;
use serde::{Deserialize, Serialize};

use crate::backend::{
    DataSource, FdsnProvider, LocateOptions, PickMethod, PickParams, SeedLinkServer,
    TAIWAN_SEEDLINK_HOST, TAIWAN_SEEDLINK_PORT, TAIWAN_SOURCE_NAME, default_fdsn_providers,
    default_seedlink_servers, taiwan_seedlink,
};
use crate::i18n::Lang;
use crate::timefmt::TimeZoneChoice;

/// The current config schema version.
pub const CONFIG_VERSION: u32 = 5;

/// An sRGB colour with alpha, stored as `#rrggbb` or `#rrggbbaa`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Rgba(pub [u8; 4]);

impl Rgba {
    /// An opaque colour.
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Rgba([r, g, b, 255])
    }

    /// A colour with alpha.
    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Rgba([r, g, b, a])
    }

    /// Parses `#rgb`, `#rrggbb` or `#rrggbbaa` (the `#` is optional).
    pub fn parse(s: &str) -> Option<Self> {
        let h = s.trim().trim_start_matches('#');
        let byte = |i: usize| u8::from_str_radix(h.get(i..i + 2)?, 16).ok();
        match h.len() {
            3 => {
                let v: Vec<u8> = h
                    .chars()
                    .map(|c| c.to_digit(16).map(|d| d as u8 * 17))
                    .collect::<Option<_>>()?;
                Some(Rgba::rgb(v[0], v[1], v[2]))
            }
            6 => Some(Rgba::rgb(byte(0)?, byte(2)?, byte(4)?)),
            8 => Some(Rgba([byte(0)?, byte(2)?, byte(4)?, byte(6)?])),
            _ => None,
        }
    }

    /// As an egui colour.
    pub fn to_color32(self) -> egui::Color32 {
        let [r, g, b, a] = self.0;
        egui::Color32::from_rgba_unmultiplied(r, g, b, a)
    }

    /// From an egui colour.
    pub fn from_color32(c: egui::Color32) -> Self {
        Rgba(c.to_srgba_unmultiplied())
    }
}

impl fmt::Display for Rgba {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [r, g, b, a] = self.0;
        if a == 255 {
            write!(f, "#{r:02x}{g:02x}{b:02x}")
        } else {
            write!(f, "#{r:02x}{g:02x}{b:02x}{a:02x}")
        }
    }
}

impl Serialize for Rgba {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for Rgba {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Rgba::parse(&s).ok_or_else(|| serde::de::Error::custom(format!("invalid colour {s:?}")))
    }
}

/// The whole configuration.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Schema version (0 = written before versioning, or an empty file).
    pub version: u32,
    /// General settings.
    pub general: GeneralConfig,
    /// Network time.
    pub time: TimeConfig,
    /// Look and feel.
    pub appearance: AppearanceConfig,
    /// Main window layout.
    pub layout: LayoutConfig,
    /// Waveform drawing style.
    pub waveform: WaveStyleConfig,
    /// Shortcut overrides: action id → chords (an empty list unbinds).
    pub keybindings: BTreeMap<String, Vec<String>>,
    /// Picking defaults.
    pub picking: PickingConfig,
    /// Locator defaults.
    pub locator: LocateOptions,
    /// Data handling.
    pub data: DataConfig,
    /// Data sources.
    pub sources: SourcesConfig,
    /// Station favourites and groups.
    pub stations: StationsConfig,
    /// Map.
    pub map: MapConfig,
    /// Rendering performance.
    pub performance: PerformanceConfig,
    /// Main window geometry.
    pub window: WindowConfig,
}

/// General settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralConfig {
    /// UI language.
    pub language: Lang,
    /// Time zone for displayed times.
    pub time_zone: TimeZoneChoice,
    /// Ask before quitting with unsaved picks.
    pub confirm_on_exit: bool,
    /// Connect to the active data source at start-up.
    pub auto_connect: bool,
    /// The one-line "Analyze this window" hint has been closed.
    pub analyze_hint_dismissed: bool,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            language: Lang::En,
            time_zone: TimeZoneChoice::Utc,
            confirm_on_exit: true,
            auto_connect: true,
            analyze_hint_dismissed: false,
        }
    }
}

/// Clock discipline. [`TimeConfig::network_time`] asks a server for the offset
/// the status bar and the data clock use.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TimeConfig {
    /// Subtract the measured offset from the computer clock.
    pub network_time: bool,
    /// SNTP server.
    pub server: String,
    /// How often to measure the offset, minutes.
    pub sync_interval_min: u32,
}

impl Default for TimeConfig {
    fn default() -> Self {
        Self {
            network_time: true,
            server: qn_net::EXPTECH_NTP.to_string(),
            sync_interval_min: 10,
        }
    }
}

/// Light/dark preference.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ThemeMode {
    /// Always dark.
    #[default]
    Dark,
    /// Always light.
    Light,
    /// Follow the operating system.
    System,
}

impl ThemeMode {
    /// All modes.
    pub const ALL: [ThemeMode; 3] = [ThemeMode::Dark, ThemeMode::Light, ThemeMode::System];

    /// i18n key of the label.
    pub fn i18n_key(self) -> &'static str {
        match self {
            ThemeMode::Dark => "settings.theme_dark",
            ThemeMode::Light => "settings.theme_light",
            ThemeMode::System => "settings.theme_system",
        }
    }
}

/// How the main window is arranged.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LayoutMode {
    /// The default: top bar, activity rail with one side drawer, the canvas and an
    /// event inspector.
    #[default]
    Clean,
    /// The docking layout (every panel a dockable tab, saved in `layout.json`).
    Custom,
}

impl LayoutMode {
    /// All modes.
    pub const ALL: [LayoutMode; 2] = [LayoutMode::Clean, LayoutMode::Custom];

    /// i18n key of the label.
    pub fn i18n_key(self) -> &'static str {
        match self {
            LayoutMode::Clean => "layout.clean",
            LayoutMode::Custom => "layout.custom",
        }
    }
}

/// What the clean layout is for: watching live data or working on an event.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WorkspaceMode {
    /// Live waves, following the newest data.
    #[default]
    Monitor,
    /// An event's waveform window with the inspector.
    Analyze,
}

/// A tool of the activity rail, shown in the side drawer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Drawer {
    /// Data sources and stations.
    Sources,
    /// The event catalog.
    Catalog,
    /// The event (picks, origin, magnitudes, files).
    Event,
    /// The log.
    Log,
}

impl Drawer {
    /// Drawers on the activity rail, in order. The event lives in the inspector, not here.
    pub const ALL: [Drawer; 3] = [Drawer::Sources, Drawer::Catalog, Drawer::Log];
}

/// What the canvas of the clean layout shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CanvasView {
    /// Wave views.
    #[default]
    Waves,
    /// The helicorder.
    Helicorder,
    /// The map.
    Map,
}

/// The main window's layout and the clean layout's remembered state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LayoutConfig {
    /// Clean (default) or the custom docking layout.
    pub mode: LayoutMode,
    /// Monitor or Analyze.
    pub workspace: WorkspaceMode,
    /// The open side drawer (`None` = closed).
    pub drawer: Option<Drawer>,
    /// What the canvas shows.
    pub canvas: CanvasView,
}

impl Default for LayoutConfig {
    fn default() -> Self {
        Self {
            mode: LayoutMode::Clean,
            workspace: WorkspaceMode::Monitor,
            drawer: None,
            canvas: CanvasView::Waves,
        }
    }
}

/// How traces are coloured.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TraceColors {
    /// One neutral colour (the trace colour, or the theme's when it is the default).
    #[default]
    Neutral,
    /// By component: vertical, north / 1, east / 2.
    Component,
    /// Each channel its own colour from the style's palette.
    Cycle,
}

impl TraceColors {
    /// All choices.
    pub const ALL: [TraceColors; 3] = [
        TraceColors::Neutral,
        TraceColors::Component,
        TraceColors::Cycle,
    ];

    /// i18n key of the label.
    pub fn i18n_key(self) -> &'static str {
        match self {
            TraceColors::Neutral => "settings.trace_colors_neutral",
            TraceColors::Component => "settings.trace_colors_component",
            TraceColors::Cycle => "settings.trace_colors_cycle",
        }
    }
}

/// Optional colour overrides on top of the preset.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomColors {
    /// Window background.
    pub window_bg: Option<Rgba>,
    /// Panel background.
    pub panel_bg: Option<Rgba>,
    /// Text.
    pub text: Option<Rgba>,
    /// Secondary text.
    pub weak_text: Option<Rgba>,
    /// Widget background.
    pub widget_bg: Option<Rgba>,
}

/// Look and feel.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceConfig {
    /// Dark, light or system.
    pub theme: ThemeMode,
    /// Colour preset id (see [`crate::theme::PRESETS`]).
    pub preset: String,
    /// Accent colour (overrides the preset's when set).
    pub accent: Option<Rgba>,
    /// Colour overrides.
    pub custom: CustomColors,
    /// Corner radius of widgets and windows, points.
    pub corner_radius: f32,
    /// Spacing multiplier (1 = default).
    pub spacing: f32,
    /// Body font size, points.
    pub font_size: f32,
    /// Whole-UI zoom factor.
    pub ui_scale: f32,
    /// Animate panels, toasts and the palette.
    pub animations: bool,
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        Self {
            theme: ThemeMode::Dark,
            preset: "neko".into(),
            accent: None,
            custom: CustomColors::default(),
            corner_radius: 6.0,
            spacing: 1.0,
            font_size: 13.5,
            ui_scale: 1.0,
            animations: true,
        }
    }
}

/// Waveform drawing style. These are the common settings; they are mapped onto
/// qn-waveview's [`qn_waveview::WaveStyle`] (see [`crate::ui::wavestyle`]), and any
/// `WaveStyle` field can additionally be overridden through [`WaveStyleConfig::overrides`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WaveStyleConfig {
    /// Plot background (`None` = theme background).
    pub background: Option<Rgba>,
    /// Trace colour (neutral colouring; the first colour of the cycle).
    pub trace: Rgba,
    /// How traces are coloured (neutral by default).
    pub trace_colors: TraceColors,
    /// Trace line width, physical pixels.
    pub trace_width: f32,
    /// Manual/automatic P pick colour.
    pub pick_p: Rgba,
    /// S pick colour.
    pub pick_s: Rgba,
    /// Theoretical P colour.
    pub theoretical_p: Rgba,
    /// Theoretical S colour.
    pub theoretical_s: Rgba,
    /// Grid colour.
    pub grid: Rgba,
    /// Cursor line colour.
    pub cursor: Rgba,
    /// Highlight of the selected channel.
    pub selection: Rgba,
    /// Clip traces at their row height.
    pub clip: bool,
    /// Draw time grid lines.
    pub show_grid: bool,
    /// Scale each trace to its own maximum (otherwise a common scale).
    pub normalize_per_trace: bool,
    /// Minimum row height, points.
    pub row_height: f32,
    /// Overrides of individual [`qn_waveview::WaveStyle`] fields (field name → value), applied
    /// on top of the theme-derived style. Edited in Settings → Waveform → Advanced.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub overrides: BTreeMap<String, toml::Value>,
}

impl Default for WaveStyleConfig {
    fn default() -> Self {
        Self {
            background: None,
            trace: Rgba::rgb(0x9f, 0xc9, 0xff),
            trace_colors: TraceColors::Neutral,
            trace_width: 1.25,
            pick_p: Rgba::rgb(0xff, 0x5c, 0x5c),
            pick_s: Rgba::rgb(0x4c, 0xd9, 0x7b),
            theoretical_p: Rgba::new(0xff, 0x5c, 0x5c, 0x90),
            theoretical_s: Rgba::new(0x4c, 0xd9, 0x7b, 0x90),
            grid: Rgba::new(0x80, 0x80, 0x80, 0x30),
            cursor: Rgba::rgb(0xff, 0xd1, 0x66),
            selection: Rgba::new(0xff, 0x8a, 0x3d, 0x12),
            clip: true,
            show_grid: true,
            normalize_per_trace: true,
            row_height: 56.0,
            overrides: BTreeMap::new(),
        }
    }
}

/// Picking defaults.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PickingConfig {
    /// Uncertainty bounds (s) for HYPO71 weights 0–3; larger is weight 4.
    pub weight_bounds: [f64; 4],
    /// Uncertainty given to manual picks, s.
    pub default_uncertainty: f64,
    /// Default automatic picker.
    pub auto_method: PickMethod,
    /// Automatic picker parameters.
    pub params: PickParams,
}

impl Default for PickingConfig {
    fn default() -> Self {
        Self {
            weight_bounds: qn_core::pick::DEFAULT_WEIGHT_BOUNDS,
            default_uncertainty: 0.05,
            auto_method: PickMethod::PhaseNet,
            params: PickParams::default(),
        }
    }
}

/// Data handling.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DataConfig {
    /// Seconds of live data kept per channel.
    pub retention_s: f64,
    /// Hours shown by the helicorder.
    pub helicorder_hours: f64,
    /// Minutes per helicorder row.
    pub helicorder_row_minutes: f64,
    /// Span of a live wave view, s.
    pub live_span_s: f64,
    /// Seconds before an event loaded from the catalog.
    pub fetch_pre_s: f64,
    /// Seconds after an event loaded from the catalog.
    pub fetch_post_s: f64,
    /// How many stations nearest an epicentre to load.
    pub nearest_stations: usize,
    /// Fill a channel's view from the FDSN waveform provider when it is opened while streaming.
    pub backfill: bool,
    /// Seconds of recent data to request from a SeedLink server's ring on connect (0 = none).
    pub seedlink_rewind_s: f64,
    /// A directory of SEED RESP files with instrument responses for magnitudes (besides
    /// StationXML from the waveform provider).
    pub resp_dir: Option<PathBuf>,
}

impl DataConfig {
    /// Seconds of live data the helicorder must keep: its span plus two rows,
    /// so row alignment and a time-zone shift are not trimmed away.
    pub fn helicorder_keep_s(&self) -> f64 {
        let row = (self.helicorder_row_minutes * 60.0).max(10.0);
        self.helicorder_hours.max(0.0) * 3600.0 + 2.0 * row
    }
}

impl Default for DataConfig {
    fn default() -> Self {
        Self {
            retention_s: 3600.0,
            helicorder_hours: 1.0,
            helicorder_row_minutes: 5.0,
            live_span_s: 120.0,
            fetch_pre_s: 30.0,
            fetch_post_s: 120.0,
            nearest_stations: 10,
            backfill: true,
            seedlink_rewind_s: 60.0,
            resp_dir: None,
        }
    }
}

/// Data sources.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SourcesConfig {
    /// SeedLink servers.
    pub seedlink: Vec<SeedLinkServer>,
    /// FDSN providers.
    pub fdsn: Vec<FdsnProvider>,
    /// Key of the active source (see [`DataSource::key`]): `seedlink:<name>` or `fdsn:<name>`.
    pub active: String,
    /// Name of the FDSN provider used for station metadata, history and backfill when the
    /// active source cannot serve them itself (SeedLink).
    pub waveform_provider: String,
    /// Name of the FDSN provider queried for event catalogues by default.
    pub event_provider: String,
}

impl Default for SourcesConfig {
    fn default() -> Self {
        Self {
            seedlink: default_seedlink_servers(),
            fdsn: default_fdsn_providers(),
            active: format!("seedlink:{TAIWAN_SOURCE_NAME}"),
            waveform_provider: "EarthScope".into(),
            event_provider: "USGS".into(),
        }
    }
}

impl SourcesConfig {
    /// Every configured source, SeedLink servers first.
    pub fn all(&self) -> Vec<DataSource> {
        let mut v = Vec::new();
        v.extend(self.seedlink.iter().cloned().map(DataSource::SeedLink));
        v.extend(self.fdsn.iter().cloned().map(DataSource::Fdsn));
        v
    }

    /// The source with this key (see [`DataSource::key`]).
    pub fn by_key(&self, key: &str) -> Option<DataSource> {
        self.all().into_iter().find(|s| s.key() == key)
    }

    /// The active source. A missing key falls back to the first SeedLink server, or the
    /// built-in Taiwan source when none is configured.
    pub fn active_source(&self) -> DataSource {
        if let Some(s) = self.by_key(&self.active) {
            return s;
        }
        self.seedlink
            .first()
            .cloned()
            .map(DataSource::SeedLink)
            .unwrap_or_else(|| DataSource::SeedLink(taiwan_seedlink()))
    }

    /// The FDSN provider for station metadata and archived waveforms: the configured
    /// [`Self::waveform_provider`], else the first provider offering both services.
    pub fn waveform_fdsn(&self) -> Option<&FdsnProvider> {
        self.fdsn
            .iter()
            .find(|f| f.name == self.waveform_provider && f.dataselect)
            .or_else(|| self.fdsn.iter().find(|f| f.dataselect && f.station))
            .or_else(|| self.fdsn.iter().find(|f| f.dataselect))
    }

    /// The FDSN provider for event catalogues: the configured [`Self::event_provider`], else
    /// the first one with an event service.
    pub fn event_fdsn(&self) -> Option<&FdsnProvider> {
        self.fdsn
            .iter()
            .find(|f| f.name == self.event_provider && f.event)
            .or_else(|| self.fdsn.iter().find(|f| f.event))
    }

    /// Where a source's waveforms come from: the source itself when it serves archived
    /// waveforms (FDSN with dataselect), else the waveform provider.
    pub fn waveforms_for(&self, source: &DataSource) -> Option<DataSource> {
        if source.has_waveforms() {
            Some(source.clone())
        } else {
            self.waveform_fdsn().cloned().map(DataSource::Fdsn)
        }
    }

    /// Where a source's station metadata comes from (as [`Self::waveforms_for`]).
    pub fn stations_for(&self, source: &DataSource) -> Option<DataSource> {
        if source.has_stations() {
            Some(source.clone())
        } else {
            self.fdsn
                .iter()
                .find(|f| f.name == self.waveform_provider && f.station)
                .or_else(|| self.fdsn.iter().find(|f| f.station))
                .cloned()
                .map(DataSource::Fdsn)
        }
    }
}

/// A named list of channels (like Swarm's groups).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StationGroup {
    /// Group name.
    pub name: String,
    /// Channels as `NET.STA.LOC.CHA`.
    pub channels: Vec<String>,
}

impl StationGroup {
    /// The channels that parse.
    pub fn nslcs(&self) -> Vec<Nslc> {
        self.channels
            .iter()
            .filter_map(|c| Nslc::parse(c))
            .collect()
    }
}

/// Station favourites and groups.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StationsConfig {
    /// Favourite channels or stations (`NET.STA` or `NET.STA.LOC.CHA`).
    pub favourites: Vec<String>,
    /// User groups.
    pub groups: Vec<StationGroup>,
}

impl StationsConfig {
    /// Whether a station (`NET.STA`) is a favourite.
    pub fn is_favourite(&self, key: &str) -> bool {
        self.favourites.iter().any(|f| f == key)
    }

    /// Adds or removes a favourite; returns the new state.
    pub fn toggle_favourite(&mut self, key: &str) -> bool {
        if let Some(i) = self.favourites.iter().position(|f| f == key) {
            self.favourites.remove(i);
            false
        } else {
            self.favourites.push(key.to_string());
            true
        }
    }
}

/// Parses Swarm's `SwarmGroups.config`: `#Group` header lines followed by
/// `STA CHA NET[ LOC]=Group` lines (the `=Group` suffix wins over the header).
pub fn parse_swarm_groups(text: &str) -> Vec<StationGroup> {
    let mut groups: Vec<StationGroup> = Vec::new();
    let mut current: Option<String> = None;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(name) = line.strip_prefix('#') {
            let name = name.trim();
            current = (!name.is_empty()).then(|| name.to_string());
            continue;
        }
        let (chan, group) = match line.split_once('=') {
            Some((c, g)) => (c.trim(), Some(g.trim().to_string())),
            None => (line, None),
        };
        let Some(group) = group.filter(|g| !g.is_empty()).or_else(|| current.clone()) else {
            continue;
        };
        let Some(nslc) = Nslc::parse(chan) else {
            continue;
        };
        let key = format!("{}.{}.{}.{}", nslc.net, nslc.sta, nslc.loc, nslc.cha);
        match groups.iter_mut().find(|g| g.name == group) {
            Some(g) => {
                if !g.channels.contains(&key) {
                    g.channels.push(key);
                }
            }
            None => groups.push(StationGroup {
                name: group,
                channels: vec![key],
            }),
        }
    }
    groups
}

/// Writes groups in Swarm's `SwarmGroups.config` format.
pub fn format_swarm_groups(groups: &[StationGroup]) -> String {
    let mut out = String::new();
    for g in groups {
        out.push_str(&format!("#{}\n", g.name));
        for n in g.nslcs() {
            let loc = if n.loc.is_empty() {
                String::new()
            } else {
                format!(" {}", n.loc)
            };
            out.push_str(&format!(
                "{} {} {}{}={}\n",
                n.sta, n.cha, n.net, loc, g.name
            ));
        }
        out.push('\n');
    }
    out
}

/// Map settings. The base map is always qn-map's ExpTech vector map (as in TREM-Lite
/// and DPIP); terrain relief and the OSM street map are optional layers. Old files'
/// `tile_provider` (the former raster providers) is ignored.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MapConfig {
    /// Home centre `[lat, lon]`: the initial view, the recentre target without an
    /// event, and the centre of station and catalog queries.
    pub center: [f64; 2],
    /// Initial zoom level (remembered from the last session).
    pub zoom: f64,
    /// Colour picked stations by residual instead of status.
    pub color_by_residual: bool,
    /// Base map. One of standard, terrain or streets.
    pub base: qn_map::MapBase,
    /// Which street-map groups show (used when [`Self::base`] is streets).
    pub street_groups: qn_map::StreetGroups,
    /// Township names.
    pub town_labels: bool,
    /// Read from configs written before `base` existed. Not saved.
    #[serde(default, rename = "terrain", skip_serializing)]
    legacy_terrain: bool,
    /// Read from configs written before `base` existed. Not saved.
    #[serde(default, rename = "streets", skip_serializing)]
    legacy_streets: bool,
    /// Expanding P/S wavefronts from the located origin.
    pub wavefronts: bool,
    /// Catalog events as circles sized by magnitude (off by default: a full
    /// catalog buries the stations and the located event).
    pub catalog: bool,
}

impl Default for MapConfig {
    fn default() -> Self {
        Self {
            center: [23.7, 121.0],
            zoom: 7.0,
            color_by_residual: true,
            base: qn_map::MapBase::Standard,
            street_groups: qn_map::StreetGroups::default(),
            town_labels: true,
            legacy_terrain: false,
            legacy_streets: false,
            wavefronts: true,
            catalog: false,
        }
    }
}

/// How waveforms, helicorders and spectrograms are drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WaveRendererKind {
    /// qn-waveview widgets drawn with wgpu (fastest; falls back to `Cpu` without a GPU).
    #[default]
    Gpu,
    /// qn-waveview widgets drawn as egui meshes.
    Cpu,
    /// The simple built-in painter (fallback for troubleshooting).
    Basic,
}

impl WaveRendererKind {
    /// Every kind.
    pub const ALL: [WaveRendererKind; 3] = [
        WaveRendererKind::Gpu,
        WaveRendererKind::Cpu,
        WaveRendererKind::Basic,
    ];

    /// i18n key of the label.
    pub fn i18n_key(self) -> &'static str {
        match self {
            WaveRendererKind::Gpu => "settings.renderer_gpu",
            WaveRendererKind::Cpu => "settings.renderer_cpu",
            WaveRendererKind::Basic => "settings.renderer_basic",
        }
    }
}

/// Rendering performance.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PerformanceConfig {
    /// Waveform renderer.
    pub wave_renderer: WaveRendererKind,
    /// Wait for vertical sync.
    pub vsync: bool,
    /// MSAA samples (1 or 4).
    pub msaa: u32,
    /// Frame-rate cap while streaming or animating.
    pub max_fps: u32,
}

impl Default for PerformanceConfig {
    fn default() -> Self {
        Self {
            wave_renderer: WaveRendererKind::Gpu,
            vsync: true,
            msaa: 1,
            max_fps: 30,
        }
    }
}

/// Main-window geometry.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowConfig {
    /// Inner width, logical points.
    pub width: f32,
    /// Inner height, logical points.
    pub height: f32,
    /// Outer x position, physical pixels.
    pub x: Option<i32>,
    /// Outer y position, physical pixels.
    pub y: Option<i32>,
    /// Maximised.
    pub maximized: bool,
}

impl Default for WindowConfig {
    fn default() -> Self {
        Self {
            width: 1440.0,
            height: 900.0,
            x: None,
            y: None,
            maximized: false,
        }
    }
}

impl Config {
    /// What the real backend needs from the configuration.
    pub fn backend_settings(&self) -> crate::backend::BackendSettings {
        crate::backend::BackendSettings {
            metadata_provider: self
                .sources
                .fdsn
                .iter()
                .find(|f| f.name == self.sources.waveform_provider && f.station)
                .or_else(|| self.sources.fdsn.iter().find(|f| f.station))
                .cloned(),
            resp_dir: self
                .data
                .resp_dir
                .clone()
                .filter(|p| !p.as_os_str().is_empty()),
            seedlink_rewind_s: self.data.seedlink_rewind_s,
        }
    }

    /// The default config file path (`<config dir>/config.toml`).
    pub fn default_path() -> Option<PathBuf> {
        directories::ProjectDirs::from("tw", "ExpTech", "QuakeNeko")
            .map(|d| d.config_dir().join("config.toml"))
    }

    /// The dock-layout file next to a config file.
    pub fn layout_path(config_path: &Path) -> PathBuf {
        config_path.with_file_name("layout.json")
    }

    /// Parses TOML (unknown fields ignored, missing ones defaulted) and migrates.
    pub fn from_toml_str(text: &str) -> anyhow::Result<Config> {
        let mut c: Config = toml::from_str(text).context("parsing config TOML")?;
        c.migrate();
        c.sanitize();
        Ok(c)
    }

    /// Serialises to TOML.
    pub fn to_toml_string(&self) -> anyhow::Result<String> {
        Ok(toml::to_string_pretty(self)?)
    }

    /// Loads `path`; a missing file gives the defaults.
    pub fn load(path: &Path) -> anyhow::Result<Config> {
        match std::fs::read_to_string(path) {
            Ok(text) => {
                Config::from_toml_str(&text).with_context(|| format!("in {}", path.display()))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let mut c = Config::default();
                c.migrate();
                Ok(c)
            }
            Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
        }
    }

    /// Loads `path`, falling back to defaults (with a warning message) if it is unreadable.
    pub fn load_or_default(path: &Path) -> (Config, Option<String>) {
        match Config::load(path) {
            Ok(c) => (c, None),
            Err(e) => {
                let mut c = Config::default();
                c.migrate();
                (c, Some(format!("{e:#}")))
            }
        }
    }

    /// Saves atomically.
    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        crate::backend::io::write_atomic(path, self.to_toml_string()?.as_bytes())
    }

    /// Upgrades older schemas to [`CONFIG_VERSION`].
    pub fn migrate(&mut self) {
        if self.version < 1 {
            // Version 0 (unversioned or empty file): make sure the built-in sources exist.
            if self.sources.seedlink.is_empty() {
                self.sources.seedlink = default_seedlink_servers();
            }
            if self.sources.fdsn.is_empty() {
                self.sources.fdsn = default_fdsn_providers();
            }
        }
        if self.version < 2 {
            // IRIS's real-time server and FDSN host moved to EarthScope (the old SeedLink name
            // no longer resolves, and EarthScope runs no event service).
            const OLD_NAME: &str = "IRIS/EarthScope";
            for s in &mut self.sources.seedlink {
                if s.host
                    .trim()
                    .eq_ignore_ascii_case("rtserve.iris.washington.edu")
                {
                    s.host = "rtserve.earthscope.org".into();
                    if s.name == OLD_NAME {
                        s.name = "EarthScope".into();
                    }
                }
            }
            for f in &mut self.sources.fdsn {
                let base = f.base_url.trim().trim_end_matches('/').to_ascii_lowercase();
                if base == "https://service.iris.edu" || base == "http://service.iris.edu" {
                    f.base_url = qn_net::EARTHSCOPE_FDSN.into();
                    f.event = false;
                    if f.name == OLD_NAME {
                        f.name = "EarthScope".into();
                    }
                }
            }
            for (old, new) in [
                ("seedlink:IRIS/EarthScope", "seedlink:EarthScope"),
                ("fdsn:IRIS/EarthScope", "fdsn:EarthScope"),
            ] {
                if self.sources.active == old {
                    self.sources.active = new.into();
                }
            }
        }
        if self.version < 3 {
            // The clean layout and neutral traces became the defaults: older configs (which
            // used the docking layout and one colour per channel) move to them once.
            self.layout = LayoutConfig::default();
            self.waveform.trace_colors = TraceColors::Neutral;
            if self.waveform.selection == Rgba::new(0xff, 0x8a, 0x3d, 0x22) {
                self.waveform.selection = WaveStyleConfig::default().selection;
            }
        }
        if self.version < 4 {
            // The event drawer moved into the inspector. Streets win over terrain when a
            // file had both layer toggles on; otherwise a lone terrain toggle becomes Terrain.
            if self.layout.drawer == Some(Drawer::Event) {
                self.layout.drawer = None;
            }
            self.map.base = if self.map.legacy_streets {
                qn_map::MapBase::Streets
            } else if self.map.legacy_terrain {
                qn_map::MapBase::Terrain
            } else {
                qn_map::MapBase::Standard
            };
        }
        if self.version < 5 && (self.sources.active == "demo" || self.sources.active.is_empty()) {
            // The synthetic Demo source is gone. A saved Demo selection becomes the
            // Taiwan live SeedLink source (same EarthScope host, new name).
            let name = TAIWAN_SOURCE_NAME.to_string();
            if let Some(s) = self.sources.seedlink.iter_mut().find(|s| {
                s.host.eq_ignore_ascii_case(TAIWAN_SEEDLINK_HOST) && s.port == TAIWAN_SEEDLINK_PORT
            }) {
                s.name = name.clone();
            } else {
                self.sources.seedlink.insert(0, taiwan_seedlink());
            }
            self.sources.active = format!("seedlink:{name}");
        }
        self.map.legacy_terrain = false;
        self.map.legacy_streets = false;
        self.version = CONFIG_VERSION;
    }

    /// Clamps values into sane ranges.
    pub fn sanitize(&mut self) {
        let a = &mut self.appearance;
        a.corner_radius = a.corner_radius.clamp(0.0, 24.0);
        a.spacing = a.spacing.clamp(0.5, 2.0);
        a.font_size = a.font_size.clamp(8.0, 32.0);
        a.ui_scale = a.ui_scale.clamp(0.5, 3.0);
        let d = &mut self.data;
        d.retention_s = d.retention_s.clamp(60.0, 7.0 * 86400.0);
        d.helicorder_hours = d.helicorder_hours.clamp(0.25, 48.0);
        d.helicorder_row_minutes = d.helicorder_row_minutes.clamp(1.0, 60.0);
        d.live_span_s = d.live_span_s.clamp(5.0, 3600.0);
        d.nearest_stations = d.nearest_stations.clamp(1, 200);
        let p = &mut self.performance;
        p.msaa = if p.msaa >= 4 { 4 } else { 1 };
        p.max_fps = p.max_fps.clamp(5, 480);
        let w = &mut self.waveform;
        w.trace_width = w.trace_width.clamp(0.25, 6.0);
        self.data.seedlink_rewind_s = self.data.seedlink_rewind_s.clamp(0.0, 3600.0);
        if self.layout.drawer == Some(Drawer::Event) {
            self.layout.drawer = None;
        }
        w.row_height = w.row_height.clamp(16.0, 400.0);
        self.window.width = self.window.width.clamp(320.0, 16384.0);
        self.window.height = self.window.height.clamp(240.0, 16384.0);
        let mut b = self.picking.weight_bounds;
        for i in 1..4 {
            if b[i] < b[i - 1] {
                b[i] = b[i - 1];
            }
        }
        self.picking.weight_bounds = b;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::{TAIWAN_SEEDLINK_HOST, TAIWAN_SOURCE_NAME, VelocityModelChoice};

    #[test]
    fn defaults_round_trip() {
        let mut c = Config::default();
        c.migrate();
        let text = c.to_toml_string().unwrap();
        let back = Config::from_toml_str(&text).unwrap();
        assert_eq!(back, c);
    }

    #[test]
    fn phase_net_is_the_default_auto_picker() {
        assert_eq!(PickMethod::default(), PickMethod::PhaseNet);
        assert_eq!(Config::default().picking.auto_method, PickMethod::PhaseNet);
        let missing = Config::from_toml_str("[picking]\n").unwrap();
        assert_eq!(missing.picking.auto_method, PickMethod::PhaseNet);
        let kept = Config::from_toml_str("[picking]\nauto_method = \"StaLta\"\n").unwrap();
        assert_eq!(kept.picking.auto_method, PickMethod::StaLta);
    }

    #[test]
    fn customised_round_trip() {
        let mut c = Config::default();
        c.migrate();
        c.general.language = Lang::ZhTw;
        c.general.time_zone = TimeZoneChoice::UTC8;
        c.appearance.theme = ThemeMode::System;
        c.appearance.accent = Some(Rgba::rgb(1, 2, 3));
        c.appearance.custom.panel_bg = Some(Rgba::new(10, 20, 30, 40));
        c.keybindings.insert("locate".into(), vec!["Mod+L".into()]);
        c.keybindings.insert("autopick".into(), vec![]);
        c.locator.model = VelocityModelChoice::ThreeDH14;
        c.locator.fix_depth = Some(10.0);
        c.locator.station_terms = true;
        c.picking.auto_method = PickMethod::PhaseNet;
        c.stations.favourites = vec!["TW.HWA".into()];
        c.stations.groups = vec![StationGroup {
            name: "East".into(),
            channels: vec!["TW.HWA..HHZ".into()],
        }];
        c.map.base = qn_map::MapBase::Streets;
        c.map.street_groups.set(qn_map::StreetGroup::Poi, false);
        c.window.x = Some(-20);
        c.sources.active = "fdsn:GEOFON".into();
        let text = c.to_toml_string().unwrap();
        let back = Config::from_toml_str(&text).unwrap();
        assert_eq!(back, c);
        assert!(text.contains("language = \"zh-TW\""));
        assert!(text.contains("time_zone = \"UTC+08:00\""));
        let one_d = Config {
            locator: LocateOptions {
                model: VelocityModelChoice::OneD("swarm_default".into()),
                ..Default::default()
            },
            ..c
        };
        assert_eq!(
            Config::from_toml_str(&one_d.to_toml_string().unwrap()).unwrap(),
            one_d
        );
    }

    #[test]
    fn empty_file_migrates_to_defaults() {
        let c = Config::from_toml_str("").unwrap();
        assert_eq!(c.version, CONFIG_VERSION);
        let mut d = Config::default();
        d.migrate();
        assert_eq!(c, d);
        assert_eq!(c.sources.seedlink.len(), 1);
        assert_eq!(c.sources.seedlink[0].name, TAIWAN_SOURCE_NAME);
        assert_eq!(c.sources.fdsn.len(), 2);
        assert!(
            c.sources
                .fdsn
                .iter()
                .any(|f| f.base_url == "https://service.earthscope.org")
        );
        assert_eq!(c.sources.seedlink[0].host, "rtserve.earthscope.org");
    }

    #[test]
    fn old_map_settings_still_load() {
        // Files from before qn-map name a raster tile provider; it is ignored and the
        // new layer toggles take their defaults.
        let old = "[map]\ntile_provider = \"CartoDark\"\ncenter = [24.0, 121.5]\nzoom = 8.5\ncolor_by_residual = false\n";
        let c = Config::from_toml_str(old).unwrap();
        assert_eq!(c.map.center, [24.0, 121.5]);
        assert_eq!(c.map.zoom, 8.5);
        assert!(!c.map.color_by_residual);
        assert_eq!(c.map.base, qn_map::MapBase::Standard);
        assert!(c.map.town_labels && c.map.wavefronts);
        assert!(!c.map.catalog, "catalog circles start hidden");
        assert_eq!(c.map.street_groups, qn_map::StreetGroups::default());
        // Unknown street-group names (renamed since) are dropped, not an error.
        // `streets = true` (the old toggle) migrates to the Streets base.
        let c =
            Config::from_toml_str("[map]\nstreets = true\nstreet_groups = [\"roads\", \"gone\"]\n")
                .unwrap();
        assert_eq!(c.map.base, qn_map::MapBase::Streets);
        assert_eq!(c.map.street_groups.count(), 1);
        assert!(!c.to_toml_string().unwrap().contains("tile_provider"));
    }

    #[test]
    fn version_three_drops_the_event_drawer_and_folds_map_layers() {
        let event = "version = 3\n[layout]\ndrawer = \"Event\"\n[map]\nterrain = true\n";
        let c = Config::from_toml_str(event).unwrap();
        assert_eq!(c.version, CONFIG_VERSION);
        assert_eq!(c.layout.drawer, None);
        assert_eq!(c.map.base, qn_map::MapBase::Terrain);
        assert!(!c.to_toml_string().unwrap().contains("terrain ="));
        let both = "version = 3\n[map]\nterrain = true\nstreets = true\n";
        let c = Config::from_toml_str(both).unwrap();
        assert_eq!(c.map.base, qn_map::MapBase::Streets, "streets wins");
        let plain = "version = 3\n[map]\ncenter = [1.0, 2.0]\n";
        let c = Config::from_toml_str(plain).unwrap();
        assert_eq!(c.map.base, qn_map::MapBase::Standard);
        assert_eq!(c.map.center, [1.0, 2.0]);
    }

    #[test]
    fn version_two_moves_to_the_clean_layout_once() {
        let old = "version = 2\n[layout]\nmode = \"Custom\"\ndrawer = \"Log\"\n";
        let c = Config::from_toml_str(old).unwrap();
        assert_eq!(c.version, CONFIG_VERSION);
        assert_eq!(c.layout, LayoutConfig::default());
        assert_eq!(c.layout.mode, LayoutMode::Clean);
        assert_eq!(c.waveform.trace_colors, TraceColors::Neutral);
        // A current config keeps the user's choice.
        let mut mine = Config::default();
        mine.migrate();
        mine.layout.mode = LayoutMode::Custom;
        mine.layout.drawer = Some(Drawer::Log);
        mine.waveform.trace_colors = TraceColors::Component;
        let back = Config::from_toml_str(&mine.to_toml_string().unwrap()).unwrap();
        assert_eq!(back.layout.mode, LayoutMode::Custom);
        assert_eq!(back.layout.drawer, Some(Drawer::Log));
        assert_eq!(back.waveform.trace_colors, TraceColors::Component);
    }

    #[test]
    fn version_one_moves_iris_hosts_to_earthscope() {
        let text = r#"
            version = 1
            [sources]
            active = "seedlink:IRIS/EarthScope"
            [[sources.seedlink]]
            name = "IRIS/EarthScope"
            host = "rtserve.iris.washington.edu"
            port = 18000
            [[sources.seedlink]]
            name = "Mine"
            host = "example.org"
            port = 18000
            [[sources.fdsn]]
            name = "IRIS/EarthScope"
            base_url = "https://service.iris.edu/"
            station = true
            dataselect = true
            event = true
        "#;
        let c = Config::from_toml_str(text).unwrap();
        assert_eq!(c.version, CONFIG_VERSION);
        assert_eq!(c.sources.seedlink[0].host, "rtserve.earthscope.org");
        assert_eq!(c.sources.seedlink[0].name, "EarthScope");
        assert_eq!(c.sources.seedlink[1].host, "example.org");
        let f = &c.sources.fdsn[0];
        assert_eq!(f.base_url, "https://service.earthscope.org");
        assert!(!f.event && f.dataselect);
        assert_eq!(c.sources.active, "seedlink:EarthScope");
        assert_eq!(c.sources.active_source().name(), "EarthScope");
    }

    #[test]
    fn providers_for_waveforms_events_and_stations() {
        let mut c = Config::default();
        c.migrate();
        assert_eq!(c.sources.waveform_fdsn().unwrap().name, "EarthScope");
        assert_eq!(c.sources.event_fdsn().unwrap().name, "USGS");
        let sl = DataSource::SeedLink(c.sources.seedlink[0].clone());
        assert_eq!(c.sources.waveforms_for(&sl).unwrap().name(), "EarthScope");
        assert_eq!(c.sources.stations_for(&sl).unwrap().name(), "EarthScope");
        // An unknown configured name falls back to the first capable provider.
        c.sources.waveform_provider = "gone".into();
        c.sources.event_provider = "gone".into();
        assert_eq!(c.sources.waveform_fdsn().unwrap().name, "EarthScope");
        assert_eq!(c.sources.event_fdsn().unwrap().name, "USGS");
        c.sources.fdsn.clear();
        assert!(c.sources.waveforms_for(&sl).is_none());
        assert!(c.sources.stations_for(&sl).is_none());
    }

    #[test]
    fn wave_style_overrides_round_trip() {
        let mut c = Config::default();
        c.migrate();
        c.waveform
            .overrides
            .insert("pick_width".into(), toml::Value::Float(3.0));
        c.waveform.overrides.insert(
            "p_color".into(),
            toml::Value::Array(vec![
                toml::Value::Integer(1),
                toml::Value::Integer(2),
                toml::Value::Integer(3),
                toml::Value::Integer(255),
            ]),
        );
        c.performance.wave_renderer = WaveRendererKind::Basic;
        let back = Config::from_toml_str(&c.to_toml_string().unwrap()).unwrap();
        assert_eq!(back, c);
        // No overrides: the table is not written at all.
        assert!(
            !Config::default()
                .to_toml_string()
                .unwrap()
                .contains("overrides")
        );
    }

    #[test]
    fn version_zero_restores_missing_sources() {
        let c = Config::from_toml_str("[sources]\nseedlink = []\nfdsn = []\n").unwrap();
        assert!(!c.sources.seedlink.is_empty() && !c.sources.fdsn.is_empty());
        // A current-version file may deliberately have no servers.
        let c = Config::from_toml_str("version = 2\n[sources]\nseedlink = []\n").unwrap();
        assert!(c.sources.seedlink.is_empty());
    }

    #[test]
    fn partial_sections_and_unknown_fields() {
        let text = r##"
            version = 1
            future_top_level = 3
            [general]
            language = "ja"
            unknown_key = true
            [appearance]
            font_size = 16.0
            [waveform]
            trace = "#ff0000"
            [future_section]
            x = 1
        "##;
        let c = Config::from_toml_str(text).unwrap();
        assert_eq!(c.general.language, Lang::Ja);
        assert!(c.general.auto_connect); // default kept
        assert!(c.time.network_time);
        assert_eq!(c.time.server, qn_net::EXPTECH_NTP);
        assert_eq!(c.time.sync_interval_min, 10);
        assert_eq!(c.appearance.font_size, 16.0);
        assert_eq!(
            c.appearance.corner_radius,
            AppearanceConfig::default().corner_radius
        );
        assert_eq!(c.waveform.trace, Rgba::rgb(255, 0, 0));
        assert_eq!(c.data, DataConfig::default());
    }

    #[test]
    fn invalid_values_are_errors_or_clamped() {
        assert!(Config::from_toml_str("[waveform]\ntrace = \"#zzzzzz\"\n").is_err());
        assert!(Config::from_toml_str("[general]\ntime_zone = \"Mars\"\n").is_err());
        let c = Config::from_toml_str("[appearance]\nui_scale = 100.0\n[performance]\nmsaa = 3\n")
            .unwrap();
        assert_eq!(c.appearance.ui_scale, 3.0);
        assert_eq!(c.performance.msaa, 1);
        let c =
            Config::from_toml_str("[picking]\nweight_bounds = [0.3, 0.1, 0.2, 0.05]\n").unwrap();
        assert_eq!(c.picking.weight_bounds, [0.3, 0.3, 0.3, 0.3]);
        // Unknown language falls back to English rather than failing.
        assert_eq!(
            Config::from_toml_str("[general]\nlanguage = \"tlh\"\n")
                .unwrap()
                .general
                .language,
            Lang::En
        );
    }

    #[test]
    fn save_and_load_files() {
        let dir = std::env::temp_dir().join(format!("qn-config-test-{}", std::process::id()));
        let path = dir.join("sub").join("config.toml");
        assert_eq!(Config::load(&path).unwrap().version, CONFIG_VERSION); // missing → defaults
        let mut c = Config::default();
        c.migrate();
        c.general.language = Lang::ZhCn;
        c.save(&path).unwrap();
        assert_eq!(Config::load(&path).unwrap(), c);
        std::fs::write(&path, "this is = = not toml").unwrap();
        let (d, warning) = Config::load_or_default(&path);
        assert!(warning.is_some());
        assert_eq!(d.general.language, Lang::En);
        assert_eq!(
            Config::layout_path(&path),
            dir.join("sub").join("layout.json")
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn colours_parse_and_print() {
        assert_eq!(Rgba::parse("#ff8a3d"), Some(Rgba::rgb(0xff, 0x8a, 0x3d)));
        assert_eq!(
            Rgba::parse("ff8a3d80"),
            Some(Rgba::new(0xff, 0x8a, 0x3d, 0x80))
        );
        assert_eq!(Rgba::parse("#fff"), Some(Rgba::rgb(255, 255, 255)));
        assert_eq!(Rgba::parse("#ff8a3"), None);
        assert_eq!(Rgba::rgb(1, 2, 3).to_string(), "#010203");
        assert_eq!(Rgba::new(1, 2, 3, 4).to_string(), "#01020304");
        let c = Rgba::new(200, 100, 50, 128);
        assert_eq!(Rgba::from_color32(c.to_color32()).0[3], 128);
    }

    #[test]
    fn swarm_groups_import_export() {
        let text = "#Aniakchak\nANNE SHZ AK=Aniakchak\nANON SHE AK\n\n#Akutan\nAKT BHZ AK 00=Akutan\nBAD\nLVA SHZ AK=Other\n";
        let g = parse_swarm_groups(text);
        assert_eq!(g.len(), 3);
        assert_eq!(g[0].name, "Aniakchak");
        assert_eq!(g[0].channels, vec!["AK.ANNE..SHZ", "AK.ANON..SHE"]);
        assert_eq!(g[1].channels, vec!["AK.AKT.00.BHZ"]);
        assert_eq!(g[2].name, "Other");
        let out = format_swarm_groups(&g);
        assert!(out.contains("#Akutan\nAKT BHZ AK 00=Akutan\n"));
        assert_eq!(parse_swarm_groups(&out), g);
        // The real Swarm file parses.
        let real = "#Aniakchak\nANNE SHZ AK=Aniakchak\nANNW SHZ AK=Aniakchak\n";
        assert_eq!(parse_swarm_groups(real)[0].nslcs().len(), 2);
    }

    #[test]
    fn sources_and_favourites() {
        let mut c = Config::default();
        assert_eq!(c.sources.active_source().name(), TAIWAN_SOURCE_NAME);
        c.sources.active = format!("seedlink:{TAIWAN_SOURCE_NAME}");
        assert!(matches!(c.sources.active_source(), DataSource::SeedLink(_)));
        c.sources.active = "fdsn:USGS".into();
        assert!(matches!(c.sources.active_source(), DataSource::Fdsn(_)));
        c.sources.active = "gone".into();
        assert_eq!(c.sources.active_source().name(), TAIWAN_SOURCE_NAME);
        assert_eq!(c.sources.all().len(), 1 + 2);
        assert!(c.stations.toggle_favourite("TW.HWA"));
        assert!(c.stations.is_favourite("TW.HWA"));
        assert!(!c.stations.toggle_favourite("TW.HWA"));
        assert!(!c.stations.is_favourite("TW.HWA"));
    }

    #[test]
    fn version_four_demo_source_becomes_the_taiwan_live_source() {
        let old = r#"
            version = 4
            [sources]
            active = "demo"
            [[sources.seedlink]]
            name = "EarthScope"
            host = "rtserve.earthscope.org"
            port = 18000
            [[sources.seedlink]]
            name = "GEOFON"
            host = "geofon.gfz-potsdam.de"
            port = 18000
            [sources.demo]
            quake_interval_s = 90.0
            latency_s = 2.0
        "#;
        let c = Config::from_toml_str(old).unwrap();
        assert_eq!(c.version, CONFIG_VERSION);
        assert_eq!(c.sources.active, format!("seedlink:{TAIWAN_SOURCE_NAME}"));
        assert_eq!(c.sources.seedlink[0].name, TAIWAN_SOURCE_NAME);
        assert_eq!(c.sources.seedlink[0].host, TAIWAN_SEEDLINK_HOST);
        assert_eq!(c.sources.seedlink[1].name, "GEOFON");
        let saved = c.to_toml_string().unwrap();
        assert!(!saved.contains("quake_interval"));
        assert!(!saved.contains("active = \"demo\""));
        let bare = Config::from_toml_str("version = 4\n[sources]\nactive = \"demo\"\n").unwrap();
        assert_eq!(bare.sources.active_source().name(), TAIWAN_SOURCE_NAME);
        assert_eq!(bare.sources.seedlink[0].host, TAIWAN_SEEDLINK_HOST);
    }
}
