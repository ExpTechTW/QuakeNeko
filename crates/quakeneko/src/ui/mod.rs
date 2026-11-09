//! The egui front end: the shell (top bar, status bar, dock), panels, overlays.
//!
//! Panels are free functions taking the [`Core`]; the dock is an `egui_tiles`
//! tree of [`Pane`]s saved in `layout.json`.

pub mod catalog;
pub mod clean;
pub mod event;
pub mod helicorder;
pub mod log;
pub mod map;
pub mod palette;
pub mod settings;
pub mod sources;
pub mod wavestyle;
pub mod waveview;
pub mod widgets;

use egui::{Align, Color32, Layout, RichText};
use qn_core::{Epoch, Nslc};
use serde::{Deserialize, Serialize};

use crate::actions::Action;
use crate::app::{Core, DockRequest};
use crate::backend::{ConnectionStatus, LogLevel, SpectrogramParams};
use crate::config::{Config, WaveRendererKind};
use crate::i18n::{tr, tr_args};
use crate::state::picking::PickRef;
use crate::state::workspace::{ViewId, Workspace};
use crate::theme::{self, status};

/// A dockable panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Pane {
    /// Data sources and the station browser.
    Sources,
    /// A wave view.
    Waves(ViewId),
    /// The helicorder.
    Helicorder,
    /// The map.
    Map,
    /// The event (picks, origin, magnitudes).
    Event,
    /// The event catalog.
    Catalog,
    /// The log console.
    Log,
}

impl Pane {
    /// Tab title with icon.
    pub fn title(&self, workspace: &Workspace) -> String {
        match self {
            Pane::Sources => format!("🗄 {}", tr("panel.sources")),
            Pane::Waves(id) => {
                let custom = workspace
                    .view(*id)
                    .map(|v| v.title.clone())
                    .unwrap_or_default();
                if custom.is_empty() {
                    let n = workspace
                        .views
                        .iter()
                        .position(|v| v.id == *id)
                        .map(|i| i + 1)
                        .unwrap_or(1);
                    format!("〰 {} {n}", tr("panel.waves"))
                } else {
                    format!("〰 {custom}")
                }
            }
            Pane::Helicorder => format!("☰ {}", tr("panel.helicorder")),
            Pane::Map => format!("🗺 {}", tr("panel.map")),
            Pane::Event => format!("📍 {}", tr("panel.event")),
            Pane::Catalog => format!("📋 {}", tr("panel.catalog")),
            Pane::Log => format!("📜 {}", tr("panel.log")),
        }
    }
}

/// Transient UI state (not saved).
pub struct UiState {
    /// Command palette.
    pub palette: palette::PaletteState,
    /// Settings window open.
    pub settings_open: bool,
    /// Skip toasts for picks, an origin and magnitudes when that panel is already showing.
    pub suppress_result_toasts: bool,
    /// Settings page.
    pub settings_page: settings::Page,
    /// About window open.
    pub about_open: bool,
    /// Keybinding editor: action waiting for a chord.
    pub capture_chord: Option<Action>,
    /// Channel and time under the pointer in a wave view (last frame).
    pub hover: Option<(Nslc, Epoch)>,
    /// Wave view under the pointer (last frame).
    pub hover_view: Option<ViewId>,
    /// Whether the OS is in dark mode (for "system" theme toggling).
    pub system_dark: bool,
    /// Station browser.
    pub sources: sources::SourcesUi,
    /// Catalog query form.
    pub catalog: catalog::CatalogUi,
    /// Log console.
    pub log: log::LogUi,
    /// Event panel.
    pub event: event::EventUi,
    /// Map panel.
    pub map: map::MapUi,
    /// Spectrogram parameters.
    pub spectrogram_params: SpectrogramParams,
    /// The wave renderer (qn-waveview's `WaveStack`, or the basic painter).
    pub wave_renderer: Box<dyn waveview::WaveRenderer>,
    /// The helicorder renderer.
    pub heli_renderer: Box<dyn helicorder::HeliRenderer>,
    /// Which renderers are installed: the setting and whether wgpu widgets are available.
    pub renderer_kind: Option<(WaveRendererKind, bool)>,
    /// The effective qn-waveview style.
    pub wave_styles: wavestyle::StyleCache,
    /// Search text of the advanced style editor.
    pub style_filter: String,
    /// The pick selected in a wave view (target of pointer-less picking commands).
    pub selected_pick: Option<PickRef>,
    /// Cursor time reported by a widget this frame.
    pub cursor_time: Option<Epoch>,
    /// Cursor time of the last frame, shown by the other widgets.
    pub linked_cursor: Option<Epoch>,
    /// The "quit with unsaved picks?" dialog is open.
    pub confirm_quit: bool,
    /// When each view last requested display-filtered data.
    pub filter_requested: std::collections::HashMap<ViewId, Epoch>,
    /// When each channel of a view last sent a spectrogram request.
    pub spectrogram_requested: std::collections::HashMap<(ViewId, qn_core::Nslc), Epoch>,
    /// Debounce memory for spectrogram recomputation, per channel of a view.
    pub spectrogram_mismatch:
        std::collections::HashMap<(ViewId, qn_core::Nslc), waveview::SpectroMismatch>,
    /// Spectrogram options changed: the next refresh treats the held grid as stale.
    pub spectro_dirty: std::collections::HashSet<ViewId>,
    /// Rows selected in each wave view (empty = the view-type control applies to every row).
    pub wave_selection: std::collections::HashMap<ViewId, Vec<qn_core::Nslc>>,
    /// The active view the clean layout last saw (`None` before the first frame).
    pub seen_active_view: Option<Option<ViewId>>,
    /// Filter text of the helicorder channel menu.
    pub heli_search: String,
    /// Mouse tool for placing picks. Not saved.
    pub pick_tool: PickTool,
    /// Wave toolbar row this frame, so layout tests can see what it covers.
    pub toolbar_rect: egui::Rect,
    /// Inspector panel this frame.
    pub inspector_rect: egui::Rect,
}

/// What a click on a trace does while Analyze is open.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PickTool {
    /// The pointer only reads time.
    #[default]
    Cursor,
    /// A click places a P.
    P,
    /// A click places an S.
    S,
}

impl UiState {
    /// Fresh UI state.
    pub fn new(config: &Config, map_tiles: bool) -> Self {
        Self {
            palette: Default::default(),
            settings_open: false,
            suppress_result_toasts: false,
            settings_page: settings::Page::General,
            about_open: false,
            capture_chord: None,
            hover: None,
            hover_view: None,
            system_dark: true,
            sources: Default::default(),
            catalog: Default::default(),
            log: Default::default(),
            event: event::EventUi::new(config),
            map: map::MapUi::new(config, map_tiles),
            spectrogram_params: SpectrogramParams::default(),
            wave_renderer: Box::new(waveview::PainterWaveRenderer::default()),
            heli_renderer: Box::new(helicorder::PainterHeliRenderer),
            renderer_kind: None,
            wave_styles: Default::default(),
            style_filter: String::new(),
            selected_pick: None,
            cursor_time: None,
            linked_cursor: None,
            filter_requested: Default::default(),
            spectrogram_requested: Default::default(),
            spectrogram_mismatch: Default::default(),
            spectro_dirty: Default::default(),
            wave_selection: Default::default(),
            confirm_quit: false,
            seen_active_view: None,
            heli_search: String::new(),
            pick_tool: PickTool::Cursor,
            toolbar_rect: egui::Rect::NOTHING,
            inspector_rect: egui::Rect::NOTHING,
        }
    }
}

impl UiState {
    /// Installs the renderers for the setting (`gpu`: qn-waveview's wgpu renderer is
    /// installed in the egui-wgpu renderer); a no-op when nothing changed. Without wgpu the
    /// GPU setting falls back to egui meshes.
    pub fn sync_renderers(&mut self, kind: WaveRendererKind, gpu: bool) {
        if self.renderer_kind == Some((kind, gpu)) {
            return;
        }
        self.renderer_kind = Some((kind, gpu));
        let backend = match kind {
            WaveRendererKind::Gpu if gpu => Some(qn_waveview::RenderBackend::Gpu),
            WaveRendererKind::Gpu | WaveRendererKind::Cpu => Some(qn_waveview::RenderBackend::Cpu),
            WaveRendererKind::Basic => None,
        };
        match backend {
            Some(b) => {
                self.wave_renderer = Box::new(waveview::StackWaveRenderer::new(b));
                self.heli_renderer = Box::new(helicorder::StackHeliRenderer::new(b));
            }
            None => {
                self.wave_renderer = Box::new(waveview::PainterWaveRenderer::default());
                self.heli_renderer = Box::new(helicorder::PainterHeliRenderer);
            }
        }
    }
}

/// The default dock layout: sources left, waves/helicorder/map centre over the log,
/// event and catalog right.
pub fn default_tree(workspace: &Workspace) -> egui_tiles::Tree<Pane> {
    let mut tiles = egui_tiles::Tiles::default();
    let sources = tiles.insert_pane(Pane::Sources);
    let mut centre_tabs: Vec<_> = workspace
        .views
        .iter()
        .map(|v| tiles.insert_pane(Pane::Waves(v.id)))
        .collect();
    centre_tabs.push(tiles.insert_pane(Pane::Helicorder));
    centre_tabs.push(tiles.insert_pane(Pane::Map));
    let centre = tiles.insert_tab_tile(centre_tabs);
    let log = tiles.insert_pane(Pane::Log);
    let middle = tiles.insert_vertical_tile(vec![centre, log]);
    if let Some(egui_tiles::Tile::Container(egui_tiles::Container::Linear(l))) =
        tiles.get_mut(middle)
    {
        l.shares.set_share(centre, 4.0);
        l.shares.set_share(log, 1.0);
    }
    let event = tiles.insert_pane(Pane::Event);
    let catalog = tiles.insert_pane(Pane::Catalog);
    let right = tiles.insert_tab_tile(vec![event, catalog]);
    let root = tiles.insert_horizontal_tile(vec![sources, middle, right]);
    if let Some(egui_tiles::Tile::Container(egui_tiles::Container::Linear(l))) = tiles.get_mut(root)
    {
        l.shares.set_share(sources, 1.0);
        l.shares.set_share(middle, 3.6);
        l.shares.set_share(right, 1.5);
    }
    egui_tiles::Tree::new(egui::Id::unique("quakeneko-dock"), root, tiles)
}

/// Shows (and focuses) a pane, adding it next to the wave views if it was closed.
pub fn focus_pane(tree: &mut egui_tiles::Tree<Pane>, pane: Pane) {
    let existing = tree.tiles.find_pane(&pane);
    let id = match existing {
        Some(id) => id,
        None => {
            // Prefer the tab group holding a wave view (lowest view id for determinism), else the root.
            let anchor = tree
                .tiles
                .iter()
                .filter_map(|(tid, t)| match t {
                    egui_tiles::Tile::Pane(Pane::Waves(v)) => Some((*v, *tid)),
                    _ => None,
                })
                .min_by_key(|(v, _)| *v)
                .map(|(_, tid)| tid);
            let target = anchor
                .and_then(|tid| tree.tiles.parent_of(tid))
                .or(tree.root());
            let id = tree.tiles.insert_pane(pane);
            match target.and_then(|t| tree.tiles.get_mut(t)) {
                Some(egui_tiles::Tile::Container(c)) => c.add_child(id),
                _ => {
                    let root = tree.root();
                    let mut children = vec![id];
                    children.extend(root);
                    let new_root = tree.tiles.insert_tab_tile(children);
                    tree.root = Some(new_root);
                }
            }
            id
        }
    };
    tree.tiles.set_visible(id, true);
    tree.make_active(|tid, _| tid == id);
}

/// Applies the frame's dock requests and keeps wave-view panes in sync with the workspace.
pub fn apply_dock_requests(core: &mut Core, tree: &mut egui_tiles::Tree<Pane>) {
    for req in std::mem::take(&mut core.dock_requests) {
        match req {
            DockRequest::Focus(p) => focus_pane(tree, p),
            DockRequest::Reset => *tree = default_tree(&core.state.workspace),
        }
    }
    // Views without a pane (e.g. opened from the catalog) get one.
    let missing: Vec<ViewId> = core
        .state
        .workspace
        .views
        .iter()
        .map(|v| v.id)
        .filter(|id| tree.tiles.find_pane(&Pane::Waves(*id)).is_none())
        .collect();
    for id in missing {
        focus_pane(tree, Pane::Waves(id));
    }
}

struct DockBehavior<'a> {
    core: &'a mut Core,
    now: Epoch,
}

impl egui_tiles::Behavior<Pane> for DockBehavior<'_> {
    fn pane_ui(
        &mut self,
        ui: &mut egui::Ui,
        _tile_id: egui_tiles::TileId,
        pane: &mut Pane,
    ) -> egui_tiles::UiResponse {
        egui::Frame::new()
            .inner_margin(egui::Margin::same(6))
            .show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                match *pane {
                    Pane::Sources => sources::show(ui, self.core, self.now),
                    Pane::Waves(id) => waveview::show(ui, self.core, id, self.now),
                    Pane::Helicorder => helicorder::show(ui, self.core, self.now),
                    Pane::Map => map::show(ui, self.core, self.now),
                    Pane::Event => event::show(ui, self.core, self.now),
                    Pane::Catalog => catalog::show(ui, self.core, self.now),
                    Pane::Log => {
                        self.core.state.notify.mark_read();
                        log::show(ui, self.core)
                    }
                }
            });
        egui_tiles::UiResponse::None
    }

    fn tab_title_for_pane(&mut self, pane: &Pane) -> egui::WidgetText {
        pane.title(&self.core.state.workspace).into()
    }

    fn is_tab_closable(
        &self,
        tiles: &egui_tiles::Tiles<Pane>,
        tile_id: egui_tiles::TileId,
    ) -> bool {
        match tiles.get(tile_id) {
            Some(egui_tiles::Tile::Pane(Pane::Waves(_))) => {
                self.core.state.workspace.views.len() > 1
            }
            Some(egui_tiles::Tile::Pane(_)) => true,
            _ => false,
        }
    }

    fn on_tab_close(
        &mut self,
        tiles: &mut egui_tiles::Tiles<Pane>,
        tile_id: egui_tiles::TileId,
    ) -> bool {
        if let Some(egui_tiles::Tile::Pane(Pane::Waves(id))) = tiles.get(tile_id) {
            self.core.state.workspace.close_view(*id);
        }
        true
    }

    fn retain_pane(&mut self, pane: &Pane) -> bool {
        match pane {
            Pane::Waves(id) => self.core.state.workspace.view(*id).is_some(),
            _ => true,
        }
    }

    fn simplification_options(&self) -> egui_tiles::SimplificationOptions {
        egui_tiles::SimplificationOptions {
            all_panes_must_have_tabs: true,
            ..Default::default()
        }
    }

    fn tab_bar_height(&self, _style: &egui::Style) -> f32 {
        28.0
    }

    fn gap_width(&self, _style: &egui::Style) -> f32 {
        3.0
    }

    fn top_bar_right_ui(
        &mut self,
        tiles: &egui_tiles::Tiles<Pane>,
        ui: &mut egui::Ui,
        _tile_id: egui_tiles::TileId,
        tabs: &egui_tiles::Tabs,
        _scroll_offset: &mut f32,
    ) {
        let has_waves = tabs
            .children
            .iter()
            .any(|c| matches!(tiles.get(*c), Some(egui_tiles::Tile::Pane(Pane::Waves(_)))));
        if has_waves
            && ui
                .small_button("➕")
                .on_hover_text(tr("tip.new_wave_view"))
                .clicked()
        {
            self.core.push_action(Action::NewWaveView);
        }
    }
}

/// Whether picks, an origin or magnitudes are already on screen, so a toast would
/// repeat them. Clean Analyze shows the inspector. The custom layout shows them when
/// the Event pane is the visible tab.
pub fn results_on_screen(core: &Core, tree: &egui_tiles::Tree<Pane>) -> bool {
    if core.config.layout.mode == crate::config::LayoutMode::Clean {
        core.config.layout.workspace == crate::config::WorkspaceMode::Analyze
    } else {
        tree.tiles
            .find_pane(&Pane::Event)
            .is_some_and(|id| tree.active_tiles().contains(&id))
    }
}

/// Draws the whole window: bars, dock and overlays.
pub fn shell(ui: &mut egui::Ui, core: &mut Core, tree: &mut egui_tiles::Tree<Pane>, now: Epoch) {
    let ctx = ui.ctx().clone();
    core.ui.system_dark = ctx.input(|i| i.raw.system_theme.is_none_or(|t| t == egui::Theme::Dark));
    // The hover of the previous frame is consumed by shortcuts; reset before redrawing.
    core.ui.hover = None;
    core.ui.hover_view = None;
    // A widget's cursor of the last frame is shown by the others in this one.
    core.ui.linked_cursor = core.ui.cursor_time.take();
    core.ui
        .sync_renderers(core.config.performance.wave_renderer, core.options.gpu);
    let clean = core.config.layout.mode == crate::config::LayoutMode::Clean;
    egui::Panel::top("top-bar")
        .frame(egui::Frame::side_top_panel(ui.style()).inner_margin(egui::Margin::symmetric(10, 6)))
        .show(ui, |ui| {
            if clean {
                clean::top_bar(ui, core, now)
            } else {
                top_bar(ui, core, now)
            }
        });
    egui::Panel::bottom("status-bar")
        .frame(egui::Frame::side_top_panel(ui.style()).inner_margin(egui::Margin::symmetric(10, 2)))
        .show(ui, |ui| status_bar(ui, core, now));
    let dock = if clean {
        clean::body(ui, core, now)
    } else {
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(ui.visuals().extreme_bg_color))
            .show(ui, |ui| {
                let mut behavior = DockBehavior { core, now };
                tree.ui(&mut behavior, ui);
            })
            .response
            .rect
    };
    palette::show(&ctx, core);
    settings::show(&ctx, core);
    about_window(&ctx, core);
    confirm_quit(&ctx, core);
    toasts(&ctx, core, now, dock);
}

fn menu_item(ui: &mut egui::Ui, core: &mut Core, action: Action) {
    let (label, chord) = core.action_label(action);
    let mut b = egui::Button::new(label);
    if let Some(c) = chord {
        b = b.shortcut_text(c);
    }
    if ui.add(b).clicked() {
        core.push_action(action);
        ui.close();
    }
}

fn top_bar(ui: &mut egui::Ui, core: &mut Core, now: Epoch) {
    let _ = now;
    // The right side (connection pill, command search) is laid out first and always fits;
    // the logo and menus get what is left (egui `Sides`, shrinking the left side), so
    // nothing is pushed past the window edge whatever the width or language.
    let height = ui.spacing().interact_size.y.max(22.0);
    let core = std::cell::RefCell::new(core);
    egui::Sides::new()
        .height(height)
        .spacing(12.0)
        .shrink_left()
        .show(
            ui,
            |ui| top_bar_left(ui, &mut core.borrow_mut()),
            |ui| top_bar_right(ui, &mut core.borrow_mut()),
        );
}

/// The logo and the menus.
fn top_bar_left(ui: &mut egui::Ui, core: &mut Core) {
    let accent = theme::accent(&core.config.appearance);
    ui.label(
        RichText::new("🐱 QuakeNeko")
            .family(crate::fonts::heading_family())
            .size(17.0)
            .color(accent),
    )
    .on_hover_text(tr("app.tagline"));
    ui.add_space(8.0);
    egui::MenuBar::new().ui(ui, |ui| app_menus(ui, core));
}

/// The application menus (File, View, Data, Waveform, Event, Help): a menu bar's
/// buttons, or submenus of the clean layout's ☰ menu.
pub fn app_menus(ui: &mut egui::Ui, core: &mut Core) {
    let clean = core.config.layout.mode == crate::config::LayoutMode::Clean;
    if clean {
        // The rail, the canvas switcher, the wave toolbar and the inspector are the
        // visible homes. This menu keeps Quit and About; everything else is a shortcut
        // or a palette entry.
        ui.menu_button(tr("menu.file"), |ui| {
            menu_item(ui, core, Action::Quit);
        });
        ui.menu_button(tr("menu.help"), |ui| {
            menu_item(ui, core, Action::About);
        });
        return;
    }
    ui.menu_button(tr("menu.file"), |ui| {
        for a in [
            Action::LoadEvent,
            Action::SaveEvent,
            Action::ExportHypo71,
            Action::ExportQuakeMl,
            Action::ExportMseed,
            Action::ExportCsv,
        ] {
            menu_item(ui, core, a);
        }
        ui.separator();
        menu_item(ui, core, Action::Quit);
    });
    ui.menu_button(tr("menu.view"), |ui| {
        for a in [
            Action::ShowSources,
            Action::ShowWaveView,
            Action::ShowHelicorder,
            Action::ShowMap,
            Action::ShowEvent,
            Action::ShowCatalog,
            Action::ShowLog,
        ] {
            menu_item(ui, core, a);
        }
        ui.separator();
        menu_item(ui, core, Action::NewWaveView);
    });
    ui.menu_button(tr("menu.data"), |ui| {
        for a in [
            Action::Connect,
            Action::Disconnect,
            Action::StreamSelected,
            Action::RefreshStations,
            Action::FetchCatalog,
        ] {
            menu_item(ui, core, a);
        }
    });
    ui.menu_button(tr("menu.waveform"), |ui| {
        for a in [
            Action::ZoomIn,
            Action::ZoomOut,
            Action::PanLeft,
            Action::PanRight,
            Action::FollowLive,
            Action::ToggleFilter,
            Action::ViewWave,
            Action::ViewSpectra,
            Action::ViewSpectrogram,
            Action::ViewParticle,
        ] {
            menu_item(ui, core, a);
        }
    });
    ui.menu_button(tr("menu.event"), |ui| {
        for a in [
            Action::AutoPick,
            Action::AutoLocate,
            Action::Locate,
            Action::Magnitude,
            Action::TheoreticalArrivals,
            Action::BuildTables,
        ] {
            menu_item(ui, core, a);
        }
        ui.separator();
        for a in [Action::Undo, Action::Redo, Action::ClearEvent] {
            menu_item(ui, core, a);
        }
    });
    ui.menu_button(tr("menu.help"), |ui| {
        menu_item(ui, core, Action::About);
    });
}

/// Width of the command-search button for a top bar `width` points wide.
pub fn palette_button_width(width: f32) -> f32 {
    (width * 0.16).clamp(150.0, 240.0)
}

/// The connection pill, the command search and the unsaved marker (right to left).
fn top_bar_right(ui: &mut egui::Ui, core: &mut Core) {
    let width = ui.available_width();
    let status = core.active_status();
    let (color, text) = status_color_text(&status);
    let label = format!("{} · {}", core.active_source().name(), text);
    if widgets::pill_button(ui, color, &label, (width * 0.3).max(120.0))
        .on_hover_text(tr("tip.connection"))
        .clicked()
    {
        core.push_action(Action::ShowSources);
    }
    ui.add_space(4.0);
    let chord = core.keys.label(Action::OpenPalette).unwrap_or_default();
    let w = palette_button_width(width);
    let palette_btn = egui::Button::new(
        RichText::new(format!("🔍 {}", tr("palette.hint"))).color(ui.visuals().weak_text_color()),
    )
    .right_text(RichText::new(chord).color(ui.visuals().weak_text_color()))
    .truncate()
    .min_size(egui::vec2(w, 0.0));
    if ui
        .add_sized(egui::vec2(w, ui.spacing().interact_size.y), palette_btn)
        .on_hover_text(tr("tip.palette"))
        .clicked()
    {
        core.push_action(Action::OpenPalette);
    }
    if ui
        .add(egui::Button::new("⚙").frame_when_inactive(false))
        .on_hover_text(tr("action.settings"))
        .clicked()
    {
        core.push_action(Action::OpenSettings);
    }
}

/// Colour and localised text for a connection status.
pub fn status_color_text(s: &ConnectionStatus) -> (Color32, String) {
    match s {
        ConnectionStatus::Connected => (status::OK, tr(s.i18n_key()).to_string()),
        ConnectionStatus::Connecting => (status::WARN, tr(s.i18n_key()).to_string()),
        ConnectionStatus::Disconnected => (status::IDLE, tr(s.i18n_key()).to_string()),
        ConnectionStatus::Error(e) => (status::ERROR, format!("{}: {e}", tr(s.i18n_key()))),
    }
}

/// The status bar: one thin row with the connections, packet rate, latency and work in
/// progress on the left; the log (with its unread badge) and the clocks on the right.
fn status_bar(ui: &mut egui::Ui, core: &mut Core, now: Epoch) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        let pps = core.state.streams.packets_per_second(now);
        ui.label(
            RichText::new(tr_args("status.packets", &[("n", &format!("{pps:.1}"))]))
                .small()
                .weak(),
        )
        .on_hover_text(tr("tip.packets"));
        let latency_s = core.state.streams.latency_stats(now).map(|l| l.median);
        let latency = latency_s
            .map(crate::timefmt::latency_text)
            .unwrap_or_else(|| "—".into());
        ui.label(
            RichText::new(tr_args("status.latency", &[("t", &latency)]))
                .small()
                .weak(),
        )
        .on_hover_text(tr("tip.latency"));
        if latency_s.is_some_and(crate::timefmt::clock_ahead) {
            ui.label(RichText::new("⚠").color(crate::theme::status::WARN))
                .on_hover_text(tr("tip.clock_skew"));
        }
        if let Some(text) = event_summary(core)
            && ui
                .button(RichText::new(text).small())
                .on_hover_text(tr("tip.analyze"))
                .clicked()
        {
            crate::ui::clean::set_mode(core, crate::config::WorkspaceMode::Analyze, now);
        }
        let t = core.state.tables;
        if t.requested > 0 && (t.busy() || t.failed > 0) {
            ui.label(
                RichText::new(tr_args(
                    "status.tables",
                    &[("ready", &t.ready), ("total", &t.requested)],
                ))
                .small(),
            )
            .on_hover_text(tr("tip.tables"));
        }
        if let Some((_, p)) = core.state.progress.iter().next() {
            ui.add(egui::Spinner::new().size(11.0));
            let n = core.state.progress.len();
            let label = if p.label.contains('.') {
                tr(&p.label).to_string()
            } else {
                p.label.clone()
            };
            let text = if n > 1 {
                format!("{label} (+{})", n - 1)
            } else {
                label
            };
            ui.label(RichText::new(text).small());
            if let Some(f) = p.fraction {
                ui.add(
                    egui::ProgressBar::new(f)
                        .desired_width(80.0)
                        .desired_height(6.0),
                );
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let tz = core.config.general.time_zone;
            let local = match tz {
                crate::timefmt::TimeZoneChoice::Utc => crate::timefmt::TimeZoneChoice::Local,
                other => other,
            };
            ui.label(
                RichText::new(qn_core::time::format(now, "UTC %H:%M:%S"))
                    .monospace()
                    .small(),
            )
            .on_hover_text(qn_core::time::format(now, "%Y-%m-%d %H:%M:%S UTC"));
            if core.config.time.network_time {
                let st = core.net_clock.status();
                let interval = f64::from(core.config.time.sync_interval_min.max(1)) * 60.0;
                let health = crate::timefmt::ntp_health(
                    st.synced,
                    st.error.is_some(),
                    st.last_sync,
                    now,
                    interval,
                );
                let color = match health {
                    crate::timefmt::NtpHealth::Synced => status::OK,
                    crate::timefmt::NtpHealth::Stale => status::WARN,
                    crate::timefmt::NtpHealth::Error => status::ERROR,
                };
                let last = st
                    .last_sync
                    .map(|t| qn_core::time::format(t, "%Y-%m-%d %H:%M:%S UTC"))
                    .unwrap_or_else(|| "—".into());
                let err = st
                    .error
                    .as_deref()
                    .map(|e| format!("\n{e}"))
                    .unwrap_or_default();
                ui.label(RichText::new("●").color(color).small())
                    .on_hover_text(tr_args(
                        "tip.ntp",
                        &[
                            ("server", &st.server),
                            ("offset", &format!("{:.1}", st.offset_s * 1e3)),
                            ("delay", &format!("{:.1}", st.delay_s * 1e3)),
                            ("last", &last),
                            ("error", &err),
                        ],
                    ));
            }
            ui.label(
                RichText::new(format!(
                    "{} {}",
                    local.label(now),
                    local.format(now, "%H:%M:%S")
                ))
                .monospace()
                .small()
                .weak(),
            )
            .on_hover_text(local.format(now, "%Y-%m-%d %H:%M:%S %:z"));
            if core.config.layout.mode != crate::config::LayoutMode::Clean {
                log_button(ui, core);
            }
        });
    });
}

/// Compact event line for the status bar. `None` when there is nothing to inspect.
fn event_summary(core: &Core) -> Option<String> {
    if !clean::has_event(core) {
        return None;
    }
    let (mut p, mut s) = (0usize, 0usize);
    for pick in &core.state.event.picks {
        match pick.phase {
            qn_core::Phase::P => p += 1,
            qn_core::Phase::S => s += 1,
        }
    }
    Some(match core.state.event.origin.as_ref() {
        Some(o) => tr_args(
            "status.event_located",
            &[("p", &p), ("s", &s), ("quality", &o.quality)],
        ),
        None => tr_args("status.event", &[("p", &p), ("s", &s)]),
    })
}

/// The status bar's log button: opens the log; shows the unread warnings/errors.
fn log_button(ui: &mut egui::Ui, core: &mut Core) {
    let badge = clean::log_badge(core);
    let text = match badge {
        Some((n, c)) => RichText::new(format!("📜 {n}")).small().color(c),
        None => RichText::new("📜").small().weak(),
    };
    if ui
        .add(egui::Button::new(text).frame_when_inactive(false))
        .on_hover_text(tr("tip.open_log"))
        .clicked()
    {
        core.push_action(Action::ShowLog);
    }
}

fn confirm_quit(ctx: &egui::Context, core: &mut Core) {
    if !core.ui.confirm_quit {
        return;
    }
    let r = egui::Modal::new(egui::Id::unique("confirm-quit")).show(ctx, |ui| {
        ui.set_width(340.0);
        ui.heading(tr("quit.title"));
        ui.label(tr_args(
            "quit.unsaved",
            &[("n", &core.state.event.picks.len())],
        ));
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.button(tr("quit.save_first")).clicked() {
                core.ui.confirm_quit = false;
                core.push_action(Action::SaveEvent);
            }
            if ui
                .button(RichText::new(tr("quit.discard")).color(status::ERROR))
                .clicked()
            {
                core.ui.confirm_quit = false;
                core.quit = true;
            }
            if ui.button(tr("quit.cancel")).clicked() {
                core.ui.confirm_quit = false;
            }
        });
    });
    if r.should_close() {
        core.ui.confirm_quit = false;
    }
}

fn about_window(ctx: &egui::Context, core: &mut Core) {
    if !core.ui.about_open {
        return;
    }
    let response = egui::Modal::new(egui::Id::unique("qn-about")).show(ctx, |ui| {
        ui.set_min_width(360.0);
        ui.heading(tr("about.title"));
        ui.label(
            RichText::new("QuakeNeko")
                .family(crate::fonts::heading_family())
                .size(22.0),
        );
        ui.label(format!(
            "{} {}",
            tr("about.version"),
            env!("CARGO_PKG_VERSION")
        ));
        ui.label(tr("app.tagline"));
        ui.separator();
        ui.label(tr("about.fonts"));
        ui.label(tr("about.tiles"));
    });
    if response.should_close() {
        core.ui.about_open = false;
    }
}

/// Width of a toast card, points.
pub const TOAST_WIDTH: f32 = 340.0;
/// Gap between toast cards and from the edges of the area they sit in, points.
pub const TOAST_GAP: f32 = 8.0;

/// Toasts: opaque cards with a shadow, stacked upwards from the bottom-right corner of
/// `area` (the dock, so they never cover the status bar), newest at the bottom, at most
/// [`crate::state::notify::MAX_TOASTS`]. They expire on their own; hovering one keeps it,
/// clicking dismisses it.
fn toasts(ctx: &egui::Context, core: &mut Core, now: Epoch, area: egui::Rect) {
    let toasts = core.state.notify.toasts().to_vec();
    if toasts.is_empty() {
        return;
    }
    let accent = theme::accent(&core.config.appearance);
    let mut dismiss = None;
    let mut hovered = Vec::new();
    let mut animating = false;
    let width = TOAST_WIDTH.min(area.width() - 2.0 * TOAST_GAP).max(160.0);
    egui::Area::new(egui::Id::unique("qn-toasts"))
        .order(egui::Order::Foreground)
        .fixed_pos(area.right_bottom() - egui::vec2(TOAST_GAP, TOAST_GAP))
        .pivot(egui::Align2::RIGHT_BOTTOM)
        .interactable(true)
        .show(ctx, |ui| {
            ui.set_width(width);
            // Oldest on top; the area is pinned by its bottom-right corner, so it grows upwards.
            ui.with_layout(Layout::top_down(Align::Max), |ui| {
                ui.spacing_mut().item_spacing.y = TOAST_GAP;
                for t in toasts.iter() {
                    // Slide in from the right over 150 ms (fully opaque throughout).
                    let age = ((now - t.created) as f32 / 0.15).clamp(0.0, 1.0);
                    animating |= age < 1.0;
                    let slide = (1.0 - age).powi(3) * 24.0;
                    let r = toast_card(ui, t, accent, width, slide);
                    if r.hovered() {
                        hovered.push(t.id);
                    }
                    if r.clicked() {
                        dismiss = Some(t.id);
                    }
                }
            });
        });
    for id in hovered {
        core.state.notify.hold(id, now);
    }
    if let Some(id) = dismiss {
        core.state.notify.dismiss(id);
    }
    // Repaint for the slide-in, else when the next toast expires.
    let next = core
        .state
        .notify
        .toasts()
        .iter()
        .map(|t| t.created + t.ttl - now)
        .fold(f64::INFINITY, f64::min);
    let wait = if animating {
        0.016
    } else {
        next.clamp(0.05, 10.0)
    };
    ctx.request_repaint_after(std::time::Duration::from_secs_f64(wait));
}

/// One toast card; the response is clickable (click to dismiss).
fn toast_card(
    ui: &mut egui::Ui,
    t: &crate::state::notify::Toast,
    accent: Color32,
    width: f32,
    slide: f32,
) -> egui::Response {
    let (color, icon) = match t.level {
        LogLevel::Error => (status::ERROR, "⚠"),
        LogLevel::Warn => (status::WARN, "⚠"),
        _ => (accent, "ℹ"),
    };
    let v = ui.visuals().clone();
    let frame = egui::Frame::new()
        .fill(v.window_fill)
        .stroke(egui::Stroke::new(
            1.0,
            theme::mix(v.window_stroke.color, color, 0.35),
        ))
        .corner_radius(v.window_corner_radius)
        .shadow(v.popup_shadow)
        .inner_margin(egui::Margin {
            left: 14,
            right: 10,
            top: 9,
            bottom: 9,
        })
        .outer_margin(egui::Margin {
            left: 0,
            right: (-slide).round() as i8,
            top: 0,
            bottom: 0,
        });
    let inner_w = width - 24.0;
    let r = frame.show(ui, |ui| {
        ui.set_width(inner_w);
        ui.with_layout(Layout::left_to_right(Align::Min), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.label(RichText::new(icon).color(color));
            ui.add(egui::Label::new(RichText::new(&t.text).color(v.text_color())).wrap());
        });
    });
    // The level's colour as a strip down the left edge.
    let rect = r.response.rect;
    let strip = egui::Rect::from_min_max(
        rect.left_top() + egui::vec2(0.0, 0.0),
        egui::pos2(rect.left() + 4.0, rect.bottom()),
    );
    ui.painter().rect_filled(
        strip,
        egui::CornerRadius {
            nw: v.window_corner_radius.nw,
            sw: v.window_corner_radius.sw,
            ne: 0,
            se: 0,
        },
        color,
    );
    r.response
        .interact(egui::Sense::click())
        .on_hover_text(tr("tip.dismiss"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_tree_contains_every_pane() {
        let ws = Workspace::default();
        let tree = default_tree(&ws);
        for p in [
            Pane::Sources,
            Pane::Waves(ws.views[0].id),
            Pane::Helicorder,
            Pane::Map,
            Pane::Event,
            Pane::Catalog,
            Pane::Log,
        ] {
            assert!(tree.tiles.find_pane(&p).is_some(), "{p:?}");
        }
        let json = serde_json::to_string(&tree).unwrap();
        let back: egui_tiles::Tree<Pane> = serde_json::from_str(&json).unwrap();
        assert!(back.tiles.find_pane(&Pane::Map).is_some());
    }

    #[test]
    fn focus_adds_missing_panes_next_to_waves() {
        let ws = Workspace::default();
        let mut tree = default_tree(&ws);
        let map = tree.tiles.find_pane(&Pane::Map).unwrap();
        tree.remove_recursively(map);
        assert!(tree.tiles.find_pane(&Pane::Map).is_none());
        focus_pane(&mut tree, Pane::Map);
        let id = tree.tiles.find_pane(&Pane::Map).unwrap();
        let waves = tree.tiles.find_pane(&Pane::Waves(ws.views[0].id)).unwrap();
        assert_eq!(tree.tiles.parent_of(id), tree.tiles.parent_of(waves));
        assert!(tree.active_tiles().contains(&id));
    }

    #[test]
    fn new_wave_views_join_the_wave_tab_group() {
        for _ in 0..20 {
            let mut ws = Workspace::default();
            let mut tree = default_tree(&ws);
            let first = tree.tiles.find_pane(&Pane::Waves(ws.views[0].id)).unwrap();
            let id = ws.new_view(
                String::new(),
                vec![],
                crate::state::workspace::ViewWindow::Live { span_s: 60.0 },
            );
            focus_pane(&mut tree, Pane::Waves(id));
            let new = tree.tiles.find_pane(&Pane::Waves(id)).unwrap();
            assert_eq!(tree.tiles.parent_of(new), tree.tiles.parent_of(first));
        }
    }

    #[test]
    fn pane_titles() {
        let ws = Workspace::default();
        assert!(Pane::Waves(ws.views[0].id).title(&ws).ends_with(" 1"));
        assert!(Pane::Map.title(&ws).contains(tr("panel.map")));
    }
}
